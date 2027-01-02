//! Developer > Tools > Codec tester: per headphone, which codecs and settings
//! really work (declared / negotiated / heard), kept per
//! (device identity × adapter × device state). The data model, storage and
//! rollup live in `bluecaster_core::codec_test` and
//! `ui_model::view::codec_test`; the design is in
//! `crates/app/core/src/codec-tester-design.md`.
//!
//! The screen: a device picker, the adapter in use, the Declared / Quick /
//! Full scan buttons, a short test-signal control (L3), and the colour-coded
//! results — a preset × (mic, game) matrix and the classic codecs, each cell
//! the rollup colour across the device's scans.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AsyncApp, ClickEvent, Context, DismissEvent, Div, Entity, Focusable as _, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, anchored, deferred, div, px,
};
use ipc::{CodecAudioContext, CodecScanMode, CodecTestStore, CodecTestTarget, CodecVerdict, DeviceScans, Method};
use ui_model::i18n::t;
use ui_model::t;
use ui_model::view::codec_test::RollupColor;
use ui_model::view::codec_tree::{CodecNode, TestTarget};

use crate::app;
use crate::core::Core;
use crate::theme::{self, ActivePalette as _};
use crate::ui::{self, BannerKind, ButtonKind, Choice, menu_command};

/// One direction's QoS in the manual panel: each value is `Some` (a concrete
/// setting / filter) or `None` ("Any"). When every field is `Some` the panel
/// forces that exact custom QoS (the "build any variant" mode); otherwise the
/// set fields filter the built-in catalogue down to the matching ready-made
/// presets ("24_2_1" ...), and the chosen one is forced.
#[derive(Clone, Copy, PartialEq)]
struct QosFilter {
    rate_hz: Option<u32>,
    frame_us: Option<u16>,
    octets: Option<u16>,
    rtn: Option<u8>,
    mtl_ms: Option<u16>,
    pd_us: Option<u32>,
}

impl QosFilter {
    /// Every field set: force this exact QoS (the custom mode).
    fn all_set(&self) -> bool {
        self.rate_hz.is_some()
            && self.frame_us.is_some()
            && self.octets.is_some()
            && self.rtn.is_some()
            && self.mtl_ms.is_some()
            && self.pd_us.is_some()
    }

    /// A catalogue preset matches when every set (non-`None`) field equals the
    /// preset's.
    fn matches(&self, p: &ipc::CodecPresetQos) -> bool {
        self.rate_hz.is_none_or(|v| v == p.rate_hz)
            && self.frame_us.is_none_or(|v| v == p.frame_us)
            && self.octets.is_none_or(|v| v == p.octets)
            && self.rtn.is_none_or(|v| v == p.rtn)
            && self.mtl_ms.is_none_or(|v| v == p.max_transport_latency_ms)
            && self.pd_us.is_none_or(|v| v == p.presentation_delay_us)
    }

    /// The exact QoS when every field is set (the custom mode).
    fn to_qos(self) -> Option<ipc::CustomLc3Qos> {
        Some(ipc::CustomLc3Qos {
            rate_hz: self.rate_hz?,
            frame_us: self.frame_us?,
            octets: self.octets?,
            rtn: self.rtn?,
            max_transport_latency_ms: self.mtl_ms?,
            presentation_delay_us: self.pd_us?,
        })
    }
}

impl Default for QosFilter {
    fn default() -> Self {
        // Fully concrete by default (a plain 48 kHz / 10 ms music LC3), so the
        // panel starts in the exact-custom mode; set a field to "Any" to pick a
        // ready-made preset by filter instead.
        QosFilter {
            rate_hz: Some(48_000),
            frame_us: Some(10_000),
            octets: Some(120),
            rtn: Some(5),
            mtl_ms: Some(20),
            pd_us: Some(40_000),
        }
    }
}

/// The manual codec test: a sink (render) direction, a microphone (source)
/// direction, or both (a duplex), each a [`QosFilter`] plus the ready-made
/// preset chosen when its filter is not fully set; under one Audio Context, and
/// optionally with the device's classic A2DP link dropped first. Kept in the tab
/// state.
#[derive(Clone, PartialEq)]
struct ManualTest {
    sink_on: bool,
    sink: QosFilter,
    sink_preset: String,
    mic_on: bool,
    mic: QosFilter,
    mic_preset: String,
    context: CodecAudioContext,
    suppress_classic: bool,
}

impl Default for ManualTest {
    fn default() -> Self {
        ManualTest {
            sink_on: true,
            sink: QosFilter::default(),
            sink_preset: String::new(),
            mic_on: false,
            // A 16 kHz voice-ish microphone to start from.
            mic: QosFilter {
                rate_hz: Some(16_000),
                frame_us: Some(10_000),
                octets: Some(40),
                rtn: Some(5),
                mtl_ms: Some(20),
                pd_us: Some(40_000),
            },
            mic_preset: String::new(),
            context: CodecAudioContext::Auto,
            suppress_classic: false,
        }
    }
}

/// The tester's tab state, kept for the life of the process so it survives the
/// screen being torn down and rebuilt — leaving Developer for Home and coming
/// back builds a fresh `CodecTest`, which restores from here. (Staying on the
/// Tools tabs keeps the same entity; this covers the rest.) The marks
/// themselves live on disk in the store; this is only the view state.
#[derive(Clone, Default)]
struct SavedUi {
    device: String,
    show_all: bool,
    /// The manual panel shows latency in FlooCast/FMA120 terms
    /// (encode + transport + decode) instead of BAP (frame / latency / PD).
    fma_notation: bool,
    collapsed: BTreeSet<String>,
    selected: Option<String>,
    contexts: BTreeMap<String, CodecAudioContext>,
    manual: ManualTest,
    mic_monitor: bool,
    meter: bool,
    mic_out: Option<String>,
}

static SAVED_UI: Mutex<Option<SavedUi>> = Mutex::new(None);

/// The headphone mic-monitor level (dB): a fixed, comfortable level for a quick
/// listen — Measurements has the fine control.
const MIC_MONITOR_DB: i8 = -6;

/// How often to refresh the microphone level meter.
const METER_POLL: Duration = Duration::from_millis(120);

/// How many times to force a leaf before giving up. LE Audio (CIS) often fails
/// the first attempt and comes up on a retry, exactly as a manual connection
/// sometimes does.
const FORCE_ATTEMPTS: u32 = 3;
/// How long to wait for a forced stream to come up. Generous: some LE Audio
/// (GMAP) streams take ~5 s to negotiate, and cutting the wait short would miss
/// a profile that does work and then uselessly restart it.
const FORCE_WAIT: Duration = Duration::from_millis(9000);
/// How often to check whether it has come up (or failed) while waiting.
const FORCE_POLL: Duration = Duration::from_millis(400);
/// A pause between a failed attempt and the next force.
const FORCE_RETRY_PAUSE: Duration = Duration::from_millis(1000);

/// How a forced stream is coming along, polled by [`force_streaming`].
enum ForceProgress {
    /// Streaming the forced codec/preset — ready to record.
    Up,
    /// Streaming, but a *different* codec/preset than the one forced: the device
    /// kept (or fell back to) another, so the forced one has not taken. Keep
    /// waiting (it may still switch), but if it never does the force is Wrong.
    WrongCodec,
    /// Ended in error or idle — the forced codec did not take; retry.
    Failed,
    /// Still negotiating (or reported nothing yet) — keep waiting.
    Waiting,
}

/// How a forced stream ended up, after [`force_streaming`] waits for it to come
/// up and then holds a short stability dwell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForceOutcome {
    /// Came up and stayed up through the dwell — a stable link.
    Stable,
    /// Came up, then dropped (reconnecting / error / idle) within the dwell —
    /// an unstable link.
    Unstable,
    /// A stream was up the whole time, but always a *different* codec/preset
    /// than the one forced — the device never switched to it. The forced codec
    /// did not take (the audio stayed on the previous one): record it Failed.
    Wrong,
    /// Attempted but the forced codec never came up: the stream errored or went
    /// idle (the device refused it) on every try, with no other codec taking
    /// its place. A real failure of this codec — record it Failed — as opposed
    /// to `Gone`, which is an inconclusive case (a user Stop or a pure
    /// mid-negotiation timeout) that records nothing.
    Refused,
    /// Did not come up, and nothing conclusive to record: a user Stop, the
    /// screen going away, or a negotiation that only ever timed out (never a
    /// definite refusal and never a wrong codec). Leaves the cell as it was.
    Gone,
}

/// An automatic sweep in progress: force each leaf under a branch in turn and
/// record what negotiates, with live progress and a Stop.
struct Sweep {
    /// Set by Stop; the loop checks it between leaves and ends.
    stop: Arc<AtomicBool>,
    /// Which leaf is under test (0-based), and how many in all.
    pos: usize,
    total: usize,
    /// The branch being swept, and the current leaf, for the progress line.
    branch: String,
    current: String,
    /// The node id of the leaf under test, to highlight its row in the tree.
    current_id: String,
}

pub struct CodecTest {
    core: Entity<Core>,
    /// The whole store, reloaded after each scan.
    store: CodecTestStore,
    /// The device being looked at (its address); empty before one is picked.
    device: String,
    /// The tree filter: false shows only declared/known codecs, true shows the
    /// whole catalogue.
    show_all: bool,
    /// Manual panel: show latency in FlooCast/FMA120 terms (encode + transport
    /// + decode) instead of BAP (frame / max latency / presentation).
    fma_notation: bool,
    /// Branch node ids the user has collapsed.
    collapsed: BTreeSet<String>,
    /// The selected leaf's node id (what Test acts on); None = nothing picked.
    selected: Option<String>,
    /// The Audio Context chosen per LE branch (branch node id -> context);
    /// absent (or `Auto`) keeps the context typical for that profile. Stamped
    /// onto each forced LC3 target so the sink streams under it.
    contexts: BTreeMap<String, CodecAudioContext>,
    /// The manual QoS panel's current configuration (the filters, chosen
    /// presets, Audio Context and A2DP option): what Run forces.
    manual: ManualTest,
    /// The built-in LC3 preset catalogue with full QoS, fetched once: the manual
    /// panel's filters narrow it to the matching ready-made presets.
    catalogue: Vec<ipc::CodecPresetQos>,
    /// A scan or a playback request is under way.
    busy: bool,
    /// The L3 test signal is playing.
    playing: bool,
    /// Mic monitoring: send the live microphone straight to the headphones (over
    /// the sink audio). A passive routing preference — it only sounds while a
    /// test has the microphone up; it never opens the microphone itself.
    mic_monitor: bool,
    /// Mic level meter: show a live dBFS reading of the headset microphone. A
    /// passive display — it reads nothing unless a test has the microphone up.
    meter: bool,
    /// The latest meter reading (dBFS): peak and RMS. -120 = silence / no mic.
    meter_peak: f32,
    meter_rms: f32,
    /// Mic → another sound card: the Windows output a forced duplex renders the
    /// test microphone to (None: the normal routing). Applied at force time.
    mic_out: Option<String>,
    /// Windows output devices, for the mic-out picker.
    outputs: Vec<ipc::AudioDevice>,
    /// The open right-click menu for a leaf and where it is anchored.
    menu: Option<(Entity<PopupMenu>, Point<Pixels>)>,
    /// Keeps the open menu's dismiss subscription alive.
    menu_sub: Option<Subscription>,
    /// An automatic branch sweep in progress, if any.
    sweep: Option<Sweep>,
    /// Why the last sweep stopped early, if it stopped on a problem rather than
    /// finishing: the receiver dropped the link on a codec. Shown in the status
    /// line and kept until the next run; `None` when the last run finished or
    /// was stopped by hand.
    sweep_note: Option<String>,
    /// Scrolls the codec tree's own frame, independent of the page.
    tree_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl CodecTest {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> CodecTest {
        let core = app::core(cx);
        let subs = vec![cx.observe(&core, |this, _, cx| {
            this.pick_default_device(cx);
            cx.notify();
        })];
        let mut this = CodecTest {
            core,
            store: CodecTestStore::default(),
            device: String::new(),
            show_all: false,
            fma_notation: false,
            collapsed: BTreeSet::new(),
            selected: None,
            contexts: BTreeMap::new(),
            manual: ManualTest::default(),
            catalogue: Vec::new(),
            busy: false,
            playing: false,
            mic_monitor: false,
            meter: false,
            meter_peak: -120.0,
            meter_rms: -120.0,
            mic_out: None,
            outputs: Vec::new(),
            menu: None,
            menu_sub: None,
            sweep: None,
            sweep_note: None,
            tree_scroll: ScrollHandle::new(),
            _subs: subs,
        };
        // Restore the tab state from an earlier instance (the user left the
        // screen and came back), then pick a default device only if the
        // restored one is gone.
        if let Some(saved) = SAVED_UI.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            this.device = saved.device;
            this.show_all = saved.show_all;
            this.fma_notation = saved.fma_notation;
            this.collapsed = saved.collapsed;
            this.selected = saved.selected;
            this.contexts = saved.contexts;
            this.manual = saved.manual;
            this.mic_monitor = saved.mic_monitor;
            this.meter = saved.meter;
            this.mic_out = saved.mic_out;
        }
        // Re-apply a restored mic-output override (a core-side tester preference).
        if let Some(dev) = this.mic_out.clone() {
            app::request::<serde_json::Value>(Method::CodecTestMicOutput { device: Some(dev) }, cx).detach();
        }
        // Re-apply a restored monitor preference, and make sure the monitor is
        // turned off again when the screen is left (it is a global pipeline
        // setting shared with Measurements).
        if this.mic_monitor {
            app::request::<serde_json::Value>(Method::MeasureMicMonitor { on: true, level_db: MIC_MONITOR_DB }, cx)
                .detach();
        }
        cx.on_release(|_this: &mut CodecTest, cx| {
            app::request::<serde_json::Value>(Method::MeasureMicMonitor { on: false, level_db: MIC_MONITOR_DB }, cx)
                .detach();
        })
        .detach();
        this.pick_default_device(cx);
        this.reload_store(cx);
        this.load_catalogue(cx);
        this.load_outputs(cx);
        this.start_meter_poll(cx);
        this
    }

    /// Fetch Windows' output devices once, for the mic-output picker.
    fn load_outputs(&self, cx: &mut Context<Self>) {
        let task = app::run(app::request::<Vec<ipc::AudioDevice>>(Method::AudioDevices, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            if let Some(list) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.outputs = list;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Poll the live microphone level while the meter is on. One loop for the
    /// screen's life (it ends when the screen is dropped); it reads nothing
    /// unless a test has the microphone up, and makes no request while the meter
    /// is off.
    fn start_meter_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(METER_POLL).await;
                let want = match this.update(cx, |this, _| this.meter) {
                    Ok(m) => m,
                    Err(_) => break,
                };
                if !want {
                    continue;
                }
                let Ok(task) = this.update(cx, |_this, cx| {
                    app::run(app::request::<Option<ipc::CodecMicLevel>>(Method::CodecTestMicLevel, cx), cx)
                }) else {
                    break;
                };
                let level = task.await.flatten();
                if this
                    .update(cx, |this, cx| {
                        let (peak, rms) = level.map_or((-120.0, -120.0), |l| (l.peak_dbfs, l.rms_dbfs));
                        if this.meter_peak != peak || this.meter_rms != rms {
                            this.meter_peak = peak;
                            this.meter_rms = rms;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Fetch the built-in LC3 preset catalogue once (the manual panel's filters
    /// narrow it to the matching ready-made presets).
    fn load_catalogue(&self, cx: &mut Context<Self>) {
        let task = app::run(app::request::<Vec<ipc::CodecPresetQos>>(Method::CodecPresetCatalogue, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            if let Some(cat) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.catalogue = cat;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Keep the tab state for the next instance (see [`SavedUi`]).
    fn persist(&self) {
        *SAVED_UI.lock().unwrap_or_else(|e| e.into_inner()) = Some(SavedUi {
            device: self.device.clone(),
            show_all: self.show_all,
            fma_notation: self.fma_notation,
            collapsed: self.collapsed.clone(),
            selected: self.selected.clone(),
            contexts: self.contexts.clone(),
            manual: self.manual.clone(),
            mic_monitor: self.mic_monitor,
            meter: self.meter,
            mic_out: self.mic_out.clone(),
        });
    }

    /// Toggle the headphone mic-monitor: a passive routing preference that only
    /// sounds while a test has the microphone up (it never opens the mic). The
    /// sink audio keeps playing; the mic mixes over it.
    fn toggle_mic_monitor(&mut self, on: bool, cx: &mut Context<Self>) {
        self.mic_monitor = on;
        app::request::<serde_json::Value>(Method::MeasureMicMonitor { on, level_db: MIC_MONITOR_DB }, cx).detach();
        cx.notify();
    }

    /// Toggle the microphone level meter: a passive display. The poll loop
    /// (started in `new`) reads the live level only while this is on; it never
    /// opens the microphone.
    fn toggle_meter(&mut self, on: bool, cx: &mut Context<Self>) {
        self.meter = on;
        if !on {
            self.meter_peak = -120.0;
            self.meter_rms = -120.0;
        }
        cx.notify();
    }

    /// Choose the Windows output the test microphone renders to (another sound
    /// card), or None for the normal routing. A passive preference — it takes
    /// effect on the next forced duplex; it never opens the microphone itself.
    fn set_mic_out(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.mic_out = id.clone();
        app::request::<serde_json::Value>(Method::CodecTestMicOutput { device: id }, cx).detach();
        self.persist();
        cx.notify();
    }

    /// End a running test: stop the forced stream, so the microphone (and the
    /// forced codec) goes down. Lets the user hold a test as long as they like
    /// instead of only the stability dwell, then end it by hand.
    fn end_test(&mut self, cx: &mut Context<Self>) {
        app::request::<serde_json::Value>(Method::StreamStop, cx).detach();
        cx.notify();
    }

    /// The Audio Context typical for an LE branch's profile — what `Auto`
    /// resolves to. BAP Balanced and the microphone (source) are conversational,
    /// GMAP (and its duplex) is game, the rest media.
    fn typical_context(branch_id: &str) -> CodecAudioContext {
        match branch_id {
            "le/balanced" | "le/mic" | "le/lowlat_mic" | "le/balanced_mic" => CodecAudioContext::Conversational,
            "le/game" | "le/game_mic" => CodecAudioContext::Game,
            _ => CodecAudioContext::Media,
        }
    }

    /// The Audio Context in force for a branch: the chosen one, or the typical
    /// for the profile when it is `Auto` (the default).
    fn effective_context(&self, branch_id: &str) -> CodecAudioContext {
        match self.contexts.get(branch_id).copied().unwrap_or_default() {
            CodecAudioContext::Auto => Self::typical_context(branch_id),
            other => other,
        }
    }

    /// Set (or clear, with `Auto`) a branch's Audio Context and keep it.
    fn set_branch_context(&mut self, branch_id: &str, ctx: CodecAudioContext) {
        if ctx == CodecAudioContext::Auto {
            self.contexts.remove(branch_id);
        } else {
            self.contexts.insert(branch_id.to_string(), ctx);
        }
        self.persist();
    }

    /// Run the manual panel's test: force the hand-built LC3 QoS onto the chosen
    /// device as a transient stream (like [`Self::test_leaf`], but with a custom
    /// QoS and no verdict recorded — this is for listening and A/B comparison),
    /// then refresh the live readout with a Quick scan.
    fn run_custom(&mut self, cx: &mut Context<Self>) {
        if self.device.is_empty() || self.busy {
            return;
        }
        let m = self.manual.clone();
        let sink = self.dir_qos(m.sink_on, &m.sink, &m.sink_preset);
        let mic = self.dir_qos(m.mic_on, &m.mic, &m.mic_preset);
        if sink.is_none() && mic.is_none() {
            return;
        }
        let test = ipc::CustomLc3Test { sink, mic, audio_context: m.context, suppress_classic: m.suppress_classic };
        let resume_tone = self.playing;
        self.busy = true;
        // The stream restart clears the tone; reflect that until it is resumed.
        self.playing = false;
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(force) = this.update(cx, |this, cx| {
                let device = this.device.clone();
                app::run(app::request::<serde_json::Value>(Method::CodecTestForceCustom { device, test }, cx), cx)
            }) else {
                return;
            };
            force.await;
            // Refresh the live readout with whatever actually negotiated.
            let Ok(scan) = this.update(cx, |this, cx| {
                let device = this.device.clone();
                app::run(
                    app::request::<DeviceScans>(Method::CodecTestScan { device, mode: CodecScanMode::Quick }, cx),
                    cx,
                )
            }) else {
                return;
            };
            scan.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if resume_tone {
                    this.play(true, cx);
                }
                this.reload_store(cx);
            });
        })
        .detach();
    }

    /// The QoS to force for one direction: the exact filter when every field is
    /// set (the custom mode), else the chosen catalogue preset while it still
    /// matches the filter. `None` when the direction is off or underspecified
    /// (some field "Any" and no matching preset picked).
    fn dir_qos(&self, on: bool, f: &QosFilter, preset: &str) -> Option<ipc::CustomLc3Qos> {
        if !on {
            return None;
        }
        if f.all_set() {
            return f.to_qos();
        }
        self.catalogue.iter().find(|p| p.name == preset && f.matches(p)).map(|p| ipc::CustomLc3Qos {
            rate_hz: p.rate_hz,
            frame_us: p.frame_us,
            octets: p.octets,
            rtn: p.rtn,
            max_transport_latency_ms: p.max_transport_latency_ms,
            presentation_delay_us: p.presentation_delay_us,
        })
    }

    /// After a filter field changes, drop a chosen preset that no longer matches
    /// it (so the picker and the force stay consistent).
    fn revalidate_preset(&mut self, is_mic: bool) {
        let (f, preset) = if is_mic {
            (self.manual.mic, self.manual.mic_preset.clone())
        } else {
            (self.manual.sink, self.manual.sink_preset.clone())
        };
        if !preset.is_empty() && !self.catalogue.iter().any(|p| p.name == preset && f.matches(p)) {
            if is_mic {
                self.manual.mic_preset.clear();
            } else {
                self.manual.sink_preset.clear();
            }
        }
    }

    /// The applied sink and microphone presets of the current LE stream, for the
    /// panel's explicit read-out: each with the standard catalogue name it maps
    /// to (when a custom one streamed) and its frame / octets / presentation
    /// delay. `None` when nothing LE is streaming.
    fn applied_presets(&self, cx: &Context<Self>) -> Option<String> {
        let snap = self.core.read(cx).snap()?;
        if snap.stream.state != ipc::StreamState::Streaming {
            return None;
        }
        let le = snap.stream.info.as_ref()?.le.as_ref()?;
        if le.preset.is_empty() {
            return None;
        }
        // FMA120 (FlooCast) notation: the Codec-in-Use string, then the applied
        // preset names for our own reference.
        if self.fma_notation {
            let khz = |hz: u32| format!("{:.1}", hz as f32 / 1000.0);
            let rate = if le.mic_rate_hz > 0 {
                format!("{}|{}", khz(le.rate_hz), khz(le.mic_rate_hz))
            } else {
                khz(le.rate_hz)
            };
            // The same end-to-end latency read two ways. FMA120's breakdown is the
            // optimistic signal path: encode (frame) + transport (max latency) +
            // decode (codec_delay_us, the LC3-derived decode latency — the device
            // never reports its decode time, FlooCast derives it the same way).
            // The guaranteed render bound is encode + presentation delay, where PD
            // already subsumes transport + decode + the jitter/sync margin, so the
            // two sums describe one interval, not additive parts.
            let enc = le.frame_us as f32 / 1000.0;
            let tr = le.transport_ms as f32;
            let dec = le.codec_delay_us as f32 / 1000.0;
            let pd = le.presentation_delay_us as f32 / 1000.0;
            let path = format!("{enc:.1}+{tr:.1}+{dec:.1} = {:.1}", enc + tr + dec);
            let bound = format!("{enc:.1}+{pd:.1} = {:.1}", enc + pd);
            let kbps = lc3_kbps(le.octets as u16, le.frame_us);
            let mut line = format!(
                "LC3 @ {rate}kHz {kbps} kbps   ·   FMA120 {path} ms   ·   real ≤ {bound} ms   ·   {}: {}",
                t("ui.codec_test.m_sink"),
                le.preset,
            );
            if !le.mic_preset.is_empty() {
                line.push_str(&format!(", {}: {}", t("ui.codec_test.m_mic"), le.mic_preset));
            }
            return Some(line);
        }
        // The standard catalogue name for a custom preset, by frame + octets.
        let std = |frame_us: u32, octets: u32, applied: &str| {
            self.catalogue
                .iter()
                .find(|p| u32::from(p.frame_us) == frame_us && u32::from(p.octets) == octets && p.name != applied)
                .map(|p| format!(" (≈ {})", p.name))
                .unwrap_or_default()
        };
        let mut line = format!(
            "{}: {}{} · {} · {} B / {} kbps · pd {} ms",
            t("ui.codec_test.m_sink"),
            le.preset,
            std(le.frame_us, le.octets, &le.preset),
            frame_ms_label(le.frame_us as u16),
            le.octets,
            lc3_kbps(le.octets as u16, le.frame_us),
            le.presentation_delay_us / 1000,
        );
        if !le.mic_preset.is_empty() {
            line.push_str(&format!(
                "    +    {}: {}{} · {} · {} B / {} kbps",
                t("ui.codec_test.m_mic"),
                le.mic_preset,
                std(le.mic_frame_us, le.mic_octets, &le.mic_preset),
                frame_ms_label(le.mic_frame_us as u16),
                le.mic_octets,
                lc3_kbps(le.mic_octets as u16, le.mic_frame_us),
            ));
        }
        Some(line)
    }

    /// One manual direction (sink or microphone): the six QoS filter dropdowns
    /// (each "Any" or a concrete value) laid out in a wrapping row and, when the
    /// filter is not fully set, the matching ready-made preset picker below. Each
    /// control writes straight back into `self.manual`.
    fn manual_qos_row(&self, is_mic: bool, palette: theme::Palette, cx: &mut Context<Self>) -> Div {
        let f = if is_mic { self.manual.mic } else { self.manual.sink };
        let preset = if is_mic { self.manual.mic_preset.clone() } else { self.manual.sink_preset.clone() };
        let busy = self.busy;
        let dir = if is_mic { "mic" } else { "sink" };
        let label = |key: &str| div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(t(key)));
        // FMA120 (FlooCast) notation relabels only the two forceable latency
        // columns: encode (frame) and transport (max latency). The third column
        // stays Presentation — it forces the presentation delay, which is a real
        // QoS knob and is NOT FlooCast's "decode". FlooCast's decode is the
        // derived codec delay, not settable, so it appears only in the read-out.
        let (frame_key, mtl_key, pd_key) = if self.fma_notation {
            ("ui.codec_test.m_encode", "ui.codec_test.m_transport", "ui.codec_test.m_pd")
        } else {
            ("ui.codec_test.m_frame", "ui.codec_test.m_mtl", "ui.codec_test.m_pd")
        };
        // With a concrete frame the octet count also yields a bitrate, so the
        // column shows both (e.g. "80/64 kbps") and its header says so.
        let octets_key = if f.frame_us.is_some() { "ui.codec_test.m_octets_bitrate" } else { "ui.codec_test.m_octets" };
        let row = div()
            .flex()
            .flex_wrap()
            .gap_x(theme::S3)
            .gap_y(theme::S2)
            .child(div().flex().flex_col().gap(theme::S1).w(px(108.)).child(label("ui.codec_test.m_rate")).child(
                ui::select_labelled(
                    format!("manual-{dir}-rate"),
                    t("ui.codec_test.m_rate"),
                    &f.rate_hz,
                    rate_choices(),
                    busy,
                    cx.listener(move |this, v: &Option<u32>, _, cx| {
                        let d = if is_mic { &mut this.manual.mic } else { &mut this.manual.sink };
                        d.rate_hz = *v;
                        this.revalidate_preset(is_mic);
                        this.persist();
                        cx.notify();
                    }),
                ),
            ))
            .child(div().flex().flex_col().gap(theme::S1).w(px(96.)).child(label(frame_key)).child(
                ui::select_labelled(
                    format!("manual-{dir}-frame"),
                    t("ui.codec_test.m_frame"),
                    &f.frame_us,
                    frame_choices(),
                    busy,
                    cx.listener(move |this, v: &Option<u16>, _, cx| {
                        let d = if is_mic { &mut this.manual.mic } else { &mut this.manual.sink };
                        d.frame_us = *v;
                        this.revalidate_preset(is_mic);
                        this.persist();
                        cx.notify();
                    }),
                ),
            ))
            .child(div().flex().flex_col().gap(theme::S1).w(px(132.)).child(label(octets_key)).child(
                ui::select_labelled(
                    format!("manual-{dir}-octets"),
                    t(octets_key),
                    &f.octets,
                    octets_choices(f.frame_us),
                    busy,
                    cx.listener(move |this, v: &Option<u16>, _, cx| {
                        let d = if is_mic { &mut this.manual.mic } else { &mut this.manual.sink };
                        d.octets = *v;
                        this.revalidate_preset(is_mic);
                        this.persist();
                        cx.notify();
                    }),
                ),
            ))
            .child(div().flex().flex_col().gap(theme::S1).w(px(80.)).child(label("ui.codec_test.m_rtn")).child(
                ui::select_labelled(
                    format!("manual-{dir}-rtn"),
                    t("ui.codec_test.m_rtn"),
                    &f.rtn,
                    rtn_choices(),
                    busy,
                    cx.listener(move |this, v: &Option<u8>, _, cx| {
                        let d = if is_mic { &mut this.manual.mic } else { &mut this.manual.sink };
                        d.rtn = *v;
                        this.revalidate_preset(is_mic);
                        this.persist();
                        cx.notify();
                    }),
                ),
            ))
            .child(div().flex().flex_col().gap(theme::S1).w(px(96.)).child(label(mtl_key)).child(ui::select_labelled(
                format!("manual-{dir}-mtl"),
                t("ui.codec_test.m_mtl"),
                &f.mtl_ms,
                mtl_choices(),
                busy,
                cx.listener(move |this, v: &Option<u16>, _, cx| {
                    let d = if is_mic { &mut this.manual.mic } else { &mut this.manual.sink };
                    d.mtl_ms = *v;
                    this.revalidate_preset(is_mic);
                    this.persist();
                    cx.notify();
                }),
            )))
            .child(div().flex().flex_col().gap(theme::S1).w(px(96.)).child(label(pd_key)).child(ui::select_labelled(
                format!("manual-{dir}-pd"),
                t("ui.codec_test.m_pd"),
                &f.pd_us,
                pd_choices(),
                busy,
                cx.listener(move |this, v: &Option<u32>, _, cx| {
                    let d = if is_mic { &mut this.manual.mic } else { &mut this.manual.sink };
                    d.pd_us = *v;
                    this.revalidate_preset(is_mic);
                    this.persist();
                    cx.notify();
                }),
            )));
        // Fully set → the exact-custom mode (no picker); otherwise append the
        // matching-preset picker to the end of the same filter row.
        if f.all_set() {
            return row;
        }
        let choices = preset_choices(&self.catalogue, &f);
        row.child(div().flex().flex_col().gap(theme::S1).w(px(240.)).child(label("ui.codec_test.m_preset")).child(
            ui::select_labelled(
                format!("manual-{dir}-preset"),
                t("ui.codec_test.m_preset"),
                &preset,
                choices,
                busy,
                cx.listener(move |this, v: &String, _, cx| {
                    if is_mic {
                        this.manual.mic_preset = v.clone();
                    } else {
                        this.manual.sink_preset = v.clone();
                    }
                    this.persist();
                    cx.notify();
                }),
            ),
        ))
    }

    /// The manual QoS panel shown above the tree: direction toggles, the sink
    /// and microphone QoS rows, the Audio Context, and Run. Lets the user force
    /// exactly a reference device's negotiated LC3 settings for an A/B listen.
    fn manual_panel(&self, palette: theme::Palette, cx: &mut Context<Self>) -> Div {
        let m = self.manual.clone();
        let busy = self.busy;
        let sink_qos = self.dir_qos(m.sink_on, &m.sink, &m.sink_preset);
        let mic_qos = self.dir_qos(m.mic_on, &m.mic, &m.mic_preset);
        let can_run = (sink_qos.is_some() || mic_qos.is_some()) && !self.device.is_empty();
        // All three options on one row, each a small switch with its label right
        // beside it: the two directions and the run-wide classic-A2DP drop.
        let toggles = ui::inline()
            .child(ui::check(
                "manual-sink-on",
                t("ui.codec_test.m_sink"),
                m.sink_on,
                busy,
                cx.listener(|this, v: &bool, _, cx| {
                    this.manual.sink_on = *v;
                    this.persist();
                    cx.notify();
                }),
            ))
            .child(ui::check(
                "manual-mic-on",
                t("ui.codec_test.m_mic"),
                m.mic_on,
                busy,
                cx.listener(|this, v: &bool, _, cx| {
                    this.manual.mic_on = *v;
                    this.persist();
                    cx.notify();
                }),
            ))
            .child(ui::check(
                "manual-suppress-classic",
                t("ui.codec_test.m_suppress"),
                m.suppress_classic,
                busy,
                cx.listener(|this, v: &bool, _, cx| {
                    this.manual.suppress_classic = *v;
                    this.persist();
                    cx.notify();
                }),
            ))
            .child(ui::check(
                "manual-fma-notation",
                t("ui.codec_test.m_fma"),
                self.fma_notation,
                busy,
                cx.listener(|this, v: &bool, _, cx| {
                    this.fma_notation = *v;
                    this.persist();
                    cx.notify();
                }),
            ));
        let context = div()
            .flex()
            .flex_col()
            .gap(theme::S1)
            .w(px(168.))
            .child(
                div()
                    .text_size(theme::FS_SMALL)
                    .text_color(palette.text_3)
                    .child(ui::text(t("ui.codec_test.m_context"))),
            )
            .child(ui::select_labelled(
                "manual-context",
                t("ui.codec_test.m_context"),
                &m.context,
                manual_context_choices(),
                busy,
                cx.listener(|this, v: &CodecAudioContext, _, cx| {
                    this.manual.context = *v;
                    this.persist();
                    cx.notify();
                }),
            ));
        // A compact read of what Run will force (the resolved QoS per direction).
        let mut parts = Vec::new();
        if let Some(q) = &sink_qos {
            parts.push(format!("{}: {}", t("ui.codec_test.m_sink"), qos_line(q)));
        }
        if let Some(q) = &mic_qos {
            parts.push(format!("{}: {}", t("ui.codec_test.m_mic"), qos_line(q)));
        }
        let summary = parts.join("  +  ");
        let run = ui::inline()
            .child(
                ui::button("manual-run", t("ui.codec_test.m_run"), ButtonKind::Default)
                    .loading(busy)
                    .disabled(busy || !can_run)
                    .on_click(cx.listener(|this, _, _, cx| this.run_custom(cx))),
            )
            // Wraps in a narrow window instead of running past the card
            .child(
                div()
                    .min_w_0()
                    .max_w_full()
                    .text_size(theme::FS_SMALL)
                    .text_color(palette.text_3)
                    .child(ui::text(summary)),
            );
        let mut body =
            div().flex().flex_col().gap(theme::S3).child(ui::hint(t("ui.codec_test.m_hint"), cx)).child(toggles);
        if m.sink_on {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .child(
                        div()
                            .text_size(theme::FS_SMALL)
                            .text_color(palette.text_2)
                            .child(ui::text(t("ui.codec_test.m_sink"))),
                    )
                    .child(self.manual_qos_row(false, palette, cx)),
            );
        }
        if m.mic_on {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .child(
                        div()
                            .text_size(theme::FS_SMALL)
                            .text_color(palette.text_2)
                            .child(ui::text(t("ui.codec_test.m_mic"))),
                    )
                    .child(self.manual_qos_row(true, palette, cx)),
            );
        }
        body = body.child(context).child(run);
        // The presets that actually took, explicitly, for sink and microphone.
        if let Some(applied) = self.applied_presets(cx) {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S1)
                    .child(
                        div()
                            .text_size(theme::FS_SMALL)
                            .text_color(palette.text_2)
                            .child(ui::text(t("ui.codec_test.m_applied"))),
                    )
                    .child(div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(applied))),
            );
        }
        body
    }

    /// The headphones offered in the picker, as `(address, name)`: exactly the
    /// list the Home screen shows — one entry per physical device (a dual-mode
    /// device's classic and LE sides are collapsed), name-disambiguated and in
    /// Home's order. The scan reads both sides of a device by its address.
    fn devices(&self, cx: &Context<Self>) -> Vec<(String, String)> {
        let Some(snap) = self.core.read(cx).snap() else { return Vec::new() };
        ui_model::profile::audio_entries(snap)
            .into_iter()
            .map(|e| {
                let name = if e.name.is_empty() { e.address.clone() } else { e.name };
                (e.address, name)
            })
            .collect()
    }

    /// Picks a headphone when none is chosen yet or the chosen one is gone:
    /// the device streaming/connected right now (what the tray reflects) if it
    /// is in the list, else the first one. Starting on the headphones actually
    /// in use keeps the tester in step with the live connection, so it never
    /// tests a different device than the one playing.
    fn pick_default_device(&mut self, cx: &Context<Self>) {
        // Without a state (a new connection) the chosen one is not gone
        if self.core.read(cx).snap().is_none() {
            return;
        }
        let devices = self.devices(cx);
        if devices.iter().any(|(a, _)| a.eq_ignore_ascii_case(&self.device)) {
            return;
        }
        let active = self.core.read(cx).snap().and_then(ui_model::profile::side_in_use);
        if let Some((addr, _)) = active
            && devices.iter().any(|(a, _)| a.eq_ignore_ascii_case(&addr))
        {
            self.device = addr;
            return;
        }
        self.device = devices.into_iter().next().map(|(a, _)| a).unwrap_or_default();
    }

    /// The name of the chosen headphone, for titles.
    fn device_name(&self, cx: &Context<Self>) -> String {
        self.devices(cx)
            .into_iter()
            .find(|(a, _)| a.eq_ignore_ascii_case(&self.device))
            .map(|(_, n)| n)
            .unwrap_or_default()
    }

    /// The adapter in use, for the "scans on" line.
    fn adapter_name(&self, cx: &Context<Self>) -> Option<String> {
        self.core.read(cx).snap().and_then(|s| s.adapter.active.as_ref().map(|a| a.display_name.clone()))
    }

    /// The chosen device's recorded scans.
    fn scans(&self) -> Option<&DeviceScans> {
        let key = self.device.to_uppercase();
        self.store.devices.get(&key)
    }

    fn reload_store(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<CodecTestStore>(Method::CodecTestStore, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            if let Ok(store) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.store = store;
                    // Fill the tree on first sight of a device: a declared scan
                    // reads advertised capabilities only (no audio), so it is
                    // safe to run unprompted. It records an entry even when the
                    // device advertised nothing, so this never loops.
                    if !this.device.is_empty() && !this.busy && this.scans().is_none() {
                        this.scan(CodecScanMode::Declared, cx);
                    } else {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Developer mode is on (shows developer-only codecs in the tree).
    fn dev_mode(&self, cx: &Context<Self>) -> bool {
        self.core.read(cx).snap().map(|s| s.settings.developer_mode).unwrap_or(false)
    }

    /// Game Mode (the vendor game codec) is on in Developer > LC3: its encoder
    /// runs only then, so the tester lists and forces `game_48` only then.
    fn vendor_game_on(&self, cx: &Context<Self>) -> bool {
        self.core.read(cx).snap().is_some_and(|s| s.settings.developer_mode && s.settings.dev_debug.le_game_mode)
    }

    /// How long a forced stream must stay up before the sweep calls it stable
    /// (`settings.codec_test_stability_secs`); a drop within it marks Unstable.
    fn stability_dwell(&self, cx: &Context<Self>) -> Duration {
        let secs = self.core.read(cx).snap().map(|s| s.settings.codec_test_stability_secs).unwrap_or(15);
        Duration::from_secs(u64::from(secs.clamp(1, 120)))
    }

    fn scan(&mut self, mode: CodecScanMode, cx: &mut Context<Self>) {
        if self.device.is_empty() {
            return;
        }
        self.busy = true;
        cx.notify();
        let task =
            app::run(app::request::<DeviceScans>(Method::CodecTestScan { device: self.device.clone(), mode }, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.reload_store(cx);
            });
        })
        .detach();
    }

    /// Reset the current device's recorded verdicts before a fresh run, then
    /// reload the store. A plain run only raises (carries old evidence forward);
    /// resetting first clears it so the next run measures from scratch.
    /// `targets` None clears the whole device; `Some` clears only those cells
    /// (one branch), leaving the rest.
    fn reset(&mut self, targets: Option<Vec<CodecTestTarget>>, cx: &mut Context<Self>) {
        if self.device.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let device = self.device.clone();
        let task = app::run(app::request::<DeviceScans>(Method::CodecTestReset { device, targets }, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.reload_store(cx);
            });
        })
        .detach();
    }

    /// Reset just one branch's cells (its leaves' targets), leaving the rest of
    /// the device's verdicts in place.
    fn reset_branch(&mut self, branch_id: &str, cx: &mut Context<Self>) {
        let targets = self.leaves_under(branch_id, cx).into_iter().map(|(_, t, _)| t).collect::<Vec<_>>();
        if !targets.is_empty() {
            self.reset(Some(targets), cx);
        }
    }

    /// L3: play or stop the short test signal (the core caps it at half
    /// volume).
    fn play(&mut self, on: bool, cx: &mut Context<Self>) {
        // A sweep owns the stream; its own resume handles the tone at the end.
        if self.sweep.is_some() {
            return;
        }
        self.busy = true;
        cx.notify();
        let task = app::run(app::request::<bool>(Method::CodecTestSignal { on }, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(playing) = r {
                    this.playing = playing;
                }
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// "Start test sound" on a leaf: force that leaf's own codec onto the device
    /// first, then play the exploring tone over it — so the tone is heard on
    /// exactly the codec the menu was opened on, not on whatever happened to be
    /// streaming (or nothing). `on` false just stops the tone and restores the
    /// source. A sweep owns the stream, so this is inert during one.
    fn play_leaf(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.sweep.is_some() {
            return;
        }
        if !on {
            self.play(false, cx);
            return;
        }
        let Some(target) = self.selected_target(cx) else { return };
        if self.device.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        // Forcing restarts the stream, which clears any tone; reflect that.
        self.playing = false;
        cx.notify();
        let device = self.device.clone();
        let stability = self.stability_dwell(cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let never = AtomicBool::new(false);
            let (outcome, _played) = force_streaming(&this, cx, &device, &target, &never, stability).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                // Only play the tone if the forced codec actually came up and
                // stayed; otherwise there is no stream to put it on.
                if outcome == ForceOutcome::Stable {
                    this.play(true, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Orange for an unstable rollup (negotiated then dropped) — there is no palette
/// slot for it, so a fixed orange hue (~33°) distinct from the amber warn/yellow.
const ORANGE: Hsla = Hsla { h: 0.092, s: 0.9, l: 0.55, a: 1.0 };

/// The palette colour of a rollup.
fn rollup_color(c: RollupColor, p: theme::Palette) -> Hsla {
    match c {
        RollupColor::Green => p.good,
        RollupColor::Yellow => p.warn,
        RollupColor::Orange => ORANGE,
        RollupColor::Red => p.bad,
        RollupColor::Declared => p.accent_fill,
        RollupColor::Grey => p.text_3,
    }
}

/// A short language-key label for a verdict.
fn verdict_key(v: CodecVerdict) -> &'static str {
    match v {
        CodecVerdict::Untested => "ui.codec_test.v_untested",
        CodecVerdict::Declared => "ui.codec_test.v_declared",
        CodecVerdict::Negotiated => "ui.codec_test.v_negotiated",
        CodecVerdict::Unstable => "ui.codec_test.v_unstable",
        CodecVerdict::Heard => "ui.codec_test.v_heard",
        CodecVerdict::Failed => "ui.codec_test.v_failed",
    }
}

/// The i18n key of an Audio Context's name (the branch selector and label).
fn context_key(ctx: CodecAudioContext) -> &'static str {
    match ctx {
        CodecAudioContext::Auto => "ui.codec_test.context_auto",
        CodecAudioContext::Unspecified => "ui.codec_test.context_unspecified",
        CodecAudioContext::Conversational => "ui.codec_test.context_conversational",
        CodecAudioContext::Media => "ui.codec_test.context_media",
        CodecAudioContext::Game => "ui.codec_test.context_game",
    }
}

/// A sampling rate as "48 kHz" (the manual panel's rate dropdown).
fn khz_label(hz: u32) -> String {
    if hz.is_multiple_of(1000) { format!("{} kHz", hz / 1000) } else { format!("{:.1} kHz", hz as f32 / 1000.0) }
}

/// A frame duration as "7.5 ms" / "10 ms".
fn frame_ms_label(frame_us: u16) -> String {
    if frame_us == 7_500 { "7.5 ms".to_string() } else { format!("{} ms", frame_us / 1000) }
}

/// The manual panel's filter dropdown value lists: "Any" (no filter) first, then
/// values wide enough to reproduce any standard LC3 / GMAP config (and a
/// reference device's readouts).
fn rate_choices() -> Vec<Choice<Option<u32>>> {
    std::iter::once(Choice::new(None, t("ui.codec_test.m_any")))
        .chain([8_000u32, 16_000, 24_000, 32_000, 48_000].into_iter().map(|r| Choice::new(Some(r), khz_label(r))))
        .collect()
}
fn frame_choices() -> Vec<Choice<Option<u16>>> {
    std::iter::once(Choice::new(None, t("ui.codec_test.m_any")))
        .chain([7_500u16, 10_000].into_iter().map(|f| Choice::new(Some(f), frame_ms_label(f))))
        .collect()
}
/// LC3 bitrate in kbps for `octets` bytes per `frame_us` frame (0 if no frame).
fn lc3_kbps(octets: u16, frame_us: u32) -> u32 {
    if frame_us == 0 {
        return 0;
    }
    (u32::from(octets) * 8000 + frame_us / 2) / frame_us
}
fn octets_choices(frame_us: Option<u16>) -> Vec<Choice<Option<u16>>> {
    std::iter::once(Choice::new(None, t("ui.codec_test.m_any")))
        .chain([26u16, 30, 40, 45, 60, 75, 80, 90, 100, 117, 120, 130, 155].into_iter().map(|o| {
            let label = match frame_us {
                Some(fr) => format!("{o}/{} kbps", lc3_kbps(o, fr.into())),
                None => o.to_string(),
            };
            Choice::new(Some(o), label)
        }))
        .collect()
}
fn rtn_choices() -> Vec<Choice<Option<u8>>> {
    std::iter::once(Choice::new(None, t("ui.codec_test.m_any")))
        .chain((1u8..=13).map(|n| Choice::new(Some(n), n.to_string())))
        .collect()
}
fn mtl_choices() -> Vec<Choice<Option<u16>>> {
    std::iter::once(Choice::new(None, t("ui.codec_test.m_any")))
        .chain([5u16, 8, 10, 15, 20, 40, 75, 95, 100].into_iter().map(|n| Choice::new(Some(n), format!("{n} ms"))))
        .collect()
}
fn pd_choices() -> Vec<Choice<Option<u32>>> {
    std::iter::once(Choice::new(None, t("ui.codec_test.m_any")))
        .chain(
            [10_000u32, 15_000, 20_000, 40_000, 60_000]
                .into_iter()
                .map(|us| Choice::new(Some(us), format!("{} ms", us / 1000))),
        )
        .collect()
}

/// A catalogue preset's label for the picker: name and full QoS.
fn preset_opt_label(p: &ipc::CodecPresetQos) -> String {
    format!(
        "{} · {} · {} · {} B · rtn {} · {} ms · pd {} ms",
        p.name,
        khz_label(p.rate_hz),
        frame_ms_label(p.frame_us),
        p.octets,
        p.rtn,
        p.max_transport_latency_ms,
        p.presentation_delay_us / 1000,
    )
}

/// The preset-picker choices: an empty "pick one" entry first, then every
/// catalogue preset matching the direction's filter (all presets when the
/// filter is empty).
fn preset_choices(cat: &[ipc::CodecPresetQos], f: &QosFilter) -> Vec<Choice<String>> {
    // Largest first: by rate, then octets (bitrate), then name.
    let mut matched: Vec<&ipc::CodecPresetQos> = cat.iter().filter(|p| f.matches(p)).collect();
    matched.sort_by(|a, b| b.rate_hz.cmp(&a.rate_hz).then(b.octets.cmp(&a.octets)).then(a.name.cmp(&b.name)));
    std::iter::once(Choice::new(String::new(), t("ui.codec_test.m_pick")))
        .chain(matched.into_iter().map(|p| Choice::new(p.name.clone(), preset_opt_label(p))))
        .collect()
}

/// A compact one-line QoS summary for the Run read-out.
fn qos_line(q: &ipc::CustomLc3Qos) -> String {
    format!(
        "{} · {} · {} B · rtn {} · {} ms · pd {} ms",
        khz_label(q.rate_hz),
        frame_ms_label(q.frame_us),
        q.octets,
        q.rtn,
        q.max_transport_latency_ms,
        q.presentation_delay_us / 1000,
    )
}
fn manual_context_choices() -> Vec<Choice<CodecAudioContext>> {
    [
        CodecAudioContext::Auto,
        CodecAudioContext::Unspecified,
        CodecAudioContext::Conversational,
        CodecAudioContext::Media,
        CodecAudioContext::Game,
    ]
    .into_iter()
    .map(|c| Choice::new(c, t(context_key(c))))
    .collect()
}

impl CodecTest {
    /// The codec tree for the chosen device: one row per node, indented by
    /// depth, each with its rollup colour. The Declared filter keeps branches
    /// and only the leaves that have a recorded result; All shows the whole
    /// catalogue. A collapsed branch hides its descendants. Branch rows toggle
    /// collapse on click; leaf rows select for the Test button.
    fn tree_view(&self, cx: &mut Context<Self>, palette: theme::Palette) -> Div {
        let show_all = self.show_all;
        let nodes: Vec<CodecNode> = ui_model::view::codec_tree::codec_tree(
            &self.store,
            &self.device,
            self.dev_mode(cx),
            self.vendor_game_on(cx),
        )
        .into_iter()
        .filter(|n| show_all || n.branch || n.known)
        .filter(|n| !self.hidden_by_collapse(&n.id))
        .collect();
        let mut rows = Vec::with_capacity(nodes.len());
        for n in nodes {
            rows.push(self.tree_row(n, palette, cx));
        }
        div().flex().flex_col().gap(theme::S1).children(rows)
    }

    /// A node is hidden when one of its ancestor branches is collapsed (ids are
    /// `/`-separated paths, so an ancestor is a strict path prefix).
    fn hidden_by_collapse(&self, id: &str) -> bool {
        self.collapsed
            .iter()
            .any(|c| id.len() > c.len() && id.starts_with(c.as_str()) && id.as_bytes()[c.len()] == b'/')
    }

    /// One tree row. A dot of the rollup colour, an indent by depth, a +/−
    /// marker on a branch, the label, and the verdict word for a known leaf.
    /// Branch rows toggle collapse; leaf rows select.
    fn tree_row(&self, n: CodecNode, palette: theme::Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The leading dot shows the leaf as a whole: a duplex whose sink works but
        // whose microphone does not reads half (yellow), even though the sink word
        // beside it stays "negotiated". The sink and mic words name each direction.
        let color = rollup_color(row_overall(n.color, n.mic_color), palette);
        let indent = px(f32::from(n.depth) * 18.);
        // The leaf a running sweep is testing right now: its row gets an accent
        // border and a ▶ marker so it is easy to follow which codec is live.
        let testing = !n.branch && self.sweep.as_ref().is_some_and(|s| s.current_id == n.id);
        let marker = if n.branch {
            if self.collapsed.contains(&n.id) { "+" } else { "−" }
        } else if testing {
            "▶"
        } else {
            ""
        };
        let marker_color = if testing { palette.accent_fill } else { palette.text_2 };
        let mut row = div()
            .id(SharedString::from(format!("ct-row-{}", n.id)))
            .flex()
            .items_center()
            .gap(theme::S2)
            .pl(indent)
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .text_size(theme::FS_SMALL)
                    .text_color(marker_color)
                    .child(ui::text(marker.to_string())),
            )
            .child(dot(n.known, color));
        if n.branch {
            // LE branches show their Audio Context after the profile name
            // ("BAP Balanced · Conversational"); the branch menu changes it.
            let label = if n.id.starts_with("le/") && n.id != "le" {
                format!("{} · {}", n.label, t(context_key(self.effective_context(&n.id))))
            } else {
                n.label.clone()
            };
            row = row.child(div().text_size(theme::FS_SMALL).text_color(palette.text_2).child(ui::text(label)));
            let id = n.id.clone();
            row = row.on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&id) {
                    this.collapsed.insert(id.clone());
                }
                cx.notify();
            }));
            let rid = n.id.clone();
            row = row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.open_branch_menu(rid.clone(), ev.position, window, cx);
                }),
            );
        } else {
            row = row
                .child(div().font_family(theme::FONT_MONO).text_size(theme::FS_SMALL).child(ui::text(n.label.clone())));
            if !n.detail.is_empty() {
                row = row.child(
                    div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(n.detail.clone())),
                );
            }
            if n.color != RollupColor::Grey {
                // On a failed LC3 leaf, say which codec ran in its place (the
                // forced one never took) — e.g. "— failed → 32_2_2".
                let mut word = format!("— {}", t(color_word(n.color)));
                if n.color == RollupColor::Red
                    && let Some(TestTarget::Lc3 { preset, mic, game, mic_preset }) = n.target.as_ref()
                    && let Some(played) = self.scans().and_then(|d| {
                        ui_model::view::codec_test::lc3_played(d, preset, *mic, *game, mic_preset.as_deref())
                    })
                {
                    word = format!("{word} → {played}");
                }
                row = row.child(div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(word)));
            }
            // A game-duplex leaf also shows the microphone (source) direction:
            // its own dot and word beside the sink's, so a green sink next to a
            // red microphone is visible at a glance. Grey (never evaluated) is
            // left off.
            if let Some(mc) = n.mic_color.filter(|c| *c != RollupColor::Grey) {
                row = row.child(dot(true, rollup_color(mc, palette))).child(
                    div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(format!(
                        "{} {}",
                        t("ui.codec_test.mic_prefix"),
                        t(color_word(mc))
                    ))),
                );
            }
            if self.selected.as_deref() == Some(n.id.as_str()) {
                row = row.bg(palette.surface_3).rounded(theme::RADIUS);
            }
            if testing {
                row = row.bg(palette.surface_3).rounded(theme::RADIUS).border_1().border_color(palette.accent_fill);
            }
            let id = n.id.clone();
            row = row.on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(id.clone());
                cx.notify();
            }));
            let rid = n.id.clone();
            row = row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.selected = Some(rid.clone());
                    this.open_leaf_menu(rid.clone(), ev.position, window, cx);
                }),
            );
        }
        row
    }

    /// The force/mark target of the leaf with this id (classic codec or LC3
    /// preset); None for a branch or a voice codec (forcing/marking voice codecs
    /// comes in a later stage).
    fn target_of(&self, id: &str, cx: &Context<Self>) -> Option<CodecTestTarget> {
        let node = ui_model::view::codec_tree::codec_tree(
            &self.store,
            &self.device,
            self.dev_mode(cx),
            self.vendor_game_on(cx),
        )
        .into_iter()
        .find(|n| n.id == id)?;
        match node.target? {
            TestTarget::Classic(codec) => Some(CodecTestTarget::Classic { codec }),
            TestTarget::Lc3 { preset, mic, game, mic_preset } => {
                // The forced sink streams under the branch's Audio Context (the
                // chosen one, or the profile's typical when Auto). The branch is
                // the leaf id without its last segment ("le/media/48_6_2").
                let branch = id.rsplit_once('/').map_or("", |(b, _)| b);
                let audio_context = self.effective_context(branch);
                Some(CodecTestTarget::Lc3 { preset, mic, game, mic_preset, audio_context })
            }
            TestTarget::Voice(codec) => Some(CodecTestTarget::Voice { codec }),
            TestTarget::Stub => None,
        }
    }

    /// The target of the currently selected leaf.
    fn selected_target(&self, cx: &Context<Self>) -> Option<CodecTestTarget> {
        self.target_of(self.selected.as_ref()?, cx)
    }

    /// Does the live stream carry the codec/preset we forced? Compares the
    /// snapshot's reported codec (classic) or LC3 preset (LE) against `target`.
    /// Used to tell a real switch from the device staying on its previous codec.
    fn live_is_target(&self, target: &CodecTestTarget, cx: &Context<Self>) -> bool {
        let Some(snap) = self.core.read(cx).snap() else { return false };
        let Some(info) = snap.stream.info.as_ref() else { return false };
        match target {
            // The vendor game forms ("game_48", "game_48_tws") fold onto game_48.
            CodecTestTarget::Lc3 { preset, .. } => info.le.as_ref().is_some_and(|le| {
                let live = if le.preset.starts_with("game_") { "game_48" } else { le.preset.as_str() };
                live == preset
            }),
            // Classic: the stream reports the codec's display name; map the
            // target's key to that name (mirrors the core's scan matching).
            CodecTestTarget::Classic { codec } => {
                info.le.is_none()
                    && ui_model::view::codec_tree::classic_codec_name(codec).is_some_and(|name| info.codec == name)
            }
            // Voice: the call link reports its codec key ("cvsd" / "msbc" /
            // "lc3_swb") in VoiceStatus once the SCO / LE call link is up.
            CodecTestTarget::Voice { codec } => {
                snap.stream.voice.as_ref().is_some_and(|v| v.codec.eq_ignore_ascii_case(codec))
            }
        }
    }

    /// The codec/preset the stream is carrying right now, as a short label: an
    /// LC3 preset name (the vendor game forms folded onto "game_48"), else the
    /// classic codec's display name. `None` when nothing is streaming. Used to
    /// say which codec ran when a forced one did not take.
    fn live_codec_label(&self, cx: &Context<Self>) -> Option<String> {
        let snap = self.core.read(cx).snap()?;
        let info = snap.stream.info.as_ref()?;
        match &info.le {
            Some(le) if !le.preset.is_empty() => {
                Some(if le.preset.starts_with("game_") { "game_48".to_string() } else { le.preset.clone() })
            }
            _ => (!info.codec.is_empty()).then(|| info.codec.clone()),
        }
    }

    /// How a forced stream is progressing. `Up` only once it is streaming the
    /// forced codec/preset (so a scan taken right after records the real
    /// result); `WrongCodec` when a stream is up but on a *different* codec — the
    /// device has not switched (it may still be mid-renegotiation, or it refused
    /// and kept the previous one).
    fn force_progress(&self, target: &CodecTestTarget, cx: &Context<Self>) -> ForceProgress {
        let Some(snap) = self.core.read(cx).snap() else { return ForceProgress::Waiting };
        match snap.stream.state {
            ipc::StreamState::Streaming => {
                let reported = snap
                    .stream
                    .info
                    .as_ref()
                    .is_some_and(|i| i.le.as_ref().map_or(!i.codec.is_empty(), |le| !le.preset.is_empty()));
                if !reported {
                    ForceProgress::Waiting
                } else if self.live_is_target(target, cx) {
                    ForceProgress::Up
                } else {
                    ForceProgress::WrongCodec
                }
            }
            ipc::StreamState::Error | ipc::StreamState::Idle => ForceProgress::Failed,
            ipc::StreamState::Connecting | ipc::StreamState::Reconnecting => ForceProgress::Waiting,
        }
    }

    /// Stage 2: force the selected codec/preset onto the device (a transient
    /// stream, no saved profile touched), retrying a few times if it does not
    /// come up (LE Audio often needs it), then run a Quick scan so the
    /// live-negotiated result is recorded. Forcing restarts the stream, which
    /// stops the test tone; if the tone was on, resume it so it keeps playing
    /// across tests — but never start it unasked over the user's own audio.
    fn test_leaf(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selected_target(cx) else { return };
        if self.device.is_empty() || self.busy {
            return;
        }
        let resume_tone = self.playing;
        self.busy = true;
        // The stream restart clears the tone; reflect that until it is resumed.
        self.playing = false;
        cx.notify();
        let device = self.device.clone();
        let stability = self.stability_dwell(cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let never = AtomicBool::new(false);
            let (outcome, played) = force_streaming(&this, cx, &device, &target, &never, stability).await;
            // Record what negotiated with a Quick scan first, then — if the link
            // came up and dropped — override this target's cell to Unstable (a
            // direct set, which wins over the scan's Negotiated).
            let Ok(scan) = this.update(cx, |this, cx| {
                let device = this.device.clone();
                app::run(
                    app::request::<DeviceScans>(Method::CodecTestScan { device, mode: CodecScanMode::Quick }, cx),
                    cx,
                )
            }) else {
                return;
            };
            scan.await;
            // The scan records whatever actually streamed; override this
            // target's own cell when the force told us more than the scan can:
            // Unstable (came up then dropped) or Failed (a stream stayed up on
            // another codec — the forced one never took).
            if let Some(verdict) = outcome_override(outcome) {
                let marked = this.update(cx, |this, cx| {
                    let device = this.device.clone();
                    let target = target.clone();
                    let played = played.clone();
                    app::run(
                        app::request::<DeviceScans>(
                            Method::CodecTestMark { device, target, verdict, played, mic_verdict: None },
                            cx,
                        ),
                        cx,
                    )
                });
                if let Ok(marked) = marked {
                    marked.await;
                }
            } else if outcome == ForceOutcome::Stable && is_lc3_duplex(&target) {
                mark_duplex(&this, cx, &target).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if resume_tone {
                    this.play(true, cx);
                }
                this.reload_store(cx);
            });
        })
        .detach();
    }

    /// Record the user's manual verdict (works / doesn't work) for one target.
    /// Allowed while a sweep runs so the user can correct an already-tested leaf
    /// on the fly without waiting for the whole run to finish: during a sweep the
    /// `busy` flag belongs to the sweep, so a mark must not touch it (CodecTestMark
    /// only writes a cell — it starts no stream, so it does not disturb the run).
    fn mark(&mut self, target: CodecTestTarget, verdict: CodecVerdict, cx: &mut Context<Self>) {
        if self.device.is_empty() {
            return;
        }
        let during_sweep = self.sweep.is_some();
        // Outside a sweep, `busy` means another single op (scan/force/play) is
        // mid-flight: do not start a mark on top of it.
        if self.busy && !during_sweep {
            return;
        }
        if !during_sweep {
            self.busy = true;
        }
        cx.notify();
        let device = self.device.clone();
        let task = app::run(
            app::request::<DeviceScans>(
                Method::CodecTestMark { device, target, verdict, played: None, mic_verdict: None },
                cx,
            ),
            cx,
        );
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                // Clear busy only if we set it (no sweep owns it now).
                if this.sweep.is_none() {
                    this.busy = false;
                }
                this.reload_store(cx);
            });
        })
        .detach();
    }

    /// The forceable leaves under a branch, in tree order, as
    /// `(id, target, colour)`. Honours the current Declared / All filter and
    /// skips voice codecs (no force path yet). The colour lets a resume sweep
    /// skip leaves already green (working).
    fn leaves_under(&self, branch_id: &str, cx: &Context<Self>) -> Vec<(String, CodecTestTarget, RollupColor)> {
        let show_all = self.show_all;
        // Every leaf of the branch is forced under the branch's Audio Context.
        let audio_context = self.effective_context(branch_id);
        ui_model::view::codec_tree::codec_tree(&self.store, &self.device, self.dev_mode(cx), self.vendor_game_on(cx))
            .into_iter()
            .filter(|n| !n.branch && (show_all || n.known))
            .filter(|n| {
                n.id.len() > branch_id.len() && n.id.starts_with(branch_id) && n.id.as_bytes()[branch_id.len()] == b'/'
            })
            .filter_map(|n| {
                let target = match n.target? {
                    TestTarget::Classic(codec) => CodecTestTarget::Classic { codec },
                    TestTarget::Lc3 { preset, mic, game, mic_preset } => {
                        CodecTestTarget::Lc3 { preset, mic, game, mic_preset, audio_context }
                    }
                    TestTarget::Voice(codec) => CodecTestTarget::Voice { codec },
                    TestTarget::Stub => return None,
                };
                Some((n.id, target, n.color))
            })
            .collect()
    }

    /// The display label of a node id.
    fn node_label(&self, id: &str, cx: &Context<Self>) -> Option<String> {
        ui_model::view::codec_tree::codec_tree(&self.store, &self.device, self.dev_mode(cx), self.vendor_game_on(cx))
            .into_iter()
            .find(|n| n.id == id)
            .map(|n| n.label)
    }

    /// Stage 3: sweep a whole branch — every forceable leaf under it, in order.
    fn start_sweep(&mut self, branch_id: String, cx: &mut Context<Self>) {
        let queue = self.leaves_under(&branch_id, cx).into_iter().map(|(id, t, _)| (id, t)).collect();
        let label = self.node_label(&branch_id, cx).unwrap_or_default();
        self.run_sweep(label, queue, cx);
    }

    /// Resume a branch's sweep after an interruption, skipping what already
    /// works: force only the leaves under it that are not green (untested,
    /// declared-only, failed or unstable), so a stopped run need not start over.
    fn start_sweep_pending(&mut self, branch_id: String, cx: &mut Context<Self>) {
        let queue = self
            .leaves_under(&branch_id, cx)
            .into_iter()
            .filter(|(_, _, color)| *color != RollupColor::Green)
            .map(|(id, t, _)| (id, t))
            .collect();
        let label = self.node_label(&branch_id, cx).unwrap_or_default();
        self.run_sweep(label, queue, cx);
    }

    /// Continue a sweep from one leaf onward: force this leaf and every later
    /// leaf in its branch (the right-click "Continue from here"). Lets the user
    /// pick up where an interrupted run left off without redoing the earlier
    /// leaves.
    fn start_sweep_from(&mut self, leaf_id: String, cx: &mut Context<Self>) {
        let Some((branch_id, _)) = leaf_id.rsplit_once('/') else { return };
        let branch_id = branch_id.to_string();
        let queue = self
            .leaves_under(&branch_id, cx)
            .into_iter()
            .map(|(id, t, _)| (id, t))
            .skip_while(|(id, _)| id != &leaf_id)
            .collect();
        let label = self.node_label(&branch_id, cx).unwrap_or_default();
        self.run_sweep(label, queue, cx);
    }

    /// Run a sweep over a prepared queue of `(leaf id, target)`. Force each in
    /// turn (like [`CodecTest::test_leaf`]), waiting for the stream to negotiate
    /// and recording the result with a Quick scan, updating progress as it goes.
    /// Stops early when the user presses Stop. The test tone, if it was on, is
    /// off during the sweep (each force restarts the stream) and resumed at the
    /// end.
    fn run_sweep(&mut self, branch_label: String, queue: Vec<(String, CodecTestTarget)>, cx: &mut Context<Self>) {
        if self.device.is_empty() || self.busy || self.sweep.is_some() {
            return;
        }
        if queue.is_empty() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let resume_tone = self.playing;
        self.playing = false;
        self.busy = true;
        // A fresh run clears any earlier "receiver dropped" note.
        self.sweep_note = None;
        self.sweep = Some(Sweep {
            stop: stop.clone(),
            pos: 0,
            total: queue.len(),
            branch: branch_label,
            current: String::new(),
            current_id: String::new(),
        });
        cx.notify();
        let device = self.device.clone();
        let stability = self.stability_dwell(cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            for (i, (id, target)) in queue.into_iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let label = id.rsplit('/').next().unwrap_or(&id).to_string();
                if this
                    .update(cx, |this, cx| {
                        if let Some(s) = &mut this.sweep {
                            s.pos = i;
                            s.current = label.clone();
                            s.current_id = id.clone();
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                // Force this leaf's codec/preset, retrying if it does not come
                // up (LE Audio often needs it); Stop aborts between tries.
                let (outcome, played) = force_streaming(&this, cx, &device, &target, &stop, stability).await;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Record what negotiated, then refresh the store so the tree
                // shows the new result before the next leaf.
                let Ok(scan) = this.update(cx, |this, cx| {
                    let device = this.device.clone();
                    app::run(
                        app::request::<DeviceScans>(Method::CodecTestScan { device, mode: CodecScanMode::Quick }, cx),
                        cx,
                    )
                }) else {
                    return;
                };
                scan.await;
                // Override this leaf's own cell when the force knew more than the
                // scan: Unstable (came up then dropped) or Failed (a stream stayed
                // up on another codec — this leaf's codec never took).
                if let Some(verdict) = outcome_override(outcome) {
                    let Ok(marked) = this.update(cx, |this, cx| {
                        let device = this.device.clone();
                        let target = target.clone();
                        let played = played.clone();
                        app::run(
                            app::request::<DeviceScans>(
                                Method::CodecTestMark { device, target, verdict, played, mic_verdict: None },
                                cx,
                            ),
                            cx,
                        )
                    }) else {
                        return;
                    };
                    marked.await;
                } else if outcome == ForceOutcome::Stable && is_lc3_duplex(&target) {
                    mark_duplex(&this, cx, &target).await;
                }
                let Ok(store) = this.update(cx, |_, cx| app::request::<CodecTestStore>(Method::CodecTestStore, cx))
                else {
                    return;
                };
                if let Ok(store) = store.await {
                    let _ = this.update(cx, |this, cx| {
                        this.store = store;
                        cx.notify();
                    });
                }
                // The receiver dropped the link on this codec (it came up, then
                // the device terminated it within the dwell): stop the run here
                // — on the problematic codec, already recorded Unstable above —
                // and say so, rather than hammering a device that is dropping
                // through every remaining codec.
                if outcome == ForceOutcome::Unstable {
                    let note = t!("ui.codec_test.receiver_dropped", label.clone());
                    let _ = this.update(cx, |this, cx| {
                        this.sweep_note = Some(note);
                        cx.notify();
                    });
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.sweep = None;
                this.busy = false;
                if resume_tone {
                    this.play(true, cx);
                }
                this.reload_store(cx);
            });
        })
        .detach();
    }

    /// Ask the running sweep to stop after the current leaf.
    fn stop_sweep(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &self.sweep {
            s.stop.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// Build and open the right-click menu for a branch: sweep it, or
    /// collapse / expand it.
    fn open_branch_menu(&mut self, id: String, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let collapsed = self.collapsed.contains(&id);
        let busy = self.busy;
        // LE branches carry a per-branch Audio Context selector; the current
        // choice (Auto by default) gets a marker in the menu.
        let is_le = id.starts_with("le/") && id != "le";
        let current_ctx = self.contexts.get(&id).copied().unwrap_or_default();
        let weak = cx.entity().downgrade();
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            let (wsweep, wpending, wreset, wtoggle) = (weak.clone(), weak.clone(), weak.clone(), weak.clone());
            let (id_sweep, id_pending, id_reset, id_toggle) = (id.clone(), id.clone(), id.clone(), id.clone());
            let toggle = if collapsed { t("ui.codec_test.menu_expand") } else { t("ui.codec_test.menu_collapse") };
            let mut menu = menu
                .item(menu_command(t("ui.codec_test.menu_sweep").into(), busy).on_click(
                    move |_: &ClickEvent, _, cx| {
                        let id = id_sweep.clone();
                        let _ = wsweep.update(cx, |this, cx| this.start_sweep(id, cx));
                    },
                ))
                .item(menu_command(t("ui.codec_test.menu_sweep_pending").into(), busy).on_click(
                    move |_: &ClickEvent, _, cx| {
                        let id = id_pending.clone();
                        let _ = wpending.update(cx, |this, cx| this.start_sweep_pending(id, cx));
                    },
                ))
                .item(menu_command(t("ui.codec_test.menu_reset_branch").into(), busy).on_click(
                    move |_: &ClickEvent, _, cx| {
                        let id = id_reset.clone();
                        let _ = wreset.update(cx, |this, cx| this.reset_branch(&id, cx));
                    },
                ))
                .separator()
                .item(menu_command(toggle.into(), false).on_click(move |_: &ClickEvent, _, cx| {
                    let id = id_toggle.clone();
                    let _ = wtoggle.update(cx, |this, cx| {
                        if !this.collapsed.remove(&id) {
                            this.collapsed.insert(id);
                        }
                        cx.notify();
                    });
                }));
            // Audio Context selector (LE branches only): Auto, then the four
            // explicit contexts; the one in force is marked.
            if is_le {
                menu = menu.separator();
                for ctx in [
                    CodecAudioContext::Auto,
                    CodecAudioContext::Unspecified,
                    CodecAudioContext::Conversational,
                    CodecAudioContext::Media,
                    CodecAudioContext::Game,
                ] {
                    let w = weak.clone();
                    let bid = id.clone();
                    let mark = if ctx == current_ctx { "• " } else { "   " };
                    let label = format!("{mark}{}", t(context_key(ctx)));
                    menu = menu.item(menu_command(label.into(), false).on_click(move |_: &ClickEvent, _, cx| {
                        let bid = bid.clone();
                        let _ = w.update(cx, |this, cx| {
                            this.set_branch_context(&bid, ctx);
                            cx.notify();
                        });
                    }));
                }
            }
            menu
        });
        menu.focus_handle(cx).focus(window, cx);
        self.menu_sub = Some(cx.subscribe_in(&menu, window, |this: &mut Self, _, _: &DismissEvent, _, cx| {
            this.menu = None;
            cx.notify();
        }));
        self.menu = Some((menu, at));
        cx.notify();
    }

    /// Build and open the right-click menu for the leaf with this id: run the
    /// test, start/stop the signal, and mark it working or not.
    fn open_leaf_menu(&mut self, id: String, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target_of(&id, cx) else {
            // A stub leaf (no force path yet, e.g. the voice/call codecs): open a
            // menu with one disabled note so the right-click is not silent.
            let menu = PopupMenu::build(window, cx, move |menu, _, _| {
                menu.item(menu_command(t("ui.codec_test.menu_not_yet").into(), true))
            });
            menu.focus_handle(cx).focus(window, cx);
            self.menu_sub = Some(cx.subscribe_in(&menu, window, |this: &mut Self, _, _: &DismissEvent, _, cx| {
                this.menu = None;
                cx.notify();
            }));
            self.menu = Some((menu, at));
            cx.notify();
            return;
        };
        let playing = self.playing;
        // Test and the test tone need a free stream, so they are off while a run
        // (or any op) is busy; the manual marks below stay available so the user
        // can correct an already-tested leaf mid-run.
        let busy = self.busy;
        let weak = cx.entity().downgrade();
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            let (wt, wcont, wsound) = (weak.clone(), weak.clone(), weak.clone());
            let id_cont = id.clone();
            let sound_label = if playing { t("ui.codec_test.menu_stop") } else { t("ui.codec_test.menu_start") };
            let mut menu = menu
                .item(menu_command(t("ui.codec_test.menu_test").into(), busy).on_click(move |_: &ClickEvent, _, cx| {
                    let _ = wt.update(cx, |this, cx| this.test_leaf(cx));
                }))
                // Continue a sweep from this leaf onward (resume after a stop).
                .item(menu_command(t("ui.codec_test.menu_continue").into(), busy).on_click(
                    move |_: &ClickEvent, _, cx| {
                        let id = id_cont.clone();
                        let _ = wcont.update(cx, |this, cx| this.start_sweep_from(id, cx));
                    },
                ))
                .item(menu_command(sound_label.into(), busy).on_click(move |_: &ClickEvent, _, cx| {
                    let _ = wsound.update(cx, |this, cx| this.play_leaf(!playing, cx));
                }))
                .separator();
            // Every status the user may set by hand, except Advertised/Declared
            // (which can only come from the device's capabilities). "Not tested"
            // auto-resolves to Advertised on an advertised preset in the core.
            for (key, verdict) in [
                ("ui.codec_test.menu_not_tested", CodecVerdict::Untested),
                ("ui.codec_test.menu_fails", CodecVerdict::Failed),
                ("ui.codec_test.menu_unstable", CodecVerdict::Unstable),
                ("ui.codec_test.menu_negotiated", CodecVerdict::Negotiated),
                ("ui.codec_test.menu_works", CodecVerdict::Heard),
            ] {
                let wmark = weak.clone();
                let tgt = target.clone();
                menu = menu.item(menu_command(t(key).into(), false).on_click(move |_: &ClickEvent, _, cx| {
                    let tgt = tgt.clone();
                    let _ = wmark.update(cx, |this, cx| this.mark(tgt, verdict, cx));
                }));
            }
            menu
        });
        menu.focus_handle(cx).focus(window, cx);
        self.menu_sub = Some(cx.subscribe_in(&menu, window, |this: &mut Self, _, _: &DismissEvent, _, cx| {
            this.menu = None;
            cx.notify();
        }));
        self.menu = Some((menu, at));
        cx.notify();
    }

    /// What the device is streaming right now, so the user has a live read of
    /// the current mode: the codec/LC3 preset, its details, the audio source,
    /// and a "(test)" marker when it is the tester's own forced stream (no saved
    /// profile). Returns the line and whether a stream is live (for colour).
    fn now_streaming(&self, cx: &Context<Self>) -> (String, bool) {
        let Some(snap) = self.core.read(cx).snap() else { return (t("ui.codec_test.now_idle"), false) };
        let st = &snap.stream;
        match st.state {
            ipc::StreamState::Streaming => {
                let what = st
                    .info
                    .as_ref()
                    .map(|i| match &i.le {
                        Some(le) if !le.preset.is_empty() => {
                            if le.summary.is_empty() {
                                format!("LC3 {}", le.preset)
                            } else {
                                le.summary.clone()
                            }
                        }
                        _ => {
                            let mut s = i.codec.clone();
                            if i.bitrate_kbps > 0 {
                                s = format!("{s} · {} kbps", i.bitrate_kbps);
                            }
                            if i.sample_rate > 0 {
                                s = format!("{s} · {} kHz", i.sample_rate / 1000);
                            }
                            s
                        }
                    })
                    .unwrap_or_default();
                let src = st.info.as_ref().and_then(|i| i.source.as_ref()).map(|s| match s.kind.as_str() {
                    "tone" => t("ui.codec_test.src_tone"),
                    "loopback" => t("ui.codec_test.src_audio"),
                    _ if !s.name.is_empty() => s.name.clone(),
                    _ => s.kind.clone(),
                });
                let mut line = format!("{} {}", t("ui.codec_test.now_prefix"), what);
                if let Some(src) = src {
                    line.push_str(&format!(" · {src}"));
                }
                if st.profile.is_none() {
                    line.push_str(&format!(" ({})", t("ui.codec_test.now_test")));
                }
                (line, true)
            }
            ipc::StreamState::Connecting => (t("ui.codec_test.now_connecting"), false),
            ipc::StreamState::Reconnecting => (t("ui.codec_test.now_reconnecting"), false),
            ipc::StreamState::Error => (t("ui.codec_test.now_error"), false),
            ipc::StreamState::Idle => (t("ui.codec_test.now_idle"), false),
        }
    }

    /// A one-line summary per recorded scan (adapter, fingerprint, how far it
    /// got, when).
    fn scan_list(&self, d: &DeviceScans, palette: theme::Palette) -> Div {
        let lines = d.scans.iter().map(|s| {
            let best = ui_model::view::codec_test::scan_best(s);
            let fp = s.fingerprint.chars().take(8).collect::<String>();
            let line = format!("{} · {} · {}", s.adapter.chip, fp, t(verdict_key(best)));
            div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(line))
        });
        div().flex().flex_col().gap(theme::S1).children(lines)
    }
}

/// A duplex LC3 leaf (its microphone direction is tested alongside the sink):
/// only these can end up half-working — the sink (render) up, the microphone
/// down.
fn is_lc3_duplex(target: &CodecTestTarget) -> bool {
    matches!(target, CodecTestTarget::Lc3 { mic: true, .. })
}

/// Record a Stable duplex onto its own sink×mic leaf, read from the live link:
/// the sink is Negotiated (sound plays), and the microphone is Negotiated when
/// the source link came up over LE Audio or Failed when it did not (then the
/// leaf reads half-working — yellow, "mic does not work"). Marking the forced
/// `target` directly lands on the exact cell `(preset, mic, mic_preset)`: the
/// Quick scan can only name a `_gr` (GMAP) microphone, so for a BAP
/// conversational pairing it records the wrong (auto, unpaired) cell and leaves
/// the explicit duplex leaf blank.
async fn mark_duplex(this: &WeakEntity<CodecTest>, cx: &mut AsyncApp, target: &CodecTestTarget) {
    let mic_up = this
        .update(cx, |this, cx| {
            this.core.read(cx).snap().is_some_and(|s| s.stream.voice.as_ref().is_some_and(|v| v.link == "le"))
        })
        .unwrap_or(false);
    let mic_verdict = if mic_up { CodecVerdict::Negotiated } else { CodecVerdict::Failed };
    let Ok(marked) = this.update(cx, |this, cx| {
        let device = this.device.clone();
        let target = target.clone();
        app::run(
            app::request::<DeviceScans>(
                Method::CodecTestMark {
                    device,
                    target,
                    verdict: CodecVerdict::Negotiated,
                    played: None,
                    mic_verdict: Some(mic_verdict),
                },
                cx,
            ),
            cx,
        )
    }) else {
        return;
    };
    marked.await;
}

/// Force `target` onto `device` and wait for the stream to come up, retrying up
/// to [`FORCE_ATTEMPTS`] times with a pause between — LE Audio (CIS) often needs
/// a second or third attempt, as it does by hand. Succeeds as soon as the stream
/// is `Streaming`; gives up on the leaf once it keeps ending in `Error`/`Idle` or
/// never comes up in time. Returns whether it ended up streaming. `stop` aborts
/// between checks. Each attempt restarts the stream, which clears the tone.
async fn force_streaming(
    this: &WeakEntity<CodecTest>,
    cx: &mut AsyncApp,
    device: &str,
    target: &CodecTestTarget,
    stop: &AtomicBool,
    stability: Duration,
) -> (ForceOutcome, Option<String>) {
    let mut saw_wrong = false;
    // Any attempt the device actively refused (the stream errored or went idle),
    // as opposed to one that only timed out mid-negotiation: a refused codec
    // that never comes up is recorded Failed, a pure timeout is not.
    let mut saw_refused = false;
    // The codec that ran instead of the forced one, captured the first time a
    // wrong-codec stream is seen, to report with a Failed verdict.
    let mut played: Option<String> = None;
    for attempt in 0..FORCE_ATTEMPTS {
        if stop.load(Ordering::Relaxed) {
            return (ForceOutcome::Gone, None);
        }
        let dev = device.to_string();
        let tgt = target.clone();
        let Ok(force) = this.update(cx, |_, cx| {
            app::run(app::request::<serde_json::Value>(Method::CodecTestForce { device: dev, target: tgt }, cx), cx)
        }) else {
            return (ForceOutcome::Gone, None);
        };
        force.await;
        // Poll until it comes up, fails, or the wait runs out. Retry only on a
        // genuine failure (the device refused — a second or third attempt often
        // gets it, as by hand). If it is still negotiating when the wait runs
        // out, re-forcing would only restart the clock, so give up instead:
        // some LE Audio (GMAP) streams take several seconds, which is why the
        // wait is generous.
        let mut waited = Duration::ZERO;
        let mut refused = false;
        let mut wrong = false;
        while waited < FORCE_WAIT {
            cx.background_executor().timer(FORCE_POLL).await;
            waited += FORCE_POLL;
            if stop.load(Ordering::Relaxed) {
                return (ForceOutcome::Gone, None);
            }
            match this.update(cx, |this, cx| (this.force_progress(target, cx), this.live_codec_label(cx))) {
                // It came up: hold a short dwell to see whether the link stays
                // up (Stable) or drops right after (Unstable).
                Ok((ForceProgress::Up, _)) => return (dwell(this, cx, target, stop, stability).await, None),
                // A stream is up but on another codec — the device has not
                // switched. Keep waiting (it may still renegotiate); remember it,
                // and which codec is playing, in case it never does, so the
                // forced codec is recorded Failed with what ran in its place.
                Ok((ForceProgress::WrongCodec, live)) => {
                    wrong = true;
                    if played.is_none() {
                        played = live;
                    }
                }
                Ok((ForceProgress::Failed, _)) => {
                    refused = true;
                    break;
                }
                Ok((ForceProgress::Waiting, _)) => {}        // give it more time
                Err(_) => return (ForceOutcome::Gone, None), // the screen is gone
            }
        }
        saw_wrong |= wrong;
        saw_refused |= refused;
        if !refused && !wrong {
            // Timed out mid-negotiation this attempt; a retry would not help.
            // Inconclusive (Gone) unless an earlier attempt was a real refusal.
            return (if saw_refused { ForceOutcome::Refused } else { ForceOutcome::Gone }, None);
        }
        if attempt + 1 < FORCE_ATTEMPTS {
            cx.background_executor().timer(FORCE_RETRY_PAUSE).await;
        }
    }
    // Exhausted the attempts: a wrong-codec stream throughout means the forced
    // codec never took (device kept the previous one); a refusal on every try
    // means it was attempted and would not come up (Failed); otherwise it only
    // ever timed out, which records nothing.
    if saw_wrong {
        (ForceOutcome::Wrong, played)
    } else if saw_refused {
        (ForceOutcome::Refused, None)
    } else {
        (ForceOutcome::Gone, None)
    }
}

/// The forced stream just reached [`ForceProgress::Up`]; watch it for
/// `stability` (`settings.codec_test_stability_secs`). If it stays up the whole
/// time the link is `Stable`; if it leaves `Up` (reconnecting, error or idle)
/// within the dwell it dropped after coming up, so the link is `Unstable`. A
/// user Stop, or the screen going away, ends the dwell as `Stable` (nothing to
/// flag).
async fn dwell(
    this: &WeakEntity<CodecTest>,
    cx: &mut AsyncApp,
    target: &CodecTestTarget,
    stop: &AtomicBool,
    stability: Duration,
) -> ForceOutcome {
    let mut waited = Duration::ZERO;
    while waited < stability {
        cx.background_executor().timer(FORCE_POLL).await;
        waited += FORCE_POLL;
        if stop.load(Ordering::Relaxed) {
            return ForceOutcome::Stable;
        }
        match this.update(cx, |this, cx| this.force_progress(target, cx)) {
            // Still streaming (the forced codec, or — rarely — a switch to
            // another mid-dwell): the link held, so it is not unstable.
            Ok(ForceProgress::Up | ForceProgress::WrongCodec) => {}
            Ok(ForceProgress::Failed | ForceProgress::Waiting) => return ForceOutcome::Unstable,
            Err(_) => return ForceOutcome::Stable, // the screen is gone
        }
    }
    ForceOutcome::Stable
}

/// The direct cell override a force outcome implies, beyond what the Quick scan
/// already records: `Unstable` for a link that came up then dropped, `Failed`
/// for one that stayed up on a *different* codec (the forced one never took, so
/// the audio kept the previous codec) or that the device refused outright
/// (`Refused` — attempted but never came up). `Stable`/`Gone` add nothing (a
/// stable link is recorded by the scan; `Gone` is inconclusive).
fn outcome_override(outcome: ForceOutcome) -> Option<CodecVerdict> {
    match outcome {
        ForceOutcome::Unstable => Some(CodecVerdict::Unstable),
        ForceOutcome::Wrong | ForceOutcome::Refused => Some(CodecVerdict::Failed),
        ForceOutcome::Stable | ForceOutcome::Gone => None,
    }
}

/// A small round dot of the rollup colour; `known` false draws it hollow (no
/// result recorded for this codec/preset).
fn dot(known: bool, color: Hsla) -> Div {
    let base = div().w(px(10.)).h(px(10.)).flex_none().rounded_full();
    if known { base.bg(color) } else { base.border_1().border_color(color) }
}

/// The leading-dot colour of a tree row, folding a duplex leaf's two directions.
/// When the sink (render) plays but the microphone has a real problem (failed or
/// unstable), the leaf is half-working — shown yellow — even though its sink
/// colour is green. Every other case keeps the sink colour: a mic that was never
/// evaluated (grey/None) or came up (green) does not pull a working sink down,
/// and a sink that itself failed (red) stays red.
fn row_overall(
    color: ui_model::view::codec_test::RollupColor,
    mic: Option<ui_model::view::codec_test::RollupColor>,
) -> ui_model::view::codec_test::RollupColor {
    use ui_model::view::codec_test::RollupColor::{Green, Orange, Red, Yellow};
    match (color, mic) {
        (Green, Some(Red | Orange | Yellow)) => Yellow,
        _ => color,
    }
}

/// A short language-key label for a rollup colour (for the tree's leaf word).
fn color_word(c: ui_model::view::codec_test::RollupColor) -> &'static str {
    use ui_model::view::codec_test::RollupColor;
    match c {
        RollupColor::Green => "ui.codec_test.v_negotiated",
        RollupColor::Yellow => "ui.codec_test.v_partial",
        RollupColor::Orange => "ui.codec_test.v_unstable",
        RollupColor::Red => "ui.codec_test.v_failed",
        RollupColor::Declared => "ui.codec_test.v_declared",
        RollupColor::Grey => "ui.codec_test.v_untested",
    }
}

impl Render for CodecTest {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep the tab state so it survives leaving and re-entering the screen.
        self.persist();
        let devices = self.devices(cx);
        let palette = *cx.palette();
        // Device picker ("Receiver"), shown at the right edge of the top row.
        // Cap the shown device name: the select button has no width of its own
        // and a very long name would run past the frame (real names are short).
        let elide = |name: &str| -> String {
            let mut chars = name.chars();
            let short: String = chars.by_ref().take(40).collect();
            if chars.next().is_some() { format!("{short}…") } else { short }
        };
        let choices: Vec<Choice<String>> =
            devices.iter().map(|(address, name)| Choice::new(address.clone(), elide(name))).collect();
        let has_devices = !choices.is_empty();
        let device_select = ui::select(
            "codec-test-device",
            &self.device,
            choices,
            self.busy || !has_devices,
            cx.listener(|this, v: &String, _, cx| {
                this.device = v.clone();
                this.selected = None;
                // Fill the tree for a device not seen yet (declared scan,
                // no audio); otherwise just redraw.
                if !this.device.is_empty() && !this.busy && this.scans().is_none() {
                    this.scan(CodecScanMode::Declared, cx);
                } else {
                    cx.notify();
                }
            }),
        );
        let picker_group = div()
            .flex()
            .items_center()
            .gap(theme::S2)
            .child(
                div().text_size(theme::FS_SMALL).text_color(palette.text_2).child(ui::text(t("ui.codec_test.device"))),
            )
            .child(device_select);
        // The adapter in use, shown as the module name in the middle of the row.
        let adapter_mid = div()
            .text_size(theme::FS_SMALL)
            .text_color(palette.text_2)
            .child(ui::text(self.adapter_name(cx).unwrap_or_else(|| t("ui.codec_test.no_adapter"))));
        // Scan actions: Declared / Quick / Full.
        let busy = self.busy;
        let no_device = self.device.is_empty();
        let stability_secs =
            self.core.read(cx).snap().map(|s| s.settings.codec_test_stability_secs).unwrap_or(15).clamp(1, 120);
        let scan_btn = |id: &'static str, label: String, mode: CodecScanMode, cx: &mut Context<Self>| {
            ui::button(id, label, ButtonKind::Default)
                .loading(busy)
                .disabled(busy || no_device)
                .on_click(cx.listener(move |this, _, _, cx| this.scan(mode, cx)))
        };
        // The Declared / All filter over the tree, hoisted into the top row.
        let show_all = self.show_all;
        let fkind = |active: bool| if active { ButtonKind::Default } else { ButtonKind::Subtle };
        // L3 play toggle, folded into the same row.
        let play_on = !self.playing;
        let play_label = if self.playing { t("ui.codec_test.stop_signal") } else { t("ui.codec_test.play_signal") };
        // One unified row of controls: the Declared/All view filter, a thin
        // divider, then the Quick / Full scans, Reset, the stability watch and
        // the test-signal toggle — all the same button style, always visible.
        let buttons = ui::inline()
            .child(
                ui::button("codec-test-filter-declared", t("ui.codec_test.filter_declared"), fkind(!show_all))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_all = false;
                        cx.notify();
                    })),
            )
            .child(ui::button("codec-test-filter-all", t("ui.codec_test.filter_all"), fkind(show_all)).on_click(
                cx.listener(|this, _, _, cx| {
                    this.show_all = true;
                    cx.notify();
                }),
            ))
            .child(div().w(px(1.)).h(px(20.)).bg(palette.border))
            .child(scan_btn("codec-test-quick", t("ui.codec_test.scan_quick"), CodecScanMode::Quick, cx))
            .child(scan_btn("codec-test-full", t("ui.codec_test.scan_full"), CodecScanMode::Full, cx))
            .child(
                // Clear recorded results so the next run measures from scratch
                // (a plain run only ever raises a cell, never lowers it).
                ui::button("codec-test-reset", t("ui.codec_test.reset"), ButtonKind::Default)
                    .loading(busy)
                    .disabled(busy || no_device)
                    .tooltip(t("ui.codec_test.reset_hint"))
                    .on_click(cx.listener(|this, _, _, cx| this.reset(None, cx))),
            )
            .child(
                // How long the sweep holds each codec to judge stability: longer
                // catches late drops (e.g. LE520pro) but makes the sweep slower.
                ui::select_labelled(
                    "codec-test-stability",
                    t("ui.codec_test.stability_watch"),
                    &stability_secs,
                    [4u32, 8, 15, 30, 60, 120].into_iter().map(|n| ui::Choice::new(n, format!("{n} s"))).collect(),
                    busy,
                    |v: &u32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.codec_test_stability_secs = v, cx);
                    },
                ),
            )
            .child(
                ui::button("codec-test-signal", play_label, ButtonKind::Default)
                    .loading(self.busy)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.play(play_on, cx))),
            );
        // Top row: buttons on the left, then the adapter module name, and the
        // receiver picker pushed to the far right. Wraps when the window is
        // too narrow to fit one line.
        let top_row = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(theme::S3)
            .child(div().flex().items_center().flex_wrap().gap(theme::S3).min_w_0().child(buttons).child(adapter_mid))
            .child(picker_group);

        let intro = ui::banner(BannerKind::Info, Some(t("ui.codec_test.intro").into()), None, None, None, cx);
        let legend = div().flex().flex_wrap().gap_x(theme::S4).gap_y(theme::S2).children(
            [
                (palette.good, t("ui.codec_test.legend_green")),
                (palette.warn, t("ui.codec_test.legend_yellow")),
                (ORANGE, t("ui.codec_test.legend_orange")),
                (palette.bad, t("ui.codec_test.legend_red")),
                (palette.accent_fill, t("ui.codec_test.legend_declared")),
                (palette.text_3, t("ui.codec_test.legend_grey")),
            ]
            .into_iter()
            .map(|(color, label)| {
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .child(div().w(px(16.)).h(px(16.)).rounded(theme::RADIUS).bg(color))
                    .child(div().text_size(theme::FS_SMALL).text_color(palette.text_2).child(ui::text(label)))
            }),
        );

        // A plain "Scanning…" line while a scan runs (the buttons also spin);
        // the results updating below is the "done".
        let scanning = self.busy.then(|| ui::hint(t("ui.codec_test.scanning"), cx));
        let mut page = div()
            .flex()
            .flex_col()
            .gap(theme::S4)
            .child(intro)
            .child(ui::card(cx).child(div().flex().flex_col().gap(theme::S2).child(top_row).children(scanning)));

        // Stage 2: test the selected leaf by forcing its codec/preset.
        let can_test = self.selected_target(cx).is_some();
        let selected_leaf = self.selected.as_ref().map(|id| id.rsplit('/').next().unwrap_or(id).to_string());
        let test_hint = match &selected_leaf {
            Some(name) => t!("ui.codec_test.test_selected", name.clone()),
            None => t("ui.codec_test.test_pick"),
        };
        // A live read of the current mode (codec/preset, source, test marker).
        let (now_text, now_live) = self.now_streaming(cx);

        // Stage 3: a branch sweep in progress — Stop and the progress line.
        let sweep_line = self.sweep.as_ref().map(|s| {
            format!("{} — {} ({} / {})", t!("ui.codec_test.sweep_of", s.branch.clone()), s.current, s.pos + 1, s.total)
        });
        let sweep_bar = sweep_line.map(|line| {
            ui::inline()
                .child(
                    ui::button("codec-test-sweep-stop", t("ui.codec_test.sweep_stop"), ButtonKind::Default)
                        .on_click(cx.listener(|this, _, _, cx| this.stop_sweep(cx))),
                )
                .child(div().text_size(theme::FS_SMALL).text_color(palette.good).child(ui::text(line)))
        });
        // A run that stopped because the receiver dropped the link: the reason,
        // kept in the status line (in a warning colour) until the next run.
        let sweep_note = self
            .sweep_note
            .clone()
            .map(|note| div().text_size(theme::FS_SMALL).text_color(palette.warn).child(ui::text(note)));

        // The control row under the scan controls. Left column: the test
        // buttons and live status. Right column (right of centre): the
        // microphone block — a large level meter above its tools, at a fixed
        // width so nothing jumps. The mic block wraps under the left column
        // when the window is too narrow for one line.
        let controls_row = {
            // Left: Test selected + End test (one row, same style; End test
            // stays visible, disabled until a test is live), then the selected
            // leaf and the now-streaming line.
            let buttons_row = ui::inline()
                .child(
                    ui::button("codec-test-force", t("ui.codec_test.test_run"), ButtonKind::Default)
                        .loading(busy)
                        .disabled(busy || !can_test)
                        .on_click(cx.listener(|this, _, _, cx| this.test_leaf(cx))),
                )
                .child(
                    ui::button("codec-test-end", t("ui.codec_test.end_test"), ButtonKind::Default)
                        .disabled(!now_live)
                        .on_click(cx.listener(|this, _, _, cx| this.end_test(cx))),
                );
            let left = div()
                .flex()
                .flex_col()
                .gap(theme::S2)
                .flex_1()
                .min_w(px(260.))
                .child(buttons_row)
                .child(div().text_size(theme::FS_SMALL).text_color(palette.text_3).child(ui::text(test_hint)))
                .child(
                    div()
                        .text_size(theme::FS_SMALL)
                        .text_color(if now_live { palette.good } else { palette.text_3 })
                        .child(ui::text(now_text)),
                );

            // Right: the microphone block, fixed width. The level meter is as
            // tall as the buttons and as wide as the tools row beneath it; it is
            // always present, showing a live RMS fill, a peak tick and the dB
            // figure only while the meter is on and has signal.
            let mic_w = 380.0_f32;
            let bar_w = 320.0_f32;
            let frac = |db: f32| ((db + 60.0) / 60.0).clamp(0.0, 1.0);
            let live = self.meter && self.meter_rms > -119.0;
            let rms_w = if live { bar_w * frac(self.meter_rms) } else { 0.0 };
            let peak_x = if live { (bar_w * frac(self.meter_peak) - 1.0).max(0.0) } else { 0.0 };
            let figure = if live { format!("{:.0} dB", self.meter_rms) } else { "—".to_string() };
            let meter_row = div()
                .flex()
                .items_center()
                .gap(theme::S2)
                .child(
                    div()
                        .relative()
                        .w(px(bar_w))
                        .h(px(28.))
                        .rounded(theme::RADIUS)
                        .bg(palette.border)
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .h_full()
                                .w(px(rms_w))
                                .rounded(theme::RADIUS)
                                .bg(palette.accent_fill),
                        )
                        .child(div().absolute().top_0().h_full().left(px(peak_x)).w(px(2.)).bg(palette.good)),
                )
                .child(
                    div()
                        .w(px(52.))
                        .text_size(theme::FS_SMALL)
                        .text_color(palette.text_3)
                        .child(ui::text(SharedString::from(figure))),
                );

            let weak = cx.entity().downgrade();
            let headphones = ui::check(
                "codec-test-mic-monitor",
                t("ui.codec_test.mic_monitor"),
                self.mic_monitor,
                false,
                move |v: &bool, _w, cx| {
                    let v = *v;
                    let _ = weak.update(cx, |this, cx| this.toggle_mic_monitor(v, cx));
                },
            );
            let weak_m = cx.entity().downgrade();
            let meter_check =
                ui::check("codec-test-meter", t("ui.codec_test.meter"), self.meter, false, move |v: &bool, _w, cx| {
                    let v = *v;
                    let _ = weak_m.update(cx, |this, cx| this.toggle_meter(v, cx));
                });
            // Mic → another sound card: a picker of Windows outputs. Applied on
            // the next forced duplex.
            let weak_c = cx.entity().downgrade();
            let card_choices: Vec<Choice<String>> =
                std::iter::once(Choice::new(String::new(), t("ui.codec_test.mic_card_off")))
                    .chain(self.outputs.iter().map(|d| Choice::new(d.id.clone(), d.name.clone())))
                    .collect();
            let card_value = self.mic_out.clone().unwrap_or_default();
            let card_pick = ui::select_labelled(
                "codec-test-mic-card",
                t("ui.codec_test.mic_card"),
                &card_value,
                card_choices,
                false,
                move |id: &String, _w, cx| {
                    let id = (!id.is_empty()).then(|| id.clone());
                    let _ = weak_c.update(cx, |this, cx| this.set_mic_out(id, cx));
                },
            );
            // Tools under the meter, the same total width: Headphones, Meter,
            // then the sound-card picker filling the rest. ui::check keeps each
            // label to the right of its switch.
            let tools_row = div()
                .flex()
                .items_center()
                .gap(theme::S3)
                .w_full()
                .child(headphones)
                .child(meter_check)
                .child(div().flex_1().min_w_0().child(card_pick));
            let right = div().flex().flex_col().gap(theme::S2).w(px(mic_w)).child(meter_row).child(tools_row);

            div().flex().items_start().justify_between().flex_wrap().gap(theme::S4).child(left).child(right)
        };

        // Results for the chosen device: the codec tree, plus the per-scan log.
        let results: Div = if self.device.is_empty() {
            ui::muted(t("ui.codec_test.pick_device"), cx)
        } else {
            let mut section = div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .child(controls_row)
                .children(sweep_bar)
                .children(sweep_note)
                .child(
                    // The tree gets its own bordered frame with a visible
                    // scrollbar, filling down to near the window bottom, so a
                    // long catalogue scrolls inside it instead of pushing the
                    // scan log and controls off the page. Height grows with the
                    // window: the cards, tabs and controls above take about this
                    // much.
                    div()
                        .relative()
                        .border_1()
                        .border_color(palette.border)
                        .rounded(theme::RADIUS)
                        .h((window.viewport_size().height - px(500.)).max(px(260.)))
                        .child(
                            div()
                                .id("codec-tree")
                                .size_full()
                                .p(theme::S2)
                                .overflow_y_scroll()
                                .track_scroll(&self.tree_scroll)
                                .child(ui::reveal_presses(&self.tree_scroll))
                                .child(self.tree_view(cx, palette)),
                        )
                        .vertical_scrollbar(&self.tree_scroll),
                );
            if let Some(d) = self.scans() {
                let d = d.clone();
                section = section.child(self.scan_list(&d, palette));
            }
            // The status legend always sits at the very bottom of the results.
            section = section.child(legend);
            section
        };
        // The manual QoS panel ("build any variant"), above the results tree:
        // force a reference device's exact LC3 settings for an A/B listen.
        if !self.device.is_empty() {
            page = page.child(ui::section(t("ui.codec_test.m_title"), None, cx).child(self.manual_panel(palette, cx)));
        }
        page = page.child(ui::section(t!("ui.codec_test.results", self.device_name(cx)), None, cx).child(results));
        if let Some((menu, at)) = self.menu.as_ref() {
            page = page.child(
                deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                    .with_priority(2),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{CodecTest, ForceOutcome, outcome_override};
    use crate::testing::{Harness, device, snapshot};
    use gpui_kit::{AppContext as _, TestAppContext};
    use ipc::CodecVerdict;

    /// The chosen headphones stay over a new connection, which lists no
    /// device at first; one that is gone gives way to the first
    #[gpui_kit::test]
    fn the_chosen_device_stays_over_a_new_connection(cx: &mut TestAppContext) {
        let (one, two) = ("00:A2:D0:00:00:01", "00:A2:D0:00:00:02");
        let mut state = snapshot();
        state["devices"] = serde_json::json!([device(one, "One"), device(two, "Two")]);
        let mut h = Harness::start(cx, state.clone());
        let (_, t) = h.open(cx, |window, cx| cx.new(|cx| CodecTest::new(window, cx)));
        t.update(cx, |t, _| t.device = two.into());
        h.reconnect(cx);
        h.push(cx, state.clone());
        assert_eq!(t.read_with(cx, |t, _| t.device.clone()), two);
        state["devices"] = serde_json::json!([device(one, "One")]);
        h.push(cx, state);
        assert_eq!(t.read_with(cx, |t, _| t.device.clone()), one);
    }

    #[test]
    fn a_refused_or_wrong_codec_is_failed_an_inconclusive_one_is_not() {
        // Attempted but never came up (device refused it), or a different codec
        // streamed in its place: both are a real failure of the forced codec.
        assert_eq!(outcome_override(ForceOutcome::Refused), Some(CodecVerdict::Failed));
        assert_eq!(outcome_override(ForceOutcome::Wrong), Some(CodecVerdict::Failed));
        // Came up then dropped: unstable.
        assert_eq!(outcome_override(ForceOutcome::Unstable), Some(CodecVerdict::Unstable));
        // Stable is left to the scan; Gone (Stop / pure timeout) records nothing.
        assert_eq!(outcome_override(ForceOutcome::Stable), None);
        assert_eq!(outcome_override(ForceOutcome::Gone), None);
    }
}
