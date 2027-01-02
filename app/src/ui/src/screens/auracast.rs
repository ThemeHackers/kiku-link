//! Auracast (Tools > Multi-speaker): broadcasts the test tone, the system audio,
//! an output device's sound or a recording device to every receiver nearby
//! that joins (stream.start_broadcast; the core refuses it while developer
//! mode is off), at a volume of its own (the stream's, which can follow the
//! Windows volume). The broadcast is a stream like any other: Stop and the
//! status follow the core's stream, the choices outlive the view (one set
//! per core connection).

use std::time::Duration;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, AsyncWindowContext, Context, Entity, EntityId, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use ipc::{
    AudioDevice, AuracastReceiverCandidate, AuracastReceiverStatus, AuracastReceivers, ClassicConfig, ClassicStatus,
    Method, StreamStatus,
};
use ui_model::i18n::t;
use ui_model::t;
use ui_model::view::adapter::{adapter_title, is_active_adapter};
use ui_model::view::auracast::{
    Arrangement, Channels, Choices, DeviceNames, Latency, MAX_BIGS, PairMode, Quality, ReceiverPick, SOURCE_SETTLE_MS,
    Session, SingleLayout, Source, SourceParams, arrangements, auracast_adapter_choices,
    auracast_assist_adapter_choices, followable, followed_source, receiver_options, settled_source, show_adapter,
    source_of_info, source_options, source_params,
};

use crate::app;
use crate::core::Core;
use crate::screens::auracast_mixer::AuracastMixer;
use crate::theme::{self, ActivePalette as _};
use crate::ui::channel_shift::{self, ChannelShift};
use crate::ui::receivers::{OnPick, Picker, ReceiverList, RxRow};
use crate::ui::stream::VolumeControl;
use crate::ui::{self, ButtonKind, Choice, IconName, icon};

/// The choices and the broadcast asked for here, one set per core
/// connection: they follow the stream while no view shows them
pub struct AuracastSession {
    choices: Choices,
    s: Session,
    /// The names of the devices listed so far, for a chosen one that is gone
    names: DeviceNames,
    /// The last broadcast started was asked for (auracast.last_start)
    restored: bool,
    /// The last broadcast's source as the core had it when last known here:
    /// the core follows its device over a driver update
    core_source: Option<Source>,
    _follow: Subscription,
}

struct Sessions {
    core: EntityId,
    session: Entity<AuracastSession>,
}

impl Global for Sessions {}

/// The core's stream; None until its state is here (it starts, or the
/// connection to it is new)
fn stream_of(core: &Entity<Core>, cx: &App) -> Option<StreamStatus> {
    core.read(cx).snap().map(|s| s.stream.clone())
}

fn session(core: &Entity<Core>, cx: &mut App) -> Entity<AuracastSession> {
    if let Some(s) = cx.try_global::<Sessions>().filter(|s| s.core == core.entity_id()) {
        return s.session.clone();
    }
    let session = cx.new(|cx| {
        let follow = cx.observe(core, |this: &mut AuracastSession, core, cx| {
            // Not idle: a broadcast of ours may still run
            let Some(st) = stream_of(&core, cx) else { return };
            let before = this.s.clone();
            this.s.follow(&st);
            if this.s != before {
                cx.notify();
            }
        });
        AuracastSession {
            choices: Choices::default(),
            s: Session::default(),
            names: DeviceNames::new(),
            restored: false,
            core_source: None,
            _follow: follow,
        }
    });
    cx.set_global(Sessions { core: core.entity_id(), session: session.clone() });
    session
}

pub struct Auracast {
    core: Entity<Core>,
    session: Entity<AuracastSession>,
    name: Entity<InputState>,
    code: Entity<InputState>,
    mixer: Entity<AuracastMixer>,
    /// The broadcast's volume (the stream's), off while none is live
    volume: Entity<VolumeControl>,
    /// Windows' devices to broadcast from, read again when they change
    outputs: Vec<AudioDevice>,
    inputs: Vec<AudioDevice>,
    audio_key: String,
    settle: Option<Task<()>>,
    /// What the broadcast played when last looked at (its stream info)
    seen_source: Option<ipc::SourceInfo>,
    /// The saved LE Audio devices to choose receivers from, and what the
    /// broadcast's receivers do (auracast.receivers, read every second)
    candidates: Vec<AuracastReceiverCandidate>,
    live_receivers: Vec<AuracastReceiverStatus>,
    /// Rear channels (5.1 on two adapters) still to be confirmed by hand
    /// before the front starts (auracast.receivers' waiting)
    waiting: Vec<String>,
    /// The receivers chosen, or those of the broadcast running: state,
    /// outputs, own volume, Reconnect
    rx_list: Entity<ReceiverList>,
    /// Classic surround (classic.status, read with the receivers), and
    /// whether this tab starts it instead of a broadcast
    classic: Option<ClassicStatus>,
    classic_on: bool,
    classic_asking: bool,
    /// Restart sets both broadcasts of a 5.1-on-two-adapters up again (the
    /// rear too), not only the front
    restart_both: bool,
    /// The recording device the delays are measured with (empty: the first)
    classic_mic: String,
    front_shift: Entity<ChannelShift>,
    rear_shift: Entity<ChannelShift>,
    /// Classic surround: the four speakers' levels and the fronts' delay
    classic_levels: Entity<crate::ui::classic_levels::ClassicLevels>,
    /// The calibration set the mixer: read it again
    classic_reload: bool,
    /// The rear's speakers found are listed while it looks and a minute
    /// after (an older scan's are not)
    rear_found_until: Option<std::time::Instant>,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

/// Classic surround's codecs for a pair (key, name)
const CLASSIC_CODECS: [(&str, &str); 8] = [
    ("auto", "Auto"),
    ("sbc", "SBC"),
    ("sbcxq", "SBC XQ"),
    ("aac", "AAC"),
    ("aptx", "aptX"),
    ("aptxhd", "aptX HD"),
    ("aptxad", "aptX Adaptive"),
    ("ldac", "LDAC"),
];

/// A classic pair's codec choice is offered: Auto and SBC always, SBC XQ
/// where SBC is, another where each speaker known lists it
fn classic_codec_ok(key: &str, devices: &[Vec<String>]) -> bool {
    let base = if key == "sbcxq" { "sbc" } else { key };
    key == "auto" || base == "sbc" || devices.iter().filter(|c| !c.is_empty()).all(|c| c.iter().any(|x| x == base))
}

/// The broadcast's level the core starts at (0..127)
const FULL_VOLUME: u8 = 127;

/// How often the receivers are read again
const RECEIVERS_POLL: Duration = Duration::from_secs(1);

impl Auracast {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Auracast {
        let core = app::core(cx);
        let session = session(&core, cx);
        let c = session.read(cx).choices.clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(c.name.clone()));
        let code = cx.new(|cx| {
            InputState::new(window, cx).default_value(c.code.clone()).placeholder(t("ui.dev.auracast_code_none"))
        });
        let mixer = cx.new(|cx| AuracastMixer::new(window, cx));
        let levels_mixer = mixer.clone();
        // Set before the broadcast too: the core starts at full volume
        let volume = cx.new(|cx| VolumeControl::new(true, window, cx).with_preset(FULL_VOLUME));
        // At the level the core keeps (the last broadcast's)
        {
            let task = app::request::<u8>(Method::AuracastVolume, cx);
            let v = volume.downgrade();
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                if let Ok(level) = task.await {
                    let _ = v.update(cx, |v, cx| v.set_preset(level, cx));
                }
            })
            .detach();
        }
        let audio_key = ui::audio_devices_key(core.read(cx).snap());
        let subs = vec![
            cx.observe(&core, |this: &mut Self, core, cx| {
                if core.read(cx).snap().is_none() {
                    return;
                }
                let key = ui::audio_devices_key(core.read(cx).snap());
                if key != this.audio_key {
                    this.audio_key = key;
                    this.read_devices(cx);
                }
                this.follow_source(cx);
            }),
            cx.observe_in(&core, window, |this, _, window, cx| this.sync_mixer(window, cx)),
            cx.observe_in(&session, window, |this, _, window, cx| this.sync_mixer(window, cx)),
            cx.observe(&mixer, |_, _, cx| cx.notify()),
            cx.subscribe(&name, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = input.read(cx).value().to_string();
                    this.set(cx, move |c| c.name = v);
                }
            }),
            cx.subscribe(&code, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = input.read(cx).value().to_string();
                    this.set(cx, move |c| c.code = v);
                }
            }),
        ];
        let poll = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Ok(task) =
                    this.update(cx, |_, cx| app::request::<AuracastReceivers>(Method::AuracastReceivers, cx))
                else {
                    return;
                };
                // Classic surround: its second core started while chosen
                let Ok(classic) = this.update(cx, |this, cx| {
                    app::request::<ClassicStatus>(Method::ClassicStatus { wake: this.classic_on }, cx)
                }) else {
                    return;
                };
                let classic = match classic.await {
                    Ok(c) => Some(c),
                    Err(_) => match this
                        .update(cx, |_, cx| app::request::<ClassicStatus>(Method::ClassicStatus { wake: false }, cx))
                    {
                        Ok(t) => t.await.ok(),
                        Err(_) => return,
                    },
                };
                if let Some(c) = classic {
                    let gone = this.update(cx, |this, cx| this.take_classic(c, cx)).is_err();
                    if gone {
                        return;
                    }
                }
                if let Ok(r) = task.await {
                    let gone = this
                        .update(cx, |this, cx| {
                            if this.candidates != r.candidates
                                || this.live_receivers != r.live
                                || this.waiting != r.waiting
                            {
                                this.candidates = r.candidates;
                                this.live_receivers = r.live;
                                this.waiting = r.waiting;
                                cx.notify();
                            }
                        })
                        .is_err();
                    if gone {
                        return;
                    }
                }
                cx.background_executor().timer(RECEIVERS_POLL).await;
            }
        });
        let mut this = Auracast {
            core,
            session,
            name,
            code,
            mixer,
            volume,
            outputs: Vec::new(),
            inputs: Vec::new(),
            audio_key,
            settle: None,
            seen_source: None,
            candidates: Vec::new(),
            live_receivers: Vec::new(),
            waiting: Vec::new(),
            rx_list: cx.new(|_| ReceiverList::new("auracast-rx", false)),
            classic: None,
            classic_on: false,
            classic_asking: false,
            restart_both: false,
            classic_mic: String::new(),
            front_shift: cx.new(|cx| ChannelShift::for_target(channel_shift::Target::Classic { rear: false }, cx)),
            rear_shift: cx.new(|cx| ChannelShift::for_target(channel_shift::Target::Classic { rear: true }, cx)),
            classic_levels: cx.new(|cx| crate::ui::classic_levels::ClassicLevels::new(&levels_mixer, cx)),
            classic_reload: false,
            rear_found_until: None,
            _poll: poll,
            _subs: subs,
        };
        this.sync_mixer(window, cx);
        this.read_devices(cx);
        this.read_follow(cx);
        this.restore(window, cx);
        this
    }

    /// The form as the last broadcast started had it (kept by the core
    /// across restarts), once per core connection and unless changed here
    /// already; "follow" stays as the core keeps it
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).restored {
            return;
        }
        self.session.update(cx, |s, _| s.restored = true);
        let task = app::request::<Option<Method>>(Method::AuracastLastStart, cx);
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| {
            let Ok(Some(last)) = task.await else { return };
            let Some(mut c) = Choices::from_start(&last) else { return };
            let source = c.source.clone();
            let name = match &last {
                Method::StreamStartBroadcast { source_id: Some(id), source_name: Some(n), .. } => {
                    Some((id.clone(), n.clone()))
                }
                _ => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.session.update(cx, |s, _| {
                    s.core_source.get_or_insert(source);
                });
                let untouched = {
                    let now = &this.session.read(cx).choices;
                    *now == Choices { follow: now.follow, ..Choices::default() }
                };
                if !untouched {
                    return;
                }
                this.session.update(cx, |s, cx| {
                    c.follow = s.choices.follow;
                    if let Some((id, n)) = name {
                        s.names.entry(id).or_insert(n);
                    }
                    s.choices = c.clone();
                    cx.notify();
                });
                this.name.update(cx, |i, cx| i.set_value(c.name.clone(), window, cx));
                this.code.update(cx, |i, cx| i.set_value(c.code.clone(), window, cx));
                this.sync_mixer(window, cx);
            });
        })
        .detach();
    }

    fn stream(&self, cx: &App) -> StreamStatus {
        stream_of(&self.core, cx).unwrap_or_default()
    }

    /// classic.status read: the choice of the tab the first time
    fn take_classic(&mut self, c: ClassicStatus, cx: &mut Context<Self>) {
        if self.classic.is_none() {
            self.classic_on = c.config.enabled;
        }
        // A stereo side's shift is the mixer's delays: shown again from it
        if let Some(was) = self.classic.as_ref().map(|w| &w.config) {
            let moved = |stereo: bool, a: i32, b: i32| stereo && a != b;
            if moved(c.config.front_stereo, was.front_shift_us, c.config.front_shift_us)
                || moved(c.config.rear_stereo, was.rear_shift_us, c.config.rear_shift_us)
            {
                self.classic_reload = true;
            }
        }
        self.front_shift.update(cx, |s, cx| s.set_known(c.config.front_shift_us, cx));
        self.rear_shift.update(cx, |s, cx| s.set_known(c.config.rear_shift_us, cx));
        let phase = |c: Option<&ClassicStatus>| c.and_then(|c| c.calibration.as_ref()).map(|k| k.phase.clone());
        if phase(Some(&c)).as_deref() == Some("done") && phase(self.classic.as_ref()).as_deref() != Some("done") {
            self.classic_reload = true;
        }
        if c.rear_scanning {
            self.rear_found_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
        }
        let was = self.classic.as_ref().is_some_and(|c| c.on);
        if self.classic_on && was != c.on {
            self.volume.update(cx, |v, cx| v.set_off(!c.on, cx));
        }
        let volumes = [0, 1, 2, 3].map(|i| c.speakers.get(i).and_then(|s| s.volume).filter(|_| c.on));
        self.classic_levels.update(cx, |l, cx| l.set_status(volumes, &c.config, cx));
        if self.classic.as_ref() != Some(&c) {
            self.classic = Some(c);
            cx.notify();
        }
    }

    fn classic_live(&self) -> bool {
        self.classic_on && self.classic.as_ref().is_some_and(|c| c.on)
    }

    /// The classic configuration changed here: kept by the core
    fn classic_set(&mut self, patch: impl FnOnce(&mut ClassicConfig), cx: &mut Context<Self>) {
        let Some(st) = self.classic.as_mut() else { return };
        patch(&mut st.config);
        st.config.front.resize(2, String::new());
        st.config.rear.resize(2, String::new());
        st.config.enabled = self.classic_on;
        app::send(Method::ClassicSave { config: st.config.clone() }, cx);
        cx.notify();
    }

    fn classic_start_stop(&mut self, cx: &mut Context<Self>) {
        let request = if self.classic_live() {
            Method::ClassicStop
        } else {
            let Some(st) = self.classic.as_ref() else { return };
            let sent = self.params_of(&self.session.read(cx).choices.source, cx);
            Method::ClassicStart {
                config: st.config.clone(),
                source: sent.source,
                source_id: sent.source_id,
                source_name: sent.source_name,
                // Start the four speakers and Windows at the master slider;
                // while nobody set it, each keeps its own volume
                volume: self.volume.read(cx).chosen(),
            }
        };
        self.classic_asking = true;
        cx.notify();
        let task = app::run(app::request::<serde_json::Value>(request, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            task.await;
            let next = this.update(cx, |this, cx| {
                this.classic_asking = false;
                cx.notify();
                app::request::<ClassicStatus>(Method::ClassicStatus { wake: true }, cx)
            });
            if let Ok(t) = next
                && let Ok(c) = t.await
            {
                let _ = this.update(cx, |this, cx| this.take_classic(c, cx));
            }
        })
        .detach();
    }

    /// Windows' output and recording devices; their names are kept for a
    /// chosen one that disappears
    fn read_devices(&mut self, cx: &mut Context<Self>) {
        let outputs = app::request::<Vec<AudioDevice>>(Method::AudioDevices, cx);
        let inputs = app::request::<Vec<AudioDevice>>(Method::AudioInputDevices, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outputs = outputs.await.ok();
            let inputs = inputs.await.ok();
            // After the lists: reading them has the core follow the devices
            let Ok(last) = this.update(cx, |_, cx| app::request::<Option<Method>>(Method::AuracastLastStart, cx))
            else {
                return;
            };
            let last = last.await.ok().flatten().as_ref().and_then(Source::from_start);
            let _ = this.update(cx, |this, cx| {
                this.session.update(cx, |s, _| {
                    for d in outputs.iter().chain(inputs.iter()).flatten() {
                        s.names.insert(d.id.clone(), d.name.clone());
                    }
                });
                if let Some(list) = outputs {
                    this.outputs = list;
                }
                if let Some(list) = inputs {
                    this.inputs = list;
                }
                if let Some(now) = last {
                    this.follow_device(now, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The last broadcast's source is `now` in the core: the form follows
    /// its device to a new ID ([`followed_source`])
    fn follow_device(&mut self, now: Source, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        let before = s.core_source.as_ref();
        let followed = before.and_then(|b| followed_source(&s.choices.source, b, &now, &self.outputs, &self.inputs));
        self.session.update(cx, |s, _| s.core_source = Some(now));
        if let Some(source) = followed {
            self.set(cx, |c| c.source = source);
        }
    }

    /// The core keeps "follow" between broadcasts and windows: the switch shows it
    fn read_follow(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<bool>(Method::AuracastFollowVolume, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Ok(follow) = task.await {
                let _ = this.update(cx, |this, cx| this.set(cx, |c| c.follow = follow));
            }
        })
        .detach();
    }

    /// The source as the core takes it
    fn params_of(&self, source: &Source, cx: &App) -> SourceParams {
        source_params(source, &self.outputs, &self.inputs, &self.session.read(cx).names)
    }

    fn set(&mut self, cx: &mut Context<Self>, patch: impl FnOnce(&mut Choices)) {
        self.session.update(cx, |s, cx| {
            patch(&mut s.choices);
            cx.notify();
        });
    }

    /// The mixer shows with a matrix, its fronts' EQ and width without; it
    /// reads its state again when the rear or the broadcast's state changes
    fn sync_mixer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.core.read(cx).snap().is_none() {
            return;
        }
        let st = self.stream(cx);
        let s = self.session.read(cx);
        let live = s.s.live(&st);
        let rear = !s.choices.matrix() || s.choices.rear != PairMode::Off;
        let props = if self.classic_on {
            // Classic surround: 4.0, the fronts here and the rear there
            (true, ipc::AuracastSub::None, self.classic_live())
        } else if s.choices.mixed() {
            (rear, s.choices.sub(), live && !s.s.asking)
        } else {
            (false, ipc::AuracastSub::None, false)
        };
        self.mixer.update(cx, |m, cx| m.set_props(props, window, cx));
        // Classic surround: the stream's volume here moves all four
        let on = live || self.classic_live();
        self.volume.update(cx, |v, cx| v.set_off(!on, cx));
        cx.notify();
    }

    fn start_stop(&mut self, cx: &mut Context<Self>) {
        if self.classic_on {
            self.classic_start_stop(cx);
            return;
        }
        let st = self.stream(cx);
        let session = self.session.clone();
        if session.read(cx).s.live(&st) {
            let task = app::run(app::request::<serde_json::Value>(Method::StreamStop, cx), cx);
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                task.await;
                session.update(cx, |s, cx| {
                    s.s.mine = false;
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let source = session.read(cx).choices.source.clone();
        let sent = self.params_of(&source, cx);
        let request = session.update(cx, |s, cx| {
            s.s.asking = true;
            s.s.failed = None;
            s.s.on_air = false;
            s.s.mine = true;
            cx.notify();
            s.choices.start_request(sent)
        });
        // At the level set on the slider
        let mut request = request;
        if let Method::StreamStartBroadcast { volume, .. } = &mut request {
            *volume = self.volume.read(cx).preset();
        }
        let task = app::run(app::request::<serde_json::Value>(request, cx), cx);
        let core = self.core.clone();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let ok = task.await.is_some();
            session.update(cx, |s, cx| {
                if ok {
                    s.core_source = Some(source);
                } else {
                    s.s.mine = false;
                }
                s.s.asking = false;
                if let Some(st) = stream_of(&core, cx) {
                    s.s.follow(&st);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Quick restart: the running broadcast is set up again in place, with no
    /// change (auracast.restart, like set_quality) — a 5.1-on-two-adapters
    /// re-syncs its front and rear BIGs without dropping the receivers' links,
    /// to clear the drift a long wait left between the two broadcasts.
    fn restart(&mut self, cx: &mut Context<Self>) {
        let st = self.stream(cx);
        if self.classic_on || !self.session.read(cx).s.live(&st) {
            return;
        }
        let method = if self.restart_both && self.session.read(cx).choices.two_halves() {
            Method::AuracastRestartBoth
        } else {
            Method::AuracastRestart
        };
        let task = app::run(app::request::<bool>(method, cx), cx);
        cx.spawn(async move |_, _cx: &mut AsyncApp| {
            let _ = task.await;
        })
        .detach();
    }

    /// The quality or the latency (`patch`): the running broadcast takes it
    /// in place (auracast.set_quality); not taken (a start or stop under
    /// way), the choice goes back
    fn change_quality(&mut self, patch: Box<dyn FnOnce(&mut Choices)>, cx: &mut Context<Self>) {
        let before = self.session.read(cx).choices.clone();
        self.set(cx, patch);
        let st = self.stream(cx);
        let s = self.session.read(cx);
        if !s.s.live(&st) || s.choices.quality_request() == before.quality_request() {
            return;
        }
        let task = app::run(app::request::<bool>(s.choices.quality_request(), cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if task.await.unwrap_or(false) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.set(cx, |c| {
                    (c.quality, c.latency) = (before.quality, before.latency);
                    (c.front_quality, c.rear_quality) = (before.front_quality, before.rear_quality);
                });
            });
        })
        .detach();
    }

    /// The source: the running broadcast switches to it in place
    fn change_source(&mut self, source: Source, cx: &mut Context<Self>) {
        let before = self.session.read(cx).choices.source.clone();
        let chosen = source.clone();
        self.set(cx, |c| c.source = chosen);
        let st = self.stream(cx);
        if !self.session.read(cx).s.live(&st) {
            return;
        }
        let sent = self.params_of(&source, cx);
        let sent_before = self.params_of(&before, cx);
        let task = app::run(app::request::<bool>(sent.set_source_request(), cx), cx);
        self.settle = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let taken = task.await.unwrap_or(false);
            if !taken {
                // Not taken (a start or stop under way): the broadcast keeps its source
                let _ = this.update(cx, |this, cx| {
                    if this.session.read(cx).choices.source == source {
                        this.set(cx, |c| c.source = before);
                    }
                });
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.session.update(cx, |s, _| s.core_source = Some(source.clone()));
            });
            // A source that cannot be captured: the broadcast goes on with
            // the one before, which its stream info then still names
            cx.background_executor().timer(Duration::from_millis(SOURCE_SETTLE_MS)).await;
            let _ = this.update(cx, |this, cx| {
                let st = this.stream(cx);
                let s = this.session.read(cx);
                let info = st.info.as_ref().and_then(|i| i.source.as_ref());
                let back = settled_source(
                    s.s.live(&st),
                    &s.choices.source,
                    (&source, &sent),
                    (&before, &sent_before),
                    info,
                    &this.outputs,
                    &this.inputs,
                );
                if let Some(back) = back {
                    this.set(cx, |c| c.source = back);
                }
            });
        }));
    }

    /// The broadcast's source changed from elsewhere (the measurements'
    /// test signal and back): the choice shows what plays
    fn follow_source(&mut self, cx: &mut Context<Self>) {
        let st = self.stream(cx);
        let live = self.session.read(cx).s.live(&st);
        let info = st.info.as_ref().and_then(|i| i.source.clone()).filter(|_| live);
        if info == self.seen_source {
            return;
        }
        self.seen_source = info.clone();
        if let Some(playing) = source_of_info(info.as_ref(), &self.outputs, &self.inputs)
            && playing != self.session.read(cx).choices.source
        {
            self.set(cx, |c| c.source = playing);
        }
    }

    /// Follow the Windows volume: kept for the next broadcast, taken by the running one
    fn change_follow(&mut self, follow: bool, cx: &mut Context<Self>) {
        self.set(cx, |c| c.follow = follow);
        app::send(Method::AuracastSetFollowVolume { follow }, cx);
    }
}

/// A line with its label and a few choices side by side
fn choice<T: Clone + PartialEq + 'static>(
    id: &'static str,
    label: String,
    value: &T,
    disabled: bool,
    options: Vec<(T, String)>,
    on_change: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    ui::row().child(div().child(label)).child(ui::segmented(
        id,
        value,
        options.into_iter().map(|(v, l)| Choice::new(v, l).disabled(disabled)).collect(),
        on_change,
    ))
}

/// A pair of matrix outputs: how it is sent, and its rate
#[allow(clippy::too_many_arguments)]
fn pair_row(
    id: &'static str,
    label: String,
    mode: PairMode,
    rate: Quality,
    disabled: bool,
    rate_disabled: bool,
    on_mode: impl Fn(&PairMode, &mut Window, &mut App) + 'static,
    on_rate: impl Fn(&Quality, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let modes = [
        (PairMode::Stereo, "ui.dev.auracast_pair_stereo"),
        (PairMode::Separate, "ui.dev.auracast_pair_separate"),
        (PairMode::Subgroups, "ui.dev.auracast_pair_subgroups"),
        (PairMode::Off, "ui.dev.auracast_pair_off"),
    ];
    ui::row().child(div().child(label)).child(
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(theme::S2)
            .child(ui::segmented(
                SharedString::from(format!("{id}-mode")),
                &mode,
                modes.into_iter().map(|(v, k)| Choice::new(v, t(k)).disabled(disabled)).collect(),
                on_mode,
            ))
            .child(ui::select_labelled(
                SharedString::from(format!("{id}-rate")),
                t("ui.dev.auracast_quality"),
                &rate,
                quality_choices(),
                rate_disabled || mode == PairMode::Off,
                on_rate,
            )),
    )
}

/// The latencies, each with its presentation delay
fn latency_choices() -> Vec<Choice<Latency>> {
    Latency::ALL
        .into_iter()
        .map(|l| {
            let name = match l {
                Latency::Normal => t("ui.dev.auracast_latency_normal"),
                Latency::Low => t("ui.dev.auracast_latency_low"),
                Latency::Lowest => t("ui.dev.auracast_latency_lowest"),
            };
            Choice::new(l, format!("{name} ({})", t!("ui.dev.auracast_ms", l.delay_ms())))
        })
        .collect()
}

/// The broadcast configurations, each with its rate and bitrate per channel
fn quality_choices() -> Vec<Choice<Quality>> {
    Quality::ALL
        .into_iter()
        .map(|q| {
            let name = match q {
                Quality::Hq124 => t("ui.dev.auracast_hq124"),
                Quality::Hq => t("ui.dev.auracast_hq"),
                Quality::Hq80 => t("ui.dev.auracast_hq80"),
                Quality::Mq => t("ui.dev.auracast_mq"),
                Quality::Sq => t("ui.dev.auracast_sq"),
                Quality::Lq => t("ui.dev.auracast_lq"),
            };
            Choice::new(q, format!("{name} · {}", t!("ui.dev.auracast_kbps", q.kbps())))
        })
        .collect()
}

impl Render for Auracast {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.classic_reload) {
            self.mixer.update(cx, |m, cx| m.reload(window, cx));
        }
        let p = *cx.palette();
        let st = self.stream(cx);
        let Some(snap) = self.core.read(cx).snap().cloned() else { return div().into_any_element() };
        let (c, s) = {
            let x = self.session.read(cx);
            (x.choices.clone(), x.s.clone())
        };
        let classic_on = self.classic_on;
        let live = if classic_on { self.classic_live() } else { s.live(&st) };
        let locked = s.locked(&st) || self.classic_live();
        let (name_error, code_error) = (c.name_error(), c.code_error());
        let session = self.session.downgrade();
        let set = move |patch: Box<dyn FnOnce(&mut Choices)>, cx: &mut App| {
            let _ = session.update(cx, |s, cx| {
                patch(&mut s.choices);
                cx.notify();
            });
        };
        let set = std::rc::Rc::new(set);
        // A row per place: its outputs, its receiver's list (the state of
        // the one chosen as its label while the broadcast runs), its
        // volume and buttons; a set's other earbuds under it
        let rows = self.receiver_rows(&c, locked, live, &set);
        let allowed = snap.settings.dev_debug.auracast_control_receivers.clone();
        let apart = snap.settings.dev_debug.auracast_set_volume_apart;
        let sync = snap.settings.dev_debug.auracast_sync_master_volume;
        let wait = snap.settings.dev_debug.auracast_wait_channels.clone();
        let waiting = self.waiting.clone();
        // Hold the master slider within the limit of what it sets, so its
        // thumb cannot move past it: the classic speakers' or the broadcast's
        let limit = if classic_on { snap.settings.volume_limit } else { snap.settings.dev_debug.auracast_volume_limit };
        self.volume.update(cx, |v, cx| v.set_max_percent(limit.unwrap_or(100).into(), cx));
        self.rx_list.update(cx, |l, cx| {
            l.set_apart(apart, cx);
            l.set_sync(sync, cx);
            l.set(rows, live, cx);
            l.set_allowed(&allowed, cx);
            l.set_wait(&wait, cx);
            l.set_waiting(&waiting, cx);
        });

        let start = ui::button(
            "auracast-start",
            if live { t("receiver.stop") } else { t("receiver.start") },
            if live { ButtonKind::Danger } else { ButtonKind::Strong },
        )
        .icon(icon(if live { IconName::Stop } else { IconName::Play }))
        .loading(if classic_on { self.classic_asking } else { s.asking })
        .disabled(if classic_on { !live && !self.classic_ready() } else { c.start_disabled(live) })
        .on_click(cx.listener(|this, _, _, cx| this.start_stop(cx)));

        // Quick restart beside Stop: set the running broadcast up again in
        // place. The "restart both" check sets the rear up again too (5.1 on
        // two adapters), re-aligning both; off, only the front is.
        // The front is still held for a hand-tuned rear (the gate): restart
        // does nothing for a front that has not started, and "restart both"
        // would interrupt the subwoofer while it is being tuned — so it waits
        let waiting_front = !self.waiting.is_empty();
        let restart = (live && !classic_on).then(|| {
            let this = cx.entity().downgrade();
            let both = self.restart_both;
            div()
                .flex()
                .items_center()
                .gap(theme::S2)
                .child(
                    ui::button("auracast-restart", t("ui.dev.auracast_restart"), ButtonKind::Default)
                        .icon(icon(IconName::ArrowReset))
                        .loading(s.asking)
                        .disabled(waiting_front)
                        .tooltip(t("ui.dev.auracast_restart_hint"))
                        .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                )
                .children(c.two_halves().then(|| {
                    ui::check(
                        "auracast-restart-both",
                        t("ui.dev.auracast_restart_both"),
                        both,
                        s.asking || waiting_front,
                        move |v: &bool, _, cx| {
                            let v = *v;
                            let _ = this.update(cx, |this, cx| {
                                this.restart_both = v;
                                cx.notify();
                            });
                        },
                    )
                }))
        });
        let action = div().flex().items_center().gap(theme::S2).children(restart).child(start);

        // The adapter the broadcast goes on: offered while several adapters
        // are on WinUSB, or while one is chosen (to go back to the current one)
        let chosen = snap.settings.auracast_adapter_id.clone();
        let adapters = &snap.adapter.adapters;
        let target_adapter = if chosen.trim().is_empty() {
            adapters
                .iter()
                .find(|a| is_active_adapter(a, snap.adapter.active.as_ref(), snap.adapter.active_instance.as_deref()))
        } else {
            adapters.iter().find(|a| a.instance_id.eq_ignore_ascii_case(chosen.trim()))
        };
        let iso_unsupported = target_adapter.filter(|a| a.le_audio == Some(false));
        let adapter = show_adapter(adapters, &chosen).then(|| {
            let (value, options) = auracast_adapter_choices(adapters, &chosen, &snap.settings.adapter_labels);
            ui::cell(
                t("ui.dev.auracast_adapter"),
                None,
                ui::select_wide(
                    "auracast-adapter",
                    t("ui.dev.auracast_adapter"),
                    &value,
                    options.into_iter().map(|(v, l)| Choice::new(v, l)).collect(),
                    locked,
                    |v: &String, _, cx| {
                        let v = v.clone();
                        app::save_settings(move |s| s.auracast_adapter_id = v, cx);
                    },
                ),
                cx,
            )
            .w(ui::CELL_COLUMN)
        });
        // The adapter the receivers are reached through: a second one keeps
        // the broadcast's air free and reaches receivers it cannot
        let assist_chosen = snap.settings.auracast_assist_adapter_id.clone();
        let assist_adapter = show_adapter(adapters, &assist_chosen).then(|| {
            let (value, mut options) =
                auracast_assist_adapter_choices(adapters, &assist_chosen, &snap.settings.adapter_labels);
            // Classic surround: the rear needs an adapter of its own, not
            // the fronts' (the main one)
            if classic_on {
                let main = snap.settings.adapter_id.trim();
                options.retain(|(v, _)| !v.is_empty() && !(v.eq_ignore_ascii_case(main) && v != &value));
            }
            // Classic surround: the rear's adapter
            let (label, hint) = if classic_on {
                ("ui.dev.classic_rear_adapter", None)
            } else {
                ("ui.dev.auracast_assist_adapter", Some("ui.dev.auracast_assist_adapter_hint"))
            };
            let select = ui::select_wide(
                "auracast-assist-adapter",
                t(label),
                &value,
                options.into_iter().map(|(v, l)| Choice::new(v, l)).collect(),
                locked,
                |v: &String, _, cx| {
                    let v = v.clone();
                    app::save_settings(move |s| s.auracast_assist_adapter_id = v, cx);
                },
            );
            ui::cell(
                t(label),
                None,
                // A column, as the cell's own: the wide list fills it
                div()
                    .id("auracast-assist-adapter-cell")
                    .flex()
                    .flex_col()
                    .when_some(hint, |d, h: &str| d.tooltip(crate::ui::stream::tip(t(h))))
                    .child(select),
                cx,
            )
            .w(ui::CELL_COLUMN)
        });

        let status = s.status(&st).map(|(text, bad)| {
            let summary =
                live.then(|| st.info.as_ref().and_then(|i| i.le.as_ref()).map(|l| l.summary.clone())).flatten();
            div()
                .flex()
                .flex_col()
                .gap(theme::S1)
                .when(bad, |d| d.text_color(p.bad_text))
                .child(text)
                .when_some(summary.filter(|x| !x.is_empty()), |d, sum| d.child(ui::muted(sum, cx)))
        });

        let (this_q, this_l) = (cx.entity().downgrade(), cx.entity().downgrade());
        let quality_locked = s.quality_locked(&st);
        let set_ch = set.clone();
        let sources = {
            let names = &self.session.read(cx).names;
            let received = ui_model::view::developer::a2dp_sink(&snap.settings);
            source_options(&c.source, &self.outputs, &self.inputs, names, received)
                .into_iter()
                .map(|o| {
                    let choice = Choice::new(o.value, o.label);
                    match o.group {
                        Some(g) => choice.group(g),
                        None => choice,
                    }
                })
                .collect()
        };
        let this = cx.entity().downgrade();
        let this_follow = this.clone();
        let title = if classic_on { t("ui.dev.classic_on") } else { t("ui.dev.auracast") };
        let form = ui::section(title, Some(action.into_any_element()), cx)
            .when_some(iso_unsupported, |d, a| {
                d.child(ui::banner(
                    crate::ui::BannerKind::Warn,
                    Some(t("ui.dev.auracast_no_iso").into()),
                    Some(
                        div()
                            .child(t!("ui.dev.auracast_no_iso_hint", adapter_title(a, &snap.settings)))
                            .into_any_element(),
                    ),
                    None,
                    None,
                    cx,
                ))
            })
            // Where it goes: the adapter, the name and the password
            .child(ui::setting_cells(cx).when(!classic_on, |d| d.children(adapter)).children(assist_adapter).when(
                !classic_on,
                |d| {
                    d.child(
                        ui::cell(
                            t("ui.dev.auracast_name"),
                            name_error.map(Into::into),
                            Input::new(&self.name).aria_label(t("ui.dev.auracast_name")).disabled(locked).w_full(),
                            cx,
                        )
                        .w(ui::CELL_COLUMN),
                    )
                    .child(
                        ui::cell(
                            t("ui.dev.auracast_code"),
                            code_error.map(Into::into),
                            Input::new(&self.code).aria_label(t("ui.dev.auracast_code")).disabled(locked).w_full(),
                            cx,
                        )
                        .w(ui::CELL_COLUMN),
                    )
                },
            ))
            // How it sounds: the quality, the latency and the channels
            .child(
                ui::setting_cells(cx)
                    .when(!classic_on, |d| {
                        d.child(
                            ui::cell(
                                t("ui.dev.auracast_quality"),
                                None,
                                ui::select_wide(
                                    "auracast-quality",
                                    t("ui.dev.auracast_quality"),
                                    &c.quality,
                                    quality_choices(),
                                    quality_locked || c.matrix(),
                                    move |v: &Quality, _, cx| {
                                        let v = *v;
                                        let _ = this_q.update(cx, |this, cx| {
                                            this.change_quality(Box::new(move |c| c.quality = v), cx)
                                        });
                                    },
                                ),
                                cx,
                            )
                            .w(ui::CELL_COLUMN),
                        )
                    })
                    .when(!classic_on && c.two_halves(), |d| {
                        let this = cx.entity().downgrade();
                        d.child(
                            ui::cell(
                                t(c.single.second_quality_key()),
                                None,
                                ui::select_wide(
                                    "auracast-rear-quality",
                                    t(c.single.second_quality_key()),
                                    &c.rear_quality,
                                    quality_choices(),
                                    quality_locked,
                                    move |v: &Quality, _, cx| {
                                        let v = *v;
                                        let _ = this.update(cx, |this, cx| {
                                            this.change_quality(Box::new(move |c| c.rear_quality = v), cx)
                                        });
                                    },
                                ),
                                cx,
                            )
                            .w(ui::CELL_COLUMN),
                        )
                    })
                    .when(!classic_on, |d| {
                        d.child(
                            ui::cell(
                                t("ui.dev.auracast_latency"),
                                None,
                                ui::select_wide(
                                    "auracast-latency",
                                    t("ui.dev.auracast_latency"),
                                    &c.latency,
                                    latency_choices(),
                                    quality_locked,
                                    move |v: &Latency, _, cx| {
                                        let v = *v;
                                        let _ = this_l.update(cx, |this, cx| {
                                            this.change_quality(Box::new(move |c| c.latency = v), cx)
                                        });
                                    },
                                ),
                                cx,
                            )
                            .w(ui::CELL_COLUMN),
                        )
                        .child(ui::cell(
                            t("ui.dev.auracast_channels"),
                            None,
                            ui::segmented(
                                "auracast-channels",
                                &c.channels,
                                [
                                    (Channels::Stereo, t("ui.dev.auracast_stereo")),
                                    (Channels::Mono, t("ui.dev.auracast_mono")),
                                    (Channels::Split, t("ui.dev.auracast_split")),
                                    (Channels::Matrix, t("ui.dev.auracast_matrix")),
                                    (Channels::Single, t("ui.dev.auracast_single")),
                                ]
                                .into_iter()
                                .map(|(v, l)| Choice::new(v, l).disabled(locked))
                                .collect(),
                                move |v: &Channels, _, cx| {
                                    let v = *v;
                                    set_ch(Box::new(move |c| c.set_channels(v)), cx);
                                },
                            ),
                            cx,
                        ))
                    })
                    .when(!classic_on && c.channels == Channels::Single, |d| {
                        let set_single = set.clone();
                        d.child(ui::cell(
                            t("ui.dev.auracast_single_layout"),
                            None,
                            ui::select_labelled(
                                "auracast-single",
                                t("ui.dev.auracast_single_layout"),
                                &c.single,
                                SingleLayout::ALL.into_iter().map(|v| Choice::new(v, t(v.label_key()))).collect(),
                                locked,
                                move |v: &SingleLayout, _, cx| {
                                    let v = *v;
                                    set_single(Box::new(move |c| c.single = v), cx);
                                },
                            ),
                            cx,
                        ))
                    })
                    .child({
                        let this = cx.entity().downgrade();
                        ui::cell(
                            t("ui.dev.classic_on"),
                            None,
                            div()
                                .id("auracast-classic")
                                .tooltip(crate::ui::stream::tip(t("ui.dev.classic_hint")))
                                .child(ui::check(
                                    "auracast-classic-check",
                                    t("ui.state_on"),
                                    classic_on,
                                    live || s.live(&st),
                                    move |v: &bool, window, cx| {
                                        let v = *v;
                                        let _ = this.update(cx, |this, cx| {
                                            this.classic_on = v;
                                            this.classic_set(|_| {}, cx);
                                            this.sync_mixer(window, cx);
                                        });
                                    },
                                )),
                            cx,
                        )
                    })
                    .when(!classic_on && c.channels == Channels::Split, |d| {
                        let set_located = set.clone();
                        d.child(ui::cell(
                            t("ui.dev.auracast_split_located"),
                            None,
                            ui::check(
                                "auracast-split-located",
                                t("ui.state_on"),
                                c.split_located,
                                locked,
                                move |v: &bool, _, cx| {
                                    let v = *v;
                                    set_located(Box::new(move |c| c.split_located = v), cx);
                                },
                            ),
                            cx,
                        ))
                    }),
            )
            // What it plays and how loud
            .child(
                ui::setting_cells(cx)
                    .child(
                        ui::cell(
                            t("receiver.source"),
                            None,
                            ui::select_wide(
                                "auracast-source",
                                t("receiver.source"),
                                &c.source,
                                sources,
                                s.source_locked(&st),
                                move |v: &Source, _, cx| {
                                    let v = v.clone();
                                    let _ = this.update(cx, |this, cx| this.change_source(v, cx));
                                },
                            ),
                            cx,
                        )
                        .w(ui::CELL_COLUMN),
                    )
                    .child(
                        ui::cell(t("ui.dev.auracast_volume"), None, div().w_full().child(self.volume.clone()), cx)
                            .w(ui::CELL_COLUMN),
                    )
                    .when(classic_on, |d| {
                        // Classic surround: the "Sync with Windows" toggle sits
                        // by the master slider, like the Auracast toggles below
                        let cls = self.classic.clone().unwrap_or_default();
                        d.child(ui::cell(
                            t("ui.dev.auracast_volume_limit"),
                            None,
                            div().child(crate::ui::stream::volume_limit("classic-volume-limit", &snap.settings, true)),
                            cx,
                        ))
                        .child(ui::cell(
                            t("ui.dev.classic_master_sync_windows"),
                            None,
                            self.master_sync_row(&cls, cx),
                            cx,
                        ))
                    })
                    .when(!classic_on, |d| {
                        // A safety ceiling for the overall Auracast volume,
                        // by the master slider; always in force, every mode
                        let limit = snap.settings.dev_debug.auracast_volume_limit.unwrap_or(100);
                        let limit_choices: Vec<_> =
                            (0..=10).rev().map(|i| Choice::new((i * 10) as u8, format!("{}%", i * 10))).collect();
                        d.child(ui::cell(
                            t("ui.dev.auracast_volume_limit"),
                            None,
                            div().child(ui::select_wide(
                                "auracast-volume-limit-sel",
                                t("ui.dev.auracast_volume_limit"),
                                &limit,
                                limit_choices,
                                false,
                                |v: &u8, _, cx| {
                                    let v = *v;
                                    app::save_settings(
                                        move |s| s.dev_debug.auracast_volume_limit = (v < 100).then_some(v),
                                        cx,
                                    );
                                },
                            )),
                            cx,
                        ))
                        .child(ui::cell(
                            t("ui.dev.auracast_sync_master_volume"),
                            None,
                            div()
                                .id("auracast-sync-volume")
                                .tooltip(crate::ui::stream::tip(t("ui.dev.auracast_sync_master_volume_hint")))
                                .child(ui::check(
                                    "auracast-sync-volume-check",
                                    t("ui.state_on"),
                                    snap.settings.dev_debug.auracast_sync_master_volume,
                                    false,
                                    |v: &bool, _, cx| {
                                        let v = *v;
                                        app::save_settings(move |s| s.dev_debug.auracast_sync_master_volume = v, cx);
                                    },
                                )),
                            cx,
                        ))
                        .child(ui::cell(
                            t("ui.dev.auracast_follow"),
                            None,
                            ui::check(
                                "auracast-follow",
                                t("ui.state_on"),
                                c.follow && followable(&c.source),
                                !followable(&c.source),
                                move |v: &bool, _, cx| {
                                    let v = *v;
                                    let _ = this_follow.update(cx, |this, cx| this.change_follow(v, cx));
                                },
                            )
                            .tooltip(t("ui.dev.auracast_follow_hint")),
                            cx,
                        ))
                    }),
            )
            .when(!classic_on, |d| d.children(status));

        let receivers = if classic_on {
            self.classic_section(&snap, cx).into_any_element()
        } else {
            self.receivers_section(&c, locked, &snap.settings.dev_debug, &set, cx).into_any_element()
        };

        let mixer = (c.mixed() || classic_on).then(|| {
            let bigs = c.bigs();
            let (set_fm, set_rm) = (set.clone(), set.clone());
            let (this_fr, this_rr) = (cx.entity().downgrade(), cx.entity().downgrade());
            // The rates change while it streams (auracast.set_quality), the
            // pairs' modes need a new broadcast
            let rate_locked = s.quality_locked(&st);
            let pairs: Vec<AnyElement> = vec![
                pair_row(
                    "auracast-front",
                    t("ui.dev.auracast_front"),
                    c.front,
                    c.front_quality,
                    locked,
                    rate_locked,
                    move |v, _, cx| {
                        let v = *v;
                        set_fm(Box::new(move |c| c.front = v), cx);
                    },
                    move |v, _, cx| {
                        let v = *v;
                        let _ = this_fr
                            .update(cx, |this, cx| this.change_quality(Box::new(move |c| c.front_quality = v), cx));
                    },
                )
                .into_any_element(),
                pair_row(
                    "auracast-rear",
                    t("ui.dev.auracast_rear"),
                    c.rear,
                    c.rear_quality,
                    locked,
                    rate_locked,
                    move |v, _, cx| {
                        let v = *v;
                        set_rm(Box::new(move |c| c.rear = v), cx);
                    },
                    move |v, _, cx| {
                        let v = *v;
                        let _ = this_rr
                            .update(cx, |this, cx| this.change_quality(Box::new(move |c| c.rear_quality = v), cx));
                    },
                )
                .into_any_element(),
            ];
            let mut children = if c.matrix() && !classic_on { pairs } else { Vec::new() };
            children.push(ui::hint(t("ui.dev.auracast_speakers_hint"), cx).into_any_element());
            if c.matrix() && bigs == 0 {
                children
                    .push(ui::hint(t("ui.dev.auracast_pairs_off_hint"), cx).text_color(p.bad_text).into_any_element());
            }
            if bigs > MAX_BIGS {
                children.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::S1)
                        .text_size(theme::FS_SMALL)
                        .text_color(p.warn_text)
                        .child(t!("ui.dev.auracast_bigs_hint", bigs, MAX_BIGS))
                        .into_any_element(),
                );
            }
            self.mixer.update(cx, |m, cx| m.section(children, cx))
        });
        // Without a matrix: the fronts' EQ and width after the downmix
        let mono = c.channels == Channels::Mono;
        let mixed = c.mixed() || classic_on;
        let plain = (!mixed).then(|| self.mixer.update(cx, |m, cx| m.plain_section(mono, cx)));
        let plain_chain = (!mixed).then_some(mono);
        // The signal chain above the mixer, while it shows
        let chain = self.mixer.read(cx).state().cloned().map(|st| {
            ui::section(t("ui.dev.chain"), None, cx)
                .child(ui::hint(
                    t(if plain_chain.is_some() { "ui.dev.chain_hint" } else { "ui.dev.chain_auracast_hint" }),
                    cx,
                ))
                .child(ui::signal_chain::auracast_chain(&st, self.mixer.downgrade(), plain_chain, cx))
        });

        div()
            .flex()
            .flex_col()
            .gap(theme::S4)
            .child(ui::hint(t("ui.dev.auracast_intro"), cx))
            .child(form)
            .child(receivers)
            .children(chain)
            .children(mixer.flatten())
            .children(plain.flatten())
            .into_any_element()
    }
}

impl Auracast {
    /// Four speakers chosen, the second adapter's core up
    fn classic_ready(&self) -> bool {
        self.classic.as_ref().is_some_and(|c| {
            // A stereo side needs its left one only
            let chosen = |v: &Vec<String>, stereo: bool| {
                v.iter().take(if stereo { 1 } else { 2 }).filter(|a| !a.is_empty()).count()
                    == if stereo { 1 } else { 2 }
            };
            (c.rear == "up" || c.config.rear_here())
                && chosen(&c.config.front, c.config.front_stereo)
                && chosen(&c.config.rear, c.config.rear_stereo)
                && !self.classic_asking
        })
    }

    /// Classic surround: the four speakers, the second adapter, the shifts
    fn classic_section(&self, snap: &ipc::Snapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let st = self.classic.clone().unwrap_or_default();
        let locked = st.on || self.classic_asking;
        let none = Choice::new(String::new(), t("ui.dev.classic_none"));
        let named = |a: &str, n: &str| if n.trim().is_empty() { a.to_string() } else { n.to_string() };
        // The name the main saved list (Codecs / Audio Devices) knows for an
        // address, so the rear adapter's own list and the scan show the same
        // names; else the name given here, else the address
        let main_name = |a: &str, n: &str| {
            snap.devices
                .iter()
                .find(|d| d.saved && d.address.eq_ignore_ascii_case(a))
                .map(|d| d.name.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| named(a, n))
        };
        // Classic surround plays A2DP, so the classic (not LE Audio) side. The
        // full list: saved classic speakers plus any a scan found (rssi), so
        // one not paired yet can still be picked and pairs on its first
        // connection.
        let speakers_here = || {
            snap.devices
                .iter()
                .filter(|d| !d.le_audio && d.audio && (d.saved || d.rssi.is_some()))
                .map(|d| (d.address.as_str(), d.name.as_str()))
        };
        let front = crate::ui::classic_speakers::choices(speakers_here());
        // The rear's stereo device on this adapter: from this adapter's
        let here = st.config.rear_here();
        // The full list to choose a rear speaker from: any the second adapter
        // saved or found itself, plus the speakers the fronts offer. One not
        // paired on that adapter yet pairs on its first connection.
        let rear = if here {
            front.clone()
        } else {
            // Named as on the main saved list, else as on the second adapter
            let saved = snap.devices.iter().filter(|d| !d.le_audio && d.audio && d.saved);
            let saved = saved.map(|d| (d.address.as_str(), d.name.as_str()));
            let there = st.rear_devices.iter().chain(&st.rear_found).map(|d| (d.address.as_str(), d.name.as_str()));
            crate::ui::classic_speakers::choices(saved.chain(there).chain(speakers_here()))
        };
        let pick = |id: &'static str,
                    label: &'static str,
                    list: &[(String, String)],
                    value: String,
                    set: fn(&mut ClassicConfig, String),
                    cx: &mut Context<Self>| {
            let mut choices = vec![none.clone()];
            choices.extend(list.iter().map(|(a, n)| Choice::new(a.clone(), n.clone())));
            if !value.is_empty() && !list.iter().any(|(a, _)| *a == value) {
                choices.push(Choice::new(value.clone(), value.clone()));
            }
            let this = cx.entity().downgrade();
            div().w(px(260.)).child(ui::select_wide(id, t(label), &value, choices, locked, move |v: &String, _, cx| {
                let v = v.clone();
                let _ = this.update(cx, |this, cx| this.classic_set(|c| set(c, v), cx));
            }))
        };
        let at = |v: &Vec<String>, i: usize| v.get(i).cloned().unwrap_or_default();
        // The codecs each pair's speakers are known to take (empty: not
        // known yet)
        let known = |addr: &str| -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for d in snap.devices.iter().filter(|d| !d.le_audio && d.address.eq_ignore_ascii_case(addr)) {
                for c in d.codecs.iter().chain(&d.codecs_on_request).chain(&d.codecs_assumed) {
                    out.push(c.to_lowercase());
                }
            }
            out
        };
        let rear_known = |addr: &str| -> Vec<String> {
            if here {
                return known(addr);
            }
            st.rear_devices
                .iter()
                .find(|d| d.address.eq_ignore_ascii_case(addr))
                .map(|d| d.codecs.clone())
                .unwrap_or_default()
        };
        let front_codecs: Vec<Vec<String>> =
            st.config.front.iter().filter(|a| !a.is_empty()).map(|a| known(a)).collect();
        let rear_codecs: Vec<Vec<String>> = st
            .config
            .rear
            .iter()
            .take(if st.config.rear_stereo { 1 } else { 2 })
            .filter(|a| !a.is_empty())
            .map(|a| rear_known(a))
            .collect();
        // Each pair's codec: SBC for two speakers on one adapter. While it
        // plays, a change starts that pair's stream again
        let on = st.on;
        let codec = |id: &'static str,
                     rear: bool,
                     value: String,
                     set: fn(&mut ClassicConfig, String),
                     cx: &mut Context<Self>| {
            // Only what both speakers of the pair take (all while neither
            // has connected yet); the one chosen stays
            let devices = if rear { &rear_codecs } else { &front_codecs };
            let choices = CLASSIC_CODECS
                .iter()
                .filter(|(k, _)| *k == value || classic_codec_ok(k, devices))
                .map(|(k, n)| Choice::new(k.to_string(), if *k == "auto" { t("codec.auto") } else { n.to_string() }))
                .collect();
            let this = cx.entity().downgrade();
            div().w(px(150.)).child(ui::select_wide(
                id,
                t("receiver.codec"),
                &value,
                choices,
                self.classic_asking,
                move |v: &String, _, cx| {
                    let v = v.clone();
                    if on {
                        let m = Method::ClassicCodec { rear, codec: v.clone() };
                        drop(app::run(app::request::<serde_json::Value>(m, cx), cx));
                    }
                    let _ = this.update(cx, |this, cx| this.classic_set(|c| set(c, v), cx));
                },
            ))
        };
        let front_codec =
            codec("classic-front-codec", false, st.config.front_codec().to_string(), |c, v| c.front_codec = v, cx);
        let rear_codec =
            codec("classic-rear-codec", true, st.config.rear_codec().to_string(), |c, v| c.rear_codec = v, cx);
        // A stereo side: one device, its left one's picker
        let (fs, rs) = (st.config.front_stereo, st.config.rear_stereo);
        let fl_label = if fs { "ui.dev.classic_front" } else { "ui.dev.classic_fl" };
        let rl_label = if rs { "ui.dev.classic_rear" } else { "ui.dev.classic_rl" };
        let fl = pick("classic-fl", fl_label, &front, at(&st.config.front, 0), |c, v| c.front[0] = v, cx);
        let fr = pick("classic-fr", "ui.dev.classic_fr", &front, at(&st.config.front, 1), |c, v| c.front[1] = v, cx);
        let rl = pick("classic-rl", rl_label, &rear, at(&st.config.rear, 0), |c, v| c.rear[0] = v, cx);
        let rr = pick("classic-rr", "ui.dev.classic_rr", &rear, at(&st.config.rear, 1), |c, v| c.rear[1] = v, cx);
        // Each speaker's row: its picker, its pair's codec (the left one's
        // row), its state and Reconnect, as the receivers' rows
        let mut pickers =
            [fl.into_any_element(), fr.into_any_element(), rl.into_any_element(), rr.into_any_element()].into_iter();
        let mut codecs =
            [Some(front_codec.into_any_element()), None, Some(rear_codec.into_any_element()), None].into_iter();
        let speaker_rows: Vec<_> = (0..4)
            .map(|i| {
                let picker = pickers.next().expect("four");
                let codec = codecs.next().expect("four").unwrap_or_else(|| div().w(px(150.)).into_any_element());
                // A stereo side's right channel: its left one's device
                if (i == 1 && fs) || (i == 3 && rs) {
                    return div()
                        .flex()
                        .items_center()
                        .gap(theme::S3)
                        .child(
                            div()
                                .flex_none()
                                .child(crate::ui::classic_speakers::say_button("classic", i, true, st.on, cx)),
                        )
                        .child(ui::muted(t("ui.dev.classic_same_device"), cx));
                }
                let state = st
                    .speakers
                    .get(i)
                    .filter(|_| st.on)
                    .map(|sp| crate::ui::classic_speakers::state_parts("classic-sp", i, sp, None, false, cx));
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S3)
                    .child(
                        div().flex_none().child(crate::ui::classic_speakers::say_button("classic", i, true, st.on, cx)),
                    )
                    .child(picker)
                    .child(codec)
                    .when_some(state, |d, (status, button)| {
                        d.child(div().w(px(360.)).flex().child(status)).child(button)
                    })
            })
            .collect();
        let state_key = match st.rear.as_str() {
            "starting" => "ui.dev.classic_state_starting",
            "up" => "ui.dev.classic_state_up",
            "failed" => "ui.dev.classic_state_failed",
            _ => "ui.dev.classic_state_off",
        };
        let mut state = t!("ui.dev.classic_rear_state", t(state_key));
        if let Some(d) = st.detail.as_ref().filter(|_| st.rear == "failed") {
            state = format!("{state}: {d}");
        }
        if let Some(s) = st.rear_stream.as_ref().filter(|_| st.on) {
            state = format!("{state} ({s})");
        }
        let no_adapter = snap.settings.auracast_assist_adapter_id.trim().is_empty()
            || snap.settings.auracast_assist_adapter_id.eq_ignore_ascii_case(&snap.settings.adapter_id);
        // The rear speakers are found and saved on the second adapter from
        // here; each pairs on its first connection
        let scanning = st.rear_scanning;
        let pair_rear = ui::button(
            "classic-find-rear",
            t(if scanning { "ui.dev.classic_find_rear_stop" } else { "ui.dev.classic_find_rear" }),
            ButtonKind::Default,
        )
        .disabled(st.rear != "up")
        .on_click(move |_, _, cx| {
            let inner = if scanning { Method::DeviceScanStop } else { Method::DeviceScan { seconds: 30 } };
            let m = Method::ClassicRear { method: Box::new(inner) };
            drop(app::run(app::request::<serde_json::Value>(m, cx), cx));
        });
        let found: Vec<_> = st
            .rear_found
            .iter()
            .filter(|_| scanning || self.rear_found_until.is_some_and(|t| std::time::Instant::now() < t))
            .enumerate()
            .map(|(n, d)| {
                let address = d.address.clone();
                // Prefer the name the main saved list knows (the scan's own otherwise)
                let name = main_name(&address, &d.name);
                let shown = if name == address { address.clone() } else { format!("{name} ({address})") };
                div().flex().items_center().gap(theme::S3).child(div().w(px(360.)).truncate().child(shown)).child(
                    ui::button(
                        gpui_kit::SharedString::from(format!("classic-add-rear-{n}")),
                        t("ui.dev.classic_add_rear"),
                        ButtonKind::Default,
                    )
                    .on_click(move |_, _, cx| {
                        let name = if name.trim().is_empty() { address.clone() } else { name.clone() };
                        let inner = Method::DeviceRename { address: address.clone(), name, le_audio: None };
                        let m = Method::ClassicRear { method: Box::new(inner) };
                        drop(app::run(app::request::<serde_json::Value>(m, cx), cx));
                    }),
                )
            })
            .collect();
        let recent = self.rear_found_until.is_some_and(|t| std::time::Instant::now() < t);
        let found = (scanning || (recent && !found.is_empty())).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(theme::S2)
                .child(ui::hint(t("ui.dev.classic_find_rear_hint"), cx))
                .children(found)
        });
        // The main speaker: its volume moves the others'
        let main_pick = {
            let this = cx.entity().downgrade();
            let value = match st.config.main_speaker() {
                Some(i) => ["fl", "fr", "rl", "rr"][i].to_string(),
                None => "none".to_string(),
            };
            let mut choices: Vec<Choice<String>> = crate::ui::classic_speakers::SPEAKERS
                .iter()
                .map(|s| Choice::new(s.to_lowercase(), s.to_string()))
                .collect();
            choices.push(Choice::new("none".to_string(), t("ui.dev.classic_main_none")));
            div()
                .id("classic-main")
                .tooltip(crate::ui::stream::tip(t("ui.dev.classic_main_hint")))
                .flex()
                .items_center()
                .gap(theme::S2)
                .child(t("ui.dev.classic_main"))
                .child(div().w(px(110.)).child(ui::select_wide(
                    "classic-main-pick",
                    t("ui.dev.classic_main"),
                    &value,
                    choices,
                    false,
                    move |v: &String, _, cx| {
                        let v = v.clone();
                        let _ = this.update(cx, |this, cx| this.classic_set(|c| c.main = v, cx));
                    },
                )))
        };
        // Each side: two speakers paired here, or one stereo device (a TWS
        // set that pairs itself, or one speaker); the rear's can play from
        // this adapter too
        let kind = |id: &'static str, label: &'static str, rear: bool, cx: &mut Context<Self>| {
            let value = match (rear, st.config.rear_here()) {
                (false, _) if st.config.front_stereo => "stereo",
                (true, true) => "stereo_here",
                (true, _) if st.config.rear_stereo => "stereo",
                _ => "two",
            };
            let mut choices = vec![
                Choice::new("two".to_string(), t("ui.dev.classic_kind_two")),
                Choice::new("stereo".to_string(), t("ui.dev.classic_kind_stereo")),
            ];
            if rear {
                choices.push(Choice::new("stereo_here".to_string(), t("ui.dev.classic_kind_stereo_here")));
            }
            let this = cx.entity().downgrade();
            div().w(px(260.)).child(ui::select_wide(
                id,
                t(label),
                &value.to_string(),
                choices,
                locked,
                move |v: &String, _, cx| {
                    let v = v.clone();
                    let _ = this.update(cx, |this, cx| {
                        this.classic_set(
                            |c| {
                                let stereo = v != "two";
                                if rear {
                                    c.rear_stereo = stereo;
                                    c.rear_here = v == "stereo_here";
                                } else {
                                    c.front_stereo = stereo;
                                }
                            },
                            cx,
                        )
                    });
                },
            ))
        };
        let kinds = div()
            .id("classic-kinds")
            .tooltip(crate::ui::stream::tip(t("ui.dev.classic_kind_hint")))
            .flex()
            .items_center()
            .gap(theme::S3)
            .child(kind("classic-kind-front", "ui.dev.classic_front", false, cx))
            .child(kind("classic-kind-rear", "ui.dev.classic_rear", true, cx));
        ui::section(t("ui.dev.classic"), None, cx)
            .child(ui::hint(t("ui.dev.classic_hint"), cx))
            .when(no_adapter && !here, |d| {
                d.child(ui::hint(t("ui.dev.classic_no_adapter"), cx).text_color(p.warn_text))
            })
            .child(kinds)
            .children(speaker_rows)
            .child(ui::hint(t("ui.dev.classic_codec_hint"), cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S3)
                    .when(!here, |d| {
                        d.child(div().when(st.rear == "failed", |d| d.text_color(p.bad_text)).child(state))
                            .child(pair_rear)
                    })
                    .child(main_pick),
            )
            .children(found.filter(|_| !here))
            .child(self.measure_section(&st, cx))
            // Each pair's shift (a stereo device's in the mixer). The
            // "Sync with Windows" toggle now sits by the master volume slider.
            .child(self.front_shift.clone())
            .child(self.classic_levels.clone())
            .child(self.rear_shift.clone())
    }

    /// Auto calibration: set only the delays, leaving the speakers' volumes
    /// as they are (for speakers already matched by ear)
    fn calib_row(&self, st: &ClassicStatus, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let delay_only = st.config.calib_delay_only;
        let this = cx.entity().downgrade();
        div().id("classic-calib-row").tooltip(crate::ui::stream::tip(t("ui.dev.classic_calib_delay_only_hint"))).child(
            ui::check(
                "classic-calib-delay-only",
                t("ui.dev.classic_calib_delay_only"),
                delay_only,
                false,
                move |v: &bool, _, cx| {
                    let v = *v;
                    let _ = this.update(cx, |this, cx| {
                        this.classic_set(Box::new(move |c: &mut ClassicConfig| c.calib_delay_only = v), cx)
                    });
                },
            ),
        )
    }

    /// The four together follow the Windows volume (their own volumes stay
    /// independent). Off: the Windows volume leaves the surround alone.
    fn master_sync_row(&self, st: &ClassicStatus, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sync = !st.config.master_windows_off;
        let this = cx.entity().downgrade();
        div()
            .id("classic-master-sync-row")
            .tooltip(crate::ui::stream::tip(t("ui.dev.classic_master_sync_windows_hint")))
            .child(ui::check("classic-master-sync-windows", t("ui.state_on"), sync, false, move |v: &bool, _, cx| {
                let off = !*v;
                let _ = this.update(cx, |this, cx| {
                    this.classic_set(Box::new(move |c: &mut ClassicConfig| c.master_windows_off = off), cx)
                });
            }))
    }

    /// Classic surround's delay measurement: the microphone, Start / Stop,
    /// each speaker's delays heard
    fn measure_section(&self, st: &ClassicStatus, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let running = st.measure.is_some();
        let mic = if self.inputs.iter().any(|d| d.id == self.classic_mic) {
            self.classic_mic.clone()
        } else {
            self.inputs.first().map(|d| d.id.clone()).unwrap_or_default()
        };
        let mics: Vec<Choice<String>> = self.inputs.iter().map(|d| Choice::new(d.id.clone(), d.name.clone())).collect();
        let this = cx.entity().downgrade();
        let picker = div().w(px(260.)).child(ui::select_wide(
            "classic-mic",
            t("ui.dev.classic_mic"),
            &mic,
            mics,
            running,
            move |v: &String, _, cx| {
                let v = v.clone();
                let _ = this.update(cx, |this, cx| {
                    this.classic_mic = v;
                    cx.notify();
                });
            },
        ));
        let mic_for_calib = mic.clone();
        let go = {
            let mic = mic.clone();
            ui::button(
                "classic-measure",
                t(if running { "ui.dev.classic_measure_stop" } else { "ui.dev.classic_measure_start" }),
                if running { ButtonKind::Danger } else { ButtonKind::Default },
            )
            .disabled(!st.on || (!running && mic.is_empty()))
            .on_click(move |_, _, cx| {
                let method = Method::ClassicMeasure { mic: (!running).then(|| mic.clone()) };
                drop(app::run(app::request::<serde_json::Value>(method, cx), cx));
            })
        };
        // Measures half a minute, then sets the shifts, delays and levels
        let calib = st.calibration.as_ref();
        let calibrating = calib.is_some_and(|c| c.phase == "measuring");
        let calibrate = ui::button(
            "classic-calibrate",
            t(if calibrating { "ui.dev.classic_calibrate_stop" } else { "ui.dev.classic_calibrate" }),
            if calibrating { ButtonKind::Danger } else { ButtonKind::Strong },
        )
        .disabled(!st.on || (!calibrating && (running || mic.is_empty())))
        .on_click(move |_, _, cx| {
            let method = Method::ClassicCalibrate { mic: (!calibrating).then(|| mic_for_calib.clone()) };
            drop(app::run(app::request::<serde_json::Value>(method, cx), cx));
        });
        let calib_opt = self.calib_row(st, cx);
        let calibration = calib.map(|c| {
            let text = match c.phase.as_str() {
                "measuring" => t!("ui.dev.classic_calibrating", c.cycles.min(c.needed), c.needed),
                "done" => t!("ui.dev.classic_calibrated", c.detail.clone().unwrap_or_default()),
                _ => t!("ui.dev.classic_calibration_failed", c.detail.clone().unwrap_or_default()),
            };
            div().when(c.phase == "failed", |d| d.text_color(p.bad_text)).child(text)
        });
        let ms = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.1}"));
        let cell = |s: String, w: f32| div().w(px(w)).text_right().child(s);
        let table = st.measure.as_ref().map(|m| {
            let base = m.speakers.first().and_then(|s| s.mean_ms);
            let head = div()
                .flex()
                .gap(theme::S3)
                .text_color(p.text_2)
                .child(div().w(px(40.)).child(t("ui.dev.classic_measure_speaker")))
                .child(cell(t("ui.dev.classic_measure_now"), 70.))
                .child(cell(t("ui.dev.classic_measure_mean"), 70.))
                .child(cell(t("ui.dev.classic_measure_vs_fl"), 80.))
                .child(cell(t("ui.dev.classic_measure_range"), 110.))
                .child(cell(t("ui.dev.classic_measure_drift"), 110.))
                .child(cell(t("ui.dev.classic_measure_missed"), 80.));
            let rows = m.speakers.iter().map(|s| {
                let vs = s.mean_ms.zip(base).map(|(a, b)| a - b);
                let range = match (s.min_ms, s.max_ms) {
                    (Some(a), Some(b)) => format!("{a:.1}–{b:.1}"),
                    _ => "—".into(),
                };
                div()
                    .flex()
                    .gap(theme::S3)
                    .child(div().w(px(40.)).child(s.name.clone()))
                    .child(cell(ms(s.last_ms), 70.))
                    .child(cell(ms(s.mean_ms), 70.))
                    .child(cell(vs.map_or("—".into(), |v| format!("{v:+.1}")), 80.))
                    .child(cell(range, 110.))
                    .child(cell(s.drift_ms_per_min.map_or("—".into(), |v| format!("{v:+.2}")), 110.))
                    .child(cell(format!("{}/{}", s.missed, s.heard + s.missed), 80.))
            });
            div()
                .flex()
                .flex_col()
                .gap(theme::S1)
                .text_size(theme::FS_SMALL)
                .child(head)
                .children(rows)
                .child(ui::muted(t!("ui.dev.classic_measure_cycles", m.cycles), cx))
                .when_some(m.csv.clone(), |d, path| d.child(ui::muted(path, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(theme::S2)
            .child(div().flex().items_center().gap(theme::S3).child(picker).child(go).child(calibrate))
            .child(calib_opt)
            .child(ui::hint(t("ui.dev.classic_measure_hint"), cx))
            .children(calibration)
            .children(table)
    }

    /// [`ReceiverList`]'s rows for the places of the broadcast (see render)
    fn receiver_rows(
        &self,
        c: &Choices,
        locked: bool,
        live: bool,
        set: &std::rc::Rc<impl Fn(Box<dyn FnOnce(&mut Choices)>, &mut App) + 'static>,
    ) -> Vec<RxRow> {
        let kept = |a: &str| self.candidates.iter().find(|x| x.address.eq_ignore_ascii_case(a)).and_then(|x| x.volume);
        let status = |a: &str| {
            live.then(|| self.live_receivers.iter().find(|r| r.address.eq_ignore_ascii_case(a)).cloned()).flatten()
        };
        let options = receiver_options(&self.candidates);
        let names: std::rc::Rc<Vec<(String, String)>> =
            std::rc::Rc::new(self.candidates.iter().map(|c| (c.address.clone(), c.name.clone())).collect());
        let mut rows = Vec::new();
        let mut shown: Vec<String> = Vec::new();
        for slot in c.slots() {
            let pick = c.receiver_of(&slot);
            let address = pick.map(|r| r.address.clone()).unwrap_or_default();
            let st = (!address.is_empty()).then(|| status(&address)).flatten();
            let mut choices = options.clone();
            // One chosen before that is no longer listed (removed, no BASS)
            if !address.is_empty() && !choices.iter().any(|(v, _)| *v == address) {
                let name = pick.map(|r| r.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| address.clone());
                choices.push((address.clone(), name));
            }
            let (set_r, names, key) = (set.clone(), names.clone(), slot.key);
            let on_pick: OnPick = std::rc::Rc::new(move |v: &str, cx: &mut App| {
                let pick = (!v.is_empty()).then(|| ReceiverPick {
                    address: v.to_owned(),
                    name: names.iter().find(|(a, _)| a == v).map(|(_, n)| n.clone()).unwrap_or_default(),
                });
                set_r(Box::new(move |c| c.set_receiver(key, pick)), cx);
            });
            rows.push(RxRow {
                address: address.clone(),
                name: pick.map(|r| r.name.clone()).unwrap_or_default(),
                // A set's earbud plays its own side: the set's place shows that one
                channels: st
                    .as_ref()
                    .filter(|s| !s.channels.is_empty())
                    .map(|s| s.channels.clone())
                    .unwrap_or_else(|| slot.channels.iter().map(|x| (*x).to_owned()).collect()),
                volume: st.as_ref().and_then(|s| s.volume).or_else(|| kept(&address)),
                status: st,
                pick: Some(Picker { key: key.to_owned(), value: address.clone(), choices, locked, on_pick }),
                waitable: c.slot_can_wait(&slot),
            });
            if address.is_empty() {
                continue;
            }
            shown.push(address.to_ascii_uppercase());
            // Its set's other earbuds, each a receiver of its own
            if live {
                for m in self
                    .live_receivers
                    .iter()
                    .filter(|r| r.set_of.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&address)))
                {
                    shown.push(m.address.to_ascii_uppercase());
                    rows.push(RxRow::live(m, kept(&m.address)));
                }
            }
        }
        // Any other the broadcast has (5.1's second adapter, ...)
        if live {
            for r in self.live_receivers.iter().filter(|r| !shown.contains(&r.address.to_ascii_uppercase())) {
                rows.push(RxRow::live(r, kept(&r.address)));
            }
        }
        rows
    }

    /// The receivers an Auracast assistant tells: who plays what, a saved
    /// device for each place, and what each does while the broadcast runs
    fn receivers_section(
        &self,
        c: &Choices,
        locked: bool,
        debug: &ipc::DevDebug,
        set: &std::rc::Rc<impl Fn(Box<dyn FnOnce(&mut Choices)>, &mut App) + 'static>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let offered = arrangements(c.channels, c.single);
        let mut section = ui::section(t("ui.dev.auracast_receivers"), None, cx)
            .child(ui::hint(t("ui.dev.auracast_receivers_hint"), cx));
        if offered.len() > 1 {
            let set_a = set.clone();
            section = section.child(choice(
                "auracast-arrangement",
                t("ui.dev.auracast_arrangement"),
                &c.arrangement(),
                locked,
                offered.iter().map(|a| (*a, t(a.label_key()))).collect(),
                move |v: &Arrangement, _, cx| {
                    let v = *v;
                    set_a(Box::new(move |c| c.arrangement = v), cx);
                },
            ));
        }
        // A row per place: its receiver chosen on it
        section = section.child(self.rx_list.clone());
        if let Some(e) = c.receiver_error() {
            section = section.child(ui::hint(e, cx).text_color(p.bad_text));
        }
        let set_l = set.clone();
        let mut toggles = Vec::new();
        toggles.push(ui::toggle(
            "auracast-leave-receivers",
            t("ui.dev.auracast_leave_receivers"),
            Some(t("ui.dev.auracast_leave_receivers_hint").into()),
            c.leave_receivers,
            locked,
            move |v: &bool, _, cx| {
                let v = *v;
                set_l(Box::new(move |c| c.leave_receivers = v), cx);
            },
            cx,
        ));
        // A setting, not part of the broadcast: the next BIG takes it
        toggles.push(ui::toggle(
            "auracast-big-interleaved",
            t("ui.dev.auracast_big_interleaved"),
            Some(t("ui.dev.auracast_big_interleaved_hint").into()),
            debug.auracast_big_interleaved,
            locked,
            |v: &bool, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.dev_debug.auracast_big_interleaved = v, cx);
            },
            cx,
        ));
        toggles.push(ui::toggle(
            "auracast-set-volume-together",
            t("ui.dev.auracast_set_volume_together"),
            None,
            !debug.auracast_set_volume_apart,
            false,
            |v: &bool, _, cx| {
                let apart = !*v;
                app::save_settings(move |s| s.dev_debug.auracast_set_volume_apart = apart, cx);
            },
            cx,
        ));
        toggles.push(ui::toggle(
            "auracast-check-receivers",
            t("ui.dev.auracast_check_receivers"),
            Some(t("ui.dev.auracast_check_receivers_hint").into()),
            debug.auracast_check_receivers,
            locked,
            |v: &bool, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.dev_debug.auracast_check_receivers = v, cx);
            },
            cx,
        ));
        // Read when the BIG sends slowly: changes while it runs
        toggles.push(ui::toggle(
            "auracast-keep-big",
            t("ui.dev.auracast_keep_big"),
            Some(t("ui.dev.auracast_keep_big_hint").into()),
            debug.auracast_keep_big_with_links,
            false,
            |v: &bool, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.dev_debug.auracast_keep_big_with_links = v, cx);
            },
            cx,
        ));
        // Two equal columns: no hint wraps on a full screen
        section = section.child(
            div()
                .grid()
                .grid_cols(2)
                .gap_x(theme::S6)
                .children(toggles.into_iter().map(|t| t.mx(px(0.)).mt(px(0.)).px(px(0.)))),
        );
        section.into_any_element()
    }
}

#[cfg(test)]
mod interaction_tests;
