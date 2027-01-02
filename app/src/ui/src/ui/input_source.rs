//! A device's Input Source on Audio Devices (issue #86; it was on Codecs):
//! the headphones' microphone rendered to an output of the PC, a virtual
//! cable whose recording side apps use as a microphone. Off, Auto (only
//! while an app records from it) or On, with the mode beside the device (below it
//! when narrow; issue #86: not above it), the device always there (disabled
//! while Off) so that
//! switching does not move the page. The list names each device by the side
//! apps pick ("CABLE Output", not "CABLE Input"; an output whose recording
//! side another one already names, with its own name added). Only the cables
//! a microphone can use: not the 16-channel one, outputs without a recording
//! side (under Monitoring) or the output source's cable, unless chosen or
//! Developer > Features > Show every audio device is on (the source's cable then listed
//! but disabled, saying so; issue #86: the list read as chaos). A device
//! that has no profile yet shows what its first one gets: VB-CABLE, else the
//! Hi-Fi Cable, on Auto (Off for LE Audio, which takes Auto as On; the
//! core's default_mic_output). System Loopback's default output is not
//! another device's Output Source its stream made the default. The
//! Hi-Fi Cable with its two sides at different sample rates is said (it may
//! pass nothing then; on one PC it still did). Off here and the microphone's
//! button on the cards are one state (issue #86): a device whose mode is Auto
//! or On is muted by Off and shows Off while muted, so the button can open it
//! again in the same mode. Its recording side becomes Windows' default input
//! while the device is connected unless turned off (the core's
//! default_input.rs), so apps that record from the default microphone open it.
//! Its processing (gain, noise suppression, noise gate) follows, disabled
//! while the microphone is Off; it applies in place.
//!
//! The choices and warnings are worked out in ui_model::view::devices
//! (input_source_view).

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, Window, div, px,
};
use ipc::{AudioDevice, Device, Method, MicProcessing, Profile};
use ui_model::i18n::t;
use ui_model::profile::HeadsetMode;
use ui_model::t;
use ui_model::view::devices::{
    InputSourceView, MicPatch, OutputSource, choose_mode, default_switch as default_state, input_source_view,
};

use std::rc::Rc;

use super::device_settings::{default_switch, field_warn, streaming_here, trailing};
use super::mic_processing::{MicProcessingSave, MicProcessingSource, mic_processing_row};
use super::{Choice, IconName, icon};
use crate::app;
use crate::core::Core;
use crate::theme::{self, ActivePalette as _};

pub use crate::screens::codecs::save_headset_mic;

/// What the parent shows of the device: its outputs and its output source
pub struct InputSourceProps {
    pub device: Device,
    pub devices: Vec<AudioDevice>,
    /// The microphone KikuLink adds to the system (Linux)
    pub own_microphone: Option<AudioDevice>,
    /// The device's output source as shown (a loop is refused)
    pub capture_mode: String,
    pub audio_device_id: String,
    pub auto_switch_device: Option<bool>,
}

impl InputSourceProps {
    fn device_with(&self, id: &str) -> Option<&AudioDevice> {
        self.own_microphone.iter().chain(&self.devices).find(|d| d.id == id)
    }
}

/// Which part of the input side a view shows: each goes in a line of its
/// own beside the output side's (DeviceSettings)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputPart {
    /// Its label, the microphone's output, mode and Default switch, the
    /// note under them
    Source,
    /// Microphone adjustments, and which earbud's microphone (LE Audio)
    Processing,
}

/// A save of the input side is on its way. Its lines share it: each save
/// starts from the profile as last told, so two at once would undo one
/// another
#[derive(Default)]
pub struct InputBusy(bool);

pub struct InputSource {
    core: Entity<Core>,
    props: InputSourceProps,
    part: InputPart,
    busy: Entity<InputBusy>,
    /// The ignore list's entry (Auto: an application that never counts
    /// as recording, by executable file name)
    ignore_input: Entity<InputState>,
}

impl InputSource {
    pub fn new(
        props: InputSourceProps,
        part: InputPart,
        busy: Entity<InputBusy>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> InputSource {
        let core = app::core(cx);
        cx.observe(&core, |_, _, cx| cx.notify()).detach();
        cx.observe(&busy, |_, _, cx| cx.notify()).detach();
        let ignore_input = cx.new(|cx| InputState::new(window, cx));
        InputSource { core, props, part, busy, ignore_input }
    }

    /// The device has an input side to show
    pub fn shown(&self, cx: &App) -> bool {
        self.view(cx).is_some()
    }

    /// The parent's device, outputs or source changed
    pub fn set_props(&mut self, props: InputSourceProps, cx: &mut Context<Self>) {
        self.props = props;
        cx.notify();
    }

    fn view(&self, cx: &App) -> Option<InputSourceView> {
        let snap = self.core.read(cx).snap()?;
        let p = &self.props;
        let switches = app::switchable_source(&p.capture_mode) && app::default_device_switch(p.auto_switch_device);
        let source = OutputSource { capture_mode: &p.capture_mode, audio_device_id: &p.audio_device_id, switches };
        let key = ui_model::profile::device_key(&p.device.address, p.device.le_audio);
        let all = app::all_audio_devices(Some(&snap.settings));
        input_source_view(snap, &key, &p.devices, p.own_microphone.as_ref(), source, all)
    }

    /// Saves a change; the shown device goes with the first change (a device
    /// without a profile)
    fn save(&mut self, patch: impl FnOnce(&mut Profile) + 'static, cx: &mut Context<Self>) -> Task<bool> {
        let Some(v) = self.view(cx) else { return Task::ready(false) };
        if self.busy.read(cx).0 {
            return Task::ready(false);
        }
        let busy = self.busy.clone();
        busy.update(cx, |b, cx| {
            b.0 = true;
            cx.notify();
        });
        let (id, name) = (v.shown.mic_device_id.clone(), v.shown.mic_device_name.clone());
        let task = save_headset_mic(
            &v.entry,
            move |p| {
                p.mic_device_id = id;
                p.mic_device_name = name;
                patch(p);
            },
            cx,
        );
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let ok = task.await;
            busy.update(cx, |b, cx| {
                b.0 = false;
                cx.notify();
            });
            ok
        })
    }

    fn choose_mode(&mut self, m: HeadsetMode, cx: &mut Context<Self>) {
        let Some(v) = self.view(cx) else { return };
        match choose_mode(m, v.mode, v.saved) {
            Some(MicPatch::Mute) => self.save(|p| p.mic_muted = true, cx).detach(),
            Some(MicPatch::Mode(m)) => self
                .save(
                    move |p| {
                        p.headset_mic = m.as_str().into();
                        p.mic_muted = false;
                    },
                    cx,
                )
                .detach(),
            None => {}
        }
    }

    fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(d) = self.props.device_with(id).cloned() else { return };
        if self.view(cx).is_some_and(|v| v.chosen == id) {
            return;
        }
        self.save(
            move |p| {
                p.mic_device_id = d.id;
                p.mic_device_name = d.name;
            },
            cx,
        )
        .detach();
    }

    /// Adds the typed application to Auto's ignore list (the core
    /// normalizes it on save: the file name, ".exe" added, each once)
    fn add_ignore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.ignore_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.ignore_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.save(
            move |p| {
                if !p.mic_auto_ignore.iter().any(|e| e.eq_ignore_ascii_case(&text)) {
                    p.mic_auto_ignore.push(text);
                }
            },
            cx,
        )
        .detach();
    }

    /// Takes one application off Auto's ignore list
    fn remove_ignore(&mut self, exe: String, cx: &mut Context<Self>) {
        self.save(move |p| p.mic_auto_ignore.retain(|e| !e.eq_ignore_ascii_case(&exe)), cx).detach();
    }

    fn auto_configure_mic(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.view(cx) else { return };
        if self.busy.read(cx).0 {
            return;
        }
        if let Some(prof) = v.entry.profile.as_ref() {
            let name = prof.name.clone();
            let busy = self.busy.clone();
            busy.update(cx, |b, cx| {
                b.0 = true;
                cx.notify();
            });
            let task = app::request::<bool>(Method::AudioAutoConfigureMic { name: Some(name) }, cx);
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                let res = task.await;
                busy.update(cx, |b, cx| {
                    b.0 = false;
                    cx.notify();
                });
                cx.update(|cx| match res {
                    Ok(true) => app::notify(t("ui.headset_mic_auto_configured"), app::NoticeKind::Info, cx),
                    Ok(false) => app::notify(t("ui.headset_mic_no_output"), app::NoticeKind::Error, cx),
                    Err(e) => app::notify(app::error_text(&e), app::NoticeKind::Error, cx),
                });
            })
            .detach();
        } else {
            let task = self.save(
                |p| {
                    p.headset_mic = "auto".into();
                    p.mic_muted = false;
                },
                cx,
            );
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                if task.await {
                    cx.update(|cx| app::notify(t("ui.headset_mic_auto_configured"), app::NoticeKind::Info, cx));
                }
            })
            .detach();
        }
    }

    fn install_and_auto_configure(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.view(cx) else { return };
        if self.busy.read(cx).0 {
            return;
        }
        let busy = self.busy.clone();
        busy.update(cx, |b, cx| {
            b.0 = true;
            cx.notify();
        });
        let entry = v.entry.clone();
        let profile_name = entry.profile.as_ref().map(|p| p.name.clone());
        let install = app::request::<bool>(Method::AudioInstallVbCable, cx);
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let installed = install.await;
            match installed {
                Ok(true) => {
                    if let Some(name) = profile_name {
                        let _ = cx
                            .update(|cx| app::request::<bool>(Method::AudioAutoConfigureMic { name: Some(name) }, cx))
                            .await;
                    } else {
                        let created = cx
                            .update(|cx| {
                                save_headset_mic(
                                    &entry,
                                    |p| {
                                        p.headset_mic = "auto".into();
                                        p.mic_muted = false;
                                    },
                                    cx,
                                )
                            })
                            .await;
                        if created {
                            let _ = cx
                                .update(|cx| app::request::<bool>(Method::AudioAutoConfigureMic { name: None }, cx))
                                .await;
                        }
                    }
                    cx.update(|cx| {
                        app::notify(t("ui.headset_mic_auto_configured"), app::NoticeKind::Info, cx);
                    });
                }
                Ok(false) => {
                    cx.update(|cx| app::notify(t("cables.restart"), app::NoticeKind::Info, cx));
                }
                Err(e) => {
                    cx.update(|cx| app::notify(app::error_text(&e), app::NoticeKind::Error, cx));
                }
            }
            busy.update(cx, |b, cx| {
                b.0 = false;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for InputSource {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(v) = self.view(cx) else { return div() };
        let busy = self.busy.read(cx).0;
        let off = v.mode == HeadsetMode::Off;
        // What is wrong with the device chosen: it in red, why as its
        // tooltip, rather than lines under the list
        let mut wrong: Vec<String> = Vec::new();
        if v.loops {
            wrong.push(t("capture.mic_loop_here"));
        }
        if let Some((play, rec)) = v.hifi_rates {
            wrong.push(t!("capture.hifi_rates_differ", play, rec));
        }
        if v.plays_default {
            wrong.push(t("capture.mic_is_default_output"));
        }
        let red = cx.palette().bad_text;
        let options: Vec<Choice<String>> = v
            .options
            .iter()
            .map(|o| {
                let mut c = Choice::new(o.value.clone(), o.label.clone()).disabled(o.disabled);
                if let Some(g) = &o.group {
                    c = c.group(g.clone());
                }
                if o.value == v.chosen && !wrong.is_empty() {
                    c = c.warn(
                        wrong.join(
                            "
",
                        ),
                        red,
                    );
                }
                c
            })
            .collect();
        let modes: Vec<Choice<HeadsetMode>> = v
            .modes
            .iter()
            .map(|m| Choice::new(*m, t(&format!("ui.headset_mic_{}", m.as_str()))).disabled(busy))
            .collect();
        let pick = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::S2)
            .child(icon(IconName::Mic))
            .child(div().flex_1().min_w(px(192.)).child(super::select_labelled(
                "mic-output",
                t("ui.mic_output"),
                &v.chosen,
                options,
                busy || off,
                cx.listener(|this, id: &String, _, cx| this.choose(id, cx)),
            )))
            // What follows the list wraps as one, as the output's does
            .child(
                trailing()
                    .child(super::segmented(
                        "mic-mode",
                        &v.mode,
                        modes,
                        cx.listener(|this, m: &HeadsetMode, _, cx| this.choose_mode(*m, cx)),
                    ))
                    // Windows' default input while connected, beside the
                    // device that becomes it
                    .child({
                        let on = v.shown.mic_default_input;
                        let is_default = self.props.device_with(&v.chosen).is_some_and(|x| x.capture_is_default);
                        let streaming = self.core.read(cx).snap().is_some_and(|s| streaming_here(s, &v.entry.address));
                        default_switch(
                            "mic-default-input",
                            default_state(is_default, on, streaming),
                            on,
                            busy,
                            t("capture.mic_default_input"),
                            cx.listener(|this, on: &bool, _, cx| {
                                let on = *on;
                                this.save(move |p| p.mic_default_input = on, cx).detach();
                            }),
                        )
                    }),
            );
        // Auto's ignore list: applications whose recording never counts
        let chips: Vec<_> = v
            .shown
            .mic_auto_ignore
            .iter()
            .map(|exe| {
                let exe = exe.clone();
                super::button(
                    format!("mic-ignore-remove-{}-{exe}", self.props.device.address),
                    exe.clone(),
                    super::ButtonKind::Default,
                )
                .icon(icon(IconName::Dismiss))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| this.remove_ignore(exe.clone(), cx)))
            })
            .collect();
        let ignore_row = div()
            .flex()
            .flex_col()
            .gap(theme::S1)
            .child(super::label_hint(t("ui.mic_auto_ignore"), t("ui.mic_auto_ignore_hint"), cx))
            .when(!chips.is_empty(), |d| {
                d.child(div().flex().flex_wrap().items_center().gap(theme::S2).children(chips))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .child(Input::new(&self.ignore_input).aria_label(t("ui.mic_auto_ignore")).flex_1())
                    .child(
                        super::button(
                            format!("mic-ignore-add-{}", self.props.device.address),
                            t("ui.mic_auto_ignore_add"),
                            super::ButtonKind::Default,
                        )
                        .icon(icon(IconName::Add))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.add_ignore(window, cx))),
                    ),
            );
        let processing = v.shown.mic_processing;
        // The processing's dialog reads it again whenever the core changes
        let weak = cx.entity().downgrade();
        let source: MicProcessingSource = Rc::new(move |cx: &App| {
            let this = weak.upgrade()?;
            let this = this.read(cx);
            this.view(cx).map(|v| (v.shown.mic_processing, v.mode == HeadsetMode::Off || this.busy.read(cx).0))
        });
        let weak = cx.entity().downgrade();
        let on_change: MicProcessingSave = Rc::new(move |value: MicProcessing, cx: &mut App| {
            weak.update(cx, |this, cx| this.save(move |p| p.mic_processing = value, cx))
                .unwrap_or_else(|_| Task::ready(false))
        });
        match self.part {
            InputPart::Source => {}
            InputPart::Processing => {
                // Its text in line with the lines above it (the line pads
                // its own text for its hover), inside the half
                // The earbud under it, as "More settings" is under the
                // equalizer on the output's side
                let side = super::le_channels::mic_side_field(&self.props.device, busy || off, cx);
                return div()
                    .flex()
                    .flex_col()
                    .gap(theme::S1)
                    .mx(-theme::S2)
                    .child(mic_processing_row("mic-processing", &processing, off, source, on_change, cx))
                    .children(side);
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(theme::S3)
            .child(super::label_hint(t("capture.input_source"), t("capture.hint_input_source"), cx))
            .child(pick)
            .when_some(v.adapter_limit, |d, key| {
                let note = t(key);
                let named = div().id("mic-adapter-note").test_support().aria_label(note.clone());
                d.child(named.child(field_warn(note, false, cx)))
            })
            .when(v.mode == HeadsetMode::Auto && !v.no_output, |d| d.child(ignore_row))
            .when(v.no_output, |d| {
                d.child(field_warn(t("ui.headset_mic_no_output"), false, cx)).child(
                    div().flex().items_center().gap(theme::S2).child(
                        super::button(
                            format!("auto-mic-setup-{}", self.props.device.address),
                            t("ui.headset_mic_install_auto"),
                            super::ButtonKind::Strong,
                        )
                        .icon(icon(IconName::ArrowDownload))
                        .loading(busy)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.install_and_auto_configure(cx))),
                    ),
                )
            })
            .when(!v.no_output && (off || v.chosen.is_empty() || v.loops || v.plays_default), |d| {
                d.child(
                    div().flex().items_center().gap(theme::S2).child(
                        super::button(
                            format!("auto-mic-configure-{}", self.props.device.address),
                            t("ui.headset_mic_auto_configure"),
                            super::ButtonKind::Default,
                        )
                        .icon(icon(IconName::Mic))
                        .loading(busy)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.auto_configure_mic(cx))),
                    ),
                )
            })
            .when(!off && !v.no_output && !v.loops, |d| {
                d.child(
                    div().flex().items_center().justify_between().gap(theme::S2).child(
                        super::button(
                            format!("mic-check-{}", self.props.device.address),
                            t("ui.mic_check_open"),
                            super::ButtonKind::Default,
                        )
                        .on_click(|_, _, cx| {
                            crate::screens::diagnostics::shared::update_shared(cx, |s| s.requested_tab = Some("mic"));
                            app::navigate(crate::app::RouteName::Diagnostics, cx);
                        }),
                    ),
                )

            })
    }
}
