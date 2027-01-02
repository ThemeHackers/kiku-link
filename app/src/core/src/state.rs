//! The resident core's state as the UI sees it (an ipc::Snapshot with a
//! revision), the events that change it, and the requests that act on it.

use crate::alerts::{AlertKind, Alerts, BatteryAlert, BatteryAlerts, battery_to_alert, low_bud, signal_alert_due};
use bt_api::HeadsetMic;
use bt_chips::chips::{self, ChipVendor};
use ipc::{
    AdapterInfo, AdapterState, AdapterStatus, AudioApp, AudioDevice, CaptureState, DevLog, DevOverrides, Device,
    DriverKind, ErrorInfo, Event, FirmwareFile, HotkeyAction, InterferenceRisk, LeStreamInfo, LinkTotals, LoaderStatus,
    Method, MixerApp, Msg, NearbyBtDevice, NearbyLeDevice, OtherRadio, ProbeResult, Profile, ReceiverConnection,
    ReceiverState, ScriptCheck, ScriptResult, Settings, SettingsApplied, SharedRadioLink, SharedRadioPeer,
    SharedRadioStatus, SharedRadioTransit, Snapshot, SourceInfo, StreamState, StreamStatus, UpdateState,
    WifiAccessPoint, WindowsPairedDevice, WirelessAudit, WirelessReceiver, WirelessReceiverKind,
};
use kikulink_core::adapter_watch::{AdapterChange, AdapterWatcher};
use kikulink_core::adapter_way::{self, Way, WaySetting};
use kikulink_core::auracast_last::{self, Last, SourceSide};
use kikulink_core::default_input::{DefaultInput, Want as InputWant};
use kikulink_core::diag::AudioRates;
use kikulink_core::eq_presets;
use kikulink_core::matrix_mix::{self, Target};
use kikulink_core::media_eq::{self, MediaEq};
use kikulink_core::paths;
use kikulink_core::profiles::{self, Profile as CoreProfile};
use kikulink_core::realtek_usb_firmware;
use kikulink_core::receiver::{self, ReceiverClient};
use kikulink_core::settings::Settings as CoreSettings;
use kikulink_core::vendor;
use kikulink_core::volume_limit;
use kikulink_core::{
    CodecStopKind, IdleListen, LeStreamDetails, MicTarget, ScannedDevice, Service, ServiceEvent, SettingsTx,
    SourceRequest, StreamRequest, StreamState as CoreStreamState, VolumeSync, devices, le_sets, measure_mic,
    realtek_usb_firmware,
};
use bt_api::HeadsetMic;
use bt_chips::chips::{self, ChipVendor};
use ipc::{
    AdapterInfo, AdapterState, AdapterStatus, AudioApp, AudioDevice, CaptureState, DevLog, DevOverrides, Device,
    DriverKind, ErrorInfo, Event, FirmwareFile, HotkeyAction, LeStreamInfo, LinkTotals, LoaderStatus, Method, MixerApp,
    Msg, NearbyLeDevice, OtherRadio, ProbeResult, Profile, ReceiverConnection, ReceiverState, ScriptCheck,
    ScriptResult, Settings, SettingsApplied, SharedRadioLink, SharedRadioPeer, SharedRadioStatus, SharedRadioTransit,
    Snapshot, SourceInfo, StreamState, StreamStatus, UpdateState, WifiAccessPoint, WindowsPairedDevice,
};
use media_queue::LinkStats;
use serde_json::Value;
use session_host::shell::{BalloonLevel, UiPage};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

pub(crate) use crate::stream_requests::{
    BroadcastStream, CustomStream, bad_request, broadcast_quality, broadcast_request, broadcast_source, custom_request,
    err,
};

use crate::adapter_switch::{self, Owner, Step};
use crate::idle_listen::{self, IdlePlan};
use crate::play_record::{self, PlayRecord, Second};
use crate::system::process::{Boost, PriorityBoost};

/// Work of a request that blocks (scan, driver change), run off the runtime
type BlockingJob = Box<dyn FnOnce(&Arc<CoreState>) -> Result<Value, ErrorInfo> + Send>;

/// A tray balloon to show (on the tray's thread)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalloonRequest {
    pub title: String,
    pub text: String,
    /// Opened by a click on it
    pub url: Option<String>,
    /// How important it is
    pub level: BalloonLevel,
}

/// settings.json key (kept among the unknown ones): the "still running in
/// the tray" hint was shown once
const TRAY_HINT_SHOWN: &str = "tray_hint_shown";

/// settings.json: the newer release no notification tells of any more
const UPDATE_NOTIFIED: &str = "update_notified";
/// The broadcast's level (0..127) and whether it follows the Windows
/// volume, kept between runs of the app (a broadcast started at full
/// volume was easily too loud)
const AURACAST_VOLUME: &str = "auracast_volume";
const AURACAST_FOLLOW: &str = "auracast_follow_volume";

/// What [`CoreState::watch_idle_listen`] is woken for
#[derive(Debug, Default, PartialEq)]
struct IdleWake {
    stream_ended: bool,
    adapters: Option<AdapterChange>,
}

/// How long a restart for a save waits for a newer request to take over
/// ([`CoreState::restart_profile`])
const RESTART_COALESCE: std::time::Duration = std::time::Duration::from_millis(250);

/// Grace period after a manual Disconnect before an unsolicited incoming
/// connection (`DeviceBack`) may start a profile automatically
const MANUAL_STOP_GRACE: Duration = Duration::from_secs(15);

/// How long [`CoreState::resume_last_session`] waits for a USB adapter after
/// the core started, and how often it looks
/// [`CoreState::watch_le_returning`]: one scan round (the quiet scan, a
/// tenth of the time on air), the pause after it, and the pause while it
/// is not the time to watch
const LE_WATCH_ROUND: Duration = Duration::from_secs(30);
const LE_WATCH_NEXT: Duration = Duration::from_millis(500);
const LE_WATCH_NOT_NOW: Duration = Duration::from_secs(5);
const RESUME_ADAPTER_WAIT: Duration = Duration::from_secs(60);
const RESUME_ADAPTER_TICK: Duration = Duration::from_secs(2);

/// How long the "connected" balloon waits for the battery: HFP is opened once
/// the stream is established, so the level often comes just after it
const BATTERY_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// How long after a cable came its set-up is done again at each look at
/// Windows' outputs: its setup may make it the default output only after it
/// is listed
const CABLES_SETTLE: std::time::Duration = std::time::Duration::from_secs(15);

/// The EQ a stream takes: the game preset while it is on, else the
/// profile's own (None: off)
fn eq_for(profile: Option<&MediaEq>, enabled: bool, preset: u32) -> Option<MediaEq> {
    if enabled && preset > 0 { media_eq::preset(preset) } else { profile.cloned() }
}

/// The streamed profile's device: its name, else its address
fn streamed_device(s: &Snapshot) -> Option<&str> {
    s.stream.profile.as_ref().and_then(|n| s.profiles.iter().find(|p| &p.name == n)).map(|p| device_name(&s.devices, p))
}

/// What users call a profile (issue #86: never its own name): its saved
/// device's name (renamed after the profile was made, too), else the name
/// the profile kept, else the address
fn device_name<'a>(devices: &'a [Device], p: &'a Profile) -> &'a str {
    devices
        .iter()
        .find(|d| d.saved && d.le_audio == p.le_audio && d.address.eq_ignore_ascii_case(&p.device_address))
        .map(|d| d.name.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(if p.device_name.is_empty() { p.device_address.as_str() } else { p.device_name.as_str() })
}

/// What the tray shows
#[derive(Debug, Clone, Default)]
pub struct TrayView {
    pub streaming: bool,
    pub tooltip: String,
    pub profiles: Vec<String>,
    /// The menu's item for each of `profiles`: its device, as the flyout
    /// lists it
    pub labels: Vec<String>,
    pub active_profile: Option<String>,
    pub language: String,
    /// The listening modes the streaming earbuds offer (AirPods, #595), in
    /// their order; empty: no noise control in the menu
    pub noise_modes: Vec<ipc::NoiseMode>,
    /// The one in force, None while unknown
    pub noise: Option<ipc::NoiseMode>,
    /// The streaming device's battery level: the icon shows it (#807)
    pub battery: Option<u8>,
    /// The headset mode of the device in use, as the window's mode buttons
    /// show it, and whether they offer On (developer mode); None: it has
    /// no microphone output
    pub headset: Option<(ipc::HeadsetMicMode, bool)>,
    /// The headphone volume (0..127); None: nothing streams, or the
    /// headphones have not reported one
    pub volume: Option<u8>,
    /// A stream that [`Service::request_resync`] can restart
    pub resync: bool,
    /// Who the adapter can be given to; None: no such item
    pub(crate) adapter: Option<Owner>,
    /// A hand-over of the adapter runs: another has to wait
    pub adapter_busy: bool,
    /// The equalizers of the device in use play; None: it has none set
    pub eq: Option<bool>,
    /// Windows' default output is muted while connected; None: the volume
    /// mixer (developer mode), whose setting it is, is off
    pub mute_output: Option<bool>,
}

/// Both modes: a session's fallback to the device's other mode
#[derive(Debug, Default)]
struct Fallback {
    /// The session streamed (a later failure is not the connection's)
    streamed: bool,
    /// The fallback ran since the stream was asked for
    tried: bool,
}

/// The boost Windows is asked for with a process priority chosen
fn boost_of(p: ipc::ProcessPriority) -> Option<Boost> {
    match p {
        ipc::ProcessPriority::BelowNormal | ipc::ProcessPriority::Normal | ipc::ProcessPriority::AboveNormal => None,
        ipc::ProcessPriority::High => Some(Boost::High),
        ipc::ProcessPriority::Realtime => Some(Boost::Realtime),
    }
}

fn playback_boost(settings: &CoreSettings, streaming: bool) -> Option<Boost> {
    let explicit = boost_of(settings.process_priority());
    #[cfg(windows)]
    if explicit.is_none() && settings.audio_protection && streaming {
        return Some(Boost::AboveNormal);
    }
    #[cfg(not(windows))]
    let _ = streaming;
    explicit
}

fn apply_saved_priority(priority: &mut PriorityBoost, settings: &mut CoreSettings, service: &Service) {
    if let Err(e) = priority.set(playback_boost(settings, service.state() == CoreStreamState::Streaming)) {
        tracing::warn!("core: applying saved scheduling priority: {e}");
        settings.dev_debug.process_priority = match priority.boost() {
            #[cfg(windows)]
            Some(Boost::AboveNormal) => ipc::ProcessPriority::Normal,
            None => ipc::ProcessPriority::Normal,
            Some(Boost::High) => ipc::ProcessPriority::High,
            Some(Boost::Realtime) => ipc::ProcessPriority::Realtime,
        };
        service.set_settings(settings.clone());
    }
}

pub struct CoreState {
    priority: Mutex<PriorityBoost>,
    snapshot: Mutex<(u64, Snapshot)>,
    profiles_io: Mutex<()>,
    events: broadcast::Sender<(u64, Arc<Event>)>,
    /// Bye went out: who subscribes later does not get it any more
    /// ([`CoreState::said_bye`])
    bye: AtomicBool,
    pub service: Arc<Service>,
    /// Clients subscribed to link samples
    pub link_subscribers: AtomicUsize,
    /// Clients subscribed to the receiver test's state
    pub receiver_subscribers: AtomicUsize,
    /// The peer receiver test's connection: kept while no window is open
    pub receiver: ReceiverClient,
    pub started: Instant,
    /// What the stream moved over the last second (the sampler), for the
    /// flow's "Audio sending" step
    rates: Mutex<Option<AudioRates>>,
    /// The codec tester's microphone-output override (the mic row's "another
    /// sound card"): a Windows output id a forced duplex renders the test
    /// microphone to, instead of the profile's own device. None: normal routing.
    tester_mic_out: Mutex<Option<String>>,
    /// The profile the last stream.start asked for: the session stopped for
    /// it reports Idle after it, which clears the snapshot's profile
    starting_profile: Mutex<Option<String>>,
    /// The broadcast's name of the session starting (StreamStatus.broadcast)
    starting_broadcast: Mutex<Option<String>>,
    /// The last stream.start_broadcast that started (auracast.last_start),
    /// read from its files once (the outer None: not read yet; see
    /// kikulink_core::auracast_last)
    last_broadcast: Mutex<Option<Option<Last>>>,
    /// Held from reading the audio devices until what they change is saved
    /// ([`CoreState::look_at_outputs`]), and from reading the profiles until
    /// they are saved. Entered before [`Service::settings_tx`], never while
    /// that is held.
    device_look: SettingsTx,
    /// The source the stream played before measure.play put the test
    /// signal in its place, and the stream's profile: measure.play off
    /// gives it back to a stream of that profile
    measure_back: Mutex<Option<(Option<String>, SourceRequest)>>,
    /// measure.record's recording device (the output of Measurements)
    measure_recorder: Mutex<Option<kikulink_core::measure::Recorder>>,
    /// Measurements: the output device the signal also plays on
    measure_second: Mutex<Option<kikulink_core::measure::SecondOutput>>,
    /// Classic surround: the second adapter's core
    classic: crate::classic::Classic,
    /// Classic surround's delay measurement while it runs
    classic_measure: Mutex<Option<kikulink_core::classic_measure::Measurement>>,
    /// Classic surround's calibration: its state, and which run it is
    classic_calib: Mutex<(u64, Option<ipc::ClassicCalibration>)>,
    /// Classic surround's source as started: a pair starts again with it
    classic_source: Mutex<Option<ClassicSource>>,
    /// Classic surround's volumes as last seen, for the main speaker's
    classic_vol: Mutex<ClassicVolumes>,
    /// Classic surround's rear core: its last link samples (classic.link)
    pub(crate) recent_link: Mutex<std::collections::VecDeque<ipc::LinkSample>>,
    /// Playing without trouble, for the device report
    play_record: Mutex<PlayRecord>,
    /// auracast.receivers' devices as read last, and when
    receiver_candidates: Mutex<Option<(Instant, Vec<ipc::AuracastReceiverCandidate>)>>,
    /// The Auracast assistants of the broadcast running (its receivers)
    assistants: Mutex<Option<kikulink_core::auracast_assist::Assistants>>,
    /// The message a microphone note replaced (a codec's fallback reason),
    /// back once the note is out of date
    mic_note_over: Mutex<Option<Msg>>,
    /// What the battery notifications showed for this connection, and how
    /// fast the level falls (crate alerts)
    battery: Mutex<BatteryAlerts>,
    /// Counts the critical battery notification's timers: the timer of an
    /// earlier notification or connection does not fire
    critical_timer: AtomicU64,
    /// When the time left on the battery was published last
    battery_time: Mutex<Instant>,
    /// The gate every notification passes (crate alerts)
    alerts: Alerts,
    /// The weak-signal balloon was shown since the signal was last strong
    signal_warned: AtomicBool,
    /// A new connection started: its balloon is shown once it streams with
    /// the codec settled (not after a reconnect of the same connection)
    connect_announce: AtomicBool,
    /// Until when the balloon of this connection waits for the battery
    /// ([`BATTERY_WAIT`])
    battery_deadline: Mutex<Option<Instant>>,
    /// The session starting is the profile in use started again with what
    /// was saved ([`CoreState::restart_profile`]): no balloon for it
    quiet_connect: AtomicBool,
    /// Both modes: what the session's fallback to the device's other mode
    /// knows ([`CoreState::fall_back`])
    fallback: Mutex<Fallback>,
    /// Set by [`CoreState::restart_profile`] for the [`CoreState::begin_stream`]
    /// it calls
    restarting: AtomicBool,
    /// The headset microphone's cable as Windows' default input while its
    /// device is connected ([`default_input_want`])
    default_input: DefaultInput,
    /// A connection asked for without the window (the tray, a shortcut
    /// key): a start that fails is told in a balloon
    unseen_connect: AtomicBool,
    /// The adapter is being handed over ([`CoreState::switch_adapter`])
    adapter_switching: AtomicBool,
    /// When a cable last came and which were there before it
    /// ([`CoreState::watch_cables`], for [`CABLES_SETTLE`])
    cables_came: Mutex<Option<(Instant, profiles::CableSet)>>,
    /// Concurrent secondary multi-adapter stream workers (`kikulink-core --stream-worker`)
    pub(crate) workers: Arc<crate::worker::WorkerManager>,
    /// Automated AFH Auto vs Blend Medium A/B benchmark runner
    afh_bench: Arc<crate::verify::AfhBenchmark>,
    /// Runtime state for idle auto-disconnect and per-app auto-profile rules
    automation: Mutex<AutomationState>,
    /// Live process inventory tracker & CPU% delta state
    pub(crate) processes: crate::processes::ProcessTracker,
    /// Windows default output captured when connecting started (from Idle/Error),
    /// used to tell a user's manual output pick apart from disconnect fallback
    baseline_default_output: Mutex<Option<String>>,
    /// Resident mode restart callback (`UserEvent::Restart`)
    restart_handler: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// When the user last clicked Disconnect (`stop()`), until the next
    /// start: headphones that connect again right away start nothing
    /// ([`MANUAL_STOP_GRACE`])
    manual_disconnect: Mutex<Option<Instant>>,
    /// Wakes [`CoreState::watch_idle_listen`] when a stream ends or an
    /// adapter arrived or left
    idle_wake: (Mutex<IdleWake>, Condvar),
    /// [`CoreState::watch_adapters`]
    adapter_watch: Mutex<Option<AdapterWatcher>>,
    tray: Box<dyn Fn(TrayView) + Send + Sync>,
    quit: Box<dyn Fn() + Send + Sync>,
    /// The newest crash report told (told once)
    crash_told: Mutex<Option<String>>,
    /// Serializes writes to `logs/compat_sent.json` on background submit threads
    compat_cache_lock: Arc<Mutex<()>>,
}

#[derive(Default)]
struct AutomationState {
    last_capture_frames: u64,
    last_audio_at: Option<Instant>,
    active_rule_exe: Option<String>,
    active_rule_eq: Option<u32>,
    active_rule_ll: Option<bool>,
}

fn step_app_rule(
    a: &mut AutomationState,
    fg: Option<&str>,
    streaming: bool,
    settings: &CoreSettings,
) -> (Option<Option<String>>, Option<bool>) {
    let matched = if streaming {
        fg.and_then(|exe| settings.app_rules.iter().find(|r| r.app_exe.eq_ignore_ascii_case(exe)))
    } else {
        None
    };
    let next_exe = matched.map(|r| r.app_exe.clone());
    if next_exe == a.active_rule_exe {
        return (None, None);
    }
    a.active_rule_exe = next_exe.clone();
    a.active_rule_eq = matched.and_then(|r| r.eq_preset);
    let next_ll = matched.and_then(|r| r.low_latency);
    let ll_change = if next_ll != a.active_rule_ll {
        a.active_rule_ll = next_ll;
        Some(next_ll.unwrap_or(settings.le_audio_low_latency))
    } else {
        None
    };
    (Some(next_exe), ll_change)
}

pub(crate) fn next_eq_preset(cur: u32) -> u32 {
    if cur >= 5 { 0 } else { cur + 1 }
}

/// Background loop polling idle auto-disconnect and per-app auto-profile rules.
pub fn watch_automation(state: &Arc<CoreState>) {
    state.watch_automation_loop();
}

pub fn msg(m: &kikulink_core::Msg) -> Msg {
    Msg { key: m.key.to_string(), args: m.args.clone() }
}

/// The headphones went away and the session let them go (not a stream the
/// user stopped): the fallback output takes over the sound
fn is_disconnect(m: &kikulink_core::Msg) -> bool {
    matches!(
        m.key,
        "status.device_off" | "status.device_unreachable" | "error.connect_link_lost" | "error.reconnect_failed"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DisconnectOutputAction {
    KeepManual { clear_hold: bool },
    SwitchFallback { to: String, fallback_restore: Option<String> },
    Restore(String),
    None,
}

fn disconnect_output_action(
    disconnect: bool,
    fallback_output_id: &str,
    hold: Option<kikulink_core::DefaultHold>,
    baseline: Option<&str>,
    current_default: Option<&str>,
) -> DisconnectOutputAction {
    let manual_override = match (&hold, baseline, current_default) {
        (Some(h), _, Some(cur)) => cur != h.to,
        (None, Some(base), Some(cur)) => cur != base,
        _ => false,
    };
    if manual_override {
        return DisconnectOutputAction::KeepManual { clear_hold: hold.is_some() };
    }
    if disconnect && !fallback_output_id.is_empty() {
        return DisconnectOutputAction::SwitchFallback {
            to: fallback_output_id.to_string(),
            fallback_restore: hold.map(|h| h.restore),
        };
    }
    match hold {
        Some(h) => DisconnectOutputAction::Restore(h.restore),
        None => DisconnectOutputAction::None,
    }
}

fn allow_device_back(respect_manual_grace: bool, manual_disconnect: Option<Instant>) -> bool {
    !respect_manual_grace || manual_disconnect.is_none_or(|at| at.elapsed() >= MANUAL_STOP_GRACE)
}

fn find_classic_profile(profiles: &[CoreProfile], last_profile: &str, address: &str) -> Option<String> {
    profiles
        .iter()
        .find(|p| !p.le_audio && p.device_address.eq_ignore_ascii_case(address) && p.name == last_profile)
        .or_else(|| profiles.iter().find(|p| !p.le_audio && p.device_address.eq_ignore_ascii_case(address)))
        .map(|p| p.name.clone())
}

/// The stack is worth keeping up while nothing streams: reconnecting is on
/// and a device connected automatically is saved that may connect by itself (classic), or that the
/// idle watch connects when it asks to (LE Audio, Discussion #834)
fn wants_idle_listen(settings: &CoreSettings, profiles: &[CoreProfile], state: StreamState) -> bool {
    settings.setup_done
        && settings.auto_reconnect
        && matches!(state, StreamState::Idle | StreamState::Error)
        && profiles.iter().any(|p| {
            settings.auto_connects(&p.device_address) && (!p.le_audio || (settings.le_audio() && !p.hearing_aid))
        })
}

/// The members of the saved device at `address` (itself, or each earbud of
/// its set)
fn le_members(sets: &le_sets::KnownSets, address: &str) -> Vec<String> {
    sets.group_of(address).map_or_else(|| vec![address.to_uppercase()], <[String]>::to_vec)
}

/// The addresses [`CoreState::watch_le_returning`] watches for: each saved
/// LE Audio device's members (either earbud may ask), once each; not those
/// of a device that is not connected automatically
fn le_watch_addresses(settings: &CoreSettings, profiles: &[CoreProfile], sets: &le_sets::KnownSets) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let watched = |p: &&CoreProfile| p.le_audio && !p.hearing_aid && settings.auto_connects(&p.device_address);
    for p in profiles.iter().filter(watched) {
        for m in le_members(sets, &p.device_address) {
            if !out.iter().any(|a| a.eq_ignore_ascii_case(&m)) {
                out.push(m);
            }
        }
    }
    out
}

/// The LE Audio profile of the device one of whose members is at
/// `address`: the last one used, else its first
fn find_le_profile(
    profiles: &[CoreProfile],
    last_profile: &str,
    address: &str,
    sets: &le_sets::KnownSets,
) -> Option<String> {
    let members = le_members(sets, address);
    let of_device = |p: &&CoreProfile| {
        p.le_audio && !p.hearing_aid && members.iter().any(|m| m.eq_ignore_ascii_case(&p.device_address))
    };
    let last = profiles.iter().filter(of_device).find(|p| p.name == last_profile);
    last.or_else(|| profiles.iter().find(of_device)).map(|p| p.name.clone())
}

/// The profile [`CoreState::resume_last_session`] connects: the last one,
/// when its session was still running as KikuLink stopped and
/// reconnecting is on, or on every start with "connect at startup" on
/// (Discussion #834; `first`: the core's first try since it started),
/// nothing was started since, and its device is connected automatically
fn session_to_resume(
    settings: &CoreSettings,
    profiles: &[CoreProfile],
    state: StreamState,
    first: bool,
) -> Option<String> {
    (settings.setup_done
        && ((settings.auto_reconnect && settings.resume_session) || (first && settings.connect_at_startup))
        && matches!(state, StreamState::Idle | StreamState::Error)
        && profiles.iter().any(|p| p.name == settings.last_profile && settings.auto_connects(&p.device_address)))
    .then(|| settings.last_profile.clone())
}

/// What measure.play does with the stream's source: (the source to play,
/// the one to give back later). `back` is what an earlier play kept.
fn measure_swap(
    on: bool,
    current: Option<SourceRequest>,
    back: Option<SourceRequest>,
) -> Result<(Option<SourceRequest>, Option<SourceRequest>), ErrorInfo> {
    let current = current.ok_or_else(|| err("measure.not_streaming", "error.measure_not_streaming"))?;
    let tone = current == SourceRequest::TestTone;
    Ok(match (on, back) {
        // Already the signal: a play of the stream's own test tone keeps it
        (true, back) if tone => (None, back),
        (true, _) => (Some(SourceRequest::TestTone), Some(current)),
        (false, Some(back)) if tone => (Some(back), None),
        (false, _) => (None, None),
    })
}

/// A refused rate_test.plan or rate_test.start: its code is also its
/// message's language key
fn rate_test_error(code: &'static str) -> ErrorInfo {
    err(code, code)
}

/// Classic surround's calibration: the cycles it takes (2 s each; the
/// rear's speakers sweep over ~25 s) after the first ones it skips
const CALIBRATION_CYCLES: u32 = 15;
const CALIBRATION_SKIP: u32 = 2;

/// classic.rear: what the second adapter's core said or why it is not there
/// Classic surround's volumes: as last seen (0..127), and until when a
/// speaker's own report is not taken (just set here)
#[derive(Debug, Clone, Copy)]
struct ClassicVolumes {
    seen: [Option<u8>; 4],
    quiet_until: [Instant; 4],
    /// Set here, not read back yet: `seen` is what was asked for
    asked: [bool; 4],
    /// The four together (the stream's volume shown): its moves move each
    master: Option<u8>,
}

impl Default for ClassicVolumes {
    fn default() -> Self {
        ClassicVolumes { seen: [None; 4], quiet_until: [Instant::now(); 4], asked: [false; 4], master: None }
    }
}

impl ClassicVolumes {
    /// A volume set here: not taken as one changed on the speaker for a
    /// moment
    fn set(&mut self, i: usize, volume: u8, at: Instant) {
        self.seen[i] = Some(volume);
        self.quiet_until[i] = at + CLASSIC_VOLUME_QUIET;
        self.asked[i] = true;
    }

    /// The volume limit (a level) as it is now: a speaker above it is on its
    /// way down to it, as if set here: no move the others follow
    fn hold(&mut self, now: [Option<u8>; 4], limit: u8, at: Instant) -> [Option<u8>; 4] {
        let held = |v: Option<u8>| v.map(|v| v.min(limit));
        for (i, v) in now.iter().enumerate() {
            if v.max(&self.seen[i]).is_some_and(|v| v > limit) {
                self.set(i, limit, at);
            }
        }
        self.master = held(self.master);
        now.map(held)
    }

    /// The volumes read: the first of `watched` that moved since, and by how
    /// much. A speaker with coarse steps rounds the volume it was set to:
    /// that is where it now stands, not a move the others follow.
    fn read(&mut self, now: [Option<u8>; 4], watched: [Option<usize>; 2], at: Instant) -> Option<(usize, i16)> {
        let mut moves = [None; 4];
        for i in 0..4 {
            if at < self.quiet_until[i] {
                continue;
            }
            if let (Some(was), Some(is)) = (self.seen[i], now[i]) {
                let rounded = std::mem::take(&mut self.asked[i]) && was.abs_diff(is) <= CLASSIC_VOLUME_ROUNDING;
                moves[i] = (was != is && !rounded).then(|| i16::from(is) - i16::from(was));
            }
            self.seen[i] = now[i];
        }
        watched.into_iter().flatten().find_map(|i| moves[i].map(|by| (i, by)))
    }
}

/// How often the main speaker's volume is read, and how long a volume set
/// here is not taken as one changed on the speaker
const CLASSIC_VOLUME_POLL: Duration = Duration::from_millis(400);
const CLASSIC_VOLUME_QUIET: Duration = Duration::from_millis(1500);
/// A speaker with 16 volume steps can end up this far from a volume set
const CLASSIC_VOLUME_ROUNDING: u8 = 8;
/// Classic surround's calibration evens the levels roughly with the
/// speakers' own volumes: a step (of 127) taken as this many dB
const CALIBRATION_DB_PER_STEP: f32 = 0.4;
/// It leaves alone a speaker within this of the quietest (dB)
const CALIBRATION_DB_CLOSE: f32 = 1.5;

/// Classic surround's source as started
#[derive(Debug, Clone)]
struct ClassicSource {
    source: String,
    source_id: Option<String>,
    source_name: Option<String>,
}

/// Classic surround: a speaker's volume (0..127) within 1..99 % while a
/// main speaker's buttons move the others (one at 0 or 100 % could not step
/// that way any more; all of them, so that their levels stay alike)
fn classic_in_range(volume: u8, main: bool) -> u8 {
    // An explicit 0 (muted) passes through; only a non-zero level is held
    // inside 1..99 % so a main speaker (or Windows while carried) can still
    // step it either way. Raising a 0 to 1 would leave the speakers faintly
    // audible while the UI shows them muted, and make the poll re-send it.
    if main && volume != 0 { volume.clamp(CLASSIC_VOLUME_LOW, CLASSIC_VOLUME_HIGH) } else { volume }
}

/// 1 % and 99 % as AVRCP volumes
const CLASSIC_VOLUME_LOW: u8 = 1;
const CLASSIC_VOLUME_HIGH: u8 = 126;

/// A speaker's volume (0..127) turned down by `db` (below 0) roughly; None
/// when it is close enough already
fn calibration_volume(volume: u8, db: f32) -> Option<u8> {
    if db > -CALIBRATION_DB_CLOSE {
        return None;
    }
    let steps = (-db / CALIBRATION_DB_PER_STEP).round() as i16;
    Some((i16::from(volume) - steps).clamp(1, 127) as u8).filter(|to| *to != volume)
}

/// A stereo side's shift (us, positive: its right channel earlier) as the
/// mixer's added delays (ms) of its two lanes: the other one later
fn shift_delays(shift_us: i32) -> [f32; 2] {
    let ms = shift_us.unsigned_abs() as f32 / 1000.0;
    if shift_us > 0 { [ms, 0.0] } else { [0.0, ms] }
}

/// Each pair's two lanes' delays (ms) from the pair's own (the less
/// delayed one's): equal for two speakers (their shift is the pair's),
/// a stereo side's shift between them. True when any changed
fn classic_pair_delays(delay_ms: &mut Vec<f32>, config: &ipc::ClassicConfig) -> bool {
    delay_ms.resize(4.max(delay_ms.len()), 0.0);
    let mut changed = false;
    for (first, stereo, shift) in
        [(0, config.front_stereo, config.front_shift_us), (2, config.rear_stereo, config.rear_shift_us)]
    {
        let base = delay_ms[first].min(delay_ms[first + 1]).max(0.0);
        let extra = if stereo { shift_delays(shift) } else { [0.0; 2] };
        for k in 0..2 {
            let to = base + extra[k];
            if (delay_ms[first + k] - to).abs() > 0.001 {
                delay_ms[first + k] = to;
                changed = true;
            }
        }
    }
    changed
}

/// A stereo device's two channels' volumes (0..127): the device's volume,
/// each channel turned down by its mixer level (dB)
fn stereo_channels(device: u8, db: [f32; 2]) -> [u8; 2] {
    db.map(|d| (i16::from(device) - (-d.min(0.0) / CALIBRATION_DB_PER_STEP).round() as i16).clamp(0, 127) as u8)
}

/// Two channels' volumes as one device's: its volume the louder one's, the
/// quieter one turned down in the mixer (dB)
fn stereo_split(v: [u8; 2]) -> (u8, [f32; 2]) {
    let device = v[0].max(v[1]);
    (device, v.map(|c| -f32::from(device - c) * CALIBRATION_DB_PER_STEP))
}

/// The rear core's stream: its left speaker (the right one is added)
fn classic_rear_start(rl: &str, codec: &str, src: &ClassicSource) -> Method {
    Method::StreamStartCustom {
        device: rl.to_string(),
        device_name: None,
        codec: codec.to_string(),
        quality: "hq".into(),
        sample_rate: None,
        bit_depth: None,
        source: src.source.clone(),
        source_id: src.source_id.clone(),
        source_name: src.source_name.clone(),
        max_media_payload: None,
        abr: None,
        lhdcv5_low_latency: None,
        aptxad_source_timed: None,
        codec_fallback: Some(true),
        // Its volume follows the main speaker's here, not Windows'
        volume_sync: Some("off".into()),
    }
}

/// The stream here: the front's left speaker. `sync_windows`: FL follows
/// the Windows volume (and carries it to the four together in
/// `classic_watch_volumes`); off: FL keeps its own volume like the others.
fn classic_front_start(fl: &str, codec: &str, src: &ClassicSource, sync_windows: bool) -> CustomStream {
    CustomStream {
        device: fl.to_string(),
        codec: codec.to_string(),
        quality: "hq".into(),
        source: src.source.clone(),
        source_id: src.source_id.clone(),
        source_name: src.source_name.clone(),
        codec_fallback: Some(true),
        volume_sync: Some(if sync_windows { "auto" } else { "off" }.into()),
        ..CustomStream::default()
    }
}

fn classic_error(why: &str) -> ErrorInfo {
    ErrorInfo {
        code: "classic.rear".into(),
        message: Msg { key: "error.classic_rear".into(), args: vec![why.to_string()] },
    }
}

/// A request whose parameters do not make sense (ipc.error.bad_request)
/// More headphones (developer mode) as the clients see them
fn to_ipc_outputs(service: &Service) -> Vec<ipc::OutputState> {
    service
        .outputs_status()
        .into_iter()
        .map(|o| ipc::OutputState {
            address: bt_api::addr_str(&o.addr).to_uppercase(),
            state: o.phase.key().into(),
            codec: o.codec,
            bitrate_kbps: o.bitrate_kbps,
            reported_ms: o.reported_ms,
            offset_ms: o.offset_ms,
            added_ms: o.added_ms,
            codec_choice: o.choice.map(|k| k.key().into()),
            codecs: o.codecs.iter().map(|k| k.key().into()).collect(),
            channel: o.pick.key().into(),
            tws: o.tws.map(|p| ipc::OutputPair { swap: p.swap, mono: p.mono, shift_us: p.shift_us, linked: p.linked }),
            volume: o.volume,
        })
        .collect()
}

/// Developer mode is on (the HID host's requests)
fn developer(state: &CoreState) -> Result<(), ErrorInfo> {
    if state.service.settings().debug_mode { Ok(()) } else { Err(err("developer.off", "ipc.error.developer_only")) }
}

/// Not while the core runs as a service (the server refuses such requests
/// already: ipc::access)
fn not_in_service_mode() -> Result<(), ErrorInfo> {
    if paths::service_mode() { Err(err(ipc::access::NOT_IN_SERVICE, "error.not_in_service")) } else { Ok(()) }
}

/// A result as JSON (plain data: it cannot fail)
fn json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn to_ipc_profile(p: &CoreProfile, legacy: u16) -> Profile {
    Profile {
        name: p.name.clone(),
        device_address: p.device_address.clone(),
        device_name: p.device_name.clone(),
        codec: p.codec.clone(),
        quality: p.quality.clone(),
        abr: p.abr,
        lhdcv5_low_latency: p.lhdcv5_low_latency,
        earbuds_low_latency: p.earbuds_low_latency,
        aptxad_source_timed: p.aptxad_source_timed,
        codec_fallback: p.codec_fallback,
        codec_forced: p.codec_forced,
        unlisted_options: p.unlisted_options,
        sample_rate: p.sample_rate,
        bit_depth: p.bit_depth,
        capture_mode: p.capture_mode.clone(),
        audio_device_id: p.audio_device_id.clone(),
        audio_device_name: p.audio_device_name.clone(),
        auto_switch_device: p.auto_switch_device,
        app_exe: p.app_exe.clone(),
        app_name: p.app_name.clone(),
        volume_sync: p.volume_sync.clone(),
        volume_device_id: p.volume_device_id.clone(),
        volume_device_name: p.volume_device_name.clone(),
        max_media_payload: p.max_media_payload.unwrap_or(legacy),
        le_audio: p.le_audio,
        hearing_aid: p.hearing_aid,
        hearing_aid_beside: p.hearing_aid_beside.clone(),
        hearing_aid_delay_ms: p.hearing_aid_delay_ms,
        hearing_aid_volume: p.hearing_aid_volume,
        le_low_latency: p.le_low_latency,
        le_game: p.le_game,
        mic_gain_db: p.mic_gain_db,
        le_preset: p.le_preset.clone(),
        le_call_preset: p.le_call_preset.clone(),
        le_call_game: p.le_call_game,
        le_mic_preset: p.le_mic_preset.clone(),
        le_swap_channels: p.le_swap_channels,
        le_alone_channel: p.le_alone_channel.clone(),
        headset_mic: p.headset_mic.clone(),
        mic_device_id: p.mic_device_id.clone(),
        mic_device_name: p.mic_device_name.clone(),
        mic_muted: p.mic_muted,
        mic_default_input: p.mic_default_input,
        mic_auto_ignore: p.mic_auto_ignore.clone(),
        voice_codec: p.voice_codec.clone(),
        mic_rate: p.mic_rate,
        le_mic_side: p.le_mic_side.clone(),
        mic_processing: p.mic_processing,
        sbc_bitpool: p.sbc_bitpool,
        sbcxq_bitpool: p.sbcxq_bitpool,
        sbc_min_bitpool: p.sbc_min_bitpool,
        sbcxq_min_bitpool: p.sbcxq_min_bitpool,
        sbc_blocks: p.sbc_blocks,
        sbc_subbands: p.sbc_subbands,
        sbc_allocation: p.sbc_allocation.clone(),
        sbc_channel_mode: p.sbc_channel_mode.clone(),
        codec_settings: p.codec_settings.iter().map(|(c, v)| (c.clone(), to_ipc_codec_values(v))).collect(),
        codec_order: p.codec_order.clone(),
        media_eq: p.media_eq.to_ipc(),
        call_mic_processing: p.call_mic_processing.clone(),
        call_media_eq: p.call_media_eq.iter().map(|(c, e)| (c.clone(), e.to_ipc())).collect(),
        crossfeed: p.crossfeed,
        channel_balance: p.channel_balance,
        volume_ramp: p.volume_ramp,
        other: later_options(&p.other),
    }
}

/// Later codecs' options among a profile's or a card's keys, and none of the
/// other keys
fn later_options(from: &std::collections::BTreeMap<String, Value>) -> std::collections::BTreeMap<String, Value> {
    let mut to = std::collections::BTreeMap::new();
    profiles::copy_untyped_options(from, &mut to);
    to
}

fn to_ipc_codec_values(v: &profiles::CodecValues) -> ipc::CodecValues {
    ipc::CodecValues {
        quality: v.quality.clone(),
        sample_rate: v.sample_rate,
        bit_depth: v.bit_depth,
        abr: v.abr,
        lhdcv5_low_latency: v.lhdcv5_low_latency,
        aptxad_source_timed: v.aptxad_source_timed,
        sbc_bitpool: v.sbc_bitpool,
        sbcxq_bitpool: v.sbcxq_bitpool,
        sbc_min_bitpool: v.sbc_min_bitpool,
        sbcxq_min_bitpool: v.sbcxq_min_bitpool,
        sbc_blocks: v.sbc_blocks,
        sbc_subbands: v.sbc_subbands,
        sbc_allocation: v.sbc_allocation.clone(),
        sbc_channel_mode: v.sbc_channel_mode.clone(),
        unlisted_options: v.unlisted_options,
        other: later_options(&v.other),
    }
}

fn from_ipc_codec_values(v: &ipc::CodecValues) -> profiles::CodecValues {
    profiles::CodecValues {
        quality: v.quality.clone(),
        sample_rate: v.sample_rate,
        bit_depth: v.bit_depth,
        abr: v.abr,
        lhdcv5_low_latency: v.lhdcv5_low_latency,
        aptxad_source_timed: v.aptxad_source_timed,
        sbc_bitpool: v.sbc_bitpool,
        sbcxq_bitpool: v.sbcxq_bitpool,
        sbc_min_bitpool: v.sbc_min_bitpool,
        sbcxq_min_bitpool: v.sbcxq_min_bitpool,
        sbc_blocks: v.sbc_blocks,
        sbc_subbands: v.sbc_subbands,
        sbc_allocation: v.sbc_allocation.clone(),
        sbc_channel_mode: v.sbc_channel_mode.clone(),
        unlisted_options: v.unlisted_options,
        other: later_options(&v.other),
    }
}

/// The last microphone recording of Measurements: its file name and length
static MIC_RECORDING: std::sync::Mutex<Option<(String, f32)>> = std::sync::Mutex::new(None);

/// measure.mic_monitor's and measure.mic_record's answer
fn mic_tools() -> ipc::MeasureMic {
    use pipeline::mic_monitor as m;
    let running = m::recording();
    let (recording, recorded_s) = match &running {
        Some((path, secs)) => (path.file_name().map(|n| n.to_string_lossy().into_owned()), *secs as f32),
        None => {
            MIC_RECORDING.lock().unwrap_or_else(|e| e.into_inner()).clone().map_or((None, 0.0), |(n, s)| (Some(n), s))
        }
    };
    ipc::MeasureMic {
        monitor: m::monitor_on(),
        monitor_db: m::monitor_db(),
        recording,
        recording_on: running.is_some(),
        recorded_s,
        gain_db: m::gain_db(),
        frames: pipeline::le_rx::running_counters().map(|c| ipc::MeasureMicFrames {
            decoded: c.decoded,
            concealed: c.concealed,
            late: c.late,
        }),
    }
}

/// measure.mic_record: a WAV file of the headset microphone in `dir`
/// starts (`on`) or the one running ends
fn mic_record(dir: &std::path::Path, on: bool) -> Result<ipc::MeasureMic, ErrorInfo> {
    use pipeline::mic_monitor as m;
    if let Some(done) = m::stop_recording() {
        match done {
            Ok((path, secs)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                tracing::info!("measurements: microphone recorded to {name} ({secs:.1} s)");
                *MIC_RECORDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((name, secs as f32));
            }
            Err(e) => tracing::warn!("measurements: the microphone recording did not finish: {e}"),
        }
    }
    if on {
        let stamp = paths::local_stamp();
        let path = dir.join(format!("mic-{stamp}.wav"));
        m::start_recording(&path).map_err(|e| {
            tracing::warn!("measurements: the microphone recording does not start: {e}");
            ErrorInfo {
                code: "measure.mic_record_failed".into(),
                message: Msg { key: "error.measure_mic_record_failed".into(), args: vec![e.to_string()] },
            }
        })?;
        tracing::info!("measurements: recording the microphone");
    }
    Ok(mic_tools())
}

/// The headset microphone's pre-gain in force (Profile.mic_gain_db),
/// logged when it changes. Only with Measurements in force (`measurements`,
/// CoreSettings::measurements: developer mode with that tool turned on):
/// its one control is in Tools > Measurements, so without it a
/// saved pre-gain is not applied (0 dB)
fn set_mic_gain(db: i8, measurements: bool) {
    let db = if measurements { db } else { 0 };
    if pipeline::mic_monitor::gain_db() != db {
        tracing::info!("microphone pre-gain: {db} dB");
    }
    pipeline::mic_monitor::set_gain_db(db);
}

/// The microphone's processing within the ranges the chain takes (a gate
/// below its lowest threshold is off)
fn clamp_mic_processing(p: ipc::MicProcessing) -> ipc::MicProcessing {
    ipc::MicProcessing {
        enabled: p.enabled,
        gain_db: p.gain_db.clamp(-12, 24),
        suppression: p.suppression.min(100),
        gate_db: p.gate_db.clamp(ipc::MicProcessing::GATE_OFF_DB, -20),
        compressor: p.compressor.min(100),
    }
}

/// Applies the UI's profile onto the stored one (unknown keys kept)
fn merge_profile(base: Option<&CoreProfile>, p: &Profile) -> CoreProfile {
    let mut c = base.cloned().unwrap_or_default();
    c.name = p.name.clone();
    c.device_address = p.device_address.to_uppercase();
    c.device_name = p.device_name.clone();
    c.codec = p.codec.clone();
    c.quality = p.quality.clone();
    c.abr = p.abr;
    c.lhdcv5_low_latency = p.lhdcv5_low_latency;
    c.earbuds_low_latency = p.earbuds_low_latency;
    c.aptxad_source_timed = p.aptxad_source_timed;
    c.codec_fallback = p.codec_fallback;
    c.codec_forced = p.codec_forced;
    c.unlisted_options = p.unlisted_options;
    c.sample_rate = p.sample_rate;
    c.bit_depth = p.bit_depth;
    c.capture_mode = p.capture_mode.clone();
    c.audio_device_id = p.audio_device_id.clone();
    c.audio_device_name = p.audio_device_name.clone();
    c.auto_switch_device = p.auto_switch_device;
    c.app_exe = p.app_exe.clone();
    c.app_name = p.app_name.clone();
    c.volume_sync = p.volume_sync.clone();
    c.volume_device_id = p.volume_device_id.clone();
    c.volume_device_name = p.volume_device_name.clone();
    c.max_media_payload = Some(media_queue::media::clamp_media_payload_limit(p.max_media_payload as u32));
    c.le_audio = p.le_audio;
    c.hearing_aid = p.hearing_aid && p.le_audio;
    // Beside a classic device only, a known address, a delay within range
    let beside = (!p.le_audio).then(|| bt_api::parse_addr(&p.hearing_aid_beside)).flatten();
    c.hearing_aid_beside = beside.map(|a| bt_api::addr_str(&a)).unwrap_or_default();
    c.hearing_aid_delay_ms =
        if beside.is_some() { p.hearing_aid_delay_ms.min(kikulink_core::asha::MAX_DELAY_MS) } else { 0 };
    c.hearing_aid_volume =
        if beside.is_some() { p.hearing_aid_volume.min(0) } else { kikulink_core::asha::DEFAULT_VOLUME };
    c.le_low_latency = p.le_low_latency;
    c.le_game = p.le_audio && p.le_game;
    c.mic_gain_db = p.mic_gain_db.clamp(pipeline::mic_monitor::GAIN_MIN_DB, pipeline::mic_monitor::GAIN_MAX_DB);
    c.le_preset = if p.le_audio { p.le_preset.trim().to_owned() } else { String::new() };
    c.le_call_preset = if p.le_audio { p.le_call_preset.trim().to_owned() } else { String::new() };
    c.le_call_game = p.le_audio && p.le_call_game;
    c.le_mic_preset = if p.le_audio { p.le_mic_preset.trim().to_owned() } else { String::new() };
    c.le_swap_channels = p.le_swap_channels;
    c.le_alone_channel = kikulink_core::le_channels::saved_key(&p.le_alone_channel);
    // Normalized: anything but "on" / "auto" is "off"
    c.headset_mic = HeadsetMic::parse(&p.headset_mic).as_str().into();
    c.mic_device_id = p.mic_device_id.clone();
    c.mic_device_name = p.mic_device_name.clone();
    c.mic_muted = p.mic_muted;
    c.mic_default_input = p.mic_default_input;
    // Normalized: file names only, ".exe" added, each once
    c.mic_auto_ignore = profiles::normalized_mic_auto_ignore(&p.mic_auto_ignore);
    // A call codec not known reads as none chosen
    c.voice_codec = kikulink_core::VoiceCodec::from_name(&p.voice_codec).map_or(String::new(), |v| v.name().into());
    // No longer chosen (LC3 manual's microphone preset sets the rate): one
    // an older version saved goes with the next save
    c.mic_rate = 0;
    // Normalized: anything but "left" / "right" is "" (auto)
    c.le_mic_side = le_audio::plan::MicSide::from_key(&p.le_mic_side).key().into();
    c.mic_processing = clamp_mic_processing(p.mic_processing);
    c.sbc_bitpool = p.sbc_bitpool;
    c.sbcxq_bitpool = p.sbcxq_bitpool;
    c.sbc_min_bitpool = p.sbc_min_bitpool;
    c.sbcxq_min_bitpool = p.sbcxq_min_bitpool;
    c.sbc_blocks = p.sbc_blocks;
    c.sbc_subbands = p.sbc_subbands;
    c.sbc_allocation = p.sbc_allocation.clone();
    c.sbc_channel_mode = p.sbc_channel_mode.clone();
    // Later codecs' options as the UI has them; the stored profile's other
    // keys stay
    profiles::copy_untyped_options(&p.other, &mut c.other);
    // The codec in use has its settings in the fields above, by card: aptX
    // Adaptive's own stay while its LL card is chosen, and LL's while it is
    // not (issue #86)
    let card = profiles::card_key(&p.codec, &p.quality);
    c.codec_settings = p
        .codec_settings
        .iter()
        .filter(|(k, _)| k.as_str() != card)
        .map(|(k, v)| (k.clone(), from_ipc_codec_values(v)))
        .collect();
    // The codecs' keys, each once (the cards' order: FastStream, Opus 05 and
    // SSC too, which Auto and the fallback never take); the UI sends none for
    // the default order; aptX Adaptive LL's card has its own place
    c.media_eq = MediaEq::from_ipc(&p.media_eq);
    c.call_mic_processing = p.call_mic_processing.iter().map(|(k, m)| (k.clone(), clamp_mic_processing(*m))).collect();
    c.call_media_eq = p.call_media_eq.iter().map(|(k, e)| (k.clone(), MediaEq::from_ipc(e))).collect();
    c.crossfeed = p.crossfeed;
    c.channel_balance = ipc::ChannelBalance {
        balance: p.channel_balance.balance.clamp(-100, 100),
        mono: p.channel_balance.mono,
        swap_lr: p.channel_balance.swap_lr,
    };
    c.volume_ramp = ipc::VolumeRamp {
        enabled: p.volume_ramp.enabled,
        idle_seconds: p.volume_ramp.idle_seconds.clamp(5, 3600),
        ramp_ms: p.volume_ramp.ramp_ms.clamp(500, 30000),
        start_percent: p.volume_ramp.start_percent.min(90),
        arm_on_connect: p.volume_ramp.arm_on_connect,
    };
    c.codec_order = Vec::new();
    let keys = p.codec_order.iter().filter_map(|k| {
        if k.eq_ignore_ascii_case(profiles::APTXAD_LL_CARD) {
            Some(profiles::APTXAD_LL_CARD)
        } else {
            codec::CodecKind::from_key(k).map(codec::CodecKind::key)
        }
    });
    for k in keys {
        if !c.codec_order.iter().any(|x| x == k) {
            c.codec_order.push(k.to_string());
        }
    }
    c
}

fn to_ipc_settings(s: &CoreSettings) -> Settings {
    Settings {
        language: s.language.clone(),
        theme: s.theme.clone(),
        ui_style: s.ui_style.clone(),
        glass_backdrop: s.glass_backdrop.clone(),
        glass_tone: s.glass_tone.clone(),
        glass_opacity: s.glass_opacity,
        island_enabled: s.island_enabled,
        island_peek: s.island_peek,
        island_metrics: s.island_metrics.clone(),
        island_display: s.island_display.clone(),
        island_x: s.island_x,
        island_y: s.island_y,
        island_hotkey: s.island_hotkey.clone(),
        island_menu: s.island_menu.clone(),
        island_always_on_top: s.island_always_on_top,
        island_exclude_capture: s.island_exclude_capture,
        island_media: s.island_media,
        island_media_layout: s.island_media_layout.clone(),
        island_media_artwork_tint: s.island_media_artwork_tint,
        island_media_auto_expand: s.island_media_auto_expand,
        island_click_through: s.island_click_through,
        island_accent_sync: s.island_accent_sync,
        start_with_windows: s.start_with_windows,
        start_minimized: s.start_minimized,
        audio_protection: s.audio_protection,
        minimize_to_tray: s.minimize_to_tray,
        tray_click_opens_window: s.tray_click_opens_window,
        flyout_with_quick_settings: s.flyout_with_quick_settings,
        device_order: s.device_order.clone(),
        notify_connected: s.notify_connected,
        ask_device_report: s.ask_device_report,
        battery_low_percent: s.battery_low_percent,
        notifications_enabled: s.notifications_enabled,
        battery_critical_percent: s.battery_critical_percent,
        notify_stream_error: s.notify_stream_error,
        notify_mic_failed: s.notify_mic_failed,
        notify_disconnected: s.notify_disconnected,
        notify_crash: s.notify_crash,
        hotkeys: s.hotkeys.clone(),
        setup_done: s.setup_done,
        check_updates_on_startup: s.check_updates_on_startup,
        include_prereleases: s.include_prereleases,
        include_alphas: s.include_alphas,
        media_keys: s.media_keys,
        auto_reconnect: s.auto_reconnect,
        auto_connect_paired: s.auto_connect_paired,
        fallback_output_id: s.fallback_output_id.clone(),
        fallback_output_name: s.fallback_output_name.clone(),
        signal_alert_enabled: s.signal_alert_enabled,
        signal_alert_threshold: s.signal_alert_threshold,
        eq_enabled: s.eq_enabled,
        eq_preset: s.eq_preset,
        le_relink_via_classic: s.le_relink_via_classic,
        codec_test_stability_secs: s.codec_test_stability_secs,
        away_reconnect_mode: s.away_reconnect_mode.clone(),
        away_reconnect_minutes: s.away_reconnect_minutes,
        away_reconnect_count: s.away_reconnect_count,
        connect_at_startup: s.connect_at_startup,
        vb_cable_note_hidden: s.vb_cable_note_hidden,
        hifi_cable_note_hidden: s.hifi_cable_note_hidden,
        cables_dialog_shown: s.cables_dialog_shown,
        unlisted_options_warned: s.unlisted_options_warned,
        volume_sync: s.volume_sync,
        volume_indicator: s.volume_indicator,
        volume_limit: s.volume_limit,
        switch_calls_output: s.switch_calls_output,
        mute_output: s.mute_output,
        volume_mixer: s.volume_mixer,
        all_audio_devices: s.all_audio_devices,
        developer_mode: s.debug_mode,
        dev_features: s.dev_features,
        pc_link: s.pc_link.clone(),
        gaia: s.gaia.clone(),
        shared_radio_enabled: s.shared_radio_enabled,
        shared_radio_adapter: s.shared_radio_adapter.clone(),
        shared_radio_peers: s
            .shared_radio_peers
            .iter()
            .map(|p| SharedRadioPeer { address: p.address.clone(), name: p.name.clone() })
            .collect(),
        shared_radio_all: s.shared_radio_all,
        shared_radio_voice: s.shared_radio_voice,
        dev_overrides: DevOverrides {
            rtp_marker: s.dev_overrides.rtp_marker,
            packet_dump: s.dev_overrides.packet_dump,
            aac_config_bitrate0: s.dev_overrides.aac_config_bitrate0,
            aac_bitrate_kbps: s.dev_overrides.aac_bitrate_kbps,
            aac_no_peak: s.dev_overrides.aac_no_peak,
            aac_no_afterburner: s.dev_overrides.aac_no_afterburner,
            aac_latm_v0: s.dev_overrides.aac_latm_v0,
            auto_codec_settings: s.dev_overrides.auto_codec_settings,
            match_source: s.dev_overrides.match_source,
            ignore_sink_max: s.dev_overrides.ignore_sink_max,
            queue_max_wait_ms: s.dev_overrides.queue_max_wait_ms,
            encode_at_send: s.dev_overrides.encode_at_send,
            keep_bitrate_on_slow_link: s.dev_overrides.keep_bitrate_on_slow_link,
            auto_mic_tick_poll: s.dev_overrides.auto_mic_tick_poll,
            abr_extended: s.dev_overrides.abr_extended,
            controller_media_max: s.dev_overrides.controller_media_max,
            silence_behind: s.dev_overrides.silence_behind,
            idle_suspend_secs: s.dev_overrides.idle_suspend_secs,
            lhdcv5_bitrate_kbps: s.dev_overrides.lhdcv5_bitrate_kbps,
            opus_bitrate_kbps: s.dev_overrides.opus_bitrate_kbps,
            opus05_bitrate_kbps: s.dev_overrides.opus05_bitrate_kbps,
            media_flush_off: s.dev_overrides.media_flush_off,
            low_latency_capture: s.dev_overrides.low_latency_capture,
            leave_bad_channels: s.dev_overrides.leave_bad_channels,
            short_call_buffer: s.dev_overrides.short_call_buffer,
        },
        dev_vendors: s
            .dev_vendors
            .iter()
            .map(|(id, o)| {
                let mode = match o.mode {
                    vendor::Mode::Auto => ipc::VendorMode::Auto,
                    vendor::Mode::Always => ipc::VendorMode::Always,
                    vendor::Mode::Never => ipc::VendorMode::Never,
                };
                (id.clone(), ipc::VendorOverride { mode, options: o.options.clone() })
            })
            .collect(),
        dev_log: DevLog {
            keep_days: s.dev_log.keep_days,
            day_cap_mb: s.dev_log.day_cap_mb,
            always_verbose: match s.dev_log.always_verbose.as_str() {
                "debug" => Some(ipc::LogLevel::Debug),
                "trace" => Some(ipc::LogLevel::Trace),
                _ => None,
            },
            health_every_interval: s.dev_log.health_every_interval,
            capture_audio: s.dev_log.capture_audio,
            capture_private: s.dev_log.capture_private,
        },
        dev_debug: ipc::DevDebug {
            mtk_iso_bulk: s.dev_debug.mtk_iso_bulk,
            usb_priority_completions_off: s.dev_debug.usb_priority_completions_off,
            mtk_iso_pad: s.dev_debug.mtk_iso_pad,
            mtk_command: s.dev_debug.mtk_command.clone(),
            mtk_iso_queue: s.dev_debug.mtk_iso_queue,
            mtk_command_before_reset: s.dev_debug.mtk_command_before_reset,
            mtk_register: s.dev_debug.mtk_register.clone(),
            le_keys_to_windows: s.dev_debug.le_keys_to_windows,
            process_priority: s.dev_debug.process_priority,
            le_latency_c_to_p_ms: s.dev_debug.le_latency_c_to_p_ms,
            le_latency_p_to_c_ms: s.dev_debug.le_latency_p_to_c_ms,
            le_rtn_c_to_p: s.dev_debug.le_rtn_c_to_p,
            le_rtn_p_to_c: s.dev_debug.le_rtn_p_to_c,
            le_interleaved: s.dev_debug.le_interleaved,
            auracast_big_interleaved: s.dev_debug.auracast_big_interleaved,
            auracast_keep_big_with_links: s.dev_debug.auracast_keep_big_with_links,
            auracast_check_receivers: s.dev_debug.auracast_check_receivers,
            auracast_control_receivers: s.dev_debug.auracast_control_receivers.clone(),
            auracast_wait_channels: s.dev_debug.auracast_wait_channels.clone(),
            auracast_set_volume_apart: s.dev_debug.auracast_set_volume_apart,
            auracast_sync_master_volume: s.dev_debug.auracast_sync_master_volume,
            auracast_volume_limit: s.dev_debug.auracast_volume_limit,
            le_buffer_margin: s.dev_debug.le_buffer_margin,
            le_buffer_trim: s.dev_debug.le_buffer_trim,
            le_send_lead: s.dev_debug.le_send_lead,
            le_realign_off: s.dev_debug.le_realign_off,
            asha_ce_length: s.dev_debug.asha_ce_length,
            asha_latency: s.dev_debug.asha_latency,
            le_mic_preset: s.dev_debug.le_mic_preset.clone(),
            le_media_preset: s.dev_debug.le_media_preset.clone(),
            le_game_context: s.dev_debug.le_game_context,
            le_mic_game_any_chip: s.dev_debug.le_mic_game_any_chip,
            le_game_mode: s.dev_debug.le_game_mode,
            le_game_flush_timeout: s.dev_debug.le_game_flush_timeout,
            le_game_presentation_ms: s.dev_debug.le_game_presentation_ms,
            le_mic_retry_same_link: s.dev_debug.le_mic_retry_same_link,
        },
        bt_chip_pid: s.bt_chip_pid,
        bt_chip_fw_stem: s.bt_chip_fw_stem.clone(),
        realtek_custom_firmware: s.realtek_custom_firmware,
        adapter_id: s.adapter_id.clone(),
        adapter_way: s.adapter_way.clone(),
        auracast_adapter_id: s.auracast_adapter_id.clone(),
        auracast_assist_adapter_id: s.auracast_assist_adapter_id.clone(),
        adapter_filter: s.adapter_filter,
        afh: s.afh.clone(),
        remote_sink: s.remote_sink.clone(),
        le_audio_experimental: s.le_audio_experimental,
        le_mode: s.le_mode_chosen().to_owned(),
        device_modes: s
            .device_modes
            .iter()
            .map(|(a, m)| {
                let m = ipc::DeviceModes {
                    default: m.default.clone(),
                    classic_off: m.classic_off,
                    le_off: m.le_off,
                    codecs_off: m.codecs_off.clone(),
                    eq_off: m.eq_off,
                    no_auto_connect: m.no_auto_connect,
                };
                (a.clone(), m)
            })
            .collect(),
        adapter_labels: s.adapter_labels.clone(),
        hearing_aids: s.hearing_aids,
        le_audio_low_latency: s.le_audio_low_latency,
        le_fast_realign: s.le_fast_realign,
        auto_codec: s.auto_codec,
        hid_host: s.hid_host,
        lm_studio_url: s.lm_studio_url.clone(),
        lm_studio_model: s.lm_studio_model.clone(),
        lm_studio_api_key: s.lm_studio_api_key.clone(),
        auto_restore_driver: s.auto_restore_driver,
        match_source: s.match_source,
        idle_disconnect_minutes: s.idle_disconnect_minutes,
        mic_ducking_enabled: s.mic_ducking_enabled,
        mic_ducking_percent: s.mic_ducking_percent,
        app_rules: s.app_rules.clone(),
        process_priority: s.process_priority,
        ui_priority: s.ui_priority,
        disable_power_throttling: s.disable_power_throttling,
        background_eco_qos: s.background_eco_qos,
        dynamic_streaming_boost: s.dynamic_streaming_boost,
        battery_eco_mode: s.battery_eco_mode,
        ui_idle_exit_minutes: s.ui_idle_exit_minutes,
        share_compat_data: s.share_compat_data,
        own_driver: s.own_driver,
        core_priority: crate::system::process::priority_class().to_owned(),
    }
}

/// The Hi-Fi Cable's playback device ("Hi-Fi Cable Input"): the headset
/// microphone's cable (issue #86)
fn hifi_cable(devices: &[audio_capture::DeviceInfo]) -> Option<&audio_capture::DeviceInfo> {
    devices.iter().find(|d| profiles::is_hifi_cable(&d.name))
}

/// Service mode (crate::rules): whether settings.set with `s` changes
/// anything only an elevated client may change: developer mode itself and
/// what reaches past the stream (the adapter's transport and raw commands,
/// keys handed to Windows, logging, vendor protocols, the tools that show
/// keys or install drivers, the shared radio), the chip, its firmware and
/// radio settings, the receiver host, the PC audio link's role, PC sent to,
/// address, port, microphone output and microphone (receiving lets paired PCs
/// play into the headphones and take their microphone, sending takes this
/// PC's audio off the machine), the GAIA tool's choices of equalizer and
/// noise-control source.
/// Not the adapter to use (or the Auracast adapter): a choice among the
/// adapters an administrator already gave to KikuLink. Not developer
/// mode's overrides of the codec and the stream ([`stream_only_dev`]):
/// they change only what KikuLink plays, as the user's own settings do.
pub(crate) fn admin_settings_change(base: &CoreSettings, s: &Settings) -> bool {
    let m = stream_only_dev(base, merge_settings(base, s));
    m.debug_mode != base.debug_mode
        || m.dev_overrides != base.dev_overrides
        || m.dev_vendors != base.dev_vendors
        || m.dev_log != base.dev_log
        || m.dev_debug != base.dev_debug
        || m.dev_features != base.dev_features
        || m.bt_chip_pid != base.bt_chip_pid
        || m.bt_chip_fw_stem != base.bt_chip_fw_stem
        || m.realtek_custom_firmware != base.realtek_custom_firmware
        || m.afh != base.afh
        || m.remote_sink != base.remote_sink
        || m.shared_radio_enabled != base.shared_radio_enabled
        || m.shared_radio_adapter != base.shared_radio_adapter
        || m.shared_radio_peers != base.shared_radio_peers
        || m.process_priority != base.process_priority
        || m.disable_power_throttling != base.disable_power_throttling
        || m.dynamic_streaming_boost != base.dynamic_streaming_boost
        || m.battery_eco_mode != base.battery_eco_mode
        || m.shared_radio_all != base.shared_radio_all
        || m.shared_radio_voice != base.shared_radio_voice
        || m.pc_link.role != base.pc_link.role
        || m.pc_link.send_to != base.pc_link.send_to
        || m.pc_link.host != base.pc_link.host
        || m.pc_link.port != base.pc_link.port
        || m.pc_link.mic_output != base.pc_link.mic_output
        || m.pc_link.mic != base.pc_link.mic
        || m.gaia != base.gaia
        || m.hid_host != base.hid_host
        || m.auto_restore_driver != base.auto_restore_driver
        || m.share_compat_data != base.share_compat_data
        || m.lm_studio_url != base.lm_studio_url
        || m.lm_studio_model != base.lm_studio_model
        || m.lm_studio_api_key != base.lm_studio_api_key
}

/// The settings of a reset (Settings > Reset settings, `settings.reset`):
/// the defaults, but for the interface language and the finished setup,
/// which stay (the same language reads the result, and no wizard follows
/// the reset). A remembered volume, a device's mode, an adapter's name and
/// any key of another version go with the rest.
pub(crate) fn reset_settings(base: &CoreSettings) -> CoreSettings {
    CoreSettings { language: base.language.clone(), setup_done: base.setup_done, ..CoreSettings::default() }
}

/// Whether a settings change must build the Bluetooth stack again: what the
/// stack, the adapter list or the LE Audio modes read of them
fn radio_settings_changed(base: &CoreSettings, now: &CoreSettings) -> bool {
    base.debug_mode != now.debug_mode
        || base.adapter_filter != now.adapter_filter
        || base.le_audio() != now.le_audio()
        || base.le_mode != now.le_mode
        || base.hearing_aids != now.hearing_aids
        || base.afh != now.afh
        || base.bt_chip_pid != now.bt_chip_pid
        || base.bt_chip_fw_stem != now.bt_chip_fw_stem
        || base.realtek_custom_firmware != now.realtek_custom_firmware
        || base.shared_radio_enabled != now.shared_radio_enabled
        || base.shared_radio_adapter != now.shared_radio_adapter
        || base.shared_radio_peers != now.shared_radio_peers
        || base.adapter_id != now.adapter_id
        || base.auracast_adapter_id != now.auracast_adapter_id
        || base.hid_host() != now.hid_host()
}

/// `m` with the developer settings that change only the codec and the
/// stream taken from `base`, so that admin_settings_change does not count
/// them: the codec overrides, LE Audio's stream parameters and presets, and
/// the features that only show a screen or shape the sound. A field not
/// named here counts, so a new one needs an administrator until it is
/// added.
fn stream_only_dev(base: &CoreSettings, mut m: CoreSettings) -> CoreSettings {
    m.ui_priority = base.ui_priority;
    m.background_eco_qos = base.background_eco_qos;
    m.ui_idle_exit_minutes = base.ui_idle_exit_minutes;
    // Not the packet dump: it writes the audio into the log
    m.dev_overrides = codec::dev::DevOverrides { packet_dump: m.dev_overrides.packet_dump, ..base.dev_overrides };
    let (d, b) = (&mut m.dev_debug, &base.dev_debug);
    d.le_latency_c_to_p_ms = b.le_latency_c_to_p_ms;
    d.le_latency_p_to_c_ms = b.le_latency_p_to_c_ms;
    d.le_rtn_c_to_p = b.le_rtn_c_to_p;
    d.le_rtn_p_to_c = b.le_rtn_p_to_c;
    d.le_interleaved = b.le_interleaved;
    d.auracast_big_interleaved = b.auracast_big_interleaved;
    d.auracast_keep_big_with_links = b.auracast_keep_big_with_links;
    d.auracast_check_receivers = b.auracast_check_receivers;
    d.auracast_control_receivers = b.auracast_control_receivers.clone();
    d.auracast_wait_channels = b.auracast_wait_channels.clone();
    d.auracast_set_volume_apart = b.auracast_set_volume_apart;
    d.auracast_sync_master_volume = b.auracast_sync_master_volume;
    d.auracast_volume_limit = b.auracast_volume_limit;
    d.le_buffer_margin = b.le_buffer_margin;
    d.le_buffer_trim = b.le_buffer_trim;
    d.le_send_lead = b.le_send_lead;
    d.le_realign_off = b.le_realign_off;
    d.asha_ce_length = b.asha_ce_length;
    d.asha_latency = b.asha_latency;
    d.le_mic_preset.clone_from(&b.le_mic_preset);
    d.le_media_preset.clone_from(&b.le_media_preset);
    d.le_game_context = b.le_game_context;
    d.le_mic_game_any_chip = b.le_mic_game_any_chip;
    d.le_game_mode = b.le_game_mode;
    d.le_game_flush_timeout = b.le_game_flush_timeout;
    d.le_game_presentation_ms = b.le_game_presentation_ms;
    d.le_mic_retry_same_link = b.le_mic_retry_same_link;
    let (f, b) = (&mut m.dev_features, &base.dev_features);
    f.crossfeed = b.crossfeed;
    f.developer_codecs = b.developer_codecs;
    f.tws = b.tws;
    f.measure = b.measure;
    f.services = b.services;
    // Only shows the screen; turning the tool on needs an administrator
    // (sink.start)
    f.a2dp_sink = b.a2dp_sink;
    f.le_audio_sink = b.le_audio_sink;
    f.tray_battery = b.tray_battery;
    m
}

#[cfg(test)]
pub(crate) fn test_ipc_settings(s: &CoreSettings) -> Settings {
    to_ipc_settings(s)
}

#[cfg(test)]
pub(crate) fn test_ipc_profile() -> Profile {
    to_ipc_profile(&CoreProfile::default(), 0)
}

/// The shared radio's list as the UI sent it: valid addresses ("XX:..",
/// upper case) once each, at most SHARED_RADIO_MAX_PEERS
fn shared_radio_peers(list: &[SharedRadioPeer]) -> Vec<kikulink_core::settings::SharedPeer> {
    let mut peers: Vec<kikulink_core::settings::SharedPeer> = Vec::new();
    for p in list {
        let Some(addr) = bt_api::parse_addr(p.address.trim()) else { continue };
        let address = bt_api::addr_str(&addr).to_uppercase();
        if peers.iter().any(|q| q.address == address) {
            continue;
        }
        peers.push(kikulink_core::settings::SharedPeer { address, name: p.name.trim().to_owned() });
    }
    peers.truncate(kikulink_core::settings::SHARED_RADIO_MAX_PEERS);
    peers
}

/// The shared radio's report for the Adapter screen and Diagnostics > Sharing
fn shared_radio_status(r: &hci_transport::shared::SharedRadioStatus) -> SharedRadioStatus {
    let n = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    let transit = |t: Option<hci_transport::shared::Transit>| {
        t.map(|t| SharedRadioTransit { median_us: t.median_us, p99_us: t.p99_us, packets: t.packets })
    };
    SharedRadioStatus {
        state: r.state.key().into(),
        error: r.error.clone(),
        peers: r
            .peers
            .iter()
            .map(|p| SharedRadioLink {
                address: p.address.clone(),
                connected: p.connected,
                rssi: p.rssi,
                interval: p.interval,
                latency: p.latency,
                timeout: p.timeout,
                tx_packets: n(p.tx_packets),
                rx_packets: n(p.rx_packets),
                tx_bytes: n(p.tx_bytes),
                rx_bytes: n(p.rx_bytes),
                seconds: n(p.seconds),
                seen: p.seen.map(n),
            })
            .collect(),
        audio_transit: transit(r.audio_transit),
        guest_transit: transit(r.guest_transit),
    }
}

fn merge_settings(base: &CoreSettings, s: &Settings) -> CoreSettings {
    let mut c = base.clone();
    c.language = s.language.clone();
    c.theme = s.theme.clone();
    c.ui_style = kikulink_core::settings::normalize_ui_style(&s.ui_style).into();
    c.glass_backdrop = kikulink_core::settings::normalize_glass_backdrop(&s.glass_backdrop).into();
    c.glass_tone = kikulink_core::settings::normalize_glass_tone(&s.glass_tone).into();
    c.glass_opacity = kikulink_core::settings::normalize_glass_opacity(s.glass_opacity);
    c.island_enabled = s.island_enabled;
    c.island_peek = s.island_peek;
    c.island_metrics = kikulink_core::settings::normalize_island_metrics(&s.island_metrics);
    c.island_display = s.island_display.clone();
    c.island_x = s.island_x;
    c.island_y = s.island_y;
    c.island_hotkey = s.island_hotkey.clone();
    c.island_menu = kikulink_core::settings::normalize_island_menu(&s.island_menu);
    c.island_always_on_top = s.island_always_on_top;
    c.island_exclude_capture = s.island_exclude_capture;
    c.island_media = s.island_media;
    c.island_media_layout = kikulink_core::settings::normalize_island_media_layout(&s.island_media_layout).into();
    c.island_media_artwork_tint = s.island_media_artwork_tint;
    c.island_media_auto_expand = s.island_media_auto_expand;
    c.island_click_through = s.island_click_through;
    c.island_accent_sync = s.island_accent_sync;
    c.start_with_windows = s.start_with_windows;
    c.start_minimized = s.start_minimized;
    c.audio_protection = s.audio_protection;
    c.minimize_to_tray = s.minimize_to_tray;
    c.tray_click_opens_window = s.tray_click_opens_window;
    c.flyout_with_quick_settings = s.flyout_with_quick_settings;
    c.device_order = if s.device_order == "added" { "added" } else { "name" }.into();
    c.notify_connected = s.notify_connected;
    c.ask_device_report = s.ask_device_report;
    c.battery_low_percent = s.battery_low_percent;
    c.notifications_enabled = s.notifications_enabled;
    // Only the levels the Settings page offers
    c.battery_critical_percent =
        if matches!(s.battery_critical_percent, 0 | 5 | 10) { s.battery_critical_percent } else { 10 };
    c.notify_stream_error = s.notify_stream_error;
    c.notify_mic_failed = s.notify_mic_failed;
    c.notify_disconnected = s.notify_disconnected;
    c.notify_crash = s.notify_crash;
    c.hotkeys.clone_from(&s.hotkeys);
    c.setup_done = s.setup_done;
    c.check_updates_on_startup = s.check_updates_on_startup;
    c.include_prereleases = s.include_prereleases;
    c.include_alphas = s.include_alphas;
    c.media_keys = s.media_keys;
    c.auto_reconnect = s.auto_reconnect;
    c.auto_connect_paired = s.auto_connect_paired;
    c.fallback_output_id = s.fallback_output_id.clone();
    c.fallback_output_name = s.fallback_output_name.clone();
    c.signal_alert_enabled = s.signal_alert_enabled;
    // Only the strengths the alerts offer: an old or hand-edited value
    // falls back to the default, not to a threshold the UI cannot show
    c.signal_alert_threshold = if kikulink_core::settings::SIGNAL_ALERT_THRESHOLDS.contains(&s.signal_alert_threshold) {
        s.signal_alert_threshold
    } else {
        kikulink_core::settings::SIGNAL_ALERT_THRESHOLDS[0]
    };
    c.eq_enabled = s.eq_enabled;
    c.eq_preset = s.eq_preset.min(5);
    c.le_relink_via_classic = s.le_relink_via_classic;
    c.codec_test_stability_secs = s.codec_test_stability_secs.clamp(1, 120);
    c.away_reconnect_mode = match s.away_reconnect_mode.as_str() {
        m @ ("repeat" | "unlimited" | "off") => m.into(),
        _ => base.away_reconnect_mode.clone(),
    };
    c.away_reconnect_minutes = s.away_reconnect_minutes.clamp(1, 60);
    c.away_reconnect_count = s.away_reconnect_count.clamp(1, 1000);
    c.connect_at_startup = s.connect_at_startup;
    c.vb_cable_note_hidden = s.vb_cable_note_hidden;
    c.hifi_cable_note_hidden = s.hifi_cable_note_hidden;
    c.cables_dialog_shown = s.cables_dialog_shown;
    c.unlisted_options_warned = s.unlisted_options_warned;
    c.volume_sync = s.volume_sync;
    c.volume_indicator = s.volume_indicator;
    c.volume_limit = s.volume_limit.filter(|p| *p < 100);
    c.switch_calls_output = s.switch_calls_output;
    c.mute_output = s.mute_output;
    c.volume_mixer = s.volume_mixer;
    c.all_audio_devices = s.all_audio_devices;
    c.debug_mode = s.developer_mode;
    c.dev_features = s.dev_features;
    // The paired PCs are the core's: kept whatever the client sends
    let paired = std::mem::take(&mut c.pc_link.paired);
    c.pc_link.clone_from(&s.pc_link);
    c.pc_link.paired = paired;
    c.gaia.clone_from(&s.gaia);
    c.shared_radio_enabled = s.shared_radio_enabled;
    c.shared_radio_adapter.clone_from(&s.shared_radio_adapter);
    c.shared_radio_peers = shared_radio_peers(&s.shared_radio_peers);
    c.shared_radio_all = s.shared_radio_all;
    c.shared_radio_voice = s.shared_radio_voice;
    c.dev_overrides = codec::dev::DevOverrides {
        rtp_marker: s.dev_overrides.rtp_marker,
        packet_dump: s.dev_overrides.packet_dump,
        aac_config_bitrate0: s.dev_overrides.aac_config_bitrate0,
        // A bit rate the encoder can use at all, or 0 (off)
        aac_bitrate_kbps: codec::dev::clamp_kbps(s.dev_overrides.aac_bitrate_kbps, codec::dev::AAC_KBPS),
        aac_no_peak: s.dev_overrides.aac_no_peak,
        aac_no_afterburner: s.dev_overrides.aac_no_afterburner,
        aac_latm_v0: s.dev_overrides.aac_latm_v0,
        auto_codec_settings: s.dev_overrides.auto_codec_settings,
        match_source: s.dev_overrides.match_source,
        ignore_sink_max: s.dev_overrides.ignore_sink_max,
        // 0 (the default) or a limit the queue can hold
        queue_max_wait_ms: match s.dev_overrides.queue_max_wait_ms {
            0 => 0,
            ms => ms.clamp(codec::dev::QUEUE_WAIT_MIN, codec::dev::QUEUE_WAIT_MAX),
        },
        encode_at_send: s.dev_overrides.encode_at_send,
        keep_bitrate_on_slow_link: s.dev_overrides.keep_bitrate_on_slow_link,
        auto_mic_tick_poll: s.dev_overrides.auto_mic_tick_poll,
        abr_extended: s.dev_overrides.abr_extended,
        controller_media_max: s.dev_overrides.controller_media_max.min(codec::dev::CONTROLLER_MEDIA_MAX),
        silence_behind: s.dev_overrides.silence_behind,
        idle_suspend_secs: s.dev_overrides.idle_suspend_secs,
        lhdcv5_bitrate_kbps: codec::dev::clamp_kbps(s.dev_overrides.lhdcv5_bitrate_kbps, codec::dev::LHDCV5_KBPS),
        opus_bitrate_kbps: codec::dev::clamp_kbps(s.dev_overrides.opus_bitrate_kbps, codec::dev::OPUS_KBPS),
        opus05_bitrate_kbps: codec::dev::clamp_kbps(s.dev_overrides.opus05_bitrate_kbps, codec::dev::OPUS_KBPS),
        media_flush_off: s.dev_overrides.media_flush_off,
        low_latency_capture: s.dev_overrides.low_latency_capture,
        leave_bad_channels: s.dev_overrides.leave_bad_channels,
        short_call_buffer: s.dev_overrides.short_call_buffer,
    };
    // Known vendors and options only, defaults left out
    c.dev_vendors = s
        .dev_vendors
        .iter()
        .filter_map(|(id, o)| {
            let v = vendor::vendor(id)?;
            let mode = match o.mode {
                ipc::VendorMode::Auto => vendor::Mode::Auto,
                ipc::VendorMode::Always => vendor::Mode::Always,
                ipc::VendorMode::Never => vendor::Mode::Never,
            };
            let options = o.options.iter().filter(|x| v.options.contains(&x.as_str())).cloned().collect();
            let o = vendor::Override { mode, options };
            (!o.is_default()).then(|| (id.clone(), o))
        })
        .collect();
    c.dev_log = kikulink_core::settings::DevLog {
        keep_days: s.dev_log.keep_days,
        day_cap_mb: s.dev_log.day_cap_mb,
        always_verbose: match s.dev_log.always_verbose {
            Some(ipc::LogLevel::Debug) => "debug".into(),
            Some(ipc::LogLevel::Trace) => "trace".into(),
            _ => String::new(),
        },
        health_every_interval: s.dev_log.health_every_interval,
        capture_audio: s.dev_log.capture_audio,
        capture_private: s.dev_log.capture_private,
    }
    .clamped();
    c.dev_debug = kikulink_core::settings::DevDebug {
        mtk_iso_bulk: s.dev_debug.mtk_iso_bulk,
        usb_priority_completions_off: s.dev_debug.usb_priority_completions_off,
        mtk_iso_pad: s.dev_debug.mtk_iso_pad.min(hci_transport::iso_intr::PAD_MAX as u16),
        mtk_command: s.dev_debug.mtk_command.trim().to_string(),
        mtk_iso_queue: s.dev_debug.mtk_iso_queue.min(12),
        mtk_command_before_reset: s.dev_debug.mtk_command_before_reset,
        mtk_register: s.dev_debug.mtk_register.trim().to_string(),
        le_keys_to_windows: s.dev_debug.le_keys_to_windows,
        process_priority: s.dev_debug.process_priority,
        le_latency_c_to_p_ms: s.dev_debug.le_latency_c_to_p_ms.min(4000),
        le_latency_p_to_c_ms: s.dev_debug.le_latency_p_to_c_ms.min(4000),
        le_rtn_c_to_p: s.dev_debug.le_rtn_c_to_p.map(|r| r.min(15)),
        le_rtn_p_to_c: s.dev_debug.le_rtn_p_to_c.map(|r| r.min(15)),
        le_interleaved: s.dev_debug.le_interleaved,
        auracast_big_interleaved: s.dev_debug.auracast_big_interleaved,
        auracast_keep_big_with_links: s.dev_debug.auracast_keep_big_with_links,
        auracast_check_receivers: s.dev_debug.auracast_check_receivers,
        auracast_control_receivers: s.dev_debug.auracast_control_receivers.clone(),
        auracast_wait_channels: s.dev_debug.auracast_wait_channels.clone(),
        auracast_set_volume_apart: s.dev_debug.auracast_set_volume_apart,
        auracast_sync_master_volume: s.dev_debug.auracast_sync_master_volume,
        auracast_volume_limit: s.dev_debug.auracast_volume_limit.map(|p| p.min(100)),
        le_buffer_margin: s.dev_debug.le_buffer_margin.map(|m| m.min(7)),
        le_buffer_trim: s.dev_debug.le_buffer_trim,
        le_send_lead: s.dev_debug.le_send_lead.min(bt_api::tuning::SEND_LEAD_MAX),
        le_realign_off: s.dev_debug.le_realign_off,
        asha_ce_length: s.dev_debug.asha_ce_length.filter(|&c| c != 0).map(|c| c.min(bt_api::tuning::ASHA_CE_MAX)),
        asha_latency: s.dev_debug.asha_latency.map(|l| l.min(bt_api::tuning::ASHA_LATENCY_MAX)),
        le_mic_preset: s.dev_debug.le_mic_preset.trim().to_string(),
        le_media_preset: s.dev_debug.le_media_preset.trim().to_string(),
        le_game_context: s.dev_debug.le_game_context,
        le_mic_game_any_chip: s.dev_debug.le_mic_game_any_chip,
        le_game_mode: s.dev_debug.le_game_mode,
        le_game_flush_timeout: s.dev_debug.le_game_flush_timeout.min(8),
        le_game_presentation_ms: s.dev_debug.le_game_presentation_ms.min(40),
        le_mic_retry_same_link: s.dev_debug.le_mic_retry_same_link,
    };
    c.bt_chip_pid = s.bt_chip_pid;
    c.bt_chip_fw_stem = s.bt_chip_fw_stem.clone();
    c.realtek_custom_firmware = s.realtek_custom_firmware;
    c.adapter_id = s.adapter_id.trim().to_string();
    c.adapter_way = WaySetting::from_key(&s.adapter_way).unwrap_or_default().key().to_owned();
    c.auracast_adapter_id = s.auracast_adapter_id.trim().to_string();
    c.auracast_assist_adapter_id = s.auracast_assist_adapter_id.trim().to_string();
    c.adapter_filter = s.adapter_filter;
    c.afh = s.afh.clone();
    c.remote_sink = s.remote_sink.clone();
    // Always Both: the Bluetooth mode is gone (what a client sends is not
    // taken)
    c.le_mode = kikulink_core::settings::LE_MODE_BOTH.to_owned();
    c.le_audio_experimental = true;
    c.device_modes = s
        .device_modes
        .iter()
        .map(|(a, m)| {
            let m = kikulink_core::settings::DeviceModes {
                default: m.default.clone(),
                classic_off: m.classic_off,
                le_off: m.le_off,
                codecs_off: m.codecs_off.clone(),
                eq_off: m.eq_off,
                no_auto_connect: m.no_auto_connect,
            };
            (a.trim().to_uppercase(), m)
        })
        .filter(|(_, m)| *m != kikulink_core::settings::DeviceModes::default())
        .collect();
    // An empty name is Windows' again: not kept
    c.adapter_labels = s
        .adapter_labels
        .iter()
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect();
    c.hearing_aids = s.hearing_aids;
    c.le_audio_low_latency = s.le_audio_low_latency;
    c.le_fast_realign = s.le_fast_realign;
    c.auto_codec = s.auto_codec;
    // Keyboards and mice through KikuLink: only hid.enable turns them on
    // (issue #413). Developer mode off turns them off for good, so that
    // turning it on again later does not bring them back unasked.
    c.hid_host = base.hid_host && s.hid_host && c.debug_mode;
    // KikuLink's own driver for adapter.assign: as the HID host, only
    // adapter.own_driver_enable turns it on, developer mode off for good
    c.own_driver = base.own_driver && s.own_driver && c.debug_mode;
    c.lm_studio_url = s.lm_studio_url.trim().to_string();
    c.lm_studio_model = s.lm_studio_model.trim().to_string();
    // The masked stand-in a service-mode snapshot showed a non-admin
    // client means "unchanged": keep the stored key only if the endpoint URL
    // did not change (never carry a stored key over to a different endpoint).
    c.lm_studio_api_key = if s.lm_studio_api_key.trim() == ipc::MASKED_LM_STUDIO_KEY {
        if c.lm_studio_url.eq_ignore_ascii_case(&base.lm_studio_url) {
            c.lm_studio_api_key.clone()
        } else {
            String::new()
        }
    } else {
        s.lm_studio_api_key.trim().to_string()
    };
    c.auto_restore_driver = s.auto_restore_driver;
    c.match_source = s.match_source;
    c.idle_disconnect_minutes = s.idle_disconnect_minutes.min(240);
    c.mic_ducking_enabled = s.mic_ducking_enabled;
    c.mic_ducking_percent = s.mic_ducking_percent.min(100);
    c.app_rules = s
        .app_rules
        .iter()
        .filter(|r| !r.app_exe.trim().is_empty())
        .map(|r| ipc::AppRule {
            app_exe: r.app_exe.trim().to_ascii_lowercase(),
            app_name: r.app_name.trim().to_string(),
            eq_preset: r.eq_preset.map(|p| p.min(5)),
            low_latency: r.low_latency,
        })
        .collect();
    c.process_priority = s.process_priority;
    c.ui_priority = s.ui_priority;
    c.disable_power_throttling = s.disable_power_throttling;
    c.background_eco_qos = s.background_eco_qos;
    c.dynamic_streaming_boost = s.dynamic_streaming_boost;
    c.battery_eco_mode = s.battery_eco_mode;
    c.ui_idle_exit_minutes = kikulink_core::settings::normalize_ui_idle_exit_minutes(s.ui_idle_exit_minutes);
    c.share_compat_data = s.share_compat_data;
    c
}

fn to_ipc_hid_devices(list: Vec<kikulink_core::HidDevice>) -> Vec<ipc::HidDevice> {
    list.into_iter()
        .map(|d| ipc::HidDevice { address: d.address, name: d.name, connected: d.connected, le: d.le })
        .collect()
}

fn to_ipc_hid_passkey(p: Option<(String, String)>) -> Option<ipc::HidPasskey> {
    p.map(|(address, passkey)| ipc::HidPasskey { address, passkey })
}

/// The devices being added, with the time left as of now
fn to_ipc_hid_checks(service: &Service) -> Vec<ipc::HidCheck> {
    let ms = |d: std::time::Duration| d.as_millis().min(u128::from(u32::MAX)) as u32;
    service
        .hid_checks()
        .into_iter()
        .map(|c| ipc::HidCheck {
            address: c.address,
            name: c.name,
            kind: c.kind.to_string(),
            waiting: c.waiting,
            remaining_ms: ms(c.remaining),
            window_ms: ms(c.window),
        })
        .collect()
}

fn to_ipc_hid_rolled_back(service: &Service) -> Option<ipc::HidRolledBack> {
    service.hid_rolled_back().map(|r| ipc::HidRolledBack {
        address: r.address,
        name: r.name,
        le: r.le,
        reason: r.reason.as_str().to_string(),
    })
}

fn to_ipc_hid_health(service: &Service) -> Option<ipc::HidHealth> {
    service.hid_health().map(|h| {
        let (state, reason) = h.parts();
        ipc::HidHealth { state: state.to_string(), reason: reason.map(str::to_string) }
    })
}

/// The LE Audio sink tool's state for the UI: counters and the configured
/// LC3 streams
fn to_ipc_le_sink(s: Option<kikulink_core::le_sink::LeSinkStatus>) -> Option<ipc::LeSinkState> {
    let s = s?;
    let active = s.config.as_ref().map(|c| c.streams.iter().filter(|x| x.channels > 0).count()).unwrap_or(0);
    let codec = s.config.as_ref().map(|c| {
        let frame_ms = if c.frame_us % 1000 == 0 {
            format!("{}", c.frame_us / 1000)
        } else {
            format!("{:.1}", c.frame_us as f64 / 1000.0)
        };
        format!("LC3 {} kHz, {frame_ms} ms, {active} stream(s)", c.sample_rate / 1000)
    });
    Some(ipc::LeSinkState {
        visible: s.visible,
        connected: s.connected,
        streaming: s.streaming,
        codec,
        sample_rate: s.config.as_ref().map_or(0, |c| c.sample_rate),
        frame_us: s.config.as_ref().map_or(0, |c| c.frame_us),
        streams: active as u8,
        packets: s.packets,
        bytes: s.bytes,
        dropped: s.dropped,
        frames: s.frames,
        concealed: s.concealed,
        errors: s.errors,
        output: s.output,
    })
}

/// A Msg error of crate::hid ("error.hid.off") with its code ("hid.off")
fn hid_err(m: &kikulink_core::Msg) -> ErrorInfo {
    ErrorInfo { code: m.key.strip_prefix("error.").unwrap_or(m.key).to_string(), message: msg(m) }
}

/// What the UI tells about an adapter's firmware besides Realtek's files.
/// Per chip: a vendor's chips without a loader stay unsupported when others
/// have one (bt_chips::chips::LOADER_CHIPS)
fn vendor_note(vendor: ChipVendor, vid: u16, pid: u16) -> Option<Msg> {
    if !chips::chip_supported(vendor, vid, pid) {
        return Some(Msg::new("firmware.vendor_unsupported"));
    }
    let key = match vendor {
        ChipVendor::Intel => "firmware.vendor_intel",
        ChipVendor::Broadcom => "firmware.vendor_broadcom",
        ChipVendor::Csr => "firmware.vendor_csr",
        ChipVendor::Barrot => "firmware.vendor_barrot",
        ChipVendor::Marvell => "firmware.vendor_marvell",
        ChipVendor::Actions => "firmware.vendor_actions",
        ChipVendor::MediaTek => "firmware.vendor_mediatek",
        ChipVendor::Qualcomm => "firmware.vendor_qualcomm",
        // Chips whose firmware comes from Realtek's Windows driver: the
        // RTL8852BD's note names it, the others' (RTL8922A, RTL8852BT) not
        ChipVendor::Realtek => match bt_chips::realtek_btnic::adapter_chip(vid, pid, realtek_usb_firmware()) {
            Some(("RTL8852BD", _)) => "firmware.vendor_realtek_driver",
            Some(_) => "firmware.vendor_realtek_driver_other",
            // A chip with its firmware in flash (RTL8761C)
            None if chips::realtek_other_chip(vid, pid).is_some_and(|c| c.built_in_firmware) => {
                "firmware.vendor_realtek_builtin"
            }
            None => return None,
        },
        ChipVendor::Unknown => return None,
    };
    Some(Msg::new(key))
}

/// LE Audio of the adapter KikuLink uses (AdapterState::le_audio): the
/// running stack's, else what a stack found out on the first WinUSB adapter
fn le_audio_now(running: Option<bool>, adapters: &[AdapterInfo]) -> Option<bool> {
    running.or_else(|| adapters.iter().find(|a| a.usable()).and_then(|a| a.le_audio))
}

/// The adapter in use (AdapterState::active) from its entry in the list:
/// the one at `instance` (the device the stack opened), else the one on
/// WinUSB if two have this VID:PID. One not listed (yet) gets what its
/// VID:PID tells.
fn active_adapter(vid: u16, pid: u16, instance: Option<&str>, adapters: &[AdapterInfo]) -> ipc::ActiveAdapter {
    let same = |a: &&AdapterInfo| a.vid == vid && a.pid == pid;
    let listed = adapters
        .iter()
        .filter(same)
        .find(|a| instance.is_some_and(|i| a.instance_id.eq_ignore_ascii_case(i)))
        .or_else(|| adapters.iter().filter(same).find(|a| a.usable()))
        .or_else(|| adapters.iter().find(same));
    let realtek_driver_chip =
        || bt_chips::realtek_btnic::adapter_chip(vid, pid, realtek_usb_firmware()).map(|(chip, _)| chip.to_owned());
    match listed {
        Some(a) => ipc::ActiveAdapter {
            display_name: a.display_name.clone(),
            windows_name: a.windows_name.clone(),
            vid,
            pid,
            vendor: a.vendor.clone(),
            chip: a
                .realtek_chip
                .clone()
                .or_else(|| (a.vendor == ChipVendor::Realtek.name()).then(realtek_driver_chip).flatten()),
            bt_version: a.bt_version.clone(),
        },
        None => {
            let vendor = chips::vendor_for_usb(vid, pid, None);
            ipc::ActiveAdapter {
                display_name: chips::display_name(vid, pid, None, vendor),
                windows_name: None,
                vid,
                pid,
                vendor: vendor.name().to_owned(),
                chip: (vendor == ChipVendor::Realtek).then(realtek_driver_chip).flatten(),
                bt_version: None,
            }
        }
    }
}

/// The Realtek chip (PID, firmware stem) whose files an adapter's card
/// reports on. The chip setting is one for all adapters, so an adapter of
/// another known vendor (MediaTek, Intel, ...) gets none, else it showed the
/// Realtek adapter's "Firmware OK" (issue #86)
fn adapter_chip(vendor: ChipVendor, realtek_pid: Option<u16>, settings: &CoreSettings) -> (u16, &str) {
    if !matches!(vendor, ChipVendor::Realtek | ChipVendor::Unknown) {
        return (0, "");
    }
    (chips::resolve_chip_pid(settings.bt_chip_pid, &settings.bt_chip_fw_stem, [realtek_pid]), &settings.bt_chip_fw_stem)
}

/// The devices paired in Windows' Bluetooth (its list is one for all its
/// radios): what KikuLink adds may then be taken by both
fn windows_paired() -> Vec<String> {
    // The window's question about such a device names Windows
    if !cfg!(windows) {
        return Vec::new();
    }
    match crate::system::bt_paired::paired_devices() {
        Ok(list) => {
            list.iter().filter(|d| d.remembered || d.authenticated).map(|d| bt_api::addr_str(&d.address)).collect()
        }
        Err(e) => {
            tracing::debug!("Windows' paired devices: {e}");
            Vec::new()
        }
    }
}

/// A radio Windows' Bluetooth has switched on while KikuLink has an adapter of
/// its own (WinUSB): Windows' list of paired devices is one for all radios.
/// Not the virtual controller of Adapter > Share with Windows: that radio
/// is KikuLink's own adapter.
fn other_radio(adapters: &[AdapterInfo]) -> Option<OtherRadio> {
    if !adapters.iter().any(|a| a.usable()) {
        return None;
    }
    let radio = crate::system::bt_radios::radios()
        .into_iter()
        .find(|r| !r.name.is_empty() && !kikulink_core::environment::shared_radio_controller(r))?;
    if crate::system::bt_radios::switched_on() == Some(false) {
        return None;
    }
    let paired = crate::system::bt_paired::paired_devices()
        .is_ok_and(|list| list.iter().any(|d| d.remembered || d.authenticated));
    Some(OtherRadio { name: radio.name, paired })
}

/// The WinUSB adapters that share a USB hub with a 2.4 GHz receiver
/// (AdapterState::near_receiver)
fn near_receiver(adapters: &[AdapterInfo]) -> Vec<String> {
    let winusb: Vec<String> = adapters.iter().filter(|a| a.usable()).map(|a| a.instance_id.clone()).collect();
    kikulink_core::environment::adapters_near_receiver(&winusb)
}

/// What Windows' Bluetooth tells about an adapter: its radio while Windows
/// runs it. A radio it cannot be asked on or that is not running (a
/// vendor's driver, a MediaTek composite device) may still have what
/// Windows' stack stored on its device node: also for an adapter KikuLink
/// does not support (issue #86)
fn windows_radio(
    radios: &[crate::system::bt_radios::WindowsRadio],
    instance_id: &str,
) -> Option<crate::system::bt_radios::WindowsRadio> {
    radios
        .iter()
        .find(|r| r.on_device(instance_id))
        .cloned()
        .map(|mut r| {
            if r.address.is_none()
                && let Some(p) = crate::system::bt_radios::device_radio(instance_id)
            {
                r.address = p.address;
                r.hci_version = r.hci_version.or(p.hci_version);
                r.lmp_version = r.lmp_version.or(p.lmp_version);
                r.manufacturer = r.manufacturer.or(p.manufacturer);
            }
            r
        })
        .or_else(|| crate::system::bt_radios::device_radio(instance_id))
}

/// What keeps a listed adapter from working (AdapterInfo::health):
/// [`driver_health`] on Windows, elsewhere how the system refused it, or why
/// no way reaches it
fn adapter_health(
    a: &kikulink_core::adapter::Adapter,
    radios: &[crate::system::bt_radios::WindowsRadio],
    packages: Option<&ipc::AdapterDriverPackages>,
    own_driver: bool,
    shipped: Option<crate::system::driver::DriverVer>,
) -> Option<ipc::AdapterHealth> {
    use kikulink_core::adapter_health::{System, card_health};
    // An open from before the way changed tells nothing of the way now
    let direct = matches!(a.way, None | Some(Way::Direct));
    let failure = hci_transport::usb::last_open_failure().filter(|_| direct);
    card_health(System::HERE, &a.device.instance_id, failure.as_ref(), || {
        driver_health(&a.device, radios, packages, own_driver, shipped)
    })
    .or_else(|| refused(a))
}

/// [`adapter_health`] by the adapter's driver, with what the core knows
/// besides Device Manager's state: another radio Windows runs, the stack
/// refused its interface, a repair that did not help. An adapter that works
/// ends what a repair left.
fn driver_health(
    d: &crate::system::usb_adapters::UsbDevice,
    radios: &[crate::system::bt_radios::WindowsRadio],
    packages: Option<&ipc::AdapterDriverPackages>,
    own_driver: bool,
    shipped: Option<crate::system::driver::DriverVer>,
) -> Option<ipc::AdapterHealth> {
    use kikulink_core::adapter_health::Facts;
    let id = d.instance_id.as_str();
    // A restore that Zadig's package undid: until the package is gone or
    // the adapter is off WinUSB
    let on_winusb = d.driver_kind.is_kikulink();
    let generated = packages.is_some_and(|p| !p.generated.is_empty());
    if crate::driver::restore_left(id) && !(on_winusb && generated) && packages.is_some() {
        crate::driver::set_restore_left(id, false);
    }
    let claim_failed = matches!(
        hci_transport::usb::last_open_failure(),
        Some(hci_transport::usb::OpenFailure::Claim { instance_id, refusal, .. })
            if instance_id.eq_ignore_ascii_case(id) && refusal != hci_transport::usb::OpenRefusal::Busy
    );
    let memo = crate::driver::repair_memo(id);
    let facts = Facts {
        other_radio: radios.iter().any(|r| !r.on_device(id)),
        claim_failed,
        repair_failed: memo.is_some(),
        silent: kikulink_core::silent_adapter::silent(id),
        generated_left: crate::driver::restore_left(id) && generated,
        ..Facts::of(d, own_driver, shipped)
    };
    let (health, over) = with_memo(memo, &facts, d.driver_kind.is_kikulink());
    if over {
        crate::driver::forget_repair(id);
    }
    health
}

/// Why no way of this system reaches the adapter (Linux)
fn refused(a: &kikulink_core::adapter::Adapter) -> Option<ipc::AdapterHealth> {
    let Some(Way::Refused(key)) = a.way else { return None };
    Some(ipc::AdapterHealth { issue: ipc::AdapterIssue::Problem, message: Msg::new(key), fix: None })
}

/// [`adapter_health`]'s rule for what a repair left: the health to show and
/// whether the memo is over. An assignment that needs Windows restarted (or
/// the adapter replugged) says so, whatever Device Manager shows
/// meanwhile, until the adapter runs on WinUSB; a repair that did not help
/// is over once the adapter runs.
fn with_memo(
    memo: Option<crate::driver::RepairMemo>,
    facts: &kikulink_core::adapter_health::Facts,
    on_winusb: bool,
) -> (Option<ipc::AdapterHealth>, bool) {
    use crate::driver::RepairMemo;
    use kikulink_core::adapter_health::assess;
    let runs = facts.status.working() && facts.winusb_function.is_none() && !facts.claim_failed;
    let forced =
        |key: &str| ipc::AdapterHealth { issue: ipc::AdapterIssue::RestartPending, message: Msg::new(key), fix: None };
    match memo {
        None => (assess(facts), false),
        Some(RepairMemo::Reboot | RepairMemo::Replug) if runs && on_winusb => (None, true),
        Some(RepairMemo::Reboot) => (Some(forced("error.adapter_reboot")), false),
        Some(RepairMemo::Replug) => (Some(forced("error.adapter_replug")), false),
        Some(RepairMemo::Failed) if runs => (None, true),
        Some(RepairMemo::Failed) => (assess(facts), false),
    }
}

/// Off Windows an adapter's ID names the USB port it is on: the settings
/// follow a chosen one to its new port. True: they changed.
fn follow_adapters(service: &Service) -> bool {
    use os_api::Adapters as _;
    let s = service.settings();
    let (present, _) = kikulink_core::adapter::scan(false, s.adapter_filter_on());
    let serials = crate::os::host().usb_serials();
    let mut saved = vec![s.adapter_id.as_str(), s.auracast_adapter_id.as_str(), s.auracast_assist_adapter_id.as_str()];
    saved.extend(s.adapter_labels.keys().map(String::as_str).filter(|k| k.contains('\\')));
    let moved = kikulink_core::adapter::follow_ports(service.config_dir(), &saved, &present, &serials);
    moved.iter().fold(false, |any, (from, to)| service.adapter_moved(from, to) || any)
}

/// The adapters, and whether one seems hung (AdapterState::hung). `busy`:
/// the adapters a stack has open (Service::adapters_in_use); None opens
/// no adapter to read its address (the read-only tests on a PC)
fn adapter_infos(config_dir: &Path, settings: &CoreSettings, busy: Option<&[String]>) -> (Vec<AdapterInfo>, bool) {
    use kikulink_core::adapter::{Known, Which};
    let radios = crate::system::bt_radios::radios();
    let (adapters, unreadable) = kikulink_core::adapter::scan(false, settings.adapter_filter_on());
    // What this PC's driver packages tell of each (once they are read)
    let packages: Vec<Option<ipc::AdapterDriverPackages>> =
        adapters.iter().map(|a| crate::driver::driver_packages(config_dir, &a.device)).collect();
    let shipped = kikulink_core::driver_packages::shipped_for(adapters.iter().map(|a| &a.device));
    // What keeps each adapter from working, before `radios` is taken apart
    let health: Vec<Option<ipc::AdapterHealth>> = adapters
        .iter()
        .zip(&packages)
        .map(|(a, p)| adapter_health(a, &radios, p.as_ref(), settings.own_driver(), shipped))
        .collect();
    // An adapter nothing has open tells its address itself (issue #786)
    if let Some(busy) = busy {
        kikulink_core::adapter::read_free_addresses(config_dir, &adapters, busy, settings.own_driver());
    }
    // Two of one model: the address an earlier version kept per VID:PID
    // is not known to be either's
    let alone = |a: &kikulink_core::adapter::Adapter| {
        adapters.iter().filter(|o| (o.device.vid, o.device.pid) == (a.device.vid, a.device.pid)).count() == 1
    };
    // What Windows' Bluetooth tells now is kept for when the adapter is on
    // WinUSB (issue #86)
    let before = Known::load(config_dir);
    let radios: Vec<Option<crate::system::bt_radios::WindowsRadio>> = adapters
        .iter()
        .map(|a| {
            let which = Which::of(&a.device);
            let radio = windows_radio(&radios, which.instance_id)?;
            if let Some(address) = &radio.address {
                kikulink_core::adapter::save_address(config_dir, which, address);
            }
            let address = radio.address.clone().or_else(|| before.of(which, alone(a)).address);
            kikulink_core::adapter::save_windows_radio(
                config_dir,
                which,
                address.as_deref(),
                &radio.name,
                radio.hci_version,
            );
            if let Some(c) = radio.manufacturer {
                kikulink_core::adapter::save_company(config_dir, which, address.as_deref(), c);
            }
            Some(radio)
        })
        .collect();
    let known = Known::load(config_dir);
    let list: Vec<AdapterInfo> = adapters
        .iter()
        .zip(radios)
        .zip(health)
        .zip(packages)
        .map(|(((a, radio), health), driver_packages)| {
            let (vid, pid) = (a.device.vid, a.device.pid);
            // What Windows' radio of this very device reads now, else what
            // it, a stack of KikuLink or the adapter itself told before
            // (kept for this USB device), else a Realtek adapter's USB
            // serial: an adapter neither ran yet (Windows uses one radio
            // only, the second one tells nothing) still shows it (issue #86)
            let address = radio
                .as_ref()
                .and_then(|r| r.address.clone())
                .or_else(|| known.of(Which::of(&a.device), alone(a)).address)
                .or_else(|| kikulink_core::adapter::serial_address(a.vendor, &a.device.instance_id));
            // This adapter's own values once its address is known, else its
            // model's (issue #786)
            let remembered = known.with_address(Which::of(&a.device), address);
            // A chip its USB ID does not tell, by the company ID its
            // controller reported (#616: Barrot dongles of other IDs)
            let company = radio.as_ref().and_then(|r| r.manufacturer).or(remembered.company);
            let vendor = chips::vendor_with_company(a.vendor, company);
            // One that is no USB device keeps the name it has in the system
            let display_name = if vendor == a.vendor || ipc::usb_id(vid, pid).is_none() {
                a.display_name.clone()
            } else {
                chips::display_name(vid, pid, a.realtek_pid, vendor)
            };
            let driver = match a.device.driver_kind {
                crate::system::driver::DriverKind::WinUsb => DriverKind::Winusb,
                crate::system::driver::DriverKind::OwnDriver => DriverKind::OwnDriver,
                crate::system::driver::DriverKind::Bluetooth => DriverKind::Bluetooth,
                crate::system::driver::DriverKind::Other => DriverKind::Other,
                crate::system::driver::DriverKind::None => DriverKind::None,
            };
            // The system's driver loads the firmware itself: none is missing
            let own_firmware = !matches!(a.way, Some(Way::System(_)));
            let (chip_pid, fw_stem) = adapter_chip(vendor, a.realtek_pid, settings);
            let files = chips::firmware_files(chip_pid, fw_stem).filter(|_| own_firmware);
            let mut check =
                chips::firmware_check(&paths::firmware_dir(config_dir), chip_pid, fw_stem).filter(|_| own_firmware);
            let mut file_names = files.clone().map(|(f, c)| vec![f, c]).unwrap_or_default();
            // Realtek's Windows driver's firmware comes first, with no config
            // file (issue #86): no download is asked for then. Custom
            // firmware: the folder's files as before.
            // Another chip of BTstack's table without its files in the folder:
            // the patch of its own driver package, found by its content
            let driver_path = files.as_ref().and_then(|(fw, _)| {
                kikulink_core::adapter::realtek_driver_firmware(fw).or_else(|| {
                    check
                        .as_ref()
                        .is_some_and(|c| !c.present && settings.realtek_package_patch(fw))
                        .then(|| bt_chips::realtek_btnic::own_package_firmware_if_ready(fw, vid, pid))
                        .flatten()
                })
            });
            let driver_fw = driver_path.as_ref().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            let from_driver = driver_fw.is_some() && !settings.realtek_custom_firmware;
            // Another vendor's loader: whether its firmware is there now
            // What to do while it is missing goes by the driver facts
            // (driver_packages): install the vendor's driver, or a version
            // of it that has the file
            let driver_installed = driver_packages.as_ref().map(|p| p.vendor_driver != ipc::VendorDriver::NotInstalled);
            let firmware_source = bt_chips::firmware_pick::preflight(
                vendor,
                vid,
                pid,
                &paths::firmware_dir(config_dir),
                realtek_usb_firmware(),
            )
            .filter(|_| own_firmware)
            .map(|p| firmware_source(&p, vendor, driver_installed));
            // The driver's firmware and its version (issue #86): Realtek's
            // and the other vendors' as found now, else as their loader
            // last read it
            let driver_firmware = match (&driver_fw, &driver_path) {
                (Some(name), Some(path)) if from_driver => Some(ipc::DriverFirmware {
                    files: vec![name.clone()],
                    version: bt_chips::driver_files::package_version(path),
                    package: bt_chips::driver_files::package_inf(path),
                }),
                _ if driver_fw.is_some() => None,
                _ => match &firmware_source {
                    Some(s) if s.available && !s.folder => Some(ipc::DriverFirmware {
                        files: s.files.clone(),
                        version: s.version.clone(),
                        package: s.package.clone(),
                    }),
                    Some(s) if s.available => None,
                    _ => remembered.driver_firmware,
                },
            };
            if let Some(name) = driver_fw.as_ref().filter(|_| from_driver) {
                check = Some(chips::FirmwareCheck { present: true, invalid_file: None });
                file_names = vec![name.clone()];
            }
            let paired = win_sys::bt_paired::devices_through(&a.device.instance_id);
            let windows_paired_audio = paired.iter().filter(|d| d.is_a2dp_sink()).count() as u32;
            let windows_paired_hid = paired.len() as u32 - windows_paired_audio;
            AdapterInfo {
                instance_id: a.device.instance_id.clone(),
                vid,
                pid,
                display_name,
                device_name: a.device.display_name().to_owned(),
                vendor: vendor.name().to_string(),
                driver,
                driver_service: a.device.driver.service.clone(),
                realtek_chip: a.realtek_pid.and_then(chips::realtek_chip_name).map(str::to_owned),
                firmware_present: check.as_ref().map(|c| c.present),
                firmware_download: files.as_ref().is_some_and(|(f, _)| kikulink_core::firmware::available(f)),
                firmware_files: file_names,
                firmware_from_driver: from_driver,
                firmware_driver: driver_fw.is_some(),
                firmware_invalid: check.and_then(|c| c.invalid_file),
                vendor_note: vendor_note(vendor, vid, pid).filter(|_| own_firmware),
                restart_needed: a.device.status.restart_pending()
                    || health.as_ref().is_some_and(|h| h.issue == ipc::AdapterIssue::RestartPending),
                le_audio: remembered.le_audio,
                address: remembered.address,
                // The running firmware's: on WinUSB KikuLink's own read
                // (issue #427: the firmware it loaded, not Windows' driver's)
                bt_version: kikulink_core::adapter::shown_hci_version(
                    driver.usable(),
                    radio.as_ref().and_then(|r| r.hci_version),
                    remembered.hci_version,
                    remembered.windows_hci_version,
                )
                .and_then(kikulink_core::adapter::bt_core_version)
                .map(str::to_owned),
                // An adapter already on WinUSB when KikuLink came to know
                // radios: the device's own product string, as Device
                // Manager shows it (the WinUSB INF only names it "WinUSB
                // Device", in Windows' language)
                windows_name: remembered.windows_name.or_else(|| {
                    a.device.bus_reported_name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned)
                }),
                driver_firmware,
                windows_paired_hid,
                windows_paired_audio,
                problem_code: a.device.status.problem,
                health,
                driver_packages,
                firmware_source,
                way: to_ipc_way(a.way.as_ref()),
                way_auto: to_ipc_way(a.auto_way.as_ref()),
                direct_possible: a.way.is_some() && adapter_way::direct_possible(a),
            }
        })
        .collect();
    let hung = unreadable > 0
        && kikulink_core::adapter::hung_adapter(
            unreadable,
            list.iter().any(|a| a.usable()),
            kikulink_core::adapter::used_before(config_dir),
        );
    (list, hung)
}

fn to_ipc_way(way: Option<&Way>) -> Option<ipc::AdapterWay> {
    match way? {
        Way::Direct => Some(ipc::AdapterWay::Direct),
        Way::System(_) => Some(ipc::AdapterWay::System),
        Way::Refused(_) => None,
    }
}

/// Whether `new` tells more of the adapters than `old` by what the driver
/// packages give: another adapter, a chip named by its package (vendor,
/// name, Realtek chip, note), the driver facts, the firmware's source
fn packages_changed_list(old: &[AdapterInfo], new: &[AdapterInfo]) -> bool {
    let facts = |a: &AdapterInfo| {
        (
            a.instance_id.to_ascii_lowercase(),
            a.vendor.clone(),
            a.display_name.clone(),
            a.realtek_chip.clone(),
            a.vendor_note.clone(),
            a.driver_packages.clone(),
            a.firmware_source.clone(),
        )
    };
    old.len() != new.len() || old.iter().zip(new).any(|(a, b)| facts(a) != facts(b))
}

// What a new adapter list tells about the firmware against the last one
#[derive(Debug, Default, PartialEq, Eq)]
struct FirmwareChange {
    /// An adapter's firmware was missing or invalid and is there now
    fixed: bool,
    /// Adapters (display name) with a file newly found invalid
    invalid: Vec<(String, String)>,
}

fn firmware_change(old: &[AdapterInfo], new: &[AdapterInfo]) -> FirmwareChange {
    let mut change = FirmwareChange::default();
    for a in new {
        let before = old.iter().find(|o| o.instance_id == a.instance_id);
        if a.firmware_present == Some(true) && before.is_some_and(|o| o.firmware_present == Some(false)) {
            change.fixed = true;
        }
        // Another vendor's firmware, there now (its driver installed, its
        // files put in the folder)
        let available = |o: &AdapterInfo| o.firmware_source.as_ref().map(|s| s.available || s.optional);
        if available(a) == Some(true) && before.is_some_and(|o| available(o) == Some(false)) {
            change.fixed = true;
        }
        if let Some(file) = &a.firmware_invalid
            && before.is_none_or(|o| o.firmware_invalid.as_ref() != Some(file))
        {
            change.invalid.push((a.display_name.clone(), file.clone()));
        }
    }
    change
}

/// What the Adapters screen and the reports take of a firmware check before
/// the start (bt_chips::firmware_pick::preflight)
fn firmware_source(
    p: &bt_chips::firmware_pick::Preflight,
    vendor: ChipVendor,
    driver_installed: Option<bool>,
) -> ipc::FirmwareSource {
    let mut s = ipc::FirmwareSource {
        available: p.available,
        folder: p.folder,
        system: p.system,
        files: p.files.clone(),
        package: p.package.clone(),
        version: p.version.clone(),
        rejected_in_folder: p.rejected.iter().filter(|r| r.folder).map(|r| r.file.clone()).collect(),
        optional: p.optional,
        summary: p.summary(),
        remedy: None,
    };
    let folder_family = vendor == ChipVendor::Intel;
    s.remedy = kikulink_core::preflight_remedy(vendor.name(), folder_family, &s, driver_installed)
        .map(|m| Msg { key: m.key.into(), args: m.args });
    s
}

/// The log line of v1 check_firmware_present for each file found invalid
fn warn_invalid_firmware(invalid: &[(String, String)]) {
    for (adapter, file) in invalid {
        tracing::warn!("{adapter}: {file} in the firmware folder is not a Realtek firmware file (a saved web page?)");
    }
}

/// The saved devices (classic, then LE Audio), then the scanned ones; with
/// the codecs each classic device offered. An entry is its address AND its
/// kind: a dual-mode device can be listed twice, classic and LE Audio.
fn saved_devices(
    config_dir: &Path,
    scanned: &[Device],
    codecs: &BTreeMap<String, kikulink_core::KnownCodecs>,
) -> Vec<Device> {
    let saved = devices::load(config_dir).into_iter().chain(devices::load_le(config_dir));
    let mut list: Vec<Device> = saved
        .map(|d| Device {
            address: d.address,
            name: d.name,
            saved: true,
            audio: true,
            rssi: None,
            codecs: Vec::new(),
            sbc: None,
            codec_caps: Vec::new(),
            le_presets: Vec::new(),
            le_mic_presets: Vec::new(),
            codecs_on_request: Vec::new(),
            codecs_assumed: Vec::new(),
            le_audio: d.le_audio,
            le_audio_set: false,
            hid_le: None,
            hearing_aid: false,
            set_addresses: Vec::new(),
        })
        .collect();
    // A saved hearing aid is known by its profile
    let aids: Vec<String> = kikulink_core::profiles::load(config_dir)
        .into_iter()
        .filter(|p| p.hearing_aid)
        .map(|p| p.device_address)
        .collect();
    for d in list.iter_mut().filter(|d| d.le_audio) {
        d.hearing_aid = aids.iter().any(|a| a.eq_ignore_ascii_case(&d.address));
    }
    // A Bluetooth LE keyboard or mouse is never an audio device (issue #413)
    for s in scanned.iter().filter(|s| s.hid_le.is_none()) {
        match list.iter_mut().find(|d| d.le_audio == s.le_audio && d.address.eq_ignore_ascii_case(&s.address)) {
            Some(d) => {
                d.rssi = s.rssi;
                d.hearing_aid |= s.hearing_aid;
                d.le_audio_set |= s.le_audio_set;
                if d.name.is_empty() {
                    d.name = s.name.clone();
                }
            }
            None => list.push(s.clone()),
        }
    }
    // The LC3 presets each LE Audio device allowed at its last stream
    let le_presets = devices::load_le_presets(config_dir);
    for d in list.iter_mut().filter(|d| d.le_audio) {
        if let Some(p) = le_presets.get(&d.address.to_uppercase()) {
            d.le_presets = p.sinks.clone();
            d.le_mic_presets = p.mics.clone();
        }
    }
    for d in list.iter_mut().filter(|d| !d.le_audio) {
        if let Some(c) = codecs.get(&d.address.to_uppercase()) {
            d.codecs = c.keys.clone();
            d.sbc = c.sbc.clone().map(to_ipc_sbc_caps);
            d.codec_caps = c
                .caps
                .iter()
                .map(|k| ipc::CodecDeviceCaps {
                    codec: k.codec.clone(),
                    sample_rates: k.sample_rates.clone(),
                    bit_depths: k.bit_depths.clone(),
                    max_bitrate: k.max_bitrate,
                    lhdcv5_low_latency: k.lhdcv5_low_latency,
                })
                .collect();
            // Not listed but streamed with (or marked by the user): offered.
            // A mark on a codec it lists now stays stored, not shown.
            d.codecs_assumed = c.assumed_unlisted();
            for k in &d.codecs_assumed {
                if !d.codecs.contains(k) {
                    d.codecs.push(k.clone());
                }
            }
            // By the vendor of its Device ID, never by its name
            if c.ldac_on_request() {
                d.codecs_on_request = vec!["ldac".to_string()];
            }
        }
    }
    let sets = le_sets::KnownSets::of(le_sets::load(config_dir));
    for d in list.iter_mut().filter(|d| d.le_audio) {
        let group = sets.group_of(&d.address).unwrap_or_default();
        d.set_addresses = group.iter().filter(|a| !a.eq_ignore_ascii_case(&d.address)).cloned().collect();
    }
    list
}

/// Saved LE Audio entries that are members of one coordinated set (two
/// earbuds saved as two devices) become one entry: the one with the user's
/// profiles or volume stays, else the one saved first, and the others'
/// profiles and volume move to it (kikulink_core::le_sets). Returns how
/// many entries went, the profiles when they changed (not saved yet), and
/// whether `settings` (the saved volumes, Connect automatically) changed.
fn merge_le_set_entries(
    dir: &Path,
    sets: &le_sets::KnownSets,
    settings: &mut CoreSettings,
) -> (usize, Option<Vec<CoreProfile>>, bool) {
    let saved_le = devices::load_le(dir);
    let mut list = profiles::load(dir);
    let merges = le_sets::merges(&saved_le, sets, |a| {
        list.iter().any(|p| p.le_audio && p.device_address.eq_ignore_ascii_case(a))
            || settings.saved_volumes.contains_key(&a.to_uppercase())
    });
    if merges.is_empty() {
        return (0, None, false);
    }
    for m in &merges {
        if let Err(e) = devices::remove_le(dir, &m.drop) {
            tracing::warn!("devices: merging a coordinated set's entries: {e}");
        }
        // Kept with the device from now on
        if let Some(group) = sets.group_of(&m.keep)
            && let Err(e) = le_sets::remember(dir, group, sets.groups())
        {
            tracing::warn!("devices: cannot keep the coordinated set: {e}");
        }
    }
    tracing::info!("devices: {} saved LE Audio entries merged into the entry of their coordinated set", merges.len());
    let profiles_moved = le_sets::move_profiles(&mut list, &merges, &saved_le);
    let volumes_moved = le_sets::move_volumes(&mut settings.saved_volumes, &merges);
    let auto_moved = le_sets::move_auto_connect(&mut settings.device_modes, &merges);
    (merges.len(), profiles_moved.then_some(list), volumes_moved || auto_moved)
}

/// A scan's entry as the UI lists it (not saved yet)
fn scanned_device(d: &ScannedDevice) -> Device {
    Device {
        address: d.address.clone(),
        name: d.name.clone(),
        saved: false,
        audio: d.audio,
        rssi: Some(d.rssi),
        codecs: Vec::new(),
        sbc: None,
        codec_caps: Vec::new(),
        le_presets: Vec::new(),
        le_mic_presets: Vec::new(),
        codecs_on_request: Vec::new(),
        codecs_assumed: Vec::new(),
        le_audio: d.le_audio,
        le_audio_set: d.le_audio_set,
        hid_le: d.hid_le,
        hearing_aid: d.hearing_aid,
        set_addresses: Vec::new(),
    }
}

/// A scan's entries as the UI gets them: the device list the audio screens
/// use, and apart from it the Bluetooth LE keyboards and mice for the HID
/// host (issue #413), so that those never reach a stream, a profile or the
/// saved devices
fn split_scan(found: &[ScannedDevice]) -> (Vec<Device>, Vec<Device>) {
    let (hid, audio): (Vec<&ScannedDevice>, Vec<&ScannedDevice>) = found.iter().partition(|d| d.hid_le.is_some());
    (audio.into_iter().map(scanned_device).collect(), hid.into_iter().map(scanned_device).collect())
}

/// The codec the UI shows for an LE Audio (experimental) stream
const LE_CODEC: &str = "LC3";

// The window names Game Mode's default flush timeout from the protocol's copy
const _: () = assert!(ipc::LE_GAME_FLUSH_TIMEOUT_DEFAULT == bt_api::tuning::GAME_FLUSH_TIMEOUT_DEFAULT);

/// The codec the UI shows for the core's LE Audio codec name: "LC3" for
/// "LC3 (LE Audio)", a vendor codec's own name ("Game Mode")
fn le_codec(core_name: &str) -> String {
    core_name.strip_suffix(" (LE Audio)").unwrap_or(LE_CODEC).to_owned()
}

/// The service's state message while a scan's LE Audio part runs
const LE_SCANNING_KEY: &str = "status.le_scanning";

/// StreamInfo.le of an LE Audio (experimental) stream
fn to_ipc_sbc_caps(c: kikulink_core::SbcDeviceCaps) -> ipc::SbcDeviceCaps {
    ipc::SbcDeviceCaps {
        sample_rates: c.sample_rates,
        channel_modes: c.channel_modes,
        blocks: c.blocks,
        subbands: c.subbands,
        allocations: c.allocations,
        min_bitpool: c.min_bitpool,
        max_bitpool: c.max_bitpool,
    }
}

/// The codec details as the IPC sends them (the same fields)
fn to_ipc_codec_details(d: kikulink_core::CodecDetails) -> ipc::CodecDetails {
    ipc::CodecDetails {
        mtu: d.mtu,
        rtp: d.rtp,
        media_header: d.media_header,
        frame_samples: d.frame_samples,
        frame_bytes: d.frame_bytes,
        frames_per_packet: d.frames_per_packet,
        sbc: d.sbc.map(|s| ipc::SbcDetails {
            channel_mode: s.channel_mode,
            blocks: s.blocks,
            subbands: s.subbands,
            allocation: s.allocation,
            bitpool: s.bitpool,
            config_bitpool: s.config_bitpool,
            device: s.device.map(to_ipc_sbc_caps),
            abr_bitpool: s.abr_bitpool,
        }),
        aac: d.aac.map(|a| ipc::AacDetails {
            object_type: a.object_type,
            bit_rate: a.bit_rate,
            device: a.device.map(|c| ipc::AacDeviceCaps {
                object_types: c.object_types,
                sample_rates: c.sample_rates,
                channels: c.channels,
                max_bitrate: c.max_bitrate,
                vbr: c.vbr,
            }),
        }),
        device: d.device.map(|c| ipc::CodecDeviceCaps {
            codec: c.codec,
            sample_rates: c.sample_rates,
            bit_depths: c.bit_depths,
            max_bitrate: c.max_bitrate,
            lhdcv5_low_latency: c.lhdcv5_low_latency,
        }),
        aptx_adaptive: d.aptx_adaptive.map(|a| ipc::AptxAdaptiveDetails { r2: a.r2, source_timed: a.source_timed }),
    }
}

/// The details of the LE Audio stream to a device that plays; error
/// stream.not_streaming without one
fn playing_le(stream: &mut StreamStatus) -> Result<&mut LeStreamInfo, ErrorInfo> {
    let playing = stream.state == StreamState::Streaming && stream.broadcast.is_none();
    let le = stream.info.as_mut().and_then(|i| i.le.as_mut());
    le.filter(|_| playing).ok_or_else(|| err("stream.not_streaming", "error.measure_not_streaming"))
}

fn to_ipc_le_stream(d: &LeStreamDetails) -> LeStreamInfo {
    LeStreamInfo {
        preset: d.preset.clone(),
        frame_us: d.frame_us,
        octets: d.octets,
        cis: d.cis,
        devices: d.devices,
        low_latency: d.low_latency,
        summary: d.summary.clone(),
        presentation_delay_us: d.presentation_delay_us,
        codec_delay_us: d.codec_delay_us,
        channel_shift_us: pipeline::le::channel_shift(),
        channel_balance_mdb: pipeline::le::channel_balance(),
        mono: pipeline::le::mono(),
        mic_preset: d.mic_preset.clone(),
        mic_frame_us: d.mic_frame_us,
        mic_octets: d.mic_octets,
        rate_hz: d.rate_hz,
        transport_ms: d.transport_ms,
        mic_rate_hz: d.mic_rate_hz,
    }
}

/// The built-in LC3 preset catalogue with full QoS, for the codec tester's
/// manual panel (its filters and preset picker). Built from the real engine
/// table, so it never drifts from what actually streams.
fn codec_preset_catalogue() -> Vec<ipc::CodecPresetQos> {
    le_audio::presets::PresetTable::new()
        .presets()
        .iter()
        .map(|p| ipc::CodecPresetQos {
            name: p.name.to_string(),
            rate_hz: p.sampling_hz,
            frame_us: p.frame_us,
            octets: p.octets,
            rtn: p.rtn,
            max_transport_latency_ms: p.max_transport_latency_ms,
            presentation_delay_us: p.presentation_delay_us,
        })
        .collect()
}

/// The LC3 encoder and the ISO commands take these values (LC3: 20-400
/// octets; HCI: RTN up to 30, max transport latency 5-4000 ms, 24-bit
/// presentation delay)
fn custom_qos_fits(q: &ipc::CustomLc3Qos) -> bool {
    matches!(q.rate_hz, 8000 | 16000 | 24000 | 32000 | 48000)
        && matches!(q.frame_us, 7500 | 10000)
        && (20..=400).contains(&q.octets)
        && q.rtn <= 30
        && (5..=4000).contains(&q.max_transport_latency_ms)
        && q.presentation_delay_us < 1 << 24
}

/// The stream info with what an ABR encoder runs at now (the encode
/// thread's [`LinkStats::live_codec`]): the bit rate, and SBC's bitpool,
/// frame length and frames per packet. None when nothing changed, or the
/// stream is not an A2DP one under ABR (the values may be a stream's that
/// ended).
pub fn live_info(info: &ipc::StreamInfo, live: media_queue::LiveCodec) -> Option<ipc::StreamInfo> {
    if !info.abr || info.le.is_some() {
        return None;
    }
    let mut next = info.clone();
    next.bitrate_kbps = live.bitrate_kbps;
    if let Some(d) = next.details.as_deref_mut() {
        if let Some(s) = d.sbc.as_mut().filter(|s| s.abr_bitpool.is_some() && live.bitpool > 0) {
            s.bitpool = live.bitpool.into();
        }
        if live.frame_bytes > 0 && d.frame_bytes.is_some() {
            let bytes = u32::from(live.frame_bytes);
            d.frame_bytes = Some(bytes);
            // As stream::codec_details: whole frames in the payload, SBC
            // counts them in 4 bits
            let n = d.mtu.saturating_sub(d.media_header) / bytes;
            d.frames_per_packet = Some(if d.media_header == 1 { n.min(15) } else { n });
        }
    }
    (next != *info).then_some(next)
}

/// The cumulative media counters, those when the current stream started,
/// and the number of streams started
pub fn link_totals(s: &LinkStats) -> (LinkTotals, LinkTotals, u32) {
    let r = Ordering::Relaxed;
    // stream_starts is written after the start_* values
    let starts = s.stream_starts.load(Ordering::Acquire);
    let start = LinkTotals {
        packets: s.start_packets.load(r),
        bytes: s.start_bytes.load(r),
        dropped: s.start_dropped.load(r),
        capture_frames: s.start_capture_frames.load(r),
        capture_dropped: s.start_capture_dropped.load(r),
        capture_discontinuities: s.start_capture_discontinuities.load(r),
        capture_lost: s.start_capture_lost.load(r),
    };
    let total = LinkTotals {
        packets: s.packets_sent.load(r),
        bytes: s.bytes_sent.load(r),
        dropped: s.dropped(),
        capture_frames: s.capture_frames.load(r),
        capture_dropped: s.capture_dropped_frames.load(r),
        capture_discontinuities: s.capture_discontinuities.load(r),
        capture_lost: s.capture_lost_frames.load(r),
    };
    (total, start, starts)
}

/// The remote device's chip of the A2DP link (None before its controller
/// answered)
pub fn remote_chip(d: &media_queue::LinkDetails) -> Option<ipc::RemoteChip> {
    if d.remote_version.is_none() && d.remote_features.is_none() && d.device_id.is_none() {
        return None;
    }
    let v = d.remote_version;
    Some(ipc::RemoteChip {
        company_id: v.map(|v| v.company_id),
        company: v.map(|v| {
            chips::company_name(v.company_id).map_or_else(|| format!("0x{:04X}", v.company_id), str::to_owned)
        }),
        version: v.and_then(|v| kikulink_core::adapter::bt_core_version(v.lmp_version)).map(str::to_owned),
        lmp_version: v.map(|v| v.lmp_version),
        lmp_subversion: v.map(|v| v.lmp_subversion),
        features: d.remote_features.map(|f| ipc::RemoteChipFeatures {
            edr_2m: f.edr_2m(),
            edr_3m: f.edr_3m(),
            three_slot: f.three_slot(),
            five_slot: f.five_slot(),
            edr_three_slot: f.edr_three_slot(),
            edr_five_slot: f.edr_five_slot(),
            largest_packet: media_queue::stats::best_packet(&f).to_owned(),
        }),
        device_id: d.device_id.map(kikulink_core::link::device_id_text),
    })
}

/// The A2DP link's state and readings (None without the link)
pub fn link_details(d: &media_queue::LinkDetails) -> Option<ipc::LinkDetails> {
    use kikulink_core::link::slots_ms;
    if d.central.is_none() && d.mode.is_none() {
        return None;
    }
    Some(ipc::LinkDetails {
        role: d.central.map(|c| if c { ipc::LinkRole::Central } else { ipc::LinkRole::Peripheral }),
        role_changes: d.role_changes,
        mode: d.mode.map(|m| match m {
            media_queue::LinkMode::Active => ipc::LinkMode::Active,
            media_queue::LinkMode::Hold => ipc::LinkMode::Hold,
            media_queue::LinkMode::Sniff => ipc::LinkMode::Sniff,
            media_queue::LinkMode::Park => ipc::LinkMode::Park,
        }),
        sniff_interval_ms: d.sniff_interval_slots.map(slots_ms),
        sniff_entries: d.sniff_entries,
        encryption_key_size: d.encryption_key_size,
        supervision_timeout_ms: d.supervision_timeout_slots.map(slots_ms),
        failed_contacts: d.failed_contacts,
        failed_contacts_stream: d.failed_contacts.map(|_| d.failed_contacts_stream),
        failed_contacts_per_second: d.failed_contacts_per_second,
        link_quality: d.link_quality,
    })
}

/// The core's receiver types to the protocol's (the same fields)
fn convert<T: serde::Serialize, U: serde::de::DeserializeOwned>(v: &T) -> Option<U> {
    serde_json::to_value(v).ok().and_then(|j| serde_json::from_value(j).ok())
}

fn to_ipc_source(s: &kikulink_core::SourceInfo) -> SourceInfo {
    SourceInfo {
        kind: s.kind.to_string(),
        name: s.name.clone(),
        waiting: s.waiting,
        unavailable: s.unavailable,
        pro_audio: s.pro_audio,
    }
}

/// How long a stop waits for the receivers to be told (one still looking
/// for its receiver goes on its own)
const ASSISTANT_STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
/// The same for assistants on their own adapter (assist_child): their
/// process takes the sources off, then ends (or is ended) and frees the
/// adapter before Bluetooth may go back to it
const ASSISTANT_CHILD_STOP_WAIT: std::time::Duration =
    kikulink_core::assist_child::EXIT_WAIT.saturating_add(std::time::Duration::from_secs(2));

/// The assistants' jobs of stream.start_broadcast's receivers, for the
/// layout `req` broadcasts; error stream.bad_receiver for a channel it has
/// not (or channels in two of its broadcasts), for an address that is none
/// and for a receiver listed twice (it can be told one source)
fn assistant_jobs(
    b: &BroadcastStream,
    req: &StreamRequest,
) -> Result<Vec<kikulink_core::auracast_assist::Job>, ErrorInfo> {
    let layout = req.le.as_ref().and_then(|l| l.broadcast.as_ref()).map(|b| b.layout).unwrap_or_default();
    let bad = |r: &ipc::BroadcastReceiver, why: &str| {
        bad_request("stream.bad_receiver", "stream.start_broadcast", format!("{}: {why}", r.address))
    };
    let mut jobs: Vec<kikulink_core::auracast_assist::Job> = Vec::with_capacity(b.receivers.len());
    for r in &b.receivers {
        if bt_api::parse_addr(r.address.trim()).is_none() {
            return Err(bad(r, "not an address"));
        }
        let job = kikulink_core::auracast_assist::job_for(layout, &r.address, &r.name, &r.channels, b.code.clone())
            .map_err(|why| bad(r, &why))?;
        let job = kikulink_core::auracast_assist::Job { leave: b.leave_receivers, ..job };
        if jobs.iter().any(|j| j.address == job.address) {
            return Err(bad(r, "listed twice"));
        }
        jobs.push(job);
    }
    Ok(jobs)
}

/// The rear channels (5.1 on two adapters) the front broadcast waits to be
/// confirmed before it starts: those marked to wait (`wait`,
/// settings.auracast_wait_channels) that have no assistant receiver chosen
/// for them (`b.receivers`) and belong to the rear half (group 0 of the
/// layout's BIS). Empty: nothing holds the front.
fn gate_wait_channels(b: &BroadcastStream, req: &StreamRequest, wait: &[String]) -> Vec<String> {
    if wait.is_empty() {
        return Vec::new();
    }
    let layout = req.le.as_ref().and_then(|l| l.broadcast.as_ref()).map(|b| b.layout).unwrap_or_default();
    let map = layout.bis_map();
    let assigned: Vec<&String> = b.receivers.iter().flat_map(|r| &r.channels).collect();
    wait.iter()
        .filter(|c| !assigned.iter().any(|a| a.eq_ignore_ascii_case(c)))
        .filter(|c| {
            kikulink_core::auracast_assist::channel_source(c)
                .is_some_and(|src| map.iter().any(|(g, _, s)| *g == 0 && *s == src))
        })
        .cloned()
        .collect()
}

/// A line of an Auracast assistant for the log: each receiver's address
/// (`receivers`, in their order) as its number ("#1"), and no other address
/// (the broadcast's own in a Broadcast Receive State)
fn assistant_log_line(line: &str, receivers: &[String]) -> String {
    let mut line = line.to_string();
    for (n, address) in receivers.iter().enumerate() {
        line = line.replace(address.as_str(), &format!("#{}", n + 1));
    }
    let b = line.as_bytes();
    let address_at = |i: usize| {
        b.get(i..i + 17).is_some_and(|a| {
            a.iter().enumerate().all(|(k, c)| if k % 3 == 2 { *c == b':' } else { c.is_ascii_hexdigit() })
        }) && (i == 0 || !b[i - 1].is_ascii_hexdigit())
            && b.get(i + 17).is_none_or(|c| !c.is_ascii_hexdigit())
    };
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while let Some(c) = line[i..].chars().next() {
        if address_at(i) {
            out.push_str("(address)");
            i += 17;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// How long auracast.receivers answers with the devices it read last: the
/// Auracast tab asks every second, and they come from two files
const RECEIVER_CANDIDATES_KEPT: std::time::Duration = std::time::Duration::from_secs(5);

/// A receiver's own volume (VCP Volume_Setting 0-255) in percent
fn volume_percent(setting: u8) -> u8 {
    ((u32::from(setting) * 100 + 127) / 255) as u8
}

/// A percent as a VCP Volume_Setting (0-255)
fn volume_setting(percent: u8) -> u8 {
    ((u32::from(percent.min(100)) * 255 + 50) / 100) as u8
}

/// auracast.receivers; `candidates` as read from the saved devices, each
/// with its own volume as `saved` keeps it (VCP Volume_Setting by address)
fn auracast_receivers(
    mut candidates: Vec<ipc::AuracastReceiverCandidate>,
    saved: &std::collections::BTreeMap<String, u8>,
) -> ipc::AuracastReceivers {
    use kikulink_core::auracast_assist as assist;
    for c in &mut candidates {
        c.volume = saved.get(&c.address.to_ascii_uppercase()).copied().map(volume_percent);
    }
    ipc::AuracastReceivers {
        candidates,
        live: assist::receivers()
            .into_iter()
            .map(|r| ipc::AuracastReceiverStatus {
                address: r.address,
                name: r.name,
                asked: r.asked,
                channels: r.channels,
                volume: r.volume.map(volume_percent),
                phase: r.phase.as_str().to_string(),
                bis: r.bis,
                detail: r.detail,
                battery: r.battery,
                set_of: r.set_of,
                muted: r.muted,
            })
            .collect(),
        // The rear channels (5.1 on two adapters) still to be confirmed by
        // hand before the front starts
        waiting: kikulink_core::surround_rear::gate_pending(),
    }
}

/// A profile's Windows Volume Sync: the setting for every device alone
/// (issue #86), on the captured device (Auto). A profile's own "off" from
/// before that setting, or a device it followed (once set in developer
/// mode), stays in the file but no longer counts: no screen shows or
/// resets it.
fn effective_volume_sync(global: bool, _profile: VolumeSync) -> VolumeSync {
    if global { VolumeSync::Auto } else { VolumeSync::Off }
}

/// HKCU Run value of v2: the resident core, which opens the UI unless
/// started with --background (start_minimized: only the tray at logon).
/// Written by the session host: the agent's user's HKCU when the agent
/// does the session's work.
///
/// Service mode: nothing is written. The service starts with Windows and
/// its agent shows the tray; the Run value keeps pointing at the user's
/// per-user core, which exits at once while the service is installed
/// (resident::EXIT_SERVICE_HOSTS) and works again once it is removed.
/// This program (the service folder's core) must never be written there.
fn apply_autostart(enabled: bool, minimized: bool) -> Result<(), String> {
    use crate::system::autostart::{VALUE_NAME, command_line};
    if kikulink_core::paths::service_mode() {
        tracing::info!("start with Windows: left as it is in service mode");
        return Ok(());
    }
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        session_host::autostart::set(VALUE_NAME, &command_line(&exe, autostart_args(minimized)))
    } else {
        session_host::autostart::remove(VALUE_NAME).map(|_| ())
    }
}

/// What the start does with the Run value
#[derive(Debug, PartialEq, Eq)]
enum AutostartFix {
    Keep,
    /// Points it at this core (start_with_windows on)
    Write,
    /// Removes it (start_with_windows off)
    Remove,
}

use kikulink_core::compat::OLD_CORE_EXE;

/// The Run value's program is named `name` (any folder, any case)
fn runs(command: Option<&str>, name: &str) -> bool {
    command
        .and_then(crate::system::autostart::program_of)
        .and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case(name)))
        .unwrap_or(false)
}

/// What the start does with the Run values: ours ([`VALUE_NAME`]) and the
/// one of v1 and 2.0.x ([`OLD_VALUE_NAME`])
///
/// [`VALUE_NAME`]: crate::system::autostart::VALUE_NAME
/// [`OLD_VALUE_NAME`]: crate::system::autostart::OLD_VALUE_NAME
#[derive(Debug, PartialEq, Eq)]
struct AutostartPlan {
    ours: AutostartFix,
    /// Delete the old value (it named a core, or v1, and is taken over)
    remove_old: bool,
}

/// The Run values at start. `old`, under v1's and 2.0.x's value name, is
/// taken over when it names a core (2.0.x's a2dpwb-core.exe or a
/// kikulink-core.exe, any folder) or v1 (A2DPWB.exe), and `replaces_v1`
/// (not a development instance): ours is written when on (unless it names
/// another copy of the core that exists), and the old one is deleted. An
/// old value naming any other program is left alone. Ours: see
/// [`autostart_fix`].
fn autostart_plan(
    ours: Option<&str>,
    old: Option<&str>,
    enabled: bool,
    replaces_v1: bool,
    exists: impl Fn(&std::path::Path) -> bool,
) -> AutostartPlan {
    let fix = autostart_fix(ours, enabled, replaces_v1, &exists);
    let takes_old =
        replaces_v1 && [kikulink_core::compat::V1_EXE, OLD_CORE_EXE, "kikulink-core.exe"].iter().any(|n| runs(old, n));
    if !takes_old {
        return AutostartPlan { ours: fix, remove_old: false };
    }
    if !enabled {
        return AutostartPlan { ours: fix, remove_old: true };
    }
    // On: ours names this core afterwards, or another copy that exists
    let ours_is_core = runs(ours, "kikulink-core.exe");
    match fix {
        AutostartFix::Keep if ours_is_core => AutostartPlan { ours: AutostartFix::Keep, remove_old: true },
        // Another program under our name: neither is ours to change
        AutostartFix::Keep if ours.is_some_and(|c| !c.trim().is_empty()) => {
            AutostartPlan { ours: AutostartFix::Keep, remove_old: false }
        }
        _ => AutostartPlan { ours: AutostartFix::Write, remove_old: true },
    }
}

/// Our Run value at start, from `current` and start_with_windows
/// (`enabled`). One naming v1 (its A2DPWB.exe; v2 registers only the core)
/// is taken over as by an update when `replaces_v1`: pointed at this core,
/// or removed when the setting is off, so that v1 does not start at logon.
/// Otherwise it is written only when on and missing, empty, or naming a
/// kikulink-core.exe that does not `exist` any more. Any other program is
/// not ours to replace.
fn autostart_fix(
    current: Option<&str>,
    enabled: bool,
    replaces_v1: bool,
    exists: impl Fn(&std::path::Path) -> bool,
) -> AutostartFix {
    let program = current.and_then(crate::system::autostart::program_of);
    let named = |name: &str| program.as_ref().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case(name));
    if replaces_v1 && named(kikulink_core::compat::V1_EXE) {
        return if enabled { AutostartFix::Write } else { AutostartFix::Remove };
    }
    if !enabled {
        return AutostartFix::Keep;
    }
    match &program {
        None => AutostartFix::Write,
        Some(p) if named("kikulink-core.exe") && !exists(p) => AutostartFix::Write,
        Some(_) => AutostartFix::Keep,
    }
}

/// A Linux desktop may have no tray when the user signs in: the core started
/// this way opens the window then
#[cfg(target_os = "linux")]
const MINIMIZED: &str = crate::start::TRAY;
#[cfg(not(target_os = "linux"))]
const MINIMIZED: &str = "--background";

fn autostart_args(minimized: bool) -> &'static str {
    if minimized { MINIMIZED } else { "" }
}

/// The Run value needs writing for this settings change
fn autostart_changed(before: &CoreSettings, after: &CoreSettings) -> bool {
    before.start_with_windows != after.start_with_windows
        || (after.start_with_windows && before.start_minimized != after.start_minimized)
}

/// The chip or firmware setting, or the adapter to use, changed: the stack
/// must start anew
fn chip_changed(before: &CoreSettings, after: &CoreSettings) -> bool {
    before.bt_chip_pid != after.bt_chip_pid
        || before.bt_chip_fw_stem != after.bt_chip_fw_stem
        || before.realtek_custom_firmware != after.realtek_custom_firmware
        || !before.adapter_id.eq_ignore_ascii_case(&after.adapter_id)
        || before.adapter_way != after.adapter_way
}

/// The codec and what it runs with: "LDAC 990 kbps | 96 kHz | 24-bit | ABR"
/// (AAC's variable bit rate is VBR, as the UI calls it)
fn tray_codec_line(codec: &str, kbps: u32, sample_rate: u32, bits: u32, abr: bool) -> String {
    format!("{codec} {}", codec_params(codec, kbps, sample_rate, bits, abr))
}

/// The codec's values without its name: "990 kbps | 96 kHz | 24-bit | ABR"
fn codec_params(codec: &str, kbps: u32, sample_rate: u32, bits: u32, abr: bool) -> String {
    let mut line = format!("{kbps} kbps | {} kHz", sample_rate as f64 / 1000.0);
    if bits > 0 {
        line.push_str(&format!(" | {bits}-bit"));
    }
    if abr {
        line.push_str(if codec == "AAC" { " | VBR" } else { " | ABR" });
    }
    line
}

/// The balloon of a new connection (issue #86): "WH-1000XM4 connected",
/// then, as the connection info card shows them, the battery when it is
/// known already, the codec, its values on a line of their own
/// ([`codec_params`]), and the codec asked for when another one is used
/// (the UI's note beside the codec). None without the stream info: the
/// codec's values are the negotiated ones, known once it is set up.
fn connected_balloon(lang: &str, device: Option<&str>, stream: &StreamStatus) -> Option<BalloonRequest> {
    let i = stream.info.as_ref()?;
    let tr = |key: &str, default: &str| kikulink_core::messages::translate(lang, key, default);
    let printf = kikulink_core::messages::format_printf;
    let title = match device.filter(|d| !d.is_empty()) {
        Some(d) => printf(&tr("notify.connected", "%s connected"), &[d.to_string()]),
        None => tr("status.connected", "Connected"),
    };
    let mut lines = Vec::new();
    if let Some(b) = stream.battery {
        lines.push(printf(&tr("ui.home.battery", "Battery %d%%"), &[b.to_string()]));
    }
    lines.push(i.codec.clone());
    lines.push(codec_params(&i.codec, i.bitrate_kbps, i.sample_rate, i.bits, i.abr));
    if let Some(req) = &i.requested_codec {
        let (key, default) = if stream.message.key == "status.connected_fallback_developer" {
            ("ui.codec.fallback_developer", "(%s needs developer mode)")
        } else if i.requested_in_use {
            ("ui.codec.fallback_in_use", "(%s is in use)")
        } else {
            ("ui.codec.fallback_unsupported", "(%s is unsupported)")
        };
        lines.push(printf(&tr(key, default), std::slice::from_ref(req)));
    }
    Some(BalloonRequest { title, text: lines.join("\n"), url: None, level: BalloonLevel::Info })
}

/// The balloon of a newer release; a click opens its page. Without a file for
/// this system it says what Settings says: which version, and to build it.
fn update_balloon(lang: &str, u: &ipc::UpdateInfo, current: &str) -> BalloonRequest {
    let tr = |key: &str, default: &str| kikulink_core::messages::translate(lang, key, default);
    let printf = kikulink_core::messages::format_printf;
    let text = if u.has_build {
        let template = tr("update.balloon", "KikuLink %s is available. Click here to open the download page.");
        printf(&template, std::slice::from_ref(&u.version))
    } else {
        let version = tr("ui.settings.update_available", "Version %s is available (current: %s).");
        let version = printf(&version, &[u.version.clone(), current.to_string()]);
        format!("{version}\n{}", tr("ui.update.from_source", "To update, build the new version from source."))
    };
    BalloonRequest {
        title: tr("update.available_title", "Update Available"),
        text,
        url: Some(u.url.clone()),
        level: BalloonLevel::Info,
    }
}

/// The battery level the tray icon shows as a number: while streaming, with
/// Developer > Features > Battery level on the tray icon, and of itself once
/// the level is at the critical one (the tooltip's battery line does not
/// depend on it)
fn tray_battery(battery: Option<u8>, streaming: bool, settings: &ipc::Settings) -> Option<u8> {
    let critical =
        settings.battery_critical_percent > 0 && battery.is_some_and(|b| b < settings.battery_critical_percent);
    battery.filter(|_| streaming && ((settings.developer_mode && settings.dev_features.tray_battery) || critical))
}

/// The tray icon's tooltip while streaming: "KikuLink - Streaming (WH-1000XM4)"
/// and one line each for the codec and the battery
fn tray_tooltip(base: &str, device: Option<&str>, lines: &[String]) -> String {
    let mut t = match device.filter(|d| !d.is_empty()) {
        Some(d) => format!("{base} ({d})"),
        None => base.to_string(),
    };
    for l in lines {
        t.push('\n');
        t.push_str(l);
    }
    t
}

/// A codec's name as the UI shows it, by its key ("opus05": "Opus
/// (PipeWire)")
fn codec_label(lang: &str, key: &str) -> String {
    let label = match key {
        "ldac" => "codec.ldac",
        "aptx" => "codec.aptx",
        "aptxhd" => "codec.aptx_hd",
        "aptxll" => "codec.aptx_ll",
        "aptxad" => "codec.aptx_adaptive",
        "aac" => "codec.aac",
        "sbc" => "codec.sbc",
        "sbcxq" => "codec.sbc_xq",
        "faststream" => "codec.faststream",
        "lhdcv5" => "codec.lhdc_v5",
        "opus" => "codec.opus",
        "opus05" => "codec.opus05",
        "ssc" => "codec.ssc",
        _ => return key.to_string(),
    };
    kikulink_core::messages::translate(lang, label, key)
}

/// The few words that say why the stream stopped over its codec: "LDAC is
/// unsupported" (the status line on Home, the flyout and the tray)
fn codec_stop_text(lang: &str, stop: &ipc::CodecStop) -> String {
    let (key, default) = match stop.kind {
        ipc::CodecStopKind::Unsupported => ("status.codec_stop_unsupported", "%s is unsupported"),
        ipc::CodecStopKind::SettingsUnsupported => {
            ("status.codec_stop_settings_unsupported", "%s settings are unsupported")
        }
        ipc::CodecStopKind::InUse => ("status.codec_stop_in_use", "%s is in use"),
        ipc::CodecStopKind::Refused => ("status.codec_stop_refused", "%s was refused"),
    };
    let template = kikulink_core::messages::translate(lang, key, default);
    kikulink_core::messages::format_printf(&template, &[codec_label(lang, &stop.codec)])
}

/// The headset microphone's line in the tray tooltip: "Voice: mSBC"
/// (StreamStatus.voice codec key)
fn voice_line(lang: &str, codec: &str) -> String {
    let tr = |key: &str, default: &str| kikulink_core::messages::translate(lang, key, default);
    let name = match codec {
        "cvsd" => tr("codec.cvsd", "CVSD"),
        "msbc" => tr("codec.msbc", "mSBC"),
        "lc3_swb" => tr("codec.lc3_swb", "LC3"),
        "lc3" => "LC3".to_string(),
        // a vendor codec over LE Audio (Game Mode's microphone)
        "le" => tr("codec.le_game", "Game Mode"),
        other => other.to_string(),
    };
    kikulink_core::messages::format_printf(&tr("status.voice_codec", "Voice: %s"), &[name])
}

/// A tray menu item: the device, its LE Audio entry tagged as in the
/// flyout ("WF-1000XM5 (LE Audio)")
/// The profiles the tray offers, one per device as the window lists it
/// (issue #86): with LE Audio on, a device with an LE Audio profile by that
/// one alone; off, no LE Audio profile
fn tray_profiles(profiles: &[Profile], le_on: bool) -> Vec<&Profile> {
    profiles
        .iter()
        .filter(|p| {
            if !le_on {
                return !p.le_audio;
            }
            p.le_audio
                || !profiles.iter().any(|o| o.le_audio && o.device_address.eq_ignore_ascii_case(&p.device_address))
        })
        .collect()
}

/// The tray menu's profiles, in its order (the setting device_order)
fn tray_order(s: &Snapshot) -> Vec<&Profile> {
    let mut shown = tray_profiles(&s.profiles, true);
    if s.settings.device_order != "added" {
        tray_by_name(&mut shown, &s.devices);
    }
    shown
}

/// The shortcut key "connect": the device last used (the active profile),
/// else the tray menu's first
fn device_to_connect(s: &Snapshot) -> Option<String> {
    let active = s.active_profile.as_ref().filter(|n| s.profiles.iter().any(|p| p.name == **n));
    active.cloned().or_else(|| tray_order(s).first().map(|p| p.name.clone()))
}

/// The shortcut key "next device": the tray menu's device after the one
/// connected (or else last used), round. None: no other device.
fn next_device(s: &Snapshot) -> Option<String> {
    let list = tray_order(s);
    let connected = !matches!(s.stream.state, StreamState::Idle | StreamState::Error);
    let now = if connected { s.stream.profile.as_ref() } else { s.active_profile.as_ref() };
    // By the device: its LE Audio and classic profiles are one menu item
    let address = now.and_then(|n| s.profiles.iter().find(|p| p.name == *n)).map(|p| &p.device_address);
    let at = address.and_then(|a| list.iter().position(|p| p.device_address.eq_ignore_ascii_case(a)));
    let next = match at {
        Some(i) => list.get((i + 1) % list.len()),
        None => list.first(),
    }?;
    // The one device there is, connected already: nothing to do
    (!(connected && at.is_some() && list.len() == 1)).then(|| next.name.clone())
}

/// The tray's profiles by their devices' names, as the window lists the
/// devices (the setting device_order): case ignored, the address after
/// the same name
fn tray_by_name(shown: &mut [&Profile], devices: &[Device]) {
    shown.sort_by_cached_key(|p| (device_name(devices, p).to_lowercase(), p.device_address.to_uppercase()));
}

fn tray_label(device: &str, le_audio: bool, le_tag: &str) -> String {
    if le_audio { format!("{device} ({le_tag})") } else { device.to_string() }
}

/// A saved profile is the one streaming or connecting (under its name before
/// the save): it is started again with the new settings
/// The profile that connects after LE Audio was turned on or off while
/// `in_use` streamed (issue #86): the same device's LE Audio profile when it
/// is on, its classic one when it is off; `in_use` when the device has no
/// such profile (one that cannot stream says why)
fn le_switched_profile(list: &[CoreProfile], in_use: &CoreProfile, le_on: bool) -> String {
    if in_use.le_audio == le_on {
        return in_use.name.clone();
    }
    list.iter()
        .find(|p| p.le_audio == le_on && p.device_address.eq_ignore_ascii_case(&in_use.device_address))
        .map_or_else(|| in_use.name.clone(), |p| p.name.clone())
}

/// The LE Audio side's profile of a device made from its classic profile
/// `classic` (its capture and device settings), named "<device> LE Audio"
fn le_side_profile(list: &[CoreProfile], classic: &CoreProfile) -> CoreProfile {
    let device = if classic.device_name.is_empty() { &classic.device_address } else { &classic.device_name };
    let base = format!("{device} LE Audio");
    let mut name = base.clone();
    let mut n = 2;
    while list.iter().any(|p| p.name == name) {
        name = format!("{base} ({n})");
        n += 1;
    }
    CoreProfile { name, le_audio: true, ..classic.clone() }
}

fn restart_after_save(stream: &StreamStatus, saved: &str) -> bool {
    matches!(stream.state, StreamState::Connecting | StreamState::Streaming | StreamState::Reconnecting)
        && stream.profile.as_deref() == Some(saved)
}

/// A stream plays or is about to
fn playing(stream: &StreamStatus) -> bool {
    !matches!(stream.state, StreamState::Idle | StreamState::Error)
}

/// The stream of profile `name` is connecting (or connecting again)
fn connecting(stream: &StreamStatus, name: &str) -> bool {
    matches!(stream.state, StreamState::Connecting | StreamState::Reconnecting)
        && stream.profile.as_deref() == Some(name)
}

/// The profile a tool's profile.set_* is for: `name`, or (None) the one
/// streaming, else the active one. Error profile.not_found.
fn tool_profile<'a>(s: &'a Snapshot, name: Option<&str>) -> Result<&'a Profile, ErrorInfo> {
    let name = match name {
        Some(n) => Some(n),
        None => {
            s.stream.profile.as_deref().filter(|n| restart_after_save(&s.stream, n)).or(s.active_profile.as_deref())
        }
    };
    name.and_then(|n| s.profiles.iter().find(|p| p.name == n))
        .ok_or_else(|| err("profile.not_found", "ipc.error.profile_not_found"))
}

/// The headset mode the window's mode buttons show for `p`: Off while muted,
/// and On outside developer mode as Auto
fn headset_shown(p: &Profile, developer: bool) -> HeadsetMic {
    match HeadsetMic::parse(&p.headset_mic) {
        _ if p.mic_muted => HeadsetMic::Off,
        HeadsetMic::On if !developer => HeadsetMic::Auto,
        m => m,
    }
}

/// The mode button after the one that shows for `p`: Off, Auto and, in
/// developer mode, On
fn next_headset_mode(p: &Profile, developer: bool) -> ipc::HeadsetMicMode {
    match headset_shown(p, developer) {
        HeadsetMic::Off => ipc::HeadsetMicMode::Auto,
        HeadsetMic::Auto if developer => ipc::HeadsetMicMode::On,
        _ => ipc::HeadsetMicMode::Off,
    }
}

/// profile.set_headset_mic: `p` with the headset mode `mode` as the window's
/// mode buttons set it (the window's ui/input_source.rs): Off mutes a profile whose mode is
/// Auto or On, the others set the mode and unmute. None: the mode shown is
/// `mode` already (Off while muted; On outside developer mode shows as Auto).
fn tool_headset_mic(p: &Profile, mode: ipc::HeadsetMicMode, developer: bool) -> Result<Option<Profile>, ErrorInfo> {
    let shown = headset_shown(p, developer);
    let wanted = HeadsetMic::parse(mode.as_str());
    if wanted == shown {
        return Ok(None);
    }
    if wanted == HeadsetMic::On && !developer {
        return Err(err("developer.off", "ipc.error.developer_only"));
    }
    if wanted == HeadsetMic::Off {
        return Ok(Some(Profile { mic_muted: true, ..p.clone() }));
    }
    if p.mic_device_id.is_empty() {
        return Err(err("profile.no_mic_output", "ipc.error.no_mic_output"));
    }
    Ok(Some(Profile { headset_mic: wanted.as_str().into(), mic_muted: false, ..p.clone() }))
}

/// profile.set_mic_muted: `p` muted or not (Home's microphone button); None:
/// it is already
fn tool_mic_muted(p: &Profile, muted: bool) -> Result<Option<Profile>, ErrorInfo> {
    if p.mic_muted == muted {
        Ok(None)
    } else if p.mic_device_id.is_empty() {
        Err(err("profile.no_mic_output", "ipc.error.no_mic_output"))
    } else {
        Ok(Some(Profile { mic_muted: muted, ..p.clone() }))
    }
}

/// The points the window's playback EQ starts with (ui-model's eq.rs
/// DEFAULT_POINTS): flat, so turning it on changes nothing yet
const FLAT_EQ_HZ: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

/// profile.set_media_eq: `p` with its playback EQ on or off, the points
/// kept; turned on without points, the window's flat ones. None: it is
/// already.
fn tool_media_eq(p: &Profile, enabled: bool) -> Option<Profile> {
    if p.media_eq.enabled == enabled {
        return None;
    }
    let mut eq = p.media_eq.clone();
    eq.enabled = enabled;
    if enabled && eq.bands.is_empty() {
        eq.bands = FLAT_EQ_HZ
            .iter()
            .map(|&frequency| ipc::EqPoint { frequency, gain: 0.0, q: 1.41, band_type: ipc::EqBandType::Peaking })
            .collect();
    }
    Some(Profile { media_eq: eq, ..p.clone() })
}

/// profile.set_channel_balance: updates `p.channel_balance` clamped cleanly.
fn tool_channel_balance(p: &Profile, balance: ipc::ChannelBalance) -> Option<Profile> {
    let clamped =
        ipc::ChannelBalance { balance: balance.balance.clamp(-100, 100), mono: balance.mono, swap_lr: balance.swap_lr };
    if p.channel_balance == clamped { None } else { Some(Profile { channel_balance: clamped, ..p.clone() }) }
}

/// profile.set_volume_ramp: updates `p.volume_ramp` clamped cleanly.
fn tool_volume_ramp(p: &Profile, ramp: ipc::VolumeRamp) -> Option<Profile> {
    let clamped = ipc::VolumeRamp {
        enabled: ramp.enabled,
        idle_seconds: ramp.idle_seconds.clamp(5, 3600),
        ramp_ms: ramp.ramp_ms.clamp(500, 30000),
        start_percent: ramp.start_percent.min(90),
        arm_on_connect: ramp.arm_on_connect,
    };
    if p.volume_ramp == clamped { None } else { Some(Profile { volume_ramp: clamped, ..p.clone() }) }
}

/// stream.volume_step: the volume `delta` away from the one the headphones
/// last reported, within 0..127. Errors stream.bad_volume_step (beyond
/// ±[`ipc::MAX_VOLUME_STEP`]), stream.volume_unknown (not streaming, or no
/// volume reported yet).
fn volume_step(stream: &StreamStatus, delta: i16) -> Result<u8, ErrorInfo> {
    if !(-ipc::MAX_VOLUME_STEP..=ipc::MAX_VOLUME_STEP).contains(&delta) {
        return Err(bad_request("stream.bad_volume_step", "stream.volume_step", format!("delta {delta}")));
    }
    let Some(volume) = stream.volume.filter(|_| stream.state == StreamState::Streaming) else {
        return Err(err("stream.volume_unknown", "ipc.error.volume_unknown"));
    };
    Ok((i16::from(volume) + delta).clamp(0, 127) as u8)
}

/// The last stream of profile `name` stopped with an error its codec caused
/// (refused, unsupported, in use; issue #86)
fn stopped_by_codec(stream: &StreamStatus, name: &str) -> bool {
    stream.state == StreamState::Error && stream.codec_stop.is_some() && stream.profile.as_deref() == Some(name)
}

/// A save of profile `saved` (its name before the save) whose last stream
/// its codec stopped: another codec, or other settings of it, connect the
/// device again (issue #86; the user did not disconnect it)
fn reconnect_after_codec_stop(
    stream: &StreamStatus,
    saved: &str,
    before: Option<&CoreProfile>,
    new: &CoreProfile,
) -> bool {
    let setup = |p: &CoreProfile| {
        (
            p.codec.clone(),
            p.codec_forced,
            p.unlisted_options,
            p.quality.clone(),
            p.abr,
            p.sample_rate,
            p.bit_depth,
            [p.sbc_bitpool, p.sbcxq_bitpool, p.sbc_min_bitpool, p.sbcxq_min_bitpool, p.sbc_blocks, p.sbc_subbands],
            (p.sbc_allocation.clone(), p.sbc_channel_mode.clone()),
        )
    };
    stopped_by_codec(stream, saved) && before.is_some_and(|b| setup(b) != setup(new))
}

/// The save changed only the source of an A2DP profile streaming: the stream
/// takes it in place ([`Service::change_source`]). What is still connecting
/// starts again, as a restart already on its way shows as connecting too.
fn source_changes_in_place(stream: &StreamStatus, before: Option<&CoreProfile>, saved: &CoreProfile) -> bool {
    stream.state == StreamState::Streaming && !saved.le_audio && before.is_some_and(|b| b.only_source_differs(saved))
}

/// The save changed only the LC3 choice (LC3 or LC3 LL, the LC3 cards'
/// presets) of an LE Audio profile streaming: the stream sets it up on the
/// links it has ([`Service::change_le_codec`]; issue #86: every change
/// connected again)
fn le_codec_changes_in_place(stream: &StreamStatus, before: Option<&CoreProfile>, saved: &CoreProfile) -> bool {
    stream.state == StreamState::Streaming && before.is_some_and(|b| b.only_le_codec_differs(saved))
}

/// The save named the codec an Auto profile streams with, as a codec card's
/// "..." dialog does on its first change, its name following the codec, the
/// rest as before but "Show only options it supports" (issue #86: the first
/// turn of that switch connected again, the later ones did not). The stream
/// is already that codec with these values: it goes on.
fn codec_named_in_place(stream: &StreamStatus, before: Option<&CoreProfile>, saved: &CoreProfile) -> bool {
    let Some(b) = before else { return false };
    let Some(info) = stream.info.as_ref() else { return false };
    if stream.state != StreamState::Streaming
        || saved.le_audio
        || b.codec != "auto"
        || info.requested_codec.is_some()
        || codec::CodecKind::from_key(&saved.codec).map(|k| k.name()) != Some(info.codec.as_str())
    {
        return false;
    }
    let as_before = CoreProfile {
        name: b.name.clone(),
        codec: b.codec.clone(),
        codec_forced: b.codec_forced,
        unlisted_options: b.unlisted_options,
        ..saved.clone()
    };
    as_before == *b
}

/// A new profile on Auto or On without a microphone output gets VB-CABLE's,
/// else the Hi-Fi Cable's (issue #86), unless its capture source is that
/// cable (the microphone would loop into the stream). An LE Audio one
/// stays closed (Off) with it: LE Audio takes Auto as On
/// ([`profiles::fill_mic_outputs`]). Windows' list can still be missing the
/// cables then: [`CoreState::watch_cables`] gives them later. On Linux it is
/// KikuLink's own microphone, which needs no cable.
fn default_mic_output(p: &mut CoreProfile, stream: &StreamStatus, list: &[CoreProfile]) {
    if !p.mic_device_id.is_empty() || HeadsetMic::parse(&p.headset_mic) == HeadsetMic::Off {
        return;
    }
    if let Some(MicTarget::Device { id, name }) = kikulink_core::own_microphone() {
        (p.mic_device_id, p.mic_device_name) = (id, name);
        return;
    }
    let devices = session_host::devices::render_devices().unwrap_or_default();
    let default_output = default_output_for_cables(&devices, stream, list);
    if profiles::fill_mic_outputs(std::slice::from_mut(p), &cables(&devices), default_output) > 0 {
        tracing::info!("profile \"{}\": microphone output {} by default", p.name, p.mic_device_name);
    }
}

/// A Windows device as audio.devices and audio.input_devices give it, with
/// its mix format
fn audio_device(d: audio_capture::DeviceInfo) -> AudioDevice {
    let mix = session_host::devices::mix_format(Some(&d.id));
    AudioDevice {
        mix_rate: mix.map(|m| m.rate),
        mix_channels: mix.map(|m| m.channels),
        mix_bits: mix.map(|m| m.bits),
        id: d.id,
        name: d.name,
        short_name: d.short_name,
        adapter_name: d.adapter_name,
        is_default: d.is_default,
        is_virtual: d.is_virtual,
        is_display: d.is_display,
        capture_name: d.capture_name,
        capture_rate: d.capture_rate,
        capture_is_default: d.capture_is_default,
    }
}

/// The microphone KikuLink adds to the system, as audio.own_microphone
/// gives it: applications record from it by the same name
fn own_microphone() -> Option<AudioDevice> {
    let Some(MicTarget::Device { id, name }) = kikulink_core::own_microphone() else { return None };
    let input = session_host::default_device::default_capture_device(audio_capture::EndpointRole::Console);
    Some(AudioDevice {
        capture_name: Some(name.clone()),
        capture_is_default: input.as_ref() == Some(&id),
        id,
        name,
        short_name: None,
        adapter_name: None,
        is_default: false,
        is_virtual: true,
        is_display: false,
        mix_rate: None,
        mix_channels: None,
        mix_bits: None,
        capture_rate: None,
    })
}

/// Windows' outputs (or its recording devices) with their stable IDs, for
/// [`profiles::follow_devices`]
fn outputs_with_stable_ids(
    devices: &[audio_capture::DeviceInfo],
    stable: &[session_host::devices::StableId],
) -> Vec<profiles::Output> {
    let stable_id = |id: &str| stable.iter().find(|s| s.id == id).map(|s| s.stable_id.clone());
    devices
        .iter()
        .map(|d| profiles::Output { id: d.id.clone(), name: d.name.clone(), stable_id: stable_id(&d.id) })
        .collect()
}

/// The device a source names, as [`Last::device`] gives a broadcast's
fn source_device(source: &SourceRequest) -> Option<(SourceSide, &str)> {
    match source {
        SourceRequest::OutputDevice { id, .. } => Some((SourceSide::Output, id)),
        SourceRequest::InputDevice { id, .. } => Some((SourceSide::Input, id)),
        _ => None,
    }
}

/// The output a source captures, by its ID (none for System Loopback, which
/// follows Windows' default one)
fn output_of(source: &SourceRequest) -> Option<&str> {
    match source {
        SourceRequest::OutputDevice { id, .. } | SourceRequest::VirtualDevice { id, .. } => Some(id),
        _ => None,
    }
}

/// Windows' outputs now, with their stable IDs
fn read_outputs() -> Result<OutputsRead, audio_capture::CaptureError> {
    Ok((session_host::devices::render_devices()?, session_host::devices::render_stable_ids()))
}

/// What [`read_outputs`] read
type OutputsRead = (Vec<audio_capture::DeviceInfo>, Vec<session_host::devices::StableId>);

/// Windows' recording devices now, with their stable IDs; none when they
/// could not be read
fn inputs_now() -> Vec<profiles::Output> {
    let devices = session_host::devices::capture_devices().unwrap_or_default();
    outputs_with_stable_ids(&devices, &session_host::devices::capture_stable_ids())
}

/// VB-CABLE and the Hi-Fi Cable among Windows' outputs
fn cables(devices: &[audio_capture::DeviceInfo]) -> profiles::Cables {
    let cable = |d: &audio_capture::DeviceInfo| profiles::Cable { id: d.id.clone(), name: d.name.clone() };
    profiles::Cables { vb: default_cable(devices).map(cable), hifi: hifi_cable(devices).map(cable) }
}

/// The real output the sound is captured from beside the one cable, which
/// is the microphone's (issue #86): a monitor's or TV's audio (nothing
/// plays aloud beside the headphones on most; of several, the one that is
/// Windows' default output), else Windows' default output, else the first,
/// virtual devices aside. As the UI's realOutput.
fn real_output(devices: &[audio_capture::DeviceInfo]) -> Option<&audio_capture::DeviceInfo> {
    let real = || devices.iter().filter(|d| !d.is_virtual);
    real()
        .find(|d| d.is_display && d.is_default)
        .or_else(|| real().find(|d| d.is_display))
        .or_else(|| real().find(|d| d.is_default))
        .or_else(|| real().next())
}

/// The sound card [`profiles::Bare`] plays the microphone into: an output
/// that is neither a display's nor virtual, Windows' default output before
/// the first
fn sound_card(devices: &[audio_capture::DeviceInfo]) -> Option<&audio_capture::DeviceInfo> {
    let cards = || devices.iter().filter(|d| !d.is_virtual && !d.is_display);
    cards().find(|d| d.is_default).or_else(|| cards().next())
}

/// Windows' default output as the cables' rules take it for System
/// Loopback: none while it is the Output Source the stream made the default
/// for its own device (issue #86: one device's Output Source took cables
/// from another device's lists; the default goes back when that stream
/// ends)
fn default_output_for_cables<'a>(
    devices: &'a [audio_capture::DeviceInfo],
    stream: &StreamStatus,
    list: &[CoreProfile],
) -> &'a str {
    let default = devices.iter().find(|d| d.is_default).map_or("", |d| d.id.as_str());
    let switched = matches!(stream.state, StreamState::Connecting | StreamState::Streaming | StreamState::Reconnecting)
        && stream.profile.as_ref().and_then(|n| list.iter().find(|p| &p.name == n)).is_some_and(|p| {
            matches!(p.capture_mode.as_str(), "virtual" | "output")
                && !default.is_empty()
                && p.audio_device_id == default
        });
    if switched { "" } else { default }
}

/// VB-CABLE's playback side ("CABLE Input"): the 2-channel one, never the
/// 16-channel one (as the UI's setupAudio; issue #86: Windows lists the
/// 16-channel one first for a moment, and the microphone stayed on it)
fn default_cable(devices: &[audio_capture::DeviceInfo]) -> Option<&audio_capture::DeviceInfo> {
    devices.iter().find(|d| profiles::is_vb_cable(&d.name, d.is_virtual) && !d.name.to_lowercase().contains("16ch"))
}

/// Windows' default input for the stream and the profiles: the
/// microphone output's recording side while a device whose profile asks for
/// it (headset mode Auto or On, muted or not, an output chosen) is
/// connected; kept while it connects (again), released once disconnected.
/// Respects `profile.mic_default_input` for all users.
fn default_input_want(stream: &StreamStatus, profiles: &[Profile], _developer_mode: bool) -> InputWant {
    match stream.state {
        StreamState::Connecting | StreamState::Reconnecting => InputWant::Keep,
        StreamState::Idle | StreamState::Error => InputWant::Release,
        StreamState::Streaming => stream
            .profile
            .as_ref()
            .and_then(|name| profiles.iter().find(|p| &p.name == name))
            .filter(|p| p.mic_default_input && !p.mic_device_id.is_empty() && HeadsetMic::parse(&p.headset_mic).is_on())
            .map_or(InputWant::Release, |p| InputWant::Switch(p.mic_device_id.clone())),
    }
}

/// Windows' endpoints; none in tests, which must not touch the PC's
/// default input
fn new_default_input() -> DefaultInput {
    if cfg!(test) { DefaultInput::new(Arc::new(NoInputs), std::time::Duration::ZERO) } else { DefaultInput::windows() }
}

/// No capture endpoints (tests)
struct NoInputs;

impl kikulink_core::default_input::InputEndpoints for NoInputs {
    fn default_input(&self, _: kikulink_core::default_input::Role) -> Option<String> {
        None
    }
    fn capture_side(&self, _: &str) -> Option<String> {
        None
    }
    fn set_default_input(&self, _: &str, _: kikulink_core::default_input::Role) -> bool {
        false
    }
}

/// The headset mode in force for a profile: its mode with an output
/// chosen; Off otherwise (or while muted). On (the microphone kept open)
/// counts only in developer mode (`developer`, Settings::debug_mode; issue
/// #86): elsewhere it works as Auto, and the saved value stays, so turning
/// developer mode on brings it back. LE Audio takes Auto as On anyway.
fn headset_mic_in_force(p: &CoreProfile, developer: bool) -> HeadsetMic {
    match p.headset_mic_mode() {
        _ if p.mic_device_id.is_empty() => HeadsetMic::Off,
        HeadsetMic::On if !developer => HeadsetMic::Auto,
        mode => mode,
    }
}

/// Headset mode in force into a profile's request, for classic and LE Audio
/// devices alike (not a broadcast; LE Audio takes Auto as On)
fn set_headset_mic(req: &mut StreamRequest, mode: HeadsetMic, mic_device_id: &str, mic_auto_ignore: Vec<String>) {
    req.headset_mic = mode;
    req.mic_output = mode.is_on().then(|| mic_device_id.to_string());
    req.mic_auto_ignore = mic_auto_ignore.clone();
    if let Some(le) = req.le.as_mut().filter(|le| le.broadcast.is_none()) {
        le.headset_mic = mode;
        le.mic_output = req.mic_output.clone();
        le.mic_auto_ignore = mic_auto_ignore;
    }
}

/// The microphone's codec chosen into a profile's request, with Auto-select
/// (`auto_select`) off: the best call codec (classic; LE Audio's microphone
/// goes by its card and LC3 manual's preset). Auto-select on: Auto, the
/// choice stays saved.
fn set_mic_codec(req: &mut StreamRequest, p: &CoreProfile, auto_select: bool) {
    req.voice_codec = p.voice_codec_in_force(auto_select);
}

/// What a save that changed only the headset mode, the microphone output or
/// the microphone's codec of the profile in use does to its stream
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadsetChange {
    /// Nothing the stream uses: the microphone output changed while
    /// headset mode is off
    Unused,
    /// A classic stream switches its voice link on or off itself
    InPlace,
    /// An LE Audio stream sets up its streams again (or a classic one still
    /// connecting starts again)
    Restart,
}

/// Why the headset microphone did not open (the UI's MIC_NOTES): the stream
/// plays on with it as its message
fn is_mic_note(key: &str) -> bool {
    matches!(
        key,
        "error.headset_mic_loop"
            | "status.headset_mic_failed"
            | "status.headset_mic_adapter_failed"
            | adapter_way::MIC_NEEDS_DIRECT
            | "status.headset_mic_output_failed"
    )
}

/// Whether the microphone's codec chosen on a profile matters to its stream:
/// headset mode in force and a call codec chosen (classic). Auto-select
/// turned on or off then changes what it uses.
fn mic_choice_matters(p: &CoreProfile) -> bool {
    p.headset_mic_mode().is_on() && !p.mic_device_id.is_empty() && !p.le_audio && !p.voice_codec.is_empty()
}

/// The save changed only `headset_mic` / `mic_device_*` / the microphone's
/// codec (None: something else changed as well, or nothing)
fn headset_change(stream: &StreamStatus, before: Option<&CoreProfile>, saved: &CoreProfile) -> Option<HeadsetChange> {
    let before = before.filter(|b| b.only_headset_mic_differs(saved))?;
    Some(if !before.headset_mic_mode().is_on() && !saved.headset_mic_mode().is_on() {
        HeadsetChange::Unused
    } else if stream.state == StreamState::Streaming && !saved.le_audio {
        HeadsetChange::InPlace
    } else {
        HeadsetChange::Restart
    })
}

/// The save changed only the bitpools of an A2DP SBC / SBC XQ profile
/// streaming: the encoder takes them in place ([`Service::change_bitpools`]),
/// as long as they stay within the range the link was set up with. Its lowest
/// is the profile's minimum at the time; a lower one needs a new setup.
fn bitpools_change_in_place(stream: &StreamStatus, before: Option<&CoreProfile>, saved: &CoreProfile) -> bool {
    if stream.state != StreamState::Streaming
        || saved.le_audio
        || !before.is_some_and(|b| b.only_bitpools_differ(saved))
    {
        return false;
    }
    let Some(info) = stream.info.as_ref() else { return false };
    let Some(sbc) = info.details.as_ref().and_then(|d| d.sbc.as_ref()) else { return false };
    let Some((lowest, highest)) = sbc.config_bitpool else { return false };
    let (max, min) = if info.codec == codec::CodecKind::SbcXq.name() {
        (saved.sbcxq_bitpool, saved.sbcxq_min_bitpool)
    } else {
        (saved.sbc_bitpool, saved.sbc_min_bitpool)
    };
    // Auto's minimum is the device's
    let floor = if min != 0 { u32::from(min) } else { sbc.device.as_ref().map_or(2, |d| d.min_bitpool) };
    // A bitpool above 53 and the configuration's maximum (issue #839:
    // settings not held to the device's list) needs a new configuration;
    // below that the device's range caps it as before
    floor >= lowest && (max == 0 || (u32::from(max) >= lowest && u32::from(max) <= highest.max(53)))
}

/// Whether turning Auto-select (for every device) on or off may change the
/// codec of the profile in use: it chose one, or its own codec order (a
/// profile left on "auto" in the default order streams as Auto either
/// way). Not LE Audio (LC3).
fn restart_for_auto(stream: &StreamStatus, p: &CoreProfile) -> bool {
    restart_after_save(stream, &p.name) && !p.le_audio && p.codec != "auto"
}

/// A profile streams (or connects) with a codec of developer mode
/// ([`codec::CodecKind::developer_only`]): it starts again when developer
/// mode is turned off (issue #86)
fn streams_developer_codec(stream: &StreamStatus) -> bool {
    let developer = |name: &str| codec::CodecKind::ALL.into_iter().any(|k| k.developer_only() && k.name() == name);
    stream.profile.as_deref().is_some_and(|p| restart_after_save(stream, p))
        && stream.info.as_ref().is_some_and(|i| developer(&i.codec))
}

/// A profile streams (or connects) over classic with a setup of developer
/// mode: a packet size limit of its own (`default_limit`: the one without),
/// or SBC / SBC XQ in another frame setup than the fixed one. It starts
/// again without them when developer mode is turned off
/// (CoreSettings::media_payload_limit, CoreSettings::sbc_frame)
fn streams_developer_setup(stream: &StreamStatus, p: &CoreProfile, default_limit: u16) -> bool {
    let limit = media_queue::media::clamp_media_payload_limit(p.max_media_payload.unwrap_or(default_limit) as u32);
    let frame = stream.info.as_ref().is_some_and(|i| {
        let xq = i.codec == codec::CodecKind::SbcXq.name();
        let mode = match (i.channels, xq) {
            (1, _) => "mono",
            (_, true) => "dual_channel",
            (_, false) => "joint_stereo",
        };
        (xq || i.codec == codec::CodecKind::Sbc.name())
            && i.details.as_ref().and_then(|d| d.sbc.as_ref()).is_some_and(|s| {
                s.blocks != 16 || s.subbands != 8 || s.allocation != "loudness" || s.channel_mode != mode
            })
    });
    restart_after_save(stream, &p.name) && !p.le_audio && (limit != default_limit || frame)
}

/// Auto-select just turned `auto_now`: whether the profile streaming would
/// stream the same anyway (issue #86: no reconnect then). The codec streaming
/// is the one the other side takes among those the device offered (`known`),
/// with the same settings: Auto's defaults, or each codec's own under
/// Auto-select in developer mode (`own_settings`). Unsure (no codec list, not
/// streaming yet): not the same.
fn same_after_auto_toggle(
    stream: &StreamStatus,
    p: &CoreProfile,
    auto_now: bool,
    known: Option<&kikulink_core::stream::KnownCodecs>,
    own_settings: bool,
) -> bool {
    let (Some(info), Some(known)) = (stream.info.as_ref(), known) else {
        return false;
    };
    if stream.state != StreamState::Streaming {
        return false;
    }
    let offered = |k: &codec::CodecKind| known.keys.iter().any(|key| key == k.key());
    let pick = |order: codec::AutoOrder| order.codecs().iter().copied().find(offered);
    let Some(running) = codec::CodecKind::ALL.into_iter().find(|k| k.name() == info.codec) else {
        return false;
    };
    // The profile's own: its codec when offered, else Auto in its order
    let chosen = codec::CodecKind::from_key(&p.codec).filter(offered).or_else(|| pick(p.order()));
    let auto = pick(p.order());
    let next = if auto_now { auto } else { chosen };
    // The settings each side streams that codec with
    let auto_values = own_settings
        .then(|| p.all_codec_values().into_iter().find(|(k, _)| Some(*k) == next).map(|(_, v)| v))
        .flatten()
        .unwrap_or_default();
    next == Some(running) && auto_values == p.codec_values()
}

/// Whether a new codec order of the device (its cards dragged, issue #86
/// round 8) may change the codec of the profile in use (`p` as it streams):
/// it is Auto (`auto_select`: Auto-select is on) or fell back (the fallback
/// takes the first codec in the order). Not LE Audio.
fn restart_for_order(stream: &StreamStatus, p: &CoreProfile, auto_select: bool) -> bool {
    let fell_back = stream.info.as_ref().is_some_and(|i| i.requested_codec.is_some());
    restart_after_save(stream, &p.name) && !p.le_audio && (auto_select || p.codec == "auto" || fell_back)
}

/// What the tray shows of the state
fn tray_view(s: &Snapshot) -> TrayView {
    let lang = s.settings.language.clone();
    let streaming = s.stream.state == StreamState::Streaming;
    let base = if streaming {
        kikulink_core::messages::translate(&lang, "tray.tooltip_streaming", "KikuLink - Connected")
    } else {
        kikulink_core::messages::translate(&lang, "tray.tooltip_idle", "KikuLink - Idle")
    };
    // The streamed profile's device (v1)
    let device = streamed_device(s);
    let tooltip = if let Some(stop) = s.stream.codec_stop.as_ref().filter(|_| s.stream.state == StreamState::Error) {
        // What stopped it, in a few words (issue #86)
        tray_tooltip(&base, device, &[codec_stop_text(&lang, stop)])
    } else if streaming {
        let mut lines = Vec::new();
        if let Some(i) = &s.stream.info {
            lines.push(tray_codec_line(&i.codec, i.bitrate_kbps, i.sample_rate, i.bits, i.abr));
        }
        if let Some(v) = &s.stream.voice {
            lines.push(voice_line(&lang, &v.codec));
        }
        // Not a broadcast's: it has none (a receiver's own classic link,
        // HomeBuddy's HFP, reported one beside it)
        if let Some(b) = s.stream.battery.filter(|_| !kikulink_core::broadcast_volume::live()) {
            let template = kikulink_core::messages::translate(&lang, "ui.home.battery", "Battery %d%%");
            lines.push(kikulink_core::messages::format_printf(&template, &[b.to_string()]));
            if let Some(m) = s.stream.battery_minutes_left {
                let template =
                    kikulink_core::messages::translate(&lang, "notify.battery_time_left", "About %d min left");
                lines.push(kikulink_core::messages::format_printf(&template, &[m.to_string()]));
            }
        }
        tray_tooltip(&base, device, &lines)
    } else {
        base
    };
    let le = kikulink_core::messages::translate(&lang, "device.tag_le_audio", "LE Audio");
    let shown = tray_order(s);
    let labels = shown.iter().map(|p| tray_label(device_name(&s.devices, p), p.le_audio, &le)).collect();
    let buds = s.stream.buds.as_ref().filter(|_| streaming);
    TrayView {
        streaming,
        tooltip,
        profiles: shown.iter().map(|p| p.name.clone()).collect(),
        labels,
        active_profile: s.active_profile.clone(),
        language: lang,
        noise_modes: buds.map(|b| b.noise_modes.clone()).unwrap_or_default(),
        noise: buds.and_then(|b| b.noise),
        battery: tray_battery(
            s.stream.battery.filter(|_| !kikulink_core::broadcast_volume::live()),
            streaming,
            &s.settings,
        ),
        headset: tray_headset(s),
        volume: s.stream.volume.filter(|_| streaming),
        // Not over LE Audio, and a broadcast has no A2DP stream
        resync: streaming && s.stream.broadcast.is_none() && s.stream.info.as_ref().is_some_and(|i| i.le.is_none()),
        // Only Windows has a driver to change
        adapter: if cfg!(windows) { adapter_switch::offered(&s.adapter, &s.settings.adapter_id) } else { None },
        adapter_busy: false,
        eq: tray_eq(s),
        mute_output: volume_mixer_on(&s.settings).then_some(s.settings.mute_output),
    }
}

/// The volume mixer, whose switch the output mute is: only Windows has it.
/// Elsewhere what a settings file copied from there says is left alone.
fn volume_mixer_on(s: &Settings) -> bool {
    cfg!(windows) && s.developer_mode && s.volume_mixer
}

/// The profile of the device in use
fn profile_in_use(s: &Snapshot) -> Option<&Profile> {
    let name = s.stream.profile.as_ref().filter(|_| s.stream.state != StreamState::Idle)?;
    s.profiles.iter().find(|p| p.name == *name)
}

/// Whether the equalizers of the device in use play, as Home's EQ button
/// says; None while it has none set (the window's editor sets one up)
fn tray_eq(s: &Snapshot) -> Option<bool> {
    let p = profile_in_use(s)?;
    let set = p.media_eq.enabled || p.call_media_eq.values().any(|e| e.enabled);
    let off = s.settings.device_modes.get(&p.device_address.trim().to_uppercase()).is_some_and(|m| m.eq_off);
    set.then_some(!off)
}

/// The headset mode of the device in use and whether On is offered, where
/// the mode buttons can change it: it has a microphone output
fn tray_headset(s: &Snapshot) -> Option<(ipc::HeadsetMicMode, bool)> {
    let p = profile_in_use(s).filter(|p| !p.mic_device_id.is_empty())?;
    let developer = s.settings.developer_mode;
    let mode = match headset_shown(p, developer) {
        HeadsetMic::Off => ipc::HeadsetMicMode::Off,
        HeadsetMic::Auto => ipc::HeadsetMicMode::Auto,
        HeadsetMic::On => ipc::HeadsetMicMode::On,
    };
    Some((mode, developer))
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl CoreState {
    pub fn new(
        service: Arc<Service>,
        tray: Box<dyn Fn(TrayView) + Send + Sync>,
        quit: Box<dyn Fn() + Send + Sync>,
        balloon: Box<dyn Fn(BalloonRequest) + Send + Sync>,
    ) -> Arc<CoreState> {
        let dir = service.config_dir().to_path_buf();
        kikulink_core::measure::load(&dir);
        // The headset microphone that Measurements turned on before the
        // core ended without Exit: the profile's own settings back before
        // anything connects
        measure_mic::put_back_saved(&dir);
        let mut settings = service.settings();
        // Two earbuds of one set saved as two devices (a set learned in an
        // earlier session, or kept with their bonds): one entry
        let (_, merged_profiles, volumes) = merge_le_set_entries(&dir, &service.known_le_sets(), &mut settings);
        if let Some(list) = merged_profiles
            && let Err(e) = profiles::save(&dir, &list)
        {
            tracing::warn!("devices: saving the profiles of merged entries: {e}");
        }
        if volumes {
            let _ = settings.save(&dir);
            service.set_settings(settings.clone());
        }
        let mut priority = PriorityBoost::default();
        apply_saved_priority(&mut priority, &mut settings, &service);
        // The broadcast's level and follow as last set
        if let Some(level) = settings.other.get(AURACAST_VOLUME).and_then(Value::as_u64) {
            kikulink_core::broadcast_volume::set_level(level.min(127) as u8);
        }
        if let Some(follow) = settings.other.get(AURACAST_FOLLOW).and_then(Value::as_bool) {
            kikulink_core::broadcast_volume::set_follow(follow);
        }
        let legacy = settings.legacy_max_media_payload();
        let profiles: Vec<Profile> = profiles::load(&dir).iter().map(|p| to_ipc_profile(p, legacy)).collect();
        let active = Some(settings.last_profile.clone()).filter(|n| profiles.iter().any(|p| &p.name == n));
        if !cfg!(windows) && follow_adapters(&service) {
            settings = service.settings();
        }
        let (adapters, hung) = adapter_infos(&dir, &settings, Some(&service.adapters_in_use()));
        warn_invalid_firmware(&firmware_change(&[], &adapters).invalid);
        let service_mode = paths::service_mode();
        let snapshot = Snapshot {
            adapter: AdapterState {
                status: AdapterStatus::Stopped,
                le_audio: le_audio_now(service.le_audio_supported(), &adapters),
                other_radio: other_radio(&adapters),
                near_receiver: near_receiver(&adapters),
                adapters,
                error: None,
                rom_firmware: false,
                hung,
                loader: None,
                driver_stage: None,
                active: None,
                active_instance: None,
                shared_radio: None,
                recorded_drivers: crate::driver::recorded_count(&dir),
                way_forced: adapter_way::forced().map(|w| w.key().to_owned()),
            },
            devices: saved_devices(&dir, &[], &service.device_codecs()),
            scanning: false,
            le_scanning: false,
            stream: StreamStatus { message: Msg::new("status.ready"), ..Default::default() },
            profiles,
            active_profile: active,
            settings: to_ipc_settings(&settings),
            update: UpdateState { current_version: env!("CARGO_PKG_VERSION").into(), ..Default::default() },
            // Service mode: a protected folder the user cannot open, so
            // none is named (files come through crate::handover)
            config_dir: if service_mode { String::new() } else { dir.display().to_string() },
            // Where main.rs has the log files written
            log_dir: if service_mode { String::new() } else { paths::log_dir(&dir).display().to_string() },
            service_mode,
            hotkeys_failed: Vec::new(),
            desktop_keys: None,
            tray: false,
            tray_menu: None,
            codec_catalogue: kikulink_core::codec_catalogue::catalogue(),
            sink: None,
            le_sink: None,
            outputs: Vec::new(),
            outputs_channel: String::new(),
            pc_link: service.pc_link_status(),
            gaia: None,
            rate_test: service.rate_test_status(),
            capture: None,
            // Set by logging::init, first thing in main
            clock_ms: crate::logging::hub().clock(),
            // Set by the resident core's watch (resident.rs)
            v1_running: false,
            verbose: crate::logging::verbose(),
            crashes: crate::crashes::unseen(&dir, &settings),
            data_set_aside: kikulink_core::service_data::set_aside(&dir),
            works_report: None,
            audio_endpoints: 0,
            hid_devices: to_ipc_hid_devices(service.hid_devices()),
            hid_candidates: Vec::new(),
            hid_passkey: to_ipc_hid_passkey(service.hid_passkey()),
            hid_checks: to_ipc_hid_checks(&service),
            hid_rolled_back: to_ipc_hid_rolled_back(&service),
            hid_health: to_ipc_hid_health(&service),
            wireless_audit: None,
            secondary_streams: Vec::new(),
            hci_pipe: service.hci_pipe_name(),
            active_app_rule: None,
            vendors: kikulink_core::vendor::VENDORS
                .iter()
                .map(|v| ipc::VendorInfo {
                    id: v.id.into(),
                    name: v.name.into(),
                    options: v.options.iter().map(|o| o.to_string()).collect(),
                })
                .collect(),
        };
        let (events, _) = broadcast::channel(256);
        let state = Arc::new(CoreState {
            priority: Mutex::new(priority),
            snapshot: Mutex::new((0, snapshot)),
            profiles_io: Mutex::new(()),
            events,
            bye: AtomicBool::new(false),
            service,
            link_subscribers: AtomicUsize::new(0),
            receiver_subscribers: AtomicUsize::new(0),
            receiver: ReceiverClient::new(),
            started: Instant::now(),
            rates: Mutex::new(None),
            tester_mic_out: Mutex::new(None),
            starting_profile: Mutex::new(None),
            starting_broadcast: Mutex::new(None),
            last_broadcast: Mutex::new(None),
            device_look: SettingsTx::default(),
            measure_back: Mutex::new(None),
            measure_recorder: Mutex::new(None),
            measure_second: Mutex::new(None),
            classic: crate::classic::Classic::default(),
            classic_measure: Mutex::new(None),
            classic_calib: Mutex::new((0, None)),
            classic_source: Mutex::new(None),
            classic_vol: Mutex::new(ClassicVolumes::default()),
            recent_link: Mutex::new(std::collections::VecDeque::new()),
            play_record: Mutex::new(PlayRecord::load(&dir)),
            receiver_candidates: Mutex::new(None),
            assistants: Mutex::new(None),
            mic_note_over: Mutex::new(None),
            battery: Mutex::new(BatteryAlerts::default()),
            critical_timer: AtomicU64::new(0),
            battery_time: Mutex::new(Instant::now()),
            #[cfg(test)]
            alerts: Alerts::direct(balloon),
            #[cfg(not(test))]
            alerts: Alerts::new(balloon, crate::alerts::SPACING),
            signal_warned: AtomicBool::new(false),
            connect_announce: AtomicBool::new(false),
            battery_deadline: Mutex::new(None),
            quiet_connect: AtomicBool::new(false),
            fallback: Mutex::new(Fallback::default()),
            restarting: AtomicBool::new(false),
            default_input: new_default_input(),
            unseen_connect: AtomicBool::new(false),
            adapter_switching: AtomicBool::new(false),
            cables_came: Mutex::new(None),
            workers: Arc::new(crate::worker::WorkerManager::default()),
            afh_bench: Arc::new(crate::verify::AfhBenchmark::default()),
            automation: Mutex::new(AutomationState::default()),
            processes: crate::processes::ProcessTracker::default(),
            baseline_default_output: Mutex::new(None),
            restart_handler: Mutex::new(None),
            manual_disconnect: Mutex::new(None),
            idle_wake: (Mutex::default(), Condvar::new()),
            adapter_watch: Mutex::new(None),
            tray,
            quit,
            crash_told: Mutex::new(None),
            compat_cache_lock: Arc::new(Mutex::new(())),
        });
        state.update_tray();
        // A read of the driver packages that ends later (the first after
        // Windows started takes a while) can name unlisted adapters' chips:
        // the list anew then, through the state's own events
        let weak = Arc::downgrade(&state);
        bt_chips::driver_package::on_read(move || {
            if let Some(state) = weak.upgrade() {
                state.driver_packages_read();
            }
        });
        // ... also one that ended before the listener was there
        if bt_chips::driver_package::this_pc_if_ready().is_some() {
            state.driver_packages_read();
        }
        state
    }

    /// The driver packages were read (bt_chips::driver_package::on_read):
    /// the adapters anew when that changed what the list tells (a chip
    /// named by its package, the driver facts, the firmware's source).
    /// Compared without opening an adapter; published as any refresh.
    fn driver_packages_read(&self) {
        let (_, s) = self.snapshot();
        let (list, _) = adapter_infos(&self.config_dir(), &self.service.settings(), None);
        if packages_changed_list(&s.adapter.adapters, &list) {
            tracing::info!("driver packages read: the adapter list tells more now");
            self.refresh_adapters();
        }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.service.config_dir().to_path_buf()
    }

    /// The last broadcast started (read from its files the first time),
    /// changed by `f`; saved again when it changed (its Broadcast_Code
    /// encrypted, in a file of its own)
    fn remember_broadcast(&self, f: impl FnOnce(&mut Option<Last>)) {
        let config = self.config_dir();
        let mut slot = self.last_broadcast.lock().unwrap_or_else(|e| e.into_inner());
        let last = slot.get_or_insert_with(|| auracast_last::load(&config));
        let before = last.clone();
        f(last);
        if *last != before
            && let Some(m) = last.as_ref()
            && let Err(e) = auracast_last::save(&config, m)
        {
            tracing::warn!("Auracast: last broadcast not saved ({e})");
        }
    }

    /// The last broadcast's source followed to its device's new ID
    /// ([`Last::follow`]), and the broadcast that plays it with it.
    /// `inputs`: the recording devices, read only for a source among them.
    fn follow_broadcast(&self, outputs: &[profiles::Output], inputs: impl FnOnce() -> Vec<profiles::Output>) {
        let mut side = None;
        self.remember_broadcast(|last| side = last.as_ref().and_then(|l| Some(l.device()?.0)));
        let Some(side) = side else { return };
        let inputs = if side == SourceSide::Input { inputs() } else { Vec::new() };
        let devices = if side == SourceSide::Input { &inputs } else { outputs };
        let listed = |id: &str| devices.iter().any(|d| d.id == id);
        let (mut moved_from, mut start) = (None, None);
        self.remember_broadcast(|last| {
            let Some(last) = last else { return };
            // Another source meanwhile: its devices were not read
            let Some((_, before)) = last.device().filter(|(now, _)| *now == side) else { return };
            let before = before.to_string();
            if last.follow(devices).moved > 0 {
                moved_from = Some(before);
            }
            start = last.device().is_some_and(|(_, id)| listed(id)).then(|| last.start.clone());
        });
        let Some(Method::StreamStartBroadcast { source, source_id: Some(id), source_name, .. }) = start else { return };
        let Ok(Some(source)) = broadcast_source(&source, Some(&id), source_name.as_deref(), "auracast.set_source")
        else {
            return;
        };
        if let Some(before) = moved_from {
            tracing::info!("audio devices: the last broadcast's source follows its device to its new ID");
            // The test signal plays in its place: this is what it gives back
            if let Some((_, back)) = self.measure_back.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                && source_device(back) == Some((side, &before))
            {
                *back = source.clone();
            }
        }
        // By what it holds, not by what just moved: a broadcast that could not
        // take the new ID then (a start or stop was under way) takes it now
        let behind = self.with_snapshot(|s| s.stream.broadcast.is_some())
            && self
                .service
                .held_source()
                .as_ref()
                .and_then(source_device)
                .is_some_and(|(playing, id)| playing == side && !listed(id));
        if behind {
            let taken = self.service.move_source(self.service.settings().received_source(source));
            tracing::info!("audio devices: the broadcast takes its source's new ID: {taken}");
        }
    }

    /// A broadcast's source just chosen: its device's stable ID is kept with
    /// it, for the time a driver update gives the device a new ID. Reads
    /// Windows' devices off the caller's thread, only when it is not known.
    fn keep_broadcast_device(self: &Arc<Self>) {
        let mut unknown = false;
        self.remember_broadcast(|last| {
            unknown =
                last.as_ref().is_some_and(|l| l.device().is_some_and(|(_, id)| !l.stable_device_ids.contains_key(id)));
        });
        if unknown {
            let me = self.clone();
            tokio::task::spawn_blocking(move || {
                let _look = me.device_look.enter();
                if let Ok((outputs, stable)) = read_outputs() {
                    me.follow_broadcast(&outputs_with_stable_ids(&outputs, &stable), inputs_now);
                }
            });
        }
    }

    /// The PC audio link's microphone output followed to its device's new ID
    /// ([`CoreSettings::follow_outputs`]); the link takes it as any change of
    /// the settings
    fn follow_pc_link_output(&self, outputs: &[profiles::Output]) {
        let (followed, now) = {
            let _tx = self.service.settings_tx();
            let mut s = self.service.settings();
            let followed = s.follow_outputs(outputs);
            if followed.changed == 0 {
                return;
            }
            if let Err(e) = s.save(&self.config_dir()) {
                tracing::warn!("cannot save the settings: {e}");
            }
            self.service.set_settings(s.clone());
            (followed, s)
        };
        if followed.moved > 0 {
            tracing::info!("audio outputs: the PC audio link's microphone output follows its device to its new ID");
            self.publish(Event::Settings(Box::new(to_ipc_settings(&now))));
        }
    }

    pub fn snapshot(&self) -> (u64, Snapshot) {
        let (rev, mut snap) = self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // The countdowns as of now, not as of the last event. The notice
        // too, read after them: a device that just left the countdowns
        // already has its notice.
        if !snap.hid_checks.is_empty() {
            snap.hid_checks = to_ipc_hid_checks(&self.service);
            snap.hid_rolled_back = to_ipc_hid_rolled_back(&self.service);
        }
        (rev, snap)
    }

    /// The revision of the state now
    pub fn rev(&self) -> u64 {
        self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    /// Reads part of the snapshot without copying all of it
    pub fn with_snapshot<R>(&self, f: impl FnOnce(&Snapshot) -> R) -> R {
        f(&self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).1)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<(u64, Arc<Event>)> {
        self.events.subscribe()
    }

    /// The core ends, and its Bye went out or does so now. Asked after
    /// [`CoreState::subscribe`], false means that the Bye is still to come
    /// there: the flag is set before the event is sent.
    pub fn said_bye(&self) -> bool {
        self.bye.load(Ordering::SeqCst)
    }

    /// Applies an event to the snapshot and sends it to the clients
    pub fn publish(&self, event: Event) {
        // The link samples carry the weak-signal alerts (one balloon per
        // crossing of the threshold)
        if let Event::Link(sample) = &event
            && let Some(rssi) = sample.rssi
        {
            self.signal_alert(rssi);
        }
        // These are what the tray shows: the others would rebuild the same
        // icon and menu out of a whole read of the state
        let tray = matches!(&event, Event::Stream(_) | Event::Profiles { .. } | Event::Devices(_) | Event::Settings(_));
        let mut input = None;
        {
            let mut g = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
            let s = &mut g.1;
            if matches!(event, Event::Stream(_) | Event::Profiles { .. } | Event::Settings(_)) {
                let (stream, profiles, settings) = match &event {
                    Event::Stream(st) => (st, &s.profiles, &s.settings),
                    Event::Profiles { profiles, .. } => (&s.stream, profiles, &s.settings),
                    Event::Settings(x) => (&s.stream, &s.profiles, &**x),
                    _ => unreachable!(),
                };
                input = Some(default_input_want(stream, profiles, settings.developer_mode));
            }
            match &event {
                Event::Adapter(a) => s.adapter = a.clone(),
                Event::Devices(d) => s.devices = d.clone(),
                Event::Scanning(b) => s.scanning = *b,
                Event::LeScanning(b) => s.le_scanning = *b,
                Event::Stream(st) => s.stream = st.clone(),
                Event::Profiles { profiles, active_profile } => {
                    s.profiles = profiles.clone();
                    s.active_profile = active_profile.clone();
                }
                Event::Settings(x) => s.settings = (**x).clone(),
                Event::Update(u) => s.update = u.clone(),
                Event::Capture(c) => s.capture = c.clone(),
                Event::V1Running(b) => s.v1_running = *b,
                Event::Verbose(v) => s.verbose = *v,
                Event::Crashes(c) => s.crashes = c.clone(),
                Event::DataSetAside(d) => s.data_set_aside = d.clone(),
                Event::WorksReport(w) => s.works_report = w.clone(),
                Event::AudioEndpoints(n) => s.audio_endpoints = *n,
                Event::HidDevices(d) => s.hid_devices = d.clone(),
                Event::HidCandidates(d) => s.hid_candidates = d.clone(),
                Event::HidPasskey(p) => s.hid_passkey = p.clone(),
                Event::HidCheck { checks, rolled_back } => {
                    s.hid_checks = checks.clone();
                    s.hid_rolled_back = rolled_back.clone();
                }
                Event::HidHealth(h) => s.hid_health = h.clone(),
                Event::WirelessAudit(w) => s.wireless_audit = Some(w.clone()),
                Event::SecondaryStreams(list) => s.secondary_streams = list.clone(),
                Event::HciPipe(p) => s.hci_pipe = p.clone(),
                Event::ActiveAppRule(r) => s.active_app_rule = r.clone(),
                Event::Sink(v) => s.sink = v.clone(),
                Event::LeSink(v) => s.le_sink = v.clone(),
                Event::Outputs(v) => s.outputs = v.clone(),
                Event::OutputsChannel(v) => s.outputs_channel = v.clone(),
                Event::PcLink(v) => s.pc_link = v.clone(),
                Event::Gaia(v) => s.gaia = v.clone(),
                Event::RateTest(v) => s.rate_test = v.clone(),
                Event::HotkeysFailed(v) => s.hotkeys_failed = v.clone(),
                Event::DesktopKeys(v) => s.desktop_keys.clone_from(v),
                Event::Tray(b) => s.tray = *b,
                Event::TrayMenu(m) => s.tray_menu = Some(m.clone()),
                // Not state: no revision
                Event::Link(_)
                | Event::Log(_)
                | Event::Receiver(_)
                | Event::RfcommData(_)
                | Event::RfcommClosed(_)
                | Event::GattNotification(_)
                | Event::GattClosed(_)
                | Event::MediaButton(_)
                | Event::Notification(_)
                | Event::UiClose
                | Event::Bye => {
                    if matches!(event, Event::Bye) {
                        self.bye.store(true, Ordering::SeqCst);
                    }
                    let _ = self.events.send((g.0, Arc::new(event)));
                    return;
                }
            }
            g.0 += 1;
            // Send under the snapshot lock so broadcast revisions stay strictly
            // ordered against concurrent publishers and apply_live_codec.
            let _ = self.events.send((g.0, Arc::new(event)));
        }
        if let Some(want) = input {
            self.default_input.follow(want);
        }
        if tray {
            self.update_tray();
        }
    }

    /// What an ABR encoder runs at now into the stream info (the sampler, a
    /// few times a second): published when it changed. Checked and applied
    /// under one lock, so that a state change meanwhile is never undone.
    pub fn apply_live_codec(&self, live: Option<media_queue::LiveCodec>) {
        let Some(live) = live else { return };
        {
            let mut g = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
            let stream = &g.1.stream;
            let next = match (&stream.state, &stream.info) {
                (StreamState::Streaming, Some(i)) => live_info(i, live),
                _ => None,
            };
            let Some(next) = next else { return };
            tracing::trace!(
                "stream info: {} kbps, bitpool {:?}",
                next.bitrate_kbps,
                next.details.as_ref().and_then(|d| d.sbc.as_ref()).map(|s| s.bitpool)
            );
            g.1.stream.info = Some(next);
            g.0 += 1;
            let event = Event::Stream(g.1.stream.clone());
            let _ = self.events.send((g.0, Arc::new(event)));
        }
        self.update_tray();
    }

    /// The bit rate lowered for a link that is slow since the microphone
    /// was used (the sampler; None: not lowered): published when it changed
    pub fn apply_slow_link(&self, kbps: Option<u32>) {
        let mut g = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        let kbps = kbps.filter(|_| g.1.stream.state == StreamState::Streaming && g.1.stream.info.is_some());
        if g.1.stream.slow_link == kbps {
            return;
        }
        g.1.stream.slow_link = kbps;
        g.0 += 1;
        let event = Event::Stream(g.1.stream.clone());
        let _ = self.events.send((g.0, Arc::new(event)));
    }

    /// Windows' audio devices changed (resident.rs: watch_audio_endpoints):
    /// a cable that came is taken into use, and the UI reads its lists again
    pub fn audio_endpoints_changed(&self) {
        let _ = self.look_at_outputs();
        self.service.audio_endpoints_changed();
        let n = self.with_snapshot(|s| s.audio_endpoints).wrapping_add(1);
        self.publish(Event::AudioEndpoints(n));
    }

    /// USB instance ID of KikuLink's active or preferred Bluetooth adapter,
    /// used to detect shared USB hubs and USB 3.0 noise proximity
    pub fn active_bt_instance_id(&self) -> Option<String> {
        let (_, snap) = self.snapshot();
        snap.adapter
            .active
            .as_ref()
            .and_then(|act| {
                snap.adapter
                    .adapters
                    .iter()
                    .find(|a| a.vid == act.vid && a.pid == act.pid && a.driver == DriverKind::Winusb)
                    .map(|a| a.instance_id.clone())
            })
            .or_else(|| {
                let chosen = snap.settings.adapter_id.trim();
                (!chosen.is_empty()).then(|| chosen.to_owned())
            })
            .or_else(|| {
                snap.adapter.adapters.iter().find(|a| a.driver == DriverKind::Winusb).map(|a| a.instance_id.clone())
            })
    }

    /// Runs a fresh local 2.4 GHz wireless audit (USB dongles, USB 3.0 hub
    /// proximity, other Windows Bluetooth radios, connected 2.4 GHz Wi-Fi).
    /// Publishes `Event::WirelessAudit` whenever anything changed and triggers
    /// immediate AFH re-classification (BR/EDR & BLE) when connected 2.4 GHz
    /// Wi-Fi channels change.
    pub fn refresh_wireless_audit(&self) -> WirelessAudit {
        use win_sys::wireless_audit::{InterferenceRisk as WRisk, ReceiverKind as WKind, audit};
        let active_bt = self.active_bt_instance_id();
        let report = audit(active_bt.as_deref());
        let receivers = report
            .receivers
            .into_iter()
            .map(|r| WirelessReceiver {
                name: r.name,
                vendor: r.vendor,
                vid: r.vid,
                pid: r.pid,
                kind: match r.kind {
                    WKind::Dongle24Ghz => WirelessReceiverKind::Dongle24ghz,
                    WKind::BluetoothRadio => WirelessReceiverKind::BluetoothRadio,
                    WKind::Usb3Interference => WirelessReceiverKind::Usb3Interference,
                },
                same_hub_as_bt: r.same_hub_as_bt,
                on_usb3: r.on_usb3,
                risk: match r.risk {
                    WRisk::Low => InterferenceRisk::Low,
                    WRisk::Medium => InterferenceRisk::Medium,
                    WRisk::High => InterferenceRisk::High,
                },
                reason: r.reason,
            })
            .collect();
        let next = WirelessAudit {
            receivers,
            bt_adapter_usb3: report.bt_adapter_usb3,
            wifi_connected_24ghz: report.wifi_connected_24ghz,
            other_bt_active: report.other_bt_active,
        };
        let prev = self.with_snapshot(|s| s.wireless_audit.clone());
        if let Some(old) = &prev
            && old.wifi_connected_24ghz != next.wifi_connected_24ghz
        {
            tracing::info!(
                "wireless watch: PC 2.4 GHz Wi-Fi channels {:?} -> {:?}, refreshing AFH",
                old.wifi_connected_24ghz,
                next.wifi_connected_24ghz
            );
            self.service.refresh_afh();
        }
        if prev.as_ref() != Some(&next) {
            tracing::debug!(
                "wireless audit updated: {} receiver(s), usb3={}, wifi_24={:?}, other_bt={}",
                next.receivers.len(),
                next.bt_adapter_usb3,
                next.wifi_connected_24ghz,
                next.other_bt_active
            );
            self.publish(Event::WirelessAudit(next.clone()));
        }
        next
    }

    /// A2DPWB v1 started or exited: published when it changed
    pub fn set_v1_running(&self, on: bool) {
        if self.with_snapshot(|s| s.v1_running) == on {
            return;
        }
        if on {
            tracing::warn!("A2DPWB v1 is running: it may hold the Bluetooth adapter");
        } else {
            tracing::info!("A2DPWB v1 exited");
        }
        self.publish(Event::V1Running(on));
    }

    fn update_tray(&self) {
        // Runs with every published change: read in place, not from a copy
        // of the whole state. The tray itself is told without the lock.
        let mut view = self.with_snapshot(tray_view);
        view.adapter_busy = self.adapter_switching.load(Ordering::Acquire);
        // The window shows the menu there, in its menu bar item
        if cfg!(target_os = "macos") {
            self.publish_tray_menu(&view);
        }
        (self.tray)(view);
    }

    /// The tray's menu to the clients, when it changed
    fn publish_tray_menu(&self, view: &TrayView) {
        let model = crate::tray_menu::tray_model(view);
        if self.with_snapshot(|s| s.tray_menu.as_ref() != Some(&model)) {
            // Comes back here once, with the same menu
            self.publish(Event::TrayMenu(model));
        }
    }

    /// tray.choose: an item of the menu the clients show. Nothing where the
    /// core shows its tray itself.
    fn tray_chosen(self: &Arc<Self>, id: String) {
        if self.with_snapshot(|s| s.tray_menu.is_none()) {
            return tracing::debug!("IPC: tray.choose without a menu of the clients");
        }
        let view = self.with_snapshot(tray_view);
        let core = crate::tray_menu::ClientMenu(self.clone());
        crate::tray_menu::tray_action(&core, &view, session_host::shell::ToCore::Menu { id });
    }

    /// A microphone note out of date: the message it replaced comes back
    /// (plain "connected" without one). False when there was none.
    fn drop_mic_note(&self, stream: &mut StreamStatus) -> bool {
        if stream.state != StreamState::Streaming || !is_mic_note(&stream.message.key) {
            return false;
        }
        let over = self.mic_note_over.lock().unwrap_or_else(|e| e.into_inner()).take();
        stream.message = over.unwrap_or_else(|| Msg::new("status.connected"));
        true
    }

    /// Both modes (Settings::dual_mode): a connection in the device's first
    /// mode that fails before it streams is tried once in its other mode,
    /// when that one is used (Settings::device_modes). Asked from every
    /// state change of the service; a stream asked for again (stream.start)
    /// and a connection after one that streamed may fall back again.
    fn fall_back(self: &Arc<Self>, state: CoreStreamState) {
        let mut f = self.fallback.lock().unwrap_or_else(|e| e.into_inner());
        match state {
            CoreStreamState::Connecting => f.streamed = false,
            // A session that streamed is over as an attempt: a later
            // connection that fails may fall back again, however it starts
            CoreStreamState::Streaming => {
                f.streamed = true;
                f.tried = false;
            }
            CoreStreamState::Reconnecting => f.streamed = true,
            CoreStreamState::Error if !f.streamed && !f.tried => {
                let Some(other) = self.other_mode_profile() else { return };
                f.tried = true;
                drop(f);
                tracing::info!(
                    "both modes: the connection failed before it streamed; trying the other mode ({})",
                    kikulink_core::diag::quoted(&other)
                );
                let me = self.clone();
                std::thread::spawn(move || {
                    // Not remembered: the next connection starts in the
                    // device's first mode again
                    if let Err(e) = me.start_profile_as(&other, false, false) {
                        tracing::warn!("both modes: the other mode did not start: {}", e.message.key);
                    }
                });
            }
            _ => {}
        }
    }

    /// Both modes: the profile of the active profile's device in its other
    /// mode (made from the active one when it has none), when the device
    /// is saved that way and the other mode is used; None otherwise
    fn other_mode_profile(&self) -> Option<String> {
        let name = self.snapshot().1.active_profile?;
        self.other_mode_of(&name)
    }

    /// Both modes: the profile of `name`'s device in its other mode, as
    /// [`Self::other_mode_profile`]
    fn other_mode_of(&self, name: &str) -> Option<String> {
        let settings = self.service.settings();
        if !settings.dual_mode() {
            return None;
        }
        let dir = self.config_dir();
        let _look = self.device_look.enter();
        let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = profiles::load(&dir);
        let p = list.iter().find(|p| p.name == name)?.clone();
        if p.hearing_aid {
            return None;
        }
        let address = p.device_address.trim().to_uppercase();
        let le = !p.le_audio;
        let modes = settings.device_modes.get(&address).cloned().unwrap_or_default();
        if !modes.side_on(le) {
            return None;
        }
        let saved = if le { kikulink_core::devices::load_le(&dir) } else { kikulink_core::devices::load(&dir) };
        if !saved.iter().any(|d| d.address.eq_ignore_ascii_case(&address)) {
            return None;
        }
        if let Some(o) = list.iter().find(|o| o.le_audio == le && o.device_address.eq_ignore_ascii_case(&address)) {
            return Some(o.name.clone());
        }
        // Its first connection that way: the device's settings, its codec Auto
        let base = if p.device_name.is_empty() { address.clone() } else { p.device_name.clone() };
        let mut name = if le { format!("{base} LE Audio") } else { base };
        while list.iter().any(|o| o.name == name) {
            name.push('+');
        }
        let other = CoreProfile {
            name: name.clone(),
            le_audio: le,
            codec: "auto".into(),
            le_low_latency: false,
            le_preset: String::new(),
            le_call_preset: String::new(),
            le_call_game: false,
            le_mic_preset: String::new(),
            codec_settings: Default::default(),
            codec_order: Vec::new(),
            ..p
        };
        list.push(other);
        // Published too: the window shows the side that streams by its profile
        let active = self.snapshot().1.active_profile;
        if let Err(e) = self.save_profiles(&list, active) {
            tracing::warn!("both modes: the other mode's profile not saved: {}", e.message.key);
            return None;
        }
        Some(name)
    }

    /// The device's equalizers are all switched off (Settings.device_modes)
    fn eq_off(&self, address: &str) -> bool {
        self.service.settings().device_modes.get(&address.trim().to_uppercase()).is_some_and(|m| m.eq_off)
    }

    /// The stream's profile's playback EQ and microphone processing for
    /// its voice link as it is now ([`CoreProfile::call_sound`])
    fn apply_call_sound(&self, stream: &StreamStatus) {
        let Some(name) = stream.profile.as_deref() else { return };
        let Some(p) = profiles::load(&self.config_dir()).into_iter().find(|p| p.name == name) else { return };
        let (eq, mic) = p.call_sound(stream.voice.as_ref());
        media_eq::apply((!self.eq_off(&p.device_address)).then_some(&eq));
        self.service.set_mic_processing(mic);
        set_mic_gain(p.mic_gain_db, self.service.settings().measurements());
    }

    /// A service event (from its thread)
    pub fn on_service_event(self: &Arc<Self>, e: ServiceEvent) {
        let (_, s) = self.snapshot();
        let mut stream = s.stream.clone();
        let mut devices_changed = false;
        // The stream stopped after it was under way, and a microphone that
        // did not open: told after the state is published (below)
        let mut ended: Option<(StreamState, StreamState, kikulink_core::Msg)> = None;
        let mut mic_failed_msg: Option<Msg> = None;
        match e {
            ServiceEvent::State(state, m) => {
                // The scan's LE Audio part runs while the state says so
                // (Service::scan_devices; the next message ends it)
                let le_scanning = m.key == LE_SCANNING_KEY;
                if le_scanning != s.le_scanning {
                    self.publish(Event::LeScanning(le_scanning));
                }
                let was = stream.state;
                stream.state = match state {
                    CoreStreamState::Idle => StreamState::Idle,
                    CoreStreamState::Connecting => StreamState::Connecting,
                    CoreStreamState::Streaming => StreamState::Streaming,
                    CoreStreamState::Reconnecting => StreamState::Reconnecting,
                    CoreStreamState::Error => StreamState::Error,
                };
                let message = msg(&m);
                {
                    let mut over = self.mic_note_over.lock().unwrap_or_else(|e| e.into_inner());
                    if !is_mic_note(&message.key) {
                        *over = None;
                    } else if !is_mic_note(&stream.message.key) {
                        *over = Some(stream.message.clone());
                    }
                }
                let mic_note_now = is_mic_note(&message.key) && !is_mic_note(&stream.message.key);
                stream.message = message;
                if mic_note_now {
                    mic_failed_msg = Some(stream.message.clone());
                }
                // The codec that stopped it, for the status line (issue #86)
                stream.codec_stop = m.codec_stop.filter(|_| state == CoreStreamState::Error).map(|c| ipc::CodecStop {
                    codec: c.codec.key().into(),
                    kind: match c.kind {
                        CodecStopKind::Unsupported => ipc::CodecStopKind::Unsupported,
                        CodecStopKind::SettingsUnsupported => ipc::CodecStopKind::SettingsUnsupported,
                        CodecStopKind::InUse => ipc::CodecStopKind::InUse,
                        CodecStopKind::Refused => ipc::CodecStopKind::Refused,
                    },
                });
                self.fall_back(state);
                if matches!(stream.state, StreamState::Connecting)
                    && matches!(was, StreamState::Idle | StreamState::Error)
                {
                    *self.baseline_default_output.lock().unwrap_or_else(|e| e.into_inner()) =
                        session_host::devices::default_render_device();
                }
                if matches!(stream.state, StreamState::Idle | StreamState::Error) {
                    kikulink_core::volume_ramp::clear_arm();
                    kikulink_core::volume_ramp::set_bypass(false);
                    let baseline = self.baseline_default_output.lock().unwrap_or_else(|e| e.into_inner()).take();
                    let disconnect = is_disconnect(&m)
                        && matches!(was, StreamState::Connecting | StreamState::Streaming | StreamState::Reconnecting);
                    self.finish_disconnect_output(disconnect, baseline.as_deref());
                }
                // A new connection may warn about its battery again (the
                // timer of an earlier critical one is no longer its own)
                if matches!(state, CoreStreamState::Idle | CoreStreamState::Error | CoreStreamState::Connecting) {
                    self.battery.lock().unwrap_or_else(|e| e.into_inner()).reset();
                    self.critical_timer.fetch_add(1, Ordering::AcqRel);
                }
                // A connection (also the headphones back on after they went
                // off) is announced; a lost link reconnecting is not, its
                // dropouts would repeat the same balloon; nor is the same
                // device started again with a new codec (issue #86)
                match state {
                    CoreStreamState::Connecting => {
                        if !self.quiet_connect.load(Ordering::Acquire) {
                            self.connect_announce.store(true, Ordering::Release);
                            *self.battery_deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        }
                    }
                    CoreStreamState::Streaming => self.quiet_connect.store(false, Ordering::Release),
                    CoreStreamState::Idle | CoreStreamState::Error => {
                        self.connect_announce.store(false, Ordering::Release);
                        self.wake_idle_listen(|w| w.stream_ended = true);
                    }
                    _ => {}
                }
                // A lost link's battery is stale until the device reports
                // again (issue #86: a battery shown while disconnected)
                // The voice link goes with it (W3 reports it again)
                if state == CoreStreamState::Reconnecting {
                    stream.battery = None;
                    stream.battery_minutes_left = None;
                    stream.battery_refused = false;
                    stream.buds = None;
                    stream.voice = None;
                    stream.slow_link = None;
                    stream.voice_codecs.clear();
                    stream.mic_rates.clear();
                }
                if matches!(state, CoreStreamState::Idle | CoreStreamState::Error) {
                    stream.info = None;
                    stream.volume = None;
                    stream.battery = None;
                    stream.battery_minutes_left = None;
                    stream.battery_refused = false;
                    stream.buds = None;
                    stream.voice = None;
                    stream.slow_link = None;
                    stream.voice_codecs.clear();
                    stream.mic_rates.clear();
                    if state == CoreStreamState::Idle {
                        stream.profile = None;
                        stream.broadcast = None;
                    }
                }
                // The new session starts (after the old one's Idle when
                // switching profiles): its profile is the one asked for
                if state == CoreStreamState::Connecting {
                    stream.profile = self.starting_profile.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    stream.broadcast = self.starting_broadcast.lock().unwrap_or_else(|e| e.into_inner()).clone();
                }
                // Asked for without the window, where nothing else would say
                // why no connection came
                if matches!(state, CoreStreamState::Streaming | CoreStreamState::Error)
                    && self.unseen_connect.swap(false, Ordering::AcqRel)
                    && state == CoreStreamState::Error
                    && kikulink_core::is_start_error(m.key)
                {
                    self.tell(&msg(&m));
                }
                // The stack runs once anything connected
                let adapter_status = match state {
                    CoreStreamState::Error if kikulink_core::is_start_error(m.key) => Some(AdapterStatus::Error),
                    CoreStreamState::Streaming => Some(AdapterStatus::Ready),
                    _ => None,
                };
                if let Some(st) = adapter_status {
                    let mut a = s.adapter.clone();
                    if a.status != st {
                        a.status = st;
                        a.error = (st == AdapterStatus::Error).then(|| msg(&m));
                        self.publish(Event::Adapter(a));
                        // The adapter may be gone or hung (issue #86): the
                        // list anew, so the UI tells which
                        if st == AdapterStatus::Error {
                            self.list_adapters();
                        }
                    }
                }
                // A connection learns the device's codecs, also one that
                // fails afterwards
                devices_changed = state == CoreStreamState::Error;
                ended = Some((was, stream.state, m));
                let was_active =
                    matches!(was, StreamState::Connecting | StreamState::Streaming | StreamState::Reconnecting);
                let now_active = matches!(
                    stream.state,
                    StreamState::Connecting | StreamState::Streaming | StreamState::Reconnecting
                );
                if was_active != now_active {
                    crate::processes::apply_effective_tuning(self, false);
                }
            }
            ServiceEvent::StreamInfo(i) => {
                // LE Audio (experimental): what the stream was set up with
                let le = self.service.le_stream().map(|d| to_ipc_le_stream(&d));
                stream.info = Some(ipc::StreamInfo {
                    codec: if le.is_some() { le_codec(&i.codec) } else { i.codec },
                    bitrate_kbps: i.bitrate_kbps,
                    sample_rate: i.sample_rate,
                    channels: i.channels,
                    bits: i.bits,
                    source_sample_rate: i.source_sample_rate,
                    source_channels: i.source_channels,
                    source_bits: i.source_bits,
                    requested_codec: i.requested_codec,
                    requested_in_use: i.requested_in_use,
                    abr: i.abr,
                    bitrate_capped: i.bitrate_capped,
                    hi_res_set: i.hi_res_set,
                    low_latency: i.low_latency,
                    source: Some(to_ipc_source(&i.source)),
                    le,
                    details: i.details.map(|d| Box::new(to_ipc_codec_details(*d))),
                });
                // The device was saved when it connected
                devices_changed = true;
            }
            // Classic surround: the stream's volume is the four speakers'
            // together (classic.volume), FL's own is its row's
            ServiceEvent::Volume(v) => {
                if !self.classic.is_on() {
                    stream.volume = Some(v);
                }
            }
            // Headset mode: the voice link carries audio, or no longer
            ServiceEvent::Voice(v) => {
                // The microphone opened: why it did not before is out of date
                if v.is_some() {
                    self.drop_mic_note(&mut stream);
                }
                stream.voice = v;
            }
            // The Adapters screen shows the loader while the adapter starts
            ServiceEvent::Loader(p) => {
                self.publish(Event::Adapter(AdapterState {
                    loader: Some(LoaderStatus {
                        vendor: p.vendor.to_owned(),
                        step: p.step,
                        percent: p.percent,
                        ok: p.done,
                    }),
                    ..s.adapter
                }));
                return;
            }
            // The Adapters screen shows where the shared radio is
            ServiceEvent::SharedRadio(r) => {
                self.publish(Event::Adapter(AdapterState { shared_radio: Some(shared_radio_status(&r)), ..s.adapter }));
                return;
            }
            ServiceEvent::LeSetLearned => {
                self.merge_le_sets();
                return;
            }
            ServiceEvent::LeIdentityLearned(moved) => {
                self.move_to_identity(&moved);
                return;
            }
            // A device's LE Audio side found and saved, classic first
            ServiceEvent::LeSideAdded => {
                let now = to_ipc_settings(&self.service.settings());
                if now != s.settings {
                    self.publish(Event::Settings(Box::new(now)));
                }
                self.refresh_devices();
                return;
            }
            // The adapter a stack opened, or none any more
            ServiceEvent::Adapter(ids, instance) => {
                let active = ids.map(|(vid, pid)| active_adapter(vid, pid, instance.as_deref(), &s.adapter.adapters));
                let active_instance = ids.and(instance);
                if active != s.adapter.active || active_instance != s.adapter.active_instance {
                    self.publish(Event::Adapter(AdapterState { active, active_instance, ..s.adapter }));
                }
                return;
            }
            ServiceEvent::Button(b) => {
                self.publish(Event::MediaButton(b));
                return;
            }
            ServiceEvent::HidDevices => {
                let list = to_ipc_hid_devices(self.service.hid_devices());
                if list != s.hid_devices {
                    self.publish(Event::HidDevices(list));
                }
                return;
            }
            ServiceEvent::HidPasskey => {
                let p = to_ipc_hid_passkey(self.service.hid_passkey());
                if p != s.hid_passkey {
                    self.publish(Event::HidPasskey(p));
                }
                return;
            }
            // Always sent: the time left changes
            ServiceEvent::HidCheck => {
                let checks = to_ipc_hid_checks(&self.service);
                let rolled_back = to_ipc_hid_rolled_back(&self.service);
                self.publish(Event::HidCheck { checks, rolled_back });
                return;
            }
            ServiceEvent::HidHealth => {
                let h = to_ipc_hid_health(&self.service);
                if h != s.hid_health {
                    self.publish(Event::HidHealth(h));
                }
                return;
            }
            // The A2DP sink tool (developer mode)
            ServiceEvent::Sink => {
                let v = self.service.sink_status();
                if v != s.sink {
                    self.publish(Event::Sink(v));
                }
                let v = to_ipc_le_sink(self.service.le_sink_status());
                if v != s.le_sink {
                    self.publish(Event::LeSink(v));
                }
                return;
            }
            // More headphones (developer mode)
            ServiceEvent::Outputs => {
                let v = to_ipc_outputs(&self.service);
                if v != s.outputs {
                    self.publish(Event::Outputs(v));
                }
                let c = self.service.outputs_primary_pick().key().to_string();
                if c != s.outputs_channel {
                    self.publish(Event::OutputsChannel(c));
                }
                return;
            }
            // The bit rate test (developer mode)
            ServiceEvent::RateTest => {
                let v = self.service.rate_test_status();
                if v != s.rate_test {
                    self.publish(Event::RateTest(v));
                }
                return;
            }
            // PC audio link (developer mode)
            // Windows' IDs may name a port too, but Windows keeps them: as
            // before there
            ServiceEvent::AdapterMoved { from, to } => {
                if !cfg!(windows) {
                    self.adapter_moved(&from, &to);
                }
                return;
            }
            ServiceEvent::PcLink => {
                let v = self.service.pc_link_status();
                if v != s.pc_link {
                    self.publish(Event::PcLink(v));
                }
                // The link changed its list of paired PCs (a PC paired or
                // was forgotten): saved already, the clients hear of it
                let now = self.service.settings();
                if now.pc_link.paired != s.settings.pc_link.paired || now.pc_link.send_to != s.settings.pc_link.send_to
                {
                    self.publish(Event::Settings(Box::new(to_ipc_settings(&now))));
                }
                return;
            }
            // Another saved device connected while the one streamed was off
            // (issue #86): its own profile starts, as a connect on Home
            ServiceEvent::OtherDeviceBack(addr) => {
                self.start_device_profile(addr, false);
                return;
            }
            // A paired classic device initiated a connection while idle
            ServiceEvent::DeviceBack(addr) => {
                // A connection asked for and about to start stays the one:
                // the device that failed before it may still answer, and
                // would take its place (issue #1296)
                if s.settings.auto_reconnect
                    && stream.state != StreamState::Connecting
                    && !self.service.is_running()
                    && !self.service.is_scanning()
                    && stream.codec_stop.is_none()
                {
                    self.start_device_profile(addr, true);
                }
                return;
            }
            // A report that arrives after the device went off (HFP still
            // closing) is not shown on a device no longer connected
            ServiceEvent::Battery(_)
            | ServiceEvent::BatteryRefused
            | ServiceEvent::VoiceCodecs(_)
            | ServiceEvent::MicRates(_)
                if matches!(stream.state, StreamState::Idle | StreamState::Error) =>
            {
                tracing::debug!("battery report while not connected: ignored");
            }
            ServiceEvent::Buds(_) if matches!(stream.state, StreamState::Idle | StreamState::Error) => {
                stream.buds = None;
            }
            ServiceEvent::Buds(buds) => {
                let level = buds.as_ref().and_then(ipc::buds_level);
                let had = stream.buds.as_ref().and_then(ipc::buds_level).is_some();
                stream.buds = buds;
                match level {
                    Some(v) => self.battery_level(&s, &mut stream, v),
                    // The HFP battery comes back with its next report
                    None if had => {
                        stream.battery = None;
                        stream.battery_minutes_left = None;
                    }
                    None => {}
                }
            }
            ServiceEvent::VoiceCodecs(codecs) => stream.voice_codecs = codecs,
            ServiceEvent::MicRates(rates) => stream.mic_rates = rates,
            // The earbuds' own report of each bud is finer than HFP's
            ServiceEvent::Battery(_) | ServiceEvent::BatteryRefused
                if stream.buds.as_ref().and_then(ipc::buds_level).is_some() => {}
            ServiceEvent::BatteryRefused => {
                stream.battery = None;
                stream.battery_minutes_left = None;
                stream.battery_refused = true;
            }
            ServiceEvent::Battery(v) => self.battery_level(&s, &mut stream, v),
        }
        // The microphone opened, closed or changed its codec: that call
        // codec's own EQ and processing, or the device's again
        let call = |v: &Option<ipc::VoiceStatus>| v.as_ref().map(|v| (v.codec.clone(), v.link.clone()));
        if call(&s.stream.voice) != call(&stream.voice) {
            self.apply_call_sound(&stream);
        }
        // Track whether a stream just hit Streaming (with StreamInfo) or failed connecting
        let compat_stream = stream.clone();
        let compat_failed_key = ended
            .as_ref()
            .filter(|(was, now, m)| {
                *was == StreamState::Connecting
                    && *now == StreamState::Error
                    && !matches!(m.key, "status.ready" | "status.stopped" | "status.disconnected")
            })
            .map(|(_, _, m)| m.key.to_owned());
        let compat_connected = compat_stream.state == StreamState::Streaming && compat_stream.info.is_some();
        self.publish(Event::Stream(stream));
        if compat_connected || compat_failed_key.is_some() {
            self.maybe_send_compat_report(&s, &compat_stream, compat_failed_key.as_deref());
        }
        if let Some((was, now, m)) = ended {
            self.announce_ended(was, now, &m);
        }
        if let Some(m) = &mic_failed_msg {
            self.announce_mic_failed(m);
        }
        self.announce_connected();
        if devices_changed {
            self.refresh_devices();
        }
        // A stack started and found out the adapter's LE Audio (remembered
        // in adapter_caps.json): the adapters anew
        if le_audio_now(self.service.le_audio_supported(), &s.adapter.adapters) != s.adapter.le_audio {
            self.list_adapters();
        }
        // The stack found its Realtek adapter on the ROM code, or a new
        // stack loaded the firmware
        let rom = self.service.host().is_some_and(|h| h.realtek_rom_firmware());
        let (_, s) = self.snapshot();
        if rom != s.adapter.rom_firmware {
            self.publish(Event::Adapter(AdapterState { rom_firmware: rom, ..s.adapter }));
        }
    }

    /// The device list again (saved file, last scan, codecs); published if
    /// it changed
    pub(crate) fn refresh_devices(&self) {
        let (_, s) = self.snapshot();
        let scanned: Vec<Device> = s.devices.iter().filter(|d| !d.saved).cloned().collect();
        let list = saved_devices(&self.config_dir(), &scanned, &self.service.device_codecs());
        if list != s.devices {
            self.publish(Event::Devices(list));
        }
    }

    /// Service mode, after the one-time move of the user's data (when the
    /// first agent connected): settings, profiles and devices read again
    /// from the folder and published, as if the core had started with them
    pub(crate) fn reload_from_disk(&self) {
        let mut settings = self.service.reload_saved();
        apply_saved_priority(
            &mut self.priority.lock().unwrap_or_else(|e| e.into_inner()),
            &mut settings,
            &self.service,
        );
        crate::logging::set_dev(&settings.log());
        self.apply_crossfeed();
        self.publish(Event::Settings(Box::new(to_ipc_settings(&settings))));
        let legacy = settings.legacy_max_media_payload();
        let profiles: Vec<Profile> =
            profiles::load(&self.config_dir()).iter().map(|p| to_ipc_profile(p, legacy)).collect();
        let active = Some(settings.last_profile.clone()).filter(|n| profiles.iter().any(|p| &p.name == n));
        self.publish(Event::Profiles { profiles, active_profile: active });
        self.refresh_devices();
        self.update_tray();
    }

    /// A connection learned a coordinated set: saved entries of it become
    /// one ([`merge_le_set_entries`]), published
    fn merge_le_sets(&self) {
        let dir = self.config_dir();
        let _look = self.device_look.enter();
        let _tx = self.service.settings_tx();
        let mut settings = self.service.settings();
        {
            let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
            let (_, list, volumes) = merge_le_set_entries(&dir, &self.service.known_le_sets(), &mut settings);
            if let Some(list) = list {
                let (_, s) = self.snapshot();
                let active = s.active_profile.filter(|a| list.iter().any(|p| &p.name == a));
                if self.save_profiles(&list, active).is_err() {
                    tracing::warn!("devices: saving the profiles of merged entries failed");
                }
            }
            if volumes {
                let _ = settings.save(&dir);
                self.service.set_settings(settings);
            }
        }
        if volumes {
            let _ = settings.save(&dir);
            self.service.set_settings(settings.clone());
            self.publish(Event::Settings(Box::new(to_ipc_settings(&settings))));
        }
        // The addresses of the set too
        self.refresh_devices();
    }

    /// An LE Audio device's entry moved from its private address to its
    /// identity (issue #827): its profiles and saved volume follow
    fn move_to_identity(&self, moved: &le_sets::Merge) {
        let dir = self.config_dir();
        let _look = self.device_look.enter();
        let _tx = self.service.settings_tx();
        let mut settings = self.service.settings();
        let merges = std::slice::from_ref(moved);
        let mut list = profiles::load(&dir);
        if le_sets::move_profiles(&mut list, merges, &devices::load_le(&dir)) {
            let (_, s) = self.snapshot();
            let active = s.active_profile.filter(|a| list.iter().any(|p| &p.name == a));
            if self.save_profiles(&list, active).is_err() {
                tracing::warn!("devices: saving the profiles of a device moved to its identity failed");
            }
        }
        let volumes = le_sets::move_volumes(&mut settings.saved_volumes, merges);
        let auto = le_sets::move_auto_connect(&mut settings.device_modes, merges);
        if volumes || auto {
            let _ = settings.save(&dir);
            self.service.set_settings(settings.clone());
        }
        if auto {
            self.publish(Event::Settings(Box::new(to_ipc_settings(&settings))));
        }
        self.refresh_devices();
    }

    fn save_profiles(&self, list: &[CoreProfile], active: Option<String>) -> Result<(), ErrorInfo> {
        let dir = self.config_dir();
        profiles::save(&dir, list).map_err(|_| err("profile.save_failed", "error.profile_save"))?;
        let legacy = self.service.settings().legacy_max_media_payload();
        self.publish(Event::Profiles {
            profiles: list.iter().map(|p| to_ipc_profile(p, legacy)).collect(),
            active_profile: active,
        });
        Ok(())
    }

    fn delete_profile(&self, name: &str) -> Result<Value, ErrorInfo> {
        let _look = self.device_look.enter();
        let mut list = profiles::load(&self.config_dir());
        list.retain(|p| p.name != name);
        let (_, s) = self.snapshot();
        let active = s.active_profile.filter(|a| a != name);
        self.save_profiles(&list, active)?;
        Ok(Value::Null)
    }

    /// Forgets a device: its stream ends, and its entry, profile, volume,
    /// what it offered and its link key go, so nothing can connect it again
    /// (issue #86: the tray still could, with the profile left behind)
    fn forget_device(&self, address: &str, le_audio: bool) -> Result<Value, ErrorInfo> {
        let dir = self.config_dir();
        let list = profiles::load(&dir);
        // An LE Audio device of a coordinated set: every member goes (both
        // earbuds of a pair are one device)
        let mut members = vec![address.to_uppercase()];
        if le_audio && let Some(group) = self.service.known_le_sets().group_of(address) {
            members.extend(group.iter().filter(|m| !m.eq_ignore_ascii_case(address)).cloned());
        }
        let is_member = |a: &str| members.iter().any(|m| m.eq_ignore_ascii_case(a));
        let of_it = |p: &CoreProfile| p.le_audio == le_audio && is_member(&p.device_address);
        let (_, s) = self.snapshot();
        let streaming = s.stream.profile.as_ref().is_some_and(|n| list.iter().any(|p| p.name == *n && of_it(p)));
        if streaming && s.stream.state != StreamState::Idle {
            // Waited for: a session ending later would save the device again
            self.service.disconnect_for(self.service.ticket());
        }
        let r = if le_audio { devices::remove_le(&dir, address) } else { devices::remove(&dir, address) };
        r.map_err(|_| err("device.forget_failed", "error.device_forget"))?;
        for m in members.iter().skip(1) {
            if let Err(e) = devices::remove_le(&dir, m) {
                tracing::warn!("devices: removing another member of the set: {e}");
            }
        }
        if members.len() > 1 {
            le_sets::forget(&dir, address);
            tracing::info!("device forgotten with the other {} member(s) of its coordinated set", members.len() - 1);
        }
        // As they are now: the end of the stream was waited for
        let look = self.device_look.enter();
        let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = profiles::load(&dir);
        let gone: Vec<String> = list.iter().filter(|p| of_it(p)).map(|p| p.name.clone()).collect();
        list.retain(|p| !of_it(p));
        let active = s.active_profile.filter(|a| !gone.contains(a));
        self.save_profiles(&list, active)?;
        drop(_io);
        drop(look);
        // Off every list now (Home, Codecs, the sidebar): what
        // follows may wait for the stack (up to seconds per entry)
        self.refresh_devices();
        for m in &members {
            self.service.forget_device(m, le_audio);
            crate::pairing::forget_services(&dir, m, le_audio);
        }
        let _tx = self.service.settings_tx();
        let mut settings = self.service.settings();
        let mut volume = false;
        for m in &members {
            volume |= settings.saved_volumes.remove(m).is_some();
        }
        // Added again later, it connects automatically as any new device;
        // its other side still saved keeps the choice
        let saved = devices::load_all(&dir);
        let mut auto = false;
        for m in members.iter().filter(|m| !saved.iter().any(|d| d.address.eq_ignore_ascii_case(m))) {
            auto |= le_sets::clear_no_auto_connect(&mut settings.device_modes, m);
        }
        let last = gone.contains(&settings.last_profile);
        if last {
            settings.last_profile.clear();
        }
        if volume || last || auto {
            let _ = settings.save(&dir);
            self.service.set_settings(settings.clone());
        }
        if auto {
            self.publish(Event::Settings(Box::new(to_ipc_settings(&settings))));
        }
        // Published again only if a scan changed the list meanwhile
        self.refresh_devices();
        Ok(Value::Null)
    }

    /// device.repair: the pairing keys of the device (every member of its
    /// coordinated set) go, its name, profiles and settings stay; a session
    /// with it ends first (its keys are in use) -> how many of its
    /// addresses had keys on the adapter in use
    fn repair_device(&self, address: &str, le_audio: bool) -> Result<Value, ErrorInfo> {
        let Some(addr) = bt_api::parse_addr(address) else {
            return Err(err("device.invalid_address", "error.invalid_address_format"));
        };
        let mut members = vec![addr];
        if le_audio && let Some(group) = self.service.known_le_sets().group_of(address) {
            members.extend(group.iter().filter_map(|m| bt_api::parse_addr(m)).filter(|m| *m != addr));
        }
        let (_, s) = self.snapshot();
        let list = profiles::load(&self.config_dir());
        let of_it = |p: &CoreProfile| {
            p.le_audio == le_audio && bt_api::parse_addr(&p.device_address).is_some_and(|a| members.contains(&a))
        };
        let streaming = s.stream.profile.as_ref().is_some_and(|n| list.iter().any(|p| p.name == *n && of_it(p)));
        if streaming && s.stream.state != StreamState::Idle {
            self.service.disconnect_for(self.service.ticket());
        }
        // On this adapter only, kept until the next connection: back if it
        // fails
        let had = self
            .service
            .repair_pairing(&members, le_audio)
            .map_err(|m| ErrorInfo { code: "device.repair_failed".into(), message: msg(&m) })?;
        tracing::info!(
            "device {}: pairing taken out ({had} of {} address(es) had keys); the next connection pairs anew",
            bt_api::addr_str(&addr),
            members.len()
        );
        Ok(Value::from(had))
    }

    /// Reads Windows' outputs and takes them into use
    /// ([`CoreState::watch_cables`]). One look at a time, the reading
    /// included: a look with an older list would otherwise come after one
    /// with a newer list, and give a device that a driver update moved its
    /// old ID back.
    pub fn look_at_outputs(&self) -> Result<Vec<audio_capture::DeviceInfo>, audio_capture::CaptureError> {
        self.look_at(read_outputs)
    }

    fn look_at<E>(&self, read: impl FnOnce() -> Result<OutputsRead, E>) -> Result<Vec<audio_capture::DeviceInfo>, E> {
        let _look = self.device_look.enter();
        let (devices, stable) = read()?;
        self.watch_cables(&devices, &stable);
        Ok(devices)
    }

    /// The virtual cables taken into use (issue #86): once one came after it
    /// was missing, the profiles set up by the rules alone are set up again
    /// with what Windows has now, as the first-run setup would: both cables,
    /// the Hi-Fi Cable for the sound (less delay) and VB-CABLE for the
    /// microphone; one, the microphone, the sound on a real output
    /// ([`real_output`], [`profiles::reassign_cables`]; what the user chose
    /// stays), and again at each look for [`CABLES_SETTLE`] after (Windows
    /// lists a cable's outputs one after the other). Windows' default
    /// output decides nothing here. At every look, a microphone on without
    /// an output gets one when a cable it can use is there
    /// ([`profiles::fill_mic_outputs`]), System Loopback of the cable
    /// the microphone plays into moves to the sound the rules give
    /// ([`profiles::unloop_sounds`]), and a source or microphone on a cable
    /// that is gone is chosen again ([`profiles::drop_cables`]); the names
    /// saved follow Windows' ([`profiles::refresh_names`]). Before all of
    /// that, a device with a new ID after a driver update is found again
    /// ([`profiles::follow_outputs`]). After it, the devices saved outside
    /// the profiles are: the last broadcast's source and the PC audio
    /// link's microphone output.
    fn watch_cables(&self, devices: &[audio_capture::DeviceInfo], stable: &[session_host::devices::StableId]) {
        self.watch_outputs(devices, stable);
        let outputs = outputs_with_stable_ids(devices, stable);
        self.follow_broadcast(&outputs, inputs_now);
        self.follow_pc_link_output(&outputs);
    }

    /// [`CoreState::watch_cables`] for the profiles
    fn watch_outputs(&self, devices: &[audio_capture::DeviceInfo], stable: &[session_host::devices::StableId]) {
        let s = self.service.settings();
        let now = cables(devices);
        // Missing at the last look; both there before the first one
        let was = profiles::CableSet { vb: !s.awaiting_vb_cable, hifi: !s.awaiting_hifi_cable };
        let (vb_missing, hifi_missing) = (now.vb.is_none(), now.hifi.is_none());
        let came = (!vb_missing && !was.vb) || (!hifi_missing && !was.hifi);
        let flags_changed = (vb_missing, hifi_missing) != (s.awaiting_vb_cable, s.awaiting_hifi_cable);
        let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = profiles::load(&self.config_dir());
        let (_, snap) = self.snapshot();
        // The session's profile, as it was: also while it connects,
        // reconnects or waits for its headphones
        let in_session = self.session_profile(&snap.stream).and_then(|n| list.iter().find(|p| p.name == n)).cloned();
        let followed = profiles::follow_outputs(&mut list, &outputs_with_stable_ids(devices, stable));
        if followed.moved > 0 {
            tracing::info!("audio outputs: {} profile(s) follow a device to its new ID", followed.moved);
        }
        let default_output = default_output_for_cables(devices, &snap.stream, &list);
        // What was there before the cable came, while it settles
        let since = {
            let mut settling = self.cables_came.lock().unwrap_or_else(|e| e.into_inner());
            if came {
                *settling = Some((Instant::now(), was));
            }
            *settling = settling.filter(|(at, _)| at.elapsed() < CABLES_SETTLE);
            settling.map(|(_, was)| was)
        };
        let real = real_output(devices).map(|d| profiles::Cable { id: d.id.clone(), name: d.name.clone() });
        // Not while Windows lists no output at all: nothing is known then
        let as_cable = |d: &audio_capture::DeviceInfo| profiles::Cable { id: d.id.clone(), name: d.name.clone() };
        let outputs: Vec<profiles::Cable> = devices.iter().map(as_cable).collect();
        let displays: Vec<profiles::Cable> =
            devices.iter().filter(|d| d.is_display && !d.is_virtual).map(as_cable).collect();
        let pair = real_output(devices).filter(|d| d.is_display).zip(sound_card(devices));
        let pair = pair.map(|(sound, mic)| (as_cable(sound), as_cable(mic)));
        let bare = pair.as_ref().map(|(sound, mic)| profiles::Bare { sound, mic });
        let dropped = match devices.is_empty() {
            true => 0,
            false => profiles::drop_cables(&mut list, &now, default_output, real.as_ref(), bare, &outputs, &displays),
        };
        let set_up = dropped
            + match since {
                Some(was) => {
                    profiles::reassign_cables(&mut list, was, &now, default_output, real.as_ref(), bare, &displays)
                }
                None => 0,
            }
            + profiles::unloop_sounds(&mut list, &now, default_output, real.as_ref());
        let filled = profiles::fill_mic_outputs(&mut list, &now, default_output);
        let renamed = profiles::refresh_names(&mut list, &outputs);
        if came || set_up + filled > 0 {
            tracing::info!(
                "cables: VB-CABLE {}, Hi-Fi Cable {}; {set_up} profile(s) set up again, {filled} microphone(s) given one",
                if vb_missing { "missing" } else { "there" },
                if hifi_missing { "missing" } else { "there" },
            );
        }
        if set_up + filled + renamed + followed.changed > 0 {
            let active = Some(s.last_profile.clone()).filter(|n| list.iter().any(|p| &p.name == n));
            if let Err(e) = self.save_profiles(&list, active) {
                tracing::warn!("cables: profiles not saved: {}", e.code);
            }
        }
        // The stream follows its profile (issue #86: it went on capturing
        // the cable its microphone had just been given): the source first,
        // the session refuses a microphone that loops
        if let Some(was) = in_session
            && let Some(p) = list.iter().find(|p| p.name == was.name)
        {
            self.session_source_follows(&was, p, devices);
            // Also when the session could not take the output's new ID at a look
            // before this one: by what it holds
            let listed = |id: &str| devices.iter().any(|d| d.id == id);
            let behind = self.service.held_mic_output().is_some_and(|held| !held.is_empty() && !listed(&held))
                && listed(&p.mic_device_id);
            if behind
                || (p.mic_device_id.as_str(), p.headset_mic.as_str(), p.mic_auto_ignore.as_slice())
                    != (was.mic_device_id.as_str(), was.headset_mic.as_str(), was.mic_auto_ignore.as_slice())
            {
                let settings = self.service.settings();
                let mode = headset_mic_in_force(p, settings.debug_mode);
                let kept = self.service.set_headset_mic(
                    mode,
                    mode.is_on().then(|| p.mic_device_id.clone()),
                    p.mic_auto_ignore_in_force(),
                    p.voice_codec_in_force(settings.auto_codec),
                ) || (p.headset_mic == was.headset_mic
                    && mode.is_on()
                    && self.service.move_mic_output(&p.mic_device_id));
                tracing::info!("cables: the stream's microphone follows its profile: {kept}");
            }
        }
        if flags_changed {
            // As they are now: the settings may have been saved meanwhile
            let _tx = self.service.settings_tx();
            let mut s = self.service.settings();
            s.awaiting_vb_cable = vb_missing;
            s.awaiting_hifi_cable = hifi_missing;
            let _ = s.save(&self.config_dir());
            self.service.set_settings(s);
        }
    }

    /// Check the actual Windows class, including changes made outside the
    /// core. Keep the work on the service event thread, away from audio.
    #[cfg(windows)]
    pub(crate) fn refresh_audio_priority(&self) {
        if !self.with_snapshot(|s| s.settings.audio_protection)
            && self.priority.lock().unwrap_or_else(|e| e.into_inner()).boost() != Some(Boost::AboveNormal)
        {
            return;
        }
        let _tx = self.service.settings_tx();
        let settings = self.service.settings();
        let wanted = playback_boost(&settings, self.service.state() == CoreStreamState::Streaming);
        let mut priority = self.priority.lock().unwrap_or_else(|e| e.into_inner());
        if wanted != Some(Boost::AboveNormal) && priority.boost() != Some(Boost::AboveNormal) {
            return;
        }
        if let Err(e) = priority.set(wanted) {
            tracing::warn!("audio protection: process priority: {e}");
        }
        drop(priority);
        let actual = crate::system::process::priority_class();
        if self.with_snapshot(|s| s.settings.core_priority != actual) {
            self.publish(Event::Settings(Box::new(to_ipc_settings(&settings))));
        }
    }

    /// The profile whose session runs, whatever state it is in. The status
    /// names none while a session waits for headphones that were turned off
    /// (it shows Idle).
    fn session_profile(&self, stream: &StreamStatus) -> Option<String> {
        self.service.held_source()?;
        match stream.state {
            StreamState::Idle => self.starting_profile.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            _ => stream.profile.clone(),
        }
    }

    /// The session's source follows its profile's (`was`: before this look at
    /// `devices`, `now`: after it). Also when a look before this one moved the
    /// profile and the session could not take that then: by what it holds.
    fn session_source_follows(&self, was: &CoreProfile, now: &CoreProfile, devices: &[audio_capture::DeviceInfo]) {
        let settings = self.service.settings();
        let (before, source) = (settings.source_in_force(was.source()), settings.source_in_force(now.source()));
        let Some(held) = self.service.held_source() else { return };
        let listed = |s: &SourceRequest| output_of(s).map(|id| devices.iter().any(|d| d.id == id));
        let behind = listed(&held) == Some(false) && listed(&source) == Some(true);
        if before == source && !behind {
            return;
        }
        if held == SourceRequest::TestTone {
            // The test signal plays in its place: this is what it gives back
            if let Some((_, back)) = self.measure_back.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                && *back == before
            {
                *back = source;
            }
            return;
        }
        let moved = self.service.move_source(source);
        tracing::info!("cables: the stream's source follows its profile: {moved}");
    }

    fn save_settings(&self, s: CoreSettings) -> Result<(), ErrorInfo> {
        let mut priority = self.priority.lock().unwrap_or_else(|e| e.into_inner());
        let previous = priority.boost();
        priority.set(playback_boost(&s, self.service.state() == CoreStreamState::Streaming)).map_err(|e| {
            tracing::warn!("core: changing scheduling priority: {e}");
            err("settings.priority_failed", "error.core_priority")
        })?;
        if let Err(e) = s.save(&self.config_dir()) {
            if let Err(restore) = priority.set(previous) {
                tracing::warn!("core: restoring scheduling priority: {restore}");
            }
            tracing::warn!("core: saving settings: {e}");
            return Err(err("settings.save_failed", "error.settings_save"));
        }
        drop(priority);
        crate::logging::set_dev(&s.log());
        let ui = to_ipc_settings(&s);
        let hid_on = s.hid_host();
        self.service.set_settings(s);
        // Developer mode on / off: the crossfeed of the profile in use
        self.apply_crossfeed();
        self.publish(Event::Settings(Box::new(ui)));
        // Turned off: the keyboards and mice found are out of date
        if !hid_on && !self.snapshot().1.hid_candidates.is_empty() {
            self.publish(Event::HidCandidates(Vec::new()));
        }
        Ok(())
    }

    /// The crossfeed of the profile streaming (none without one), as the
    /// settings say now: developer mode on or off
    fn apply_crossfeed(&self) {
        let (_, s) = self.snapshot();
        let saved = s
            .stream
            .profile
            .as_deref()
            .and_then(|name| profiles::load(&self.config_dir()).into_iter().find(|p| p.name == name));
        kikulink_core::crossfeed::apply(saved.as_ref().map(|p| &p.crossfeed), self.service.settings().crossfeed());
    }

    /// The Bluetooth LE keyboards and mice of a scan; published if they
    /// changed (each name or signal update of a scan calls this)
    fn publish_hid_candidates(&self, list: Vec<Device>) {
        if list != self.snapshot().1.hid_candidates {
            self.publish(Event::HidCandidates(list));
        }
    }

    /// hid.enable (after the confirmation) and hid.disable: the setting
    /// saved and applied as settings.set does
    /// adapter.own_driver_enable (after the confirmation): the setting saved
    /// and applied as settings.set does
    fn set_own_driver(&self, on: bool) -> Result<Value, ErrorInfo> {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if s.own_driver != on {
            s.own_driver = on;
            self.save_settings(s)?;
        }
        Ok(Value::Null)
    }

    fn set_hid_host(&self, on: bool) -> Result<Value, ErrorInfo> {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if s.hid_host != on {
            s.hid_host = on;
            self.save_settings(s)?;
        }
        Ok(Value::Null)
    }

    fn set_active_profile(&self, name: Option<String>) {
        self.set_active_profile_as(name, true);
    }

    /// The profile in use, published; `remember`: also the one the next
    /// start of the app connects (Settings.last_profile). Not so for a
    /// fallback to a device's other mode ([`CoreState::fall_back`])
    fn set_active_profile_as(&self, name: Option<String>, remember: bool) {
        let tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if let Some(n) = &name
            && remember
            && s.last_profile != *n
        {
            s.last_profile = n.clone();
            let _ = s.save(&self.config_dir());
            self.service.set_settings(s);
        }
        drop(tx);
        let (_, snap) = self.snapshot();
        self.publish(Event::Profiles { profiles: snap.profiles, active_profile: name });
    }

    /// Another device is chosen after a connection failed: the error was the
    /// other one's, and a stream in error still names its profile, which the
    /// flyout's list and Connect would stay on (issue #1296). Nothing
    /// streams, as before that connection. False: no such error.
    fn leave_failed_stream(&self, chosen: &str) -> bool {
        let failed =
            self.with_snapshot(|s| s.stream.state == StreamState::Error && s.stream.profile.as_deref() != Some(chosen));
        if failed {
            self.publish(Event::Stream(StreamStatus { message: Msg::new("status.ready"), ..StreamStatus::default() }));
        }
        failed
    }

    /// The USB device of the adapter with this address
    pub(crate) fn adapter_instance(&self, address: &str) -> Option<String> {
        let (_, s) = self.snapshot();
        s.adapter
            .adapters
            .iter()
            .find(|a| a.address.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(address)))
            .map(|a| a.instance_id.clone())
    }

    /// A stack read at `to` the address an adapter had at `from`. With one
    /// still at `from` the two share an address, and nothing moved.
    fn adapter_moved(&self, from: &str, to: &str) {
        let there = |s: &Snapshot| s.adapter.adapters.iter().any(|a| a.instance_id.eq_ignore_ascii_case(from));
        if !self.with_snapshot(there) && self.service.adapter_moved(from, to) {
            self.publish(Event::Settings(Box::new(to_ipc_settings(&self.service.settings()))));
        }
    }

    pub fn refresh_adapters(&self) -> Vec<AdapterInfo> {
        let (list, fixed) = self.list_adapters();
        if fixed {
            // Files placed or replaced meanwhile: a stack started without
            // them keeps running the ROM code (v1 OnOpenFirmware)
            tracing::info!("firmware files are there now");
            self.restart_for_firmware();
        }
        list
    }

    /// The adapters anew, published; true if an adapter's firmware is there
    /// now that was missing or invalid
    fn list_adapters(&self) -> (Vec<AdapterInfo>, bool) {
        if !cfg!(windows) && follow_adapters(&self.service) {
            self.publish(Event::Settings(Box::new(to_ipc_settings(&self.service.settings()))));
        }
        let mut in_use = self.service.adapters_in_use();
        in_use.extend(self.workers.active_adapter_ids());
        let (list, hung) = adapter_infos(&self.config_dir(), &self.service.settings(), Some(&in_use));
        // Listing takes a while: the state it is put into is the one now (a
        // stack may have opened its adapter meanwhile)
        let (_, s) = self.snapshot();
        let change = firmware_change(&s.adapter.adapters, &list);
        warn_invalid_firmware(&change.invalid);
        let le_audio = le_audio_now(self.service.le_audio_supported(), &list);
        let other_radio = other_radio(&list);
        let near_receiver = near_receiver(&list);
        // What the new list tells about the adapter in use
        let active = s
            .adapter
            .active
            .as_ref()
            .map(|a| active_adapter(a.vid, a.pid, s.adapter.active_instance.as_deref(), &list));
        self.publish(Event::Adapter(AdapterState {
            adapters: list.clone(),
            le_audio,
            other_radio,
            hung,
            active,
            recorded_drivers: crate::driver::recorded_count(&self.config_dir()),
            near_receiver,
            ..s.adapter
        }));
        (list, change.fixed)
    }

    /// The chip or firmware setting changed: the firmware state anew, and a
    /// stack that loads the firmware again (v1 reset_btstack)
    fn reload_adapter(&self) {
        self.list_adapters();
        self.restart_for_firmware();
    }

    /// A stack that loads the firmware again: stopped now when idle, else
    /// at its next use
    fn restart_for_firmware(&self) {
        let (_, s) = self.snapshot();
        let idle = !s.scanning && matches!(s.stream.state, StreamState::Idle | StreamState::Error);
        if self.service.reload_adapter(idle) {
            tracing::info!("adapter settings changed: Bluetooth stopped, it starts again at the next use");
            self.publish(Event::Adapter(AdapterState {
                status: AdapterStatus::Stopped,
                error: None,
                le_audio: le_audio_now(self.service.le_audio_supported(), &s.adapter.adapters),
                rom_firmware: false,
                ..s.adapter
            }));
        } else {
            tracing::info!("adapter settings changed: Bluetooth restarts at its next use");
        }
    }

    /// An adapter's driver changed (and the stack was released for it): the
    /// stack's error from before ("no adapter on WinUSB") is out of date,
    /// the next use tries again
    /// The step a driver change is at (the core watches the helper's
    /// `--progress` file while it runs): the window's dialog shows it; None
    /// clears it
    pub fn publish_driver_stage(&self, stage: Option<ipc::DriverStage>) {
        let (_, s) = self.snapshot();
        if s.adapter.driver_stage != stage {
            self.publish(Event::Adapter(AdapterState { driver_stage: stage, ..s.adapter }));
        }
    }

    pub fn driver_changed(&self) {
        let (_, s) = self.snapshot();
        if s.adapter.status == AdapterStatus::Error {
            self.publish(Event::Adapter(AdapterState { status: AdapterStatus::Stopped, error: None, ..s.adapter }));
        }
        if s.stream.state == StreamState::Error && kikulink_core::is_start_error(&s.stream.message.key) {
            self.publish(Event::Stream(StreamStatus {
                message: Msg::new("status.ready"),
                profile: s.stream.profile,
                ..StreamStatus::default()
            }));
        }
    }

    /// Resolves Windows' default output when a session reaches Idle/Error:
    /// preserves a manual output choice made meanwhile, otherwise switches to
    /// `Settings::fallback_output_id` on disconnect or restores `hold.restore`.
    fn finish_disconnect_output(&self, disconnect: bool, baseline: Option<&str>) {
        let hold = self.service.take_disconnect_default_hold();
        let s = self.service.settings();
        if hold.is_none() && (!disconnect || s.fallback_output_id.is_empty()) {
            return;
        }
        let current = session_host::devices::default_render_device();
        match disconnect_output_action(disconnect, &s.fallback_output_id, hold, baseline, current.as_deref()) {
            DisconnectOutputAction::KeepManual { clear_hold } => {
                tracing::debug!("headphones disconnected: keeping user-selected default output");
                if clear_hold {
                    session_host::default_device::clear_render_hold();
                }
            }
            DisconnectOutputAction::SwitchFallback { to, fallback_restore } => {
                let name = &s.fallback_output_name;
                match session_host::default_device::switch_render_default(&to, None) {
                    Ok(()) => tracing::info!("headphones disconnected: output switched to {name:?}"),
                    Err(e) => {
                        tracing::warn!("headphones disconnected: could not switch the output to {name:?}: {e}");
                        if let Some(restore) = fallback_restore
                            && let Err(re) = session_host::default_device::restore_render_default(&restore)
                        {
                            tracing::warn!("could not restore the default output device: {re}");
                        }
                    }
                }
            }
            DisconnectOutputAction::Restore(restore) => {
                if let Err(e) = session_host::default_device::restore_render_default(&restore) {
                    tracing::warn!("could not restore the default output device: {e}");
                }
            }
            DisconnectOutputAction::None => {}
        }
    }

    /// Starts streaming a profile (tray and UI)
    pub fn start_profile(&self, name: &str) -> Result<(), ErrorInfo> {
        self.start_profile_as(name, true, false)
    }

    /// [`CoreState::start_profile`]; `remember`: the profile is the one the
    /// next start of the app connects
    fn load_profile_for_start(&self, name: &str) -> Result<(Vec<CoreProfile>, CoreProfile), ErrorInfo> {
        let dir = self.config_dir();
        let list = {
            let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
            profiles::load(&dir)
        };
        let Some(p) = list.iter().find(|p| p.name == name).cloned() else {
            let saved: Vec<String> = list.iter().map(|p| kikulink_core::diag::quoted(&p.name)).collect();
            tracing::warn!(
                "stream.start: profile {} not found among {} saved profile(s): [{}]",
                kikulink_core::diag::quoted(name),
                list.len(),
                saved.join(", ")
            );
            return Err(err("profile.not_found", "error.profile_not_found"));
        };
        Ok((list, p))
    }

    fn start_profile_as(&self, name: &str, remember: bool, silent_resume: bool) -> Result<(), ErrorInfo> {
        let settings = self.service.settings();
        let (_, p) = self.load_profile_for_start(name)?;
        let p = &p;
        // Both modes on an adapter known to have no LE Audio: the device's
        // classic side at once, not after the LE Audio attempt times out
        if p.le_audio
            && !p.hearing_aid
            && self.snapshot().1.adapter.le_audio == Some(false)
            && let Some(classic) = self.other_mode_of(name)
        {
            tracing::info!(
                "both modes: the adapter has no LE Audio; {} connects over classic ({})",
                kikulink_core::diag::quoted(name),
                kikulink_core::diag::quoted(&classic)
            );
            return self.start_profile_as(&classic, remember, silent_resume);
        }
        // Auto-select for every device: Auto in the device's order, whatever
        // codec the profile chose
        let auto = (settings.auto_codec && !p.le_audio).then(|| p.as_auto());
        if auto.is_some() && p.codec != "auto" {
            tracing::debug!(
                "profile {}: codec {} chosen, Auto-select streams Auto",
                kikulink_core::diag::quoted(&p.name),
                p.codec
            );
        }
        let mut req = auto
            .as_ref()
            .unwrap_or(p)
            .to_request(settings.legacy_max_media_payload())
            .map_err(|_| err("profile.invalid_address", "error.invalid_address"))?;
        req.developer_codecs = settings.developer_codecs();
        req.source = settings.source_in_force(req.source);
        req.volume_sync = effective_volume_sync(settings.volume_sync, req.volume_sync);
        req.mute_output = settings.mutes_output();
        req.set_sbc_frame(settings.sbc_frame(req.sbc_frame()));
        req.max_media_payload = settings.media_payload_limit(req.max_media_payload);
        req.silent_resume = silent_resume;
        if auto.is_some() && settings.debug_mode {
            req.codec_values = p.all_codec_values();
        }
        // Headset mode: on only with an output chosen
        let headset_mic = headset_mic_in_force(p, settings.debug_mode);
        if headset_mic.is_on() {
            tracing::debug!(
                "profile {}: headset microphone ({}) to {}",
                kikulink_core::diag::quoted(&p.name),
                headset_mic.as_str(),
                kikulink_core::diag::quoted(&p.mic_device_name)
            );
        }
        // Classic devices: the session switches to the voice link once
        // streaming, and refuses (a status message) an output that would
        // feed the capture (voice.rs); LE Audio: the LE session asks for the
        // conversational configuration and renders the microphone, with the
        // same refusal (le_stream.rs)
        set_headset_mic(&mut req, headset_mic, &p.mic_device_id, p.mic_auto_ignore_in_force());
        // The microphone's codec chosen, as the codec: only with Auto-select off
        set_mic_codec(&mut req, p, settings.auto_codec);
        self.set_active_profile_as(Some(name.to_string()), remember);
        // A shutdown before Disconnect: the next start connects it again
        self.remember_session(true);
        self.begin_stream(req, Some(name.to_string()));
        Ok(())
    }

    /// Starts streaming without a profile (stream.start_custom)
    pub fn start_custom(&self, c: &CustomStream) -> Result<(), ErrorInfo> {
        let settings = self.service.settings();
        let mut req = custom_request(c, settings.legacy_max_media_payload())?;
        req.developer_codecs = settings.developer_codecs();
        req.mute_output = settings.mutes_output();
        tracing::info!("custom stream to {}: codec {}, source {}", c.device, c.codec, req.source);
        self.begin_stream(req, None);
        Ok(())
    }

    /// The earbud shift and Mono of Tools > TWS back at 0 and off, in
    /// the stream's info too
    fn end_channel_shift(&self) {
        pipeline::le::set_channel_shift(0);
        pipeline::le::set_channel_balance(0);
        pipeline::le::set_mono(false);
        // The classic side too (the TWS mixer's by-ear levels and delays), and
        // the next stream starts a fresh mode
        matrix_mix::forget_tws_mode();
        let mut stream = self.with_snapshot(|s| s.stream.clone());
        if let Some(le) = stream.info.as_mut().and_then(|i| i.le.as_mut())
            && (le.channel_shift_us != 0 || le.channel_balance_mdb != 0 || le.mono)
        {
            tracing::debug!("Tools > TWS off: the earbud shift, balance and Mono end");
            (le.channel_shift_us, le.channel_balance_mdb, le.mono) = (0, 0, false);
            self.publish(Event::Stream(stream));
        }
    }

    /// Classic surround's second adapter: the Auracast assistant's, not
    /// this core's own
    fn classic_adapter(&self) -> Result<String, ErrorInfo> {
        let s = self.service.settings();
        let adapter = s.auracast_assist_adapter_id.trim().to_string();
        if adapter.is_empty() || adapter.eq_ignore_ascii_case(s.adapter_id.trim()) {
            return Err(err("classic.no_adapter", "error.classic_no_adapter"));
        }
        Ok(adapter)
    }

    /// classic.start: the rear on the second adapter's core, then the front
    /// here, each a stream to its left speaker with its right one as the
    /// TWS pair's second
    async fn classic_start(
        self: &Arc<Self>,
        config: ipc::ClassicConfig,
        source: &str,
        source_id: Option<String>,
        source_name: Option<String>,
        volume: Option<u8>,
    ) -> Result<(), ErrorInfo> {
        const METHOD: &str = "classic.start";
        let addr = |v: &[String], i: usize| -> Result<String, ErrorInfo> {
            v.get(i)
                .map(|a| a.trim().to_uppercase())
                .filter(|a| bt_api::parse_addr(a).is_some())
                .ok_or_else(|| bad_request("classic.devices", METHOD, "a speaker is not chosen".into()))
        };
        // A stereo side has one device (its left one's)
        let fl = addr(&config.front, 0)?;
        let fr = if config.front_stereo { None } else { Some(addr(&config.front, 1)?) };
        let rl = addr(&config.rear, 0)?;
        let rr = if config.rear_stereo { None } else { Some(addr(&config.rear, 1)?) };
        let here = config.rear_here();
        // The Auracast tab's sources as a stream's: a render device's loopback
        let source = match source.trim() {
            "output" | "virtual" => "virtual",
            "loopback" | "" => "loopback",
            "tone" => "tone",
            other => return Err(bad_request("stream.bad_source", METHOD, format!("\"{other}\""))),
        }
        .to_string();
        let src = ClassicSource { source, source_id, source_name };
        let dir = self.config_dir();
        crate::classic::save_config(&dir, &config);
        *self.classic_source.lock().unwrap_or_else(|e| e.into_inner()) = Some(src.clone());
        // Each pair's codec: the left speaker's stream and its second
        let (front_codec, rear_codec) = (config.front_codec().to_string(), config.rear_codec().to_string());
        let kind_of = |key: &str| -> Result<Option<codec::CodecKind>, ErrorInfo> {
            if key.eq_ignore_ascii_case("auto") {
                return Ok(None);
            }
            codec::CodecKind::from_key(key)
                .map(Some)
                .ok_or_else(|| bad_request("stream.bad_codec", METHOD, format!("\"{key}\"")))
        };
        let front_kind = kind_of(&front_codec)?;
        let rear_kind = kind_of(&rear_codec)?;
        tracing::info!(
            "classic surround: starting: front {}, rear {}{}",
            if fr.is_some() { "two speakers" } else { "one stereo device" },
            if rr.is_some() { "two speakers" } else { "one stereo device" },
            if here { " on this adapter" } else { " on the second adapter, first" }
        );
        let rl_addr = bt_api::parse_addr(&rl).expect("checked");
        kikulink_core::multi_out::set_classic_rear(here.then_some(rl_addr));
        if !here {
            let adapter = self.classic_adapter()?;
            self.classic.wake(&dir, &adapter).map_err(|e| classic_error(&e))?;
            self.classic_rear_limit().await;
            self.classic_rear_up(&config, &rl, rr.as_deref(), &rear_codec, &src).await?;
        }
        // The front here: a stream before ends (its speaker may be the
        // pair's second)
        self.classic_front_stop().await;
        matrix_mix::set_classic_part(pipeline::mix::StereoPart::PairFront);
        let fr_addr = fr.as_deref().and_then(bt_api::parse_addr);
        let keep = |a: [u8; 6]| Some(a) == fr_addr || (here && a == rl_addr);
        for o in self.service.outputs_status() {
            if !keep(o.addr) {
                self.service.outputs_remove(o.addr);
            }
        }
        self.service.outputs_allow();
        if let Some(fr_addr) = fr_addr {
            if !self.service.outputs_status().iter().any(|o| o.addr == fr_addr && o.tws.is_some()) {
                self.service.outputs_remove(fr_addr);
                self.service
                    .outputs_add(fr_addr, String::new(), true)
                    .map_err(|e| bad_request("classic.devices", METHOD, format!("the front right speaker: {e}")))?;
            }
            self.service.outputs_codec(fr_addr, front_kind);
            self.service.outputs_pair(Some(false), Some(false), Some(config.front_shift_us), Some(false));
        }
        // The rear's stereo device as a second stream of this adapter
        if here {
            self.service.outputs_codec(rl_addr, rear_kind);
            if !self.service.outputs_status().iter().any(|o| o.addr == rl_addr) {
                self.service
                    .outputs_add(rl_addr, String::new(), false)
                    .map_err(|e| bad_request("classic.devices", METHOD, format!("the rear: {e}")))?;
            }
        }
        self.start_custom(&classic_front_start(&fl, &front_codec, &src, !config.master_windows_off))?;
        self.classic.set_on(true);
        // Start the four together, and Windows, at the master slider's level,
        // then the bidirectional sync takes over (like Auracast). FL carries
        // the Windows volume (its stream's volume_sync), so setting FL to the
        // master sets Windows to it. The slider's level is not in force yet:
        // the front connects on its own thread and reports its own volume
        // first, so wait for it to stream and report, then move the four from
        // what FL plays at (not the published master, which would be a no-op).
        // A device without absolute volume never reports one, so fall back to
        // setting the master directly after a few seconds of streaming.
        if let Some(master) = volume {
            let me = self.clone();
            tokio::spawn(async move {
                let mut streamed = 0u32;
                for _ in 0..300 {
                    if !me.classic.is_on() {
                        return;
                    }
                    if me.service.state() == kikulink_core::StreamState::Streaming {
                        if let Some(fl) = me.classic_volumes().await[0] {
                            // Measure from FL's real volume, not the slider
                            me.classic_vol.lock().unwrap_or_else(|e| e.into_inner()).master = Some(fl);
                            me.classic_volume_all(master).await;
                            return;
                        }
                        streamed += 1;
                        if streamed >= 30 {
                            me.classic_volume_all(master).await;
                            return;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
        }
        self.classic_watch_volumes();
        self.classic_clear_levels();
        Ok(())
    }

    /// Classic surround: the volume limit set here holds the second adapter's
    /// speakers too, whose core has settings of its own
    async fn classic_rear_limit(&self) {
        let limit = self.service.settings().volume_limit;
        let sent = async {
            let snap = self.classic.call(Method::StateSnapshot).await?;
            let mut settings: Settings = serde_json::from_value(snap["settings"].clone()).map_err(|e| e.to_string())?;
            if settings.volume_limit != limit {
                settings.volume_limit = limit;
                self.classic.call(Method::SettingsSet { settings: Box::new(settings) }).await?;
            }
            Ok::<(), String>(())
        };
        if let Err(e) = sent.await {
            tracing::warn!("classic surround: the volume limit did not reach the second adapter's core: {e}");
        }
    }

    /// Classic surround: the rear on the second adapter's core: the mixer,
    /// its pair's second (none: one stereo device), its stream
    async fn classic_rear_up(
        &self,
        config: &ipc::ClassicConfig,
        rl: &str,
        rr: Option<&str>,
        rear_codec: &str,
        src: &ClassicSource,
    ) -> Result<(), ErrorInfo> {
        let dir = self.config_dir();
        // The rear: the mixer, its pair, its stream
        let mix = matrix_mix::state(Target::Auracast, &dir, None, Some(true), None).mix;
        let rear_calls = async {
            // A stream there already (pairing a speaker in its window
            // starts one): it ends, its speaker may be the pair's second
            let snap = self.classic.call(Method::StateSnapshot).await?;
            if snap["stream"]["state"].as_str().is_some_and(|s| s != "idle") {
                tracing::info!("classic surround: the rear's stream there before ends");
                self.classic.call(Method::StreamStop).await?;
                for _ in 0..50 {
                    let snap = self.classic.call(Method::StateSnapshot).await?;
                    if snap["stream"]["state"].as_str() == Some("idle") {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            self.classic.call(Method::AuracastMixSet { mix, channels: None, rear: Some(true), sub: None }).await?;
            let Some(rr) = rr.map(str::to_string) else {
                // One stereo device: no pair's second there
                let none = Method::OutputsTws { swap: None, mono: None, shift_us: None, linked: None };
                let list = self.classic.call(none).await?;
                for o in list.as_array().into_iter().flatten() {
                    if let Some(a) = o["address"].as_str() {
                        self.classic.call(Method::OutputsRemove { address: a.to_string() }).await?;
                    }
                }
                return self.classic.call(classic_rear_start(rl, rear_codec, src)).await;
            };
            if let Err(e) = self.classic.call(Method::OutputsAdd { address: rr.clone(), tws: true }).await {
                if e != "outputs.tws" && e != "outputs.full" {
                    return Err(e);
                }
                // Another pair there before: it goes
                let none = Method::OutputsTws { swap: None, mono: None, shift_us: None, linked: None };
                let list = self.classic.call(none).await?;
                for o in list.as_array().into_iter().flatten() {
                    if let Some(a) = o["address"].as_str().filter(|a| !a.eq_ignore_ascii_case(&rr)) {
                        self.classic.call(Method::OutputsRemove { address: a.to_string() }).await?;
                    }
                }
                self.classic.call(Method::OutputsAdd { address: rr.clone(), tws: true }).await?;
            }
            let shift = Some(config.rear_shift_us);
            self.classic
                .call(Method::OutputsTws { swap: Some(false), mono: Some(false), shift_us: shift, linked: Some(false) })
                .await?;
            self.classic.call(classic_rear_start(rl, rear_codec, src)).await
        };
        if let Err(e) = rear_calls.await {
            tracing::warn!("classic surround: the rear did not start: {e}");
            return Err(classic_error(&e));
        }
        Ok(())
    }

    /// Classic surround: the mixer's levels of the four back at 0 dB (an
    /// older build set them; each speaker's level is its volume now)
    fn classic_clear_levels(self: &Arc<Self>) {
        let dir = self.config_dir();
        let mut mix = matrix_mix::state(Target::Auracast, &dir, None, Some(true), None).mix;
        // A stereo side's levels are its channels' volumes: they stay
        let config = crate::classic::load_config(&dir);
        let cleared = |i: usize| !(if i < 2 { config.front_stereo } else { config.rear_stereo });
        // Each pair's delays as its kind and shift say
        let delays = classic_pair_delays(&mut mix.delay_ms, &config);
        if !delays && mix.out_db.iter().take(4).enumerate().all(|(i, d)| *d == 0.0 || !cleared(i)) {
            return;
        }
        tracing::info!("classic surround: the mixer's levels {:?} back at 0 dB", &mix.out_db);
        for (i, d) in mix.out_db.iter_mut().take(4).enumerate() {
            if cleared(i) {
                *d = 0.0;
            }
        }
        if let Err(e) = matrix_mix::set(Target::Auracast, &dir, &mix) {
            tracing::warn!("classic surround: the mixer's levels: {e}");
            return;
        }
        if crate::classic::load_config(&dir).rear_here() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let m = Method::AuracastMixSet { mix, channels: None, rear: Some(true), sub: None };
            if let Err(e) = me.classic.call(m).await {
                tracing::warn!("classic surround: the rear's mixer levels: {e}");
            }
        });
    }

    /// Classic surround: the four speakers' volumes (0..127) as known
    async fn classic_volumes(&self) -> [Option<u8>; 4] {
        let config = crate::classic::load_config(&self.config_dir());
        let addr = |v: &[String], i: usize| v.get(i).map(|a| a.trim().to_string()).unwrap_or_default();
        let fl = self.service.host().and_then(|h| h.remote_volume());
        let output = |a: &str| {
            let a = bt_api::parse_addr(a)?;
            self.service.outputs_status().into_iter().find(|o| o.addr == a).and_then(|o| o.volume)
        };
        let fr = if config.front_stereo { None } else { output(&addr(&config.front, 1)) };
        if config.rear_here() {
            return self.classic_stereo_channels(&config, [fl, fr, output(&addr(&config.rear, 0)), None]);
        }
        let (mut rl, mut rr) = (None, None);
        if let Ok(snap) = self.classic.call(Method::StateSnapshot).await {
            let num = |v: &Value| v.as_u64().and_then(|b| u8::try_from(b).ok());
            rl = num(&snap["stream"]["volume"]);
            let rr_addr = addr(&config.rear, 1);
            rr = snap["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(&rr_addr)))
                .and_then(|o| num(&o["volume"]))
                .filter(|_| !config.rear_stereo);
        }
        self.classic_stereo_channels(&config, [fl, fr, rl, rr])
    }

    /// A stereo side's two channels from its device's volume and the
    /// mixer's levels of the two
    fn classic_stereo_channels(&self, config: &ipc::ClassicConfig, mut v: [Option<u8>; 4]) -> [Option<u8>; 4] {
        if !config.front_stereo && !config.rear_stereo {
            return v;
        }
        let mix = matrix_mix::state(Target::Auracast, &self.config_dir(), None, Some(true), None).mix;
        let db = |i: usize| mix.out_db.get(i).copied().unwrap_or(0.0);
        for (first, stereo) in [(0, config.front_stereo), (2, config.rear_stereo)] {
            if let Some(device) = v[first].filter(|_| stereo) {
                let [l, r] = stereo_channels(device, [db(first), db(first + 1)]);
                v[first] = Some(l);
                v[first + 1] = Some(r);
            }
        }
        v
    }

    /// Classic surround: the mixer's levels of some lanes (dB), saved and
    /// sent to the rear's core when it plays there
    async fn classic_set_levels(&self, levels: &[(usize, f32)]) {
        let dir = self.config_dir();
        let mut mix = matrix_mix::state(Target::Auracast, &dir, None, Some(true), None).mix;
        mix.out_db.resize(4.max(mix.out_db.len()), 0.0);
        if levels.iter().all(|(i, db)| (mix.out_db[*i] - db).abs() < 0.01) {
            return;
        }
        for (i, db) in levels {
            mix.out_db[*i] = *db;
        }
        if let Err(e) = matrix_mix::set(Target::Auracast, &dir, &mix) {
            tracing::warn!("classic surround: the mixer's levels: {e}");
            return;
        }
        if self.classic.is_on() && !crate::classic::load_config(&dir).rear_here() {
            let m = Method::AuracastMixSet { mix, channels: None, rear: Some(true), sub: None };
            if let Err(e) = self.classic.call(m).await {
                tracing::debug!("classic surround: the rear's mixer levels: {e}");
            }
        }
    }

    /// Classic surround: one speaker's volume (0..127), held from the main
    /// speaker's following for a moment (its own report comes later); within
    /// the volume limit
    async fn classic_set_volume(&self, i: usize, volume: u8) {
        let config = crate::classic::load_config(&self.config_dir());
        // The same range the poll keeps (classic_watch_volumes): with a main
        // speaker, or Windows carried while on, each stays 1..99 %. Otherwise
        // the poll would re-send a speaker stuck at 0 or 127 every tick.
        let kept_in_range = config.main_speaker().is_some() || !config.master_windows_off;
        let volume = volume_limit::held(classic_in_range(volume, kept_in_range));
        {
            let mut w = self.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
            if i < 4 {
                w.set(i, volume, Instant::now());
            }
        }
        // A stereo side's channel: the device at the louder one's volume,
        // the quieter one turned down in the mixer
        let first = i & !1;
        let stereo = if first == 0 { config.front_stereo } else { config.rear_stereo };
        if stereo && i < 4 {
            let now = self.classic_volumes().await;
            let mut v = [now[first].unwrap_or(volume), now[first + 1].unwrap_or(volume)];
            // The other channel as set a moment ago (its device's report
            // comes later)
            {
                let w = self.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
                for (k, c) in v.iter_mut().enumerate() {
                    if let Some(set) = w.seen[first + k].filter(|_| Instant::now() < w.quiet_until[first + k]) {
                        *c = set;
                    }
                }
            }
            v[i - first] = volume;
            let (device, db) = stereo_split(v);
            self.classic_set_levels(&[(first, db[0]), (first + 1, db[1])]).await;
            {
                let mut w = self.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
                w.set(first, v[0], Instant::now());
                w.set(first + 1, v[1], Instant::now());
            }
            self.classic_send_volume(&config, first, device).await;
            return;
        }
        self.classic_send_volume(&config, i, volume).await;
    }

    /// One device's volume (0..127) sent: speaker `i`'s
    async fn classic_send_volume(&self, config: &ipc::ClassicConfig, i: usize, volume: u8) {
        let addr = |v: &[String], i: usize| v.get(i).map(|a| a.trim().to_uppercase()).unwrap_or_default();
        let r = match i {
            0 => {
                self.request_volume(volume);
                Ok(Value::Null)
            }
            // A stereo side's right speaker is its left one
            1 | 3 if !config.has_speaker(i) => Ok(Value::Null),
            1 => {
                if let Some(a) = bt_api::parse_addr(&addr(&config.front, 1)) {
                    self.service.outputs_volume(a, volume);
                }
                Ok(Value::Null)
            }
            2 if config.rear_here() => {
                if let Some(a) = bt_api::parse_addr(&addr(&config.rear, 0)) {
                    self.service.outputs_volume(a, volume);
                }
                Ok(Value::Null)
            }
            2 => self.classic.call(Method::StreamSetVolume { volume }).await,
            3 => self.classic.call(Method::OutputsVolume { address: addr(&config.rear, 1), volume }).await,
            _ => Ok(Value::Null),
        };
        if let Err(e) = r {
            tracing::debug!("classic surround: speaker {i}'s volume: {e}");
        }
    }

    /// Classic surround: the four together to `volume`: each moves by as
    /// much as they do (their differences kept)
    async fn classic_volume_all(&self, volume: u8) {
        let volume = volume_limit::held(volume);
        let now = self.classic_volumes().await;
        let was = {
            let mut w = self.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
            let was = w.master.or(now[0]).unwrap_or(volume);
            w.master = Some(volume);
            was
        };
        self.classic_publish_master(volume);
        let by = i16::from(volume) - i16::from(was);
        tracing::info!("classic surround: master slider {was} -> {volume} (by {by}); now {now:?}");
        for (i, v) in now.iter().enumerate() {
            let target = v.map_or(volume, |v| (i16::from(v) + by).clamp(0, 127) as u8);
            if *v != Some(target) {
                self.classic_set_volume(i, target).await;
            }
        }
    }

    /// Classic surround: the four together as the stream's volume shown
    fn classic_publish_master(&self, volume: u8) {
        let mut stream = self.with_snapshot(|s| s.stream.clone());
        if stream.volume != Some(volume) {
            stream.volume = Some(volume);
            self.publish(Event::Stream(stream));
        }
    }

    /// Classic surround: while on, a change of the main speaker's volume
    /// (its buttons, Windows') moves the others' by as much
    fn classic_watch_volumes(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            // The four together start at the stream's volume shown
            let master = me.with_snapshot(|s| s.stream.volume);
            *me.classic_vol.lock().unwrap_or_else(|e| e.into_inner()) = ClassicVolumes { master, ..Default::default() };
            // Diagnostic: the four channels and the master as the poll sees
            // them, logged only when they change (issue: master syncs poorly)
            let mut logged: Option<([Option<u8>; 4], Option<u8>)> = None;
            while me.classic.is_on() {
                tokio::time::sleep(CLASSIC_VOLUME_POLL).await;
                let now = me.classic_volumes().await;
                // The four together: from FL's until set, shown again after
                // a stream (re)start cleared it
                let (now, master) = {
                    let mut w = me.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
                    let now = w.hold(now, volume_limit::limit_level(), Instant::now());
                    if w.master.is_none() {
                        w.master = now[0];
                    }
                    (now, w.master)
                };
                if let Some(v) = master {
                    me.classic_publish_master(v);
                }
                let config = crate::classic::load_config(&me.config_dir());
                let main = config.main_speaker();
                // The four together follow the Windows volume unless turned
                // off: FL carries it (its stream's volume_sync), so FL's own
                // changes move the others as a main speaker's do. When FL is
                // already the main speaker that path handles it.
                let windows_carrier = (!config.master_windows_off && main != Some(0)).then_some(0usize);
                let snapshot = (now, master);
                if logged != Some(snapshot) {
                    logged = Some(snapshot);
                    tracing::info!(
                        "classic surround volumes: now {now:?} master {master:?} main {main:?} win_carrier {windows_carrier:?}"
                    );
                }
                let moved = {
                    let mut w = me.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
                    let moved = w.read(now, [main, windows_carrier], Instant::now());
                    moved.map(|(m, by)| (m, by, w.seen))
                };
                let Some((m, by, seen)) = moved else {
                    // With a main speaker each is kept within 1..99 %: one
                    // at 0 or 100 % could not step that way any more
                    for (i, v) in now.iter().enumerate() {
                        let quiet = me.classic_vol.lock().unwrap_or_else(|e| e.into_inner()).quiet_until[i];
                        if let Some(v) = *v
                            && Instant::now() >= quiet
                            && classic_in_range(v, main.is_some() || windows_carrier.is_some()) != v
                        {
                            me.classic_set_volume(i, v).await;
                        }
                    }
                    continue;
                };
                tracing::info!("classic surround: the main volume moved by {by}: the others follow");
                let master = {
                    let mut w = me.classic_vol.lock().unwrap_or_else(|e| e.into_inner());
                    let master = w.master.or(seen[0]).map(|v| (i16::from(v) + by).clamp(0, 127) as u8);
                    let master = master.map(volume_limit::held);
                    w.master = master;
                    master
                };
                if let Some(v) = master {
                    me.classic_publish_master(v);
                }
                for (i, v) in seen.iter().enumerate() {
                    if i == m {
                        continue;
                    }
                    if let Some(v) = v {
                        let target = (i16::from(*v) + by).clamp(0, 127) as u8;
                        if target != *v {
                            me.classic_set_volume(i, target).await;
                        }
                    }
                }
            }
        });
    }

    /// Classic surround: the stream here ends (if any), waited for
    async fn classic_front_stop(&self) {
        if self.service.state() == kikulink_core::StreamState::Idle {
            return;
        }
        tracing::info!("classic surround: the stream here ends");
        self.stop();
        for _ in 0..50 {
            if self.service.state() == kikulink_core::StreamState::Idle {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Classic surround: the rear core's stream ends (if any), waited for
    async fn classic_rear_stop(&self) -> Result<(), String> {
        let snap = self.classic.call(Method::StateSnapshot).await?;
        if snap["stream"]["state"].as_str().is_none_or(|s| s == "idle") {
            return Ok(());
        }
        self.classic.call(Method::StreamStop).await?;
        for _ in 0..50 {
            let snap = self.classic.call(Method::StateSnapshot).await?;
            if snap["stream"]["state"].as_str() == Some("idle") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    /// Classic surround: one pair's stream starts again (its left speaker
    /// with the pair's codec; the right one, added, follows); the other
    /// pair plays on
    async fn classic_restart_pair(&self, rear: bool) -> Result<(), ErrorInfo> {
        const METHOD: &str = "classic.restart";
        if !self.classic.is_on() {
            return Ok(());
        }
        let src = self.classic_source.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let src = src.ok_or_else(|| bad_request("classic.off", METHOD, "classic surround is not on".into()))?;
        let config = crate::classic::load_config(&self.config_dir());
        let left = |v: &[String]| v.first().map(|a| a.trim().to_uppercase()).unwrap_or_default();
        tracing::info!("classic surround: the {} pair starts again", if rear { "rear" } else { "front" });
        if rear && config.rear_here() {
            // The rear's stereo device: its output here again
            let addr = bt_api::parse_addr(&left(&config.rear))
                .ok_or_else(|| bad_request("classic.devices", METHOD, "no RL".into()))?;
            let kind = codec::CodecKind::from_key(config.rear_codec());
            self.service.outputs_remove(addr);
            self.service.outputs_codec(addr, kind);
            self.service
                .outputs_add(addr, String::new(), false)
                .map_err(|e| bad_request("classic.devices", METHOD, e.to_string()))?;
        } else if rear {
            let start = classic_rear_start(&left(&config.rear), config.rear_codec(), &src);
            let r = async {
                self.classic_rear_stop().await?;
                self.classic.call(start).await
            };
            r.await.map_err(|e| classic_error(&e))?;
        } else {
            self.classic_front_stop().await;
            self.start_custom(&classic_front_start(
                &left(&config.front),
                config.front_codec(),
                &src,
                !config.master_windows_off,
            ))?;
        }
        Ok(())
    }

    /// classic.reconnect: a left speaker's stream starts again, a right
    /// one is added to its pair again (its shift as kept)
    async fn classic_reconnect(&self, speaker: u8) -> Result<(), ErrorInfo> {
        const METHOD: &str = "classic.reconnect";
        if !self.classic.is_on() {
            return Err(bad_request("classic.off", METHOD, "classic surround is not on".into()));
        }
        let config = crate::classic::load_config(&self.config_dir());
        let right = |v: &[String]| v.get(1).map(|a| a.trim().to_uppercase()).unwrap_or_default();
        tracing::info!("classic surround: speaker {speaker} connects again");
        match speaker {
            0 => self.classic_restart_pair(false).await,
            2 => self.classic_restart_pair(true).await,
            // A stereo side's right speaker is its left one
            1 | 3 if !config.has_speaker(usize::from(speaker)) => self.classic_restart_pair(speaker == 3).await,
            1 => {
                let fr = right(&config.front);
                let addr =
                    bt_api::parse_addr(&fr).ok_or_else(|| bad_request("classic.devices", METHOD, "no FR".into()))?;
                self.service.outputs_remove(addr);
                self.service
                    .outputs_add(addr, String::new(), true)
                    .map_err(|e| bad_request("classic.devices", METHOD, e.to_string()))?;
                self.service.outputs_pair(Some(false), Some(false), Some(config.front_shift_us), Some(false));
                Ok(())
            }
            3 => {
                let rr = right(&config.rear);
                let calls = async {
                    self.classic.call(Method::OutputsRemove { address: rr.clone() }).await?;
                    self.classic.call(Method::OutputsAdd { address: rr.clone(), tws: true }).await?;
                    let shift = Some(config.rear_shift_us);
                    let pair = Method::OutputsTws {
                        swap: Some(false),
                        mono: Some(false),
                        shift_us: shift,
                        linked: Some(false),
                    };
                    self.classic.call(pair).await
                };
                calls.await.map(|_| ()).map_err(|e| classic_error(&e))
            }
            _ => Err(bad_request("classic.devices", METHOD, format!("no speaker {speaker}"))),
        }
    }

    /// classic.measure: the clicks here (FL FR) and on the second adapter's
    /// core (RL RR), the microphone recorded; none: all of it ends
    async fn classic_measure(&self, mic: Option<String>) -> Result<(), ErrorInfo> {
        const METHOD: &str = "classic.measure";
        let old = self.classic_measure.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(m) = old {
            m.stop();
        }
        pipeline::clicks::set(None);
        pipeline::clicks::set_rear(None);
        // The speakers may sleep on the capture's silence again once the
        // measurement's signal stops (set true below when it starts)
        self.service.stats().measuring.store(false, std::sync::atomic::Ordering::Release);
        let config = crate::classic::load_config(&self.config_dir());
        let here = config.rear_here();
        let off = Method::ClassicClicks { epoch_us: None, left: 2, right: 3 };
        let Some(mic) = mic.filter(|m| !m.trim().is_empty()) else {
            // Whether or not it plays now: a stream started there later
            // would click
            if here {
                tracing::info!("classic surround: measurement stopped");
                return Ok(());
            }
            if let Err(e) = self.classic.call(off).await {
                tracing::debug!("classic surround: the rear's clicks not stopped: {e}");
            }
            tracing::info!("classic surround: measurement stopped");
            return Ok(());
        };
        if !self.classic.is_on() {
            return Err(bad_request("classic.off", METHOD, "classic surround is not on".into()));
        }
        use kikulink_core::classic_measure::{Measurement, schedule};
        let epoch = Measurement::epoch_now();
        let csv = kikulink_core::paths::log_dir(&self.config_dir()).join(format!("classic-measure-{epoch}.csv"));
        let m =
            Measurement::start(&mic, epoch, Some(csv.clone())).map_err(|e| bad_request("classic.mic", METHOD, e))?;
        if here {
            // The rear's stereo device plays from here too
            pipeline::clicks::set_rear(Some(schedule(epoch, 2, 3)));
        } else {
            let rear = Method::ClassicClicks { epoch_us: Some(epoch.to_string()), left: 2, right: 3 };
            if let Err(e) = self.classic.call(rear).await {
                m.stop();
                return Err(classic_error(&e));
            }
        }
        pipeline::clicks::set(Some(schedule(epoch, 0, 1)));
        // Hold the AVRCP playback status "playing" so the speakers stay awake
        // through the measurement, which Windows plays no audio for
        self.service.stats().measuring.store(true, std::sync::atomic::Ordering::Release);
        tracing::info!("classic surround: measurement started, every cycle to {}", csv.display());
        *self.classic_measure.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
        Ok(())
    }

    /// The calibration's state, unless another run took over
    fn calibration_set(&self, run: u64, f: impl FnOnce(&mut Option<ipc::ClassicCalibration>)) -> bool {
        let mut c = self.classic_calib.lock().unwrap_or_else(|e| e.into_inner());
        if c.0 != run {
            return false;
        }
        f(&mut c.1);
        true
    }

    /// classic.calibrate's run: the measurement's cycles past the first
    /// ones, then the shifts, delays and levels they ask for
    async fn calibration_run(self: Arc<Self>, run: u64) {
        use kikulink_core::classic_measure::{PERIOD_US, calibrate};
        let result = loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let state = self.classic_measure.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|m| m.state());
            let Some(state) = state else { break Err("the measurement ended".to_string()) };
            let counted = state.cycles.saturating_sub(CALIBRATION_SKIP);
            if !self.calibration_set(run, |c| {
                if let Some(c) = c.as_mut() {
                    c.cycles = counted;
                }
            }) {
                return;
            }
            if counted < CALIBRATION_CYCLES {
                continue;
            }
            let since = state.epoch_us + u64::from(CALIBRATION_SKIP) * PERIOD_US;
            let min = (CALIBRATION_CYCLES / 2) as usize;
            let measured: Option<Vec<(f32, f32)>> = state.speakers.iter().map(|s| s.median_since(since, min)).collect();
            break measured
                .map(|m| [m[0], m[1], m[2], m[3]])
                .ok_or_else(|| "a speaker was not heard often enough".into());
        };
        if let Err(e) = self.classic_measure(None).await {
            tracing::debug!("classic surround: calibration: {e:?}");
        }
        let outcome = match result {
            Ok(measured) => {
                let dir = self.config_dir();
                let config = crate::classic::load_config(&dir);
                let mix = matrix_mix::state(Target::Auracast, &dir, None, Some(true), None).mix;
                let delay: [f32; 4] = std::array::from_fn(|i| mix.delay_ms.get(i).copied().unwrap_or(0.0));
                // A stereo side's shift is in the mixer's delays already
                let shift = |stereo: bool, us: i32| if stereo { 0 } else { us };
                let shifts = [
                    shift(config.front_stereo, config.front_shift_us),
                    shift(config.rear_stereo, config.rear_shift_us),
                ];
                let c = calibrate(measured, shifts, delay);
                tracing::info!("classic surround: calibration from {measured:?}: {c:?}");
                self.calibration_apply(&c).await.map(|()| {
                    format!(
                        "FL/FR {:+.1} ms, RL/RR {:+.1} ms, delays {:.1}/{:.1} ms",
                        c.front_shift_us as f32 / 1000.0,
                        c.rear_shift_us as f32 / 1000.0,
                        c.delay_ms[0],
                        c.delay_ms[2],
                    )
                })
            }
            Err(e) => Err(e),
        };
        if let Err(e) = &outcome {
            tracing::warn!("classic surround: calibration failed: {e}");
        }
        self.calibration_set(run, |c| {
            if let Some(c) = c.as_mut() {
                c.phase = if outcome.is_ok() { "done" } else { "failed" }.into();
                c.detail = Some(match outcome {
                    Ok(s) | Err(s) => s,
                });
            }
        });
    }

    /// A calibration's settings at work: the pairs' shifts (both cores),
    /// the mixer's delays and levels (saved, sent to the rear's core too)
    async fn calibration_apply(&self, c: &kikulink_core::classic_measure::Calibration) -> Result<(), String> {
        let dir = self.config_dir();
        let mut config = crate::classic::load_config(&dir);
        // A stereo side's two channels are one device: its shift is the
        // mixer's delay of the later one (kept as its shift too)
        let mut delay_ms = c.delay_ms;
        let mut in_mixer = |first: usize, shift_us: i32| {
            let [l, r] = shift_delays(shift_us);
            delay_ms[first] += l;
            delay_ms[first + 1] += r;
        };
        config.front_shift_us = c.front_shift_us;
        config.rear_shift_us = c.rear_shift_us;
        if config.front_stereo {
            in_mixer(0, c.front_shift_us);
        } else {
            self.service.outputs_pair(None, None, Some(c.front_shift_us), None);
        }
        if config.rear_stereo {
            in_mixer(2, c.rear_shift_us);
        } else {
            let rear = Method::OutputsTws { swap: None, mono: None, shift_us: Some(c.rear_shift_us), linked: None };
            self.classic.call(rear).await?;
        }
        crate::classic::save_config(&dir, &config);
        let mut mix = matrix_mix::state(Target::Auracast, &dir, None, Some(true), None).mix;
        mix.delay_ms.resize(4.max(mix.delay_ms.len()), 0.0);
        mix.out_db.resize(4.max(mix.out_db.len()), 0.0);
        mix.delay_ms[..4].copy_from_slice(&delay_ms);
        // Each speaker's level is its own volume (classic.volume): the
        // mixer's stays at 0 dB (a stereo side's: its channels'), the
        // louder ones are turned down roughly
        for (i, d) in mix.out_db.iter_mut().take(4).enumerate() {
            if !(if i < 2 { config.front_stereo } else { config.rear_stereo }) {
                *d = 0.0;
            }
        }
        matrix_mix::set(Target::Auracast, &dir, &mix).map_err(|e| e.to_string())?;
        if !config.rear_here() {
            let m = Method::AuracastMixSet { mix, channels: None, rear: Some(true), sub: None };
            self.classic.call(m).await?;
        }
        // Delay-only calibration leaves the speakers' volumes as they are
        // (for speakers already matched by ear)
        if !config.calib_delay_only {
            let now = self.classic_volumes().await;
            for (i, v) in now.iter().enumerate() {
                if let Some(v) = *v
                    && let Some(to) = calibration_volume(v, c.out_db[i])
                {
                    tracing::info!("classic surround: calibration: speaker {i} volume {v} -> {to}");
                    self.classic_set_volume(i, to).await;
                }
            }
        }
        Ok(())
    }

    /// classic.stop: both streams end; the front's TWS pair goes from More
    /// headphones; the second adapter's core stays for the next start
    async fn classic_stop(&self) {
        let was = self.classic.is_on();
        self.classic.set_on(false);
        if !was {
            return;
        }
        tracing::info!("classic surround: stopping");
        if let Err(e) = self.classic_measure(None).await {
            tracing::debug!("classic surround: measurement: {e:?}");
        }
        self.stop();
        let config = crate::classic::load_config(&self.config_dir());
        if config.rear_here() {
            if let Some(rl) = config.rear.first().and_then(|a| bt_api::parse_addr(a)) {
                self.service.outputs_remove(rl);
            }
        } else if let Err(e) = self.classic.call(Method::StreamStop).await {
            tracing::warn!("classic surround: the rear not stopped: {e}");
        }
        kikulink_core::multi_out::set_classic_rear(None);
        let fr = config.front.get(1).and_then(|a| bt_api::parse_addr(a)).filter(|_| !config.front_stereo);
        if let Some(fr) = fr {
            self.service.outputs_remove(fr);
        }
        matrix_mix::set_classic_part(pipeline::mix::StereoPart::Front);
    }

    /// A start the user asked for: a running classic surround ends first, on
    /// both cores, so exactly one broadcast plays at a time. The manual IPC
    /// start arms call this; an automatic reconnect does not, so a returning
    /// device never stops a running surround.
    async fn end_classic_for_manual_start(&self) {
        if self.classic.is_on() {
            self.classic_stop().await;
        }
    }

    /// Whether a profile of this name is saved: a start that cannot work
    /// leaves a running surround alone
    fn has_profile(&self, name: &str) -> bool {
        profiles::load(&self.config_dir()).iter().any(|p| p.name == name)
    }

    /// The same for the in-process manual starts of the profile `name` (a
    /// shortcut key, the tray's profile menu), which run off the async
    /// runtime: a short-lived runtime on a thread of its own runs the
    /// teardown, and we wait for it so the surround is gone before the new
    /// stream starts.
    pub(crate) fn end_classic_for_manual_start_blocking(self: &Arc<Self>, name: &str) {
        if !self.classic.is_on() || !self.has_profile(name) {
            return;
        }
        let me = self.clone();
        let _ = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime to end classic surround")
                .block_on(me.end_classic_for_manual_start());
        })
        .join();
    }

    /// Error developer.off while developer mode is off
    fn developer_only(&self) -> Result<(), ErrorInfo> {
        if self.service.settings().debug_mode { Ok(()) } else { Err(err("developer.off", "ipc.error.developer_only")) }
    }

    /// Error developer.off while a feature of developer mode is not
    /// in force (`on`: its accessor of the settings, developer mode included)
    fn feature_only(&self, on: impl FnOnce(&CoreSettings) -> bool) -> Result<(), ErrorInfo> {
        if on(&self.service.settings()) { Ok(()) } else { Err(err("developer.off", "ipc.error.developer_only")) }
    }

    /// measure.record: record from `device` for the output (None: stop);
    /// the recorder that records now
    fn measure_record(&self, device: Option<&str>) -> Result<Option<ipc::MeasureRecorder>, ErrorInfo> {
        let mut r = self.measure_recorder.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = r.take() {
            old.stop();
        }
        let Some(id) = device else { return Ok(None) };
        let rec = kikulink_core::measure::Recorder::open(id).map_err(|e| {
            tracing::warn!("measurements: the recorder does not open: {e}");
            ErrorInfo {
                code: "measure.record_failed".into(),
                message: Msg { key: "error.measure_record_failed".into(), args: vec![e] },
            }
        })?;
        let info = rec.info();
        *r = Some(rec);
        Ok(Some(info))
    }

    /// measure.second_output: play the signal on `device` too (None:
    /// stop); what plays there now
    fn measure_second(&self, device: Option<&str>) -> Result<Option<ipc::MeasureSecondOutput>, ErrorInfo> {
        let mut o = self.measure_second.lock().unwrap_or_else(|e| e.into_inner());
        *o = None;
        let Some(id) = device else { return Ok(None) };
        let signal = kikulink_core::measure::signal().unwrap_or_default();
        let out = kikulink_core::measure::SecondOutput::open(id, signal).map_err(|e| {
            tracing::warn!("measurements: second output: {e}");
            ErrorInfo {
                code: "measure.second_failed".into(),
                message: Msg { key: "error.measure_second_failed".into(), args: vec![e] },
            }
        })?;
        let info = out.info();
        *o = Some(out);
        Ok(Some(info))
    }

    /// measure.playing: the stream streaming plays the test signal. (What
    /// to give back stays while it reconnects: it comes back with the tone.)
    fn measure_playing(&self) -> bool {
        match self.service.streaming_source() {
            Some(SourceRequest::TestTone) => true,
            // The stream's own source through the options
            Some(_) => pipeline::measure::transform_on(),
            None => false,
        }
    }

    /// The source of a profile, as a stream of it plays it
    fn profile_source(&self, name: Option<&str>) -> Option<SourceRequest> {
        let p = profiles::load(&self.config_dir()).into_iter().find(|p| Some(p.name.as_str()) == name)?;
        Some(self.service.settings().source_in_force(p.source()))
    }

    /// measure.play: the test signal in place of the stream's source (on),
    /// or that source back (off: the one it played before, or its
    /// profile's); whether it plays the signal now
    fn measure_play(&self, on: bool) -> Result<bool, ErrorInfo> {
        let mut back = self.measure_back.lock().unwrap_or_else(|e| e.into_inner());
        let profile = self.snapshot().1.stream.profile;
        // The "source" signal: the stream's own source (given back if the
        // tone took its place) through the channel options
        let signal = kikulink_core::measure::signal().unwrap_or_default();
        let own = on && signal.kind == kikulink_core::measure::Kind::Source;
        let tone_on = on && !own;
        // Kept for another stream (another profile): not this one's
        let kept = back.clone().filter(|(p, _)| *p == profile).map(|(_, s)| s);
        // A stream started with the tone (a broadcast's choice, say): its
        // profile's source, else what Windows plays
        let kept = kept.or_else(|| {
            if tone_on { None } else { self.profile_source(profile.as_deref()).or(Some(SourceRequest::SystemLoopback)) }
        });
        let swapped = measure_swap(tone_on, self.service.streaming_source(), kept);
        if swapped.is_err() || !own {
            pipeline::measure::set_transform(None);
        }
        let (play, keep) = swapped?;
        if let Some(source) = play {
            if !self.service.change_source(source.clone()) {
                return Err(err("measure.not_streaming", "error.measure_not_streaming"));
            }
            tracing::info!("measurements: the stream plays {source}");
        }
        *back = keep.map(|s| (profile, s));
        drop(back);
        if own {
            pipeline::measure::set_transform(Some((signal.swap, signal.invert, signal.mono)));
            tracing::info!("measurements: the stream plays its source as {signal}");
        }
        Ok(on)
    }

    /// stream.start_broadcast (developer mode)
    pub fn start_broadcast(&self, b: &BroadcastStream) -> Result<(), ErrorInfo> {
        self.developer_only()?;
        let settings = self.service.settings();
        let mut req = broadcast_request(b, settings.legacy_max_media_payload())?;
        let check = settings.dev_debug.auracast_check_receivers;
        // Each speaker's own volume as last set: their balance stays
        let config = self.config_dir();
        let volumes = kikulink_core::auracast_assist::saved_volumes(&config);
        // Each earbud of a set is told too (JBL Tour Pro 3: one BASS each)
        let sets = self.service.known_le_sets();
        let jobs = kikulink_core::auracast_assist::with_set_members(assistant_jobs(b, &req)?, |a| {
            sets.group_of(a).map(<[String]>::to_vec)
        });
        // Only the receivers named in the setting control the player
        let allowed = &settings.dev_debug.auracast_control_receivers;
        let jobs: Vec<_> = jobs
            .into_iter()
            .map(|j| {
                let volume = volumes.get(&j.address).copied();
                let control = allowed.iter().any(|a| a.eq_ignore_ascii_case(&j.address));
                kikulink_core::auracast_assist::Job { check, volume, control, config: Some(config.clone()), ..j }
            })
            .collect();
        req.source = settings.received_source(req.source);
        req.mute_output = settings.mutes_output();
        if let Some(level) = b.volume {
            kikulink_core::broadcast_volume::set_level(level);
        }
        if let Some(follow) = b.follow_volume {
            kikulink_core::broadcast_volume::set_follow(follow);
        }
        self.remember_broadcast_volume();
        tracing::info!("broadcast \"{}\": quality {}, source {}", b.name, b.quality, req.source);
        // 5.1 on two adapters: the rear on the assistants' adapter, asked
        // for before the stream starts (it waits for the rear)
        let rear = self.rear_apart(&req);
        let start = kikulink_core::surround_rear::expect_rear(rear.is_some());
        // 5.1 on two adapters: the front (second) broadcast waits until each
        // hand-tuned rear channel (no assistant) is confirmed, so a "dumb"
        // speaker catches the rear's BIS and not the front's
        let wait = if rear.is_some() {
            gate_wait_channels(b, &req, &settings.dev_debug.auracast_wait_channels)
        } else {
            Vec::new()
        };
        // Arm this broadcast's wait right after the start is asked for (the rear is still "Starting" here, so own_part holds the front
        // regardless until the rear is up — no early front during the gap)
        self.begin_stream(req, None);
        kikulink_core::surround_rear::arm_gate(wait);
        self.start_assistants(jobs, rear.map(|(spec, wire)| (spec, wire, start)));
        Ok(())
    }

    fn assist_adapter_in_use(id: &str, worker_adapters: &[String]) -> bool {
        let id = id.trim();
        !id.is_empty() && worker_adapters.iter().any(|w| w.trim().eq_ignore_ascii_case(id))
    }

    fn secondary_adapter_conflict(
        id: &str,
        primary_id: Option<&str>,
        in_use: &[String],
        auracast_id: &str,
        assist_id: Option<&str>,
    ) -> bool {
        let matches = |other: &str| {
            let other = other.trim();
            !other.is_empty() && other.eq_ignore_ascii_case(id)
        };
        primary_id.is_some_and(matches)
            || in_use.iter().any(|u| matches(u))
            || matches(auracast_id)
            || assist_id.is_some_and(matches)
    }

    /// [`Service::assist_child_spec`], withheld when a secondary stream
    /// worker holds that USB adapter so the two processes never fight over it.
    fn assist_child_spec(&self) -> Option<kikulink_core::assist_child::ChildSpec> {
        let spec = self.service.assist_child_spec()?;
        let worker_adapters = self.workers.active_adapter_ids();
        if let kikulink_core::assist_child::ChildTransport::Usb(ref id) = spec.transport
            && Self::assist_adapter_in_use(id, &worker_adapters)
        {
            tracing::warn!(
                "Auracast assistant: its adapter is in use by a secondary stream, the assistants run on the broadcast's"
            );
            return None;
        }
        Some(spec)
    }

    /// The rear of a 5.1 broadcast on two adapters and the adapter it goes
    /// on (the assistants'); None: one adapter's broadcast
    fn rear_apart(
        &self,
        req: &StreamRequest,
    ) -> Option<(kikulink_core::assist_child::ChildSpec, kikulink_core::surround_rear::WireRear)> {
        let le = req.le.as_ref()?;
        let config = kikulink_core::broadcast_config(le).ok()?;
        config.half(0)?;
        let Some(spec) = self.assist_child_spec() else {
            tracing::info!("Auracast: 5.1 on one adapter (no second adapter set for the assistant): two BIGs");
            return None;
        };
        match kikulink_core::surround_rear::WireRear::new(&config, &req.source) {
            Ok(rear) => {
                tracing::info!("Auracast: 5.1 on two adapters: the rear on the assistant's adapter, the front here");
                Some((spec, rear))
            }
            Err(why) => {
                tracing::warn!("Auracast: 5.1 on one adapter: {why}");
                None
            }
        }
    }

    /// The saved LE Audio devices an assistant can tell, read again once
    /// those read last are [`RECEIVER_CANDIDATES_KEPT`] old
    fn receiver_candidates(&self) -> Vec<ipc::AuracastReceiverCandidate> {
        let mut kept = self.receiver_candidates.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, list)) = kept.as_ref()
            && at.elapsed() < RECEIVER_CANDIDATES_KEPT
        {
            return list.clone();
        }
        let list: Vec<_> = kikulink_core::auracast_assist::candidates(&self.config_dir())
            .into_iter()
            .map(|c| ipc::AuracastReceiverCandidate { address: c.address, name: c.name, bass: c.bass, volume: None })
            .collect();
        *kept = Some((Instant::now(), list.clone()));
        list
    }

    /// The assistants of a new broadcast (none: the receivers listed are
    /// cleared); those of one before are told to stop
    fn start_assistants(
        &self,
        jobs: Vec<kikulink_core::auracast_assist::Job>,
        rear: Option<(kikulink_core::assist_child::ChildSpec, kikulink_core::surround_rear::WireRear, u64)>,
    ) {
        use kikulink_core::auracast_assist::Assistants;
        let mut slot = self.assistants.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.take() {
            old.replace();
        }
        if !jobs.is_empty() {
            tracing::info!("Auracast assistant: {} receiver(s)", jobs.len());
        }
        let service = self.service.clone();
        // The log names the receivers by number, not by address
        let addresses: Vec<String> = jobs.iter().map(|j| j.address.clone()).collect();
        let out: kikulink_core::auracast_assist::Out =
            Arc::new(move |line: &str| tracing::info!("{}", assistant_log_line(line, &addresses)));
        // 5.1 on two adapters: each adapter's assistants tell the receivers
        // of its own broadcast (each the first and only of its adapter)
        if let Some((spec, wire, start)) = rear {
            let all = wire.serves_all();
            let (rear_jobs, front_jobs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|j| all || j.broadcast == 0);
            let front_jobs: Vec<_> =
                front_jobs.into_iter().map(|j| kikulink_core::auracast_assist::Job { broadcast: 0, ..j }).collect();
            tracing::info!(
                "Auracast assistant: {} receiver(s) of the rear on the second adapter, {} of the front here",
                rear_jobs.len(),
                front_jobs.len()
            );
            let local = {
                let service = service.clone();
                Assistants::start(move || service.host(), front_jobs, out.clone())
            };
            let apart = kikulink_core::assist_child::start_rear(
                spec,
                move || service.host(),
                rear_jobs,
                wire,
                start,
                local.run(),
                out,
            );
            *slot = Some(local.with_apart(apart));
            return;
        }
        // On an adapter of their own when one is set (developer mode)
        let started = match self.assist_child_spec().filter(|_| !jobs.is_empty()) {
            Some(spec) => {
                tracing::info!("Auracast assistant: on its own adapter");
                kikulink_core::assist_child::start(spec, move || service.host(), jobs, out)
            }
            None => Assistants::start(move || service.host(), jobs, out),
        };
        *slot = Some(started);
    }

    /// The stream running goes on under its profile's new name (a save that
    /// renamed it and kept the stream)
    fn rename_stream_profile(&self, name: &str) {
        *self.starting_profile.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.to_string());
        let stream = self.with_snapshot(|s| s.stream.clone());
        if stream.profile.as_deref() != Some(name) {
            self.publish(Event::Stream(StreamStatus { profile: Some(name.to_string()), ..stream }));
        }
    }

    fn begin_stream(&self, req: StreamRequest, profile: Option<String>) {
        *self.manual_disconnect.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // Measurements' channel options were for the stream before
        pipeline::measure::set_transform(None);
        *self.starting_profile.lock().unwrap_or_else(|e| e.into_inner()) = profile.clone();
        let broadcast = req.le.as_ref().and_then(|l| l.broadcast.as_ref()).map(|b| b.name.clone());
        // Switching to headphones: the gate of a broadcast still waiting goes
        // once its session has stopped (before that its front would start). A
        // new broadcast sets its own right after this.
        let waited = broadcast.is_none().then(kikulink_core::surround_rear::current_start);
        *self.starting_broadcast.lock().unwrap_or_else(|e| e.into_inner()) = broadcast.clone();
        // The stream before may be a broadcast with receivers: its
        // assistants take the source off them and let go of their links (a
        // new broadcast starts its own after this)
        if let Some(old) = self.assistants.lock().unwrap_or_else(|e| e.into_inner()).take() {
            old.replace();
        }
        // The profile's playback EQ and LE Audio channels (none for a
        // stream without one)
        let saved =
            profile.as_deref().and_then(|name| profiles::load(&self.config_dir()).into_iter().find(|p| p.name == name));
        media_eq::apply(self.game_eq(saved.as_ref()).as_ref());
        kikulink_core::crossfeed::apply(saved.as_ref().map(|p| &p.crossfeed), self.service.settings().crossfeed());
        kikulink_core::balance::apply(saved.as_ref().map(|p| &p.channel_balance));
        kikulink_core::volume_ramp::apply(saved.as_ref().map(|p| &p.volume_ramp));
        if self.restarting.load(Ordering::Acquire) {
            kikulink_core::volume_ramp::clear_arm();
        } else {
            kikulink_core::volume_ramp::arm_for_connect();
        }
        kikulink_core::le_channels::apply(saved.as_ref().map(CoreProfile::le_channels).unwrap_or_default());
        self.publish(Event::Stream(StreamStatus {
            state: StreamState::Connecting,
            message: Msg::new("status.initializing"),
            profile,
            info: None,
            volume: None,
            battery: None,
            battery_minutes_left: None,
            battery_refused: false,
            voice_codecs: Vec::new(),
            mic_rates: Vec::new(),
            voice: None,
            codec_stop: None,
            slow_link: None,
            broadcast,
            buds: None,
        }));
        let service = self.service.clone();
        // A restart for a save waits a moment: a request right behind it
        // takes over before the first connection is under way (issue #86)
        let restart = self.restarting.swap(false, Ordering::AcqRel);
        self.quiet_connect.store(restart, Ordering::Release);
        // start_streaming joins a running session first: not on a runtime
        // thread. The ticket, taken now, keeps the order of quick switches:
        // only the last one asked for starts (issue #86)
        let ticket = service.ticket();
        std::thread::spawn(move || {
            if restart {
                std::thread::sleep(RESTART_COALESCE);
            }
            service.start_streaming_for(req, ticket);
            if let Some(start) = waited {
                kikulink_core::surround_rear::drop_gate_of(start);
            }
        });
    }

    /// Starts the profile in use again with what was saved (a codec chosen,
    /// Auto-select turned off): the same device, so no "connected" balloon,
    /// and a second save right behind it (Home turns Auto-select off, then
    /// saves the codec) is one restart, not two (issue #86: a second restart
    /// broke off the first one's connection)
    /// The adapter's state after the stack was shut down to start again
    fn publish_adapter_stopped(&self) {
        let (_, s) = self.snapshot();
        self.publish(Event::Adapter(AdapterState {
            status: AdapterStatus::Stopped,
            error: None,
            rom_firmware: false,
            ..s.adapter
        }));
    }

    /// profile.save: adds or replaces a profile; the stream of the profile
    /// in use takes the change in place or starts again
    fn save_profile(self: &Arc<Self>, profile: &Profile, original_name: Option<String>) -> Result<Value, ErrorInfo> {
        if profile.name.trim().is_empty() || bt_api::parse_addr(&profile.device_address).is_none() {
            return Err(err("profile.invalid", "error.invalid_address_format"));
        }
        let dir = self.config_dir();
        // No look at the devices between reading the profiles and saving
        // them: what it changed in the others would be lost
        let look = self.device_look.enter();
        let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = profiles::load(&dir);
        let key = original_name.as_deref().unwrap_or(&profile.name).to_string();
        let pos = list
            .iter()
            .position(|p| p.name == key)
            .or_else(|| (key != profile.name).then(|| list.iter().position(|p| p.name == profile.name)).flatten());
        let mut merged = merge_profile(pos.map(|i| &list[i]), profile);
        if pos.is_none() {
            default_mic_output(&mut merged, &self.snapshot().1.stream, &list);
        }
        let known = if merged.le_audio { devices::load_le(&dir) } else { devices::load(&dir) };
        // Another earbud of a saved set is that saved device: its
        // profile is the saved device's, no second entry
        if merged.le_audio
            && let Some(d) = self.service.known_le_sets().saved_entry(&merged.device_address, &known)
            && !d.address.eq_ignore_ascii_case(&merged.device_address)
        {
            tracing::info!("profile: a member of a saved coordinated set, saved for the set's device");
            merged.device_address = d.address.clone();
        }
        let before = pos.map(|i| list[i].clone());
        // Only the device's codec order changed (its cards dragged):
        // the stream goes on unless the order changes its codec
        let order_only = pos.is_some_and(|i| {
            list[i].codec_order != merged.codec_order
                && CoreProfile { codec_order: merged.codec_order.clone(), ..list[i].clone() } == merged
        });
        // Settings of a codec not in use: nothing the stream uses
        // The playback EQ and the microphone's processing (one or
        // both): the running stream takes them in place
        let live_only = pos.is_some_and(|i| list[i].only_live_processing_differs(&merged));
        let processing_only = live_only
            && pos.is_some_and(|i| {
                list[i].mic_processing != merged.mic_processing
                    || list[i].call_mic_processing != merged.call_mic_processing
            });
        let kept_only = live_only
            || pos.is_some_and(|i| {
                list[i].only_kept_settings_differ(&merged) || list[i].only_default_input_differs(&merged)
            });
        let in_order = merged.clone();
        // The profile's device joins the saved ones of its kind (as
        // a connection saves it)
        let address = merged.device_address.clone();
        if !known.iter().any(|d| d.address == address) {
            let r = if merged.le_audio {
                devices::save_le(&dir, &address, &merged.device_name)
            } else {
                devices::save(&dir, &address, &merged.device_name)
            };
            if let Err(e) = r {
                tracing::warn!("cannot save the device {address}: {e}");
            }
        }
        // A device just chosen: its stable ID is kept with it, for the time
        // a driver update gives it a new ID
        let names = |p: &CoreProfile| (p.audio_device_id.clone(), p.mic_device_id.clone());
        if before.as_ref().map(names).unwrap_or_default() != names(&merged)
            && let Ok((devices, stable)) = read_outputs()
        {
            let outputs = outputs_with_stable_ids(&devices, &stable);
            profiles::follow_outputs(std::slice::from_mut(&mut merged), &outputs);
        }
        match pos {
            Some(i) => list[i] = merged,
            None => list.push(merged),
        }
        let (_, s) = self.snapshot();
        let renamed_active = s.active_profile.as_deref() == Some(key.as_str()) && key != profile.name;
        let active = match s.active_profile.clone() {
            Some(a) if a == key => Some(profile.name.clone()),
            other => other.or(Some(profile.name.clone())),
        };
        self.save_profiles(&list, active)?;
        drop(_io);
        drop(look);
        // A renamed active profile (its name follows the codec chosen
        // on the Codecs screen) stays the one remembered
        if renamed_active {
            self.set_active_profile(Some(profile.name.clone()));
        }
        self.refresh_devices();
        // The stream of this profile plays its EQ as saved from now
        // on (also when it starts again below)
        // (a call codec's own while the microphone runs with it)
        let (call_eq, call_mic) = in_order.call_sound(s.stream.voice.as_ref());
        if restart_after_save(&s.stream, &key) {
            media_eq::apply((!self.eq_off(&in_order.device_address)).then_some(&call_eq));
            kikulink_core::crossfeed::apply(Some(&in_order.crossfeed), self.service.settings().crossfeed());
            kikulink_core::balance::apply(Some(&in_order.channel_balance));
            kikulink_core::volume_ramp::apply(Some(&in_order.volume_ramp));
            kikulink_core::le_channels::apply(in_order.le_channels());
            // The hearing aid beside it takes its volume and delay in place
            kikulink_core::asha::set_beside_settings(in_order.hearing_aid_volume, in_order.hearing_aid_delay_ms);
            // The earbuds take their low latency in place
            if before.as_ref().is_some_and(|b| b.earbuds_low_latency != in_order.earbuds_low_latency) {
                self.service.set_earbuds_low_latency(in_order.earbuds_low_latency);
            }
        }
        // The profile in use starts again with what was saved (v1),
        // but for another source, which needs nothing of the link
        if processing_only && restart_after_save(&s.stream, &key) {
            self.service.set_mic_processing(call_mic);
        }
        if restart_after_save(&s.stream, &key) {
            set_mic_gain(in_order.mic_gain_db, self.service.settings().measurements());
        }
        let order_keeps_codec = order_only && !restart_for_order(&s.stream, &in_order, auto_select);
        let headset = headset_change(&s.stream, before.as_ref(), &in_order);
        let headset_kept = match headset {
            Some(HeadsetChange::Unused) => true,
            Some(HeadsetChange::InPlace) => {
                tracing::info!(
                    "profile {} saved while in use: headset microphone {} in place",
                    kikulink_core::diag::quoted(&key),
                    in_order.headset_mic_mode().as_str()
                );
                // The session refuses an output that would feed the
                // capture; false (no stream, or a stack without
                // voice): it starts again instead
                let mode = headset_mic_in_force(&in_order, self.service.settings().debug_mode);
                let kept = self.service.set_headset_mic(
                    mode,
                    mode.is_on().then(|| in_order.mic_device_id.clone()),
                    in_order.mic_auto_ignore_in_force(),
                    in_order.voice_codec_in_force(auto_select),
                );
                // Another output or mode: the session tries again
                // and says so anew if it still cannot
                let mut stream = self.with_snapshot(|s| s.stream.clone());
                if kept && self.drop_mic_note(&mut stream) {
                    self.publish(Event::Stream(stream));
                }
                kept
            }
            Some(HeadsetChange::Restart) | None => false,
        };
        if restart_after_save(&s.stream, &key) && !order_keeps_codec && !kept_only && !headset_kept {
            let in_place = source_changes_in_place(&s.stream, before.as_ref(), &in_order)
                && self.service.change_source(self.service.settings().source_in_force(in_order.source()));
            let bitpools_in_place = !self.service.settings().auto_codec
                && bitpools_change_in_place(&s.stream, before.as_ref(), &in_order)
                && self.service.change_bitpools(in_order.bitpools());
            // "Show only options it supports" turned, the stream
            // set up the same either way (issue #86)
            let unlisted_in_place = !bitpools_in_place
                && !in_place
                && before.as_ref().is_some_and(|b| b.only_unlisted_differs(&in_order))
                && self.service.change_unlisted(in_order.unlisted_options);
            let named_in_place = !bitpools_in_place
                && !in_place
                && !unlisted_in_place
                && codec_named_in_place(&s.stream, before.as_ref(), &in_order)
                && (before.as_ref().is_some_and(|b| b.unlisted_options == in_order.unlisted_options)
                    || self.service.change_unlisted(in_order.unlisted_options));
            let le_codec_in_place = !named_in_place
                && le_codec_changes_in_place(&s.stream, before.as_ref(), &in_order)
                && in_order
                    .to_request(self.service.settings().legacy_max_media_payload())
                    .ok()
                    .and_then(|r| r.le)
                    .is_some_and(|le| self.service.change_le_codec(&le));
            if le_codec_in_place {
                tracing::info!(
                    "profile {} saved while in use: another LC3 choice, set up on the same links",
                    kikulink_core::diag::quoted(&key)
                );
            } else if named_in_place {
                tracing::info!(
                    "profile {} saved while in use as {}: it names the codec it streams with, the stream stays",
                    kikulink_core::diag::quoted(&key),
                    kikulink_core::diag::quoted(&profile.name)
                );
                self.rename_stream_profile(&profile.name);
            } else if unlisted_in_place {
                tracing::info!(
                    "profile {} saved while in use: the stream stays as it is",
                    kikulink_core::diag::quoted(&key)
                );
            } else if bitpools_in_place {
                tracing::debug!("profile {} saved while in use: new bitpools", kikulink_core::diag::quoted(&key));
            } else if in_place {
                tracing::info!(
                    "profile {} saved while in use: its source changes in place",
                    kikulink_core::diag::quoted(&key)
                );
            } else {
                tracing::info!(
                    "profile {} saved while in use: it starts again as {}",
                    kikulink_core::diag::quoted(&key),
                    kikulink_core::diag::quoted(&profile.name)
                );
                self.restart_profile(&profile.name)?;
            }
        } else if reconnect_after_codec_stop(&s.stream, &key, before.as_ref(), &in_order) {
            tracing::info!(
                "profile {} saved after its codec stopped the stream: connecting again as {}",
                kikulink_core::diag::quoted(&key),
                kikulink_core::diag::quoted(&profile.name)
            );
            self.start_profile(&profile.name)?;
        }
        Ok(Value::Null)
    }

    /// Asks the device that plays for this volume (0..127)
    /// ([`Service::request_volume`]). Nothing without a stream.
    fn request_volume(&self, volume: u8) {
        // A broadcast's level: its receivers have no volume of ours. Set it
        // while the broadcast only comes up too (the front held for its rear),
        // so the master slider stays settable during the wait.
        if kikulink_core::broadcast_volume::live() || self.service.broadcast_is_current() {
            kikulink_core::broadcast_volume::set_level(volume);
            self.remember_broadcast_volume();
            // Before it streams (the front held for its rear) there is no
            // volume loop to report it: show the new level at once so the
            // slider follows the drag during the wait (as taken: the volume
            // limit may hold it lower).
            if !kikulink_core::broadcast_volume::live() {
                let volume = kikulink_core::broadcast_volume::level();
                let mut stream = self.with_snapshot(|s| s.stream.clone());
                if stream.volume != Some(volume) {
                    stream.volume = Some(volume);
                    self.publish(Event::Stream(stream));
                }
            }
            return;
        }
        self.service.request_volume(volume);
    }

    /// measure.mic_open: the headset microphone of the stream's profile on
    /// for a measurement, the profile's own settings kept until they are put
    /// back (measure_mic.rs); off puts them back, or mutes as
    /// profile.set_headset_mic Off when this did not turn it on
    fn measure_mic_open(self: &Arc<Self>, on: bool) -> Result<Value, ErrorInfo> {
        let dir = self.config_dir();
        let (_, s) = self.snapshot();
        let p = tool_profile(&s, s.stream.profile.as_deref())?.clone();
        // Kept for another profile (an earlier stream): that one first
        let kept = match measure_mic::read(&dir) {
            Some(k) if k.profile != p.name => {
                self.measure_mic_put_back(Some(k))?;
                None
            }
            k => k,
        };
        let developer = self.service.settings().debug_mode;
        if on {
            let keep = measure_mic::kept_for_on(&p.name, &p.headset_mic, p.mic_muted, kept);
            measure_mic::write(&dir, keep.as_ref()).map_err(|e| {
                tracing::warn!("measurements: the microphone settings were not kept: {e}");
                err("profile.save_failed", "error.profile_save")
            })?;
            return self
                .save_tool_change(Some(p.name), true, |p| tool_headset_mic(p, ipc::HeadsetMicMode::On, developer));
        }
        if let Err(e) = measure_mic::write(&dir, None) {
            tracing::warn!("measurements: the kept microphone settings were not removed: {e}");
        }
        match kept.filter(|k| measure_mic::puts_back(k, &p.name, &p.headset_mic, p.mic_muted)) {
            Some(k) => {
                let back = Profile { headset_mic: k.headset_mic, mic_muted: k.mic_muted, ..p };
                self.save_profile(&back, Some(back.name.clone()))
            }
            // Not turned on here, or changed since: muted
            None => {
                self.save_tool_change(Some(p.name), true, |p| tool_headset_mic(p, ipc::HeadsetMicMode::Off, developer))
            }
        }
    }

    /// measure.mic_put_back: the settings `kept` (None: those in
    /// measure_mic.json) back in their profile, when it has not changed
    /// since the On; either way they are no longer kept
    fn measure_mic_put_back(self: &Arc<Self>, kept: Option<measure_mic::Kept>) -> Result<Value, ErrorInfo> {
        let dir = self.config_dir();
        let Some(k) = kept.or_else(|| measure_mic::read(&dir)) else { return Ok(Value::Null) };
        if let Err(e) = measure_mic::write(&dir, None) {
            tracing::warn!("measurements: the kept microphone settings were not removed: {e}");
        }
        let (_, s) = self.snapshot();
        let Some(p) = s.profiles.iter().find(|p| measure_mic::puts_back(&k, &p.name, &p.headset_mic, p.mic_muted))
        else {
            return Ok(Value::Null);
        };
        let back = Profile { headset_mic: k.headset_mic, mic_muted: k.mic_muted, ..p.clone() };
        self.save_profile(&back, Some(back.name.clone()))
    }

    /// A tool's change of one value of a profile (profile.set_headset_mic,
    /// set_mic_muted, set_media_eq): `change` gives the profile `name` (None:
    /// [`tool_profile`]) with it, None when it has it already: nothing
    /// happens then. Saved as the window saves it (profile.save), so the
    /// stream takes it as from the window and every client gets the profiles.
    /// `mic`: a change the stream may start again for, refused while that
    /// stream connects (a tool that repeats it cannot keep it reconnecting).
    /// Developer > Tools > GAIA with the headphones' equalizer chosen:
    /// KikuLink's playback EQ of `profile` turned off (nothing saved when
    /// it is off already)
    pub(crate) fn media_eq_off(self: &Arc<Self>, profile: &str) {
        if let Err(e) = self.save_tool_change(Some(profile.to_owned()), false, |p| Ok(tool_media_eq(p, false))) {
            tracing::info!("GAIA: KikuLink's equalizer not turned off: {}", e.code);
        }
    }

    fn save_tool_change(
        self: &Arc<Self>,
        name: Option<String>,
        mic: bool,
        change: impl FnOnce(&Profile) -> Result<Option<Profile>, ErrorInfo>,
    ) -> Result<Value, ErrorInfo> {
        let (_, s) = self.snapshot();
        let p = tool_profile(&s, name.as_deref())?;
        let Some(changed) = change(p)? else { return Ok(Value::Null) };
        if mic && connecting(&s.stream, &p.name) {
            return Err(err("stream.busy", "ipc.error.stream_busy"));
        }
        self.save_profile(&changed, None)
    }

    fn restart_profile(&self, name: &str) -> Result<(), ErrorInfo> {
        self.restarting.store(true, Ordering::Release);
        let r = self.start_profile(name);
        self.restarting.store(false, Ordering::Release);
        r
    }

    /// The user's Disconnect (Home, the tray, stream.stop): the next start
    /// of the app connects nothing
    pub fn stop(&self) {
        self.remember_session(false);
        self.end_stream();
    }

    /// Ends the stream as Disconnect does, but a later start of the app
    /// still connects the session again (the console's user changed)
    pub(crate) fn end_stream(&self) {
        *self.manual_disconnect.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        let service = self.service.clone();
        let ticket = service.ticket();
        let start = kikulink_core::surround_rear::current_start();
        // The receivers are told first, while the broadcast is still up
        let assistants = self.assistants.lock().unwrap_or_else(|e| e.into_inner()).take();
        std::thread::spawn(move || {
            if let Some(a) = assistants {
                // On an adapter of their own, which may be the one Bluetooth
                // goes back to: their process ends and frees it first
                let limit = if a.is_remote() { ASSISTANT_CHILD_STOP_WAIT } else { ASSISTANT_STOP_WAIT };
                a.stop_within(limit);
            }
            service.disconnect_for(ticket);
            // Only now, with the session stopped: no front to hold any more,
            // so drop any rear channels left to confirm. Clearing the gate
            // before this would let `own_part` see an empty gate while the
            // rear is still up and air the front during the teardown —
            // exactly what the gate is there to prevent. Not the gate of a
            // broadcast started meanwhile.
            kikulink_core::surround_rear::drop_gate_of(start);
        });
    }

    /// Starts the device's classic profile when a saved device connects back
    /// while the stream is off or idle. `respect_manual_grace`: ignores
    /// unsolicited reconnects right after the user clicked Disconnect.
    fn start_device_profile(&self, addr: [u8; 6], respect_manual_grace: bool) {
        let manual = *self.manual_disconnect.lock().unwrap_or_else(|e| e.into_inner());
        if !allow_device_back(respect_manual_grace, manual) {
            tracing::debug!("a saved device connected right after Disconnect: ignored");
            return;
        }
        let settings = self.service.settings();
        let list = profiles::load(&self.config_dir());
        let profile = find_classic_profile(&list, &settings.last_profile, &bt_api::addr_str(&addr));
        match profile {
            Some(name) => {
                tracing::info!("a saved device connected: starting {}", kikulink_core::diag::quoted(&name));
                if let Err(e) = self.start_profile(&name) {
                    tracing::warn!("the profile of the device that connected does not start: {}", e.message.key);
                }
            }
            None => tracing::debug!("a device connected that has no profile"),
        }
    }

    /// Keeps the stack up while nothing streams and reconnecting is on:
    /// saved headphones that are turned on connect to the PC by themselves
    /// only while it runs ([`ServiceEvent::DeviceBack`] then starts their
    /// profile). No device is paged: headphones in use with a phone stay
    /// there.
    pub fn watch_idle_listen(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("idle-listen".into())
            .spawn(move || {
                let mut plan = IdlePlan::new(Instant::now());
                while let Some(state) = weak.upgrade() {
                    let woken = {
                        let wake = state.idle_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                        let wait = plan.wait(Instant::now());
                        let (mut wake, _) = state
                            .idle_wake
                            .1
                            .wait_timeout_while(wake, wait, |w| *w == IdleWake::default())
                            .unwrap_or_else(|e| e.into_inner());
                        std::mem::take(&mut *wake)
                    };
                    let now = Instant::now();
                    if woken.stream_ended {
                        plan.stream_ended(now);
                    }
                    if let Some(change) = woken.adapters {
                        plan.adapter_changed(change, now);
                    }
                    if plan.wait(now).is_zero() {
                        let found = match state.wants_idle_listen() {
                            true => state.service.listen_while_idle(),
                            false => IdleListen::NotNow,
                        };
                        plan.looked(found, Instant::now());
                    }
                }
            })
            .expect("spawning the idle listen thread");
    }

    fn wake_idle_listen(&self, note: impl FnOnce(&mut IdleWake)) {
        note(&mut self.idle_wake.0.lock().unwrap_or_else(|e| e.into_inner()));
        self.idle_wake.1.notify_all();
    }

    /// Looks at the adapters as soon as one arrived or left: the list
    /// anew for every window, and the stack of [`CoreState::watch_idle_listen`],
    /// whose timer stays for a system without notifications. A stream is
    /// left alone (its own failure path tells when its adapter is gone).
    pub fn watch_adapters(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let watcher = self.service.watch_adapters(crate::driver::helper_running, move |change| {
            if let Some(state) = weak.upgrade() {
                // Before the stack starts: it publishes the adapter it opened
                state.refresh_adapters();
                state.adapters_changed(change);
            }
        });
        *self.adapter_watch.lock().unwrap_or_else(|e| e.into_inner()) = watcher;
    }

    /// Before the core exits: an adapter that arrives starts nothing any more
    pub fn stop_watching_adapters(&self) {
        let watcher = self.adapter_watch.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(watcher);
    }

    /// An adapter arrived or left, and the list has it
    fn adapters_changed(&self, change: AdapterChange) {
        if change.arrivals > 0 {
            // "No adapter" from before is out of date
            self.driver_changed();
        }
        self.wake_idle_listen(|w| {
            let all = w.adapters.get_or_insert_default();
            all.arrivals += change.arrivals;
            all.removals += change.removals;
        });
    }

    /// LE Audio headphones never connect by themselves: when turned on, they
    /// announce that they want to, and the PC connects. While nothing
    /// streams and reconnecting is on, a quiet scan watches for saved ones
    /// that do so, and their profile starts (Discussion #834). Headphones
    /// that only advertise (in use with a phone) are left alone.
    pub fn watch_le_returning(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new().name("le-idle-watch".into()).spawn(move || {
            std::thread::sleep(idle_listen::INITIAL_WAIT);
            loop {
                let Some(state) = weak.upgrade() else { return };
                let pause = match state.le_watch_once() {
                    true => LE_WATCH_NEXT,
                    false => LE_WATCH_NOT_NOW,
                };
                drop(state);
                std::thread::sleep(pause);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("idle: cannot spawn the LE Audio watch: {e}");
        }
    }

    /// One round of [`CoreState::watch_le_returning`]: false when it is not
    /// the time to watch (something runs, nothing to watch for)
    fn le_watch_once(&self) -> bool {
        let settings = self.service.settings();
        let (state, codec_stop) = self.with_snapshot(|s| (s.stream.state, s.stream.codec_stop.is_some()));
        if !settings.setup_done
            || !settings.auto_reconnect
            || !settings.le_audio()
            || codec_stop
            || !matches!(state, StreamState::Idle | StreamState::Error)
        {
            return false;
        }
        let dir = self.config_dir();
        let sets = le_sets::KnownSets::of(le_sets::load(&dir));
        let list = profiles::load(&dir);
        let addrs: Vec<[u8; 6]> =
            le_watch_addresses(&settings, &list, &sets).iter().filter_map(|a| bt_api::parse_addr(a)).collect();
        if addrs.is_empty() {
            return false;
        }
        let started = Instant::now();
        let Some(addr) = self.service.watch_le_returning(&addrs, LE_WATCH_ROUND) else {
            // Watched the whole round, or not now (no stack yet, a start)
            return started.elapsed() >= LE_WATCH_NEXT;
        };
        let manual = *self.manual_disconnect.lock().unwrap_or_else(|e| e.into_inner());
        if !allow_device_back(true, manual) {
            tracing::debug!("LE Audio: a saved device asked to connect right after Disconnect: ignored");
            return true;
        }
        let settings = self.service.settings();
        let asked = bt_api::addr_str(&addr);
        // Turned off for the device during the round
        if !le_watch_addresses(&settings, &list, &sets).iter().any(|a| a.eq_ignore_ascii_case(&asked)) {
            return true;
        }
        match find_le_profile(&list, &settings.last_profile, &asked, &sets) {
            Some(name) if !self.service.is_running() && !self.service.is_scanning() => {
                tracing::info!(
                    "a saved LE Audio device asks to connect: starting {}",
                    kikulink_core::diag::quoted(&name)
                );
                if let Err(e) = self.start_profile(&name) {
                    tracing::warn!("the profile of the LE Audio device does not start: {}", e.message.key);
                }
            }
            Some(_) => {}
            None => tracing::debug!("LE Audio: the device that asks to connect has no profile"),
        }
        true
    }

    /// Settings.resume_session, saved when it changes
    fn remember_session(&self, running: bool) {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if s.resume_session != running {
            s.resume_session = running;
            if let Err(e) = s.save(&self.config_dir()) {
                tracing::warn!("settings: the running session was not saved: {e}");
            }
            self.service.set_settings(s);
        }
    }

    /// Connects the session that was running when the PC shut down or
    /// restarted (issue #829): once, a few seconds after the core started
    /// (service mode: after the user signed in, when the agent connected),
    /// as soon as an adapter is there. Only with reconnecting on, and not
    /// after Disconnect or Exit. With "connect at startup" on (Discussion
    /// #834), the core's first call connects the last device in any case;
    /// a later one (the user's agent connected again) does not. The
    /// headphones are paged this one time; after that, idle listening waits
    /// for them to connect by themselves.
    pub fn resume_last_session(self: &Arc<Self>) {
        static TRIED: AtomicBool = AtomicBool::new(false);
        let first = !TRIED.swap(true, Ordering::AcqRel);
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new().name("resume-session".into()).spawn(move || {
            std::thread::sleep(idle_listen::INITIAL_WAIT);
            let started = Instant::now();
            loop {
                let Some(state) = weak.upgrade() else { return };
                let Some(name) = state.session_to_resume(first) else { return };
                if state.service.adapter_available() {
                    if state.service.settings().resume_session {
                        tracing::info!(
                            "start: connecting {} again, it was in use when KikuLink last stopped",
                            kikulink_core::diag::quoted(&name)
                        );
                    } else {
                        tracing::info!("start: connecting the last device {}", kikulink_core::diag::quoted(&name));
                    }
                    if let Err(e) = state.start_profile_as(&name, true, true) {
                        tracing::warn!("start: the last session does not start: {}", e.message.key);
                    }
                    return;
                }
                if started.elapsed() >= RESUME_ADAPTER_WAIT {
                    tracing::info!("start: no adapter, the last session is not connected");
                    return;
                }
                drop(state);
                std::thread::sleep(RESUME_ADAPTER_TICK);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("start: cannot spawn the session resume: {e}");
        }
    }

    fn session_to_resume(&self, first: bool) -> Option<String> {
        let state = self.with_snapshot(|s| s.stream.state);
        session_to_resume(&self.service.settings(), &profiles::load(&self.config_dir()), state, first)
    }

    fn wants_idle_listen(&self) -> bool {
        let state = self.with_snapshot(|s| s.stream.state);
        wants_idle_listen(&self.service.settings(), &profiles::load(&self.config_dir()), state)
    }

    /// Settings > the flyout above Quick Settings
    pub fn flyout_with_quick_settings(&self) -> bool {
        self.service.settings().flyout_with_quick_settings
    }

    /// A click on the tray icon opens the flyout, not the main window:
    /// Settings > where the flyout opens is the tray icon
    pub fn tray_click_opens_flyout(&self) -> bool {
        let s = self.service.settings();
        !s.tray_click_opens_window && !s.flyout_with_quick_settings
    }

    /// Exit (the tray, the window, app.quit): the next start connects
    /// nothing. Windows shutting down takes [`CoreState::end_with_system`].
    pub fn quit(&self) {
        self.afh_bench.stop_signal();
        self.workers.shutdown_all();
        self.service.hci_pipe_stop();
        self.remember_session(false);
        self.put_back_and_say_bye();
        (self.quit)();
    }

    /// The process was told to end from outside (the system shuts down or the
    /// user signs out; SIGTERM on Unix): as [`CoreState::quit`], but the next start connects the session
    /// again. The caller ends the process.
    pub fn end_with_system(&self) {
        self.put_back_and_say_bye();
    }

    fn put_back_and_say_bye(&self) {
        // The headset microphone that Measurements turned on: the profile's
        // own settings back (no stream after this)
        measure_mic::put_back_saved(&self.config_dir());
        self.default_input.release_now();
        self.publish(Event::Bye);
    }

    pub fn set_restart_handler(&self, handler: Box<dyn Fn() + Send + Sync>) {
        *self.restart_handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
    }

    pub fn has_restart_handler(&self) -> bool {
        self.restart_handler.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Cleanly tears down streams and helpers for an in-place core restart without
    /// emitting `Event::Bye` or restoring WinUSB drivers.
    pub fn restart_core_process(&self) -> bool {
        self.afh_bench.stop_signal();
        self.workers.shutdown_all();
        self.service.hci_pipe_stop();
        self.default_input.release_now();
        let guard = self.restart_handler.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cb) = guard.as_ref() {
            cb();
            true
        } else {
            false
        }
    }

    /// Start with Windows as restored settings have it, written
    /// only when that differs from now (as settings.set does)
    fn autostart_as(&self, enabled: bool, minimized: bool) {
        let base = self.service.settings();
        let mut after = base.clone();
        after.start_with_windows = enabled;
        after.start_minimized = minimized;
        if autostart_changed(&base, &after)
            && let Err(e) = apply_autostart(enabled, minimized)
        {
            tracing::warn!("start with Windows after the settings changed: {e}");
        }
    }

    /// Settings > Restore: the core stops as for Exit (the
    /// stream ends, the adapter is released), `change` is applied to the
    /// folder, and the core starts again (resident.rs). No Bye: the
    /// window stays and reconnects.
    pub fn restart_with(&self, change: crate::settings_backup::Change) {
        crate::settings_backup::schedule(change);
        self.default_input.release_now();
        (self.quit)();
    }

    /// When `auto_restore_driver` is on, attempts to restore any recorded WinUSB
    /// adapters back to Windows Bluetooth before closing/quitting.
    pub(crate) fn auto_restore_on_exit(self: &Arc<Self>) {
        if !self.service.settings().auto_restore_driver || crate::driver::recorded_count(&self.config_dir()) == 0 {
            return;
        }
        tracing::info!("auto_restore_driver: restoring recorded WinUSB adapters before exit");
        if let Err(e) = crate::driver::restore_recorded(self) {
            tracing::warn!("auto_restore_driver: restore did not complete cleanly ({})", e.code);
        }
    }

    /// Routes a profile (or all eligible profiles) to an installed virtual audio
    /// cable and turns Smart Auto-Mic on in one step.
    fn auto_configure_mic(&self, target_name: Option<&str>) -> bool {
        let Ok(devices) = session_host::devices::render_devices() else {
            return false;
        };
        let now = cables(&devices);
        let _io = self.profiles_io.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = profiles::load(&self.config_dir());
        let (_, snap) = self.snapshot();
        let streamed = match snap.stream.state {
            StreamState::Streaming => snap.stream.profile.as_ref().and_then(|n| list.iter().find(|p| &p.name == n)),
            _ => None,
        }
        .cloned();
        let default_output = default_output_for_cables(&devices, &snap.stream, &list);
        let (changed, ready) = profiles::auto_configure_mic(&mut list, &now, default_output, target_name);
        if changed > 0 {
            let s = self.service.settings();
            let active = Some(s.last_profile.clone()).filter(|n| list.iter().any(|p| &p.name == n));
            if let Err(e) = self.save_profiles(&list, active) {
                tracing::warn!("audio.auto_configure_mic: profiles not saved: {}", e.code);
            } else if let Some(was) = streamed
                && let Some(p) = list.iter().find(|p| p.name == was.name)
                && (p.mic_device_id.as_str(), p.headset_mic.as_str())
                    != (was.mic_device_id.as_str(), was.headset_mic.as_str())
            {
                let mode = headset_mic_in_force(p, s.debug_mode);
                let _ = self.service.set_headset_mic(
                    mode,
                    mode.is_on().then(|| p.mic_device_id.clone()),
                    p.mic_auto_ignore_in_force(),
                    p.voice_codec_in_force(s.auto_codec),
                );
            }
        }
        ready
    }

    /// Settings > Shortcut keys: registers the keys saved (crate::hotkeys)
    /// and publishes the ones not in force. A service core has no desktop
    /// for them.
    pub fn apply_hotkeys(self: &Arc<Self>) {
        if kikulink_core::paths::service_mode() {
            return;
        }
        let settings = self.service.settings();
        let keys = settings.hotkeys.clone();
        // The desktop answers later: the thread that asks it publishes
        #[cfg(target_os = "linux")]
        crate::desktop_keys::set(keys);
        #[cfg(not(target_os = "linux"))]
        {
            let me = Arc::downgrade(self);
            let on_press: crate::hotkeys::OnPress = Arc::new(move |action| {
                if let Some(me) = me.upgrade() {
                    me.hotkey_pressed(action);
                }
            });
            let island_key = settings.island_enabled.then_some(settings.island_hotkey.as_str());
            let failed = crate::hotkeys::apply(&keys, island_key, &on_press);
            self.hotkeys_failed(failed);
        }
    }

    /// Publishes the shortcut keys not in force, if they changed
    pub(crate) fn hotkeys_failed(&self, failed: Vec<String>) {
        if self.with_snapshot(|s| s.hotkeys_failed != failed) {
            self.publish(Event::HotkeysFailed(failed));
        }
    }

    pub fn update_secondary_status(
        &self,
        id: &str,
        state: String,
        codec: String,
        bitrate_kbps: Option<u32>,
        volume: u8,
        error: Option<String>,
    ) {
        if let Some(list) = self.workers.update_status(id, state, codec, bitrate_kbps, volume, error) {
            self.publish(Event::SecondaryStreams(list));
        }
    }

    pub fn remove_secondary_worker(&self, id: &str) {
        let _ = id;
        let list = self.workers.remove_finished();
        self.publish(Event::SecondaryStreams(list));
    }

    /// The low-latency shortcut action (`hotkey_pressed`): flips the
    /// LE Audio low-latency setting and applies it at once
    fn hotkey_toggle_low_latency(&self) {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        s.le_audio_low_latency = !s.le_audio_low_latency;
        let next = s.le_audio_low_latency;
        if self.save_settings(s).is_ok() {
            self.service.apply_low_latency(next);
            tracing::info!("hotkey: low latency {}", if next { "on" } else { "off" });
        }
    }

    /// The EQ-cycle shortcut action (`hotkey_pressed`): the next preset
    fn hotkey_cycle_eq(self: &Arc<Self>) {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        let next = next_eq_preset(s.eq_preset);
        s.eq_preset = next;
        s.eq_enabled = next != 0;
        if self.save_settings(s).is_ok() {
            self.apply_saved_eq();
            tracing::info!("hotkey: EQ preset {next}");
        }
    }

    pub fn poll_automation(&self) {
        let settings = self.service.settings();
        let streaming = self.with_snapshot(|s| s.stream.state == StreamState::Streaming);
        let frames = self.service.stats().capture_frames.load(Ordering::Relaxed);
        let fg = if streaming && !settings.app_rules.is_empty() { win_sys::process::foreground_exe() } else { None };
        let mut stop_now = false;
        let (eq_rule_change, ll_change) = {
            let mut a = self.automation.lock().unwrap_or_else(|e| e.into_inner());
            if !streaming || settings.idle_disconnect_minutes == 0 {
                a.last_audio_at = None;
                a.last_capture_frames = frames;
            } else if a.last_audio_at.is_none() || frames > a.last_capture_frames {
                a.last_capture_frames = frames;
                a.last_audio_at = Some(Instant::now());
            } else if a
                .last_audio_at
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(u64::from(settings.idle_disconnect_minutes) * 60))
            {
                a.last_audio_at = None;
                stop_now = true;
            }

            step_app_rule(&mut a, fg.as_deref(), streaming, &settings)
        };

        if stop_now {
            tracing::info!("idle auto-disconnect: {} min continuous silence", settings.idle_disconnect_minutes);
            self.stop();
        }
        if let Some(rule_exe) = eq_rule_change {
            if let Some(ll) = ll_change {
                self.service.apply_low_latency(ll);
            }
            self.apply_saved_eq();
            self.publish(Event::ActiveAppRule(rule_exe));
        }
        // The time left on the battery follows the reports now and then
        self.refresh_battery_minutes();
    }

    /// Publishes the shortcut keys that the desktop holds, if they changed
    #[cfg(target_os = "linux")]
    pub(crate) fn desktop_keys(&self, keys: Option<BTreeMap<String, String>>) {
        if self.with_snapshot(|s| s.desktop_keys != keys) {
            self.publish(Event::DesktopKeys(keys));
        }
    }

    /// settings.set: saves `settings` and does what the change needs (a
    /// restart of the profile in use, the stream's equalizer, the shortcut
    /// keys, ...). Also for a setting the tray menu or a shortcut key changes.
    fn settings_set(self: &Arc<Self>, settings: Settings, service_elevated: Option<bool>) -> Result<Value, ErrorInfo> {
        let me = self;
        let non_admin = service_elevated == Some(false);
        let base = me.service.settings();
        if non_admin && admin_settings_change(&base, &settings) {
            return Err(crate::rules::needs_admin());
        }
        let merged = merge_settings(&base, &settings);
        if autostart_changed(&base, &merged) {
            apply_autostart(merged.start_with_windows, merged.start_minimized).map_err(|e| {
                tracing::warn!("start with Windows: {e}");
                err("settings.autostart_failed", "error.autostart")
            })?;
        }
        let chip = chip_changed(&base, &merged);
        let hotkey_changed = base.hotkeys != merged.hotkeys;
        let limit_changed = base.volume_limit != merged.volume_limit;
        let le_toggled = base.le_audio() != merged.le_audio();
        let auto_toggled = base.auto_codec != merged.auto_codec;
        let filter_toggled = base.adapter_filter_on() != merged.adapter_filter_on();
        let developer_off = base.developer_codecs() && !merged.developer_codecs();
        let developer_toggled = base.debug_mode != merged.debug_mode;
        let measure_toggled = base.measurements() != merged.measurements();
        let tws_off = base.tws_mixer() && !merged.tws_mixer();
        let sync_toggled = base.volume_sync != merged.volume_sync || base.mutes_output() != merged.mutes_output();
        let eq_changed = base.eq_enabled != merged.eq_enabled || base.eq_preset != merged.eq_preset;
        let proc_tuning_changed = base.process_priority != merged.process_priority || base.disable_power_throttling != merged.disable_power_throttling || base.dynamic_streaming_boost != merged.dynamic_streaming_boost || base.battery_eco_mode != merged.battery_eco_mode;
        // A device's equalizers switched off or on: the stream's
        // as it should be now
        let eq_toggled = base.device_modes.iter().filter(|(_, m)| m.eq_off).map(|(a, _)| a).ne(merged
            .device_modes
            .iter()
            .filter(|(_, m)| m.eq_off)
            .map(|(a, _)| a));
        {
            // Merged again into the settings as they are now:
            // another change may have been saved since `base`
            let _tx = me.service.settings_tx();
            let live_base = me.service.settings();
            if non_admin && admin_settings_change(&live_base, &settings) {
                return Err(crate::rules::needs_admin());
            }
            let merged = merge_settings(&live_base, &settings);
            me.save_settings(merged)?;
        }
        // Another microphone output for the PC audio link: its stable ID is
        // kept with it, for the time a driver update gives it a new ID
        if base.pc_link.mic_output != merged.pc_link.mic_output && !merged.pc_link.mic_output.is_empty() {
            let _look = me.device_look.enter();
            if let Ok((devices, stable)) = read_outputs() {
                me.follow_pc_link_output(&outputs_with_stable_ids(&devices, &stable));
            }
        }
        if proc_tuning_changed {
            crate::processes::apply_process_tuning(me);
        }
        if eq_changed {
            me.apply_saved_eq();
        }
        if chip {
            me.reload_adapter();
        }
        if limit_changed && me.classic.is_running() {
            let me = me.clone();
            tokio::spawn(async move { me.classic_rear_limit().await });
        }
        // The adapter list is the one of the old rules
        if filter_toggled {
            me.refresh_adapters();
        }
        if hotkey_changed {
            me.apply_hotkeys();
        }
        if eq_toggled {
            let (_, s) = me.snapshot();
            me.apply_call_sound(&s.stream);
        }
        // Measurements on / off (developer mode, or Features >
        // Measurements): the microphone pre-gain is its setting,
        // in force with it only. Off, the monitor and the
        // recording of Measurements end too
        if measure_toggled {
            let (_, s) = me.snapshot();
            let list = profiles::load(&me.config_dir());
            let on = me.service.settings().measurements();
            let gain = s.stream.profile.as_deref().and_then(|n| list.iter().find(|p| p.name == n));
            set_mic_gain(gain.map_or(0, |p| p.mic_gain_db), on);
            if !on {
                pipeline::mic_monitor::set_monitor(false, pipeline::mic_monitor::monitor_db());
                if let Err(e) = mic_record(&me.config_dir().join("measurements"), false) {
                    tracing::warn!("measurements off: {}", e.message.key);
                }
            }
        }
        // Tools > TWS gone (developer mode or its feature
        // off): the earbud shift and Mono, its tools, end
        if tws_off {
            me.end_channel_shift();
        }
        // Developer mode on / off: a classic stream of a profile
        // saved as On switches between On and Auto in place
        if developer_toggled {
            let (_, s) = me.snapshot();
            let list = profiles::load(&me.config_dir());
            let now = me.service.settings();
            let saved_on =
                |p: &&CoreProfile| !p.le_audio && p.headset_mic_mode() == HeadsetMic::On && !p.mic_device_id.is_empty();
            if let Some(p) =
                s.stream.profile.as_deref().and_then(|n| list.iter().find(|p| p.name == n)).filter(saved_on)
            {
                let mode = headset_mic_in_force(p, now.debug_mode);
                let kept = me.service.set_headset_mic(
                    mode,
                    Some(p.mic_device_id.clone()),
                    p.voice_codec_in_force(now.auto_codec),
                );
                tracing::info!(
                    "developer mode {}: headset microphone {} in place: {kept}",
                    if now.debug_mode { "on" } else { "off" },
                    mode.as_str()
                );
            }
        }
        // Auto-select on / off: a profile in use whose codec it
        // changes starts again (as a profile save does); Windows
        // Volume Sync or the output mute on / off: the profile in
        // use starts again (as when it was the profile's own setting)
        if auto_toggled || sync_toggled {
            let (_, s) = me.snapshot();
            let list = profiles::load(&me.config_dir());
            let in_use = s.stream.profile.as_deref().and_then(|n| list.iter().find(|p| p.name == n));
            let known = me.service.device_codecs();
            let own_settings = settings.developer_mode && settings.dev_overrides.auto_codec_settings;
            let auto_changes = |p: &CoreProfile| {
                let codecs = known.get(&p.device_address.to_uppercase());
                let same = same_after_auto_toggle(&s.stream, p, settings.auto_codec, codecs, own_settings);
                if same {
                    tracing::info!(
                        "Auto-select {}: profile {} streams the same, no restart",
                        if settings.auto_codec { "on" } else { "off" },
                        kikulink_core::diag::quoted(&p.name)
                    );
                }
                restart_for_auto(&s.stream, p) && !same
            };
            // An LE Audio microphone's rate chosen: set up again
            let mic_changes =
                |p: &CoreProfile| p.le_audio && mic_choice_matters(p) && restart_after_save(&s.stream, &p.name);
            let restart = |p: &&CoreProfile| {
                (auto_toggled && (auto_changes(p) || mic_changes(p)))
                    || (sync_toggled && restart_after_save(&s.stream, &p.name))
            };
            // Auto-select turned on after the codec stopped the
            // stream: the device connects again with Auto's
            // codec (issue #86)
            let after_stop =
                in_use.filter(|p| auto_toggled && settings.auto_codec && stopped_by_codec(&s.stream, &p.name));
            if let Some(p) = after_stop {
                tracing::info!(
                    "Auto-select on after the codec stopped profile {}: connecting again",
                    kikulink_core::diag::quoted(&p.name)
                );
                me.start_profile(&p.name.clone())?;
            } else if let Some(p) = in_use.filter(restart) {
                tracing::info!(
                    "Auto-select {}, volume sync {}, output mute {}: profile {} starts again",
                    if settings.auto_codec { "on" } else { "off" },
                    if settings.volume_sync { "on" } else { "off" },
                    if settings.mute_output { "on" } else { "off" },
                    kikulink_core::diag::quoted(&p.name)
                );
                me.restart_profile(&p.name.clone())?;
            } else if let Some(p) = in_use.filter(|p| auto_toggled && !p.le_audio && mic_choice_matters(p)) {
                // A call codec chosen: the classic stream's
                // voice link takes Auto's or the chosen one in
                // place, or the profile starts again
                let mode = headset_mic_in_force(p, me.service.settings().debug_mode);
                let codec = p.voice_codec_in_force(settings.auto_codec);
                if !me.service.set_headset_mic(mode, Some(p.mic_device_id.clone()), codec)
                    && restart_after_save(&s.stream, &p.name)
                {
                    tracing::info!(
                        "Auto-select {}: the call codec of profile {} changes, it starts again",
                        if settings.auto_codec { "on" } else { "off" },
                        kikulink_core::diag::quoted(&p.name)
                    );
                    me.restart_profile(&p.name.clone())?;
                }
            }
        }
        // Developer mode off while one of its codecs streams
        // (issue #86): the profile starts again without it
        let codec_restarted = developer_off && {
            let (_, s) = me.snapshot();
            let name = s.stream.profile.clone().filter(|_| streams_developer_codec(&s.stream));
            if let Some(name) = &name {
                tracing::info!(
                    "developer codecs off: profile {} streams a codec of developer mode, starts again",
                    kikulink_core::diag::quoted(name)
                );
                me.restart_profile(name)?;
            }
            name.is_some()
        };
        // Developer mode off while a profile streams with its
        // own packet size limit or SBC frame setup: it starts
        // again without them
        if developer_toggled && !codec_restarted {
            let (_, s) = me.snapshot();
            let now = me.service.settings();
            let list = profiles::load(&me.config_dir());
            let in_use = s.stream.profile.as_deref().and_then(|n| list.iter().find(|p| p.name == n));
            if let Some(p) = in_use
                .filter(|p| !now.debug_mode && streams_developer_setup(&s.stream, p, now.legacy_max_media_payload()))
            {
                tracing::info!(
                    "developer mode off: profile {} streams with a setup of developer mode, starts again",
                    kikulink_core::diag::quoted(&p.name)
                );
                me.restart_profile(&p.name.clone())?;
            }
        }
        // LE Audio on / off while a device is connected (issue
        // #86): the stack starts again at once, and the device
        // connects again over what is now on (its LE Audio
        // profile, or its classic one)
        if le_toggled {
            // LE Audio off: a device paired over LE only, whose
            // pairing gave a classic link key, gets its classic
            // side, listed and connecting over classic
            if !me.service.settings().le_audio() {
                let keys = kikulink_core::paths::link_keys_file(&me.config_dir());
                let keys = bt_store::link_keys::FileLinkKeyStore::open(&keys);
                if kikulink_core::devices::save_classic_sides(&me.config_dir(), keys.entries()) > 0 {
                    me.refresh_devices();
                }
            }
            let (_, s) = me.snapshot();
            let list = profiles::load(&me.config_dir());
            let in_use = s
                .stream
                .profile
                .as_deref()
                .filter(|n| restart_after_save(&s.stream, n))
                .and_then(|n| list.iter().find(|p| p.name == n));
            if let Some(p) = in_use {
                let le_on = me.service.settings().le_audio();
                let mut next = le_switched_profile(&list, p, le_on);
                // An LE Audio side saved (a scan found it) without
                // its profile yet: one from the classic one
                let le_saved = kikulink_core::devices::load_le(&me.config_dir())
                    .iter()
                    .any(|d| d.address.eq_ignore_ascii_case(&p.device_address));
                if le_on && next == p.name && !p.le_audio && le_saved {
                    let made = le_side_profile(&list, p);
                    next = made.name.clone();
                    let mut all = list.clone();
                    all.push(made);
                    let active = s.active_profile.clone();
                    me.save_profiles(&all, active)?;
                }
                tracing::info!(
                    "LE Audio {}: Bluetooth starts again, profile {} connects",
                    if le_on { "on" } else { "off" },
                    kikulink_core::diag::quoted(&next)
                );
                me.service.restart_adapter();
                me.publish_adapter_stopped();
                me.restart_profile(&next)?;
            }
        }
        // LE Audio on / off waits for the next scan or connection
        // while the stack is in use otherwise (v1's deferred text)
        let le_audio_deferred = le_toggled && me.service.le_audio_deferred();
        Ok(json(&SettingsApplied { le_audio_deferred }))
    }

    // ---- The tray menu and the shortcut keys --------------------------------

    /// A balloon with a message of the language files
    fn tell(&self, message: &Msg) {
        let text = kikulink_core::messages::format_printf(&self.tr(&message.key, &message.key), &message.args);
        // No title: as CoreState::hidden_to_tray
        (self.balloon)(BalloonRequest { title: String::new(), text, url: None });
    }

    /// Starts the UI, or shows `page` in the one that runs
    fn show_ui(&self, page: UiPage) {
        crate::system::allow_foreground();
        if !session_host::shell::launch_ui(page) {
            tracing::info!("the window could not be opened");
        }
    }

    /// Connects a profile for `who` ("tray", a shortcut key), where no
    /// window shows what comes of it: a failed start is told in a balloon
    pub(crate) fn connect_unseen(&self, name: &str, who: &str) {
        self.unseen_connect.store(true, Ordering::Release);
        if let Err(e) = self.start_profile(name) {
            self.unseen_connect.store(false, Ordering::Release);
            tracing::warn!("{who}: cannot connect: {}", e.code);
            self.tell(&e.message);
        }
    }

    /// Mutes the headset microphone or not (None: the other way round)
    pub(crate) fn mute_mic(self: &Arc<Self>, muted: Option<bool>, who: &str) {
        match self.save_tool_change(None, true, |p| tool_mic_muted(p, muted.unwrap_or(!p.mic_muted))) {
            Ok(_) => tracing::info!("{who}: microphone muted or unmuted"),
            Err(e) => tracing::info!("{who}: {}", e.code),
        }
    }

    /// The headset mode of the device in use, as the window's mode buttons
    /// (None: the next one)
    pub(crate) fn set_headset_mic(self: &Arc<Self>, mode: Option<ipc::HeadsetMicMode>, who: &str) {
        let developer = self.service.settings().debug_mode;
        let change =
            |p: &Profile| tool_headset_mic(p, mode.unwrap_or_else(|| next_headset_mode(p, developer)), developer);
        match self.save_tool_change(None, true, change) {
            Ok(_) => tracing::info!("{who}: headset mode"),
            Err(e) => tracing::info!("{who}: {}", e.code),
        }
    }

    /// The headphone volume to `volume` (0..127), while they report one
    pub(crate) fn set_volume(&self, volume: u8, who: &str) {
        let now = self.with_snapshot(|s| s.stream.volume.filter(|_| s.stream.state == StreamState::Streaming));
        match now {
            Some(now) if now == volume.min(127) => {}
            Some(_) => {
                tracing::info!("{who}: volume {}", volume.min(127));
                self.request_volume(volume.min(127));
            }
            None => tracing::info!("{who}: no volume to change"),
        }
    }

    /// The headphone volume up or down by `delta`, as stream.volume_step
    pub(crate) fn step_volume(&self, delta: i16, who: &str) {
        let stream = self.with_snapshot(|s| s.stream.clone());
        match volume_step(&stream, delta) {
            Ok(volume) => self.set_volume(volume, who),
            Err(e) => tracing::info!("{who}: {}", e.code),
        }
    }

    /// Turns the equalizers of the device in use off or on, as Home's EQ
    /// button (None: the other way round)
    pub(crate) fn turn_eq(self: &Arc<Self>, on: Option<bool>, who: &str) {
        let (_, s) = self.snapshot();
        let (Some(now), Some(p)) = (tray_eq(&s), profile_in_use(&s)) else {
            tracing::info!("{who}: no equalizer to turn on or off");
            return;
        };
        let on = on.unwrap_or(!now);
        if on == now {
            return;
        }
        let mut settings = s.settings.clone();
        settings.device_modes.entry(p.device_address.trim().to_uppercase()).or_default().eq_off = !on;
        match self.settings_set(settings, None) {
            Ok(_) => tracing::info!("{who}: equalizer {}", if on { "on" } else { "off" }),
            Err(e) => tracing::warn!("{who}: equalizer: {}", e.code),
        }
    }

    /// Mutes Windows' default output while connected or not, as the volume
    /// mixer's switch (None: the other way round). The profile in use starts
    /// again, as it does there.
    pub(crate) fn mute_output(self: &Arc<Self>, muted: Option<bool>, who: &str) {
        let (_, s) = self.snapshot();
        if !volume_mixer_on(&s.settings) {
            tracing::info!("{who}: the volume mixer is off");
            return;
        }
        let muted = muted.unwrap_or(!s.settings.mute_output);
        if muted == s.settings.mute_output {
            return;
        }
        let settings = Settings { mute_output: muted, ..s.settings.clone() };
        match self.settings_set(settings, None) {
            Ok(_) => tracing::info!("{who}: output mute {}", if muted { "on" } else { "off" }),
            Err(e) => {
                tracing::warn!("{who}: output mute: {}", e.code);
                self.tell(&e.message);
            }
        }
    }

    /// Restarts the A2DP stream
    pub(crate) fn resync(&self, who: &str) {
        if self.service.request_resync() {
            tracing::info!("{who}: restarting the stream");
        } else {
            tracing::info!("{who}: no A2DP stream streams");
        }
    }

    /// Gives the adapter to `to` (issue #1225), one hand-over at a time, on a
    /// thread of its own: the administrator prompt waits for the user
    pub(crate) fn switch_adapter(self: &Arc<Self>, to: Owner, who: &str) {
        if !cfg!(windows) {
            tracing::info!("{who}: the adapter keeps its driver on this system");
            return;
        }
        if self.adapter_switching.swap(true, Ordering::AcqRel) {
            tracing::info!("{who}: the adapter is being handed over already");
            return;
        }
        /// Until the hand-over ended, however it did
        struct Switching(Arc<CoreState>);
        impl Drop for Switching {
            fn drop(&mut self) {
                self.0.adapter_switching.store(false, Ordering::Release);
                self.0.update_tray();
            }
        }
        let switching = Switching(self.clone());
        self.update_tray();
        tracing::info!("{who}: the adapter goes to {to:?}");
        let spawned = std::thread::Builder::new().name("adapter-switch".into()).spawn(move || {
            switching.0.switch_adapter_now(to);
        });
        if let Err(e) = spawned {
            tracing::error!("the adapter's hand-over did not start: {e}");
        }
    }

    fn switch_adapter_now(self: &Arc<Self>, to: Owner) {
        if crate::driver::helper_running() {
            tracing::info!("adapter: its driver is being changed already");
            return;
        }
        // As it is now: the menu may be older
        self.refresh_adapters();
        let own_driver = self.service.settings().own_driver();
        let step = self.with_snapshot(|s| adapter_switch::step(&s.adapter, &s.settings.adapter_id, own_driver, to));
        match step {
            Step::Ask(why) => self.ask_about_adapter(why),
            Step::Nothing => tracing::info!("adapter: Windows has it already"),
            Step::Connect => self.connect_last(),
            Step::Release(id) => {
                self.stop();
                match adapter_switch::release(self, &id) {
                    Ok(()) => self.tell(&Msg::new("tray.adapter_returned")),
                    Err(e) => self.hand_over_failed(&e),
                }
            }
            Step::Bind(id) if adapter_switch::windows_needs(&id) => {
                self.ask_about_adapter("Windows uses more than headphones through it");
            }
            Step::Bind(id) => match adapter_switch::bind(self, &id) {
                Ok(false) => self.connect_last(),
                Ok(true) => self.tell(&Msg::new("ui.adapter.restart_needed_hint")),
                Err(e) => self.hand_over_failed(&e),
            },
        }
    }

    /// The user decides about the adapter in the window
    fn ask_about_adapter(&self, why: &str) {
        tracing::info!("adapter: the window asks first: {why}");
        self.show_ui(UiPage::Adapter);
    }

    fn hand_over_failed(&self, e: &ErrorInfo) {
        tracing::warn!("adapter: not handed over: {}", e.code);
        self.tell(&e.message);
    }

    /// Connects the device last used, unless one is connected; the window
    /// opens where there is none yet
    fn connect_last(&self) {
        let (_, s) = self.snapshot();
        if !matches!(s.stream.state, StreamState::Idle | StreamState::Error) {
            return;
        }
        match device_to_connect(&s) {
            Some(profile) => self.connect_unseen(&profile, "adapter"),
            None => self.show_ui(UiPage::Main),
        }
    }

    /// A shortcut key was pressed (on the key's thread, or hotkey.press)
    pub(crate) fn hotkey_pressed(self: &Arc<Self>, action: HotkeyAction) {
        let name = action.as_str();
        let who = format!("shortcut key {name}");
        match action {
            HotkeyAction::Resync => self.resync(&who),
            HotkeyAction::LowLatencyToggle => self.hotkey_toggle_low_latency(),
            HotkeyAction::EqCycle => self.hotkey_cycle_eq(),
            HotkeyAction::ConnectToggle | HotkeyAction::NextDevice | HotkeyAction::Disconnect => {
                let (_, s) = self.snapshot();
                let start = if action == HotkeyAction::NextDevice {
                    next_device(&s)
                } else {
                    if !matches!(s.stream.state, StreamState::Idle | StreamState::Error) {
                        tracing::info!("{who}: disconnecting");
                        self.stop();
                        return;
                    }
                    if action == HotkeyAction::Disconnect {
                        tracing::info!("{who}: nothing is connected");
                        return;
                    }
                    device_to_connect(&s)
                };
                let Some(profile) = start else {
                    tracing::info!("{who}: no other device to connect");
                    return;
                };
                tracing::info!("{who}: connecting");
                // A manual start: one broadcast at a time, like the IPC arms
                // (auto-reconnect is exempt).
                self.end_classic_for_manual_start_blocking(&profile);
                self.connect_unseen(&profile, &who);
            }
            HotkeyAction::MicMute => self.mute_mic(None, &who),
            HotkeyAction::HeadsetMode => self.set_headset_mic(None, &who),
            HotkeyAction::VolumeUp => self.step_volume(ipc::HOTKEY_VOLUME_STEP, &who),
            HotkeyAction::VolumeDown => self.step_volume(-ipc::HOTKEY_VOLUME_STEP, &who),
            HotkeyAction::EqToggle => self.turn_eq(None, &who),
            HotkeyAction::MuteOutput => self.mute_output(None, &who),
            HotkeyAction::OpenWindow => self.show_ui(UiPage::Main),
            // Without a tray icon there is no tray window either
            HotkeyAction::OpenFlyout => self.show_ui(if cfg!(windows) { UiPage::Flyout } else { UiPage::Main }),
            HotkeyAction::AdapterConnect => self.switch_adapter(Owner::KikuLink, &who),
            HotkeyAction::AdapterToWindows => self.switch_adapter(Owner::Windows, &who),
            HotkeyAction::NoiseCancellation | HotkeyAction::NoiseTransparency | HotkeyAction::NoiseAdaptive => {
                let Some(mode) = action.noise_mode() else { return };
                match self.service.toggle_noise_control(mode) {
                    Some(asked) => tracing::info!("shortcut key {name}: {asked:?}"),
                    None => tracing::info!("shortcut key {name}: the earbuds take no {mode:?} now"),
                }
            }
            HotkeyAction::NoiseCycle => match self.service.cycle_noise_control() {
                Some(mode) => tracing::info!("shortcut key {name}: {mode:?}"),
                None => tracing::info!("shortcut key {name}: no earbuds with noise control"),
            },
            HotkeyAction::NoiseOff => {
                if !self.service.set_noise_control(ipc::NoiseMode::Off) {
                    tracing::info!("shortcut key {name}: the earbuds take no Off now");
                }
            }
        }
    }

    /// Start with Windows: at start the Run value of v1 and 2.0.x
    /// ("A2DPWB") is taken over when it names v1 or a core (when
    /// `replaces_v1`), and ours ("KikuLink") is written when it is missing
    /// or names a copy of the core that is gone (the program moved). One
    /// naming another copy of the core that exists (the installed copy while
    /// a test build runs) is left alone; the settings toggle still writes
    /// it. See autostart_plan. The values are read and written by the
    /// session host (the agent's user's when the agent does the session's
    /// work).
    pub fn refresh_autostart(&self, replaces_v1: bool) {
        use crate::system::autostart::{OLD_VALUE_NAME, VALUE_NAME};
        use session_host::autostart::get;
        // Service mode: the Run value belongs to the per-user core
        // (apply_autostart)
        if kikulink_core::paths::service_mode() {
            return;
        }
        let s = self.service.settings();
        let (current, old) = match (get(VALUE_NAME), get(OLD_VALUE_NAME)) {
            (Ok(c), Ok(o)) => (c, o),
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!("cannot read the start with Windows entry: {e}");
                return;
            }
        };
        let plan =
            autostart_plan(current.as_deref(), old.as_deref(), s.start_with_windows, replaces_v1, |p| p.exists());
        if plan.ours == AutostartFix::Keep {
            tracing::debug!("start with Windows entry kept: {}", current.as_deref().unwrap_or_default());
        } else {
            tracing::info!("start with Windows entry {:?}: was {}", plan.ours, current.as_deref().unwrap_or_default());
            if let Err(e) = apply_autostart(plan.ours == AutostartFix::Write, s.start_minimized) {
                tracing::warn!("cannot refresh the start with Windows entry: {e}");
                // The old entry still starts the program: keep it
                return;
            }
        }
        if plan.remove_old {
            tracing::info!("old start with Windows entry {OLD_VALUE_NAME} removed: was {}", old.unwrap_or_default());
            if let Err(e) = session_host::autostart::remove(OLD_VALUE_NAME) {
                tracing::warn!("cannot remove the old start with Windows entry {OLD_VALUE_NAME}: {e}");
            }
            // Disabled in Task Manager's Startup tab stays disabled
            match session_host::autostart::carry_startup_approved(OLD_VALUE_NAME, VALUE_NAME) {
                Ok(true) => {
                    tracing::info!("Task Manager's startup state of {OLD_VALUE_NAME} carried over to {VALUE_NAME}")
                }
                Ok(false) => {}
                Err(e) => tracing::warn!("cannot carry over Task Manager's startup state of {OLD_VALUE_NAME}: {e}"),
            }
        }
    }

    // ---- Notifications ------------------------------------------------------

    pub(crate) fn tr(&self, key: &str, default: &str) -> String {
        kikulink_core::messages::translate(&self.service.settings().language, key, default)
    }

    /// A template from app/lang filled with its printf-style arguments
    fn fmt(&self, key: &str, default: &str, args: &[String]) -> String {
        kikulink_core::messages::format_printf(&self.tr(key, default), args)
    }

    /// Offers a notification to the gate (crate alerts): shown when the
    /// settings allow its kind ([`AlertKind::allowed`]) and it is not too
    /// soon after the one before
    fn notify(&self, kind: AlertKind, request: BalloonRequest) {
        if !kind.allowed(&self.service.settings()) {
            return;
        }
        let text = request.text.replace('\n', " / ");
        match self.alerts.show(kind, request, Instant::now()) {
            Some(shown) => tracing::info!("notification {kind:?} ({shown:?}): {text}"),
            None => tracing::debug!("notification {kind:?}: told moments ago, quiet ({text})"),
        }
    }

    // ---- Crash reports -------------------------------------------------------

    /// Lists the crash reports not dismissed yet, if they changed; one not
    /// told yet is told once
    fn refresh_crashes(&self) {
        let now = crate::crashes::unseen(&self.config_dir(), &self.service.settings());
        if !self.with_snapshot(|s| s.crashes != now) {
            return;
        }
        if let Some(c) = now.first() {
            let fresh = {
                let mut told = self.crash_told.lock().unwrap_or_else(|e| e.into_inner());
                let fresh = told.as_deref() != Some(c.name.as_str());
                if fresh {
                    *told = Some(c.name.clone());
                }
                fresh
            };
            if fresh {
                let text = self.fmt(
                    "notify.crash",
                    "KikuLink found an error report from %s. Open Diagnostics to see it.",
                    std::slice::from_ref(&c.time),
                );
                self.notify(
                    AlertKind::CrashReport,
                    BalloonRequest { title: String::new(), text, url: None, level: BalloonLevel::Warning },
                );
            }
        }
        self.publish(Event::Crashes(now));
    }

    /// The reports shown were seen: only newer ones are shown from now on
    fn crashes_seen(&self) {
        let Some(newest) = self.with_snapshot(|s| s.crashes.first().map(|c| c.name.clone())) else { return };
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        crate::crashes::mark_seen(&mut s, &newest);
        if let Err(e) = s.save(&self.config_dir()) {
            tracing::warn!("cannot save the settings: {e}");
        }
        self.service.set_settings(s);
        self.publish(Event::Crashes(Vec::new()));
    }

    // ---- Device report -------------------------------------------------------

    /// A second passed (the sampler): `packets` and `lost`, the stream's
    /// cumulative counters
    pub fn record_playing(&self, packets: u64, lost: u64, slept: bool) {
        let day = play_record::today();
        let second = self.with_snapshot(|s| Second::of(s, packets, lost, day, slept));
        let mut record = self.play_record.lock().unwrap_or_else(|e| e.into_inner());
        let ask = record.second(second);
        if self.with_snapshot(|s| s.works_report != ask) {
            self.publish(Event::WorksReport(ask));
        }
    }

    /// The question for a device report was answered or dismissed
    fn works_answered(&self) {
        let mut record = self.play_record.lock().unwrap_or_else(|e| e.into_inner());
        record.answered(play_record::today());
        self.publish(Event::WorksReport(None));
    }

    /// The broadcast's level and follow saved as they are now (when changed)
    fn remember_broadcast_volume(&self) {
        let level = kikulink_core::broadcast_volume::level();
        let follow = kikulink_core::broadcast_volume::follows();
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if s.other.get(AURACAST_VOLUME).and_then(Value::as_u64) == Some(u64::from(level))
            && s.other.get(AURACAST_FOLLOW).and_then(Value::as_bool) == Some(follow)
        {
            return;
        }
        s.other.insert(AURACAST_VOLUME.into(), Value::from(level));
        s.other.insert(AURACAST_FOLLOW.into(), Value::Bool(follow));
        if let Err(e) = s.save(&self.config_dir()) {
            tracing::warn!("cannot save the settings: {e}");
        }
        self.service.set_settings(s);
    }

    /// The UI hid its window to the tray (app.hidden_to_tray): v1's "still
    /// running in the tray" balloon, once
    pub fn hidden_to_tray(&self) {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if s.other.get(TRAY_HINT_SHOWN).and_then(Value::as_bool) == Some(true) {
            return;
        }
        // No title: Windows heads the notification with the app's name
        // already (issue #86: the name three times)
        self.notify(
            AlertKind::TrayHint,
            BalloonRequest {
                title: String::new(),
                text: self.tr("tray.minimized_hint", "KikuLink is still running in the system tray."),
                url: None,
                level: BalloonLevel::Info,
            },
        );
        s.other.insert(TRAY_HINT_SHOWN.into(), Value::Bool(true));
        if let Err(e) = s.save(&self.config_dir()) {
            tracing::warn!("cannot save the settings: {e}");
        }
        self.service.set_settings(s);
    }

    /// Settings > Notifications: "Send a test notification". Shown whatever
    /// the switches say (the user asked for it); two in a row still keep a
    /// moment apart
    fn notify_test(&self) {
        let text = self.tr("notify.test", "This is a test notification from KikuLink.");
        let request = BalloonRequest { title: String::new(), text, url: None, level: BalloonLevel::Info };
        match self.alerts.show(AlertKind::Test, request, Instant::now()) {
            Some(shown) => tracing::info!("test notification ({shown:?})"),
            None => tracing::debug!("test notification: one was just shown"),
        }
    }

    /// The headphones' battery level reported (HFP, or the lowest bud):
    /// shown, and the battery notifications when they are due
    fn battery_level(self: &Arc<Self>, s: &Snapshot, stream: &mut StreamStatus, v: u8) {
        stream.battery = Some(v);
        stream.battery_refused = false;
        let (level, charging) = battery_to_alert(stream);
        let settings = self.service.settings();
        let (low, critical) = (settings.battery_low_percent, settings.battery_critical_percent);
        let now = Instant::now();
        let (alert, minutes) = {
            let mut b = self.battery.lock().unwrap_or_else(|e| e.into_inner());
            let alert = b.report(level, charging, low, critical, now);
            (alert, b.minutes_left(now))
        };
        stream.battery_minutes_left = minutes.map(|m| m.min(u32::from(u16::MAX)) as u16);
        match alert {
            BatteryAlert::None => {}
            BatteryAlert::Low => {
                let bud = low_bud(stream, low);
                self.battery_balloon(
                    s,
                    AlertKind::BatteryLow,
                    "notify.battery_low",
                    "%s: battery low (%d%%)",
                    bud,
                    level,
                    minutes,
                );
            }
            BatteryAlert::Critical => {
                let bud = low_bud(stream, critical);
                self.battery_balloon(
                    s,
                    AlertKind::BatteryCritical,
                    "notify.battery_critical",
                    "%s: battery almost empty (%d%%)",
                    bud,
                    level,
                    minutes,
                );
                self.arm_critical_timer();
            }
        }
    }

    /// A battery notification: the streamed device (and the earbud when only
    /// one of the two is low), the level, and the time left when it is known
    #[allow(clippy::too_many_arguments)]
    fn battery_balloon(
        &self,
        s: &Snapshot,
        kind: AlertKind,
        key: &str,
        default: &str,
        bud: Option<(bool, u8)>,
        level: u8,
        minutes: Option<u32>,
    ) {
        let mut subject = streamed_device(s).unwrap_or("KikuLink").to_owned();
        if let Some((left, _)) = bud {
            let side = if left {
                self.tr("notify.bud_left", "left earbud")
            } else {
                self.tr("notify.bud_right", "right earbud")
            };
            subject = format!("{subject} ({side})");
        }
        let mut text = self.fmt(key, default, &[subject, level.to_string()]);
        if let Some(m) = minutes {
            text.push('\n');
            text.push_str(&self.fmt("notify.battery_time_left", "About %d min left", &[m.to_string()]));
        }
        let icon = if kind == AlertKind::BatteryCritical { BalloonLevel::Error } else { BalloonLevel::Warning };
        self.notify(kind, BalloonRequest { title: String::new(), text, url: None, level: icon });
    }

    /// The critical battery notification comes again while the level stays
    /// below its threshold ([`crate::alerts::CRITICAL_EVERY`])
    fn arm_critical_timer(self: &Arc<Self>) {
        let seq = self.critical_timer.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(crate::alerts::CRITICAL_EVERY);
            me.critical_battery_tick(seq);
        });
    }

    /// The critical battery timer's turn: the level is still low (and not on
    /// the charger), so it is told again and the timer armed anew
    fn critical_battery_tick(self: &Arc<Self>, seq: u64) {
        if self.critical_timer.load(Ordering::Acquire) != seq {
            return;
        }
        let settings = self.service.settings();
        let critical = settings.battery_critical_percent;
        let now = Instant::now();
        let (_, s) = self.snapshot();
        let (level, charging) = battery_to_alert(&s.stream);
        let (due, minutes) = {
            let mut b = self.battery.lock().unwrap_or_else(|e| e.into_inner());
            (b.critical_again(level, charging, critical, now), b.minutes_left(now))
        };
        if !due {
            return;
        }
        let bud = low_bud(&s.stream, critical);
        self.battery_balloon(
            &s,
            AlertKind::BatteryCritical,
            "notify.battery_critical",
            "%s: battery almost empty (%d%%)",
            bud,
            level,
            minutes,
        );
        self.arm_critical_timer();
    }

    /// The time left on the battery as the reports tell it, into the snapshot
    /// (every few seconds by the automation watch; published when it changed)
    fn refresh_battery_minutes(&self) {
        let now = Instant::now();
        {
            let mut last = self.battery_time.lock().unwrap_or_else(|e| e.into_inner());
            if now.saturating_duration_since(*last) < Duration::from_secs(5) {
                return;
            }
            *last = now;
        }
        let minutes = self.battery.lock().unwrap_or_else(|e| e.into_inner()).minutes_left(now);
        let next = minutes.map(|m| m.min(u32::from(u16::MAX)) as u16);
        let mut g = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        let stream = &mut g.1.stream;
        if stream.battery.is_none() || stream.state != StreamState::Streaming || stream.battery_minutes_left == next {
            return;
        }
        stream.battery_minutes_left = next;
        g.0 += 1;
        let event = Event::Stream(g.1.stream.clone());
        let _ = self.events.send((g.0, Arc::new(event)));
    }

    /// The stream's EQ as the settings choose it now: the game preset while
    /// it is on, else the profile's own
    fn game_eq(&self, profile: Option<&CoreProfile>) -> Option<MediaEq> {
        let settings = self.service.settings();
        let own = profile.filter(|p| !self.eq_off(&p.device_address)).map(|p| &p.media_eq);
        if let Some(preset) = self.automation.lock().unwrap_or_else(|e| e.into_inner()).active_rule_eq {
            return eq_for(own, preset != 0, preset);
        }
        eq_for(own, settings.eq_enabled, settings.eq_preset)
    }

    /// Applies the EQ of the profile in use (after the EQ settings changed
    /// while it streams)
    fn apply_saved_eq(&self) {
        let (_, s) = self.snapshot();
        let profile = s
            .stream
            .profile
            .as_deref()
            .and_then(|n| profiles::load(&self.config_dir()).into_iter().find(|p| p.name == n));
        media_eq::apply(self.game_eq(profile.as_ref()).as_ref());
    }

    /// A weak link's balloon, once per crossing of the alert threshold
    fn signal_alert(&self, rssi: i8) {
        let settings = self.service.settings();
        if !settings.signal_alert_enabled {
            self.signal_warned.store(false, Ordering::Release);
            return;
        }
        let mut warned = self.signal_warned.load(Ordering::Acquire);
        let due = signal_alert_due(&mut warned, i32::from(rssi), settings.signal_alert_threshold);
        self.signal_warned.store(warned, Ordering::Release);
        if !due {
            return;
        }
        let device =
            self.with_snapshot(|s| streamed_device(s).map(str::to_owned)).unwrap_or_else(|| "KikuLink".to_owned());
        let text = self.fmt("notify.signal_weak", "%s: signal weak (%d dBm)", &[device, rssi.to_string()]);
        self.notify(
            AlertKind::SignalWeak,
            BalloonRequest { title: String::new(), text, url: None, level: BalloonLevel::Warning },
        );
    }

    /// A new connection streams with its codec settled (the stream info
    /// comes after the Streaming state on a first connection, before it on a
    /// reconnect): the balloon with what it runs ([`connected_balloon`]),
    /// once, when the setting is on. A battery not reported yet is waited
    /// for a moment (issue #86: the balloon came before it on some devices)
    fn announce_connected(self: &Arc<Self>) {
        let (_, s) = self.snapshot();
        if s.stream.state != StreamState::Streaming || s.stream.info.is_none() {
            return;
        }
        if !self.service.settings().notify_connected {
            self.connect_announce.store(false, Ordering::Release);
            return;
        }
        if !self.connect_announce.load(Ordering::Acquire) {
            return;
        }
        if s.stream.battery.is_none() && !s.stream.battery_refused && self.wait_for_battery() {
            return;
        }
        if !self.connect_announce.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some(b) = connected_balloon(&s.settings.language, streamed_device(&s), &s.stream) else { return };
        self.notify(AlertKind::Connected, b);
    }

    /// Whether the balloon still waits for the battery; the first call
    /// starts the wait, which ends here again without a report. A wait left
    /// by an earlier connection finds this one's later deadline.
    fn wait_for_battery(self: &Arc<Self>) -> bool {
        let now = Instant::now();
        let mut deadline = self.battery_deadline.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = *deadline {
            return now < d;
        }
        *deadline = Some(now + BATTERY_WAIT);
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(BATTERY_WAIT);
            me.announce_connected();
        });
        true
    }

    /// Opt-in: builds a privacy-scrubbed hardware/codec compatibility report
    /// and posts it in the background (deduplicated per UTC day).
    fn maybe_send_compat_report(&self, s: &Snapshot, stream: &StreamStatus, failed_key: Option<&str>) {
        if !self.service.settings().share_compat_data || cfg!(test) {
            return;
        }
        let Some(report) = self.build_compat_report(s, stream, failed_key) else {
            return;
        };
        let config_dir = self.config_dir();
        let lock = self.compat_cache_lock.clone();
        std::thread::spawn(move || {
            let day = kikulink_core::compat_report::utc_today();
            let key = kikulink_core::compat_report::dedup_key(&report, &day);
            {
                let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
                let cache = kikulink_core::compat_report::CompatCache::load(&config_dir, &day);
                if cache.contains(&day, &key) {
                    return;
                }
            }
            let url = kikulink_core::compat_report::compat_url();
            match kikulink_core::compat_report::submit_report(url, &report) {
                Ok(status) => {
                    tracing::debug!("compat telemetry: {status:?} ({}:{})", report.adapter_vid, report.adapter_pid);
                    let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let mut cache = kikulink_core::compat_report::CompatCache::load(&config_dir, &day);
                    cache.mark(&day, key);
                    if let Err(e) = cache.save(&config_dir) {
                        tracing::debug!("compat telemetry: cache save failed: {e}");
                    }
                }
                Err(e) => {
                    tracing::debug!("compat telemetry: submit skipped/failed: {e}");
                }
            }
        });
    }

    fn build_compat_report(
        &self,
        s: &Snapshot,
        stream: &StreamStatus,
        failed_key: Option<&str>,
    ) -> Option<kikulink_core::compat_report::CompatReport> {
        use kikulink_core::compat_report as cr;
        if stream.broadcast.is_some() {
            return None;
        }
        let profile_name = stream.profile.as_deref()?;
        let profile = s.profiles.iter().find(|p| p.name == profile_name)?;
        let active_adapter = s.adapter.active.as_ref();
        let adapter_info = s
            .adapter
            .active_instance
            .as_deref()
            .and_then(|id| s.adapter.adapters.iter().find(|a| a.instance_id == id))
            .or_else(|| {
                active_adapter.and_then(|act| s.adapter.adapters.iter().find(|a| a.vid == act.vid && a.pid == act.pid))
            })
            .or_else(|| {
                (!s.settings.adapter_id.is_empty())
                    .then(|| s.adapter.adapters.iter().find(|a| a.instance_id == s.settings.adapter_id))
                    .flatten()
            });
        let (vid, pid, vendor_raw, chip_raw, bt_ver_raw) = if let Some(act) = active_adapter {
            (act.vid, act.pid, act.vendor.as_str(), act.chip.as_deref(), act.bt_version.as_deref())
        } else {
            let info = adapter_info?;
            (info.vid, info.pid, info.vendor.as_str(), info.realtek_chip.as_deref(), info.bt_version.as_deref())
        };

        let addr_upper = profile.device_address.to_ascii_uppercase();
        let known_codecs = self.service.device_codecs().get(&addr_upper).cloned();
        let device_name_raw = s
            .devices
            .iter()
            .find(|d| d.address.eq_ignore_ascii_case(&profile.device_address))
            .map(|d| d.name.as_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(&profile.device_name);

        let info = stream.info.as_ref();
        let is_failed = failed_key.is_some();
        let fallback_occurred = !is_failed && info.is_some_and(|i| i.requested_codec.is_some());
        let outcome = if is_failed {
            "failed"
        } else if fallback_occurred {
            "fallback"
        } else if info.is_some() {
            "connected"
        } else {
            return None;
        };

        let transport = if info.is_some_and(|i| i.le.is_some()) {
            "le_audio"
        } else if profile.hearing_aid {
            "asha"
        } else if profile.le_audio {
            "le_audio"
        } else {
            "a2dp"
        };

        let requested_codec = if is_failed {
            cr::normalize_codec_key(&profile.codec)
        } else {
            info.and_then(|i| i.requested_codec.as_deref())
                .and_then(cr::normalize_codec_key)
                .or_else(|| cr::normalize_codec_key(&profile.codec))
        };
        let selected_codec = if is_failed { None } else { info.and_then(|i| cr::normalize_codec_key(&i.codec)) };
        let app_version = kikulink_core::update::current_version();

        Some(cr::CompatReport {
            app_version: app_version.to_owned(),
            arch: cr::detect_arch().to_owned(),
            channel: cr::detect_channel(app_version).to_owned(),
            install_mode: cr::detect_install_mode(s.service_mode, std::env::current_exe().ok().as_deref()).to_owned(),
            windows_build: audio_capture::windows_build(),
            adapter_vid: cr::format_hex_id(vid),
            adapter_pid: cr::format_hex_id(pid),
            adapter_vendor: cr::sanitize_adapter_vendor(vendor_raw),
            adapter_chip: cr::sanitize_adapter_chip(chip_raw),
            adapter_bt_version: cr::normalize_bt_version(bt_ver_raw),
            adapter_le_audio: adapter_info.and_then(|a| a.le_audio).or(s.adapter.le_audio),
            adapter_driver: adapter_info.map_or("unknown", |a| cr::driver_kind_key(a.driver)).to_owned(),
            adapter_fw_status: cr::firmware_status(adapter_info, s.adapter.rom_firmware).to_owned(),
            device_oui: cr::extract_oui(&profile.device_address),
            device_model: cr::sanitize_device_model(device_name_raw),
            device_vendor: known_codecs.as_ref().and_then(|k| k.vendor.clone()).filter(|v| !v.is_empty()),
            le_mode: cr::normalize_le_mode(&s.settings.le_mode).to_owned(),
            transport: transport.to_owned(),
            multi_adapter: !s.secondary_streams.is_empty(),
            offered_codecs: known_codecs.as_ref().map(|k| cr::normalize_offered_codecs(&k.keys)).unwrap_or_default(),
            requested_codec,
            selected_codec,
            fallback_occurred,
            sample_rate_hz: info.map(|i| i.sample_rate).filter(|&r| (8_000..=384_000).contains(&r)),
            bit_depth: info.map(|i| i.bits).filter(|&b| (8..=32).contains(&b)).map(|b| b as u8),
            bitrate_kbps: info.map(|i| i.bitrate_kbps).filter(|&b| b <= 4_000),
            abr: info.map(|i| i.abr),
            low_latency: info.map(|i| i.low_latency),
            outcome: outcome.to_owned(),
            error_code: failed_key.and_then(|k| cr::normalize_error_code(Some(k))),
            codec_stop_kind: if is_failed {
                stream.codec_stop.as_ref().map(|c| cr::codec_stop_kind_key(c.kind).to_owned())
            } else {
                None
            },
        })
    }

    /// The automatic check found a newer release: a balloon whose click
    /// opens its page (v1), until [`Self::update_told`]. `repeat`: at every
    /// daily check, as on Windows; else once per release
    fn announce_update(&self, u: &UpdateState, repeat: bool) {
        let Some(a) = &u.available else { return };
        let s = self.service.settings();
        if s.other.get(UPDATE_NOTIFIED).and_then(Value::as_str) == Some(a.version.as_str()) {
            tracing::debug!("update: {} was told of already, no notification", a.version);
            return;
        }
        self.notify(AlertKind::Update, update_balloon(&s.language, a, &u.current_version));
        if !repeat {
            self.update_told(&a.version);
        }
    }

    /// No notification about the release `version` any more: Settings has it.
    /// app.update_later: the user answered the window's question about it.
    fn update_told(&self, version: &str) {
        let _tx = self.service.settings_tx();
        let mut s = self.service.settings();
        if s.other.get(UPDATE_NOTIFIED).and_then(Value::as_str) == Some(version) {
            return;
        }
        s.other.insert(UPDATE_NOTIFIED.into(), Value::from(version));
        if let Err(e) = s.save(&self.config_dir()) {
            tracing::warn!("cannot save the settings: {e}");
        }
        self.service.set_settings(s);
    }

    /// The stream stopped (Idle or Error) after it was under way: the
    /// user's own Disconnect is no news, nor is a restart for a saved
    /// profile. A connection lost is told when the setting asks for it, an
    /// error that stopped the sound always
    fn announce_ended(&self, was: StreamState, now: StreamState, m: &kikulink_core::Msg) {
        if self.restarting.load(Ordering::Acquire)
            || !matches!(was, StreamState::Connecting | StreamState::Streaming | StreamState::Reconnecting)
        {
            return;
        }
        if is_disconnect(m) {
            if was == StreamState::Connecting {
                return;
            }
            let device =
                self.with_snapshot(|s| streamed_device(s).map(str::to_owned)).unwrap_or_else(|| "KikuLink".to_owned());
            let text = self.fmt("notify.disconnected", "%s disconnected", &[device]);
            self.notify(
                AlertKind::Disconnected,
                BalloonRequest { title: String::new(), text, url: None, level: BalloonLevel::Info },
            );
            return;
        }
        if now == StreamState::Error && was == StreamState::Streaming {
            let (_, s) = self.snapshot();
            let reason = match s.stream.codec_stop.as_ref() {
                Some(stop) => codec_stop_text(&s.settings.language, stop),
                None => self.tr("status.error", "Error"),
            };
            let text = self.fmt("notify.stream_error", "Playback stopped: %s", &[reason]);
            self.notify(
                AlertKind::StreamError,
                BalloonRequest { title: String::new(), text, url: None, level: BalloonLevel::Error },
            );
        }
    }

    /// The headset microphone did not open (a MIC_NOTES message): told once
    /// per connection, unless the profile's microphone is switched off
    fn announce_mic_failed(&self, message: &Msg) {
        if !ipc::MIC_NOTES.contains(&message.key.as_str()) {
            return;
        }
        let (_, s) = self.snapshot();
        let muted = s
            .stream
            .profile
            .as_deref()
            .and_then(|name| s.profiles.iter().find(|p| p.name == name))
            .is_some_and(|p| p.mic_muted);
        if muted {
            return;
        }
        let default = match message.key.as_str() {
            "error.headset_mic_loop" => {
                "This would send the microphone into the device that plays to the headphones. Choose another Input Source on Audio Devices."
            }
            "status.headset_mic_failed" => "The headphones did not open their microphone. Playback continues normally.",
            _ => "The microphone output could not be opened. Playback continues normally.",
        };
        let lang = self.service.settings().language;
        let template = kikulink_core::messages::translate(&lang, &message.key, default);
        let note = kikulink_core::messages::format_printf(&template, &message.args);
        let device = streamed_device(&s).unwrap_or("KikuLink").to_owned();
        let text = self.fmt("notify.mic_failed", "%s: %s", &[device, note]);
        self.notify(
            AlertKind::MicFailed,
            BalloonRequest { title: String::new(), text, url: None, level: BalloonLevel::Error },
        );
    }
    // ---- Audio rates (flow) ------------------------------------------------

    pub fn set_rates(&self, r: Option<AudioRates>) {
        *self.rates.lock().unwrap_or_else(|e| e.into_inner()) = r;
    }

    pub fn rates(&self) -> Option<AudioRates> {
        *self.rates.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A chip script read for the adapter `instance_id`: what cannot run,
    /// what may change the chip, what its vendor never takes from a script
    fn check_script(
        &self,
        instance_id: &str,
        text: &str,
    ) -> (Result<bt_chips::script::Script, Vec<String>>, ScriptCheck) {
        let parsed = bt_chips::script::parse(text);
        let (_, s) = self.snapshot();
        let vendor = s
            .adapter
            .adapters
            .iter()
            .find(|a| a.instance_id == instance_id)
            .map_or(ChipVendor::Unknown, |a| chips::vendor_for_usb(a.vid, a.pid, None));
        let line = |l: &bt_chips::script::ScriptLine| format!("line {}: {}", l.line, l.text);
        let check = match &parsed {
            Ok(script) => ScriptCheck {
                errors: Vec::new(),
                writes: script.writes().into_iter().map(line).collect(),
                denied: script.denied(chips::denied_opcodes(vendor)).into_iter().map(line).collect(),
            },
            Err(errors) => ScriptCheck { errors: errors.clone(), writes: Vec::new(), denied: Vec::new() },
        };
        (parsed, check)
    }

    // ---- HCI capture -------------------------------------------------------

    fn start_capture(&self) -> Result<String, ErrorInfo> {
        let capture = self.service.capture();
        if let Some(p) = capture.path() {
            return Ok(capture_shown(&p));
        }
        let path = paths::capture_file(&self.config_dir(), &local_stamp());
        // Masked unless developer mode says what to keep
        let log = self.service.settings().log();
        capture.set_keep(bt_hci::capture::Keep { audio: log.capture_audio, private: log.capture_private });
        capture.start(&path).map_err(|_| err("diag.capture_failed", "error.capture_start"))?;
        let path = capture_shown(&path);
        self.publish(Event::Capture(Some(CaptureState {
            path: path.clone(),
            bytes: capture.bytes_written(),
            started_ms: unix_ms(),
        })));
        Ok(path)
    }

    /// Stops the capture: its file and final size (None: none ran)
    fn stop_capture(&self) -> Option<CaptureState> {
        let capture = self.service.capture();
        let known = self.with_snapshot(|s| s.capture.clone());
        let path = capture.path();
        capture.stop();
        let done = match path {
            Some(p) => Some(CaptureState {
                path: capture_shown(&p),
                bytes: capture.bytes_written(),
                started_ms: known.as_ref().map_or(0, |k| k.started_ms),
            }),
            None => known.clone(),
        };
        if known.is_some() {
            self.publish(Event::Capture(None));
        }
        done
    }

    /// Verbose logging ran out (the sampler)
    pub fn expire_verbose(&self) {
        if crate::logging::expire_verbose() {
            self.publish(Event::Verbose(None));
        }
    }

    /// The running capture's size (the sampler, every few seconds)
    pub fn refresh_capture(&self) {
        let Some(known) = self.with_snapshot(|s| s.capture.clone()) else { return };
        let capture = self.service.capture();
        match capture.path() {
            None => self.publish(Event::Capture(None)),
            Some(_) => {
                let bytes = capture.bytes_written();
                if bytes != known.bytes {
                    self.publish(Event::Capture(Some(CaptureState { bytes, ..known })));
                }
            }
        }
    }

    // ---- Receiver test -----------------------------------------------------

    pub fn receiver_subscribed(&self) -> bool {
        self.receiver_subscribers.load(Ordering::Acquire) > 0
    }

    pub fn receiver_state(&self) -> ReceiverState {
        let (status, detail) = self.receiver.status();
        let connection = match status {
            receiver::ReceiverStatus::Off => ReceiverConnection::Off,
            receiver::ReceiverStatus::Connecting => ReceiverConnection::Connecting,
            receiver::ReceiverStatus::Connected => ReceiverConnection::Connected,
            receiver::ReceiverStatus::Failed => ReceiverConnection::Failed,
        };
        let stats = self.receiver.latest();
        let (total, start, starts) = link_totals(&self.service.stats());
        ReceiverState {
            connection,
            detail,
            target: if connection == ReceiverConnection::Off { String::new() } else { self.receiver.target() },
            receiver: self.receiver.receiver().as_ref().and_then(convert),
            stats_age_ms: stats.as_ref().and_then(|s| s.received).map(|t| t.elapsed().as_millis() as u64),
            stats: stats.as_ref().and_then(convert),
            sent: (starts > 0).then(|| total.since(&start)),
            stream_starts: starts,
        }
    }

    /// Sends the receiver state to its subscribers
    pub fn publish_receiver(&self) {
        if self.receiver_subscribed() {
            self.publish(Event::Receiver(Box::new(self.receiver_state())));
        }
    }

    // ---- Requests ----------------------------------------------------------

    /// One request; blocking work runs off the runtime's threads
    #[cfg(test)]
    pub async fn handle(self: &Arc<Self>, method: Method) -> Result<Value, ErrorInfo> {
        self.handle_with_caller(method, None).await
    }

    /// Dispatches an IPC request. When running in service mode, `service_elevated`
    /// is `Some(caller.elevated)` so atomic handlers (like `SettingsSet`) can
    /// re-verify admin-only changes inside `settings_tx()` without TOCTOU.
    pub async fn handle_with_caller(
        self: &Arc<Self>,
        method: Method,
        service_elevated: Option<bool>,
    ) -> Result<Value, ErrorInfo> {
        let me = self.clone();
        let blocking = |f: BlockingJob| async move {
            tokio::task::spawn_blocking(move || f(&me))
                .await
                .unwrap_or_else(|_| Err(err("internal", "error.btstack_crash_stream")))
        };
        match method {
            // The UI's ping: no state is read, so the time it takes is the
            // round trip itself (Diagnostics)
            Method::AppPing => Ok(Value::Null),
            Method::StateSnapshot => {
                // A window that opens after a crash (of itself, or of the
                // core while it was closed) finds the report
                self.refresh_crashes();
                Ok(json(&self.snapshot().1))
            }
            Method::StreamStart { profile } => {
                // One broadcast at a time: a manual start of anything else
                // first tears down a running classic surround in full. A plain
                // session switch stops only this core's front session and
                // leaves the rear core (self.classic) playing, so both would
                // sound at once. The in-process manual starts (a shortcut key,
                // the tray's profile menu) do the same before start_profile;
                // the automatic reconnect paths (start_device_profile, idle
                // listen, resume) do not, so they never stop a running surround.
                if self.has_profile(&profile) {
                    self.end_classic_for_manual_start().await;
                }
                // Asked for: its fallback may run again
                self.fallback.lock().unwrap_or_else(|e| e.into_inner()).tried = false;
                self.start_profile(&profile).map(|()| Value::Null)
            }
            Method::StreamStartCustom {
                device,
                device_name,
                codec,
                quality,
                sample_rate,
                bit_depth,
                source,
                source_id,
                source_name,
                max_media_payload,
                abr,
                lhdcv5_low_latency,
                aptxad_source_timed,
                codec_fallback,
                volume_sync,
            } => {
                let c = CustomStream {
                    device,
                    device_name,
                    codec,
                    quality,
                    sample_rate,
                    bit_depth,
                    source,
                    source_id,
                    source_name,
                    max_media_payload,
                    abr,
                    lhdcv5_low_latency,
                    aptxad_source_timed,
                    codec_fallback,
                    volume_sync,
                };
                // One broadcast at a time (see StreamStart): stop a running
                // classic surround in full before a manual custom start (one
                // that cannot work is refused before that).
                custom_request(&c, self.service.settings().legacy_max_media_payload())?;
                self.end_classic_for_manual_start().await;
                self.start_custom(&c).map(|()| Value::Null)
            }
            Method::StreamStartBroadcast {
                name,
                code,
                quality,
                rear_quality,
                latency,
                mono,
                split,
                layout,
                source,
                source_id,
                source_name,
                volume,
                follow_volume,
                receivers,
                leave_receivers,
            } => {
                let b = BroadcastStream {
                    name,
                    code,
                    quality,
                    rear_quality,
                    latency,
                    mono,
                    split,
                    layout,
                    source,
                    source_id,
                    source_name,
                    volume,
                    follow_volume,
                    receivers: receivers.unwrap_or_default(),
                    leave_receivers: leave_receivers.unwrap_or(false),
                };
                let asked = Method::StreamStartBroadcast {
                    name: b.name.clone(),
                    code: b.code.clone(),
                    quality: b.quality.clone(),
                    rear_quality: b.rear_quality.clone(),
                    latency: b.latency.clone(),
                    mono: b.mono,
                    split: b.split,
                    layout: b.layout.clone(),
                    source: b.source.clone(),
                    source_id: b.source_id.clone(),
                    source_name: b.source_name.clone(),
                    volume: b.volume,
                    follow_volume: b.follow_volume,
                    receivers: Some(b.receivers.clone()).filter(|r| !r.is_empty()),
                    leave_receivers: b.leave_receivers.then_some(true),
                };
                // One broadcast at a time (see StreamStart): starting an
                // Auracast broadcast stops a running classic surround in full.
                self.end_classic_for_manual_start().await;
                self.start_broadcast(&b)?;
                self.remember_broadcast(|last| match last {
                    Some(l) => l.start = asked,
                    None => *last = Some(Last::new(asked)),
                });
                self.keep_broadcast_device();
                Ok(Value::Null)
            }
            Method::StreamStop => {
                pipeline::measure::set_transform(None);
                self.stop();
                Ok(Value::Null)
            }
            Method::StreamSetVolume { volume } => {
                // Classic surround: all four move as FL does
                if self.classic.is_on() {
                    let me = self.clone();
                    tokio::spawn(async move { me.classic_volume_all(volume.min(127)).await });
                } else {
                    self.request_volume(volume);
                }
                Ok(Value::Null)
            }
            Method::StreamVolumeStep { delta } => {
                let stream = self.with_snapshot(|s| s.stream.clone());
                let volume = volume_step(&stream, delta)?;
                // A broadcast holds its own level under its own limit
                let broadcast = kikulink_core::broadcast_volume::live() || self.service.broadcast_is_current();
                let volume = if broadcast { volume } else { volume_limit::held(volume) };
                if stream.volume != Some(volume) {
                    tracing::debug!("IPC: stream.volume_step {delta}: volume {volume}");
                    self.request_volume(volume);
                }
                Ok(json(&volume))
            }
            Method::StreamSetNoiseControl { mode } => {
                if !self.service.set_noise_control(mode) {
                    return Err(err("stream.no_noise_control", "ipc.error.no_noise_control"));
                }
                tracing::debug!("IPC: stream.set_noise_control {mode:?}");
                Ok(serde_json::Value::Null)
            }
            Method::StreamSetEqPreset { preset } => {
                if !self.service.set_eq_preset(preset as usize) {
                    return Err(err("stream.no_eq", "ipc.error.no_eq"));
                }
                tracing::debug!("IPC: stream.set_eq_preset {preset}");
                Ok(serde_json::Value::Null)
            }
            Method::StreamSetEqGains { gains } => {
                if !self.service.set_eq_gains(&gains) {
                    return Err(err("stream.no_eq", "ipc.error.no_eq"));
                }
                tracing::debug!("IPC: stream.set_eq_gains ({} bands)", gains.len());
                Ok(serde_json::Value::Null)
            }
            Method::StreamSetMultipoint { on } => {
                if !self.service.set_multipoint(on) {
                    return Err(err("stream.no_multipoint", "ipc.error.no_multipoint"));
                }
                tracing::debug!("IPC: stream.set_multipoint {on}");
                Ok(serde_json::Value::Null)
            }
            Method::StreamRefreshBuds => {
                let active = self.service.refresh_buds();
                tracing::debug!("IPC: stream.refresh_buds (active={active})");
                Ok(serde_json::Value::Null)
            }
            Method::StreamSetLeQuality { mode } => {
                if !self.service.set_le_quality(mode) {
                    return Err(err("stream.no_le_quality", "ipc.error.no_le_quality"));
                }
                tracing::debug!("IPC: stream.set_le_quality {mode:?}");
                Ok(serde_json::Value::Null)
            }
            Method::StreamSetMono { mono } => {
                // Tools > TWS, where its switch is
                self.feature_only(CoreSettings::tws_mixer)?;
                let mut stream = self.with_snapshot(|s| s.stream.clone());
                let le = playing_le(&mut stream)?;
                pipeline::le::set_mono(mono);
                if le.mono != mono {
                    tracing::debug!("IPC: stream.set_mono {mono}");
                    le.mono = mono;
                    self.publish(Event::Stream(stream));
                }
                Ok(Value::Null)
            }
            Method::StreamSetChannelShift { shift_us } => {
                self.feature_only(CoreSettings::tws_mixer)?;
                let mut stream = self.with_snapshot(|s| s.stream.clone());
                let le = playing_le(&mut stream)?;
                let us = pipeline::le::set_channel_shift(shift_us);
                if le.channel_shift_us != us {
                    tracing::debug!("IPC: stream.set_channel_shift {us} us (positive: the left channel later)");
                    le.channel_shift_us = us;
                    self.publish(Event::Stream(stream));
                }
                Ok(json(&us))
            }
            Method::StreamSetChannelBalance { balance_mdb } => {
                self.feature_only(CoreSettings::tws_mixer)?;
                let mut stream = self.with_snapshot(|s| s.stream.clone());
                let le = playing_le(&mut stream)?;
                let mdb = pipeline::le::set_channel_balance(balance_mdb);
                if le.channel_balance_mdb != mdb {
                    tracing::debug!("IPC: stream.set_channel_balance {mdb} mdB (positive: the right channel louder)");
                    le.channel_balance_mdb = mdb;
                    self.publish(Event::Stream(stream));
                }
                Ok(json(&mdb))
            }
            Method::StreamResync => {
                if self.service.request_resync() {
                    tracing::info!("IPC: stream.resync");
                    Ok(Value::Null)
                } else {
                    Err(err("stream.not_streaming", "error.measure_not_streaming"))
                }
            }
            Method::HotkeyPress { action } => {
                blocking(Box::new(move |me| {
                    me.hotkey_pressed(action);
                    Ok(Value::Null)
                }))
                .await
            }
            Method::TrayChoose { id } => {
                blocking(Box::new(move |me| {
                    me.tray_chosen(id);
                    Ok(Value::Null)
                }))
                .await
            }
            Method::ProfileSetHeadsetMic { name, mode } => {
                let developer = self.service.settings().debug_mode;
                self.save_tool_change(name, true, |p| tool_headset_mic(p, mode, developer))
            }
            Method::ProfileSetMicMuted { name, muted } => {
                self.save_tool_change(name, true, |p| tool_mic_muted(p, muted))
            }
            Method::ProfileSetMediaEq { name, enabled } => {
                self.save_tool_change(name, false, |p| Ok(tool_media_eq(p, enabled)))
            }
            Method::ProfileSetChannelBalance { name, channel_balance } => {
                self.save_tool_change(name, false, |p| Ok(tool_channel_balance(p, channel_balance)))
            }
            Method::ProfileSetVolumeRamp { name, volume_ramp } => {
                self.save_tool_change(name, false, |p| Ok(tool_volume_ramp(p, volume_ramp)))
            }
            Method::ProfileSetEarbudsLowLatency { name, on } => self.save_tool_change(name, false, |p| {
                Ok((p.earbuds_low_latency != on).then(|| Profile { earbuds_low_latency: on, ..p.clone() }))
            }),
            Method::DeviceScan { seconds } => {
                blocking(Box::new(move |me| {
                    me.publish(Event::Scanning(true));
                    // The list shows the devices as they answer: first the
                    // saved ones alone (the last scan's are gone), then each
                    // device found. A scan refused (streaming) keeps the list.
                    let dir = me.config_dir();
                    let codecs = me.service.device_codecs();
                    if !me.service.is_running() {
                        me.publish(Event::Devices(saved_devices(&dir, &[], &codecs)));
                        me.publish(Event::HidCandidates(Vec::new()));
                    }
                    let mut on_found = |found: &[ScannedDevice]| {
                        let (scanned, hid) = split_scan(found);
                        me.publish(Event::Devices(saved_devices(&dir, &scanned, &codecs)));
                        me.publish_hid_candidates(hid);
                    };
                    // Classic, then (LE Audio on) the LE Audio devices
                    let r = me.service.scan_devices(seconds.clamp(3, ipc::MAX_SCAN_SECONDS), &mut on_found);
                    if me.with_snapshot(|s| s.le_scanning) {
                        me.publish(Event::LeScanning(false));
                    }
                    me.publish(Event::Scanning(false));
                    let found = r.map_err(|m| {
                        let message = msg(&m);
                        ErrorInfo { code: kikulink_core::adapter_health::init_error_code(&message).into(), message }
                    })?;
                    let (scanned, hid) = split_scan(&found);
                    let list = saved_devices(&me.config_dir(), &scanned, &me.service.device_codecs());
                    me.publish(Event::Devices(list.clone()));
                    me.publish_hid_candidates(hid);
                    Ok(json(&list))
                }))
                .await
            }
            Method::DeviceScanStop => {
                self.service.stop_scan();
                Ok(Value::Null)
            }
            Method::SharedRadioScan { seconds } => {
                if !self.service.settings().debug_mode {
                    return Err(err("shared_radio.developer", "error.shared_scan_developer"));
                }
                blocking(Box::new(move |me| {
                    let found = me.service.le_survey(seconds).map_err(|m| ErrorInfo {
                        code: if m.key == "error.shared_scan_busy" {
                            "shared_radio.scan_busy"
                        } else {
                            "adapter.init_failed"
                        }
                        .into(),
                        message: msg(&m),
                    })?;
                    let list: Vec<NearbyLeDevice> = found
                        .iter()
                        .map(|d| NearbyLeDevice {
                            address: bt_api::addr_str(&d.addr).to_uppercase(),
                            name: d.name.clone(),
                            rssi: d.rssi.into(),
                            appearance: d.appearance.into(),
                            random: d.random,
                            connectable: d.connectable,
                        })
                        .collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::DeviceWindowsPaired => blocking(Box::new(|_| Ok(json(&windows_paired())))).await,
            Method::DeviceWindowsPairedThrough { adapter } => {
                let Some(instance_id) = self.adapter_instance(&adapter) else {
                    return Ok(json(&Vec::<WindowsPairedDevice>::new()));
                };
                // The audio devices: only those are saved by an import
                blocking(Box::new(move |_| {
                    let list: Vec<WindowsPairedDevice> = crate::system::bt_paired::paired_through(&instance_id)
                        .iter()
                        .filter(|d| d.is_a2dp_sink())
                        .map(|d| WindowsPairedDevice {
                            address: bt_api::addr_str(&d.address),
                            name: d.name.clone(),
                            audio: d.is_a2dp_sink(),
                        })
                        .collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::DevicePairing { address } => crate::pairing::pairing(self, &address),
            Method::DeviceServices { address, le_audio } => {
                blocking(Box::new(move |me| crate::pairing::services(me, &address, le_audio == Some(true)))).await
            }
            Method::DeviceImportWindowsPairings { adapter, addresses } => {
                blocking(Box::new(move |me| crate::pairing::import_windows(me, &adapter, addresses.as_deref()))).await
            }
            Method::DevCompareWindowsKeys { adapter } => {
                blocking(Box::new(move |me| crate::driver::compare_windows_keys(me, &adapter))).await
            }
            Method::DeviceForget { address, le_audio } => {
                blocking(Box::new(move |me| me.forget_device(&address, le_audio == Some(true)))).await
            }
            Method::DeviceRepair { address, le_audio } => {
                blocking(Box::new(move |me| me.repair_device(&address, le_audio == Some(true)))).await
            }
            Method::DeviceForgetCodecs { address } => {
                if bt_api::parse_addr(&address).is_none() {
                    return Err(err("device.invalid_address", "error.invalid_address_format"));
                }
                if self.service.forget_device_codecs(&address) {
                    self.refresh_devices();
                }
                Ok(Value::Null)
            }
            Method::DeviceCodecAssumed { address, codec, on } => {
                if bt_api::parse_addr(&address).is_none() {
                    return Err(err("device.invalid_address", "error.invalid_address_format"));
                }
                let Some(kind) = codec::CodecKind::from_key(&codec) else {
                    return Err(bad_request(
                        "device.invalid_codec",
                        "device.codec_assumed",
                        format!("codec \"{codec}\""),
                    ));
                };
                // False: nothing changed, also for a device with no record or
                // whose codecs are not known yet, SBC, and a codec it lists
                let changed = self.service.set_assumed(&address, kind, on);
                if changed {
                    self.refresh_devices();
                }
                Ok(Value::Bool(changed))
            }
            Method::DeviceRename { address, name, le_audio } => {
                let name = name.trim();
                let Some(addr) = bt_api::parse_addr(&address) else {
                    return Err(err("device.invalid_address", "error.invalid_address_format"));
                };
                if name.is_empty() || name.contains(['\n', '\r', '|']) {
                    return Err(bad_request("device.invalid_name", "device.rename", format!("name \"{name}\"")));
                }
                let (dir, address) = (self.config_dir(), bt_api::addr_str(&addr));
                let r = if le_audio == Some(true) {
                    devices::save_le(&dir, &address, name)
                } else {
                    devices::save(&dir, &address, name)
                };
                r.map_err(|_| err("device.rename_failed", "error.device_rename"))?;
                self.refresh_devices();
                Ok(Value::Null)
            }
            Method::ProfileSave { profile, original_name } => self.save_profile(&profile, original_name),
            Method::AuracastSetSource { source, source_id, source_name } => {
                self.developer_only()?;
                const METHOD: &str = "auracast.set_source";
                let source_kind = source.clone();
                let source = broadcast_source(&source, source_id.as_deref(), source_name.as_deref(), METHOD)?
                    .ok_or_else(|| {
                        bad_request(
                            "stream.bad_source",
                            METHOD,
                            "application capture is not supported with LE Audio".into(),
                        )
                    })?;
                let taken = self.service.change_source(self.service.settings().received_source(source));
                if taken {
                    self.remember_broadcast(|last| {
                        if let Some(Method::StreamStartBroadcast { source: s, source_id: id, source_name: n, .. }) =
                            last.as_mut().map(|l| &mut l.start)
                        {
                            (*s, *id, *n) = (source_kind, source_id, source_name);
                        }
                    });
                    self.keep_broadcast_device();
                }
                Ok(Value::Bool(taken))
            }
            Method::AuracastAnnounce { channel, rate, pcm } => {
                use base64::Engine as _;
                self.developer_only()?;
                let bad = |why: String| bad_request("stream.bad_receiver", "auracast.announce", why);
                let source = kikulink_core::auracast_assist::channel_source(&channel)
                    .ok_or_else(|| bad(format!("unknown channel \"{channel}\"")))?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(pcm.as_bytes())
                    .map_err(|_| bad("pcm: not base64".into()))?;
                let mut samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
                if !(8000..=48000).contains(&rate) || samples.len() > rate as usize * 10 {
                    return Err(bad("pcm: 8-48 kHz, 10 s at most".into()));
                }
                kikulink_core::broadcast_volume::hold_under_limit(&mut samples);
                let (_, s) = self.snapshot();
                let streaming = s.stream.broadcast.is_some() && s.stream.state == StreamState::Streaming;
                // On this adapter's broadcast while it streams. On the other
                // process's (5.1 on two adapters) whenever the rear is up —
                // the rear plays while the gate still holds the front, so a
                // hand-tuned rear speaker can be identified during the wait.
                let here = streaming && pipeline::le::announce(source, samples.clone(), rate);
                let on = here || kikulink_core::auracast_assist::announce_apart(&channel, rate, samples);
                tracing::info!(
                    "IPC: auracast.announce {channel}: {}",
                    if on { "plays" } else { "no such output in a running broadcast" }
                );
                Ok(Value::Bool(on))
            }
            Method::AuracastConfirmReceiver { channel } => {
                self.developer_only()?;
                let was = kikulink_core::surround_rear::confirm_gate(&channel);
                tracing::info!(
                    "IPC: auracast.confirm_receiver {channel}: {}",
                    if was { "confirmed" } else { "not a channel being waited for" }
                );
                Ok(Value::Bool(was))
            }
            Method::AuracastSetReceiverVolume { address, volume } => {
                self.developer_only()?;
                let setting = volume_setting(volume);
                let asked = kikulink_core::auracast_assist::set_volume(&address, setting);
                if let Err(e) = kikulink_core::auracast_assist::save_volume(&self.config_dir(), &address, setting) {
                    tracing::warn!("Auracast: a receiver's volume not saved ({e})");
                }
                tracing::info!(
                    "IPC: auracast.set_receiver_volume {volume}%: {}",
                    if asked { "asked" } else { "kept for its next broadcast" }
                );
                Ok(Value::Bool(asked))
            }
            Method::AuracastMuteReceiver { address, muted } => {
                self.developer_only()?;
                let asked = kikulink_core::auracast_assist::mute(&address, muted);
                tracing::info!(
                    "IPC: auracast.mute_receiver {}: {}",
                    if muted { "mute" } else { "unmute" },
                    if asked { "asked" } else { "not a receiver of the broadcast" }
                );
                Ok(Value::Bool(asked))
            }
            Method::AuracastReconnectReceiver { address } => {
                self.developer_only()?;
                let asked = kikulink_core::auracast_assist::reconnect(&address);
                tracing::info!(
                    "IPC: auracast.reconnect_receiver: {}",
                    if asked { "asked" } else { "not a receiver of the broadcast" }
                );
                Ok(Value::Bool(asked))
            }
            Method::AuracastRepairReceiver { address } => {
                self.developer_only()?;
                let asked = kikulink_core::auracast_assist::repair(&address);
                tracing::info!(
                    "IPC: auracast.repair_receiver: {}",
                    if asked { "asked" } else { "not a receiver of the broadcast" }
                );
                Ok(Value::Bool(asked))
            }
            Method::AuracastSetQuality { quality, rear_quality, latency } => {
                self.developer_only()?;
                let (preset, rear_preset, level) =
                    broadcast_quality(&quality, rear_quality.as_deref(), latency.as_deref(), "auracast.set_quality")?;
                let taken = self.service.change_broadcast(|le| {
                    le.preset = Some(preset.into());
                    if let Some(b) = le.broadcast.as_mut() {
                        b.rear_preset = rear_preset.map(Into::into);
                        b.latency = level;
                    }
                });
                tracing::info!(
                    "IPC: auracast.set_quality {quality}{}, latency {level:?}: {}",
                    rear_quality.as_deref().map(|r| format!(" (rear {r})")).unwrap_or_default(),
                    if taken { "taken" } else { "no broadcast streams" }
                );
                if taken {
                    self.remember_broadcast(|last| {
                        if let Some(Method::StreamStartBroadcast { quality: q, rear_quality: r, latency: l, .. }) =
                            last.as_mut().map(|l| &mut l.start)
                        {
                            (*q, *r, *l) = (quality, rear_quality, latency);
                        }
                    });
                }
                Ok(Value::Bool(taken))
            }
            Method::AuracastSetFollowVolume { follow } => {
                self.developer_only()?;
                // Turned on during a broadcast: the master volume wins, and
                // Windows takes its level on the next tick
                kikulink_core::broadcast_volume::set_follow_by_hand(follow);
                self.remember_broadcast_volume();
                Ok(Value::Bool(follow && self.service.broadcast_follows()))
            }
            Method::AuracastFollowVolume => {
                self.developer_only()?;
                Ok(Value::Bool(kikulink_core::broadcast_volume::follows()))
            }
            Method::AuracastRestart => {
                self.developer_only()?;
                // Set the running broadcast up again in place, no change (like
                // auracast.set_quality), without dropping the receivers' links.
                // On a 5.1-on-two-adapters this sets up only the front BIG; the
                // rear keeps playing as the reference.
                let taken = self.service.change_broadcast(|_le| {});
                tracing::info!("IPC: auracast.restart: {}", if taken { "taken" } else { "no broadcast streams" });
                Ok(Value::Bool(taken))
            }
            Method::AuracastRestartBoth => {
                self.developer_only()?;
                // Restart both: set the front up again first; only if that took
                // and the front is not still held for a hand-tuned rear (the
                // gate), ask the rear to set its BIG up again too, so the two
                // re-align together. Asking the rear first would restart it on
                // its own — interrupting a subwoofer that is still being tuned
                // while the front waits, or when there is no broadcast at all.
                let taken = self.service.change_broadcast(|_le| {});
                if taken && kikulink_core::surround_rear::gate_pending().is_empty() {
                    kikulink_core::surround_rear::ask_rear_restart();
                }
                tracing::info!("IPC: auracast.restart_both: {}", if taken { "taken" } else { "no broadcast streams" });
                Ok(Value::Bool(taken))
            }
            Method::AuracastVolume => {
                self.developer_only()?;
                Ok(Value::from(kikulink_core::broadcast_volume::level()))
            }
            Method::AuracastLastStart => {
                self.developer_only()?;
                let mut last = None;
                self.remember_broadcast(|l| last = l.as_ref().map(|l| l.start.clone()));
                Ok(json(&last))
            }
            Method::MeasureSignal => {
                self.developer_only()?;
                Ok(Value::String(kikulink_core::measure::signal().unwrap_or_default().to_string()))
            }
            Method::MeasureSetSignal { signal } => {
                self.developer_only()?;
                let chosen = match signal.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(text) => Some(
                        kikulink_core::measure::Signal::parse(text)
                            .map_err(|e| bad_request("measure.bad_signal", "measure.set_signal", e))?,
                    ),
                    None => None,
                };
                kikulink_core::measure::choose(&self.config_dir(), chosen).map_err(|e| {
                    tracing::warn!("measurements: test signal not saved: {e}");
                    err("measure.save_failed", "error.settings_save")
                })?;
                tracing::info!("measurements: test signal {}", chosen.unwrap_or_default());
                // A stream playing the signal takes the new one now (the
                // tone again: the new signal; the source: its options). This
                // is the measurement tone, so never the explore variant.
                audio_capture::set_test_tone_explore(false);
                if self.measure_playing() {
                    let tone = self.service.streaming_source() == Some(SourceRequest::TestTone);
                    let own = chosen.is_some_and(|s| s.kind == kikulink_core::measure::Kind::Source);
                    if tone && !own {
                        self.service.change_source(SourceRequest::TestTone);
                    } else if let Err(e) = self.measure_play(true) {
                        tracing::warn!("measurements: the new signal does not play: {}", e.code);
                    }
                }
                // The second output too (the stream's own source: it stops)
                let second =
                    self.measure_second.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|o| o.id().to_string());
                if let Some(id) = second {
                    let _ = self.measure_second(Some(&id));
                }
                Ok(Value::String(kikulink_core::measure::signal().unwrap_or_default().to_string()))
            }
            Method::MeasurePlaying => {
                self.developer_only()?;
                Ok(Value::Bool(self.measure_playing()))
            }
            Method::MeasurePlay { on } => {
                self.developer_only()?;
                // The measurement tone is the steady, known 1/1.5 kHz pair,
                // not the codec tester's stepping/panning explore tone.
                audio_capture::set_test_tone_explore(false);
                Ok(Value::Bool(self.measure_play(on)?))
            }
            Method::MeasureSpectrum { bands, fft_len } => {
                self.developer_only()?;
                pipeline::measure::keep_samples();
                // FFTs and, once a second, the delay search: not on the
                // async runtime
                blocking(Box::new(move |me| {
                    let a = pipeline::measure::analyse(bands as usize, fft_len as usize);
                    let side = |s: pipeline::measure::Spectrum| ipc::MeasureSpectrum {
                        rate: s.rate,
                        bands_hz: s.bands_hz.iter().map(|&v| v as f32).collect(),
                        left: s.left.iter().map(|&v| v as f32).collect(),
                        right: s.right.iter().map(|&v| v as f32).collect(),
                        peak_hz: s.peak_hz as f32,
                        peak_db: s.peak_db as f32,
                        rms_left: s.rms_left as f32,
                        rms_right: s.rms_right as f32,
                        correlation: s.correlation.map(|c| c as f32),
                        lr_lag_ms: s.lr_lag_ms.map(|v| v as f32),
                        scope: s.scope,
                    };
                    let recorder =
                        me.measure_recorder.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.info());
                    let second = me.measure_second.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|o| o.info());
                    Ok(json(&ipc::MeasureAnalysis {
                        input: a.input.map(side),
                        output: a.output.map(side),
                        delay_ms: a.delay.map(|d| d.ms as f32),
                        delay_match: a.delay.map(|d| d.score as f32),
                        recorder,
                        second,
                        mic: a.mic.map(side),
                        mic_tools: mic_tools(),
                    }))
                }))
                .await
            }
            Method::MeasureRecord { device } => {
                self.developer_only()?;
                blocking(Box::new(move |me| Ok(json(&me.measure_record(device.as_deref())?)))).await
            }
            Method::MeasureSecondOutput { device } => {
                self.developer_only()?;
                blocking(Box::new(move |me| Ok(json(&me.measure_second(device.as_deref())?)))).await
            }
            Method::MeasureMicMonitor { on, level_db } => {
                self.feature_only(CoreSettings::measurements)?;
                if on != pipeline::mic_monitor::monitor_on() {
                    tracing::info!("measurements: microphone monitor {}", if on { "on" } else { "off" });
                }
                pipeline::mic_monitor::set_monitor(on, level_db);
                Ok(json(&mic_tools()))
            }
            Method::MeasureMicRecord { on } => {
                self.feature_only(CoreSettings::measurements)?;
                let dir = self.config_dir().join("measurements");
                blocking(Box::new(move |_| Ok(json(&mic_record(&dir, on)?)))).await
            }
            Method::MeasureMicOpen { on } => {
                self.feature_only(CoreSettings::measurements)?;
                self.measure_mic_open(on)
            }
            Method::MeasureMicPutBack => self.measure_mic_put_back(None),
            Method::ClassicStatus { wake } => {
                self.developer_only()?;
                let dir = self.config_dir();
                // The rear on this adapter: no second adapter's core
                if wake && !crate::classic::load_config(&dir).rear_here() {
                    let adapter = self.classic_adapter()?;
                    self.classic.wake(&dir, &adapter).map_err(|e| classic_error(&e))?;
                }
                let mut st = self.classic.status(&dir).await;
                st.measure = self.classic_measure.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|m| {
                    use kikulink_core::classic_measure::SPEAKERS;
                    let s = m.state();
                    ipc::ClassicMeasureState {
                        cycles: s.cycles,
                        csv: s.csv.map(|p| p.display().to_string()),
                        speakers: s
                            .speakers
                            .iter()
                            .zip(SPEAKERS)
                            .map(|(sp, name)| {
                                let sum = sp.summary();
                                ipc::ClassicMeasureSpeaker {
                                    name: name.to_string(),
                                    last_ms: sp.last,
                                    mean_ms: sum.map(|s| s.0),
                                    min_ms: sum.map(|s| s.1),
                                    max_ms: sum.map(|s| s.2),
                                    drift_ms_per_min: sum.and_then(|s| s.3),
                                    heard: sp.heard.len() as u32,
                                    missed: sp.missed,
                                }
                            })
                            .collect(),
                    }
                });
                st.calibration = self.classic_calib.lock().unwrap_or_else(|e| e.into_inner()).1.clone();
                if st.on {
                    // Here: FL is the stream, FR the pair's second
                    let stream = self.with_snapshot(|s| s.stream.clone());
                    let key = serde_json::to_value(stream.state).ok();
                    let fl = ipc::ClassicSpeaker {
                        battery: stream.battery,
                        volume: self.service.host().and_then(|h| h.remote_volume()).or(stream.volume),
                        ..ipc::ClassicSpeaker::of_stream(
                            key.as_ref().and_then(|v| v.as_str()).unwrap_or("idle"),
                            stream.info.as_ref().map(|i| i.codec.clone()),
                        )
                    };
                    let fr_addr = st.config.front.get(1).and_then(|a| bt_api::parse_addr(a.trim()));
                    let fr = self
                        .service
                        .outputs_status()
                        .into_iter()
                        .find(|o| Some(o.addr) == fr_addr)
                        .map(|o| ipc::ClassicSpeaker {
                            state: o.phase.key().to_string(),
                            codec: o.codec.clone(),
                            battery: None,
                            volume: o.volume,
                        })
                        .unwrap_or_else(|| ipc::ClassicSpeaker { state: "off".into(), ..Default::default() });
                    st.speakers.resize(4, ipc::ClassicSpeaker::default());
                    st.speakers[0] = fl;
                    st.speakers[1] = fr;
                    // The rear's stereo device as an output here
                    if st.config.rear_here() {
                        let rl_addr = st.config.rear.first().and_then(|a| bt_api::parse_addr(a.trim()));
                        st.speakers[2] = self
                            .service
                            .outputs_status()
                            .into_iter()
                            .find(|o| Some(o.addr) == rl_addr)
                            .map(|o| ipc::ClassicSpeaker {
                                state: o.phase.key().to_string(),
                                codec: o.codec.clone(),
                                battery: None,
                                volume: o.volume,
                            })
                            .unwrap_or_else(|| ipc::ClassicSpeaker { state: "off".into(), ..Default::default() });
                        st.rear_info = None;
                        st.rear_link.clear();
                    }
                    // A stereo side's right speaker is its left one's device;
                    // each channel's volume its own
                    if st.config.front_stereo || st.config.rear_stereo {
                        let v = self.classic_volumes().await;
                        for i in [1, 3] {
                            if !st.config.has_speaker(i) {
                                st.speakers[i] = ipc::ClassicSpeaker { state: "same".into(), ..Default::default() };
                                st.speakers[i - 1].volume = v[i - 1];
                                st.speakers[i].volume = v[i];
                            }
                        }
                    }
                } else {
                    st.speakers.clear();
                }
                Ok(json(&st))
            }
            Method::ClassicCodec { rear, codec } => {
                self.developer_only()?;
                let key = codec.trim().to_lowercase();
                if key != "auto" && codec::CodecKind::from_key(&key).is_none() {
                    return Err(bad_request("stream.bad_codec", "classic.codec", format!("\"{key}\"")));
                }
                let dir = self.config_dir();
                let mut config = crate::classic::load_config(&dir);
                if rear {
                    config.rear_codec = key;
                } else {
                    config.front_codec = key;
                }
                crate::classic::save_config(&dir, &config);
                self.classic_restart_pair(rear).await?;
                Ok(Value::Null)
            }
            Method::ClassicReconnect { speaker } => {
                self.developer_only()?;
                self.classic_reconnect(speaker).await?;
                Ok(Value::Null)
            }
            Method::ClassicRear { method } => {
                self.developer_only()?;
                let allowed = matches!(
                    *method,
                    Method::DeviceScan { .. }
                        | Method::DeviceScanStop
                        | Method::DeviceRename { .. }
                        | Method::DeviceForget { .. }
                );
                if !allowed {
                    return Err(bad_request("classic.rear", "classic.rear", "not for the rear's core".into()));
                }
                let dir = self.config_dir();
                let adapter = self.classic_adapter()?;
                self.classic.wake(&dir, &adapter).map_err(|e| classic_error(&e))?;
                self.classic.call(*method).await.map_err(|e| classic_error(&e))
            }
            Method::ClassicVolume { speaker, volume } => {
                self.developer_only()?;
                let volume = volume.min(127);
                match speaker {
                    Some(i) => self.classic_set_volume(usize::from(i), volume).await,
                    None => self.classic_volume_all(volume).await,
                }
                Ok(Value::Null)
            }
            Method::ClassicSay { speaker, rate, pcm } => {
                use base64::Engine as _;
                self.developer_only()?;
                let bad = |why: String| bad_request("stream.bad_receiver", "classic.say", why);
                let lane = usize::from(speaker);
                if lane > 3 {
                    return Err(bad(format!("no speaker {speaker}")));
                }
                // The rear's speakers play from the second adapter's core
                if lane >= 2
                    && !crate::classic::is_rear_core()
                    && !crate::classic::load_config(&self.config_dir()).rear_here()
                {
                    let m = Method::ClassicSay { speaker, rate, pcm };
                    return self.classic.call(m).await.map_err(bad);
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(pcm.as_bytes())
                    .map_err(|_| bad("pcm: not base64".into()))?;
                let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
                if !(8000..=48000).contains(&rate) || samples.len() > rate as usize * 10 {
                    return Err(bad("pcm: 8-48 kHz, 10 s at most".into()));
                }
                let on = pipeline::say::say(lane, samples, rate);
                tracing::info!("IPC: classic.say {speaker}: {}", if on { "plays" } else { "nothing" });
                Ok(Value::Bool(on))
            }
            Method::ClassicLink => {
                self.developer_only()?;
                let list: Vec<ipc::LinkSample> =
                    self.recent_link.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect();
                Ok(serde_json::to_value(list).unwrap_or(Value::Null))
            }
            Method::ClassicCalibrate { mic } => {
                self.developer_only()?;
                let run = {
                    let mut c = self.classic_calib.lock().unwrap_or_else(|e| e.into_inner());
                    c.0 += 1;
                    c.1 = None;
                    c.0
                };
                let Some(mic) = mic.filter(|m| !m.trim().is_empty()) else {
                    self.classic_measure(None).await?;
                    return Ok(Value::Null);
                };
                self.classic_measure(Some(mic)).await?;
                self.calibration_set(run, |c| {
                    *c = Some(ipc::ClassicCalibration {
                        phase: "measuring".into(),
                        needed: CALIBRATION_CYCLES,
                        ..Default::default()
                    })
                });
                let me = self.clone();
                tokio::spawn(async move { me.calibration_run(run).await });
                Ok(Value::Null)
            }
            Method::ClassicStart { config, source, source_id, source_name, volume } => {
                self.developer_only()?;
                self.classic_start(config, &source, source_id, source_name, volume).await?;
                Ok(Value::Null)
            }
            Method::ClassicStop => {
                self.classic_stop().await;
                Ok(Value::Null)
            }
            Method::ClassicMeasure { mic } => {
                self.developer_only()?;
                self.classic_measure(mic).await?;
                Ok(Value::Null)
            }
            Method::ClassicClicks { epoch_us, left, right } => {
                self.developer_only()?;
                let s = epoch_us
                    .and_then(|e| e.trim().parse::<u64>().ok())
                    .map(|e| kikulink_core::classic_measure::schedule(e, left as usize, right as usize));
                tracing::info!("classic surround: measurement clicks {}", if s.is_some() { "on" } else { "off" });
                // Hold the AVRCP status "playing" while the rear core clicks,
                // so this adapter's speakers stay awake through the measurement
                self.service.stats().measuring.store(s.is_some(), std::sync::atomic::Ordering::Release);
                pipeline::clicks::set(s);
                Ok(Value::Null)
            }
            Method::ClassicSave { config } => {
                self.developer_only()?;
                let dir = self.config_dir();
                // The shifts are classic.shift's
                let had = crate::classic::load_config(&dir);
                let config = ipc::ClassicConfig {
                    front_shift_us: had.front_shift_us,
                    rear_shift_us: had.rear_shift_us,
                    ..config
                };
                crate::classic::save_config(&dir, &config);
                // Auracast again: the assistant needs the second adapter
                if !config.enabled {
                    self.classic_stop().await;
                    self.classic.shutdown().await;
                } else if had.master_windows_off != config.master_windows_off && self.classic.is_on() {
                    // The front's volume_sync is set when its stream starts
                    tracing::info!(
                        "classic surround: the four {} the Windows volume: the front starts again",
                        if config.master_windows_off { "no longer follow" } else { "follow" }
                    );
                    self.classic_restart_pair(false).await?;
                }
                Ok(Value::Null)
            }
            Method::ClassicShift { rear, shift_us } => {
                self.developer_only()?;
                let dir = self.config_dir();
                let mut c = crate::classic::load_config(&dir);
                let shift_us = shift_us.clamp(-100_000, 100_000);
                let old = if rear { c.rear_shift_us } else { c.front_shift_us };
                if rear {
                    c.rear_shift_us = shift_us;
                } else {
                    c.front_shift_us = shift_us;
                }
                crate::classic::save_config(&dir, &c);
                // A stereo side: the mixer's delays of its two lanes, the
                // shift between them exactly
                let mut mix = matrix_mix::state(Target::Auracast, &dir, None, Some(true), None).mix;
                if !c.has_speaker(if rear { 3 } else { 1 }) && classic_pair_delays(&mut mix.delay_ms, &c) {
                    tracing::info!(
                        "classic surround: the stereo side's shift {old} -> {shift_us} us: delays {:?}",
                        &mix.delay_ms
                    );
                    matrix_mix::set(Target::Auracast, &dir, &mix).map_err(|e| {
                        tracing::warn!("classic surround: the shift not saved: {e}");
                        err("auracast.mix_save_failed", "error.settings_save")
                    })?;
                    if self.classic.is_on() && !c.rear_here() {
                        let m = Method::AuracastMixSet { mix, channels: None, rear: Some(true), sub: None };
                        self.classic.call(m).await.map_err(|e| classic_error(&e))?;
                    }
                }
                if self.classic.is_on() && c.has_speaker(if rear { 3 } else { 1 }) {
                    if rear {
                        let m = Method::OutputsTws { swap: None, mono: None, shift_us: Some(shift_us), linked: None };
                        self.classic.call(m).await.map_err(|e| classic_error(&e))?;
                    } else {
                        self.service.outputs_pair(None, None, Some(shift_us), None);
                    }
                }
                Ok(Value::Null)
            }
            Method::AuracastReceivers => {
                self.developer_only()?;
                let saved = kikulink_core::auracast_assist::saved_volumes(&self.config_dir());
                Ok(json(&auracast_receivers(self.receiver_candidates(), &saved)))
            }
            Method::AuracastMixGet { channels, rear, sub } => {
                self.developer_only()?;
                Ok(json(&matrix_mix::state(Target::Auracast, &self.config_dir(), channels, rear, sub)))
            }
            Method::AuracastMixSet { mix, channels, rear, sub } => {
                self.developer_only()?;
                let dir = self.config_dir();
                matrix_mix::set(Target::Auracast, &dir, &mix).map_err(|e| {
                    tracing::warn!("Auracast mixer: not saved: {e}");
                    err("auracast.mix_save_failed", "error.settings_save")
                })?;
                // Classic surround: the rear's core hears it too
                if self.classic.is_on() && !crate::classic::load_config(&dir).rear_here() {
                    let m = Method::AuracastMixSet { mix: mix.clone(), channels: None, rear: Some(true), sub: None };
                    if let Err(e) = self.classic.call(m).await {
                        tracing::warn!("classic surround: the mixer not sent to the rear: {e}");
                    }
                }
                Ok(json(&matrix_mix::state(Target::Auracast, &dir, channels, rear, sub)))
            }
            Method::AuracastMixPresetSave { name, mix } => {
                self.developer_only()?;
                let dir = self.config_dir();
                matrix_mix::save_preset(Target::Auracast, &dir, &name, &mix).map_err(|e| {
                    tracing::warn!("Auracast mixer: preset not saved: {e}");
                    err("auracast.mix_save_failed", "error.settings_save")
                })?;
                Ok(json(&matrix_mix::state(Target::Auracast, &dir, None, None, None)))
            }
            Method::AuracastMixPresetDelete { name } => {
                self.developer_only()?;
                let dir = self.config_dir();
                matrix_mix::delete_preset(Target::Auracast, &dir, &name).map_err(|e| {
                    tracing::warn!("Auracast mixer: preset not deleted: {e}");
                    err("auracast.mix_save_failed", "error.settings_save")
                })?;
                Ok(json(&matrix_mix::state(Target::Auracast, &dir, None, None, None)))
            }
            Method::TwsMixGet { channels } => {
                self.developer_only()?;
                Ok(json(&matrix_mix::state(Target::Tws, &self.config_dir(), channels, None, None)))
            }
            Method::TwsMixSet { mix, enabled, channels } => {
                self.developer_only()?;
                let dir = self.config_dir();
                let saved = matrix_mix::set(Target::Tws, &dir, &mix)
                    .and_then(|()| enabled.map_or(Ok(()), |on| matrix_mix::set_tws_enabled(&dir, on)));
                saved.map_err(|e| {
                    tracing::warn!("TWS mixer: not saved: {e}");
                    err("tws.mix_save_failed", "error.settings_save")
                })?;
                Ok(json(&matrix_mix::state(Target::Tws, &dir, channels, None, None)))
            }
            Method::TwsMixPresetSave { name, mix } => {
                self.developer_only()?;
                let dir = self.config_dir();
                matrix_mix::save_preset(Target::Tws, &dir, &name, &mix).map_err(|e| {
                    tracing::warn!("TWS mixer: preset not saved: {e}");
                    err("tws.mix_save_failed", "error.settings_save")
                })?;
                Ok(json(&matrix_mix::state(Target::Tws, &dir, None, None, None)))
            }
            Method::TwsMixPresetDelete { name } => {
                self.developer_only()?;
                let dir = self.config_dir();
                matrix_mix::delete_preset(Target::Tws, &dir, &name).map_err(|e| {
                    tracing::warn!("TWS mixer: preset not deleted: {e}");
                    err("tws.mix_save_failed", "error.settings_save")
                })?;
                Ok(json(&matrix_mix::state(Target::Tws, &dir, None, None, None)))
            }
            Method::MicProcessingPreview { name, processing } => {
                let (_, s) = self.snapshot();
                if restart_after_save(&s.stream, &name) {
                    match processing {
                        Some(p) => self.service.preview_mic_processing(clamp_mic_processing(p)),
                        None => self.apply_call_sound(&s.stream),
                    }
                }
                Ok(Value::Null)
            }
            Method::MediaEqPreview { name, eq } => {
                let (_, s) = self.snapshot();
                let off = profiles::load(&self.config_dir())
                    .into_iter()
                    .find(|p| p.name == name)
                    .is_some_and(|p| self.eq_off(&p.device_address));
                if restart_after_save(&s.stream, &name) && !off {
                    media_eq::apply(Some(&MediaEq::from_ipc(&eq)));
                }
                Ok(Value::Null)
            }
            Method::MediaEqPresets => {
                let presets = eq_presets::list(&self.config_dir()).unwrap_or_else(|e| {
                    tracing::warn!("EQ presets: not read: {e}");
                    Vec::new()
                });
                Ok(json(&presets))
            }
            Method::MediaEqPresetSave { name, bands } => {
                eq_presets::save_preset(&self.config_dir(), &name, &bands).map(|p| json(&p)).map_err(|e| {
                    tracing::warn!("EQ presets: not saved: {e}");
                    err("media_eq.preset_save_failed", "error.settings_save")
                })
            }
            Method::MediaEqPresetDelete { name } => {
                eq_presets::delete_preset(&self.config_dir(), &name).map(|p| json(&p)).map_err(|e| {
                    tracing::warn!("EQ presets: not deleted: {e}");
                    err("media_eq.preset_save_failed", "error.settings_save")
                })
            }
            Method::ProfileDelete { name } => blocking(Box::new(move |me| me.delete_profile(&name))).await,
            Method::ProfileSetActive { name } => {
                let left = self.leave_failed_stream(&name);
                self.set_active_profile(Some(name));
                if left {
                    // Waits for a start or stop under way
                    return blocking(Box::new(|me| {
                        me.service.forget_failed_session();
                        Ok(Value::Null)
                    }))
                    .await;
                }
                Ok(Value::Null)
            }
            Method::SettingsSet { settings } => blocking(Box::new(move |me| me.settings_set(*settings, service_elevated))).await,
            // Settings > Reset settings: every setting back to its default.
            // The interface language and the finished setup stay; the stream
            // stops first, as what it was told came from the settings
            Method::SettingsReset => {
                blocking(Box::new(|me| {
                    let base = me.service.settings();
                    let reset = reset_settings(&base);
                    if !matches!(me.with_snapshot(|s| s.stream.state), StreamState::Idle | StreamState::Error) {
                        tracing::info!("settings reset: the stream stops first");
                        me.stop();
                    }
                    if (reset.start_with_windows, reset.start_minimized)
                        != (base.start_with_windows, base.start_minimized)
                    {
                        apply_autostart(reset.start_with_windows, reset.start_minimized).map_err(|e| {
                            tracing::warn!("start with Windows: {e}");
                            err("settings.autostart_failed", "error.autostart")
                        })?;
                    }
                    let hotkey_changed = base.hotkeys != reset.hotkeys
                        || (
                            &base.resync_hotkey,
                            &base.connect_hotkey,
                            &base.low_latency_hotkey,
                            &base.eq_cycle_hotkey,
                            &base.mic_mute_hotkey,
                        ) != (
                            &reset.resync_hotkey,
                            &reset.connect_hotkey,
                            &reset.low_latency_hotkey,
                            &reset.eq_cycle_hotkey,
                            &reset.mic_mute_hotkey,
                        );
                    let radio_changed = radio_settings_changed(&base, &reset);
                    let eq_changed = base.eq_enabled != reset.eq_enabled
                        || base.eq_preset != reset.eq_preset
                        || base.device_modes.values().any(|m| m.eq_off);
                    let proc_tuning_changed = base.process_priority != reset.process_priority
                        || base.disable_power_throttling != reset.disable_power_throttling
                        || base.dynamic_streaming_boost != reset.dynamic_streaming_boost
                        || base.battery_eco_mode != reset.battery_eco_mode;
                    {
                        let _tx = me.service.settings_tx();
                        me.save_settings(reset)?;
                    }
                    if proc_tuning_changed {
                        crate::processes::apply_process_tuning(me);
                    }
                    if radio_changed {
                        me.refresh_adapters();
                        me.service.restart_adapter();
                        me.publish_adapter_stopped();
                    }
                    if hotkey_changed {
                        me.apply_hotkeys();
                    }
                    if eq_changed {
                        let (_, s) = me.snapshot();
                        me.apply_call_sound(&s.stream);
                        me.apply_saved_eq();
                    }
                    tracing::info!("settings reset: every setting back to its default");
                    Ok(json(&SettingsApplied { le_audio_deferred: false }))
                }))
                .await
            }
            Method::AdapterList => blocking(Box::new(|me| Ok(json(&me.refresh_adapters())))).await,
            // The older name of adapter.assign with WinUSB, kept for clients
            Method::AdapterAssignWinusb { instance_id } => {
                blocking(Box::new(move |me| crate::driver::assign(me, &instance_id, ipc::BindingMethod::Winusb))).await
            }
            Method::AdapterAssign { instance_id, method } => {
                blocking(Box::new(move |me| crate::driver::assign(me, &instance_id, method))).await
            }
            Method::AdapterOwnDriverEnable { risk_understood } => {
                developer(self)?;
                if !risk_understood {
                    return Err(err("adapter.own_driver_not_confirmed", "error.own_driver_not_confirmed"));
                }
                blocking(Box::new(|me| me.set_own_driver(true))).await
            }
            Method::AdapterRestoreDriver { instance_id, remove_packages } => {
                let packages = remove_packages.unwrap_or_default();
                blocking(Box::new(move |me| crate::driver::restore(me, &instance_id, &packages))).await
            }
            Method::AdapterRepair { instance_id, action, remove_packages } => {
                let packages = remove_packages.unwrap_or_default();
                blocking(Box::new(move |me| crate::driver::repair(me, &instance_id, action, &packages))).await
            }
            Method::AdapterRestoreRecorded => blocking(Box::new(crate::driver::restore_recorded)).await,
            Method::AdapterRecordedList => blocking(Box::new(|me| Ok(json(&crate::driver::recorded_list(me))))).await,
            Method::AdapterForgetRecorded { instance_id } => {
                blocking(Box::new(move |me| crate::driver::forget_recorded(me, &instance_id))).await
            }
            Method::AdapterWindowsDevices { instance_id } => {
                // Only the adapters listed: the ID names a device node to walk
                if !self.with_snapshot(|s| s.adapter.adapters.iter().any(|a| a.instance_id == instance_id)) {
                    return Ok(json(&Vec::<WindowsPairedDevice>::new()));
                }
                blocking(Box::new(move |_| {
                    let list: Vec<WindowsPairedDevice> = crate::system::bt_paired::devices_through(&instance_id)
                        .iter()
                        .map(|d| WindowsPairedDevice {
                            address: bt_api::addr_str(&d.address),
                            name: d.name.clone(),
                            audio: d.is_a2dp_sink(),
                        })
                        .collect();
                    tracing::info!("adapter: Windows paired {} device(s) through it", list.len());
                    Ok(json(&list))
                }))
                .await
            }
            Method::AdapterRestart => {
                blocking(Box::new(|me| {
                    let again = me.service.restart_adapter();
                    me.publish_adapter_stopped();
                    // The device streamed before connects again on the new
                    // stack, with the same profile (issue #86)
                    if let Some(mut req) = again {
                        let settings = me.service.settings();
                        req.developer_codecs = settings.developer_codecs();
                        let profile = me.starting_profile.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        // A profile's developer settings, as its start has them
                        if profile.is_some() {
                            req.set_sbc_frame(settings.sbc_frame(req.sbc_frame()));
                            req.max_media_payload = settings.media_payload_limit(req.max_media_payload);
                        }
                        req.silent_resume = false;
                        me.begin_stream(req, profile);
                    }
                    Ok(Value::Null)
                }))
                .await
            }
            Method::AdapterProbe { instance_id } => {
                blocking(Box::new(move |me| {
                    let report = me
                        .service
                        .probe_adapter(Some(instance_id.clone()))
                        .map_err(|m| ErrorInfo { code: "adapter.probe_failed".into(), message: msg(&m) })?;
                    // The stack was stopped for it
                    let (_, s) = me.snapshot();
                    me.publish(Event::Adapter(AdapterState {
                        status: AdapterStatus::Stopped,
                        error: None,
                        ..s.adapter
                    }));
                    let summary = kikulink_core::probe_report::summary_line(&report);
                    // The service's log names no device
                    if kikulink_core::paths::service_mode() {
                        tracing::info!("chip probe: {summary}");
                    } else {
                        tracing::info!("chip probe of {instance_id}: {summary}");
                    }
                    let version = env!("CARGO_PKG_VERSION");
                    let path =
                        kikulink_core::probe_report::save(&me.config_dir(), &report, Some(&instance_id), version)
                            .map_err(|e| {
                                tracing::warn!("chip probe: the report could not be saved: {e}");
                                err("adapter.probe_failed", "error.probe_save")
                            })?;
                    let report = kikulink_core::probe_report::to_json(&report, Some(&instance_id), version).to_string();
                    // Service mode: the user's copy (the core's folder is
                    // protected)
                    let saved = std::fs::read(&path).unwrap_or_default();
                    let path =
                        crate::handover::for_user(session_host::handover::Kind::ProbeReport, &path, &saved, || {
                            err("adapter.probe_failed", "error.probe_save")
                        })?;
                    Ok(json(&ProbeResult { path, summary, report }))
                }))
                .await
            }
            Method::AdapterCheckScript { instance_id, script } => Ok(json(&self.check_script(&instance_id, &script).1)),
            Method::AdapterRunScript { instance_id, script, allow_writes } => {
                blocking(Box::new(move |me| {
                    let (parsed, check) = me.check_script(&instance_id, &script);
                    let invalid = |key: &str, lines: &[String]| ErrorInfo {
                        code: "adapter.script_refused".into(),
                        message: Msg { key: key.into(), args: vec![lines.join("\n")] },
                    };
                    let parsed = match parsed {
                        Ok(s) if check.denied.is_empty() && (allow_writes || check.writes.is_empty()) => s,
                        Ok(_) if !check.denied.is_empty() => return Err(invalid("error.script_denied", &check.denied)),
                        Ok(_) => return Err(invalid("error.script_writes", &check.writes)),
                        Err(_) => return Err(invalid("error.script_invalid", &check.errors)),
                    };
                    let total = parsed.lines.len();
                    let on =
                        if kikulink_core::paths::service_mode() { String::new() } else { format!(" on {instance_id}") };
                    tracing::info!("chip script{on}: {total} lines, {} that may change the chip", check.writes.len());
                    let report = me
                        .service
                        .run_script(Some(instance_id.clone()), parsed)
                        .map_err(|m| ErrorInfo { code: "adapter.script_failed".into(), message: msg(&m) })?;
                    let (_, s) = me.snapshot();
                    me.publish(Event::Adapter(AdapterState {
                        status: AdapterStatus::Stopped,
                        error: None,
                        ..s.adapter
                    }));
                    let summary = match &report.error {
                        Some(e) => e.clone(),
                        None => format!("{} of {total} lines done", report.steps.len()),
                    };
                    let version = env!("CARGO_PKG_VERSION");
                    let path = kikulink_core::probe_report::save_script(
                        &me.config_dir(),
                        &report,
                        &script,
                        Some(&instance_id),
                        version,
                    )
                    .map_err(|e| {
                        tracing::warn!("chip script: the report could not be saved: {e}");
                        err("adapter.script_failed", "error.probe_save")
                    })?;
                    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
                    let saved = std::fs::read(&path).unwrap_or_default();
                    let path =
                        crate::handover::for_user(session_host::handover::Kind::ScriptReport, &path, &saved, || {
                            err("adapter.script_failed", "error.probe_save")
                        })?;
                    Ok(json(&ScriptResult {
                        path,
                        summary,
                        lines: bt_chips::script::report_text(&report),
                        other_events: report.other_events.iter().map(|e| hex(e)).collect(),
                    }))
                }))
                .await
            }
            Method::AdapterFirmwareFiles => {
                blocking(Box::new(|me| {
                    let list: Vec<FirmwareFile> = chips::scan_firmware_files(&paths::firmware_dir(&me.config_dir()))
                        .into_iter()
                        .map(|f| FirmwareFile {
                            stem: f.stem,
                            display_name: f.display_name,
                            pid: f.pid,
                            has_config: f.has_config,
                        })
                        .collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::AdapterDownloadFirmware { file } => {
                blocking(Box::new(move |me| {
                    if !kikulink_core::firmware::available(&file) {
                        return Err(bad_request(
                            "firmware.no_download",
                            "adapter.download_firmware",
                            format!("no download for {file}"),
                        ));
                    }
                    if let Err(e) = kikulink_core::firmware::download(&paths::firmware_dir(&me.config_dir()), &file) {
                        tracing::warn!("firmware download failed: {e}");
                        return Err(err("firmware.download_failed", "firmware.download_failed"));
                    }
                    // The files are there now: a stack started without them
                    // loads them anew
                    Ok(json(&me.refresh_adapters()))
                }))
                .await
            }
            Method::AudioDevices => {
                blocking(Box::new(|me| {
                    let devices = me.look_at_outputs().unwrap_or_default();
                    let list: Vec<AudioDevice> = devices.into_iter().map(audio_device).collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::AudioInputDevices => {
                blocking(Box::new(|_| {
                    let devices = session_host::devices::capture_devices().unwrap_or_else(|e| {
                        tracing::warn!("IPC: audio.input_devices: {e}");
                        Vec::new()
                    });
                    let list: Vec<AudioDevice> = devices.into_iter().map(audio_device).collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::AdapterUsbip => blocking(Box::new(|_| Ok(json(&crate::usbip::installed())))).await,
            Method::AdapterInstallUsbip => {
                blocking(Box::new(|me| {
                    // Its setup restarts the USB hubs, the adapter's too
                    if playing(&me.snapshot().1.stream) {
                        return Err(err("usbip.streaming", "error.usbip_streaming"));
                    }
                    Ok(json(&crate::usbip::install()?))
                }))
                .await
            }
            Method::AudioInstallVbCable => {
                blocking(Box::new(|me| {
                    let found = crate::vb_cable::install()?;
                    // Taken into use as any VB-CABLE that comes (watch_cables)
                    let _ = me.look_at_outputs();
                    Ok(json(&found))
                }))
                .await
            }
            Method::AudioUninstallCable { hifi } => {
                blocking(Box::new(move |me| {
                    let gone = crate::vb_cable::uninstall(&me.config_dir(), hifi)?;
                    Ok(json(&gone))
                }))
                .await
            }
            Method::AudioAutoConfigureMic { name } => {
                blocking(Box::new(move |me| Ok(json(&me.auto_configure_mic(name.as_deref()))))).await
            }
            Method::AudioOwnMicrophone => blocking(Box::new(|_| Ok(json(&own_microphone())))).await,
            Method::AudioApps => {
                blocking(Box::new(|_| {
                    let list: Vec<AudioApp> = session_host::endpoints::audio_apps()
                        .into_iter()
                        .map(|a| AudioApp { exe: a.exe, name: a.name })
                        .collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::AudioMixer => {
                blocking(Box::new(|_| {
                    let list: Vec<MixerApp> = session_host::volume::mixer_apps()
                        .into_iter()
                        .map(|a| MixerApp { key: a.key, name: a.name, volume: a.volume, muted: a.muted })
                        .collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::AudioMixerSet { app, volume, muted } => {
                blocking(Box::new(move |_| {
                    session_host::volume::set_mixer_app(&app, volume, muted);
                    Ok(Value::Null)
                }))
                .await
            }
            // Handled per client by the server
            Method::DiagSubscribe { .. } => Ok(Value::Null),
            Method::RfcommOpen { .. } | Method::RfcommSend { .. } | Method::RfcommClose { .. } => {
                Err(err("rfcomm.no_channel", "ipc.error.rfcomm_no_channel"))
            }
            Method::GattDevices
            | Method::GattOpen { .. }
            | Method::GattRead { .. }
            | Method::GattWrite { .. }
            | Method::GattSubscribe { .. }
            | Method::GattClose { .. } => Err(err("gatt.no_session", "ipc.error.gatt_no_session")),
            Method::GaiaWatch => crate::gaia::watch(self).map(|()| Value::Null),
            Method::GaiaSetPreset { preset } => crate::gaia::set_preset(self, preset).map(|()| Value::Null),
            Method::GaiaSetGains { gains } => crate::gaia::set_gains(self, gains).map(|()| Value::Null),
            Method::GaiaSetUserPreset { index } => crate::gaia::set_user_preset(self, index).map(|()| Value::Null),
            Method::GaiaSetAncMode { mode } => crate::gaia::set_anc_mode(self, mode).map(|()| Value::Null),
            Method::GaiaSetAnc { on } => crate::gaia::set_anc(self, on).map(|()| Value::Null),
            Method::DiagCaptureStart => self.start_capture().map(Value::String),
            Method::DiagCaptureStop => Ok(json(&self.stop_capture())),
            Method::DiagInfo(params) => {
                let mask = params.and_then(|p| p.mask).unwrap_or(true);
                // Lists the USB adapters: off the runtime
                blocking(Box::new(move |me| Ok(json(&crate::diagnostics::diag_info(me, mask))))).await
            }
            Method::DiagWifiScan => {
                // Waits for the scan: off the runtime
                blocking(Box::new(|_| {
                    use crate::system::wlan::{ScanError, scan};
                    match scan(std::time::Duration::from_secs(4)) {
                        Ok(aps) => {
                            let list: Vec<WifiAccessPoint> = aps
                                .into_iter()
                                .map(|a| WifiAccessPoint { ssid: a.ssid, channel: a.channel, mhz: a.mhz, rssi: a.rssi })
                                .collect();
                            Ok(json(&list))
                        }
                        Err(ScanError::NoWifi) => Err(err("wifi.none", "error.wifi_none")),
                        Err(ScanError::LocationDenied) => Err(err("wifi.location", "error.wifi_location")),
                        Err(ScanError::RadioOff) => Err(err("wifi.off", "error.wifi_off")),
                        Err(ScanError::Failed(code)) => {
                            tracing::warn!("Wi-Fi scan failed (0x{code:08X})");
                            Err(err("wifi.failed", "error.wifi_failed"))
                        }
                    }
                }))
                .await
            }
            Method::DiagWirelessAudit => blocking(Box::new(|me| Ok(json(&me.refresh_wireless_audit())))).await,
            Method::DiagBtSurvey { seconds } => {
                let secs = seconds.clamp(2, 15);
                blocking(Box::new(move |me| {
                    let found = me.service.le_survey(secs).map_err(|m| ErrorInfo {
                        code: if m.key == "error.shared_scan_busy" {
                            "bt_survey.scan_busy"
                        } else {
                            "adapter.init_failed"
                        }
                        .into(),
                        message: msg(&m),
                    })?;
                    let list: Vec<NearbyBtDevice> = found
                        .iter()
                        .map(|d| NearbyBtDevice {
                            address: bt_api::addr_str(&d.addr).to_uppercase(),
                            name: d.name.clone(),
                            rssi: d.rssi.into(),
                            rssi_min: d.rssi_min.into(),
                            rssi_max: d.rssi_max.into(),
                            samples: d.samples,
                            tx_power: d.tx_power.map(i32::from),
                            company_id: d.company_id.map(u32::from),
                            appearance: d.appearance.into(),
                            random: d.random,
                            connectable: d.connectable,
                        })
                        .collect();
                    Ok(json(&list))
                }))
                .await
            }
            Method::DiagFlow => Ok(json(&crate::diagnostics::flow_view(self))),
            Method::DiagRecentLogs { level } => {
                let mut lines = crate::logging::hub().recent();
                lines.retain(|l| l.level <= level);
                Ok(json(&lines))
            }
            Method::DiagCrashesSeen => {
                self.crashes_seen();
                Ok(Value::Null)
            }
            Method::AppSetAsideSeen => {
                if let Err(e) = kikulink_core::service_data::set_aside_seen(&self.config_dir()) {
                    tracing::warn!("service data: the notice comes back at the next start ({})", e.kind());
                }
                self.publish(Event::DataSetAside(Vec::new()));
                Ok(Value::Null)
            }
            Method::ReportWorksAnswered => {
                self.works_answered();
                Ok(Value::Null)
            }
            Method::DiagMark { note } => Ok(json(&crate::logging::mark(&note))),
            Method::DiagSetVerbose { level } => {
                let v = crate::logging::set_verbose(level);
                self.publish(Event::Verbose(v));
                Ok(json(&v))
            }
            Method::DiagBundle(params) => {
                let p = params.unwrap_or_default();
                let (mask, hci) = (p.mask.unwrap_or(true), p.hci.unwrap_or(true));
                blocking(Box::new(move |me| {
                    crate::bundle::create(me, mask, hci).map(|b| json(&b)).map_err(|e| {
                        tracing::error!("diagnostic bundle: {e}");
                        ErrorInfo {
                            code: "diag.bundle_failed".into(),
                            message: Msg { key: "error.bundle_failed".into(), args: vec![e] },
                        }
                    })
                }))
                .await
            }
            Method::ReceiverDiscover => {
                blocking(Box::new(|_| {
                    let found: Vec<ipc::ReceiverInfo> =
                        receiver::discover(None, receiver::DEFAULT_PORT, receiver::DISCOVER_TIMEOUT)
                            .iter()
                            .filter_map(convert)
                            .collect();
                    Ok(json(&found))
                }))
                .await
            }
            Method::SinkStart { output, adapter, codecs } => {
                self.feature_only(CoreSettings::a2dp_sink)?;
                let codecs = match codecs {
                    Some(keys) => codec::caps::sink_codecs_from_keys(&keys).map_err(|key| {
                        bad_request("sink.bad_codec", "sink.start", format!("the tool does not offer codec \"{key}\""))
                    })?,
                    None => codec::caps::sink_default_codecs(),
                };
                blocking(Box::new(move |me| {
                    // Beside a stream to headphones: on the same stack, or on
                    // a second adapter in a process of its own
                    let output = kikulink_core::sink::SinkOutput::Device(output);
                    let place = kikulink_core::sink::SinkPlace::from_id(&adapter);
                    me.service
                        .sink_start(output, place, codecs)
                        .map_err(|m| ErrorInfo { code: "sink.failed".into(), message: msg(&m) })?;
                    Ok(json(&me.service.sink_status()))
                }))
                .await
            }
            Method::SinkStop => {
                blocking(Box::new(move |me| {
                    me.service.sink_stop();
                    Ok(Value::Null)
                }))
                .await
            }
            Method::SinkStatus => Ok(json(&self.service.sink_status())),
            Method::LeSinkStart { output } => {
                self.feature_only(CoreSettings::le_audio_sink)?;
                blocking(Box::new(move |me| {
                    let output = kikulink_core::sink::SinkOutput::Device(output);
                    me.service
                        .le_sink_start(output)
                        .map_err(|m| ErrorInfo { code: "le_sink.failed".into(), message: msg(&m) })?;
                    Ok(json(&to_ipc_le_sink(me.service.le_sink_status())))
                }))
                .await
            }
            Method::LeSinkStop => {
                blocking(Box::new(move |me| {
                    me.service.le_sink_stop();
                    Ok(Value::Null)
                }))
                .await
            }
            Method::LeSinkStatus => Ok(json(&to_ipc_le_sink(self.service.le_sink_status()))),
            // The bit rate test (developer mode, issue #897)
            Method::RateTestPlan => {
                self.feature_only(CoreSettings::rate_test)?;
                self.service.rate_test_plan().map(|p| json(&p)).map_err(rate_test_error)
            }
            Method::RateTestStart { steps, step_secs, long_secs } => {
                self.feature_only(CoreSettings::rate_test)?;
                // A test that runs ends first (its session puts the settings
                // back): a worker thread
                blocking(Box::new(move |me| {
                    me.service.rate_test_start(steps, step_secs, long_secs).map(|s| json(&s)).map_err(rate_test_error)
                }))
                .await
            }
            Method::RateTestStop => {
                blocking(Box::new(move |me| {
                    me.service.rate_test_stop();
                    Ok(Value::Null)
                }))
                .await
            }
            // PC audio link: discovery and pairing block for seconds (worker
            // threads; the link keeps one scan and one pairing at a time)
            Method::PcLinkScan { host } => {
                self.developer_only()?;
                blocking(Box::new(move |me| {
                    let port = me.service.settings().pc_link.port;
                    Ok(json(&me.service.pc_link().scan(port, host.as_deref())))
                }))
                .await
            }
            Method::PcLinkPairingOpen => {
                self.developer_only()?;
                // The code goes to this client only, and is wiped here
                // once it is in the answer
                let mut open = self.service.pc_link().pairing_open().map_err(|(code, key)| err(code, key))?;
                let answer = json(&open);
                zeroize::Zeroize::zeroize(&mut open.code);
                Ok(answer)
            }
            Method::PcLinkPairingClose => {
                self.developer_only()?;
                self.service.pc_link().pairing_close();
                Ok(Value::Null)
            }
            Method::PcLinkPair { id, code, host } => {
                self.developer_only()?;
                blocking(Box::new(move |me| {
                    let port = me.service.settings().pc_link.port;
                    me.service.pc_link().pair(&id, &code, host.as_deref(), port).map(|p| json(&p)).map_err(|f| {
                        let (code, key) = f.codes();
                        err(code, key)
                    })
                }))
                .await
            }
            Method::PcLinkForget { id } => {
                self.developer_only()?;
                blocking(Box::new(move |me| {
                    me.service.pc_link().forget(&id);
                    Ok(Value::Null)
                }))
                .await
            }
            Method::PcLinkReconnect => {
                self.developer_only()?;
                self.service.pc_link().reconnect();
                Ok(Value::Null)
            }
            Method::OutputsAdd { address, tws } => {
                self.developer_only()?;
                if !self.service.settings().multi_output() {
                    return Err(err("developer.off", "ipc.error.developer_only"));
                }
                let addr = bt_api::parse_addr(address.trim())
                    .ok_or_else(|| bad_request("outputs.address", "outputs.add", format!("\"{address}\"")))?;
                self.service.outputs_add(addr, String::new(), tws).map_err(|e| {
                    if e == kikulink_core::OUTPUT_IS_STREAM {
                        err("outputs.stream", "ipc.error.output_is_stream")
                    } else if e == "tws" {
                        err("outputs.tws", "ipc.error.failed")
                    } else {
                        err("outputs.full", "ipc.error.failed")
                    }
                })?;
                Ok(json(&to_ipc_outputs(&self.service)))
            }
            Method::OutputsRemove { address } => {
                if let Some(addr) = bt_api::parse_addr(address.trim()) {
                    blocking(Box::new(move |me| {
                        me.service.outputs_remove(addr);
                        Ok(json(&to_ipc_outputs(&me.service)))
                    }))
                    .await
                } else {
                    Ok(json(&to_ipc_outputs(&self.service)))
                }
            }
            Method::OutputsOffset { address, ms } => {
                if let Some(addr) = bt_api::parse_addr(address.trim()) {
                    self.service.outputs_offset(addr, ms);
                }
                Ok(json(&to_ipc_outputs(&self.service)))
            }
            Method::OutputsCodec { address, codec: wanted } => {
                let key = wanted.as_deref().map(str::trim).filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("auto"));
                let choice = match key {
                    Some(k) => Some(
                        codec::CodecKind::from_key(k)
                            .ok_or_else(|| bad_request("outputs.codec", "outputs.codec", format!("\"{k}\"")))?,
                    ),
                    None => None,
                };
                if let Some(addr) = bt_api::parse_addr(address.trim()) {
                    self.service.outputs_codec(addr, choice);
                }
                Ok(json(&to_ipc_outputs(&self.service)))
            }
            Method::OutputsTws { swap, mono, shift_us, linked } => {
                self.service.outputs_pair(swap, mono, shift_us, linked);
                Ok(json(&to_ipc_outputs(&self.service)))
            }
            Method::OutputsVolume { address, volume } => {
                if let Some(addr) = bt_api::parse_addr(address.trim()) {
                    self.service.outputs_volume(addr, volume);
                }
                Ok(json(&to_ipc_outputs(&self.service)))
            }
            Method::OutputsChannel { address, channel } => {
                let pick = pipeline::channels::Pick::from_key(channel.trim())
                    .ok_or_else(|| bad_request("outputs.channel", "outputs.channel", format!("\"{channel}\"")))?;
                if let Some(addr) = bt_api::parse_addr(address.trim()) {
                    self.service.outputs_pick(addr, pick);
                }
                Ok(json(&to_ipc_outputs(&self.service)))
            }
            Method::ReceiverConnect { target } => {
                let target = if target.trim().is_empty() { receiver::AUTO.to_string() } else { target.trim().into() };
                if receiver::split_target(&target).is_none() {
                    return Err(bad_request("receiver.invalid_target", "receiver.connect", format!("\"{target}\"")));
                }
                blocking(Box::new(move |me| {
                    // Ends a previous connection first (bounded by its
                    // connect and discovery timeouts)
                    me.receiver.start(&target);
                    let _tx = me.service.settings_tx();
                    let mut s = me.service.settings();
                    if s.remote_sink != target {
                        s.remote_sink = target;
                        me.save_settings(s)?;
                    }
                    me.publish_receiver();
                    Ok(json(&me.receiver_state()))
                }))
                .await
            }
            Method::ReceiverDisconnect => {
                blocking(Box::new(|me| {
                    me.receiver.stop();
                    me.publish_receiver();
                    Ok(Value::Null)
                }))
                .await
            }
            Method::ReceiverConfigure { mtu, buffer_ms } => {
                let (mtu, buffer_ms) = (mtu.unwrap_or(0), buffer_ms.unwrap_or(0));
                if mtu > u16::MAX as u32 || (mtu != 0 && mtu < 48) || buffer_ms > 10_000 {
                    return Err(bad_request(
                        "receiver.bad_settings",
                        "receiver.configure",
                        format!("mtu {mtu}, buffer {buffer_ms} ms"),
                    ));
                }
                if !self.receiver.configure(mtu, buffer_ms) {
                    return Err(err("receiver.not_connected", "receiver.off"));
                }
                Ok(Value::Null)
            }
            Method::ReceiverStatus => Ok(json(&self.receiver_state())),
            Method::MicTestRecord => {
                blocking(Box::new(|me| {
                    let restart = me.service.mic_test_record().map_err(|code| {
                        let key = if code == "mic_test.le_audio" {
                            "error.mic_test_le_audio"
                        } else {
                            "error.mic_test_not_streaming"
                        };
                        err(code, key)
                    })?;
                    if restart {
                        // A stack with voice: the profile in use starts again
                        let (_, s) = me.snapshot();
                        let Some(name) = s.stream.profile else {
                            me.service.mic_test_end();
                            return Err(err("mic_test.not_streaming", "error.mic_test_not_streaming"));
                        };
                        tracing::info!("mic test: {} starts again with voice", kikulink_core::diag::quoted(&name));
                        if let Err(e) = me.restart_profile(&name) {
                            me.service.mic_test_end();
                            return Err(e);
                        }
                    }
                    Ok(json(&me.service.mic_test_status()))
                }))
                .await
            }
            Method::MicTestStop => {
                self.service.mic_test_stop();
                Ok(json(&self.service.mic_test_status()))
            }
            Method::MicTestPlay => {
                self.service.mic_test_play();
                Ok(json(&self.service.mic_test_status()))
            }
            Method::MicTestStatus => Ok(json(&self.service.mic_test_status())),
            Method::MicTestEnd => {
                self.service.mic_test_end();
                Ok(Value::Null)
            }
            Method::HidCode => {
                developer(self)?;
                Ok(json(&ipc::HidCode { code: self.service.hid_code() }))
            }
            Method::HidEnable { code, other_input_at_hand, risk_understood } => {
                developer(self)?;
                blocking(Box::new(move |me| {
                    me.service.hid_confirm(&code, other_input_at_hand, risk_understood).map_err(|m| hid_err(&m))?;
                    me.set_hid_host(true)?;
                    // The path to Windows tested at once: on failure the
                    // feature goes off again, as hid.disable turns it off
                    if let Err(m) = me.service.hid_self_test_enable() {
                        let _ = me.set_hid_host(false);
                        return Err(hid_err(&m));
                    }
                    Ok(Value::Null)
                }))
                .await
            }
            Method::HidDisable => blocking(Box::new(|me| me.set_hid_host(false))).await,
            Method::HidStatus => Ok(json(&ipc::HidStatus {
                devices: to_ipc_hid_devices(self.service.hid_devices()),
                counts: self.service.hid_counts().map(|c| ipc::HidCounts {
                    reports: c.reports,
                    undecoded: c.undecoded,
                    events: c.events,
                    injected: c.injected,
                    blocked: c.blocked,
                    refused: c.refused,
                }),
            })),
            Method::HidAdd { address, name, le } => {
                developer(self)?;
                blocking(Box::new(move |me| {
                    me.service.hid_add(&address, &name, le).map_err(|m| hid_err(&m))?;
                    Ok(Value::Null)
                }))
                .await
            }
            Method::HidConnect { address } => {
                developer(self)?;
                blocking(Box::new(move |me| {
                    me.service.hid_connect(&address).map_err(|m| hid_err(&m))?;
                    Ok(Value::Null)
                }))
                .await
            }
            Method::HidRemove { address } => {
                blocking(Box::new(move |me| {
                    me.service.hid_remove(&address);
                    Ok(Value::Null)
                }))
                .await
            }
            Method::HidCheckCancel { address } => {
                blocking(Box::new(move |me| {
                    me.service.hid_check_cancel(&address);
                    Ok(Value::Null)
                }))
                .await
            }
            Method::HidCheckDismiss => {
                self.service.hid_check_dismiss();
                Ok(Value::Null)
            }
            Method::AppCheckUpdate => blocking(Box::new(|me| me.check_update().map(|u| json(&u)))).await,
            Method::AppHiddenToTray => {
                self.hidden_to_tray();
                Ok(Value::Null)
            }
            Method::AppNotifyTest => {
                self.notify_test();
                Ok(Value::Null)
            }
            Method::AppUpdateLater { version } => {
                self.update_told(&version);
                Ok(Value::Null)
            }
            Method::SettingsBackup { path, pairings } => {
                not_in_service_mode()?;
                blocking(Box::new(move |me| {
                    crate::settings_backup::create(&me.config_dir(), Path::new(&path), pairings).map(|b| json(&b))
                }))
                .await
            }
            Method::SettingsInspectBackup { path } => {
                not_in_service_mode()?;
                blocking(Box::new(move |_| crate::settings_backup::inspect(Path::new(&path)).map(|r| json(&r.info))))
                    .await
            }
            Method::SettingsRestore { path } => {
                not_in_service_mode()?;
                blocking(Box::new(move |me| {
                    let r = crate::settings_backup::inspect(Path::new(&path))?;
                    me.autostart_as(r.start_with_windows, r.start_minimized);
                    me.restart_with(crate::settings_backup::Change::Restore(Box::new(r)));
                    Ok(Value::Null)
                }))
                .await
            }
            Method::AppQuit => {
                blocking(Box::new(|me| {
                    me.auto_restore_on_exit();
                    me.quit();
                    Ok(Value::Null)
                }))
                .await
            }
            // Service mode: the core stays (crate::headless)
            Method::AppClose => {
                if paths::service_mode() {
                    blocking(Box::new(|me| {
                        crate::headless::close_for_user(me);
                        Ok(Value::Null)
                    }))
                    .await
                } else {
                    blocking(Box::new(|me| {
                        me.auto_restore_on_exit();
                        me.quit();
                        Ok(Value::Null)
                    }))
                    .await
                }
            }
            Method::AppRunAsAdmin { call } => {
                let service = kikulink_core::paths::service_mode();
                blocking(Box::new(move |me| crate::rules::run_as_admin(&call, &**me, service))).await
            }
            Method::AppQuitForUpdate => match self.service.state() {
                CoreStreamState::Connecting | CoreStreamState::Streaming | CoreStreamState::Reconnecting => {
                    Err(err("app.streaming", "ui.update.streaming"))
                }
                CoreStreamState::Idle | CoreStreamState::Error => {
                    tracing::info!("exiting for an update");
                    self.quit();
                    Ok(Value::Null)
                }
            },
            Method::DiagHciPipeStart => {
                #[cfg(windows)]
                let started = {
                    struct WinCapturePipe(win_sys::pipe::SyncPipeServer);
                    impl bt_hci::capture::CapturePipe for WinCapturePipe {
                        fn accept_poll(&self, stop: &std::sync::atomic::AtomicBool) -> std::io::Result<bool> {
                            self.0.accept_poll(stop)
                        }
                        fn write_all(&self, data: &[u8], stop: &std::sync::atomic::AtomicBool) -> std::io::Result<()> {
                            self.0.write_all(data, stop)
                        }
                        fn disconnect(&self) {
                            self.0.disconnect();
                        }
                    }
                    let pipe_name = format!(r"\\.\pipe\kikulink_hci_{}", std::process::id());
                    win_sys::pipe::SyncPipeServer::create(&pipe_name)
                        .and_then(|s| self.service.hci_pipe_start_with(&pipe_name, WinCapturePipe(s)))
                };
                #[cfg(not(windows))]
                let started: std::io::Result<String> = Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "live HCI named pipe is only supported on Windows",
                ));
                let name = started.map_err(|e| {
                    tracing::warn!("live HCI pipe failed: {e}");
                    err("diag.hci_pipe_failed", "error.settings_save")
                })?;
                self.publish(Event::HciPipe(Some(name.clone())));
                Ok(Value::String(name))
            }
            Method::DiagHciPipeStop => {
                self.service.hci_pipe_stop();
                self.publish(Event::HciPipe(None));
                Ok(Value::Null)
            }
            Method::HidProfiler => {
                let snap = self.service.hid_profiler().unwrap_or_default();
                let le_interval_ms = self.service.hid_le_interval_ms();
                Ok(json(&ipc::HidProfilerStats {
                    reports: snap.reports,
                    rate_hz: snap.rate_hz,
                    avg_ms: snap.avg_ms,
                    p99_ms: snap.p99_ms,
                    max_ms: snap.max_ms,
                    buckets: snap.buckets.to_vec(),
                    le_interval_ms,
                }))
            }
            Method::HidProfilerReset => {
                self.service.hid_profiler_reset();
                Ok(Value::Null)
            }
            Method::HidRequestLowLatency { address } => {
                let parsed = match address {
                    Some(ref a) => Some(
                        bt_api::parse_addr(a).ok_or_else(|| err("hid.bad_address", "error.invalid_address_format"))?,
                    ),
                    None => None,
                };
                self.service.hid_request_le_interval(parsed).map_err(|e| {
                    tracing::warn!("HID low-latency interval request failed (0x{e:02X})");
                    err("hid.low_latency_failed", "error.hid_connect_failed")
                })?;
                Ok(Value::Null)
            }
            Method::SecondaryStart { profile, adapter_id } => {
                let id_trimmed = adapter_id.trim().to_string();
                let (_, snap) = self.snapshot();
                let Some(adapter) = snap
                    .adapter
                    .adapters
                    .iter()
                    .find(|a| a.instance_id.eq_ignore_ascii_case(&id_trimmed) && a.driver == DriverKind::Winusb)
                else {
                    return Err(err("secondary.bad_adapter", "error.adapter_not_found"));
                };
                let settings = self.service.settings();
                let primary_id = if !settings.adapter_id.trim().is_empty() {
                    Some(settings.adapter_id.trim().to_string())
                } else {
                    snap.adapter.adapters.iter().find(|a| a.driver == DriverKind::Winusb).map(|a| a.instance_id.clone())
                };
                let assist_id = settings.debug_mode.then_some(settings.auracast_assist_adapter_id.as_str());
                let in_use = self.service.adapters_in_use();
                if Self::secondary_adapter_conflict(
                    &id_trimmed,
                    primary_id.as_deref(),
                    &in_use,
                    &settings.auracast_adapter_id,
                    assist_id,
                ) {
                    return Err(err("secondary.busy_adapter", "error.secondary_busy_adapter"));
                }
                let (_, prof) = self.load_profile_for_start(&profile)?;
                if bt_api::parse_addr(&prof.device_address).is_none() {
                    return Err(err("profile.invalid_address", "error.invalid_address"));
                }
                let adapter_label = if adapter.display_name.is_empty() {
                    adapter.device_name.clone()
                } else {
                    adapter.display_name.clone()
                };
                let started = self.workers.start(
                    self,
                    crate::worker::SecondaryStartRequest {
                        adapter_id: adapter.instance_id.clone(),
                        adapter_name: adapter_label,
                        profile_name: prof.name.clone(),
                        device_address: prof.device_address.clone(),
                        device_name: prof.device_name.clone(),
                        codec: prof.codec.clone(),
                        match_source: settings.match_source
                            || (settings.debug_mode && settings.dev_overrides.match_source),
                        developer_codecs: settings.debug_mode,
                    },
                )?;
                Ok(json(&started))
            }
            Method::SecondaryStop { id } => {
                let _ = self.workers.stop(self, &id);
                Ok(Value::Null)
            }
            Method::SecondaryRestart { id } => {
                blocking(Box::new(move |me| Ok(json(&me.workers.restart(me, &id)?)))).await
            }
            Method::SecondaryVolume { id, volume } => {
                let _ = self.workers.set_volume(self, &id, volume);
                Ok(Value::Null)
            }
            Method::AppProcesses => blocking(Box::new(|me| Ok(json(&me.processes.inspect(me))))).await,
            Method::AppRestartCore => {
                if paths::service_mode() {
                    return Err(err(ipc::access::NOT_IN_SERVICE, "error.service_mode"));
                }
                if !self.has_restart_handler() {
                    return Err(err("app.restart_unsupported", "error.restart_unsupported"));
                }
                let me = self.clone();
                std::thread::Builder::new()
                    .name("core-restart".into())
                    .spawn(move || {
                        std::thread::sleep(Duration::from_millis(35));
                        let _ = me.restart_core_process();
                    })
                    .ok();
                Ok(Value::Null)
            }
            Method::AppCleanupOrphans => {
                blocking(Box::new(|me| Ok(json(&crate::processes::cleanup_orphans(me))))).await
            }
            Method::AppTerminateProcess { pid } => {
                blocking(Box::new(move |me| Ok(json(&crate::processes::terminate_process(me, pid)?)))).await
            }
            Method::DevVerifyHardware => {
                self.developer_only()?;
                blocking(Box::new(|me| Ok(json(&crate::verify::run_hardware_verify(me))))).await
            }
            Method::DevAfhBenchmarkStart => {
                self.developer_only()?;
                Ok(json(&self.afh_bench.start(self)))
            }
            Method::DevAfhBenchmarkStop => {
                self.developer_only()?;
                self.afh_bench.stop_signal();
                Ok(json(&self.afh_bench.status()))
            }
            Method::DevAfhBenchmarkStatus => Ok(json(&self.afh_bench.status())),
            Method::CodecTestStore => {
                self.developer_only()?;
                Ok(json(&kikulink_core::codec_test::load(&self.config_dir())))
            }
            Method::CodecTestScan { device, mode } => {
                self.developer_only()?;
                Ok(json(&self.codec_test_scan(&device, mode)))
            }
            Method::CodecTestForce { device, target } => {
                self.developer_only()?;
                self.codec_test_force(&device, &target)?;
                Ok(Value::Null)
            }
            Method::CodecTestForceCustom { device, test } => {
                self.developer_only()?;
                self.codec_test_force_custom(&device, &test)?;
                Ok(Value::Null)
            }
            Method::CodecPresetCatalogue => {
                self.developer_only()?;
                Ok(json(&codec_preset_catalogue()))
            }
            Method::CodecTestMark { device, target, verdict, played, mic_verdict } => {
                self.developer_only()?;
                Ok(json(&self.codec_test_mark(&device, &target, verdict, played.as_deref(), mic_verdict)))
            }
            Method::CodecTestReset { device, targets } => {
                self.developer_only()?;
                Ok(json(&self.codec_test_reset(&device, targets.as_deref())))
            }
            Method::CodecTestHeard { device, codec, preset, mic, game } => {
                self.developer_only()?;
                Ok(json(&self.codec_test_heard(&device, codec.as_deref(), &preset, mic, game)))
            }
            Method::CodecTestSignal { on } => {
                self.developer_only()?;
                Ok(Value::Bool(self.codec_test_signal(on)?))
            }
            Method::CodecTestMicLevel => {
                self.developer_only()?;
                Ok(json(
                    &pipeline::mic_monitor::mic_level()
                        .map(|l| ipc::CodecMicLevel { peak_dbfs: l.peak_dbfs, rms_dbfs: l.rms_dbfs }),
                ))
            }
            Method::CodecTestMicOutput { device } => {
                self.developer_only()?;
                *self.tester_mic_out.lock().unwrap_or_else(|e| e.into_inner()) =
                    device.filter(|d| !d.trim().is_empty());
                Ok(Value::Null)
            }
        }
    }

    pub fn watch_automation_loop(&self) {
        loop {
            std::thread::sleep(Duration::from_secs(2));
            self.poll_automation();
        }
    }

    /// Codec tester: scan `device` (an identity address) on the active adapter
    /// at `mode`, record the result and return the device's updated scans.
    ///
    /// L1 declared (milestone 2): reads the device's advertised capabilities
    /// (LE: the LC3 presets its PAC records allowed, sink and microphone;
    /// classic: the A2DP codecs it offered) and records each as `Declared`,
    /// keyed by the active adapter and a fingerprint of its cached GATT
    /// service UUIDs plus those declared presets. The L2 negotiation attempts
    /// (milestone 3) and L3 heard (milestone 4) raise cells from there.
    fn codec_test_scan(&self, device: &str, mode: ipc::CodecScanMode) -> ipc::DeviceScans {
        use kikulink_core::codec_test as ct;
        let dir = self.config_dir();
        let (_, snap) = self.snapshot();
        let dev = snap.devices.iter().find(|d| d.address.eq_ignore_ascii_case(device));
        let name = dev.map(|d| d.name.clone()).unwrap_or_default();
        let le_audio = dev.is_some_and(|d| d.le_audio);
        // L1 declared capabilities for this device.
        let (sink_presets, source_presets, classic) = match dev {
            Some(d) if d.le_audio => (d.le_presets.clone(), d.le_mic_presets.clone(), Vec::new()),
            Some(d) => {
                // Classic: what it offered, plus codecs it streams with but
                // does not list and ones offered only on request, order kept.
                let mut keys = d.codecs.clone();
                for k in d.codecs_assumed.iter().chain(d.codecs_on_request.iter()) {
                    if !keys.contains(k) {
                        keys.push(k.clone());
                    }
                }
                (Vec::new(), Vec::new(), keys)
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        // The adapter this scan ran on (the one in use).
        let adapter = match &snap.adapter.active {
            Some(a) => ipc::ScanAdapter {
                vid: a.vid,
                pid: a.pid,
                chip: a.display_name.clone(),
                instance_id: snap.adapter.active_instance.clone().unwrap_or_default(),
            },
            None => ipc::ScanAdapter { vid: 0, pid: 0, chip: String::new(), instance_id: String::new() },
        };
        // GATT service UUIDs from the last connection (cached, no live link
        // needed); empty for a classic device or one never connected, so the
        // fingerprint then rests on the declared PACS alone.
        let gatt = if le_audio { self.codec_test_gatt_uuids(device) } else { Vec::new() };
        let fingerprint = ct::fingerprint(&gatt, &sink_presets, &source_presets);
        let mut scan = ct::declared_scan(adapter, fingerprint, sink_presets, source_presets, &classic);

        // L2 (milestone 3): Quick/Full lay out the preset × mic × game matrix
        // the scan targets. The live attempts that fill in Negotiated/Failed
        // run on hardware (codec_test::negotiate_plan with a stream-start
        // attempt); the game axis is left out of the automatic layout, as game
        // mode is a vendor path chosen per device.
        if le_audio && mode != ipc::CodecScanMode::Declared {
            let has_source = !scan.declared_source_presets.is_empty();
            let sinks = scan.declared_sink_presets.clone();
            let plan = ct::cell_plans(mode, &sinks, has_source, false);
            ct::lay_out_plan(&mut scan, &plan);
        }

        // L2 from the live stream: a codec or LC3 preset the device is streaming
        // with *right now* is negotiated by definition, so Quick/Full record it
        // as such — real evidence with no forced, audio-interrupting attempts.
        // Only when the device picked is the one currently streaming.
        if mode != ipc::CodecScanMode::Declared
            && snap.stream.state == ipc::StreamState::Streaming
            && let Some(info) = &snap.stream.info
        {
            let streaming_dev = snap
                .stream
                .profile
                .as_deref()
                .and_then(|name| snap.profiles.iter().find(|p| p.name == name))
                .map(|p| p.device_address.clone());
            // A saved profile must name this device; a profile-less stream is
            // the tester's own forced (transient) stream, which it only ever
            // starts for the device being tested, so accept it too.
            let matches = match streaming_dev {
                Some(a) => a.eq_ignore_ascii_case(device),
                None => true,
            };
            if matches {
                match &info.le {
                    // LE: the live LC3 preset (matched by name; recorded even if
                    // it was not in the declared sink list). A game-mode (GMAP)
                    // preset carries a "_gr"/"_gs" class, so record it in the
                    // game cell — otherwise the Game branch's leaf never lights
                    // up and the result hides in an unseen media cell. (The
                    // source/mic side is not reported in the sink stream info.)
                    Some(le) if !le.preset.is_empty() => {
                        // GMAP game presets carry a "_gr"/"_gs" class; the vendor
                        // game codec is the preset "game_48" (its earbud form
                        // "game_48_tws"). All record in the game cell so the Game
                        // branch's leaf lights up; the vendor forms fold onto the
                        // single "game_48" leaf the tester shows.
                        let game =
                            le.preset.ends_with("_gr") || le.preset.ends_with("_gs") || le.preset.starts_with("game_");
                        let preset_key = if le.preset.starts_with("game_") { "game_48" } else { le.preset.as_str() };
                        // The microphone (source) side is live when the voice
                        // link carries LE audio: the source-ASE came up and its
                        // decode pipeline runs — the exact parallel of the sink's
                        // "negotiated". A live mic makes this a duplex, so record
                        // the duplex cell (mic = true) and give the source its own
                        // verdict beside the sink's. Without the mic, the sink-only
                        // cell is recorded as before.
                        let voice_le = snap.stream.voice.as_ref().filter(|v| v.link == "le");
                        let mic_up = voice_le.is_some();
                        // For a GMAP `_gr` sink, name the microphone (`_gs`)
                        // pairing actually live from the voice link's rate and
                        // frame, so the result lands on the exact sink×mic cell
                        // of the matrix. The vendor game microphone (sink
                        // "game_48") is not a `_gs`, so it stays unpaired (None).
                        let mic_preset = voice_le
                            .filter(|_| preset_key.ends_with("_gr"))
                            .and_then(|v| le_audio::presets::gs_name(v.rate, v.frame_us));
                        let cell = ct::lc3_cell(&mut scan, preset_key, mic_up, game, mic_preset.as_deref());
                        ct::raise(&mut cell.verdict, ipc::CodecVerdict::Negotiated);
                        if mic_up {
                            ct::raise_opt(&mut cell.mic_verdict, Some(ipc::CodecVerdict::Negotiated));
                        }
                    }
                    // Classic: `info.codec` is the codec's display name; raise
                    // the declared cell whose key maps to it.
                    _ => {
                        for c in &mut scan.classic {
                            if codec::CodecKind::from_key(&c.codec).map(|k| k.name()) == Some(info.codec.as_str()) {
                                ct::raise(&mut c.verdict, ipc::CodecVerdict::Negotiated);
                            }
                        }
                    }
                }
                // Voice / call link live: the call codec (CVSD / mSBC over HFP,
                // LC3-SWB over LE) is negotiated by definition — raise its own
                // voice cell so a successful call test lights up, the parallel of
                // the sink/classic records above.
                if let Some(v) = &snap.stream.voice
                    && ct::VOICE_CODECS.contains(&v.codec.as_str())
                {
                    ct::raise(&mut ct::voice_cell(&mut scan, &v.codec).verdict, ipc::CodecVerdict::Negotiated);
                }
            }
        }

        let mut store = ct::load(&dir);
        let entry = ct::device_entry(&mut store, device, &name);
        ct::merge_scan(entry, scan);
        let out = entry.clone();
        if let Err(e) = ct::save(&dir, &store) {
            tracing::warn!("codec tester: cannot save the store: {e}");
        }
        out
    }

    /// The cached GATT service UUIDs of an LE device (its last connection),
    /// for the scan fingerprint; empty when none are cached.
    fn codec_test_gatt_uuids(&self, device: &str) -> Vec<String> {
        let file = paths::pairing_dir(&self.config_dir()).join(bt_store::le_gatt_cache::FILE_NAME);
        bt_store::le_gatt_cache::service_uuids(&file, &device.to_uppercase()).unwrap_or_default()
    }

    /// Codec tester, L2 (Stage 2 manual test): force one codec or LC3 preset
    /// onto `device` as a *transient* stream. The device's saved profile is the
    /// base (so its per-device settings stay right), but a copy with an empty
    /// name is streamed — `begin_stream(req, None)` does not remember or
    /// activate it, and the Windows default device is left alone — so nothing
    /// in the user's configuration changes. A short while later the screen runs
    /// a Quick scan, which records the live codec/preset as negotiated.
    fn codec_test_force(&self, device: &str, target: &ipc::CodecTestTarget) -> Result<(), ErrorInfo> {
        /// The forced Streaming Audio Context (raw `CONTEXT_*` bitmask) a codec
        /// test target asks for, or None to keep the context the preset implies.
        fn codec_test_context(target: &ipc::CodecTestTarget) -> Option<u16> {
            use le_audio::defs::{CONTEXT_CONVERSATIONAL, CONTEXT_GAME, CONTEXT_MEDIA, CONTEXT_UNSPECIFIED};
            match target {
                ipc::CodecTestTarget::Lc3 { audio_context, .. } => match audio_context {
                    ipc::CodecAudioContext::Auto => None,
                    ipc::CodecAudioContext::Unspecified => Some(CONTEXT_UNSPECIFIED),
                    ipc::CodecAudioContext::Conversational => Some(CONTEXT_CONVERSATIONAL),
                    ipc::CodecAudioContext::Media => Some(CONTEXT_MEDIA),
                    ipc::CodecAudioContext::Game => Some(CONTEXT_GAME),
                },
                ipc::CodecTestTarget::Classic { .. } => None,
                // Voice codecs (CVSD / mSBC / LC3-SWB) go over the classic SCO
                // call link, which has no LE Audio context.
                ipc::CodecTestTarget::Voice { .. } => None,
            }
        }
        let settings = self.service.settings();
        let dir = self.config_dir();
        let name = self
            .snapshot()
            .1
            .devices
            .iter()
            .find(|d| d.address.eq_ignore_ascii_case(device))
            .map(|d| d.name.clone())
            .unwrap_or_default();
        // The device's saved profile keeps its correct settings; otherwise a
        // plain loopback profile for the address.
        let mut p = profiles::load(&dir)
            .into_iter()
            .find(|p| p.device_address.eq_ignore_ascii_case(device))
            .unwrap_or_else(|| CoreProfile {
                device_address: device.trim().to_uppercase(),
                device_name: name,
                capture_mode: "loopback".into(),
                ..CoreProfile::default()
            });
        // The device's own profile name, kept so the live stream still reports
        // which headphones it belongs to. The tray and Home resolve the active
        // device by this name, and begin_stream applies that device's EQ,
        // crossfeed and LE channels by it — exactly as an ordinary connection
        // does. Without it the stream looks device-less, so the tray showed an
        // empty picker and could fall back to a stale codec, worse still when
        // the device's Output Source is not the Windows default.
        let profile_name = (!p.name.trim().is_empty()).then(|| p.name.clone());
        // The device's own "make it the default output" choice is kept, so the
        // test behaves like an ordinary connection — if the profile's Default
        // toggle is on, Windows switches its default output to the device, just
        // as a normal session would. Only the saved name is dropped from the
        // request (the live profile is passed to begin_stream below instead) and
        // the volume sync is left off so a probe never yanks the volume.
        p.name = String::new();
        p.volume_sync = "off".into();
        // The tester's microphone-output override: render the test microphone to
        // the chosen Windows output (another sound card) instead of the profile's
        // own device. Applied before the mic-routing block below reads
        // `mic_device_id`; empty keeps the normal routing.
        if let Some(dev) = self.tester_mic_out.lock().unwrap_or_else(|e| e.into_inner()).clone()
            && !dev.trim().is_empty()
        {
            p.mic_device_id = dev;
            p.mic_device_name = String::new();
        }
        match target {
            ipc::CodecTestTarget::Classic { codec } => {
                p.le_audio = false;
                p.hearing_aid = false;
                p.codec = codec.trim().to_ascii_lowercase();
                p.codec_forced = true;
                p.codec_fallback = false;
                if p.quality.trim().is_empty() {
                    p.quality = "hq".into();
                }
            }
            ipc::CodecTestTarget::Lc3 { preset, mic, game, mic_preset, .. } => {
                p.le_audio = true;
                p.hearing_aid = false;
                let preset = preset.trim().to_string();
                if *game && *mic && preset == le_audio::presets::GAME {
                    // The vendor game codec's duplex is its native Game Mode
                    // with the microphone: the vendor sink (`game_48`) and the
                    // vendor's own game microphone, which the planner adds for
                    // the Game Mode sink (`plan_source`, not a GMAP `_gs` pair —
                    // `manual_game_duplex` cannot name the vendor mic). This is
                    // the real "Game audio with the microphone" path.
                    p.le_game = true;
                    p.le_preset = preset;
                    p.le_mic_preset = String::new();
                    p.le_call_preset = String::new();
                } else if *game && *mic {
                    // GMAP game duplex: the sink preset with the Game context
                    // next to a frame-matched game microphone (_gs). The
                    // microphone is active and now judged too (its own verdict),
                    // but the sink keeps its own. The duplex is built from the
                    // call preset + call-game flag + mic preset
                    // (profile_game_duplex).
                    // The microphone pairing: the explicit one the cell names
                    // (the sink×mic matrix), else the automatic frame-matched
                    // default ([`game_mic_for`]).
                    p.le_call_preset = preset.clone();
                    p.le_call_game = true;
                    p.le_mic_preset = mic_preset
                        .clone()
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| le_audio::presets::game_mic_for(&preset).unwrap_or_default().to_string());
                    p.le_preset = preset;
                } else if *mic {
                    // Microphone (source), or a BAP conversational duplex when
                    // the cell names a separate mic preset. The sink preset is
                    // rendered while a source ASE captures: `mic_preset` when the
                    // cell carries one (duplex — e.g. sink 48_1_1 + mic 16_1_1),
                    // else the sink preset itself (a plain source test). Not
                    // game — plain bidirectional LC3; `headset_mic` is turned On
                    // below (without it the stream was sink-only and never
                    // brought the microphone up) and `exact` + the Conversational
                    // context pin both directions. The live recorder keys the
                    // cell by (preset, mic, game, mic_preset).
                    p.le_preset = preset.clone();
                    p.le_mic_preset = mic_preset.clone().filter(|m| !m.trim().is_empty()).unwrap_or(preset);
                    p.le_call_preset = String::new();
                } else {
                    p.le_preset = preset;
                    // A plain sink test: let the mic/call presets stay automatic.
                    p.le_mic_preset = String::new();
                    p.le_call_preset = String::new();
                }
            }
            ipc::CodecTestTarget::Voice { codec } => {
                let key = codec.trim().to_ascii_lowercase();
                p.hearing_aid = false;
                // Classic HFP/SCO call codec (CVSD / mSBC / LC3-SWB). LC3-SWB
                // here is the HFP 1.9 super-wideband codec (HFP codec id 3), the
                // same group as the "Calls and microphone" cards — the call link
                // is a classic SCO link, not an LE Audio stream. The LE Audio
                // LC3 32 kHz conversational duplex is a different capability,
                // covered by the LE Audio 32_2_1 presets in their own branch.
                p.le_audio = false;
                p.voice_codec = key;
                // Open the headset microphone so the call (SCO) link is
                // established; the forced codec is pinned on the request below.
                p.headset_mic = "on".into();
            }
        }
        if p.capture_mode.trim().is_empty() {
            p.capture_mode = "loopback".into();
        }
        let mut req = p
            .to_request(settings.legacy_max_media_payload())
            .map_err(|_| err("profile.invalid_address", "error.invalid_address"))?;
        req.developer_codecs = settings.developer_codecs();
        req.source = settings.source_in_force(req.source);
        req.mute_output = settings.mutes_output();
        // Keep the microphone up for any test that needs the call/source link —
        // an LC3 microphone/game duplex, or a voice (call) codec test, which
        // brings up the HFP SCO / LE call link by opening the microphone. The
        // tester is meant to behave like an ordinary connection (only the codec
        // is forced), so the microphone routes the normal way — to the device's
        // own mic output (its profile's mic device) — exactly as a real headset-
        // mic / call session would. Only when no mic device is configured does
        // it fall back to a throwaway WAV, so a voice codec is still testable
        // without first setting a monitor up.
        let wants_mic =
            matches!(target, ipc::CodecTestTarget::Lc3 { mic: true, .. } | ipc::CodecTestTarget::Voice { .. });
        if wants_mic {
            if p.mic_device_id.trim().is_empty() {
                let wav = dir.join("codec_test_mic.wav").to_string_lossy().into_owned();
                req.headset_mic = HeadsetMic::On;
                req.mic_output = Some(wav.clone());
                if let Some(le) = req.le.as_mut() {
                    le.headset_mic = HeadsetMic::On;
                    le.mic_output = Some(wav);
                }
            } else {
                set_headset_mic(&mut req, HeadsetMic::On, &p.mic_device_id);
            }
            // The call microphone's codec, chosen as in a normal session.
            set_mic_codec(&mut req, &p, settings.auto_codec);
        }
        // A forced classic HFP call codec is pinned on the request so it holds
        // even when Auto-select is on: to_request leaves voice_codec None, and
        // without this the AG renegotiates (a forced CVSD came up mSBC). All
        // three — CVSD, mSBC and LC3-SWB (HFP codec id 3) — go over the classic
        // SCO link, so each is pinned here.
        if let ipc::CodecTestTarget::Voice { codec } = target {
            let key = codec.trim().to_ascii_lowercase();
            req.voice_codec = kikulink_core::VoiceCodec::from_name(&key);
            // Present a virtual active call so the headset enters call mode and
            // plays the forced codec on its speaker (opening the SCO alone
            // leaves the call indicator at 0 — the headset stays idle and
            // silent, only its microphone streams).
            req.voice_as_call = true;
        }
        // Test exactly the forced preset: no descent to another codec, so the
        // user hears and the tree records only the codec under test (a forced
        // one that will not hold stays down — silence — instead of a fallback
        // playing an unrelated codec). The per-branch Audio Context selector,
        // when set, forces the sink's Streaming Audio Context too.
        if let Some(le) = req.le.as_mut() {
            le.exact = true;
            le.audio_context = codec_test_context(target);
        }
        tracing::info!("codec tester: force {target:?}");
        self.begin_stream(req, profile_name);
        Ok(())
    }

    /// Codec tester, manual panel ("build any variant"): force a fully
    /// hand-built LC3 QoS. The sink and/or microphone direction streams at
    /// exactly the given rate, frame, octets, RTN, transport latency and
    /// presentation delay — injected as reserved custom presets
    /// (`lc3_custom` / `lc3_custom_mic`) the plan's table picks up
    /// (`bt_api::tuning::set_custom_presets`). Two directions make a
    /// conversational duplex; a microphone alone still renders its own config so
    /// there is a sink ASE to carry it. Transient, exact (no fallback), like
    /// [`Self::codec_test_force`].
    fn codec_test_force_custom(&self, device: &str, test: &ipc::CustomLc3Test) -> Result<(), ErrorInfo> {
        const SINK_NAME: &str = "lc3_custom";
        const MIC_NAME: &str = "lc3_custom_mic";
        if test.sink.is_none() && test.mic.is_none() {
            return Ok(());
        }
        if !test.sink.iter().chain(&test.mic).all(custom_qos_fits) {
            return Err(bad_request("codec_test.bad_qos", "codec_test.force_custom", "QoS out of range".into()));
        }
        let spec = |name: &str, q: &ipc::CustomLc3Qos| bt_api::tuning::CustomPreset {
            name: name.to_string(),
            rate_hz: q.rate_hz,
            frame_us: q.frame_us,
            octets: q.octets,
            rtn: q.rtn,
            max_transport_latency_ms: q.max_transport_latency_ms,
            presentation_delay_us: q.presentation_delay_us,
        };
        let mut customs = Vec::new();
        if let Some(q) = &test.sink {
            customs.push(spec(SINK_NAME, q));
        }
        if let Some(q) = &test.mic {
            customs.push(spec(MIC_NAME, q));
        }
        bt_api::tuning::set_custom_presets(customs);

        let settings = self.service.settings();
        let dir = self.config_dir();
        let name = self
            .snapshot()
            .1
            .devices
            .iter()
            .find(|d| d.address.eq_ignore_ascii_case(device))
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let mut p = profiles::load(&dir)
            .into_iter()
            .find(|p| p.device_address.eq_ignore_ascii_case(device))
            .unwrap_or_else(|| CoreProfile {
                device_address: device.trim().to_uppercase(),
                device_name: name,
                capture_mode: "loopback".into(),
                ..CoreProfile::default()
            });
        // Keep the device's profile name so the live stream stays tied to the
        // right headphones (tray/Home resolve the device by it, and the device's
        // EQ/routing apply) — passed to begin_stream below.
        let profile_name = (!p.name.trim().is_empty()).then(|| p.name.clone());
        p.name = String::new();
        // Keep the profile's default-output choice (behave like a normal
        // connection); only the volume sync is left off during a probe.
        p.volume_sync = "off".into();
        p.le_audio = true;
        p.hearing_aid = false;
        p.le_call_preset = String::new();
        // The render (sink) preset: the custom sink, or the custom microphone
        // when only a microphone direction is built (so a render ASE carries it).
        p.le_preset = if test.sink.is_some() { SINK_NAME.into() } else { MIC_NAME.into() };
        p.le_mic_preset = if test.mic.is_some() { MIC_NAME.into() } else { String::new() };
        if p.capture_mode.trim().is_empty() {
            p.capture_mode = "loopback".into();
        }
        let mut req = p
            .to_request(settings.legacy_max_media_payload())
            .map_err(|_| err("profile.invalid_address", "error.invalid_address"))?;
        req.developer_codecs = settings.developer_codecs();
        req.source = settings.source_in_force(req.source);
        req.mute_output = settings.mutes_output();
        if let Some(le) = req.le.as_mut().filter(|_| test.mic.is_some()) {
            le.headset_mic = HeadsetMic::On;
            le.mic_output = Some(dir.join("codec_test_mic.wav").to_string_lossy().into_owned());
        }
        if let Some(le) = req.le.as_mut() {
            le.exact = true;
            le.audio_context = {
                use le_audio::defs::{CONTEXT_CONVERSATIONAL, CONTEXT_GAME, CONTEXT_MEDIA, CONTEXT_UNSPECIFIED};
                match test.audio_context {
                    ipc::CodecAudioContext::Auto => None,
                    ipc::CodecAudioContext::Unspecified => Some(CONTEXT_UNSPECIFIED),
                    ipc::CodecAudioContext::Conversational => Some(CONTEXT_CONVERSATIONAL),
                    ipc::CodecAudioContext::Media => Some(CONTEXT_MEDIA),
                    ipc::CodecAudioContext::Game => Some(CONTEXT_GAME),
                }
            };
        }
        // Optionally drop the device's classic A2DP link first, so a dual-mode
        // headset streams only the LE Audio test (its on-device codec readout
        // then reflects LC3, not a parallel aptX link) — and some headphones
        // answer LE connects only once the classic link is down.
        if test.suppress_classic
            && let Some(addr) = bt_api::parse_addr(device)
            && let Some(h) = self.service.host()
        {
            h.release_classic_link(addr);
        }
        tracing::info!("codec tester: force custom {test:?}");
        self.begin_stream(req, profile_name);
        Ok(())
    }

    /// Codec tester: record the user's own verdict (works / doesn't work) for
    /// one target. Unlike the L2/L3 ladder this *sets* the cell (the user's
    /// judgement overrides), in the device's most recent scan — the one they
    /// are working with.
    fn codec_test_mark(
        &self,
        device: &str,
        target: &ipc::CodecTestTarget,
        verdict: ipc::CodecVerdict,
        played: Option<&str>,
        mic_verdict: Option<ipc::CodecVerdict>,
    ) -> ipc::DeviceScans {
        use kikulink_core::codec_test as ct;
        let dir = self.config_dir();
        let mut store = ct::load(&dir);
        let key = ct::identity_key(device);
        if let Some(entry) = store.devices.get_mut(&key)
            && let Some(scan) = entry.scans.iter_mut().max_by_key(|s| s.timestamp_ms)
        {
            // A manual "not tested" resolves to Advertised (Declared) on an LC3
            // preset the device advertised as a sink (mic/game off), so an
            // advertised cell never shows as a plain untested one; a classic
            // cell stays Untested (no declared-classic list is tracked).
            // Everything else is set directly (manual marks are not monotonic).
            let resolved = if verdict == ipc::CodecVerdict::Untested {
                let advertised = match target {
                    ipc::CodecTestTarget::Lc3 { preset, mic, game, .. } => {
                        !*mic && !*game && scan.declared_sink_presets.iter().any(|p| p == preset)
                    }
                    ipc::CodecTestTarget::Classic { .. } | ipc::CodecTestTarget::Voice { .. } => false,
                };
                if advertised { ipc::CodecVerdict::Declared } else { verdict }
            } else {
                verdict
            };
            match target {
                ipc::CodecTestTarget::Classic { codec } => ct::classic_cell(scan, codec).verdict = resolved,
                ipc::CodecTestTarget::Voice { codec } => ct::voice_cell(scan, codec).verdict = resolved,
                ipc::CodecTestTarget::Lc3 { preset, mic, game, mic_preset, .. } => {
                    let cell = ct::lc3_cell(scan, preset, *mic, *game, mic_preset.as_deref());
                    cell.verdict = resolved;
                    // The codec that ran in place of the forced one: kept only on
                    // a Failed verdict (a wrong-codec outcome), cleared otherwise
                    // so a later result does not keep a stale "played".
                    cell.played = (resolved == ipc::CodecVerdict::Failed).then(|| played.map(str::to_owned)).flatten();
                    // A duplex leaf's two directions. An explicit `mic_verdict`
                    // sets the microphone apart from the sink (sink up, mic down:
                    // `verdict` is the working sink, `mic_verdict` the failed mic),
                    // for any duplex cell (game or conversational). Without it, the
                    // mark covers both directions: an unstable or failed duplex is
                    // unstable/failed for the microphone too (the force path's own
                    // Unstable/Failed override reaches the source this way), and
                    // "Not tested" (Untested) clears the mic back to never-evaluated
                    // (None).
                    if let Some(mv) = mic_verdict {
                        if *mic {
                            cell.mic_verdict = Some(mv);
                        }
                    } else if *mic && *game {
                        cell.mic_verdict = (resolved != ipc::CodecVerdict::Untested).then_some(resolved);
                    }
                }
            }
        }
        let out = store.devices.get(&key).cloned().unwrap_or_default();
        if let Err(e) = ct::save(&dir, &store) {
            tracing::warn!("codec tester: cannot save the store: {e}");
        }
        out
    }

    /// Codec tester: reset a device's recorded verdicts before a fresh run, so
    /// the next run measures from scratch (a plain run only raises). Drops every
    /// LC3 cell to Declared (advertised sink presets) or Untested, and every
    /// classic cell to Declared.
    fn codec_test_reset(&self, device: &str, targets: Option<&[ipc::CodecTestTarget]>) -> ipc::DeviceScans {
        use kikulink_core::codec_test as ct;
        let dir = self.config_dir();
        let mut store = ct::load(&dir);
        let key = ct::identity_key(device);
        if let Some(entry) = store.devices.get_mut(&key) {
            match targets {
                Some(targets) => ct::reset_targets(entry, targets),
                None => ct::reset_device(entry),
            }
        }
        let out = store.devices.get(&key).cloned().unwrap_or_default();
        if let Err(e) = ct::save(&dir, &store) {
            tracing::warn!("codec tester: cannot save the store: {e}");
        }
        out
    }

    fn codec_test_heard(
        &self,
        device: &str,
        codec: Option<&str>,
        preset: &str,
        mic: bool,
        game: bool,
    ) -> ipc::DeviceScans {
        use kikulink_core::codec_test as ct;
        let dir = self.config_dir();
        let mut store = ct::load(&dir);
        let key = ct::identity_key(device);
        if let Some(entry) = store.devices.get_mut(&key) {
            for scan in &mut entry.scans {
                match codec {
                    Some(codec) => {
                        if let Some(c) = scan.classic.iter_mut().find(|c| c.codec == codec) {
                            ct::raise(&mut c.verdict, ipc::CodecVerdict::Heard);
                        }
                    }
                    None => {
                        if let Some(c) =
                            scan.lc3.iter_mut().find(|c| c.preset == preset && c.mic == mic && c.game == game)
                        {
                            ct::raise(&mut c.verdict, ipc::CodecVerdict::Heard);
                        }
                    }
                }
            }
        }
        let out = store.devices.get(&key).cloned().unwrap_or_default();
        if let Err(e) = ct::save(&dir, &store) {
            tracing::warn!("codec tester: cannot save the store: {e}");
        }
        out
    }

    /// Codec tester, L3: play (on) or stop (off) a short test signal to the
    /// streaming headphones so the user can judge the sound, never above half
    /// volume (the audio-test rule). Reuses the test-tone playback of the
    /// Measure tool (source swap and restore); when turning it on it first
    /// caps the headphone volume at half.
    fn codec_test_signal(&self, on: bool) -> Result<bool, ErrorInfo> {
        if on {
            // Half of the 0..=127 AVRCP range.
            const HALF: u8 = 63;
            let too_loud = self.with_snapshot(|s| s.stream.volume).is_none_or(|v| v > HALF);
            if too_loud {
                self.request_volume(HALF);
            }
        }
        // The codec tester's tone steps in frequency and pans at random, so a
        // forced codec can be judged by ear; set before the source is opened.
        audio_capture::set_test_tone_explore(on);
        self.measure_play(on)
    }

    /// Asks GitHub for a newer release (blocking) and publishes the result;
    /// Err (update.failed) when it could not ask, and the state says so too
    pub fn check_update(&self) -> Result<UpdateState, ErrorInfo> {
        use kikulink_core::update;
        let (_, s) = self.snapshot();
        self.publish(Event::Update(UpdateState { checking: true, ..s.update.clone() }));
        let channel = self.service.settings().update_channel();
        let current_version = update::current_version().to_string();
        match update::check(update::current_version(), channel) {
            Ok(r) => {
                let available = r.map(|r| {
                    let manifest_url = update::manifest_url(&r.tag);
                    let url = if r.url.ends_with(".json") {
                        ipc::portal_download_url(Some(&r.version), Some(r.prerelease))
                    } else {
                        r.url
                    };
                    ipc::UpdateInfo {
                        manifest_url,
                        version: r.version,
                        url,
                        prerelease: r.prerelease,
                        notes: r.notes,
                        has_build: r.has_build,
                    }
                });
                let u = UpdateState { checking: false, available, current_version, error: None };
                self.publish(Event::Update(u.clone()));
                Ok(u)
            }
            Err(e) => {
                tracing::warn!("update check failed: {e}");
                let error = Msg::new("update.error");
                self.publish(Event::Update(UpdateState {
                    checking: false,
                    available: s.update.available.clone(),
                    current_version,
                    error: Some(error.clone()),
                }));
                Err(ErrorInfo { code: "update.failed".into(), message: error })
            }
        }
    }

    /// The automatic check: at most once a day (recorded before asking, as v1)
    pub fn check_update_if_due(self: &Arc<Self>) {
        use kikulink_core::update;
        let tx = self.service.settings_tx();
        let mut s = self.service.settings();
        let today = update::today();
        if !update::automatic_check_due(&s, &today) {
            return;
        }
        s.last_update_check = today;
        let _ = s.save(&self.config_dir());
        self.service.set_settings(s);
        drop(tx);
        let me = self.clone();
        std::thread::spawn(move || {
            // A failure is in the update state
            if let Ok(u) = me.check_update() {
                // Elsewhere KikuLink cannot install it: a reminder every
                // day would be nothing the user can act on in the app
                me.announce_update(&u, cfg!(windows));
            }
        });
    }

    pub fn link_subscribed(&self) -> bool {
        self.link_subscribers.load(Ordering::Acquire) > 0
    }
}

/// A capture's file as the UI shows it: its path, or in service mode its
/// name only (the folder is protected; the capture reaches the user in a
/// diagnostic bundle, crate::handover)
fn capture_shown(path: &Path) -> String {
    if paths::service_mode() {
        return path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    path.display().to_string()
}

/// yyyyMMdd_HHmmss of the local time, for file names (as v1)
fn local_stamp() -> String {
    let t = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!("{:04}{:02}{:02}_{:02}{:02}{:02}", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lost_headset_fires_the_fallback_output() {
        assert!(is_disconnect(&kikulink_core::Msg::new("status.device_off")));
        assert!(is_disconnect(&kikulink_core::Msg::new("error.connect_link_lost")));
        assert!(is_disconnect(&kikulink_core::Msg::new("error.reconnect_failed")));
        assert!(!is_disconnect(&kikulink_core::Msg::new("status.ready")));
        assert!(!is_disconnect(&kikulink_core::Msg::new("status.reconnecting")));
    }

    #[test]
    fn a_custom_qos_stays_in_what_lc3_and_the_iso_commands_take() {
        let ok = ipc::CustomLc3Qos {
            rate_hz: 48000,
            frame_us: 10000,
            octets: 120,
            rtn: 5,
            max_transport_latency_ms: 20,
            presentation_delay_us: 40000,
        };
        assert!(custom_qos_fits(&ok));
        for bad in [
            ipc::CustomLc3Qos { rate_hz: 44100, ..ok },
            ipc::CustomLc3Qos { frame_us: 0, ..ok },
            ipc::CustomLc3Qos { octets: 0, ..ok },
            ipc::CustomLc3Qos { rtn: 31, ..ok },
            ipc::CustomLc3Qos { max_transport_latency_ms: 4, ..ok },
            ipc::CustomLc3Qos { presentation_delay_us: 1 << 24, ..ok },
        ] {
            assert!(!custom_qos_fits(&bad), "{bad:?}");
        }
    }

    /// The output for calls (issue #1308): the window's switch is saved and
    /// shown again, off until then, also for a window that does not know it
    #[test]
    fn the_output_for_calls_follows_the_window() {
        crate::os::install();
        let base = CoreSettings::default();
        let mut ui = to_ipc_settings(&base);
        assert!(!ui.switch_calls_output);
        ui.switch_calls_output = true;
        let saved = merge_settings(&base, &ui);
        assert!(saved.switch_calls_output && to_ipc_settings(&saved).switch_calls_output);
        let mut older = serde_json::to_value(to_ipc_settings(&base)).unwrap();
        older.as_object_mut().unwrap().remove("switch_calls_output");
        assert!(!serde_json::from_value::<Settings>(older).unwrap().switch_calls_output);
    }

    #[cfg(windows)]
    #[test]
    fn protection_is_opt_in_scoped_to_streaming_and_respects_developer_priority() {
        crate::os::install();
        let defaults = CoreSettings::default();
        assert_eq!(playback_boost(&defaults, true), None);
        let mut ui = to_ipc_settings(&defaults);
        ui.audio_protection = true;
        let mut saved = merge_settings(&defaults, &ui);
        assert!(to_ipc_settings(&saved).audio_protection);
        assert_eq!(playback_boost(&saved, false), None);
        assert_eq!(playback_boost(&saved, true), Some(Boost::AboveNormal));
        saved.debug_mode = true;
        saved.dev_debug.process_priority = ipc::ProcessPriority::High;
        assert_eq!(playback_boost(&saved, true), Some(Boost::High));
        assert_eq!(playback_boost(&saved, false), Some(Boost::High));
    }

    #[test]
    fn process_priority_defaults_to_normal_and_round_trips() {
        use ipc::ProcessPriority::{High, Normal, Realtime};
        crate::os::install();
        let mut saved = CoreSettings::default();
        assert_eq!(to_ipc_settings(&saved).dev_debug.process_priority, Normal);
        for p in [High, Realtime, Normal] {
            let mut ui = to_ipc_settings(&saved);
            ui.dev_debug.process_priority = p;
            saved = merge_settings(&saved, &ui);
            assert_eq!(saved.dev_debug.process_priority, p);
            assert_eq!(to_ipc_settings(&saved).dev_debug.process_priority, p);
            // In force in developer mode only
            saved.debug_mode = false;
            assert_eq!(saved.process_priority(), Normal);
            saved.debug_mode = true;
            assert_eq!(saved.process_priority(), p);
        }
    }

    #[test]
    fn a_rear_at_another_sample_rate_is_left_to_the_broadcast() {
        // kikulink_core::broadcast_config takes the front's for one audio
        // stream, keeps it for 5.1 on two adapters
        let (front, rear, _) = broadcast_quality("hq", Some("mq"), None, "t").unwrap();
        assert_eq!(front, "48_4_2");
        assert!(rear.is_some_and(|r| !r.starts_with("48_")));
        let (_, rear, _) = broadcast_quality("hq", Some("48_2"), None, "t").unwrap();
        assert_eq!(rear, Some("48_2_2"));
    }

    #[test]
    fn a_receivers_volume_goes_between_percent_and_vcp_and_back() {
        assert_eq!(
            (volume_setting(0), volume_setting(50), volume_setting(100), volume_setting(200)),
            (0, 128, 255, 255)
        );
        for p in 0..=100 {
            assert_eq!(volume_percent(volume_setting(p)), p);
        }
    }

    #[test]
    fn shared_radio_peers_are_valid_addresses_once_each() {
        use kikulink_core::settings::{SHARED_RADIO_MAX_PEERS, SharedPeer};
        let peer = |a: &str| SharedRadioPeer { address: a.into(), name: " Xbox ".into() };
        let list =
            shared_radio_peers(&[peer(" ac:8e:bd:28:83:a3 "), peer("AC:8E:BD:28:83:A3"), peer("not an address")]);
        assert_eq!(list, vec![SharedPeer { address: "AC:8E:BD:28:83:A3".into(), name: "Xbox".into() }]);
        let many: Vec<SharedRadioPeer> = (0..10).map(|i| peer(&format!("00:00:00:00:00:{i:02X}"))).collect();
        assert_eq!(shared_radio_peers(&many).len(), SHARED_RADIO_MAX_PEERS);
    }

    #[test]
    fn measure_play_swaps_the_source_and_gives_it_back() {
        let tone = SourceRequest::TestTone;
        let system = SourceRequest::SystemLoopback;
        assert_eq!(measure_swap(true, None, None).unwrap_err().code, "measure.not_streaming");
        assert_eq!(measure_swap(true, Some(system.clone()), None).unwrap(), (Some(tone.clone()), Some(system.clone())));
        assert_eq!(measure_swap(true, Some(tone.clone()), Some(system.clone())).unwrap(), (None, Some(system.clone())));
        assert_eq!(
            measure_swap(false, Some(tone.clone()), Some(system.clone())).unwrap(),
            (Some(system.clone()), None)
        );
        // A stream started with the test tone keeps it
        assert_eq!(measure_swap(false, Some(tone.clone()), None).unwrap(), (None, None));
        assert_eq!(measure_swap(false, Some(system), None).unwrap(), (None, None));
    }

    #[test]
    fn an_assistants_log_line_has_no_address() {
        let receivers = ["AA:BB:CC:DD:EE:FF".to_string(), "11:22:33:44:55:66".to_string()];
        assert_eq!(
            assistant_log_line("Assistant 11:22:33:44:55:66: looking for it...", &receivers),
            "Assistant #2: looking for it..."
        );
        assert_eq!(
            assistant_log_line(
                "Receiver AA:BB:CC:DD:EE:FF 0x0021: source 1: Broadcast_ID 0x123456 at C1:22:33:44:55:66 (random)",
                &receivers
            ),
            "Receiver #1 0x0021: source 1: Broadcast_ID 0x123456 at (address) (random)"
        );
        // Not an address: BIS_Sync masks, a time, text past ASCII
        let plain = "Assistant #1: Add Source “Café” (BIS_Sync [00000003]) at 12:34:56";
        assert_eq!(assistant_log_line(plain, &receivers), plain);
    }

    fn custom(source: &str) -> CustomStream {
        CustomStream {
            device: "aa:bb:cc:dd:ee:ff".into(),
            codec: "ldac".into(),
            quality: "sq".into(),
            source: source.into(),
            ..CustomStream::default()
        }
    }

    fn rtl(id: &str, present: Option<bool>, invalid: Option<&str>) -> AdapterInfo {
        AdapterInfo {
            instance_id: id.into(),
            vid: 0x0BDA,
            pid: 0x8771,
            display_name: "RTL8761BU".into(),
            device_name: String::new(),
            vendor: "Realtek".into(),
            driver: DriverKind::Winusb,
            driver_service: "WinUSB".into(),
            realtek_chip: Some("RTL8761BU".into()),
            firmware_present: present,
            firmware_files: vec!["rtl8761bu_fw.bin".into(), "rtl8761bu_config.bin".into()],
            firmware_invalid: invalid.map(str::to_owned),
            firmware_download: true,
            firmware_from_driver: false,
            firmware_driver: false,
            vendor_note: None,
            restart_needed: false,
            le_audio: None,
            address: None,
            bt_version: None,
            windows_name: None,
            driver_firmware: None,
            windows_paired_hid: 0,
            windows_paired_audio: 0,
            problem_code: None,
            health: None,
            driver_packages: None,
            way: None,
            way_auto: None,
            direct_possible: false,
            firmware_source: None,
        }
    }

    #[test]
    fn a_broadcast_takes_each_quality() {
        let b = |quality: &str| BroadcastStream {
            name: "Speakers".into(),
            quality: quality.into(),
            source: "tone".into(),
            ..BroadcastStream::default()
        };
        let preset = |q| {
            broadcast_request(&b(q), 0).map(|r| r.le.and_then(|l| l.preset).unwrap_or_default()).map_err(|e| e.code)
        };
        for (quality, name) in [
            ("48_6", "48_6_2"),
            ("hq", "48_4_2"),
            ("", "48_4_2"),
            ("48_2", "48_2_2"),
            ("mq", "32_2_2"),
            ("sq", "24_2_2"),
            ("16_2", "16_2_2"),
        ] {
            assert_eq!(preset(quality).as_deref(), Ok(name), "{quality}");
            assert!(le_audio::broadcast::find_preset(name).is_some(), "{name}");
        }
        assert_eq!(preset("48_3"), Err("stream.bad_quality".to_string()));
    }

    #[test]
    fn a_broadcast_takes_a_latency() {
        let b = |latency: Option<&str>| BroadcastStream {
            name: "Speakers".into(),
            quality: "48_2".into(),
            latency: latency.map(Into::into),
            source: "tone".into(),
            ..BroadcastStream::default()
        };
        let latency = |l| {
            broadcast_request(&b(l), 0)
                .map(|r| r.le.and_then(|l| l.broadcast).map(|b| b.latency).unwrap_or_default())
                .map_err(|e| e.code)
        };
        assert_eq!(latency(None), Ok(le_audio::broadcast::BroadcastLatency::Normal));
        assert_eq!(latency(Some("low")), Ok(le_audio::broadcast::BroadcastLatency::Low));
        assert_eq!(latency(Some("lowest")), Ok(le_audio::broadcast::BroadcastLatency::Lowest));
        assert_eq!(latency(Some("fast")), Err("stream.bad_latency".to_string()));
    }

    #[test]
    fn auracast_set_quality_reads_the_quality_as_a_start_does() {
        let q = broadcast_quality("48_6", Some("48_2"), Some("low"), "auracast.set_quality").unwrap();
        assert_eq!(q, ("48_6_2", Some("48_2_2"), le_audio::broadcast::BroadcastLatency::Low));
        let q = broadcast_quality("hq", None, None, "auracast.set_quality").unwrap();
        assert_eq!(q, (kikulink_core::BROADCAST_PRESET_HQ, None, le_audio::broadcast::BroadcastLatency::Normal));
        let code = |q, r, l| broadcast_quality(q, r, l, "auracast.set_quality").map_err(|e| e.code).err();
        assert_eq!(code("best", None, None).as_deref(), Some("stream.bad_quality"));
        assert_eq!(code("hq", Some("best"), None).as_deref(), Some("stream.bad_quality"));
        assert_eq!(code("hq", None, Some("fast")).as_deref(), Some("stream.bad_latency"));
    }

    #[test]
    fn a_broadcast_is_mono_or_split_not_both() {
        let b = |mono, split| BroadcastStream {
            name: "Speakers".into(),
            quality: "hq".into(),
            mono,
            split,
            source: "tone".into(),
            ..BroadcastStream::default()
        };
        let e = broadcast_request(&b(Some(true), Some(true)), 0).expect_err("refused");
        assert_eq!(e.code, "stream.bad_channels");
        assert_eq!(e.message.key, "ipc.error.bad_request");
        assert_eq!(e.message.args, ["stream.start_broadcast", "mono and split cannot be used together"]);
        for (mono, split) in [(Some(true), Some(false)), (Some(false), Some(true)), (None, None), (Some(true), None)] {
            let req = broadcast_request(&b(mono, split), 0).expect("accepted");
            let le = req.le.and_then(|l| l.broadcast).expect("a broadcast");
            let layout = if split == Some(true) {
                le_audio::broadcast::BroadcastLayout::Split
            } else {
                le_audio::broadcast::BroadcastLayout::Stereo
            };
            assert_eq!((le.mono, le.layout), (mono.unwrap_or(false), layout));
        }
    }

    #[test]
    fn a_broadcast_takes_an_output_or_a_recording_device() {
        let b = |source: &str, id: Option<&str>, name: Option<&str>| BroadcastStream {
            name: "Speakers".into(),
            quality: "hq".into(),
            source: source.into(),
            source_id: id.map(Into::into),
            source_name: name.map(Into::into),
            ..BroadcastStream::default()
        };
        let source = |s, id, name| broadcast_request(&b(s, id, name), 0).map(|r| r.source);
        assert_eq!(source("tone", None, None).unwrap(), SourceRequest::TestTone);
        assert_eq!(source("loopback", None, None).unwrap(), SourceRequest::SystemLoopback);
        assert_eq!(source("", None, None).unwrap(), SourceRequest::SystemLoopback);
        assert_eq!(source("bluetooth", None, None).unwrap(), SourceRequest::Received);
        assert_eq!(source("pc_link", None, None).unwrap(), SourceRequest::PcLink);
        let output = SourceRequest::OutputDevice { id: "{spk}".into(), name: "Speakers".into(), auto_switch: false };
        assert_eq!(source("output", Some("{spk}"), Some("Speakers")).unwrap(), output);
        // An older client's virtual device: the same loopback, the default output left alone
        assert_eq!(source("Virtual", Some("{spk}"), Some("Speakers")).unwrap(), output);
        assert_eq!(
            source("input", Some("{mic}"), Some("Microphone")).unwrap(),
            SourceRequest::InputDevice { id: "{mic}".into(), name: "Microphone".into() }
        );
        // No name: its id stands in
        assert_eq!(
            source("input", Some("{mic}"), None).unwrap(),
            SourceRequest::InputDevice { id: "{mic}".into(), name: "{mic}".into() }
        );
        // Application capture as before: the broadcast refuses it
        assert_eq!(source("app", Some("x.exe"), None).unwrap(), SourceRequest::Application { exe: "x.exe".into() });
        for (kind, id) in [("input", None), ("output", Some(" ")), ("mic", Some("{mic}"))] {
            let e = source(kind, id, None).expect_err(kind);
            assert_eq!(e.code, "stream.bad_source", "{kind}");
        }
        assert!(broadcast_source("app", None, None, "auracast.set_source").unwrap().is_none());
    }

    #[test]
    fn a_new_profile_gets_the_two_channel_cable_for_its_microphone() {
        let dev = |id: &str, name: &str, virt: bool| audio_capture::DeviceInfo {
            id: id.into(),
            name: name.into(),
            short_name: None,
            adapter_name: None,
            is_default: false,
            is_virtual: virt,
            is_display: false,
            capture_name: None,
            capture_rate: None,
            capture_is_default: false,
        };
        let list = [
            dev("spk", "Speakers (Realtek(R) Audio)", false),
            dev("c16", "CABLE In 16ch (VB-Audio Virtual Cable)", true),
            dev("vm", "Voicemeeter Input (VB-Audio Voicemeeter VAIO)", true),
            dev("cable", "CABLE Input (VB-Audio Virtual Cable)", true),
        ];
        assert_eq!(default_cable(&list).map(|d| d.id.as_str()), Some("cable"));
        assert!(default_cable(&list[..3]).is_none());
        assert!(default_cable(&list[..1]).is_none());
    }

    #[test]
    fn a_chosen_realtek_chip_is_not_checked_on_other_vendors_adapters() {
        crate::os::install();
        // RTL8761BU chosen by hand, a Realtek and a MediaTek adapter (issue #86)
        let s = CoreSettings { bt_chip_pid: 0x8771, ..CoreSettings::default() };
        assert_eq!(adapter_chip(ChipVendor::Realtek, Some(0x8771), &s), (0x8771, ""));
        assert_eq!(adapter_chip(ChipVendor::MediaTek, None, &s), (0, ""));
        assert_eq!(adapter_chip(ChipVendor::Intel, None, &s), (0, ""));
        // A chip known only by its files, on an adapter not recognised as another vendor's
        let stem = CoreSettings { bt_chip_fw_stem: "rtl8723bu".into(), ..s.clone() };
        assert_eq!(adapter_chip(ChipVendor::Unknown, None, &stem).1, "rtl8723bu");
        assert_eq!(adapter_chip(ChipVendor::Qualcomm, None, &stem), (0, ""));
    }

    /// This PC's adapters as the Adapters screen lists them, with nothing
    /// remembered yet (a fresh config folder; read-only otherwise): cargo
    /// test -p kikulink-core-exe list_adapter_infos -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's USB devices and Bluetooth radios"]
    fn list_adapter_infos() {
        let dir = std::env::temp_dir().join(format!("kikulink-adapter-infos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (list, hung) = adapter_infos(&dir, &CoreSettings::default(), None);
        println!("hung adapter: {hung}");
        for a in list {
            println!(
                "{} {:04X}:{:04X} {:?} ({}) address {:?} version {:?} name {:?}",
                a.instance_id, a.vid, a.pid, a.driver, a.driver_service, a.address, a.bt_version, a.windows_name
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_read_of_the_driver_packages_lists_the_adapters_anew_when_it_tells_more() {
        let unknown =
            AdapterInfo { vendor: "Unknown".into(), display_name: "0x1234:0x0001".into(), ..rtl("a", None, None) };
        let named =
            AdapterInfo { vendor: "Realtek".into(), display_name: "Realtek RTL8852BU".into(), ..unknown.clone() };
        assert!(packages_changed_list(std::slice::from_ref(&unknown), std::slice::from_ref(&named)));
        // The driver facts once read
        let facts = AdapterInfo { driver_packages: Some(ipc::AdapterDriverPackages::default()), ..unknown.clone() };
        assert!(packages_changed_list(std::slice::from_ref(&unknown), std::slice::from_ref(&facts)));
        // Nothing new (an address read meanwhile is not the packages')
        let address = AdapterInfo { address: Some("00E04C000001".into()), ..unknown.clone() };
        assert!(!packages_changed_list(std::slice::from_ref(&unknown), std::slice::from_ref(&address)));
        assert!(packages_changed_list(&[], std::slice::from_ref(&unknown)));
    }

    /// The [Adapter] blocks and the [Environment] section of Copy
    /// Diagnostics for this PC's adapters, read-only: no adapter is opened,
    /// the settings folder is a new temporary one, masked as reports are.
    /// `cargo test -p kikulink-core-exe this_pcs_diagnostics -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore = "reads this PC's adapters, driver store and environment"]
    fn this_pcs_diagnostics() {
        let dir = std::env::temp_dir().join(format!("kikulink-diagnostics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let packages = bt_chips::driver_package::this_pc_within(std::time::Duration::from_secs(60));
        let (list, _) = adapter_infos(&dir, &CoreSettings::default(), None);
        let adapters = kikulink_core::adapter::adapters(false, true);
        let in_use = list.iter().find(|a| a.usable()).map(|a| a.instance_id.clone());
        let env = kikulink_core::environment::gather(&kikulink_core::environment::Context {
            in_use,
            filter: true,
            service: false,
        });
        let mut out = String::from("[Adapter]\n");
        for a in &adapters {
            let id = a.device.instance_id.as_str();
            let info = list.iter().find(|i| i.instance_id.eq_ignore_ascii_case(id));
            let radio = env.radios.usb.iter().find(|r| r.instance_id.eq_ignore_ascii_case(id));
            out.push_str(&format!(
                "  {}\n",
                kikulink_core::diag::adapter_block(a, packages.as_deref(), info, radio, None)
            ));
        }
        out.push_str(&env.section());
        let mut m = kikulink_core::diag::Masker::new();
        if let Some(n) = win_sys::computer::computer_name() {
            m.know_computer(&n);
        }
        println!("{}", m.mask(&out));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_a_repair_left_shows_until_the_adapter_runs() {
        use crate::driver::RepairMemo;
        use driver_info::node::DevNodeStatus;
        use kikulink_core::adapter_health::Facts;
        let runs = DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() };
        let pending = DevNodeStatus { need_restart: true, ..runs };
        let facts =
            |status| Facts { driver: Some(crate::system::driver::DriverKind::WinUsb), status, ..Facts::default() };
        let key = |h: &Option<ipc::AdapterHealth>| h.as_ref().map(|h| (h.message.key.clone(), h.fix));
        // Nothing left: the rules alone
        assert_eq!(with_memo(None, &facts(runs), true), (None, false));
        assert_eq!(
            key(&with_memo(None, &facts(pending), true).0),
            Some(("error.adapter_restart_pending".into(), Some(ipc::RepairAction::Restart)))
        );
        // The install never finished: a restart of Windows, even while
        // Windows' old driver still runs the adapter
        let (h, over) = with_memo(Some(RepairMemo::Reboot), &facts(runs), false);
        assert_eq!((key(&h), over), (Some(("error.adapter_reboot".into(), None)), false));
        let (h, over) = with_memo(Some(RepairMemo::Replug), &facts(pending), true);
        assert_eq!((key(&h), over), (Some(("error.adapter_replug".into(), None)), false));
        // ... until it runs on WinUSB
        assert_eq!(with_memo(Some(RepairMemo::Reboot), &facts(runs), true), (None, true));
        // A repair that did not help offers no repair again
        let failed = Facts { repair_failed: true, ..facts(pending) };
        let (h, over) = with_memo(Some(RepairMemo::Failed), &failed, true);
        assert_eq!((key(&h), over), (Some(("error.adapter_replug".into(), None)), false));
        // ... and is over once the adapter runs
        assert_eq!(with_memo(Some(RepairMemo::Failed), &facts(runs), true), (None, true));
    }

    #[test]
    fn firmware_fixed_and_invalid_files_are_noticed() {
        let missing = rtl("a", Some(false), None);
        let page = rtl("a", Some(false), Some("rtl8761bu_fw.bin"));
        let ok = rtl("a", Some(true), None);
        // Placed, or a web page replaced by the file: the stack restarts
        assert!(firmware_change(std::slice::from_ref(&missing), std::slice::from_ref(&ok)).fixed);
        assert!(firmware_change(std::slice::from_ref(&page), std::slice::from_ref(&ok)).fixed);
        // Present all along, another adapter, or a newly plugged one
        assert!(!firmware_change(std::slice::from_ref(&ok), std::slice::from_ref(&ok)).fixed);
        assert!(!firmware_change(&[rtl("b", Some(false), None)], std::slice::from_ref(&ok)).fixed);
        assert!(!firmware_change(&[], std::slice::from_ref(&ok)).fixed);
        // An invalid file is told once, not at every refresh
        let c = firmware_change(std::slice::from_ref(&missing), std::slice::from_ref(&page));
        assert_eq!(c.invalid, [("RTL8761BU".to_string(), "rtl8761bu_fw.bin".to_string())]);
        assert!(!c.fixed);
        assert!(firmware_change(std::slice::from_ref(&page), std::slice::from_ref(&page)).invalid.is_empty());
        assert_eq!(firmware_change(&[], std::slice::from_ref(&page)).invalid.len(), 1);
    }

    #[test]
    fn the_tray_tooltip_names_the_device_and_the_codec() {
        let ldac = tray_codec_line("LDAC", 990, 96000, 24, true);
        assert_eq!(ldac, "LDAC 990 kbps | 96 kHz | 24-bit | ABR");
        assert_eq!(tray_codec_line("SBC", 328, 44100, 16, false), "SBC 328 kbps | 44.1 kHz | 16-bit");
        assert_eq!(tray_codec_line("LC3", 320, 48000, 0, false), "LC3 320 kbps | 48 kHz");
        assert_eq!(
            tray_tooltip("KikuLink - Connected", Some("WH-1000XM4"), &[ldac.clone(), "Battery 80%".into()]),
            "KikuLink - Connected (WH-1000XM4)\nLDAC 990 kbps | 96 kHz | 24-bit | ABR\nBattery 80%"
        );
        assert_eq!(
            tray_tooltip("KikuLink - Connected", None, &[ldac]),
            "KikuLink - Connected\nLDAC 990 kbps | 96 kHz | 24-bit | ABR"
        );
        assert_eq!(tray_tooltip("KikuLink - Connected", Some(""), &[]), "KikuLink - Connected");
        assert_eq!(
            tray_tooltip("KikuLink - Connected", Some("AA:BB:CC:DD:EE:FF"), &[]),
            "KikuLink - Connected (AA:BB:CC:DD:EE:FF)"
        );
        // AAC's variable bit rate, as the UI calls it
        assert_eq!(tray_codec_line("AAC", 320, 48000, 16, true), "AAC 320 kbps | 48 kHz | 16-bit | VBR");
    }

    /// A stream as the core reports it once the codec is set up
    fn streaming_with(codec: &str, kbps: u32, rate: u32, bits: u32, abr: bool, battery: Option<u8>) -> StreamStatus {
        StreamStatus {
            state: StreamState::Streaming,
            message: Msg::new("status.connected"),
            info: Some(ipc::StreamInfo {
                codec: codec.into(),
                bitrate_kbps: kbps,
                sample_rate: rate,
                channels: 2,
                bits,
                source_sample_rate: rate,
                source_channels: 2,
                source_bits: 32,
                requested_codec: None,
                requested_in_use: false,
                abr,
                bitrate_capped: false,
                hi_res_set: false,
                low_latency: false,
                source: None,
                le: None,
                details: None,
            }),
            battery,
            ..StreamStatus::default()
        }
    }

    #[test]
    fn the_connected_balloon_shows_the_device_codec_and_battery() {
        let ldac = streaming_with("LDAC", 990, 96000, 24, true, Some(80));
        let b = connected_balloon("en", Some("WH-1000XM4"), &ldac).unwrap();
        assert_eq!(b.title, "WH-1000XM4 connected");
        assert_eq!(b.text, "Battery 80%\nLDAC\n990 kbps | 96 kHz | 24-bit | ABR");
        assert_eq!(b.url, None);

        // Battery not known yet; an address when the device has no name
        let aptx = streaming_with("aptX Adaptive", 420, 48000, 24, true, None);
        let b = connected_balloon("en", Some("C0:11:22:33:44:55"), &aptx).unwrap();
        assert_eq!(b.title, "C0:11:22:33:44:55 connected");
        assert_eq!(b.text, "aptX Adaptive\n420 kbps | 48 kHz | 24-bit | ABR");

        // Another codec than the one asked for: the reason, as the UI's note
        let mut aac = streaming_with("AAC", 320, 44100, 16, true, Some(55));
        aac.info.as_mut().unwrap().requested_codec = Some("LDAC".into());
        let b = connected_balloon("en", None, &aac).unwrap();
        assert_eq!(b.title, "Connected");
        assert_eq!(b.text, "Battery 55%\nAAC\n320 kbps | 44.1 kHz | 16-bit | VBR\n(LDAC is unsupported)");
        aac.info.as_mut().unwrap().requested_in_use = true;
        assert!(connected_balloon("en", None, &aac).unwrap().text.contains("(LDAC is in use)"));

        // Translated; nothing before the codec is set up
        let b = connected_balloon("ja", Some("WH-1000XM4"), &ldac).unwrap();
        assert_eq!(b.text, "バッテリー 80%\nLDAC\n990 kbps | 96 kHz | 24-bit | ABR");
        assert!(connected_balloon("en", Some("WH"), &StreamStatus::default()).is_none());
    }

    #[test]
    fn the_update_balloon_says_how_to_get_it() {
        let mut u = ipc::UpdateInfo {
            version: "3.3.0".into(),
            url: "https://example.com/v3.3.0".into(),
            prerelease: false,
            manifest_url: String::new(),
            notes: String::new(),
            has_build: true,
        };
        let b = update_balloon("en", &u, "3.2.0");
        assert_eq!(b.title, "Update Available");
        assert_eq!(b.text, "KikuLink 3.3.0 is available. Click here to open the download page.");
        assert_eq!(b.url.as_deref(), Some("https://example.com/v3.3.0"));
        u.has_build = false;
        let b = update_balloon("en", &u, "3.2.0");
        assert_eq!(
            b.text,
            "Version 3.3.0 is available (current: 3.2.0).\nTo update, build the new version from source."
        );
        assert_eq!(b.url.as_deref(), Some("https://example.com/v3.3.0"));
        let b = update_balloon("ja", &u, "3.2.0");
        assert!(b.text.ends_with("\n更新するには、新しいバージョンをソースからビルドしてください。"), "{}", b.text);
    }

    #[test]
    fn a_release_is_told_of_once_or_until_the_user_answers() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-update-told-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let start = || {
            let (tx, _rx) = std::sync::mpsc::channel();
            let options = kikulink_core::ServiceOptions {
                config_dir: dir.clone(),
                hci_tcp: None,
                capture: bt_hci::capture::HciCapture::new(),
                afh: None,
                usb: Default::default(),
            };
            let service = Arc::new(Service::new(options, tx));
            service.set_settings(CoreSettings::load(&dir));
            let (told, shown) = std::sync::mpsc::channel();
            let balloon = move |b: BalloonRequest| told.send(b.url.unwrap()).unwrap();
            (CoreState::new(service, Box::new(|_| {}), Box::new(|| {}), Box::new(balloon)), shown)
        };
        let found = |version: &str| UpdateState {
            available: Some(ipc::UpdateInfo {
                version: version.into(),
                url: version.into(),
                prerelease: false,
                manifest_url: String::new(),
                notes: String::new(),
                has_build: false,
            }),
            ..UpdateState::default()
        };
        let (state, shown) = start();
        state.announce_update(&UpdateState::default(), false);
        for version in ["3.3.0", "3.3.0"] {
            state.announce_update(&found(version), false);
        }
        assert_eq!(shown.try_iter().collect::<Vec<_>>(), ["3.3.0"]);
        // Kept over a start; the next release is told of
        let (state, shown) = start();
        for version in ["3.3.0", "3.4.0", "3.4.0"] {
            state.announce_update(&found(version), false);
        }
        assert_eq!(shown.try_iter().collect::<Vec<_>>(), ["3.4.0"]);
        // Windows: at every daily check, until the user answers the window
        for _ in 0..2 {
            state.announce_update(&found("3.5.0"), true);
        }
        assert_eq!(shown.try_iter().count(), 2);
        state.update_told("3.5.0");
        state.announce_update(&found("3.5.0"), true);
        let (state, shown) = start();
        for version in ["3.5.0", "3.6.0"] {
            state.announce_update(&found(version), true);
        }
        assert_eq!(shown.try_iter().collect::<Vec<_>>(), ["3.6.0"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_connection_is_announced_once_with_its_negotiated_codec() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-announce-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let shown = Arc::new(Mutex::new(Vec::<BalloonRequest>::new()));
        let sink = shown.clone();
        let state = CoreState::new(
            Arc::new(Service::new(options, tx)),
            Box::new(|_| {}),
            Box::new(|| {}),
            Box::new(move |b| sink.lock().unwrap().push(b)),
        );
        let event = |st| state.on_service_event(ServiceEvent::State(st, kikulink_core::Msg::new("status.ready")));
        let info = |kbps| {
            state.on_service_event(ServiceEvent::StreamInfo(kikulink_core::StreamInfo {
                codec: "LDAC".into(),
                bitrate_kbps: kbps,
                sample_rate: 96000,
                channels: 2,
                bits: 24,
                source_sample_rate: 96000,
                source_channels: 2,
                source_bits: 32,
                requested_codec: None,
                requested_in_use: false,
                abr: false,
                bitrate_capped: false,
                hi_res_set: false,
                low_latency: false,
                source: kikulink_core::SourceRequest::TestTone.info(),
                details: None,
            }))
        };
        let texts = || shown.lock().unwrap().iter().map(|b| b.text.clone()).collect::<Vec<_>>();
        // A first connection: Streaming, the negotiated codec, then a moment
        // for the battery
        event(CoreStreamState::Connecting);
        event(CoreStreamState::Streaming);
        assert!(texts().is_empty());
        info(660);
        assert!(texts().is_empty());
        state.on_service_event(ServiceEvent::Battery(80));
        assert_eq!(texts().len(), 1);
        assert!(texts()[0].ends_with(" 80%\nLDAC\n660 kbps | 96 kHz | 24-bit"));
        // A lost link reconnecting (its info again, then Streaming): quiet
        event(CoreStreamState::Reconnecting);
        info(660);
        event(CoreStreamState::Streaming);
        assert_eq!(texts().len(), 1);
        // The headphones off and back on: a connection again
        event(CoreStreamState::Idle);
        event(CoreStreamState::Connecting);
        info(990);
        assert_eq!(texts().len(), 1);
        event(CoreStreamState::Streaming);
        assert_eq!(texts().len(), 1);
        // The battery refused: nothing to wait for
        state.on_service_event(ServiceEvent::BatteryRefused);
        assert_eq!(texts().len(), 2);
        assert_eq!(texts()[1], "LDAC\n990 kbps | 96 kHz | 24-bit");
        // Started again for a codec chosen (restart_profile): quiet, and
        // the next connection is announced again (issue #86)
        state.quiet_connect.store(true, Ordering::Release);
        event(CoreStreamState::Idle);
        event(CoreStreamState::Connecting);
        info(660);
        event(CoreStreamState::Streaming);
        assert_eq!(texts().len(), 2);
        event(CoreStreamState::Idle);
        event(CoreStreamState::Connecting);
        event(CoreStreamState::Streaming);
        info(660);
        assert_eq!(texts().len(), 2);
        // No report: without the battery once the wait is over
        *state.battery_deadline.lock().unwrap() = Some(Instant::now());
        state.announce_connected();
        assert_eq!(texts().len(), 3);
        assert_eq!(texts()[2], "LDAC\n660 kbps | 96 kHz | 24-bit");
        // The setting off: nothing
        let mut s = state.service.settings();
        s.notify_connected = false;
        state.service.set_settings(s);
        event(CoreStreamState::Idle);
        event(CoreStreamState::Connecting);
        event(CoreStreamState::Streaming);
        info(990);
        assert_eq!(texts().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tray_menu_names_devices_not_profiles() {
        let saved = |name: &str, le_audio| Device {
            address: "aa:bb:cc:dd:ee:ff".into(),
            name: name.into(),
            saved: true,
            audio: true,
            rssi: None,
            codecs: Vec::new(),
            sbc: None,
            codec_caps: Vec::new(),
            le_presets: Vec::new(),
            le_mic_presets: Vec::new(),
            codecs_on_request: Vec::new(),
            codecs_assumed: Vec::new(),
            le_audio,
            le_audio_set: false,
            hid_le: None,
            hearing_aid: false,
            set_addresses: Vec::new(),
        };
        let core = CoreProfile {
            name: "EarFun Air Pro 4+ | aptX Adaptive".into(),
            device_address: "AA:BB:CC:DD:EE:FF".into(),
            device_name: "EarFun".into(),
            ..CoreProfile::default()
        };
        let p = to_ipc_profile(&core, 679);
        // The saved device's name (renamed since), else the profile's, else the address
        assert_eq!(
            device_name(&[saved("Air Pro 4+", true), saved("Air Pro 4+ (renamed)", false)], &p),
            "Air Pro 4+ (renamed)"
        );
        assert_eq!(device_name(&[], &p), "EarFun");
        let unnamed = to_ipc_profile(&CoreProfile { device_name: String::new(), ..core }, 679);
        assert_eq!(device_name(&[], &unnamed), "AA:BB:CC:DD:EE:FF");
        assert_eq!(tray_label("Air Pro 4+", true, "LE Audio"), "Air Pro 4+ (LE Audio)");
        assert_eq!(tray_label("Air Pro 4+", false, "LE Audio"), "Air Pro 4+");
        // One per device (issue #86)
        let p = |name: &str, addr: &str, le_audio| Profile {
            name: name.into(),
            device_address: addr.into(),
            le_audio,
            ..to_ipc_profile(&CoreProfile::default(), 0)
        };
        let list = [p("Buds", "AA:01", false), p("Buds LE Audio", "aa:01", true), p("XM4", "AA:02", false)];
        let names = |le| tray_profiles(&list, le).iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(true), ["Buds LE Audio", "XM4"]);
        assert_eq!(names(false), ["Buds", "XM4"]);
        // By their devices' names when the devices go by name
        let list = [p("b", "AA:03", false), p("a", "AA:02", false), p("c", "AA:01", false)];
        let named = |addr: &str, name: &str| Device { address: addr.into(), ..saved(name, false) };
        let devices = [named("AA:03", "zebra"), named("AA:02", "Buds"), named("AA:01", "avantree")];
        let mut shown = tray_profiles(&list, false);
        tray_by_name(&mut shown, &devices);
        assert_eq!(shown.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
    }

    #[test]
    fn saving_the_profile_in_use_restarts_it() {
        let status = |state, profile: Option<&str>| StreamStatus {
            state,
            profile: profile.map(str::to_owned),
            ..StreamStatus::default()
        };
        for state in [StreamState::Connecting, StreamState::Streaming, StreamState::Reconnecting] {
            assert!(restart_after_save(&status(state, Some("WH LDAC")), "WH LDAC"));
            assert!(!restart_after_save(&status(state, Some("WH LDAC")), "Buds AAC"));
            // A custom stream (receiver test, test tone) has no profile
            assert!(!restart_after_save(&status(state, None), "WH LDAC"));
        }
        for state in [StreamState::Idle, StreamState::Error] {
            assert!(!restart_after_save(&status(state, Some("WH LDAC")), "WH LDAC"));
        }
    }

    #[test]
    fn headset_mode_switches_in_place_for_classic_and_restarts_le_audio() {
        let before = CoreProfile { name: "WH".into(), ..CoreProfile::default() };
        let on = CoreProfile {
            headset_mic: "on".into(),
            mic_device_id: "{cable}".into(),
            mic_device_name: "CABLE Input".into(),
            ..before.clone()
        };
        let stream = |state| StreamStatus { state, profile: Some("WH".into()), ..StreamStatus::default() };
        let streaming = stream(StreamState::Streaming);
        assert_eq!(headset_change(&streaming, Some(&before), &on), Some(HeadsetChange::InPlace));
        assert_eq!(headset_change(&streaming, Some(&on), &before), Some(HeadsetChange::InPlace));
        // Another output while on: the classic stream takes it in place too
        let other = CoreProfile { mic_device_id: "{cable 2}".into(), ..on.clone() };
        assert_eq!(headset_change(&streaming, Some(&on), &other), Some(HeadsetChange::InPlace));
        // Nothing the stream uses: an output chosen while headset mode is off
        let output_only = CoreProfile { headset_mic: "off".into(), ..on.clone() };
        assert_eq!(headset_change(&streaming, Some(&before), &output_only), Some(HeadsetChange::Unused));
        // Auto: on to auto and auto to off switch in place as well
        let auto = CoreProfile { headset_mic: "auto".into(), ..on.clone() };
        assert_eq!(headset_change(&streaming, Some(&on), &auto), Some(HeadsetChange::InPlace));
        assert_eq!(headset_change(&streaming, Some(&auto), &output_only), Some(HeadsetChange::InPlace));
        // LE Audio sets its streams up again, as does a classic one connecting
        let le = CoreProfile { le_audio: true, ..before.clone() };
        let le_on = CoreProfile { le_audio: true, ..on.clone() };
        assert_eq!(headset_change(&streaming, Some(&le), &le_on), Some(HeadsetChange::Restart));
        assert_eq!(headset_change(&stream(StreamState::Connecting), Some(&before), &on), Some(HeadsetChange::Restart));
        // Saved with something else, or nothing changed
        let codec = CoreProfile { codec: "aac".into(), ..on.clone() };
        assert_eq!(headset_change(&streaming, Some(&before), &codec), None);
        assert_eq!(headset_change(&streaming, Some(&before), &before), None);
        assert_eq!(headset_change(&streaming, None, &on), None);
    }

    #[test]
    fn le_audio_requests_carry_headset_mode() {
        let le_profile = CoreProfile {
            name: "Buds".into(),
            device_address: "00:A2:D0:00:00:12".into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        let mut req = le_profile.to_request(1000).unwrap();
        assert_eq!(req.headset_mic, HeadsetMic::Off);
        set_headset_mic(&mut req, HeadsetMic::On, "{cable}", vec!["obs64.exe".into()]);
        let le = req.le.as_ref().unwrap();
        assert_eq!((req.headset_mic, le.headset_mic), (HeadsetMic::On, HeadsetMic::On));
        assert_eq!(le.mic_output.as_deref(), Some("{cable}"));
        assert_eq!(req.mic_auto_ignore, ["obs64.exe"]);
        assert_eq!(le.mic_auto_ignore, ["obs64.exe"]);
        set_headset_mic(&mut req, HeadsetMic::Auto, "{cable}", Vec::new());
        let le = req.le.as_ref().unwrap();
        assert_eq!((req.headset_mic, le.headset_mic), (HeadsetMic::Auto, HeadsetMic::Auto));
        assert_eq!(le.mic_output.as_deref(), Some("{cable}"));
        assert!(req.mic_auto_ignore.is_empty() && le.mic_auto_ignore.is_empty());
        set_headset_mic(&mut req, HeadsetMic::Off, "{cable}", Vec::new());
        let le = req.le.as_ref().unwrap();
        assert_eq!((req.headset_mic, le.headset_mic), (HeadsetMic::Off, HeadsetMic::Off));
        assert!(le.mic_output.is_none());
        // Classic: the request only
        let mut classic = CoreProfile { le_audio: false, ..le_profile.clone() }.to_request(1000).unwrap();
        set_headset_mic(&mut classic, HeadsetMic::Auto, "{cable}", vec!["obs64.exe".into()]);
        assert!(classic.le.is_none() && classic.headset_mic == HeadsetMic::Auto);
        assert_eq!(classic.mic_output.as_deref(), Some("{cable}"));
        assert_eq!(classic.mic_auto_ignore, ["obs64.exe"]);
        // In force: an output chosen and not muted
        let auto = CoreProfile { headset_mic: "auto".into(), mic_device_id: "{cable}".into(), ..le_profile };
        assert_eq!(headset_mic_in_force(&auto, false), HeadsetMic::Auto);
        let muted = CoreProfile { mic_muted: true, ..auto.clone() };
        assert_eq!(headset_mic_in_force(&muted, true), HeadsetMic::Off);
        // On only in developer mode; Auto otherwise, saved as it was
        let on = CoreProfile { headset_mic: "on".into(), ..auto.clone() };
        assert_eq!(headset_mic_in_force(&on, true), HeadsetMic::On);
        assert_eq!(headset_mic_in_force(&on, false), HeadsetMic::Auto);
        assert_eq!(on.headset_mic, "on");
        assert_eq!(headset_mic_in_force(&CoreProfile { mic_muted: true, ..on }, false), HeadsetMic::Off);
        let no_output = CoreProfile { mic_device_id: String::new(), ..auto };
        assert_eq!(headset_mic_in_force(&no_output, true), HeadsetMic::Off);
    }

    #[test]
    fn mic_processing_round_trips_and_is_clamped() {
        let core =
            CoreProfile { name: "WH".into(), device_address: "00:11:22:33:44:55".into(), ..CoreProfile::default() };
        let mut p = to_ipc_profile(&core, 679);
        assert_eq!(p.mic_processing, ipc::MicProcessing::default());
        p.mic_processing =
            ipc::MicProcessing { enabled: true, gain_db: 40, suppression: 120, gate_db: -127, compressor: 200 };
        let merged = merge_profile(Some(&core), &p);
        assert_eq!(
            merged.mic_processing,
            ipc::MicProcessing { enabled: true, gain_db: 24, suppression: 100, gate_db: -80, compressor: 100 }
        );
        let unchanged = merge_profile(Some(&core), &to_ipc_profile(&core, 679));
        assert!(unchanged.only_mic_processing_differs(&merged));
        assert_eq!(to_ipc_profile(&merged, 679).mic_processing, merged.mic_processing);
        // An older UI without the field leaves it off
        let old: Profile = serde_json::from_value(serde_json::json!({
            "name": "x", "device_address": "", "device_name": "", "codec": "auto", "quality": "hq",
            "abr": false, "codec_fallback": true, "sample_rate": 0, "bit_depth": 0, "capture_mode": "loopback",
            "audio_device_id": "", "audio_device_name": "", "auto_switch_device": true, "app_exe": "",
            "app_name": "", "volume_sync": "auto", "volume_device_id": "", "volume_device_name": "",
            "max_media_payload": 679
        }))
        .unwrap();
        assert_eq!(old.mic_processing, ipc::MicProcessing::default());
        assert!(old.call_mic_processing.is_empty() && old.call_media_eq.is_empty());
    }

    #[test]
    fn a_devices_equalizers_switched_off_round_trip() {
        crate::os::install();
        let base = CoreSettings::default();
        let mut s = to_ipc_settings(&base);
        s.device_modes.insert("aa:bb:cc:dd:ee:ff".into(), ipc::DeviceModes { eq_off: true, ..Default::default() });
        let merged = merge_settings(&base, &s);
        assert!(merged.device_modes["AA:BB:CC:DD:EE:FF"].eq_off);
        assert!(to_ipc_settings(&merged).device_modes["AA:BB:CC:DD:EE:FF"].eq_off);
        s.device_modes
            .insert("aa:bb:cc:dd:ee:01".into(), ipc::DeviceModes { no_auto_connect: true, ..Default::default() });
        let by_hand = merge_settings(&merged, &s);
        assert!(!by_hand.auto_connects("AA:BB:CC:DD:EE:01") && by_hand.auto_connects("AA:BB:CC:DD:EE:FF"));
        assert!(to_ipc_settings(&by_hand).device_modes["AA:BB:CC:DD:EE:01"].no_auto_connect);
        // Written only when off
        let json = serde_json::to_value(kikulink_core::settings::DeviceModes::default()).unwrap();
        assert!(json.get("eq_off").is_none());
    }

    #[test]
    fn glass_opacity_round_trips_and_is_clamped() {
        let base = CoreSettings::default();
        let mut s = to_ipc_settings(&base);
        assert_eq!(s.glass_opacity, 100);

        s.glass_opacity = 55;
        let merged = merge_settings(&base, &s);
        assert_eq!(merged.glass_opacity, 55);
        assert_eq!(to_ipc_settings(&merged).glass_opacity, 55);

        // What stays readable wins over the transmitted value
        s.glass_opacity = 0;
        assert_eq!(merge_settings(&base, &s).glass_opacity, kikulink_core::settings::GLASS_OPACITY_MIN);
        s.glass_opacity = 200;
        assert_eq!(merge_settings(&base, &s).glass_opacity, 100);

        // An older window that does not send the field leaves it solid
        let mut old = serde_json::to_value(&s).unwrap();
        old.as_object_mut().unwrap().remove("glass_opacity");
        let old: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(old.glass_opacity, 100);
    }

    #[test]
    fn island_media_layout_round_trips_and_defaults_to_split() {
        let base = CoreSettings::default();
        assert_eq!(base.island_media_layout, "split");
        assert!(base.island_media_artwork_tint);
        assert!(!base.island_media_auto_expand);
        let mut s = to_ipc_settings(&base);
        assert_eq!(s.island_media_layout, "split");
        assert!(s.island_media_artwork_tint);
        assert!(!s.island_media_auto_expand);

        s.island_media_layout = "STAGE".into();
        s.island_media_artwork_tint = false;
        s.island_media_auto_expand = true;
        let merged = merge_settings(&base, &s);
        assert_eq!(merged.island_media_layout, "stage");
        assert!(!merged.island_media_artwork_tint);
        assert!(merged.island_media_auto_expand);
        let ipc_round = to_ipc_settings(&merged);
        assert_eq!(ipc_round.island_media_layout, "stage");
        assert!(!ipc_round.island_media_artwork_tint);
        assert!(ipc_round.island_media_auto_expand);

        let mut old = serde_json::to_value(&s).unwrap();
        let obj = old.as_object_mut().unwrap();
        obj.remove("island_media_layout");
        obj.remove("island_media_artwork_tint");
        obj.remove("island_media_auto_expand");
        let old: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(old.island_media_layout, "split");
        assert!(old.island_media_artwork_tint);
        assert!(!old.island_media_auto_expand);
    }

    #[test]
    fn island_peek_round_trips_and_defaults_on() {
        let base = CoreSettings::default();
        assert!(base.island_peek);
        let mut s = to_ipc_settings(&base);
        assert!(s.island_peek);

        s.island_peek = false;
        let merged = merge_settings(&base, &s);
        assert!(!merged.island_peek);
        assert!(!to_ipc_settings(&merged).island_peek);

        // An older core and an older window both default it on
        let mut old = serde_json::to_value(&s).unwrap();
        old.as_object_mut().unwrap().remove("island_peek");
        let old: Settings = serde_json::from_value(old).unwrap();
        assert!(old.island_peek);
        assert!(kikulink_core::settings::Settings::default().island_peek);
    }

    #[test]
    fn island_display_round_trips_and_defaults_to_primary() {
        let base = CoreSettings::default();
        assert_eq!(base.island_display, None);
        let mut s = to_ipc_settings(&base);
        assert_eq!(s.island_display, None);

        s.island_display = Some(r"\\.\DISPLAY2".into());
        let merged = merge_settings(&base, &s);
        assert_eq!(merged.island_display.as_deref(), Some(r"\\.\DISPLAY2"));
        assert_eq!(to_ipc_settings(&merged).island_display.as_deref(), Some(r"\\.\DISPLAY2"));

        // An older core and an older window both leave it on the primary
        let mut old = serde_json::to_value(&s).unwrap();
        old.as_object_mut().unwrap().remove("island_display");
        let old: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(old.island_display, None);
    }

    #[test]
    fn call_codecs_own_settings_round_trip_and_are_clamped() {
        let core =
            CoreProfile { name: "WH".into(), device_address: "00:11:22:33:44:55".into(), ..CoreProfile::default() };
        let mut p = to_ipc_profile(&core, 679);
        p.call_mic_processing.insert(
            "msbc".into(),
            ipc::MicProcessing { enabled: true, gain_db: 40, suppression: 50, gate_db: -60, compressor: 0 },
        );
        p.call_media_eq.insert("lc3".into(), ipc::MediaEq { enabled: true, bands: Vec::new() });
        let merged = merge_profile(Some(&core), &p);
        assert_eq!(merged.call_mic_processing["msbc"].gain_db, 24);
        assert!(merged.call_media_eq["lc3"].enabled);
        let back = to_ipc_profile(&merged, 679);
        assert_eq!(back.call_media_eq, p.call_media_eq);
        assert_eq!(back.call_mic_processing["msbc"], merged.call_mic_processing["msbc"]);
        // Taken in place by a running stream
        let unchanged = merge_profile(Some(&core), &to_ipc_profile(&core, 679));
        assert!(unchanged.only_live_processing_differs(&merged));
    }

    #[test]
    fn the_microphones_cable_is_the_default_input_while_connected() {
        let core = CoreProfile {
            name: "WH".into(),
            device_address: "00:11:22:33:44:55".into(),
            headset_mic: "auto".into(),
            mic_device_id: "{cable}".into(),
            ..CoreProfile::default()
        };
        // On by default, also for a profile saved before the setting
        assert!(core.mic_default_input);
        let p = to_ipc_profile(&core, 679);
        assert!(p.mic_default_input);
        let saved: Profile = serde_json::from_value(serde_json::json!({
            "name": "x", "device_address": "", "device_name": "", "codec": "auto", "quality": "hq",
            "abr": false, "codec_fallback": true, "sample_rate": 0, "bit_depth": 0, "capture_mode": "loopback",
            "audio_device_id": "", "audio_device_name": "", "auto_switch_device": true, "app_exe": "",
            "app_name": "", "volume_sync": "auto", "volume_device_id": "", "volume_device_name": "",
            "max_media_payload": 679
        }))
        .unwrap();
        assert!(saved.mic_default_input);
        let stream = |state| StreamStatus { state, profile: Some("WH".into()), ..StreamStatus::default() };
        let want = |state, p: &Profile| default_input_want(&stream(state), std::slice::from_ref(p), true);
        assert_eq!(want(StreamState::Streaming, &p), InputWant::Switch("{cable}".into()));
        // Muted from the card: still the device's microphone, kept
        let muted = Profile { mic_muted: true, ..p.clone() };
        assert_eq!(want(StreamState::Streaming, &muted), InputWant::Switch("{cable}".into()));
        assert_eq!(want(StreamState::Connecting, &p), InputWant::Keep);
        assert_eq!(want(StreamState::Reconnecting, &p), InputWant::Keep);
        assert_eq!(want(StreamState::Idle, &p), InputWant::Release);
        assert_eq!(want(StreamState::Error, &p), InputWant::Release);
        // Turned off, headset mode off, no output: not switched
        for off in [
            Profile { mic_default_input: false, ..p.clone() },
            Profile { headset_mic: "off".into(), ..p.clone() },
            Profile { mic_device_id: String::new(), ..p.clone() },
            Profile { name: "other".into(), ..p.clone() },
        ] {
            assert_eq!(want(StreamState::Streaming, &off), InputWant::Release);
        }
        // Promoted: mic_default_input respects the stored choice outside developer mode too
        let off = Profile { mic_default_input: false, ..p.clone() };
        let streaming = stream(StreamState::Streaming);
        assert_eq!(default_input_want(&streaming, std::slice::from_ref(&off), false), InputWant::Release);
        // Turning it alone keeps the stream going
        let off = CoreProfile { mic_default_input: false, ..core.clone() };
        assert!(core.only_default_input_differs(&off));
        assert!(!core.only_default_input_differs(&core));
        assert!(!merge_profile(Some(&core), &to_ipc_profile(&off, 679)).mic_default_input);
        // Written only when off
        assert!(serde_json::to_value(&core).unwrap().get("mic_default_input").is_none());
        assert_eq!(serde_json::to_value(&off).unwrap()["mic_default_input"], false);
    }

    #[test]
    fn the_microphone_codec_chosen_reaches_the_request_with_auto_select_off() {
        let classic = CoreProfile {
            name: "WH".into(),
            device_address: "00:A2:D0:00:00:12".into(),
            headset_mic: "on".into(),
            mic_device_id: "{cable}".into(),
            voice_codec: "cvsd".into(),
            ..CoreProfile::default()
        };
        let mut req = classic.to_request(1000).unwrap();
        set_mic_codec(&mut req, &classic, false);
        assert_eq!(req.voice_codec, Some(kikulink_core::VoiceCodec::Cvsd));
        set_mic_codec(&mut req, &classic, true);
        assert_eq!(req.voice_codec, None);
        assert!(mic_choice_matters(&classic));
        assert!(!mic_choice_matters(&CoreProfile { voice_codec: String::new(), ..classic.clone() }));
        assert!(!mic_choice_matters(&CoreProfile { headset_mic: "off".into(), ..classic.clone() }));
        // LE Audio: a rate an older version saved is not asked for, and
        // goes with the next save
        let le = CoreProfile { le_audio: true, mic_rate: 16000, ..classic };
        let mut req = le.to_request(1000).unwrap();
        set_mic_codec(&mut req, &le, false);
        assert_eq!((req.voice_codec, req.le.as_ref().unwrap().mic_rate), (None, None));
        assert!(!mic_choice_matters(&le));
        assert_eq!(merge_profile(Some(&le), &to_ipc_profile(&le, 1000)).mic_rate, 0);
        // The UI's value as saved: a call codec not known is none chosen
        let saved = merge_profile(None, &Profile { voice_codec: "lc3".into(), ..to_ipc_profile(&le, 1000) });
        assert_eq!(saved.voice_codec, "");
    }

    #[test]
    fn le_audio_switched_connects_the_same_device_over_the_other_stack() {
        let mk = |name: &str, addr: &str, le: bool| CoreProfile {
            name: name.into(),
            device_address: addr.into(),
            le_audio: le,
            ..CoreProfile::default()
        };
        let list = vec![
            mk("Buds", "AA:BB:CC:DD:EE:01", false),
            mk("Buds LE Audio", "aa:bb:cc:dd:ee:01", true),
            mk("Other", "AA:BB:CC:DD:EE:02", false),
        ];
        assert_eq!(le_switched_profile(&list, &list[0], true), "Buds LE Audio");
        assert_eq!(le_switched_profile(&list, &list[1], false), "Buds");
        // Nothing to switch to: the same one
        assert_eq!(le_switched_profile(&list, &list[2], true), "Other");
        assert_eq!(le_switched_profile(&list, &list[0], false), "Buds");
        // The LE Audio side's profile made from the classic one
        let other = CoreProfile { device_name: "Other".into(), ..list[2].clone() };
        let made = le_side_profile(&list, &other);
        assert_eq!((made.name.as_str(), made.le_audio), ("Other LE Audio", true));
        assert_eq!(made.device_address, "AA:BB:CC:DD:EE:02");
    }

    #[test]
    fn the_tray_names_the_voice_codec() {
        assert_eq!(voice_line("en", "msbc"), "Voice: mSBC");
        assert_eq!(voice_line("en", "cvsd"), "Voice: CVSD");
        assert_eq!(voice_line("en", "lc3_swb"), "Voice: LC3");
        assert_eq!(voice_line("en", "lc3"), "Voice: LC3");
    }

    #[test]
    fn a_codec_stop_is_named_in_a_few_words() {
        let stop = |codec: &str, kind| ipc::CodecStop { codec: codec.into(), kind };
        assert_eq!(codec_stop_text("en", &stop("ldac", ipc::CodecStopKind::Unsupported)), "LDAC is unsupported");
        assert_eq!(
            codec_stop_text("en", &stop("sbcxq", ipc::CodecStopKind::SettingsUnsupported)),
            "Unsupported SBC XQ settings"
        );
        assert_eq!(codec_stop_text("en", &stop("aptxhd", ipc::CodecStopKind::InUse)), "aptX HD is in use");
        assert_eq!(codec_stop_text("en", &stop("opus05", ipc::CodecStopKind::Refused)), "Opus (PipeWire) was refused");
        assert_eq!(codec_stop_text("ja", &stop("ldac", ipc::CodecStopKind::Unsupported)), "LDAC 非対応");
        // Every language has all four
        for lang in ["ja", "de", "fr", "es", "ko", "zh-CN", "zh-TW", "uk", "ru", "tr", "pt-BR"] {
            for key in [
                "status.codec_stop_unsupported",
                "status.codec_stop_settings_unsupported",
                "status.codec_stop_in_use",
                "status.codec_stop_refused",
            ] {
                let text = kikulink_core::messages::translate(lang, key, "");
                assert!(
                    text.contains("%s") && text != kikulink_core::messages::translate("en", key, ""),
                    "{lang} {key}"
                );
            }
        }
    }

    #[test]
    fn the_codec_that_stopped_the_stream_reaches_its_status() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-codec-stop-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let tooltip = Arc::new(Mutex::new(String::new()));
        let shown = tooltip.clone();
        let state = CoreState::new(
            Arc::new(Service::new(options, tx)),
            Box::new(move |v: TrayView| *shown.lock().unwrap() = v.tooltip),
            Box::new(|| {}),
            Box::new(|_| {}),
        );
        let refused = kikulink_core::Msg::codec_stop(
            "error.codec_unsupported_refused",
            codec::CodecKind::Ldac,
            CodecStopKind::Unsupported,
        );
        *state.starting_profile.lock().unwrap() = Some("EarFun | LDAC".into());
        state.on_service_event(ServiceEvent::State(
            CoreStreamState::Connecting,
            kikulink_core::Msg::new("status.ready"),
        ));
        state.on_service_event(ServiceEvent::State(CoreStreamState::Error, refused.clone()));
        let s = state.snapshot().1.stream;
        assert_eq!(s.codec_stop, Some(ipc::CodecStop { codec: "ldac".into(), kind: ipc::CodecStopKind::Unsupported }));
        assert_eq!(s.message.key, "error.codec_unsupported_refused");
        assert!(stopped_by_codec(&s, "EarFun | LDAC"));
        // In the settings' language (the system's by default)
        let lang = state.snapshot().1.settings.language;
        let line = codec_stop_text(&lang, s.codec_stop.as_ref().unwrap());
        assert!(tooltip.lock().unwrap().ends_with(&format!("\n{line}")), "{}", tooltip.lock().unwrap());
        // The next connection clears it; other errors carry none
        state.on_service_event(ServiceEvent::State(
            CoreStreamState::Connecting,
            kikulink_core::Msg::new("status.ready"),
        ));
        assert_eq!(state.snapshot().1.stream.codec_stop, None);
        state.on_service_event(ServiceEvent::State(
            CoreStreamState::Error,
            kikulink_core::Msg::new("error.reconnect_failed"),
        ));
        let s = state.snapshot().1.stream;
        assert_eq!(s.codec_stop, None);
        assert!(!stopped_by_codec(&s, "EarFun | LDAC"));
        assert!(!tooltip.lock().unwrap().contains('\n'));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choosing_a_codec_after_a_codec_stop_connects_again() {
        let ldac = CoreProfile {
            name: "EarFun | LDAC".into(),
            codec: "ldac".into(),
            codec_forced: true,
            ..CoreProfile::default()
        };
        let aac = CoreProfile { name: "EarFun | AAC".into(), codec: "aac".into(), ..CoreProfile::default() };
        let stop = Some(ipc::CodecStop { codec: "ldac".into(), kind: ipc::CodecStopKind::Unsupported });
        let stopped = StreamStatus {
            state: StreamState::Error,
            profile: Some("EarFun | LDAC".into()),
            codec_stop: stop.clone(),
            ..StreamStatus::default()
        };
        assert!(reconnect_after_codec_stop(&stopped, "EarFun | LDAC", Some(&ldac), &aac));
        // Its settings changed: "Show only options it supports" on again
        let listed = CoreProfile { unlisted_options: false, ..CoreProfile { unlisted_options: true, ..ldac.clone() } };
        assert!(reconnect_after_codec_stop(
            &stopped,
            "EarFun | LDAC",
            Some(&CoreProfile { unlisted_options: true, ..ldac.clone() }),
            &listed
        ));
        // Not for another device, nor for what the stream does not use
        assert!(!reconnect_after_codec_stop(&stopped, "WH | AAC", Some(&ldac), &aac));
        let order = CoreProfile { codec_order: vec!["aac".into()], ..ldac.clone() };
        assert!(!reconnect_after_codec_stop(&stopped, "EarFun | LDAC", Some(&ldac), &order));
        // Another error (the device out of reach) or the user's own
        // disconnect: nothing connects by itself
        let other = StreamStatus { codec_stop: None, ..stopped.clone() };
        assert!(!reconnect_after_codec_stop(&other, "EarFun | LDAC", Some(&ldac), &aac));
        let idle = StreamStatus { state: StreamState::Idle, ..stopped.clone() };
        assert!(!reconnect_after_codec_stop(&idle, "EarFun | LDAC", Some(&ldac), &aac));
        let streaming = StreamStatus { state: StreamState::Streaming, ..stopped };
        assert!(!reconnect_after_codec_stop(&streaming, "EarFun | LDAC", Some(&ldac), &aac));
    }

    #[test]
    fn another_source_changes_in_place_only_alone_and_while_streaming() {
        let before = CoreProfile { name: "WH".into(), ..CoreProfile::default() };
        let app = CoreProfile { capture_mode: "app".into(), app_exe: "Spotify.exe".into(), ..before.clone() };
        let stream = |state| StreamStatus { state, profile: Some("WH".into()), ..StreamStatus::default() };
        let streaming = stream(StreamState::Streaming);
        assert!(source_changes_in_place(&streaming, Some(&before), &app));
        // Saved with something else, or nothing that changes the source
        let codec = CoreProfile { codec: "aac".into(), ..app.clone() };
        assert!(!source_changes_in_place(&streaming, Some(&before), &codec));
        let names_only = CoreProfile { app_exe: "Spotify.exe".into(), ..before.clone() };
        assert!(!source_changes_in_place(&streaming, Some(&before), &names_only));
        // Still connecting (a restart may be on its way), LE Audio, a new profile
        for state in [StreamState::Connecting, StreamState::Reconnecting] {
            assert!(!source_changes_in_place(&stream(state), Some(&before), &app));
        }
        let le = CoreProfile { le_audio: true, ..before.clone() };
        assert!(!source_changes_in_place(&streaming, Some(&le), &CoreProfile { le_audio: true, ..app.clone() }));
        assert!(!source_changes_in_place(&streaming, None, &app));
    }

    #[test]
    fn another_lc3_choice_stays_on_the_links_only_while_streaming() {
        let before = CoreProfile { name: "Buds".into(), le_audio: true, ..CoreProfile::default() };
        let ll = CoreProfile { le_low_latency: true, ..before.clone() };
        let stream = |state| StreamStatus { state, profile: Some("Buds".into()), ..StreamStatus::default() };
        let streaming = stream(StreamState::Streaming);
        assert!(le_codec_changes_in_place(&streaming, Some(&before), &ll));
        assert!(le_codec_changes_in_place(&streaming, Some(&ll), &before));
        // Saved with something else too, a classic profile, a new profile
        let more = CoreProfile { headset_mic: "on".into(), ..ll.clone() };
        assert!(!le_codec_changes_in_place(&streaming, Some(&before), &more));
        let classic = CoreProfile { le_audio: false, ..before.clone() };
        assert!(!le_codec_changes_in_place(&streaming, Some(&classic), &CoreProfile { le_audio: false, ..ll.clone() }));
        assert!(!le_codec_changes_in_place(&streaming, None, &ll));
        // Still connecting (a restart may be on its way)
        for state in [StreamState::Connecting, StreamState::Reconnecting] {
            assert!(!le_codec_changes_in_place(&stream(state), Some(&before), &ll));
        }
    }

    #[test]
    fn a_new_codec_order_restarts_a_profile_on_auto_or_fallen_back() {
        let profile = |codec: &str| CoreProfile { name: "WH".into(), codec: codec.into(), ..CoreProfile::default() };
        let streaming = |requested: Option<&str>| StreamStatus {
            state: StreamState::Streaming,
            profile: Some("WH".into()),
            info: Some(ipc::StreamInfo {
                codec: "AAC".into(),
                bitrate_kbps: 0,
                sample_rate: 48000,
                channels: 2,
                bits: 16,
                source_sample_rate: 48000,
                source_channels: 2,
                source_bits: 32,
                requested_codec: requested.map(str::to_owned),
                requested_in_use: false,
                abr: false,
                bitrate_capped: false,
                hi_res_set: false,
                low_latency: false,
                source: None,
                le: None,
                details: None,
            }),
            ..StreamStatus::default()
        };
        assert!(restart_for_order(&streaming(None), &profile("auto"), false));
        assert!(restart_for_order(&streaming(Some("aptX HD")), &profile("aptxhd"), false));
        // Auto-select streams Auto in the device's order, whatever codec chosen
        assert!(restart_for_order(&streaming(None), &profile("aac"), true));
        // Its own codec in use, LE Audio
        assert!(!restart_for_order(&streaming(None), &profile("aac"), false));
        assert!(!restart_for_order(&streaming(None), &CoreProfile { le_audio: true, ..profile("auto") }, true));
    }

    #[test]
    fn auto_select_on_or_off_restarts_a_profile_that_chose_its_codec() {
        let profile = |codec: &str| CoreProfile { name: "WH".into(), codec: codec.into(), ..CoreProfile::default() };
        let streaming =
            StreamStatus { state: StreamState::Streaming, profile: Some("WH".into()), ..StreamStatus::default() };
        assert!(restart_for_auto(&streaming, &profile("aac")));
        // Auto either way, another profile, nothing running, LE Audio
        assert!(!restart_for_auto(&streaming, &profile("auto")));
        // Auto in its own order: Auto-select takes the same order
        assert!(!restart_for_auto(&streaming, &CoreProfile { codec_order: vec!["sbc".into()], ..profile("auto") }));
        assert!(!restart_for_auto(&streaming, &CoreProfile { name: "Buds".into(), ..profile("aac") }));
        assert!(!restart_for_auto(&StreamStatus::default(), &profile("aac")));
        assert!(!restart_for_auto(&streaming, &CoreProfile { le_audio: true, ..profile("aac") }));
    }

    #[test]
    fn developer_mode_off_restarts_a_stream_with_a_developer_setup() {
        let p = CoreProfile { name: "WH".into(), ..CoreProfile::default() };
        let streaming = |info: ipc::StreamInfo| StreamStatus {
            state: StreamState::Streaming,
            profile: Some("WH".into()),
            info: Some(info),
            ..StreamStatus::default()
        };
        let frame = |codec: &str, change: fn(&mut ipc::SbcDetails)| {
            let mut i = ipc::StreamInfo { codec: codec.into(), ..sbc_abr_info() };
            change(i.details.as_mut().unwrap().sbc.as_mut().unwrap());
            streaming(i)
        };
        let fixed = frame("SBC", |_| {});
        // The fixed frame setup and no limit of its own: the stream stays
        assert!(!streams_developer_setup(&fixed, &p, 1005));
        // Another frame setup
        assert!(streams_developer_setup(&frame("SBC", |s| s.blocks = 8), &p, 1005));
        assert!(streams_developer_setup(&frame("SBC", |s| s.subbands = 4), &p, 1005));
        assert!(streams_developer_setup(&frame("SBC", |s| s.allocation = "snr".into()), &p, 1005));
        assert!(streams_developer_setup(&frame("SBC", |s| s.channel_mode = "stereo".into()), &p, 1005));
        // SBC XQ is dual channel by itself, mono input is mono
        assert!(!streams_developer_setup(&frame("SBC XQ", |s| s.channel_mode = "dual_channel".into()), &p, 1005));
        let mut mono = frame("SBC", |s| s.channel_mode = "mono".into());
        mono.info.as_mut().unwrap().channels = 1;
        assert!(!streams_developer_setup(&mono, &p, 1005));
        // Another codec's stream has no SBC frame
        assert!(!streams_developer_setup(&frame("AAC", |s| s.blocks = 8), &p, 1005));
        // A packet size limit of its own, for any codec; the default's is none
        let limited = CoreProfile { max_media_payload: Some(679), ..p.clone() };
        assert!(streams_developer_setup(&fixed, &limited, 1005));
        assert!(streams_developer_setup(&frame("AAC", |_| {}), &limited, 1005));
        assert!(!streams_developer_setup(&fixed, &CoreProfile { max_media_payload: Some(1005), ..p.clone() }, 1005));
        // Not LE Audio, another profile's stream or no stream
        assert!(!streams_developer_setup(&fixed, &CoreProfile { le_audio: true, ..limited.clone() }, 1005));
        assert!(!streams_developer_setup(&fixed, &CoreProfile { name: "Other".into(), ..limited.clone() }, 1005));
        assert!(!streams_developer_setup(&StreamStatus { state: StreamState::Idle, ..fixed }, &limited, 1005));
    }

    #[test]
    fn developer_mode_off_restarts_a_stream_on_opus05() {
        let streaming = |codec: &str| StreamStatus {
            state: StreamState::Streaming,
            profile: Some("WH".into()),
            info: Some(ipc::StreamInfo { codec: codec.into(), requested_codec: None, ..sbc_abr_info() }),
            ..StreamStatus::default()
        };
        assert!(streams_developer_codec(&streaming("Opus 05")));
        assert!(!streams_developer_codec(&streaming("Opus")));
        assert!(!streams_developer_codec(&StreamStatus { state: StreamState::Idle, ..streaming("Opus 05") }));
        assert!(!streams_developer_codec(&StreamStatus { profile: None, ..streaming("Opus 05") }));
    }

    #[test]
    fn auto_select_on_or_off_keeps_a_stream_that_would_stay_the_same() {
        use kikulink_core::stream::KnownCodecs;
        let profile = |codec: &str| CoreProfile { name: "WH".into(), codec: codec.into(), ..CoreProfile::default() };
        let streaming = |codec: &str| StreamStatus {
            state: StreamState::Streaming,
            profile: Some("WH".into()),
            info: Some(ipc::StreamInfo { codec: codec.into(), requested_codec: None, ..sbc_abr_info() }),
            ..StreamStatus::default()
        };
        let known = KnownCodecs { keys: vec!["sbc".into(), "aac".into(), "ldac".into()], ..KnownCodecs::default() };
        let same = |s: &StreamStatus, p: &CoreProfile, on: bool, own: bool| {
            same_after_auto_toggle(s, p, on, Some(&known), own)
        };

        // LDAC chosen, which is what Auto takes, with Auto's settings
        assert!(same(&streaming("LDAC"), &profile("ldac"), true, false));
        assert!(same(&streaming("LDAC"), &profile("ldac"), false, false));
        // Another codec, or other settings
        assert!(!same(&streaming("AAC"), &profile("aac"), true, false));
        let sq = CoreProfile { quality: "sq".into(), ..profile("ldac") };
        assert!(!same(&streaming("LDAC"), &sq, true, false));
        // ... which developer mode keeps under Auto-select
        assert!(same(&streaming("LDAC"), &sq, true, true));
        // Turned off: AAC chosen while Auto streams LDAC
        assert!(!same(&streaming("LDAC"), &profile("aac"), false, false));
        // A codec not offered falls back to the profile's order
        let order = CoreProfile { codec_order: vec!["aac".into()], ..profile("aptxhd") };
        assert!(same(&streaming("AAC"), &order, false, false));
        // ... and Auto-select takes the same order
        assert!(same(&streaming("AAC"), &order, true, false));
        // Unknown codecs, or not streaming yet: restart
        assert!(!same_after_auto_toggle(&streaming("LDAC"), &profile("ldac"), true, None, false));
        let connecting = StreamStatus { state: StreamState::Connecting, ..streaming("LDAC") };
        assert!(!same(&connecting, &profile("ldac"), true, false));
    }

    fn render_device(id: &str, name: &str, is_default: bool) -> audio_capture::DeviceInfo {
        audio_capture::DeviceInfo {
            id: id.into(),
            name: name.into(),
            short_name: None,
            adapter_name: None,
            is_default,
            is_virtual: name.contains("VB-Audio"),
            is_display: name.contains("NVIDIA"),
            capture_name: None,
            capture_rate: None,
            capture_is_default: false,
        }
    }

    #[test]
    fn vb_cable_installed_after_the_hifi_cable_takes_the_microphone() {
        crate::os::install();
        // issue #86: the Hi-Fi Cable alone at first, VB-CABLE installed later
        // (its setup makes it the Windows default output): the sound ended
        // up on VB-CABLE and the microphone on the Hi-Fi Cable
        let dir = std::env::temp_dir().join(format!("kikulink-state-cables-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let hifi = render_device("{hifi}", "Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)", false);
        let before = [render_device("{spk}", "Speakers (Realtek(R) Audio)", true), hifi.clone()];
        state.watch_cables(&before, &[]);
        assert!(state.service.settings().awaiting_vb_cable);
        // A device added on Audio Devices: Windows default, and the Hi-Fi
        // Cable for its microphone as the rules gave it then
        let mut added = CoreProfile {
            name: "Buds".into(),
            device_address: "C0:11:22:33:44:55".into(),
            headset_mic: "auto".into(),
            ..CoreProfile::default()
        };
        profiles::fill_mic_outputs(std::slice::from_mut(&mut added), &cables(&before), "{spk}");
        assert_eq!(added.mic_device_id, "{hifi}");
        profiles::save(&dir, &[added]).unwrap();
        let after = [
            render_device("{spk}", "Speakers (Realtek(R) Audio)", false),
            hifi,
            render_device("{vb}", "CABLE Input (VB-Audio Virtual Cable)", true),
        ];
        state.watch_cables(&after, &[]);
        let p = &profiles::load(&dir)[0];
        assert_eq!((p.capture_mode.as_str(), p.audio_device_id.as_str()), ("virtual", "{hifi}"));
        assert_eq!(
            (p.mic_device_id.as_str(), p.mic_device_name.as_str()),
            ("{vb}", "CABLE Input (VB-Audio Virtual Cable)")
        );
        assert!(!state.service.settings().awaiting_vb_cable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_driver_update_keeps_the_cables_the_profile_chose() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-stable-ids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        // The 16-channel cable: only chosen by hand, and "gone" to
        // profiles::drop_cables as soon as its ID is
        const CABLE: &str = "CABLE In 16ch (VB-Audio Virtual Cable)";
        let chosen = CoreProfile {
            name: "Buds".into(),
            device_address: "C0:11:22:33:44:55".into(),
            capture_mode: "virtual".into(),
            audio_device_id: "{old}".into(),
            audio_device_name: CABLE.into(),
            ..CoreProfile::default()
        };
        profiles::save(&dir, &[chosen]).unwrap();
        let look = |id: &str| {
            let devices =
                [render_device("{spk}", "Speakers (Realtek(R) Audio)", true), render_device(id, CABLE, false)];
            let stable = session_host::devices::StableId { id: id.into(), stable_id: "stable".into() };
            state.watch_outputs(&devices, &[stable]);
            let p = profiles::load(&dir).remove(0);
            (p.capture_mode, p.audio_device_id)
        };
        assert_eq!(look("{old}"), ("virtual".into(), "{old}".into()));
        assert_eq!(look("{new}"), ("virtual".into(), "{new}".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Also while the session does not stream: connecting, reconnecting, or
    /// (Idle) waiting for headphones that were turned off
    #[test]
    fn a_session_in_any_state_takes_its_sources_new_id() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-follow-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        const CABLE: &str = "CABLE In 16ch (VB-Audio Virtual Cable)";
        let profile = |id: &str| CoreProfile {
            name: "Buds".into(),
            device_address: "C0:11:22:33:44:55".into(),
            capture_mode: "virtual".into(),
            audio_device_id: id.into(),
            audio_device_name: CABLE.into(),
            ..CoreProfile::default()
        };
        let look = |id: &str| {
            let devices =
                [render_device("{spk}", "Speakers (Realtek(R) Audio)", true), render_device(id, CABLE, false)];
            let stable = session_host::devices::StableId { id: id.into(), stable_id: "stable".into() };
            state.watch_outputs(&devices, &[stable]);
            state.service.asked_source()
        };
        let holds = |id: &str, now| state.service.pretend_stream(profile(id).to_request(1000).unwrap(), now);
        *state.starting_profile.lock().unwrap() = Some("Buds".into());
        for (now, shown) in [
            (CoreStreamState::Connecting, StreamState::Connecting),
            (CoreStreamState::Streaming, StreamState::Streaming),
            (CoreStreamState::Reconnecting, StreamState::Reconnecting),
            (CoreStreamState::Idle, StreamState::Idle),
        ] {
            profiles::save(&dir, &[profile("{old}")]).unwrap();
            let name = (shown != StreamState::Idle).then(|| "Buds".to_owned());
            state.publish(Event::Stream(StreamStatus { state: shown, profile: name, ..StreamStatus::default() }));
            holds("{old}", now);
            assert_eq!(look("{old}"), None, "{now:?}: nothing moved");
            assert_eq!(look("{new}"), Some(profile("{new}").source()), "{now:?}");
            assert_eq!(look("{new}"), None, "{now:?}: taken once");
            // The profile moved while the session could not take it
            holds("{old}", now);
            assert_eq!(look("{new}"), Some(profile("{new}").source()), "{now:?}: behind");
        }
        // The test signal in its place stays, and gives the new ID back
        let tone = kikulink_core::StreamRequest {
            source: SourceRequest::TestTone,
            ..profile("{new}").to_request(1000).unwrap()
        };
        state.service.pretend_stream(tone, CoreStreamState::Streaming);
        *state.measure_back.lock().unwrap() = Some((None, profile("{new}").source()));
        assert_eq!(look("{third}"), None);
        assert_eq!(*state.measure_back.lock().unwrap(), Some((None, profile("{third}").source())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The microphone's output too, when the session could not take its new ID
    /// at the look that moved the profile
    #[test]
    fn a_session_takes_its_microphone_outputs_new_id_at_a_later_look() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-follow-mic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        const CABLE: &str = "CABLE In 16ch (VB-Audio Virtual Cable)";
        const MIC: &str = "Headset cable";
        let profile = |mic: &str| CoreProfile {
            name: "Buds".into(),
            device_address: "C0:11:22:33:44:55".into(),
            capture_mode: "virtual".into(),
            audio_device_id: "{cable}".into(),
            audio_device_name: CABLE.into(),
            headset_mic: "auto".into(),
            mic_device_id: mic.into(),
            mic_device_name: MIC.into(),
            ..CoreProfile::default()
        };
        let look = |mic: &str| {
            let devices = [
                render_device("{spk}", "Speakers (Realtek(R) Audio)", true),
                render_device("{cable}", CABLE, false),
                render_device(mic, MIC, false),
            ];
            let stable = |id: &str| session_host::devices::StableId { id: id.into(), stable_id: format!("s{id}") };
            let mic = session_host::devices::StableId { id: mic.into(), stable_id: "mic".into() };
            state.watch_outputs(&devices, &[stable("{cable}"), mic]);
            (profiles::load(&dir).remove(0).mic_device_id, state.service.held_mic_output())
        };
        *state.starting_profile.lock().unwrap() = Some("Buds".into());
        profiles::save(&dir, &[profile("{old}")]).unwrap();
        let status =
            StreamStatus { state: StreamState::Reconnecting, profile: Some("Buds".into()), ..StreamStatus::default() };
        state.publish(Event::Stream(status));
        let holds = |mic: &str| {
            let mut request = profile(mic).to_request(1000).unwrap();
            request.headset_mic = headset_mic_in_force(&profile(mic), false);
            request.mic_output = Some(mic.into());
            state.service.pretend_stream(request, CoreStreamState::Reconnecting);
        };
        let (old, new) = ("{old}".to_string(), "{new}".to_string());
        holds("{old}");
        assert_eq!(look("{old}"), (old.clone(), Some(old)));
        assert_eq!(look("{new}"), (new.clone(), Some(new.clone())));
        // The profile has moved, the session has not
        holds("{old}");
        assert_eq!(look("{new}"), (new.clone(), Some(new)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_driver_update_keeps_the_broadcasts_source_and_the_pc_links_output() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-follow-others-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let broadcast = |source: &str| {
            let text = serde_json::json!({"method": "stream.start_broadcast", "params": {
                "name": "Room", "quality": "hq", "source": source, "source_id": "{old}", "source_name": "Cable"}});
            std::fs::write(paths::auracast_last_file(&dir), text.to_string()).unwrap();
        };
        let state = || {
            let (tx, _rx) = std::sync::mpsc::channel();
            let options = kikulink_core::ServiceOptions {
                config_dir: dir.clone(),
                hci_tcp: None,
                capture: bt_hci::capture::HciCapture::new(),
                afh: None,
                usb: Default::default(),
            };
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}))
        };
        let device = |id: &str, name: &str| profiles::Output {
            id: id.into(),
            name: name.into(),
            stable_id: Some("stable".into()),
        };
        let source = || match auracast_last::load(&dir).unwrap().start {
            Method::StreamStartBroadcast { source_id, source_name, .. } => (source_id.unwrap(), source_name.unwrap()),
            m => panic!("{m:?}"),
        };
        // An output: the recording devices are not read for it
        broadcast("output");
        let s = state();
        s.follow_broadcast(&[device("{old}", "Cable")], || panic!("read"));
        assert_eq!(source(), ("{old}".into(), "Cable".into()));
        s.follow_broadcast(&[device("{new}", "Cable 2")], || panic!("read"));
        assert_eq!(source(), ("{new}".into(), "Cable 2".into()));
        // A recording device: looked for among those alone
        broadcast("input");
        let s = state();
        s.follow_broadcast(&[], || vec![device("{old}", "Cable")]);
        s.follow_broadcast(&[device("{new}", "Output")], Vec::new);
        assert_eq!(source(), ("{old}".into(), "Cable".into()));
        s.follow_broadcast(&[], || vec![device("{new}", "Cable 2")]);
        assert_eq!(source(), ("{new}".into(), "Cable 2".into()));

        // The PC audio link's: saved, in force and told to the window
        let mut settings = s.service.settings();
        settings.pc_link.mic_output = "{old}".into();
        s.service.set_settings(settings);
        s.follow_pc_link_output(&[device("{old}", "Cable")]);
        s.follow_pc_link_output(&[device("{new}", "Cable")]);
        assert_eq!(CoreSettings::load(&dir).pc_link.mic_output, "{new}");
        assert_eq!(s.service.settings().pc_link.mic_output, "{new}");
        assert_eq!(s.snapshot().1.settings.pc_link.mic_output, "{new}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_settings_follow_an_adapter_to_its_new_port() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-ports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (r"USB\VID_1234&PID_0001\1-4", r"USB\VID_1234&PID_0001\1-5");
        let mut settings =
            CoreSettings { adapter_id: old.into(), auracast_adapter_id: "other".into(), ..Default::default() };
        settings.adapter_labels.insert(old.into(), "Desk".into());
        settings.save(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let service = Arc::new(Service::new(options, tx));
        service.set_settings(CoreSettings::load(&dir));
        let state = CoreState::new(service, Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        // Two adapters with one address: the chosen one is still there
        let there: AdapterInfo = serde_json::from_value(serde_json::json!({
            "instance_id": old, "vid": 0x1234, "pid": 1, "display_name": "", "device_name": "", "vendor": "",
            "driver": "winusb", "driver_service": "", "realtek_chip": null, "firmware_present": null,
            "firmware_files": []
        }))
        .unwrap();
        let (_, s) = state.snapshot();
        state.publish(Event::Adapter(AdapterState { adapters: vec![there], ..s.adapter.clone() }));
        state.adapter_moved(old, new);
        assert_eq!(state.service.settings().adapter_id, old);
        state.publish(Event::Adapter(AdapterState { adapters: Vec::new(), ..s.adapter }));
        state.adapter_moved(old, new);
        assert_eq!(state.with_snapshot(|s| s.settings.adapter_id.clone()), new);
        let kept = CoreSettings::load(&dir);
        assert_eq!((kept.adapter_id.as_str(), kept.auracast_adapter_id.as_str()), (new, "other"));
        assert_eq!(kept.adapter_labels.get(new).map(String::as_str), Some("Desk"));
        assert_eq!(kept.adapter_labels.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_broadcast_takes_its_sources_new_id_in_place() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-follow-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let device = |id: &str| profiles::Output {
            id: id.into(),
            name: format!("Cable {id}"),
            stable_id: Some("stable".into()),
        };
        let plays = |kind: &str, id: &str| {
            let name = if id == "{old}" { "Cable".into() } else { format!("Cable {id}") };
            broadcast_source(kind, Some(id), Some(&name), "").unwrap().unwrap()
        };
        for kind in ["output", "input"] {
            let text = serde_json::json!({"method": "stream.start_broadcast", "params": {
                "name": "Room", "quality": "hq", "source": kind, "source_id": "{old}", "source_name": "Cable"}});
            std::fs::write(paths::auracast_last_file(&dir), text.to_string()).unwrap();
            let (tx, _rx) = std::sync::mpsc::channel();
            let options = kikulink_core::ServiceOptions {
                config_dir: dir.clone(),
                hci_tcp: None,
                capture: bt_hci::capture::HciCapture::new(),
                afh: None,
                usb: Default::default(),
            };
            let s = CoreState::new(
                Arc::new(Service::new(options, tx)),
                Box::new(|_| {}),
                Box::new(|| {}),
                Box::new(|_| {}),
            );
            let look = |id: &str| {
                let list = vec![device(id)];
                match kind {
                    "output" => s.follow_broadcast(&list, || panic!("read")),
                    _ => s.follow_broadcast(&[], || list),
                }
            };
            let request = |source| {
                let p = CoreProfile { device_address: "00:11:22:33:44:55".into(), ..CoreProfile::default() };
                let le = kikulink_core::le_request::LeRequest {
                    broadcast: Some(Default::default()),
                    ..Default::default()
                };
                kikulink_core::StreamRequest { source, le: Some(le), ..p.to_request(1000).unwrap() }
            };
            s.publish(Event::Stream(StreamStatus { broadcast: Some("Room".into()), ..StreamStatus::default() }));
            s.service.pretend_stream(request(plays(kind, "{old}")), CoreStreamState::Streaming);
            look("{old}");
            assert_eq!(s.service.asked_source(), None, "{kind}: nothing moved");
            look("{new}");
            assert_eq!(s.service.asked_source(), Some(plays(kind, "{new}")), "{kind}");
            // Once: it plays the new one now
            look("{new}");
            assert_eq!(s.service.asked_source(), None, "{kind}");
            // The next update while the broadcast starts again
            s.service.pretend_stream(request(plays(kind, "{new}")), CoreStreamState::Reconnecting);
            look("{third}");
            assert_eq!(s.service.asked_source(), Some(plays(kind, "{third}")), "{kind}");
            // One it could not take then: at the look after that
            s.service.pretend_stream(request(plays(kind, "{new}")), CoreStreamState::Streaming);
            look("{third}");
            assert_eq!(s.service.asked_source(), Some(plays(kind, "{third}")), "{kind}");
            // The test signal in its place stays, and gives the new ID back
            *s.measure_back.lock().unwrap() = Some((None, plays(kind, "{third}")));
            s.service.pretend_stream(request(SourceRequest::TestTone), CoreStreamState::Streaming);
            look("{fourth}");
            assert_eq!(s.service.asked_source(), None, "{kind}");
            assert_eq!(*s.measure_back.lock().unwrap(), Some((None, plays(kind, "{fourth}"))), "{kind}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A look at the devices has read the profiles and not saved them yet
    #[test]
    fn a_profile_or_device_that_goes_keeps_what_a_device_check_changes() {
        type Remove = fn(&CoreState) -> Result<Value, ErrorInfo>;
        let removals: [(&str, Remove); 2] =
            [("profile", |s| s.delete_profile("Gone")), ("device", |s| s.forget_device("00:11:22:33:44:66", false))];
        crate::os::install();
        for (what, remove) in removals {
            let dir = std::env::temp_dir().join(format!("kikulink-state-removes-{what}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let profile = |name: &str, address: &str, output: &str| CoreProfile {
                name: name.into(),
                device_address: address.into(),
                audio_device_id: output.into(),
                ..CoreProfile::default()
            };
            let (kept, gone) = ("00:11:22:33:44:55", "00:11:22:33:44:66");
            profiles::save(&dir, &[profile("Kept", kept, "{old}"), profile("Gone", gone, "{old}")]).unwrap();
            let (tx, _rx) = std::sync::mpsc::channel();
            let options = kikulink_core::ServiceOptions {
                config_dir: dir.clone(),
                hci_tcp: None,
                capture: bt_hci::capture::HciCapture::new(),
                afh: None,
                usb: Default::default(),
            };
            let state = CoreState::new(
                Arc::new(Service::new(options, tx)),
                Box::new(|_| {}),
                Box::new(|| {}),
                Box::new(|_| {}),
            );
            let look = state.device_look.enter();
            let mut read = profiles::load(&dir);
            std::thread::scope(|scope| {
                let removal = scope.spawn(|| remove(&state).unwrap());
                std::thread::sleep(Duration::from_millis(200));
                read.iter_mut().for_each(|p| p.audio_device_id = "{new}".into());
                profiles::save(&dir, &read).unwrap();
                drop(look);
                removal.join().unwrap();
            });
            let left: Vec<_> = profiles::load(&dir).into_iter().map(|p| (p.name, p.audio_device_id)).collect();
            assert_eq!(left, [("Kept".to_owned(), "{new}".to_owned())], "{what}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn of_two_looks_at_the_devices_the_newer_list_counts() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-two-looks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let chosen = CoreProfile {
            name: "Buds".into(),
            device_address: "C0:11:22:33:44:55".into(),
            capture_mode: "output".into(),
            audio_device_id: "{old}".into(),
            audio_device_name: "Headset".into(),
            ..CoreProfile::default()
        };
        profiles::save(&dir, &[chosen]).unwrap();
        let outputs = |id: &str| -> Result<OutputsRead, ()> {
            let stable = session_host::devices::StableId { id: id.into(), stable_id: "stable".into() };
            Ok((vec![render_device(id, "Headset", true)], vec![stable]))
        };
        state.look_at(|| outputs("{old}")).unwrap();
        let (reading, read) = std::sync::mpsc::channel();
        let (done, newer) = std::sync::mpsc::channel();
        let (older, outputs) = (&state, &outputs);
        std::thread::scope(|threads| {
            threads.spawn(move || {
                older.look_at(|| {
                    let list = outputs("{old}");
                    reading.send(()).unwrap();
                    // Time for the newer look to end before this one goes on,
                    // were it not made to wait
                    let _ = newer.recv_timeout(Duration::from_millis(300));
                    list
                })
            });
            read.recv().unwrap();
            state.look_at(|| outputs("{new}")).unwrap();
            let _ = done.send(());
        });
        assert_eq!(profiles::load(&dir)[0].audio_device_id, "{new}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One profile for each virtual output of this PC, followed over a real
    /// driver update: run once before it and once after it, with the same
    /// folder in KIKULINK_FOLLOW_DIR (docs/virtual-audio-driver-dev.md)
    #[cfg(windows)]
    #[test]
    #[ignore = "reads this PC's outputs, before and after a driver update"]
    fn real_outputs_are_followed_over_a_driver_update() {
        crate::os::install();
        let dir = PathBuf::from(std::env::var_os("KIKULINK_FOLLOW_DIR").expect("KIKULINK_FOLLOW_DIR"));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let devices = session_host::devices::render_devices().unwrap();
        let mut before = profiles::load(&dir);
        if before.is_empty() {
            // Each is named after its output, which tells the outputs apart
            // without their IDs. Its microphone plays into the next one
            let outputs: Vec<_> = devices.iter().filter(|d| d.is_virtual).collect();
            let mics = outputs.iter().cycle().skip(1);
            before = (outputs.iter().zip(mics).enumerate())
                .map(|(i, (d, mic))| CoreProfile {
                    name: d.name.clone(),
                    device_address: format!("C0:11:22:33:44:{i:02X}"),
                    capture_mode: "virtual".into(),
                    audio_device_id: d.id.clone(),
                    audio_device_name: d.name.clone(),
                    mic_device_id: mic.id.clone(),
                    mic_device_name: mic.name.clone(),
                    ..CoreProfile::default()
                })
                .collect();
            assert!(!before.is_empty(), "no virtual output");
            profiles::save(&dir, &before).unwrap();
        }
        state.watch_cables(&devices, &session_host::devices::render_stable_ids());
        let after = profiles::load(&dir);
        assert_eq!(after.len(), before.len());
        let mut moved = 0;
        for (was, p) in before.iter().zip(&after) {
            let named = |name: &str| devices.iter().find(|d| d.name == name).expect("the output is still there");
            let (sound, mic) = (named(&p.name), named(&p.mic_device_name));
            // Not assert_eq: the message would show the IDs
            assert!(p.audio_device_id == sound.id && p.mic_device_id == mic.id, "{}: not followed", p.name);
            assert_eq!(p.mic_device_name, was.mic_device_name, "{}", p.name);
            assert!([sound, mic].iter().all(|d| p.stable_device_ids.contains_key(&d.id)), "{}: no stable ID", p.name);
            moved += usize::from(was.audio_device_id != p.audio_device_id);
        }
        println!("{} profiles name their output; {moved} followed it to a new ID", after.len());
    }

    #[test]
    fn a_cable_installed_after_the_setup_takes_the_microphone() {
        crate::os::install();
        // issue #86: set up with a monitor's HDMI alone; VB-CABLE installed
        // later became the sound, with no microphone
        let dir = std::env::temp_dir().join(format!("kikulink-state-cable-later-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let hdmi = |default| render_device("{hdmi}", "LG TV (NVIDIA High Definition Audio)", default);
        let vb = |default| render_device("{vb}", "CABLE Input (VB-Audio Virtual Cable)", default);
        state.watch_cables(&[hdmi(true)], &[]);
        let added = CoreProfile {
            name: "Buds".into(),
            device_address: "C0:11:22:33:44:55".into(),
            headset_mic: "auto".into(),
            ..CoreProfile::default()
        };
        profiles::save(&dir, &[added]).unwrap();
        let set_up = || {
            let p = profiles::load(&dir).remove(0);
            (p.capture_mode, p.audio_device_id, p.mic_device_id)
        };
        // The microphone, the sound from the HDMI output: before and after
        // the cable's setup makes it Windows' default output
        state.watch_cables(&[hdmi(true), vb(false)], &[]);
        assert_eq!(set_up(), ("output".into(), "{hdmi}".into(), "{vb}".into()));
        state.watch_cables(&[hdmi(false), vb(true)], &[]);
        assert_eq!(set_up(), ("output".into(), "{hdmi}".into(), "{vb}".into()));
        // Windows lists nothing for a moment: nothing is known
        state.watch_cables(&[], &[]);
        assert_eq!(set_up(), ("output".into(), "{hdmi}".into(), "{vb}".into()));
        // The cable uninstalled: as before it came, nothing left unchosen
        state.watch_cables(&[hdmi(true)], &[]);
        assert_eq!(set_up(), ("loopback".into(), String::new(), String::new()));
        // And installed again
        state.watch_cables(&[hdmi(true), vb(false)], &[]);
        assert_eq!(set_up(), ("output".into(), "{hdmi}".into(), "{vb}".into()));
        // Uninstalled where there is a sound card too: the microphone into
        // it, Off (Auto would open for the card's own microphone)
        let speakers = render_device("{spk}", "Speakers (Realtek(R) Audio)", true);
        state.watch_cables(&[speakers.clone(), hdmi(false)], &[]);
        assert_eq!(set_up(), ("output".into(), "{hdmi}".into(), "{spk}".into()));
        assert_eq!(profiles::load(&dir)[0].headset_mic, "off");
        // A cable again: the microphone on it, on Auto
        state.watch_cables(&[speakers, hdmi(false), vb(false)], &[]);
        assert_eq!(set_up(), ("output".into(), "{hdmi}".into(), "{vb}".into()));
        assert_eq!(profiles::load(&dir)[0].headset_mic, "auto");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a new device gets with `devices` (the UI's setupAudio): the
    /// capture mode, the source, the microphone output and its mode
    fn fresh_setup(devices: &[audio_capture::DeviceInfo]) -> (String, String, String, String) {
        let c = cables(devices);
        let real = real_output(devices).map(|d| d.id.clone());
        let auto = "auto".to_string();
        match (c.vb, c.hifi) {
            (Some(vb), Some(hifi)) => ("virtual".into(), hifi.id, vb.id, auto),
            (Some(c), None) | (None, Some(c)) => match real {
                Some(r) => ("output".into(), r, c.id, auto),
                None => ("virtual".into(), c.id, String::new(), auto),
            },
            (None, None) => match real_output(devices).filter(|d| d.is_display).zip(sound_card(devices)) {
                Some((sound, mic)) => ("output".into(), sound.id.clone(), mic.id.clone(), "off".into()),
                None => ("loopback".into(), String::new(), String::new(), auto),
            },
        }
    }

    #[test]
    fn every_cable_coming_or_going_ends_as_a_new_device_would_start() {
        crate::os::install();
        // issue #86: each set of outputs, each cable installed or removed,
        // whichever output is Windows' default after it. The table is
        // printed (--nocapture)
        let real_sets: [(&str, &[(&str, &str)]); 5] = [
            ("no output", &[]),
            ("sound card", &[("{spk}", "Speakers (Realtek(R) Audio)")]),
            ("HDMI", &[("{tv}", "LG TV (NVIDIA High Definition Audio)")]),
            (
                "sound card + HDMI",
                &[("{spk}", "Speakers (Realtek(R) Audio)"), ("{tv}", "LG TV (NVIDIA High Definition Audio)")],
            ),
            (
                "sound card + 2 HDMI",
                &[
                    ("{spk}", "Speakers (Realtek(R) Audio)"),
                    ("{tv}", "LG TV (NVIDIA High Definition Audio)"),
                    ("{mon}", "M28U (NVIDIA High Definition Audio)"),
                ],
            ),
        ];
        let vb = ("{vb}", "CABLE Input (VB-Audio Virtual Cable)");
        let c16 = ("{c16}", "CABLE In 16ch (VB-Audio Virtual Cable)");
        let hifi = ("{hifi}", "Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)");
        // (VB-CABLE, Hi-Fi Cable) before and after
        let steps: [((bool, bool), (bool, bool)); 8] = [
            ((false, false), (true, false)),
            ((false, false), (false, true)),
            ((true, false), (true, true)),
            ((false, true), (true, true)),
            ((true, true), (true, false)),
            ((true, true), (false, true)),
            ((true, false), (false, false)),
            ((false, true), (false, false)),
        ];
        let list = |real: &[(&str, &str)], (with_vb, with_hifi): (bool, bool), default: &str| {
            let mut all: Vec<(&str, &str)> = real.to_vec();
            if with_vb {
                all.extend([c16, vb]);
            }
            if with_hifi {
                all.push(hifi);
            }
            all.iter().map(|(id, name)| render_device(id, name, *id == default)).collect::<Vec<_>>()
        };
        let cables_named = |(v, h): (bool, bool)| match (v, h) {
            (true, true) => "VB + Hi-Fi",
            (true, false) => "VB",
            (false, true) => "Hi-Fi",
            (false, false) => "none",
        };
        let mut failed = Vec::new();
        let mut n = 0;
        println!("| outputs | cables before | cables after | default after | sound | microphone | mode | as new |");
        println!("|---|---|---|---|---|---|---|---|");
        for (real_name, real) in real_sets {
            for (from, to) in steps {
                // Windows' default output before: each output there
                let ids = |set: (bool, bool)| list(real, set, "").iter().map(|d| d.id.clone()).collect::<Vec<_>>();
                for default_before in ids(from).iter().map(String::as_str).chain([""]) {
                    for default_after in ids(to).iter().map(String::as_str).chain([""]) {
                        // The default moves only to a cable that came, or
                        // off one that went
                        let came_or_same = default_after == default_before
                            || (!ids(from).iter().any(|i| i == default_after) && !default_after.is_empty())
                            || !ids(to).iter().any(|i| i == default_before);
                        if !came_or_same || default_before == "{c16}" || default_after == "{c16}" {
                            continue;
                        }
                        n += 1;
                        let dir = std::env::temp_dir().join(format!("kikulink-matrix-{}-{n}", std::process::id()));
                        let _ = std::fs::remove_dir_all(&dir);
                        std::fs::create_dir_all(&dir).unwrap();
                        let (tx, _rx) = std::sync::mpsc::channel();
                        let options = kikulink_core::ServiceOptions {
                            config_dir: dir.clone(),
                            hci_tcp: None,
                            capture: bt_hci::capture::HciCapture::new(),
                            afh: None,
                            usb: Default::default(),
                        };
                        let state = CoreState::new(
                            Arc::new(Service::new(options, tx)),
                            Box::new(|_| {}),
                            Box::new(|| {}),
                            Box::new(|_| {}),
                        );
                        let before = list(real, from, default_before);
                        let after = list(real, to, default_after);
                        let name = |id: &str| {
                            before.iter().chain(&after).find(|d| d.id == id).map_or(String::new(), |d| d.name.clone())
                        };
                        let (mode, source, mic, headset) = fresh_setup(&before);
                        let p = CoreProfile {
                            name: "Buds".into(),
                            device_address: "C0:11:22:33:44:55".into(),
                            capture_mode: mode,
                            audio_device_name: name(&source),
                            audio_device_id: source,
                            mic_device_name: name(&mic),
                            mic_device_id: mic,
                            headset_mic: headset,
                            auto_switch_device: true,
                            ..CoreProfile::default()
                        };
                        profiles::save(&dir, std::slice::from_ref(&p)).unwrap();
                        let read = || {
                            let p = profiles::load(&dir).remove(0);
                            let source = if p.capture_mode == "loopback" { String::new() } else { p.audio_device_id };
                            (p.capture_mode, source, p.mic_device_id, p.headset_mic)
                        };
                        // Nothing moves while nothing came or went
                        state.watch_cables(&before, &[]);
                        let settled = read();
                        state.watch_cables(&after, &[]);
                        let got = read();
                        let want = fresh_setup(&after);
                        // The display it had (Windows' default then) stays:
                        // any display is the rules' choice
                        let display = |s: &(String, String, String, String)| {
                            let mut s = s.clone();
                            if s.1 == "{mon}" {
                                s.1 = "{tv}".into();
                            }
                            s
                        };
                        // No output at all: nothing is looked at (Windows
                        // may only not have listed them yet)
                        let same =
                            after.is_empty() || (display(&got) == display(&want) && settled == fresh_setup(&before));
                        let short = |id: &str| if id.is_empty() { "-".to_string() } else { id.to_string() };
                        println!(
                            "| {real_name} | {} | {} | {} | {} {} | {} | {} | {} |",
                            cables_named(from),
                            cables_named(to),
                            short(default_after),
                            got.0,
                            short(&got.1),
                            short(&got.2),
                            got.3,
                            if same { "yes" } else { "NO" },
                        );
                        if !same {
                            failed.push(format!(
                                "{real_name}: {} -> {}, default {default_before:?} -> {default_after:?}: {got:?}, a new device {want:?} (before: {settled:?})",
                                cables_named(from),
                                cables_named(to)
                            ));
                        }
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                }
            }
        }
        println!("{n} cases, {} differ", failed.len());
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn the_real_output_is_a_display_the_default_one_of_several() {
        let tv = |default| render_device("{tv}", "LG TV (NVIDIA High Definition Audio)", default);
        let monitor = |default| render_device("{mon}", "M28U (NVIDIA High Definition Audio)", default);
        let speakers = |default| render_device("{spk}", "Speakers (Realtek(R) Audio)", default);
        let vb = render_device("{vb}", "CABLE Input (VB-Audio Virtual Cable)", false);
        let id = |d: &[audio_capture::DeviceInfo]| real_output(d).map(|d| d.id.clone());
        assert_eq!(id(&[speakers(true), tv(false), monitor(false), vb.clone()]).as_deref(), Some("{tv}"));
        assert_eq!(id(&[speakers(false), tv(false), monitor(true), vb.clone()]).as_deref(), Some("{mon}"));
        assert_eq!(id(&[speakers(true), vb.clone()]).as_deref(), Some("{spk}"));
        assert_eq!(id(&[vb]), None);
    }

    #[test]
    fn another_devices_output_source_made_the_default_does_not_count() {
        // issue #86: one device's Output Source, made the Windows default
        // while it streams, took that cable from the other devices
        let devices = [
            render_device("{spk}", "Speakers (Realtek(R) Audio)", false),
            render_device("{hifi}", "Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)", true),
        ];
        let earfun = CoreProfile {
            name: "EarFun".into(),
            capture_mode: "virtual".into(),
            audio_device_id: "{hifi}".into(),
            ..CoreProfile::default()
        };
        let list = [earfun];
        let stream = |state| StreamStatus { state, profile: Some("EarFun".into()), ..StreamStatus::default() };
        assert_eq!(default_output_for_cables(&devices, &stream(StreamState::Streaming), &list), "");
        // Not streaming: the default is the user's
        assert_eq!(default_output_for_cables(&devices, &stream(StreamState::Idle), &list), "{hifi}");
        let loopback = CoreProfile { capture_mode: "loopback".into(), ..list[0].clone() };
        assert_eq!(default_output_for_cables(&devices, &stream(StreamState::Streaming), &[loopback]), "{hifi}");
        // An Output Device source is made the default as well (issue #86)
        let output = CoreProfile { capture_mode: "output".into(), ..list[0].clone() };
        assert_eq!(default_output_for_cables(&devices, &stream(StreamState::Streaming), &[output]), "");
    }

    #[test]
    fn switching_profiles_keeps_the_new_profile() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-switch-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let event = |st| state.on_service_event(ServiceEvent::State(st, kikulink_core::Msg::new("status.ready")));
        // stream.start of B while A streams: the core says Connecting (B),
        // then A's session ends (Idle) and B's starts
        *state.starting_profile.lock().unwrap() = Some("B".into());
        event(CoreStreamState::Idle);
        assert_eq!(state.snapshot().1.stream.profile, None);
        event(CoreStreamState::Connecting);
        assert_eq!(state.snapshot().1.stream.profile.as_deref(), Some("B"));
        event(CoreStreamState::Streaming);
        assert_eq!(state.snapshot().1.stream.profile.as_deref(), Some("B"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_microphone_that_opens_drops_why_it_did_not_before() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-micnote-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let say =
            |key| state.on_service_event(ServiceEvent::State(CoreStreamState::Streaming, kikulink_core::Msg::new(key)));
        let key = || state.snapshot().1.stream.message.key;
        let voice = |on: bool| {
            state.on_service_event(ServiceEvent::Voice(on.then(|| ipc::VoiceStatus {
                codec: "msbc".into(),
                link: "hfp".into(),
                rate: 16000,
                mic_device_id: "{other}".into(),
                frame_us: 0,
            })))
        };
        say("status.connected_fallback_developer");
        say("error.headset_mic_loop");
        assert_eq!(key(), "error.headset_mic_loop");
        // Closing changes nothing; another output that opens does
        voice(false);
        assert_eq!(key(), "error.headset_mic_loop");
        voice(true);
        assert_eq!(key(), "status.connected_fallback_developer");
        // A note over a note keeps the message from before both
        voice(false);
        say("error.headset_mic_loop");
        say("status.headset_mic_failed");
        voice(true);
        assert_eq!(key(), "status.connected_fallback_developer");
        // Another message in between: nothing of the old one comes back
        say("error.headset_mic_loop");
        say("status.reconnected");
        say("status.headset_mic_failed");
        voice(true);
        assert_eq!(key(), "status.reconnected");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SBC at 48 kHz under ABR (bitpool 19..53), 1011-byte payloads
    fn sbc_abr_info() -> ipc::StreamInfo {
        serde_json::from_value(serde_json::json!({
            "codec": "SBC", "bitrate_kbps": 357, "sample_rate": 48000, "channels": 2, "bits": 16,
            "source_sample_rate": 48000, "source_channels": 2, "source_bits": 32,
            "requested_codec": null, "requested_in_use": false, "abr": true,
            "details": {
                "mtu": 1011, "rtp": true, "media_header": 1, "frame_samples": 128,
                "frame_bytes": 119, "frames_per_packet": 8,
                "sbc": {
                    "channel_mode": "joint_stereo", "blocks": 16, "subbands": 8, "allocation": "loudness",
                    "bitpool": 53, "config_bitpool": [2, 53], "device": null, "abr_bitpool": [19, 53]
                },
                "aac": null
            }
        }))
        .unwrap()
    }

    #[test]
    fn naming_the_codec_an_auto_profile_streams_keeps_the_stream() {
        let before = CoreProfile { name: "WH | Auto".into(), codec: "auto".into(), ..CoreProfile::default() };
        let streaming =
            StreamStatus { state: StreamState::Streaming, info: Some(sbc_abr_info()), ..StreamStatus::default() };
        let named =
            CoreProfile { name: "WH | SBC".into(), codec: "sbc".into(), unlisted_options: true, ..before.clone() };
        assert!(codec_named_in_place(&streaming, Some(&before), &named));
        // Another codec than the one streaming, or other values: connect again
        let aac = CoreProfile { codec: "aac".into(), ..named.clone() };
        assert!(!codec_named_in_place(&streaming, Some(&before), &aac));
        let other = CoreProfile { quality: "sq".into(), ..named.clone() };
        assert!(!codec_named_in_place(&streaming, Some(&before), &other));
        // A codec already named, a fallback, no stream yet
        assert!(!codec_named_in_place(&streaming, Some(&named), &named));
        let mut fell_back = streaming.clone();
        fell_back.info.as_mut().unwrap().requested_codec = Some("LDAC".into());
        assert!(!codec_named_in_place(&fell_back, Some(&before), &named));
        let connecting = StreamStatus { state: StreamState::Connecting, ..streaming.clone() };
        assert!(!codec_named_in_place(&connecting, Some(&before), &named));
        assert!(!codec_named_in_place(&streaming, None, &named));
    }

    #[test]
    fn bitpools_change_in_place_within_the_range_of_the_link() {
        let before =
            CoreProfile { name: "WH".into(), codec: "sbc".into(), sbc_min_bitpool: 20, ..CoreProfile::default() };
        let mut info = sbc_abr_info();
        info.details.as_mut().unwrap().sbc.as_mut().unwrap().config_bitpool = Some((20, 53));
        let stream = |state| StreamStatus {
            state,
            profile: Some("WH".into()),
            info: Some(info.clone()),
            ..StreamStatus::default()
        };
        let streaming = stream(StreamState::Streaming);
        let with = |max, min| CoreProfile { sbc_bitpool: max, sbc_min_bitpool: min, ..before.clone() };
        assert!(bitpools_change_in_place(&streaming, Some(&before), &with(30, 20)));
        assert!(bitpools_change_in_place(&streaming, Some(&before), &with(0, 25)));
        // Below what the link was set up with
        assert!(!bitpools_change_in_place(&streaming, Some(&before), &with(30, 10)));
        assert!(!bitpools_change_in_place(&streaming, Some(&before), &with(15, 20)));
        assert!(!bitpools_change_in_place(&streaming, Some(&before), &with(30, 0)));
        // Above 53 and what the link was set up with (issue #839: settings
        // not held to the device's list): a new configuration
        assert!(!bitpools_change_in_place(&streaming, Some(&before), &with(120, 20)));
        let mut wide = info.clone();
        wide.details.as_mut().unwrap().sbc.as_mut().unwrap().config_bitpool = Some((20, 120));
        let streaming = StreamStatus { info: Some(wide), ..stream(StreamState::Streaming) };
        assert!(bitpools_change_in_place(&streaming, Some(&before), &with(100, 20)));
        assert!(!bitpools_change_in_place(&streaming, Some(&before), &with(150, 20)));
        // Anything else changes the link
        let rate = CoreProfile { sample_rate: 44100, ..with(30, 20) };
        assert!(!bitpools_change_in_place(&streaming, Some(&before), &rate));
        assert!(!bitpools_change_in_place(&stream(StreamState::Connecting), Some(&before), &with(30, 20)));
        assert!(!bitpools_change_in_place(&streaming, None, &with(30, 20)));
    }

    #[test]
    fn live_codec_values_go_into_the_stream_info() {
        let info = sbc_abr_info();
        let live = media_queue::LiveCodec { bitrate_kbps: 249, bitpool: 35, frame_bytes: 83 };
        let next = live_info(&info, live).unwrap();
        assert_eq!(next.bitrate_kbps, 249);
        let d = next.details.as_deref().unwrap();
        assert_eq!((d.frame_bytes, d.frames_per_packet), (Some(83), Some(12)));
        let s = d.sbc.as_ref().unwrap();
        assert_eq!((s.bitpool, s.abr_bitpool, s.config_bitpool), (35, Some((19, 53)), Some((2, 53))));
        // Nothing changed: nothing to send
        assert_eq!(live_info(&next, live), None);
        // At most 15 frames (the 4-bit count)
        let small = media_queue::LiveCodec { bitrate_kbps: 100, bitpool: 12, frame_bytes: 40 };
        assert_eq!(live_info(&info, small).unwrap().details.unwrap().frames_per_packet, Some(15));
        // Not under ABR, or LE Audio: left alone
        let fixed = ipc::StreamInfo { abr: false, ..info.clone() };
        assert_eq!(live_info(&fixed, live), None);
        // LDAC under ABR: the bit rate only
        let ldac = ipc::StreamInfo { codec: "LDAC".into(), details: None, ..info };
        assert_eq!(live_info(&ldac, live).map(|i| (i.bitrate_kbps, i.details)), Some((249, None)));
    }

    #[test]
    fn live_codec_updates_only_a_streaming_snapshot() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-live-{}", std::process::id()));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        let live = media_queue::LiveCodec { bitrate_kbps: 249, bitpool: 35, frame_bytes: 83 };
        let mut events = state.subscribe();
        // What was published since the last look. On a Mac the tray's menu
        // follows a state that changes it, as an event of its own.
        let mut published = || -> Vec<(u64, Arc<Event>)> {
            std::iter::from_fn(|| events.try_recv().ok())
                .filter(|(_, e)| !(cfg!(target_os = "macos") && matches!(**e, Event::TrayMenu(_))))
                .collect()
        };
        let set = |st: StreamState| {
            state.publish(Event::Stream(StreamStatus { state: st, info: Some(sbc_abr_info()), ..Default::default() }))
        };
        set(StreamState::Reconnecting);
        let _ = published();
        state.apply_live_codec(Some(live));
        assert!(published().is_empty());
        set(StreamState::Streaming);
        let _ = published();
        state.apply_live_codec(None);
        assert!(published().is_empty());
        let rev = state.snapshot().0;
        state.apply_live_codec(Some(live));
        let sent = published();
        let [(r, e)] = &sent[..] else { panic!("{sent:?}") };
        assert_eq!(*r, rev + 1);
        let Event::Stream(st) = &**e else { panic!("{e:?}") };
        assert_eq!(st.info.as_ref().map(|i| i.bitrate_kbps), Some(249));
        let now = state.snapshot().1;
        assert_eq!(now.stream.info.unwrap().details.unwrap().sbc.unwrap().bitpool, 35);
        // The clients' tray menu, which only a Mac has, tells the new rate too
        assert_eq!(now.tray_menu.map(|m| m.tooltip.contains("249 kbps")), cfg!(target_os = "macos").then_some(true));
        // The same again: no event
        state.apply_live_codec(Some(live));
        assert!(published().is_empty());
        // The bit rate lowered for a slow link: beside the one asked for
        state.apply_slow_link(Some(330));
        let sent = published();
        let [(_, e)] = &sent[..] else { panic!("{sent:?}") };
        let Event::Stream(st) = &**e else { panic!("{e:?}") };
        assert_eq!(st.slow_link, Some(330));
        state.apply_slow_link(Some(330));
        assert!(published().is_empty());
        state.apply_slow_link(None);
        assert_eq!(state.snapshot().1.stream.slow_link, None);
        let _ = published();
        // Not while the link is down
        set(StreamState::Reconnecting);
        let _ = published();
        state.apply_slow_link(Some(330));
        assert!(published().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_streams_are_built_as_profiles() {
        let r = custom_request(&custom("tone"), 679).unwrap();
        assert_eq!(r.device, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
        assert_eq!(r.codec, Some(codec::CodecKind::Ldac));
        assert_eq!(r.quality, codec::Quality::Standard);
        assert_eq!(r.source, SourceRequest::TestTone);
        assert_eq!(r.volume_sync, kikulink_core::VolumeSync::Off);
        assert!(!r.codec_fallback);
        assert_eq!(r.max_media_payload, 679);
        assert_eq!((r.sample_rate, r.bit_depth), (None, None));

        let mut c = custom("app");
        c.source_id = Some("Spotify.exe".into());
        c.sample_rate = Some(96000);
        c.bit_depth = Some(24);
        c.max_media_payload = Some(1023);
        c.codec = "auto".into();
        let r = custom_request(&c, 679).unwrap();
        assert_eq!(r.source, SourceRequest::Application { exe: "Spotify.exe".into() });
        assert_eq!((r.sample_rate, r.bit_depth, r.codec, r.max_media_payload), (Some(96000), Some(24), None, 1023));

        let mut v = custom("virtual");
        v.source_id = Some("{dev}".into());
        v.source_name = Some("CABLE Input".into());
        let r = custom_request(&v, 679).unwrap();
        assert_eq!(
            r.source,
            SourceRequest::VirtualDevice { id: "{dev}".into(), name: "CABLE Input".into(), auto_switch: false }
        );
        assert_eq!(custom_request(&custom("loopback"), 679).unwrap().source, SourceRequest::SystemLoopback);
    }

    #[test]
    fn bad_custom_streams_are_refused() {
        assert_eq!(custom_request(&custom("radio"), 679).unwrap_err().code, "stream.bad_source");
        let mut c = custom("tone");
        c.codec = "mp3".into();
        assert_eq!(custom_request(&c, 679).unwrap_err().code, "stream.bad_codec");
        c.codec = "sbc".into();
        c.device = "not an address".into();
        assert_eq!(custom_request(&c, 679).unwrap_err().code, "profile.invalid_address");
    }

    #[test]
    fn receiver_types_convert_field_for_field() {
        let line = concat!(
            r#"{"type":"stats","version":1,"connected":true,"streaming":true,"device":"AA:BB:CC:DD:EE:FF","#,
            r#""buffer_target_ms":200,"mtu":1005,"codecs":["SBC","LDAC"],"rssi":-3,"tx_power":4,"rssi_note":"","#,
            r#""afh_channels":40,"stream":{"id":2,"codec":"LDAC","config":"LDAC 96 kHz","decoding":true,"#,
            r#""packets":100,"bytes":100000,"frames":400,"lost":1,"late":2,"ts_errors":3,"frame_errors":4,"#,
            r#""decode_errors":5,"underruns":6,"overflows":7,"pauses":8,"idle":false,"audio_ms":1000.5,"#,
            r#""underrun_ms":12.5,"overflow_ms":1.5,"max_gap_ms":30.0,"jitter_ms":2.5,"buffer_ms":180.0,"#,
            r#""interval":{"packets":120,"bytes":120000,"max_gap_ms":20.0}}}"#
        );
        let core = receiver::parse_stats(line).expect("a stats line");
        let ipc: ipc::ReceiverStats = convert(&core).expect("converts");
        // Every field arrives: both give the same JSON
        assert_eq!(json(&ipc), json(&core));
        assert_eq!(ipc.stream.as_ref().map(|s| (s.decode_errors, s.interval_bytes)), Some((5, 120000)));

        let info = receiver::ReceiverInfo {
            ip: "192.168.1.5".into(),
            port: 51201,
            host: "sink".into(),
            bt_address: "00:11:22:33:44:55".into(),
            bt_name: "hci0".into(),
            codecs: vec!["SBC".into()],
            mtu: 895,
            buffer_ms: 200,
        };
        let i: ipc::ReceiverInfo = convert(&info).expect("converts");
        assert_eq!(json(&i), json(&info));
    }

    #[test]
    fn link_details_to_the_protocol() {
        let mut d = media_queue::LinkDetails::default();
        assert_eq!((remote_chip(&d), link_details(&d)), (None, None));
        d.remote_version = Some(media_queue::RemoteVersion { lmp_version: 12, company_id: 0x7777, lmp_subversion: 3 });
        let chip = remote_chip(&d).unwrap();
        // An unlisted maker shows as its ID
        assert_eq!((chip.company.as_deref(), chip.version.as_deref()), (Some("0x7777"), Some("5.3")));
        assert!(chip.features.is_none());
        d.remote_features = Some(media_queue::RemoteFeatures([0x03, 0, 0, 0x02, 0x80, 0x01, 0, 0]));
        assert_eq!(remote_chip(&d).unwrap().features.unwrap().largest_packet, "2-DH5");
        // The maker its Device ID record gives, once read
        assert_eq!(remote_chip(&d).unwrap().device_id, None);
        d.device_id = Some(bt_api::DeviceId { source: 1, vendor: 0x0094, product: 0x0107 });
        assert_eq!(remote_chip(&d).unwrap().device_id.as_deref(), Some("Airoha (0x0094), product 0x0107, chip maker"));
        let only_id = media_queue::LinkDetails { device_id: d.device_id, ..Default::default() };
        assert!(remote_chip(&only_id).is_some_and(|c| c.company.is_none() && c.device_id.is_some()));
        d.central = Some(true);
        d.mode = Some(media_queue::LinkMode::Sniff);
        d.sniff_interval_slots = Some(80);
        d.supervision_timeout_slots = Some(8000);
        let l = link_details(&d).unwrap();
        assert_eq!((l.role, l.mode), (Some(ipc::LinkRole::Central), Some(ipc::LinkMode::Sniff)));
        assert_eq!((l.sniff_interval_ms, l.supervision_timeout_ms), (Some(50.0), Some(5000.0)));
        // The controller does not answer: no counts either
        assert_eq!((l.failed_contacts, l.failed_contacts_stream, l.link_quality), (None, None, None));
    }

    #[test]
    fn link_totals_since_the_stream_started() {
        let s = LinkStats::default();
        let r = Ordering::Relaxed;
        s.packets_sent.store(10, r);
        s.queue_drops.store(1, r);
        s.send_errors.store(2, r);
        s.start_packets.store(4, r);
        s.start_dropped.store(1, r);
        s.stream_starts.store(1, r);
        let (total, start, starts) = link_totals(&s);
        assert_eq!(starts, 1);
        assert_eq!(total.dropped, 3);
        let since = total.since(&start);
        assert_eq!((since.packets, since.dropped), (6, 2));
    }

    #[test]
    fn autostart_follows_both_settings() {
        crate::os::install();
        let off = CoreSettings::default();
        let on = CoreSettings { start_with_windows: true, ..CoreSettings::default() };
        let on_min = CoreSettings { start_minimized: true, ..on.clone() };
        assert!(autostart_changed(&off, &on));
        assert!(autostart_changed(&on, &on_min));
        assert!(!autostart_changed(&on, &on));
        // Minimized alone does not matter while autostart is off
        assert!(!autostart_changed(&off, &CoreSettings { start_minimized: true, ..off.clone() }));
        assert_eq!(autostart_args(true), if cfg!(target_os = "linux") { "--tray" } else { "--background" });
        assert_eq!(autostart_args(false), "");
    }

    #[cfg(windows)]
    #[test]
    fn autostart_fix_takes_over_v1_and_leaves_other_programs_alone() {
        use AutostartFix::{Keep, Remove, Write};
        let present = |p: &std::path::Path| {
            [r"C:\A2DP-Windows-Bridge\build\dist\A2DPWB.exe", r"C:\Program Files\KikuLink\kikulink-core.exe"]
                .contains(&p.to_str().unwrap())
        };
        let fix = |current, enabled| autostart_fix(current, enabled, true, present);
        // Missing or empty: written when on
        assert_eq!(fix(None, true), Write);
        assert_eq!(fix(Some(""), true), Write);
        assert_eq!(fix(None, false), Keep);
        // A copy of the core that is gone (moved or uninstalled): written
        assert_eq!(fix(Some(r#""D:\old\kikulink-core.exe" --background"#), true), Write);
        assert_eq!(fix(Some(r#""D:\old\KikuLink-Core.EXE""#), true), Write);
        // Another existing copy of v2: kept (a test build must not take it)
        assert_eq!(fix(Some(r#""C:\Program Files\KikuLink\kikulink-core.exe""#), true), Keep);
        assert_eq!(fix(Some(r#""C:\Program Files\KikuLink\kikulink-core.exe""#), false), Keep);
        // v1, existing or not: taken over as by an update
        let v1 = r#""C:\A2DP-Windows-Bridge\build\dist\A2DPWB.exe" --minimized"#;
        assert_eq!(fix(Some(v1), true), Write);
        assert_eq!(fix(Some(v1), false), Remove);
        assert_eq!(fix(Some(r#""E:\gone\A2DPWB.exe""#), true), Write);
        assert_eq!(fix(Some(r"E:\v1\a2dpwb.EXE --minimized"), false), Remove);
        // ... but not by a development instance
        assert_eq!(autostart_fix(Some(v1), true, false, present), Keep);
        assert_eq!(autostart_fix(Some(v1), false, false, present), Keep);
        // Any other program: kept
        assert_eq!(fix(Some(r"C:\Tools\other.exe /x"), true), Keep);
        assert_eq!(fix(Some(r"C:\Tools\other.exe /x"), false), Keep);
    }

    #[cfg(windows)]
    #[test]
    fn autostart_takes_over_the_old_value_of_a_core_or_v1() {
        use AutostartFix::{Keep, Remove, Write};
        let installed = r#""C:\Program Files\KikuLink\kikulink-core.exe" --background"#;
        let present = |p: &std::path::Path| p.to_str() == Some(r"C:\Program Files\KikuLink\kikulink-core.exe");
        let plan = |ours, old, enabled| autostart_plan(ours, old, enabled, true, present);
        let p = |ours, remove_old| AutostartPlan { ours, remove_old };
        let old_core = r#""C:\Users\u\AppData\Local\Programs\A2DP Windows Bridge\a2dpwb-core.exe" --background"#;
        // 2.0.x's entry: ours written, the old one removed
        assert_eq!(plan(None, Some(old_core), true), p(Write, true));
        assert_eq!(plan(Some(""), Some(r"D:\x\A2DPWB-Core.EXE"), true), p(Write, true));
        // ... also over a gone copy of ours
        assert_eq!(plan(Some(r#""D:\gone\kikulink-core.exe""#), Some(old_core), true), p(Write, true));
        // ... ours already names an existing core: kept, the old one removed
        assert_eq!(plan(Some(installed), Some(old_core), true), p(Keep, true));
        // An old value naming a kikulink-core.exe (any folder)
        assert_eq!(plan(None, Some(r#""E:\bc\kikulink-core.exe""#), true), p(Write, true));
        // Off: the old one removed, ours as the setting says
        assert_eq!(plan(None, Some(old_core), false), p(Keep, true));
        assert_eq!(plan(Some(installed), Some(old_core), false), p(Keep, true));
        // v1 under the old name: taken over as before the rename
        let v1 = r#""C:\A2DP-Windows-Bridge\build\dist\A2DPWB.exe" --minimized"#;
        assert_eq!(plan(None, Some(v1), true), p(Write, true));
        assert_eq!(plan(None, Some(v1), false), p(Keep, true));
        assert_eq!(plan(Some(v1), None, false), p(Remove, false));
        // Any other program under the old name: never removed
        assert_eq!(plan(None, Some(r"C:\Tools\other.exe /x"), true), p(Write, false));
        assert_eq!(plan(None, Some(r"C:\Tools\other.exe /x"), false), p(Keep, false));
        assert_eq!(plan(Some(installed), Some(r"C:\Tools\a2dpwb-core.exe.bak"), true), p(Keep, false));
        // Another program under our name: neither touched
        assert_eq!(plan(Some(r"C:\Tools\other.exe"), Some(old_core), true), p(Keep, false));
        // No old value
        assert_eq!(plan(Some(installed), None, true), p(Keep, false));
        assert_eq!(plan(None, None, true), p(Write, false));
        // A development instance leaves the old value alone
        assert_eq!(autostart_plan(None, Some(old_core), true, false, present), p(Write, false));
        assert_eq!(autostart_plan(None, Some(v1), false, false, present), p(Keep, false));
    }

    #[test]
    fn chip_changes_need_new_firmware() {
        crate::os::install();
        let a = CoreSettings::default();
        assert!(!chip_changed(&a, &a.clone()));
        assert!(chip_changed(&a, &CoreSettings { bt_chip_pid: 0x8771, ..a.clone() }));
        assert!(chip_changed(&a, &CoreSettings { bt_chip_fw_stem: "rtl8761bu".into(), ..a.clone() }));
        assert!(chip_changed(&a, &CoreSettings { realtek_custom_firmware: true, ..a.clone() }));
        assert!(chip_changed(&a, &CoreSettings { adapter_id: "USB\\VID_8087&PID_0033\\1".into(), ..a.clone() }));
        assert!(chip_changed(&a, &CoreSettings { adapter_way: "system".into(), ..a.clone() }));
    }

    #[test]
    fn with_a_main_speaker_the_volumes_stay_within_1_to_99_percent() {
        // An explicit 0 (muted) is left alone; a non-zero level is kept inside
        // 1..99 % so the speakers never sit stuck at 0 or 100 %
        assert_eq!(classic_in_range(0, true), 0);
        assert_eq!(classic_in_range(1, true), 1);
        assert_eq!(classic_in_range(127, true), 126);
        assert_eq!(classic_in_range(64, true), 64);
        assert_eq!(classic_in_range(0, false), 0);
        assert_eq!(classic_in_range(127, false), 127);
    }

    #[test]
    fn a_speakers_rounding_is_not_taken_as_a_volume_change() {
        let t0 = Instant::now();
        let later = t0 + CLASSIC_VOLUME_QUIET;
        let watched = [None, Some(0)];
        let mut w = ClassicVolumes::default();
        // The slider set all to 100, the front left one stands at 96
        for i in 0..4 {
            w.set(i, 100, t0);
        }
        let now = [Some(96), Some(100), Some(100), Some(100)];
        assert_eq!(w.read(now, watched, t0), None);
        assert_eq!(w.read(now, watched, later), None);
        // From there its own changes move the others, also small ones
        assert_eq!(w.read([Some(92), Some(100), Some(100), Some(100)], watched, later), Some((0, -4)));
        // Another speaker's do not, unless it is the main one
        let now = [Some(92), Some(80), Some(100), Some(100)];
        assert_eq!(w.read(now, watched, later), None);
        let now = [Some(92), Some(90), Some(100), Some(100)];
        assert_eq!(w.read(now, [Some(1), Some(0)], later), Some((1, 10)));
    }

    #[test]
    fn speakers_taken_down_to_the_limit_do_not_move_the_others() {
        let t0 = Instant::now();
        let later = t0 + CLASSIC_VOLUME_QUIET;
        let watched = [Some(1), Some(0)];
        let mut w = ClassicVolumes { master: Some(100), ..Default::default() };
        let loud = [Some(100), Some(40), Some(20), None];
        assert_eq!(w.hold(loud, 127, t0), loud);
        assert_eq!(w.read(loud, watched, t0), None);
        // The limit drops: the loud ones are on their way down, and so are
        // the four together; one under it stays
        let now = w.hold(loud, 25, t0);
        assert_eq!((now, w.master), ([Some(25), Some(25), Some(20), None], Some(25)));
        assert_eq!(w.read(now, watched, t0), None);
        // Each there, one rounding it
        let now = w.hold([Some(24), Some(25), Some(20), None], 25, later);
        assert_eq!(w.read(now, watched, later), None);
        // Turned down on the main speaker: the others follow as ever
        let now = w.hold([Some(24), Some(15), Some(20), None], 25, later);
        assert_eq!(w.read(now, watched, later), Some((1, -10)));
        // Turned up past the limit there: held, not followed
        let now = w.hold([Some(24), Some(60), Some(20), None], 25, later);
        assert_eq!(w.read(now, watched, later), None);
        // No limit again: nothing goes up
        let now = w.hold([Some(24), Some(25), Some(20), None], 127, later + CLASSIC_VOLUME_QUIET);
        assert_eq!((w.read(now, watched, later + CLASSIC_VOLUME_QUIET), w.master), (None, Some(25)));
    }

    #[test]
    fn a_large_change_just_after_a_set_volume_is_still_followed() {
        let t0 = Instant::now();
        let mut w = ClassicVolumes::default();
        w.set(0, 100, t0);
        let now = [Some(60), None, None, None];
        assert_eq!(w.read(now, [None, Some(0)], t0 + CLASSIC_VOLUME_QUIET), Some((0, -40)));
    }

    #[test]
    fn each_pairs_delays_follow_its_kind_and_shift() {
        let config =
            ipc::ClassicConfig { rear_stereo: true, rear_shift_us: 0, front_shift_us: 3_000, ..Default::default() };
        // The rear's left out by 80.8 ms though its shift is 0; the fronts
        // (two speakers) shift in More headphones, not here
        let mut d = vec![0.0, 5.0, 63.5, 144.3];
        assert!(classic_pair_delays(&mut d, &config));
        assert_eq!(d, vec![0.0, 0.0, 63.5, 63.5]);
        let config = ipc::ClassicConfig { rear_stereo: true, rear_shift_us: 2_500, ..Default::default() };
        assert!(classic_pair_delays(&mut d, &config));
        assert_eq!(d, vec![0.0, 0.0, 66.0, 63.5]);
        assert!(!classic_pair_delays(&mut d, &config));
    }

    #[test]
    fn a_stereo_sides_shift_delays_its_later_channel_in_the_mixer() {
        // Positive: the right channel heard later, so the left one waits
        assert_eq!(shift_delays(2_500), [2.5, 0.0]);
        assert_eq!(shift_delays(-1_000), [0.0, 1.0]);
        assert_eq!(shift_delays(0), [0.0, 0.0]);
    }

    #[test]
    fn a_stereo_devices_channels_are_its_volume_and_the_quieter_one_turned_down() {
        let (device, db) = stereo_split([100, 90]);
        assert_eq!(device, 100);
        assert_eq!(db[0], 0.0);
        assert!((db[1] + 4.0).abs() < 1e-4);
        assert_eq!(stereo_channels(device, db), [100, 90]);
        // The device turned down: both channels follow, their difference kept
        assert_eq!(stereo_channels(80, db), [80, 70]);
        assert_eq!(stereo_channels(5, db), [5, 0]);
    }

    #[test]
    fn the_calibration_turns_the_louder_speakers_down_roughly() {
        // 18 dB louder: 45 steps down; close ones are left; never to 0
        assert_eq!(calibration_volume(100, -18.0), Some(55));
        assert_eq!(calibration_volume(100, -1.0), None);
        assert_eq!(calibration_volume(10, -30.0), Some(1));
        assert_eq!(calibration_volume(1, -30.0), None);
    }

    #[test]
    fn the_tray_battery_needs_its_developer_switch() {
        crate::os::install();
        // Off by default (issue #807): the icon stays the app's own
        let mut c = CoreSettings::default();
        assert!(!c.dev_features.tray_battery);
        assert_eq!(tray_battery(Some(55), true, &test_ipc_settings(&c)), None);
        // The switch counts only in developer mode
        c.dev_features.tray_battery = true;
        assert_eq!(tray_battery(Some(55), true, &test_ipc_settings(&c)), None);
        c.debug_mode = true;
        assert_eq!(tray_battery(Some(55), true, &test_ipc_settings(&c)), Some(55));
        // Not while idle, nor without a report
        assert_eq!(tray_battery(Some(55), false, &test_ipc_settings(&c)), None);
        assert_eq!(tray_battery(None, true, &test_ipc_settings(&c)), None);
        // Only shows: no administrator needed to change it
        let base = CoreSettings::default();
        assert_eq!(stream_only_dev(&base, c.clone()).dev_features, base.dev_features);
    }

    #[test]
    fn vendors_get_their_notes() {
        assert_eq!(vendor_note(ChipVendor::Intel, 0x8087, 0x0033).unwrap().key, "firmware.vendor_intel");
        // Qualcomm: ROME and WCN6855 have a loader, the others none (QCA6290)
        assert_eq!(vendor_note(ChipVendor::Qualcomm, 0x0CF3, 0xE300).unwrap().key, "firmware.vendor_qualcomm");
        assert_eq!(vendor_note(ChipVendor::Qualcomm, 0x0489, 0xE0C7).unwrap().key, "firmware.vendor_qualcomm");
        assert_eq!(vendor_note(ChipVendor::Qualcomm, 0x0CF3, 0xE400).unwrap().key, "firmware.vendor_unsupported");
        // MediaTek: the MT79xx, the MT7927 and the MT7663 have a loader, the
        // others none (MT7630)
        assert_eq!(vendor_note(ChipVendor::MediaTek, 0x0E8D, 0x7925).unwrap().key, "firmware.vendor_mediatek");
        assert_eq!(vendor_note(ChipVendor::MediaTek, 0x0E8D, 0x0608).unwrap().key, "firmware.vendor_mediatek");
        assert_eq!(vendor_note(ChipVendor::MediaTek, 0x0E8D, 0x7927).unwrap().key, "firmware.vendor_mediatek");
        assert_eq!(vendor_note(ChipVendor::MediaTek, 0x0E8D, 0x7630).unwrap().key, "firmware.vendor_unsupported");
        assert!(vendor_note(ChipVendor::Realtek, 0x0BDA, 0x8771).is_none());
        // Realtek chips whose firmware comes from Realtek's Windows driver
        assert_eq!(vendor_note(ChipVendor::Realtek, 0x0BDA, 0xB853).unwrap().key, "firmware.vendor_realtek_driver");
        assert_eq!(
            vendor_note(ChipVendor::Realtek, 0x0BDA, 0xB892).unwrap().key,
            "firmware.vendor_realtek_driver_other"
        );
        assert_eq!(
            vendor_note(ChipVendor::Realtek, 0x13D3, 0x3618).unwrap().key,
            "firmware.vendor_realtek_driver_other"
        );
        // RTL8761C: built-in firmware; RTL8922D: no loader yet
        assert_eq!(vendor_note(ChipVendor::Realtek, 0x0B05, 0x1BF6).unwrap().key, "firmware.vendor_realtek_builtin");
        assert_eq!(vendor_note(ChipVendor::Realtek, 0x0BDA, 0x88F1).unwrap().key, "firmware.vendor_unsupported");
        // ROM dongles and Wi-Fi-loaded combos: a note, never "unsupported"
        assert_eq!(vendor_note(ChipVendor::Barrot, 0x33FA, 0x0010).unwrap().key, "firmware.vendor_barrot");
        assert_eq!(vendor_note(ChipVendor::Marvell, 0x1286, 0x204C).unwrap().key, "firmware.vendor_marvell");
        assert_eq!(vendor_note(ChipVendor::Actions, 0x10D7, 0xB012).unwrap().key, "firmware.vendor_actions");
    }

    #[test]
    fn an_earbud_lists_the_other_addresses_of_its_set() {
        let dir = std::env::temp_dir().join(format!("kikulink-state-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        devices::save(&dir, "C0:00:00:00:00:01", "Buds").unwrap();
        devices::save_le(&dir, "C0:00:00:00:00:01", "Buds").unwrap();
        le_sets::remember(&dir, &["C0:00:00:00:00:01".into(), "C0:00:00:00:00:02".into()], &[]).unwrap();
        let list = saved_devices(&dir, &[], &BTreeMap::new());
        // Its classic side has the one address
        assert!(!list[0].le_audio && list[0].set_addresses.is_empty());
        assert!(list[1].le_audio);
        assert_eq!(list[1].set_addresses, ["C0:00:00:00:00:02"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn devices_carry_their_codecs() {
        let dir = std::env::temp_dir().join(format!("kikulink-state-dev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        devices::save(&dir, "AA:BB:CC:DD:EE:FF", "Phones").unwrap();
        let scanned = vec![Device {
            address: "11:22:33:44:55:66".into(),
            name: "Speaker".into(),
            saved: false,
            audio: true,
            rssi: Some(-60),
            codecs: Vec::new(),
            sbc: None,
            codec_caps: Vec::new(),
            le_presets: Vec::new(),
            le_mic_presets: Vec::new(),
            codecs_on_request: Vec::new(),
            codecs_assumed: Vec::new(),
            le_audio: false,
            le_audio_set: false,
            hid_le: None,
            hearing_aid: false,
            set_addresses: Vec::new(),
        }];
        let mut codecs = BTreeMap::new();
        let sbc = kikulink_core::SbcDeviceCaps {
            sample_rates: vec![44100, 48000],
            channel_modes: vec!["joint_stereo".into()],
            blocks: vec![8, 16],
            subbands: vec![8],
            allocations: vec!["loudness".into()],
            min_bitpool: 2,
            max_bitpool: 53,
        };
        codecs.insert(
            "AA:BB:CC:DD:EE:FF".to_string(),
            kikulink_core::KnownCodecs {
                keys: vec!["sbc".to_string(), "ldac".to_string()],
                sbc: Some(sbc),
                caps: vec![kikulink_core::CodecDeviceCaps {
                    codec: "ldac".into(),
                    sample_rates: vec![44100, 48000],
                    ..Default::default()
                }],
                hi_res_asked: false,
                le_audio_asked: false,
                le_gatt: None,
                vendor: None,
                other_maker: false,
                probed: None,
                assumed: Vec::new(),
                switch_asked: Vec::new(),
            },
        );
        let list = saved_devices(&dir, &scanned, &codecs);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].codecs, ["sbc", "ldac"]);
        // What its SBC endpoint offered, for the profile editor
        assert_eq!(list[0].sbc.as_ref().map(|s| s.blocks.clone()), Some(vec![8, 16]));
        // And what each codec lists, for the codec settings (issue #86)
        assert_eq!(list[0].codec_caps.len(), 1);
        assert_eq!(
            (list[0].codec_caps[0].codec.as_str(), list[0].codec_caps[0].sample_rates.clone()),
            ("ldac", vec![44100, 48000])
        );
        assert!(list[1].sbc.is_none());
        assert!(list[0].saved && !list[1].saved && list[1].codecs.is_empty());
        assert!(list[0].codecs_on_request.is_empty());
        // A name never tells the vendor
        devices::save(&dir, "AA:BB:CC:DD:EE:FF", "HUAWEI FreeBuds Pro 4").unwrap();
        assert!(saved_devices(&dir, &scanned, &codecs)[0].codecs_on_request.is_empty());
        // Huawei earbuds list LDAC only once it is asked for (issue #30)
        codecs.get_mut("AA:BB:CC:DD:EE:FF").unwrap().vendor = Some("huawei".into());
        let list = saved_devices(&dir, &scanned, &codecs);
        assert_eq!(list[0].codecs_on_request, ["ldac"]);
        // A codec it streamed with unlisted is among its codecs, marked
        let c = codecs.get_mut("AA:BB:CC:DD:EE:FF").unwrap();
        c.keys = vec!["sbc".into(), "aac".into()];
        c.assumed = vec!["ldac".into()];
        let list = saved_devices(&dir, &scanned, &codecs);
        assert_eq!(list[0].codecs, ["sbc", "aac", "ldac"]);
        assert_eq!(list[0].codecs_assumed, ["ldac"]);
        // Listed again (another connection mode): no switch, mark kept
        let c = codecs.get_mut("AA:BB:CC:DD:EE:FF").unwrap();
        c.keys = vec!["sbc".into(), "aac".into(), "ldac".into()];
        let list = saved_devices(&dir, &scanned, &codecs);
        assert_eq!(list[0].codecs, ["sbc", "aac", "ldac"]);
        assert!(list[0].codecs_assumed.is_empty());
        assert_eq!(codecs["AA:BB:CC:DD:EE:FF"].assumed, ["ldac"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn battery_low_balloon_once_per_connection() {
        let t0 = Instant::now();
        let mut b = BatteryAlerts::default();
        let alerts: Vec<bool> = [50, 30, 20, 19, 15, 10, 22, 18, 25, 19, 5]
            .into_iter()
            .map(|v| b.report(v, false, 20, 0, t0) == BatteryAlert::Low)
            .collect();
        // Below 20 once; back at 22 is not enough, 25 rearms it
        assert_eq!(alerts, [false, false, false, true, false, false, false, false, false, true, false]);
        // A connection that starts low warns at its first report
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(12, false, 20, 0, t0), BatteryAlert::Low);
        assert_eq!(b.report(11, false, 20, 0, t0), BatteryAlert::None);
        // Below 5 %: 10 is not low; 0 never warns
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(10, false, 5, 0, t0), BatteryAlert::None);
        assert_eq!(b.report(4, false, 5, 0, t0), BatteryAlert::Low);
        let mut b = BatteryAlerts::default();
        assert_eq!(b.report(0, false, 0, 0, t0), BatteryAlert::None);
    }

    #[test]
    fn codec_order_is_stored_with_known_keys_once() {
        let ui =
            to_ipc_profile(&CoreProfile { device_address: "C0:11:22:33:44:55".into(), ..CoreProfile::default() }, 679);
        assert!(ui.codec_order.is_empty());
        let order = ["SBCXQ", "nope", "faststream", "sbcxq", "aac"].map(String::from).to_vec();
        let merged = merge_profile(None, &Profile { codec_order: order, ..ui });
        assert_eq!(merged.codec_order, ["sbcxq", "faststream", "aac"]);
        assert_eq!(to_ipc_profile(&merged, 679).codec_order, merged.codec_order);
        // aptX Adaptive LL's card keeps its place (issue #86)
        let ui = to_ipc_profile(&merged, 679);
        let order = ["aac", "AptxAdLL", "aptxad"].map(String::from).to_vec();
        assert_eq!(
            merge_profile(None, &Profile { codec_order: order, ..ui }).codec_order,
            ["aac", "aptxadll", "aptxad"]
        );
    }

    /// The playback EQ goes through the UI and back as saved, and a save
    /// that changes only it keeps the stream going
    #[test]
    fn media_eq_is_saved_and_changes_in_place() {
        let base =
            CoreProfile { name: "WH".into(), device_address: "C0:11:22:33:44:55".into(), ..CoreProfile::default() };
        let ui = to_ipc_profile(&base, 679);
        assert_eq!(ui.media_eq, ipc::MediaEq::default());
        let eq = ipc::MediaEq {
            enabled: true,
            bands: vec![ipc::EqPoint { frequency: 120.0, gain: 3.5, q: 0.9, band_type: ipc::EqBandType::LowShelf }],
        };
        let merged = merge_profile(Some(&base), &Profile { media_eq: eq.clone(), ..ui });
        assert_eq!(to_ipc_profile(&merged, 679).media_eq, eq);
        // As saved before from the UI: the EQ alone differs
        let before = merge_profile(Some(&base), &to_ipc_profile(&base, 679));
        assert!(before.only_media_eq_differs(&merged));
    }

    #[test]
    fn aptx_adaptive_and_its_ll_card_keep_their_own_settings() {
        // issue #86: aptX Adaptive's settings were dropped while its LL card
        // was chosen (both are codec "aptxad"), and came back as LL's
        let ad = profiles::CodecValues { sample_rate: 96000, abr: true, ..profiles::CodecValues::default() };
        let ll =
            profiles::CodecValues { quality: "ll".into(), unlisted_options: true, ..profiles::CodecValues::default() };
        let core = CoreProfile {
            device_address: "C0:11:22:33:44:55".into(),
            codec: "aptxad".into(),
            quality: "ll".into(),
            sample_rate: 48000,
            codec_settings: BTreeMap::from([("aptxad".to_string(), ad.clone())]),
            ..CoreProfile::default()
        };
        // LL chosen: aptX Adaptive's own stay
        let saved = merge_profile(None, &to_ipc_profile(&core, 679));
        assert_eq!(saved.codec_settings.get("aptxad"), Some(&ad));
        assert_eq!((saved.quality.as_str(), saved.sample_rate), ("ll", 48000));
        // aptX Adaptive chosen: LL's stay, a stale copy of aptX Adaptive's goes
        let back = CoreProfile {
            quality: "hq".into(),
            sample_rate: 96000,
            abr: true,
            codec_settings: BTreeMap::from([("aptxad".to_string(), ad.clone()), ("aptxadll".to_string(), ll.clone())]),
            ..core
        };
        let saved = merge_profile(None, &to_ipc_profile(&back, 679));
        assert_eq!(saved.codec_settings.get("aptxadll"), Some(&ll));
        assert!(!saved.codec_settings.contains_key("aptxad"));
        // Each streams its own
        let r = saved.to_request(679).unwrap();
        assert_eq!((r.quality, r.sample_rate, r.abr), (codec::Quality::High, Some(96000), true));
    }

    #[test]
    fn le_audio_profiles_and_settings_map_both_ways() {
        crate::os::install();
        let core = CoreProfile {
            name: "Buds LE Audio".into(),
            device_address: "C0:11:22:33:44:55".into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        let ui = to_ipc_profile(&core, 679);
        assert!(ui.le_audio);
        assert!(merge_profile(None, &ui).le_audio);
        // The UI turns it off: the stored profile follows
        let classic = Profile { le_audio: false, ..ui };
        assert!(!merge_profile(Some(&core), &classic).le_audio);
        // Headset mode and its output, both ways
        assert!(classic.headset_mic == "off" && classic.mic_device_id.is_empty());
        let mic = Profile {
            headset_mic: "auto".into(),
            mic_device_id: "{cable}".into(),
            mic_device_name: "CABLE Input".into(),
            ..classic
        };
        let stored = merge_profile(Some(&core), &mic);
        assert_eq!(stored.headset_mic_mode(), HeadsetMic::Auto);
        // Anything else from the UI is stored as off
        let odd = Profile { headset_mic: "maybe".into(), ..mic.clone() };
        assert_eq!(merge_profile(Some(&core), &odd).headset_mic, "off");
        assert_eq!((stored.mic_device_id.as_str(), stored.mic_device_name.as_str()), ("{cable}", "CABLE Input"));
        assert_eq!(to_ipc_profile(&stored, 679), mic);

        // New settings: Both modes, GMAP low latency off, fast realign on
        assert_eq!(to_ipc_settings(&CoreSettings::default()).le_mode, "both");
        let base = CoreSettings { le_mode: "classic".into(), le_audio_experimental: false, ..CoreSettings::default() };
        let ui = to_ipc_settings(&base);
        assert!(!ui.le_audio_experimental && !ui.le_audio_low_latency);
        assert!(ui.le_fast_realign);
        let on = Settings { le_audio_experimental: true, le_audio_low_latency: true, le_fast_realign: true, ..ui };
        let merged = merge_settings(&base, &on);
        assert!(merged.le_audio_experimental && merged.le_audio_low_latency);
        assert!(merged.le_fast_realign);
        let realign_off = Settings { le_fast_realign: false, ..on.clone() };
        let realign_off = merge_settings(&merged, &realign_off);
        assert!(!realign_off.le_fast_realign);
        assert!(!to_ipc_settings(&realign_off).le_fast_realign);
        // Always Both: a mode or the flag from a client is not taken
        assert_eq!(merged.le_mode, "both");
        let off = Settings { le_mode: "classic".into(), le_audio_experimental: false, ..on.clone() };
        let merged = merge_settings(&merged, &off);
        assert!(merged.le_mode == "both" && merged.le_audio_experimental);

        // The output mute: off by default
        assert!(!to_ipc_settings(&base).mute_output);
        let mute = Settings { mute_output: true, ..on.clone() };
        assert!(merge_settings(&base, &mute).mute_output);

        // Windows Volume Sync for every device: on by default
        assert!(to_ipc_settings(&base).volume_sync);
        let no_sync = Settings { volume_sync: false, le_mode: "both".into(), ..on };
        let merged = merge_settings(&base, &no_sync);
        assert!(!merged.volume_sync);
        assert_eq!(to_ipc_settings(&merged), no_sync);
    }

    #[test]
    fn volume_sync_for_every_device_overrides_the_profiles() {
        let dev = || VolumeSync::Device("{0.0.0.00000000}.{x}".into());
        // Off for every device: no profile syncs
        for p in [VolumeSync::Auto, VolumeSync::Off, dev()] {
            assert_eq!(effective_volume_sync(false, p), VolumeSync::Off);
        }
        // On: neither a profile's old "off" nor a device it followed counts
        for p in [VolumeSync::Auto, VolumeSync::Off, dev()] {
            assert_eq!(effective_volume_sync(true, p), VolumeSync::Auto);
        }
    }

    #[test]
    fn le_audio_devices_are_their_own_entries() {
        let dir = std::env::temp_dir().join(format!("kikulink-state-le-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A dual-mode headset saved as both kinds
        devices::save(&dir, "AA:BB:CC:DD:EE:FF", "Phones").unwrap();
        devices::save_le(&dir, "AA:BB:CC:DD:EE:FF", "Phones LE").unwrap();
        let scan = [
            ScannedDevice {
                address: "AA:BB:CC:DD:EE:FF".into(),
                name: "Phones".into(),
                rssi: -50,
                class_of_device: 0x240404,
                audio: true,
                le_audio: false,
                le_audio_set: false,
                hid_le: None,
                hearing_aid: false,
            },
            ScannedDevice {
                address: "AA:BB:CC:DD:EE:FF".into(),
                name: "Phones".into(),
                rssi: -55,
                class_of_device: 0,
                audio: true,
                le_audio: true,
                le_audio_set: false,
                hid_le: None,
                hearing_aid: false,
            },
            ScannedDevice {
                address: "C0:11:22:33:44:55".into(),
                name: "Earbuds".into(),
                rssi: -60,
                class_of_device: 0,
                audio: true,
                le_audio: true,
                le_audio_set: true,
                hid_le: None,
                hearing_aid: false,
            },
        ];
        let scanned: Vec<Device> = scan.iter().map(scanned_device).collect();
        assert!(scanned[2].le_audio && scanned[2].le_audio_set && !scanned[2].saved);
        assert_eq!(scanned[2].rssi, Some(-60));
        let mut codecs = BTreeMap::new();
        codecs.insert(
            "AA:BB:CC:DD:EE:FF".to_string(),
            kikulink_core::KnownCodecs { keys: vec!["sbc".to_string()], ..Default::default() },
        );
        let list = saved_devices(&dir, &scanned, &codecs);
        let kinds: Vec<(&str, bool, bool)> = list.iter().map(|d| (d.name.as_str(), d.le_audio, d.saved)).collect();
        // Merged by address AND kind: each saved entry got its own scan result
        assert_eq!(kinds, [("Phones", false, true), ("Phones LE", true, true), ("Earbuds", true, false)]);
        assert_eq!((list[0].rssi, list[1].rssi), (Some(-50), Some(-55)));
        assert!(list[2].le_audio_set);
        // Codecs are the classic entry's
        assert_eq!(list[0].codecs, ["sbc"]);
        assert!(list[1].codecs.is_empty());
        // Forgetting the LE Audio entry keeps the classic one
        devices::remove_le(&dir, "AA:BB:CC:DD:EE:FF").unwrap();
        let list = saved_devices(&dir, &[], &codecs);
        assert_eq!(list.len(), 1);
        assert!(!list[0].le_audio);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bluetooth LE keyboards and mice (issue #413) stay out of the device
    /// list the audio screens use, also when a saved device has their address
    #[test]
    fn le_keyboards_and_mice_stay_out_of_the_audio_devices() {
        let dir = std::env::temp_dir().join(format!("kikulink-state-hid-le-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        devices::save(&dir, "AA:BB:CC:DD:EE:FF", "Phones").unwrap();
        let entry = |address: &str, name: &str, audio: bool, hid_le: Option<u8>| ScannedDevice {
            address: address.into(),
            name: name.into(),
            rssi: -50,
            class_of_device: 0,
            audio,
            le_audio: false,
            le_audio_set: false,
            hid_le,
            hearing_aid: false,
        };
        let scan = [
            entry("AA:BB:CC:DD:EE:FF", "Phones", true, None),
            entry("11:22:33:44:55:66", "Classic keyboard", false, None),
            entry("C0:11:22:33:44:55", "LE mouse", false, Some(1)),
            // The saved headphones' address: still not that device
            entry("AA:BB:CC:DD:EE:FF", "LE keyboard", false, Some(0)),
        ];
        let (scanned, hid) = split_scan(&scan);
        let names = |l: &[Device]| l.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&scanned), ["Phones", "Classic keyboard"]);
        assert_eq!(names(&hid), ["LE mouse", "LE keyboard"]);
        assert_eq!(hid.iter().map(|d| d.hid_le).collect::<Vec<_>>(), [Some(1), Some(0)]);
        assert!(hid.iter().all(|d| !d.audio && !d.le_audio && !d.saved));
        let list = saved_devices(&dir, &scanned, &BTreeMap::new());
        assert_eq!(names(&list), ["Phones", "Classic keyboard"]);
        assert_eq!(list[0].rssi, Some(-50));
        // Even when handed one, the device list leaves it out, and nothing is saved
        let all: Vec<Device> = scan.iter().map(scanned_device).collect();
        let list = saved_devices(&dir, &all, &BTreeMap::new());
        assert_eq!(names(&list), ["Phones", "Classic keyboard"]);
        assert!(list.iter().all(|d| d.hid_le.is_none()));
        assert_eq!(devices::load_all(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A removed device stayed on Home and Codecs for a while
    #[test]
    fn forgetting_takes_a_device_off_the_lists_at_once() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A dual-mode headset (both kinds), LE Audio earbuds alone, another device
        let (dual, set, kept) = ("00:A2:D0:00:00:31", "00:A2:D0:00:00:32", "00:A2:D0:00:00:33");
        devices::save(&dir, dual, "Phones").unwrap();
        devices::save_le(&dir, dual, "Phones").unwrap();
        devices::save_le(&dir, set, "Buds").unwrap();
        devices::save(&dir, kept, "Speaker").unwrap();
        let profile = |name: &str, address: &str, le_audio: bool| CoreProfile {
            name: name.into(),
            device_address: address.into(),
            le_audio,
            ..CoreProfile::default()
        };
        let list = [
            profile("Phones | Auto", dual, false),
            profile("Phones LE Audio", dual, true),
            profile("Buds LE Audio", set, true),
            profile("Speaker | Auto", kept, false),
        ];
        profiles::save(&dir, &list).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state =
            CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}));
        state.refresh_devices();
        state.publish(Event::Profiles {
            profiles: list.iter().map(|p| to_ipc_profile(p, 679)).collect(),
            active_profile: Some("Buds LE Audio".into()),
        });
        let saved = |state: &CoreState| -> Vec<(String, bool)> {
            let s = state.snapshot().1;
            s.devices.iter().filter(|d| d.saved).map(|d| (d.address.clone(), d.le_audio)).collect()
        };
        assert_eq!(saved(&state).len(), 4);

        // The profiles, then the device list, each once
        let mut events = state.subscribe();
        state.forget_device(set, true).unwrap();
        let kinds: Vec<&str> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|(_, e)| match *e {
                Event::Profiles { .. } => Some("profiles"),
                Event::Devices(_) => Some("devices"),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, ["profiles", "devices"]);
        assert!(!saved(&state).iter().any(|(a, _)| a == set));
        let s = state.snapshot().1;
        assert!(s.profiles.iter().all(|p| p.device_address != set));
        assert_eq!(s.active_profile, None);

        // Both kinds of the dual-mode headset, one after the other (Audio
        // Devices removes both): only the other device and its profile stay
        state.forget_device(dual, true).unwrap();
        assert_eq!(saved(&state), [(dual.to_string(), false), (kept.to_string(), false)]);
        state.forget_device(dual, false).unwrap();
        assert_eq!(saved(&state), [(kept.to_string(), false)]);
        let names: Vec<String> = state.snapshot().1.profiles.into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Speaker | Auto"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn state_in(dir: &Path) -> Arc<CoreState> {
        state_with(dir, None)
    }

    /// `hci_tcp`: where a stack that starts looks for its controller, not on USB
    fn state_with(dir: &Path, hci_tcp: Option<kikulink_core::NamedController>) -> Arc<CoreState> {
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.to_path_buf(),
            hci_tcp,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        CoreState::new(Arc::new(Service::new(options, tx)), Box::new(|_| {}), Box::new(|| {}), Box::new(|_| {}))
    }

    /// The connection to one device failed and another one is chosen: that
    /// one is in use, and the error goes with the device it was about
    /// (issue #1296)
    #[test]
    fn another_device_chosen_after_a_failed_connection_ends_its_error() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-choose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let profile = |name: &str, address: &str| CoreProfile {
            name: name.into(),
            device_address: address.into(),
            device_name: name.into(),
            ..CoreProfile::default()
        };
        let list = [profile("Off", "00:A2:D0:00:00:02"), profile("On", "00:A2:D0:00:00:05")];
        profiles::save(&dir, &list).unwrap();
        let state = state_in(&dir);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let choose = |name: &str| {
            rt.block_on(state.handle(Method::ProfileSetActive { name: name.into() })).unwrap();
            state.snapshot().1
        };
        let tell = |s: CoreStreamState, key: &'static str| {
            state.service.pretend_stream(list[0].to_request(1000).unwrap(), s);
            state.on_service_event(ServiceEvent::State(s, kikulink_core::Msg::new(key)));
        };
        *state.starting_profile.lock().unwrap() = Some("Off".into());
        choose("Off");
        tell(CoreStreamState::Connecting, "status.initializing");
        tell(CoreStreamState::Error, "error.connect_no_answer");

        // The one that failed, chosen again: its error stays
        let s = choose("Off");
        assert_eq!((s.stream.state, s.stream.profile.as_deref()), (StreamState::Error, Some("Off")));
        assert_eq!(state.service.state(), CoreStreamState::Error);

        let s = choose("On");
        assert_eq!((s.stream.state, s.stream.profile.as_deref()), (StreamState::Idle, None));
        assert_eq!(s.stream.message.key, "status.ready");
        assert_eq!(s.active_profile.as_deref(), Some("On"));
        assert_eq!(state.service.settings().last_profile, "On");
        assert_eq!(state.service.state(), CoreStreamState::Idle);

        // A stream that connects or reconnects goes on: stream.start switches it
        for running in [CoreStreamState::Connecting, CoreStreamState::Reconnecting] {
            tell(running, "status.connecting");
            let s = choose("On");
            assert!(connecting(&s.stream, "Off"), "{:?}", s.stream.state);
            assert_eq!(state.service.state(), running);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A device chosen in the flyout after a failed connection connects at
    /// once (stream.start): the error is gone with the request, and the
    /// device that failed does not take the new one's place when it answers
    /// late (issue #1296)
    #[test]
    fn a_device_connects_at_once_after_a_failed_connection() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-choose-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let off: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02];
        let profile = |name: &str, address: &str| CoreProfile {
            name: name.into(),
            device_address: address.into(),
            device_name: name.into(),
            // Tells whose session it is
            capture_mode: "app".into(),
            app_exe: format!("{name}.exe"),
            ..CoreProfile::default()
        };
        let list = [profile("Off", &bt_api::addr_str(&off)), profile("On", "00:A2:D0:00:00:05")];
        profiles::save(&dir, &list).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let fail = |state: &CoreState| {
            state.publish(Event::Stream(StreamStatus {
                state: StreamState::Error,
                message: Msg::new("error.connect_no_answer"),
                profile: Some("Off".into()),
                ..StreamStatus::default()
            }));
        };
        // A controller that does not answer: a session gets no further
        let silent = || {
            let controller = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = controller.local_addr().unwrap().to_string();
            (state_with(&dir, Some(kikulink_core::NamedController::Tcp(address))), controller)
        };

        // The device that failed, and another one
        for chosen in &list {
            let (state, controller) = silent();
            fail(&state);
            rt.block_on(state.handle(Method::StreamStart { profile: chosen.name.clone() })).unwrap();
            let s = state.snapshot().1;
            assert!(connecting(&s.stream, &chosen.name), "{:?}", s.stream);
            assert_eq!(s.stream.message.key, "status.initializing");
            assert_eq!(s.active_profile.as_deref(), Some(chosen.name.as_str()));
            let until = Instant::now() + Duration::from_secs(20);
            while state.service.held_source() != Some(chosen.source()) {
                assert!(Instant::now() < until, "no session for {}", chosen.name);
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(controller);
            state.service.stop_streaming();
        }

        let (state, controller) = silent();
        // The failed device answers before the new session runs
        let asked = StreamStatus {
            state: StreamState::Connecting,
            message: Msg::new("status.initializing"),
            profile: Some("On".into()),
            ..StreamStatus::default()
        };
        state.publish(Event::Stream(asked.clone()));
        assert!(!state.service.is_running());
        state.on_service_event(ServiceEvent::DeviceBack(off));
        assert_eq!(state.snapshot().1.stream, asked);
        // With no other device chosen, it still answers the Connect that failed
        fail(&state);
        state.on_service_event(ServiceEvent::DeviceBack(off));
        assert!(connecting(&state.snapshot().1.stream, "Off"));
        drop(controller);
        state.service.stop_streaming();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An LE Audio device added from a scan under its private address told
    /// its identity on the first connection (issue #827): its profile and
    /// volume move there, and with its classic side it is one device
    #[test]
    fn an_le_device_moved_to_its_identity_takes_its_profile_and_volume() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let (rpa, identity) = ("4A:00:00:00:00:01", "00:A2:D0:00:00:80");
        devices::save_le(&dir, rpa, "PX8").unwrap();
        let profile = CoreProfile {
            name: "PX8 LE Audio".into(),
            device_address: rpa.into(),
            device_name: "PX8".into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        profiles::save(&dir, &[profile]).unwrap();
        let mut settings = CoreSettings::default();
        settings.saved_volumes.insert(rpa.into(), 40);
        not_automatic(&mut settings, rpa);
        settings.save(&dir).unwrap();
        let state = state_in(&dir);

        // What the LE Audio session did, then told the core
        let seen = [(identity.to_string(), "PX8".to_string())];
        assert!(devices::move_le_to_identity(&dir, rpa, identity, &seen).unwrap());
        state.on_service_event(ServiceEvent::LeIdentityLearned(le_sets::Merge {
            keep: identity.into(),
            drop: rpa.into(),
        }));
        let s = state.snapshot().1;
        assert_eq!(s.profiles[0].device_address, identity);
        assert_eq!(state.service.settings().saved_volumes.get(identity), Some(&40));
        assert!(!state.service.settings().saved_volumes.contains_key(rpa));
        assert!(!state.service.settings().auto_connects(identity) && state.service.settings().auto_connects(rpa));
        assert!(s.settings.device_modes[identity].no_auto_connect);
        let saved: Vec<(String, bool)> =
            s.devices.iter().filter(|d| d.saved).map(|d| (d.address.clone(), d.le_audio)).collect();
        assert!(saved.contains(&(identity.to_string(), true)) && saved.contains(&(identity.to_string(), false)));
        assert!(!saved.iter().any(|(a, _)| a == rpa));

        // Forgotten on one side, the other one keeps the choice; on both, the
        // device added again connects automatically
        state.forget_device(identity, true).unwrap();
        assert!(!state.service.settings().auto_connects(identity));
        state.forget_device(identity, false).unwrap();
        assert!(state.service.settings().auto_connects(identity));
        assert!(!state.snapshot().1.settings.device_modes.contains_key(identity));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Both earbuds of a pair saved as two devices: one entry, at startup
    /// (set known from before) or once a connection learns the set
    #[test]
    fn earbuds_of_one_set_become_one_saved_device() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-sets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let (left, right, other) = ("C0:00:00:00:00:01", "C0:00:00:00:00:02", "00:A2:D0:00:00:33");
        devices::save_le(&dir, left, "Buds").unwrap();
        devices::save_le(&dir, right, "Buds").unwrap();
        devices::save(&dir, other, "Speaker").unwrap();
        // The profile is the right one's: it stays
        let profile = |name: &str, address: &str| CoreProfile {
            name: name.into(),
            device_address: address.into(),
            device_name: "Buds".into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        profiles::save(&dir, &[profile("Buds LE Audio", right)]).unwrap();
        let state = state_in(&dir);
        // Not known as one set yet: two entries
        let saved_le = |state: &CoreState| -> Vec<String> {
            let s = state.snapshot().1;
            s.devices.iter().filter(|d| d.saved && d.le_audio).map(|d| d.address.clone()).collect()
        };
        assert_eq!(saved_le(&state), [left, right]);

        // A connection learned the set
        le_sets::remember(&dir, &[left.into(), right.into()], &[]).unwrap();
        let mut events = state.subscribe();
        state.on_service_event(ServiceEvent::LeSetLearned);
        assert_eq!(saved_le(&state), [right]);
        assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|(_, e)| matches!(*e, Event::Devices(_))));
        assert_eq!(devices::load_le(&dir).len(), 1);
        // The other earbud is the same device from now on
        devices::save_le(&dir, left, "Buds").unwrap();
        assert_eq!(devices::load_le(&dir).len(), 1);

        // Saved twice again by an older version, the left one with a
        // profile and a volume: merged at startup into the one set up
        std::fs::write(paths::le_devices_file(&dir), format!("{right}|Buds\n{left}|Buds (L)\n")).unwrap();
        profiles::save(&dir, &[profile("Left", left)]).unwrap();
        let mut settings = CoreSettings::default();
        settings.saved_volumes.insert(left.into(), 55);
        settings.save(&dir).unwrap();
        let state = state_in(&dir);
        assert_eq!(saved_le(&state), [left]);
        assert_eq!(state.snapshot().1.profiles[0].device_address, left);

        // Removing it removes every member
        devices::save_le(&dir, right, "").unwrap();
        std::fs::write(paths::le_devices_file(&dir), format!("{left}|Buds\n{right}|Buds\n")).unwrap();
        profiles::save(&dir, &[profile("Left", left), profile("Right", right)]).unwrap();
        state.forget_device(left, true).unwrap();
        assert!(devices::load_le(&dir).is_empty());
        assert!(profiles::load(&dir).is_empty());
        assert!(le_sets::load(&dir).is_empty());
        assert!(!state.service.settings().saved_volumes.contains_key(left));
        assert_eq!(devices::load(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A profile saved for the other earbud of a saved set is the saved
    /// device's
    #[test]
    fn a_profile_for_another_member_goes_to_the_saved_device() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-set-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let (left, right) = ("C0:00:00:00:00:11", "C0:00:00:00:00:12");
        devices::save_le(&dir, left, "Buds").unwrap();
        le_sets::remember(&dir, &[left.into(), right.into()], &[]).unwrap();
        let state = state_in(&dir);
        let profile = CoreProfile {
            name: "Buds LE Audio".into(),
            device_address: right.into(),
            device_name: "Buds".into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let r = rt.block_on(
            state.handle(Method::ProfileSave { profile: Box::new(to_ipc_profile(&profile, 679)), original_name: None }),
        );
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(devices::load_le(&dir).len(), 1);
        assert_eq!(profiles::load(&dir)[0].device_address, left);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn le_stream_details_reach_the_ui() {
        let d = LeStreamDetails {
            preset: "48_3_gr".into(),
            frame_us: 7500,
            octets: 75,
            cis: 2,
            devices: 2,
            low_latency: true,
            summary: "LC3 48 kHz 7.5 ms 75 octets (80 kbps/ch), 2 ch over 2 CIS, 48_3_gr".into(),
            presentation_delay_us: 10000,
            codec_delay_us: 11500,
            mic_preset: "16_2_1".into(),
            mic_frame_us: 10000,
            mic_octets: 40,
            rate_hz: 48000,
            transport_ms: 10,
            mic_rate_hz: 16000,
        };
        let le = to_ipc_le_stream(&d);
        assert_eq!((le.presentation_delay_us, le.codec_delay_us), (10000, 11500));
        assert_eq!((le.preset.as_str(), le.frame_us, le.octets, le.cis, le.devices), ("48_3_gr", 7500, 75, 2, 2));
        assert_eq!((le.mic_preset.as_str(), le.mic_frame_us, le.mic_octets), ("16_2_1", 10000, 40));
        assert_eq!((le.rate_hz, le.transport_ms, le.mic_rate_hz), (48000, 10, 16000));
        assert!(le.low_latency);
        assert_eq!(le.summary, d.summary);
        assert_eq!(LE_CODEC, "LC3");
        assert_eq!(le_codec("LC3 (LE Audio)"), "LC3");
        assert_eq!(le_codec("Game Mode (LE Audio)"), "Game Mode");
        assert_eq!(kikulink_core::Msg::new(LE_SCANNING_KEY).key, "status.le_scanning");
    }

    #[test]
    fn capture_names_use_the_local_time() {
        let s = local_stamp();
        assert_eq!(s.len(), 15);
        assert_eq!(&s[8..9], "_");
        assert!(s.bytes().enumerate().all(|(i, b)| i == 8 || b.is_ascii_digit()));
    }

    #[test]
    fn the_adapter_in_use_comes_from_its_list_entry() {
        let mut windows = rtl(r"USB\VID_0BDA&PID_8771\1", Some(true), None);
        windows.driver = DriverKind::Bluetooth;
        windows.display_name = "the one Windows has".into();
        let mut ours = rtl(r"USB\VID_0BDA&PID_8771\2", Some(true), None);
        ours.windows_name = Some("TP-Link UB500 Adapter".into());
        ours.bt_version = Some("5.1".into());
        ours.address = Some("00:11:22:33:44:55".into());
        let a = active_adapter(0x0BDA, 0x8771, None, &[windows.clone(), ours.clone()]);
        assert_eq!(
            a,
            ipc::ActiveAdapter {
                display_name: "RTL8761BU".into(),
                windows_name: Some("TP-Link UB500 Adapter".into()),
                vid: 0x0BDA,
                pid: 0x8771,
                vendor: "Realtek".into(),
                chip: Some("RTL8761BU".into()),
                bt_version: Some("5.1".into()),
            }
        );
        // Neither the address nor the instance ID reaches it
        let json = serde_json::to_string(&a).unwrap();
        assert!(!json.contains("00:11:22") && !json.contains("VID_0BDA"), "{json}");
        // Two of one model on WinUSB (issue #786): the device the stack opened
        let mut twin = ours.clone();
        twin.instance_id = r"USB\VID_0BDA&PID_8771\3".into();
        twin.bt_version = Some("5.4".into());
        let opened = active_adapter(0x0BDA, 0x8771, Some(r"usb\vid_0bda&pid_8771\3"), &[windows, ours, twin]);
        assert_eq!(opened.bt_version.as_deref(), Some("5.4"));
        // Not listed: what its VID:PID tells
        let intel = active_adapter(0x8087, 0x0033, None, &[]);
        assert_eq!((intel.vendor.as_str(), intel.chip, intel.windows_name), ("Intel", None, None));
        assert!(intel.display_name.contains("0x8087:0x0033"), "{}", intel.display_name);
    }

    /// Settings > Reset settings: the defaults, but for the interface
    /// language and the finished setup; what the reset is not about stays
    /// saved in its own file (pairings, devices, profiles)
    #[test]
    fn a_reset_goes_back_to_the_defaults() {
        let mut base = CoreSettings {
            language: "th".into(),
            setup_done: true,
            debug_mode: true,
            hid_host: true,
            eq_enabled: true,
            eq_preset: 3,
            resync_hotkey: "ctrl+alt+r".into(),
            theme: "dark".into(),
            le_mode: "le".into(),
            start_with_windows: true,
            ..CoreSettings::default()
        };
        base.saved_volumes.insert("00:11:22:33:44:55".into(), 90);
        base.device_modes.insert("00:11:22:33:44:55".into(), Default::default());
        base.adapter_labels.insert("00:11:22:33:44:55".into(), "Desk".into());
        base.other.insert("migrated".into(), serde_json::json!(true));

        let reset = reset_settings(&base);
        let defaults = CoreSettings::default();
        assert_eq!(reset, CoreSettings { language: "th".into(), setup_done: true, ..defaults.clone() });
        assert!(!reset.debug_mode && !reset.hid_host() && !reset.eq_enabled && reset.eq_preset == 0);
        assert!(reset.resync_hotkey.is_empty() && reset.theme == defaults.theme);
        assert!(reset.saved_volumes.is_empty() && reset.device_modes.is_empty());
        assert!(reset.adapter_labels.is_empty() && reset.other.is_empty());
        // The stack reads them: it is built again after a reset
        assert!(radio_settings_changed(&base, &reset));
        assert!(!radio_settings_changed(&base, &base));
    }

    /// settings.set can turn keyboards and mice off, never on; developer
    /// mode off turns them off for good (issue #413)
    #[test]
    fn settings_set_never_turns_the_own_driver_on() {
        crate::os::install();
        let off = CoreSettings { debug_mode: true, own_driver: false, ..CoreSettings::default() };
        let mut ui = to_ipc_settings(&off);
        ui.own_driver = true;
        assert!(!merge_settings(&off, &ui).own_driver);
        // Accepted (adapter.own_driver_enable): settings.set keeps it, or turns it off
        let on = CoreSettings { debug_mode: true, own_driver: true, ..CoreSettings::default() };
        let mut ui = to_ipc_settings(&on);
        assert!(merge_settings(&on, &ui).own_driver);
        ui.own_driver = false;
        assert!(!merge_settings(&on, &ui).own_driver);
        // Developer mode off turns it off for good
        let mut ui = to_ipc_settings(&on);
        ui.developer_mode = false;
        let merged = merge_settings(&on, &ui);
        assert!(!merged.own_driver && !merged.own_driver());
    }

    #[test]
    fn settings_set_never_turns_the_hid_host_on() {
        crate::os::install();
        let off = CoreSettings { debug_mode: true, hid_host: false, ..CoreSettings::default() };
        let mut ui = to_ipc_settings(&off);
        ui.hid_host = true;
        assert!(!merge_settings(&off, &ui).hid_host);

        let on = CoreSettings { debug_mode: true, hid_host: true, ..CoreSettings::default() };
        let mut ui = to_ipc_settings(&on);
        assert!(merge_settings(&on, &ui).hid_host);
        ui.hid_host = false;
        assert!(!merge_settings(&on, &ui).hid_host);
    }

    #[test]
    fn the_pc_links_role_target_microphone_and_microphone_output_need_an_administrator() {
        crate::os::install();
        let base = CoreSettings { debug_mode: true, ..CoreSettings::default() };
        let ui = to_ipc_settings(&base);
        assert!(!admin_settings_change(&base, &ui));
        type Change = fn(&mut ipc::PcLinkSettings);
        let changes: [(&str, Change); 6] = [
            ("role", |p| p.role = "receive".into()),
            ("send_to", |p| p.send_to = "ab".repeat(16)),
            ("host", |p| p.host = "10.0.0.2".into()),
            ("port", |p| p.port = 50_000),
            ("mic_output", |p| p.mic_output = r"C:\Windows\x.wav".into()),
            // Turning the microphone on asks the receiving PC for its
            // microphone: the link's data leaves the machine, as sending does
            ("mic", |p| p.mic = true),
        ];
        for (name, change) in changes {
            let mut ui = to_ipc_settings(&base);
            change(&mut ui.pc_link);
            assert!(admin_settings_change(&base, &ui), "{name}");
        }
    }

    #[test]
    fn settings_set_keeps_the_cores_paired_pcs() {
        crate::os::install();
        let pc = |n: &str| ipc::PcLinkPaired { id: n.repeat(32), name: format!("PC {n}") };
        let mut base = CoreSettings { debug_mode: true, ..CoreSettings::default() };
        base.pc_link.paired = vec![pc("a"), pc("b")];
        // A client that adds one, drops one, or sends none: the core's list
        let mut ui = to_ipc_settings(&base);
        ui.pc_link.paired = vec![pc("a"), pc("c")];
        ui.pc_link.role = "send".into();
        ui.pc_link.send_to = "b".repeat(32);
        let merged = merge_settings(&base, &ui);
        assert_eq!(merged.pc_link.paired, [pc("a"), pc("b")]);
        // The rest of the link's settings are the client's
        assert_eq!((merged.pc_link.role.as_str(), merged.pc_link.send_to.as_str()), ("send", "b".repeat(32).as_str()));
        ui.pc_link.paired.clear();
        assert_eq!(merge_settings(&base, &ui).pc_link.paired, [pc("a"), pc("b")]);
    }

    #[test]
    fn idle_suspend_defaults_off_and_round_trips_in_seconds() {
        crate::os::install();
        let base = CoreSettings { debug_mode: true, ..CoreSettings::default() };
        let mut ui = to_ipc_settings(&base);
        assert_eq!(ui.dev_overrides.idle_suspend_secs, 0);
        ui.dev_overrides.idle_suspend_secs = 3;
        let saved = merge_settings(&base, &ui);
        assert_eq!(to_ipc_settings(&saved).dev_overrides.idle_suspend_secs, 3);
    }

    #[test]
    fn developer_mode_off_turns_the_hid_host_off_for_good() {
        crate::os::install();
        let on = CoreSettings { debug_mode: true, hid_host: true, ..CoreSettings::default() };
        let mut ui = to_ipc_settings(&on);
        ui.developer_mode = false;
        let merged = merge_settings(&on, &ui);
        assert!(!merged.debug_mode && !merged.hid_host);
        // Developer mode on again: still off
        let mut ui = to_ipc_settings(&merged);
        ui.developer_mode = true;
        ui.hid_host = true;
        let again = merge_settings(&merged, &ui);
        assert!(again.debug_mode && !again.hid_host && !again.hid_host());
    }

    /// An adapter that arrived: an old "no adapter" error goes, and the idle
    /// watch is woken once for all. The list is not read here: that opens a
    /// free adapter of this PC to read its address.
    #[test]
    fn an_adapter_that_arrives_wakes_the_idle_watch() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-arrival-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = state_in(&dir);
        let error = AdapterState { status: AdapterStatus::Error, ..state.snapshot().1.adapter };
        state.publish(Event::Adapter(error));
        state.adapters_changed(AdapterChange { arrivals: 0, removals: 1 });
        assert_eq!(state.snapshot().1.adapter.status, AdapterStatus::Error);
        state.adapters_changed(AdapterChange { arrivals: 2, removals: 0 });
        assert_eq!(state.snapshot().1.adapter.status, AdapterStatus::Stopped);
        let woken = std::mem::take(&mut *state.idle_wake.0.lock().unwrap());
        assert_eq!(woken, IdleWake { stream_ended: false, adapters: Some(AdapterChange { arrivals: 2, removals: 1 }) });
        // Registered and unregistered: listens only
        state.watch_adapters();
        assert!(state.adapter_watch.lock().unwrap().is_some());
        state.stop_watching_adapters();
        assert!(state.adapter_watch.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn weak_signal_alerts_arm_once_and_rearm_above_the_threshold() {
        let mut warned = false;
        assert!(!signal_alert_due(&mut warned, -60, -70));
        assert!(signal_alert_due(&mut warned, -72, -70));
        assert!(!signal_alert_due(&mut warned, -75, -70));
        // Back above the threshold, but not clear of the margin: still warned
        assert!(!signal_alert_due(&mut warned, -68, -70));
        // Clear of it: rearmed without a balloon
        assert!(!signal_alert_due(&mut warned, -65, -70));
        assert!(signal_alert_due(&mut warned, -70, -70));
        // Already warned: the same low strength does not repeat it
        assert!(!signal_alert_due(&mut warned, -90, -90));
        let mut fresh = false;
        assert!(signal_alert_due(&mut fresh, -90, -90));
    }

    #[test]
    fn the_game_eq_preset_applies_only_while_it_is_on() {
        let own = media_eq::preset(2).unwrap();
        assert_eq!(eq_for(Some(&own), false, 3), Some(own.clone()));
        assert_eq!(eq_for(Some(&own), true, 0), Some(own.clone()));
        assert_eq!(eq_for(Some(&own), true, 2), Some(own.clone()));
        assert!(eq_for(Some(&own), true, 3).is_some_and(|e| e != own));
        assert!(eq_for(None, true, 3).is_some());
        assert_eq!(eq_for(None, false, 3), None);
    }

    #[test]
    fn settings_hold_the_signal_threshold_to_the_offered_ones() {
        let base = CoreSettings::default();
        let mut ui = to_ipc_settings(&base);
        ui.signal_alert_threshold = -75;
        assert_eq!(merge_settings(&base, &ui).signal_alert_threshold, -70);
        ui.signal_alert_threshold = -90;
        assert_eq!(merge_settings(&base, &ui).signal_alert_threshold, -90);
    }

    #[test]
    fn adapter_and_button_events_reach_the_clients() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-adapter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = state_in(&dir);
        let mut events = state.subscribe();
        let rev = state.rev();
        state.on_service_event(ServiceEvent::Adapter(Some((0x0BDA, 0x8771)), None));
        let active = state.snapshot().1.adapter.active.expect("an adapter in use");
        assert_eq!((active.vid, active.pid, active.vendor.as_str()), (0x0BDA, 0x8771, "Realtek"));
        assert_eq!(state.rev(), rev + 1);
        // The same again: nothing new
        state.on_service_event(ServiceEvent::Adapter(Some((0x0BDA, 0x8771)), None));
        assert_eq!(state.rev(), rev + 1);
        // A button: an event without a revision of its own
        let press = ipc::ButtonPress { button: ipc::MediaButton::Next, pressed: true, le_audio: false };
        state.on_service_event(ServiceEvent::Button(press));
        assert_eq!(state.rev(), rev + 1);
        // A notification likewise
        let told = ipc::Notification { title: "Headphones".into(), text: "LDAC".into(), url: None };
        state.publish(Event::Notification(told.clone()));
        assert_eq!(state.rev(), rev + 1);
        state.on_service_event(ServiceEvent::Adapter(None, None));
        assert_eq!(state.snapshot().1.adapter.active, None);
        let got: Vec<(u64, Event)> =
            std::iter::from_fn(|| events.try_recv().ok()).map(|(r, e)| (r, (*e).clone())).collect();
        assert!(matches!(&got[0], (r, Event::Adapter(a)) if *r == rev + 1 && a.active.is_some()));
        assert_eq!(got[1], (rev + 1, Event::MediaButton(press)));
        assert_eq!(got[2], (rev + 1, Event::Notification(told)));
        assert!(matches!(&got[3], (r, Event::Adapter(a)) if *r == rev + 2 && a.active.is_none()));
        assert_eq!(got.len(), 4);
        let json = serde_json::to_value(&got[1].1).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "media_button", "value": {"button": "next", "pressed": true, "le_audio": false}})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// macOS: the window shows the tray's menu, which comes with the state
    #[test]
    fn the_clients_get_the_menu_when_it_changed() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-tray-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = state_in(&dir);
        // Where the core shows its tray itself, a client chooses nothing
        state.tray_chosen("resync".into());
        let view = state.with_snapshot(tray_view);
        state.publish_tray_menu(&view);
        let (rev, snap) = state.snapshot();
        let menu = snap.tray_menu.expect("a menu");
        assert_eq!((menu.item_ids().next(), menu.item_ids().last()), (Some("open"), Some("exit")));
        // The same menu again is no change
        state.publish_tray_menu(&view);
        assert_eq!(state.rev(), rev);
        // Nothing streams: nothing happens, and nothing fails
        state.tray_chosen("resync".into());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tray's items of the stream, only while they do something
    #[test]
    fn the_tray_offers_what_the_stream_has() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-tray-items-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = state_in(&dir).snapshot().1;
        s.adapter.adapters.clear();
        let mut p = tool_test_profile();
        s.profiles = vec![p.clone()];
        let idle = tray_view(&s);
        assert_eq!((idle.headset, idle.resync, idle.adapter, idle.adapter_busy), (None, false, None, false));
        assert_eq!((idle.eq, idle.mute_output), (None, None));
        s.stream = streaming_with("AAC", 256, 44100, 16, false, None);
        s.stream.profile = Some(p.name.clone());
        use ipc::HeadsetMicMode::{Auto, Off};
        assert_eq!((tray_view(&s).headset, tray_view(&s).resync), (Some((Auto, false)), true));
        assert_eq!(tray_view(&s).volume, s.stream.volume);
        p.mic_muted = true;
        s.profiles = vec![p.clone()];
        assert_eq!(tray_view(&s).headset, Some((Off, false)));
        // Off as saved shows as Off too; without an output there is no mode
        s.profiles = vec![Profile { headset_mic: "off".into(), mic_muted: false, ..p.clone() }];
        assert_eq!(tray_view(&s).headset, Some((Off, false)));
        s.profiles = vec![Profile { mic_device_id: String::new(), ..p }];
        assert_eq!(tray_view(&s).headset, None);
        // The equalizer: only with one set, on until the device's are off
        assert_eq!(tray_view(&s).eq, None);
        let mut with_eq = tool_test_profile();
        with_eq.media_eq.enabled = true;
        s.profiles = vec![with_eq.clone()];
        assert_eq!(tray_view(&s).eq, Some(true));
        let modes = ipc::DeviceModes { eq_off: true, ..Default::default() };
        s.settings.device_modes.insert(with_eq.device_address.to_uppercase(), modes);
        assert_eq!(tray_view(&s).eq, Some(false));
        // The output mute: the volume mixer's, in developer mode
        s.settings.mute_output = true;
        (s.settings.developer_mode, s.settings.volume_mixer) = (true, false);
        assert_eq!(tray_view(&s).mute_output, None);
        s.settings.volume_mixer = true;
        assert_eq!(tray_view(&s).mute_output, cfg!(windows).then_some(true));
        s.settings.developer_mode = false;
        assert_eq!(tray_view(&s).mute_output, None);
        // A broadcast is no A2DP stream
        s.stream.broadcast = Some("KikuLink".into());
        assert!(!tray_view(&s).resync);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A connection asked for from the tray or by a shortcut key that cannot
    /// start says why, once (issue #1225); one from the window does there
    #[test]
    fn a_connection_without_the_window_tells_why_it_failed() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-unseen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let shown = Arc::new(Mutex::new(Vec::<BalloonRequest>::new()));
        let sink = shown.clone();
        let state = CoreState::new(
            Arc::new(Service::new(options, tx)),
            Box::new(|_| {}),
            Box::new(|| {}),
            Box::new(move |b| sink.lock().unwrap().push(b)),
        );
        let texts = || std::mem::take(&mut *shown.lock().unwrap()).into_iter().map(|b| b.text).collect::<Vec<_>>();
        let tr = |key: &str| state.tr(key, key);
        state.connect_unseen("no such profile", "test");
        assert_eq!(texts(), [tr("error.profile_not_found")]);
        // An adapter error already: the adapters of this PC are not listed
        let error = AdapterState { status: AdapterStatus::Error, ..state.snapshot().1.adapter };
        state.publish(Event::Adapter(error));
        let fails = |key| {
            state.on_service_event(ServiceEvent::State(CoreStreamState::Error, kikulink_core::Msg::new(key)));
        };
        fails("error.adapter_not_winusb");
        assert!(texts().is_empty(), "asked for in the window");
        state.unseen_connect.store(true, Ordering::Release);
        fails("error.adapter_not_winusb");
        fails("error.adapter_not_winusb");
        assert_eq!(texts(), [tr("error.adapter_not_winusb")]);
        assert_ne!(tr("tray.adapter_returned"), "tray.adapter_returned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tool_test_profile() -> Profile {
        let core = CoreProfile {
            name: "WH".into(),
            device_address: "00:11:22:33:44:55".into(),
            device_name: "WH".into(),
            headset_mic: "auto".into(),
            mic_device_id: "{cable}".into(),
            ..CoreProfile::default()
        };
        to_ipc_profile(&core, 679)
    }

    /// profile.set_headset_mic does what the window's mode buttons do
    #[test]
    fn tool_headset_mode_follows_the_mode_buttons() {
        use ipc::HeadsetMicMode::{Auto, Off, On};
        let auto = tool_test_profile();
        // Off mutes Auto, the mode kept; the mode in force already: nothing
        let muted = tool_headset_mic(&auto, Off, false).unwrap().unwrap();
        assert_eq!((muted.headset_mic.as_str(), muted.mic_muted), ("auto", true));
        assert_eq!(tool_headset_mic(&auto, Auto, false).unwrap(), None);
        assert_eq!(tool_headset_mic(&muted, Off, false).unwrap(), None);
        // Auto unmutes
        let back = tool_headset_mic(&muted, Auto, false).unwrap().unwrap();
        assert_eq!(back, auto);
        // On: developer mode only; On saved shows as Auto outside it
        assert_eq!(tool_headset_mic(&auto, On, false).unwrap_err().code, "developer.off");
        let on = tool_headset_mic(&auto, On, true).unwrap().unwrap();
        assert_eq!((on.headset_mic.as_str(), on.mic_muted), ("on", false));
        assert_eq!(tool_headset_mic(&on, Auto, false).unwrap(), None);
        assert_eq!(tool_headset_mic(&on, Auto, true).unwrap().unwrap().headset_mic, "auto");
        // From Off: the mode, once a microphone output is chosen
        let off = Profile { headset_mic: "off".into(), ..auto.clone() };
        assert_eq!(tool_headset_mic(&off, Off, true).unwrap(), None);
        assert_eq!(tool_headset_mic(&off, Auto, false).unwrap().unwrap().headset_mic, "auto");
        let no_output = Profile { mic_device_id: String::new(), ..off };
        assert_eq!(tool_headset_mic(&no_output, Auto, false).unwrap_err().code, "profile.no_mic_output");
        assert_eq!(tool_mic_muted(&no_output, true).unwrap_err().code, "profile.no_mic_output");
        // Mute alone
        assert_eq!(tool_mic_muted(&auto, false).unwrap(), None);
        assert_eq!(tool_mic_muted(&auto, true).unwrap().unwrap(), muted);
    }

    #[test]
    fn tool_media_eq_keeps_the_points() {
        let p = tool_test_profile();
        assert_eq!(tool_media_eq(&p, false), None);
        let on = tool_media_eq(&p, true).unwrap();
        assert!(on.media_eq.enabled);
        assert_eq!(on.media_eq.bands.len(), 10);
        assert!(on.media_eq.bands.iter().all(|b| b.gain == 0.0 && b.band_type == ipc::EqBandType::Peaking));
        assert_eq!(tool_media_eq(&on, true), None);
        let off = tool_media_eq(&on, false).unwrap();
        assert_eq!((off.media_eq.enabled, off.media_eq.bands.len()), (false, 10));
        // Saved points stay as they are
        let mut custom = off.clone();
        custom.media_eq.bands.truncate(2);
        custom.media_eq.bands[0].gain = 6.0;
        let again = tool_media_eq(&custom, true).unwrap();
        assert_eq!(again.media_eq.bands, custom.media_eq.bands);
        assert_eq!(Profile { media_eq: custom.media_eq.clone(), ..again }, custom);
    }

    #[test]
    fn volume_steps_are_checked() {
        let streaming = StreamStatus { state: StreamState::Streaming, volume: Some(60), ..StreamStatus::default() };
        assert_eq!(volume_step(&streaming, 8).unwrap(), 68);
        assert_eq!(volume_step(&streaming, -8).unwrap(), 52);
        assert_eq!(volume_step(&streaming, 0).unwrap(), 60);
        // Within 0..127 at either end
        assert_eq!(volume_step(&streaming, 127).unwrap(), 127);
        assert_eq!(volume_step(&streaming, -127).unwrap(), 0);
        for delta in [128, -128, i16::MAX, i16::MIN] {
            let e = volume_step(&streaming, delta).unwrap_err();
            assert_eq!((e.code.as_str(), e.message.key.as_str()), ("stream.bad_volume_step", "ipc.error.bad_request"));
        }
        let unknown = StreamStatus { volume: None, ..streaming.clone() };
        assert_eq!(volume_step(&unknown, 1).unwrap_err().code, "stream.volume_unknown");
        let connecting = StreamStatus { state: StreamState::Connecting, ..streaming };
        assert_eq!(volume_step(&connecting, 1).unwrap_err().code, "stream.volume_unknown");
    }

    /// The A2DP sink and the microphone tools of Measurements are refused
    /// without their switch of Tools > Choose tools, developer mode on or
    /// not (Refs #671)
    #[test]
    fn tools_are_refused_without_their_feature() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-feature-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = state_in(&dir);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let refused = |m: Method| {
            rt.block_on(state.handle(m)).err().map(|e| (e.code, e.message.key))
                == Some(("developer.off".into(), "ipc.error.developer_only".into()))
        };
        let sink = || Method::SinkStart { output: String::new(), adapter: String::new(), codecs: None };
        let monitor = || Method::MeasureMicMonitor { on: false, level_db: 0 };
        let record = || Method::MeasureMicRecord { on: false };
        let set = |debug_mode, measure| {
            let mut s = state.service.settings();
            s.debug_mode = debug_mode;
            s.dev_features = ipc::DevFeatures { measure, ..Default::default() };
            state.service.set_settings(s);
        };
        // Developer mode alone
        set(true, false);
        assert!(refused(sink()) && refused(monitor()) && refused(record()));
        // The feature's switch alone
        set(false, true);
        assert!(refused(monitor()) && refused(record()));
        // Both: Measurements answer, the sink (another feature) does not
        set(true, true);
        assert!(refused(sink()));
        assert!(rt.block_on(state.handle(monitor())).is_ok());
        assert!(rt.block_on(state.handle(record())).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only an LE Audio stream to a device has a shift; it is in the
    /// stream's info, held to 100 ms
    #[test]
    fn the_channel_shift_is_the_playing_le_streams() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-shift-{}", std::process::id()));
        let state = state_in(&dir);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let set = |shift_us| rt.block_on(state.handle(Method::StreamSetChannelShift { shift_us }));
        let shown = || state.snapshot().1.stream.info.and_then(|i| i.le).map(|l| l.channel_shift_us);
        // A tool of Tools > TWS: refused without that feature
        let mut tws = CoreSettings { debug_mode: true, ..CoreSettings::default() };
        state.service.set_settings(tws.clone());
        assert_eq!(set(1000).unwrap_err().code, "developer.off");
        tws.dev_features.tws = true;
        state.service.set_settings(tws);
        assert_eq!(set(1000).unwrap_err().code, "stream.not_streaming");
        let playing = |with_le: bool, broadcast: Option<String>| {
            let le = serde_json::json!({"preset": "48_4_2", "frame_us": 10000, "octets": 120, "cis": 2, "devices": 1,
                "low_latency": false, "summary": ""});
            let mut info = serde_json::to_value(sbc_abr_info()).unwrap();
            info["le"] = if with_le { le } else { Value::Null };
            StreamStatus {
                state: StreamState::Streaming,
                info: Some(serde_json::from_value(info).unwrap()),
                broadcast,
                ..StreamStatus::default()
            }
        };
        state.publish(Event::Stream(playing(false, None)));
        assert_eq!(set(1000).unwrap_err().code, "stream.not_streaming");
        state.publish(Event::Stream(playing(true, Some("Cast".into()))));
        assert_eq!(set(1000).unwrap_err().code, "stream.not_streaming");
        state.publish(Event::Stream(playing(true, None)));
        assert_eq!(set(-5300).unwrap(), json(&-5300));
        assert_eq!((shown(), pipeline::le::channel_shift()), (Some(-5300), -5300));
        assert_eq!(set(199_000).unwrap(), json(&100_000));
        assert_eq!(shown(), Some(100_000));
        set(0).unwrap();
        let mono = |mono| rt.block_on(state.handle(Method::StreamSetMono { mono })).map(|_| pipeline::le::mono());
        assert!(mono(true).unwrap());
        assert!(state.snapshot().1.stream.info.unwrap().le.unwrap().mono);
        assert!(!mono(false).unwrap());
        // Ended with Tools > TWS
        set(-5300).unwrap();
        mono(true).unwrap();
        state.end_channel_shift();
        assert_eq!((shown(), pipeline::le::channel_shift(), pipeline::le::mono()), (Some(0), 0, false));
        assert!(!state.snapshot().1.stream.info.unwrap().le.unwrap().mono);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tools' profile.set_* save through profile.save once; the value
    /// it has already saves nothing; a connecting stream refuses the
    /// microphone's
    #[test]
    fn tool_changes_save_the_profile() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-tool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let p = tool_test_profile();
        profiles::save(&dir, &[merge_profile(None, &p)]).unwrap();
        let state = state_in(&dir);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let call = |m: Method| rt.block_on(state.handle(m));
        let profiles_events = |events: &mut broadcast::Receiver<(u64, Arc<Event>)>| {
            std::iter::from_fn(|| events.try_recv().ok()).filter(|(_, e)| matches!(**e, Event::Profiles { .. })).count()
        };

        // No profile named, none streaming or active
        let e = call(Method::ProfileSetMicMuted { name: None, muted: true }).unwrap_err();
        assert_eq!((e.code.as_str(), e.message.key.as_str()), ("profile.not_found", "ipc.error.profile_not_found"));
        let e = call(Method::ProfileSetMediaEq { name: Some("Other".into()), enabled: true }).unwrap_err();
        assert_eq!(e.code, "profile.not_found");

        let mut events = state.subscribe();
        assert_eq!(call(Method::ProfileSetMicMuted { name: Some("WH".into()), muted: true }).unwrap(), Value::Null);
        assert!(profiles::load(&dir)[0].mic_muted);
        assert_eq!(profiles_events(&mut events), 1);
        // Saved as profile.save saves it: it is the active one now
        assert_eq!(state.snapshot().1.active_profile.as_deref(), Some("WH"));
        // The same again: nothing saved, no event
        assert_eq!(call(Method::ProfileSetMicMuted { name: None, muted: true }).unwrap(), Value::Null);
        assert_eq!(
            call(Method::ProfileSetHeadsetMic { name: None, mode: ipc::HeadsetMicMode::Off }).unwrap(),
            Value::Null
        );
        assert_eq!(profiles_events(&mut events), 0);
        let e = call(Method::ProfileSetHeadsetMic { name: None, mode: ipc::HeadsetMicMode::On }).unwrap_err();
        assert_eq!((e.code.as_str(), e.message.key.as_str()), ("developer.off", "ipc.error.developer_only"));

        // While its stream connects: the EQ (in place) yes, the microphone no
        state.publish(Event::Stream(StreamStatus {
            state: StreamState::Connecting,
            profile: Some("WH".into()),
            ..StreamStatus::default()
        }));
        let e = call(Method::ProfileSetHeadsetMic { name: None, mode: ipc::HeadsetMicMode::Auto }).unwrap_err();
        assert_eq!((e.code.as_str(), e.message.key.as_str()), ("stream.busy", "ipc.error.stream_busy"));
        assert!(profiles::load(&dir)[0].mic_muted);
        assert_eq!(call(Method::ProfileSetMediaEq { name: None, enabled: true }).unwrap(), Value::Null);
        let saved = &profiles::load(&dir)[0];
        assert!(saved.media_eq.enabled && saved.mic_muted);
        assert_eq!(state.snapshot().1.profiles[0].media_eq.bands.len(), 10);
        assert_eq!(profiles_events(&mut events), 1);

        let bal = ipc::ChannelBalance { balance: -30, mono: true, swap_lr: true };
        assert_eq!(call(Method::ProfileSetChannelBalance { name: None, channel_balance: bal }).unwrap(), Value::Null);
        assert_eq!(state.snapshot().1.profiles[0].channel_balance, bal);
        let ramp = ipc::VolumeRamp {
            enabled: true,
            idle_seconds: 60,
            ramp_ms: 5000,
            start_percent: 20,
            arm_on_connect: false,
        };
        assert_eq!(call(Method::ProfileSetVolumeRamp { name: None, volume_ramp: ramp }).unwrap(), Value::Null);
        assert_eq!(state.snapshot().1.profiles[0].volume_ramp, ramp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The EQ presets by their requests; applying one, the way the window
    /// does it (profile.save with its points), keeps a stream going
    #[test]
    fn eq_presets_are_saved_and_apply_in_place() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-eq-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let p = tool_test_profile();
        profiles::save(&dir, &[merge_profile(None, &p)]).unwrap();
        let state = state_in(&dir);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let call = |m: Method| rt.block_on(state.handle(m));
        let list = |v: Value| serde_json::from_value::<Vec<ipc::EqPreset>>(v).unwrap();

        assert!(list(call(Method::MediaEqPresets).unwrap()).is_empty());
        let e = call(Method::MediaEqPresetSave { name: " ".into(), bands: Vec::new() }).unwrap_err();
        assert_eq!((e.code.as_str(), e.message.key.as_str()), ("media_eq.preset_save_failed", "error.settings_save"));
        let bands = vec![ipc::EqPoint { frequency: 120.0, gain: 3.5, q: 0.9, band_type: ipc::EqBandType::LowShelf }];
        let saved = list(call(Method::MediaEqPresetSave { name: "Music".into(), bands: bands.clone() }).unwrap());
        assert_eq!(saved, [ipc::EqPreset { name: "Music".into(), bands: bands.clone() }]);
        // Another core on the same folder (a restart) has it
        let again = state_in(&dir);
        assert_eq!(list(rt.block_on(again.handle(Method::MediaEqPresets)).unwrap()), saved);

        let before = profiles::load(&dir)[0].clone();
        let eq = ipc::MediaEq { enabled: true, bands: saved[0].bands.clone() };
        let shown = state.snapshot().1.profiles[0].clone();
        let applied = Profile { media_eq: eq.clone(), ..shown };
        call(Method::ProfileSave { profile: Box::new(applied), original_name: Some("WH".into()) }).unwrap();
        let after = profiles::load(&dir)[0].clone();
        assert_eq!(after.media_eq.to_ipc(), eq);
        assert!(before.only_media_eq_differs(&after));

        assert!(list(call(Method::MediaEqPresetDelete { name: "Music".into() }).unwrap()).is_empty());
        // The device keeps the curve
        assert_eq!(profiles::load(&dir)[0].media_eq.to_ipc(), eq);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// measure.mic_open: On for the measurement; off, the tab's close and
    /// Exit put the profile's own mode and mute back. Off of a microphone
    /// not turned on there mutes it; a profile changed since stays.
    #[test]
    fn measure_mic_puts_the_profile_back() {
        crate::os::install();
        let dir = std::env::temp_dir().join(format!("kikulink-state-measure-mic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let p = Profile { mic_muted: true, ..tool_test_profile() };
        profiles::save(&dir, &[merge_profile(None, &p)]).unwrap();
        let state = state_in(&dir);
        let mut s = state.service.settings();
        s.debug_mode = true;
        s.dev_features = ipc::DevFeatures { measure: true, ..Default::default() };
        state.service.set_settings(s);
        state.publish(Event::Stream(StreamStatus { profile: Some("WH".into()), ..StreamStatus::default() }));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let call = |m: Method| rt.block_on(state.handle(m)).unwrap();
        let saved = || {
            let p = &profiles::load(&dir)[0];
            (p.headset_mic.clone(), p.mic_muted)
        };
        let set = |headset_mic: &str, mic_muted: bool| {
            let p = state.snapshot().1.profiles[0].clone();
            let p = Profile { headset_mic: headset_mic.into(), mic_muted, ..p };
            call(Method::ProfileSave { profile: Box::new(p), original_name: Some("WH".into()) });
        };
        let open = |on| call(Method::MeasureMicOpen { on });

        // Auto and muted: On, then the switch's off puts both back
        open(true);
        assert_eq!(saved(), ("on".into(), false));
        open(false);
        assert_eq!(saved(), ("auto".into(), true));
        assert!(measure_mic::read(&dir).is_none());
        // Off comes back as Off, not as a mute with mode On (the tab closes)
        set("off", false);
        open(true);
        open(true);
        call(Method::MeasureMicPutBack);
        assert_eq!(saved(), ("off".into(), false));
        // Not turned on here: off mutes, the mode kept
        set("on", false);
        open(false);
        assert_eq!(saved(), ("on".into(), true));
        // Changed since the On: it stays
        set("off", false);
        open(true);
        set("auto", false);
        call(Method::MeasureMicPutBack);
        assert_eq!(saved(), ("auto".into(), false));
        // Kept over the end of the core: put back at Exit or the next start
        set("off", false);
        open(true);
        assert_eq!(measure_mic::put_back_saved(&dir).map(|l| l[0].headset_mic.clone()), Some("off".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn promoted_settings_merge_and_reset_cleanly() {
        let base = CoreSettings {
            debug_mode: false,
            match_source: false,
            volume_mixer: false,
            mute_output: false,
            ..CoreSettings::default()
        };
        let mut ui = to_ipc_settings(&base);
        ui.match_source = true;
        ui.volume_mixer = true;
        ui.mute_output = true;
        ui.idle_disconnect_minutes = 15;
        ui.mic_ducking_enabled = true;
        ui.mic_ducking_percent = 35;
        ui.app_rules = vec![ipc::AppRule {
            app_exe: " CS2.EXE ".into(),
            app_name: "CS2".into(),
            eq_preset: Some(9),
            low_latency: Some(true),
        }];
        let merged = merge_settings(&base, &ui);
        assert!(merged.match_source && merged.mutes_output());
        assert_eq!(merged.idle_disconnect_minutes, 15);
        assert!(merged.mic_ducking_enabled && merged.mic_ducking_percent == 35);
        assert_eq!(merged.app_rules[0].app_exe, "cs2.exe");
        assert_eq!(merged.app_rules[0].eq_preset, Some(5));
        assert!(!admin_settings_change(&base, &ui));

        let reset = reset_settings(&merged);
        assert!(!reset.match_source && !reset.mutes_output());
        assert_eq!(reset.idle_disconnect_minutes, 0);
        assert!(reset.app_rules.is_empty());

        // Process priority & power throttling require Admin in service mode;
        // UI idle-exit minutes stays an Open interactive setting.
        let mut ui_idle = to_ipc_settings(&base);
        ui_idle.ui_idle_exit_minutes = 15;
        assert!(!admin_settings_change(&base, &ui_idle));
        let mut prio = to_ipc_settings(&base);
        prio.process_priority = ipc::ProcessPriority::High;
        assert!(admin_settings_change(&base, &prio));
        let mut qos = to_ipc_settings(&base);
        qos.disable_power_throttling = false;
        assert!(admin_settings_change(&base, &qos));
    }

    #[test]
    fn app_rules_apply_and_restore_eq_and_low_latency() {
        let mut s = CoreSettings { le_audio_low_latency: false, ..CoreSettings::default() };
        s.app_rules.push(ipc::AppRule {
            app_exe: "cs2.exe".into(),
            app_name: "CS2".into(),
            eq_preset: Some(3),
            low_latency: Some(true),
        });
        let mut a = AutomationState::default();

        // Focusing matched game applies rule EQ and enables low latency.
        let (ev, ll) = step_app_rule(&mut a, Some("cs2.exe"), true, &s);
        assert_eq!(ev, Some(Some("cs2.exe".into())));
        assert_eq!(a.active_rule_eq, Some(3));
        assert_eq!(ll, Some(true));

        // Staying in game changes nothing.
        assert_eq!(step_app_rule(&mut a, Some("cs2.exe"), true, &s), (None, None));

        // Alt-tabbing out restores default low latency and clears rule EQ override.
        let (ev2, ll2) = step_app_rule(&mut a, Some("chrome.exe"), true, &s);
        assert_eq!(ev2, Some(None));
        assert_eq!(a.active_rule_eq, None);
        assert_eq!(ll2, Some(false));
    }

    #[test]
    fn publish_emits_strictly_monotonic_revisions_under_concurrency() {
        let dir = std::env::temp_dir().join(format!("kikulink-publish-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let state = state_in(&dir);
        let mut rx = state.subscribe();

        std::thread::scope(|s| {
            for t in 0..4u32 {
                let st = Arc::clone(&state);
                s.spawn(move || {
                    for i in 0..25u32 {
                        match (t + i) % 3 {
                            0 => {
                                let name = format!("Headphones {t}-{i}");
                                let mut p = tool_test_profile();
                                p.name = name.clone();
                                st.publish(Event::Profiles { profiles: vec![p], active_profile: Some(name) });
                            }
                            1 => st.publish(Event::Devices(Vec::new())),
                            _ => st.publish(Event::Scanning(i % 2 == 0)),
                        }
                    }
                });
            }
        });

        let mut last_rev = 0u64;
        let mut count = 0usize;
        while let Ok((rev, _)) = rx.try_recv() {
            assert!(rev > last_rev, "non-monotonic broadcast revision: prev={last_rev}, got={rev}");
            last_rev = rev;
            count += 1;
        }
        assert_eq!(count, 100);
        assert_eq!(state.snapshot().0, last_rev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_profile_deduplicates_name_and_load_for_start_finds_saved() {
        let dir = std::env::temp_dir().join(format!("kikulink-save-dedup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths::devices_dir(&dir)).unwrap();
        let state = state_in(&dir);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

        let p = tool_test_profile();
        rt.block_on(state.handle(Method::ProfileSave { profile: Box::new(p.clone()), original_name: None })).unwrap();

        // Missing profile yields profile.not_found cleanly.
        let err = state.load_profile_for_start("Not Saved").unwrap_err();
        assert_eq!((err.code.as_str(), err.message.key.as_str()), ("profile.not_found", "error.profile_not_found"));

        // Saving with a stale original_name when profile.name already exists updates in place without duplicating.
        let mut updated = p.clone();
        updated.quality = "sq".into();
        rt.block_on(
            state.handle(Method::ProfileSave { profile: Box::new(updated), original_name: Some("Stale Name".into()) }),
        )
        .unwrap();

        let loaded = profiles::load(&dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].quality, "sq");
        let (_, found) = state.load_profile_for_start(&p.name).unwrap();
        assert_eq!(found.name, p.name);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disconnect_output_action_handles_manual_override_fallback_and_restore() {
        let hold = || Some(kikulink_core::DefaultHold { to: "{cable}".into(), restore: "{speakers}".into() });

        // Disconnect with held switch and configured fallback switches directly
        assert_eq!(
            disconnect_output_action(true, "{soundbar}", hold(), Some("{speakers}"), Some("{cable}")),
            DisconnectOutputAction::SwitchFallback {
                to: "{soundbar}".into(),
                fallback_restore: Some("{speakers}".into()),
            }
        );

        // User picked another output meanwhile (while held) -> preserve manual pick & clear hold
        assert_eq!(
            disconnect_output_action(true, "{soundbar}", hold(), Some("{speakers}"), Some("{hdmi}")),
            DisconnectOutputAction::KeepManual { clear_hold: true }
        );

        // User picked another output meanwhile (no hold, e.g. Loopback) -> preserve manual pick
        assert_eq!(
            disconnect_output_action(true, "{soundbar}", None, Some("{speakers}"), Some("{hdmi}")),
            DisconnectOutputAction::KeepManual { clear_hold: false }
        );

        // Disconnect without fallback but with held switch -> restore pre-session output
        assert_eq!(
            disconnect_output_action(true, "", hold(), Some("{speakers}"), Some("{cable}")),
            DisconnectOutputAction::Restore("{speakers}".into())
        );

        // Non-disconnect end with held switch (e.g. codec error) -> restore pre-session output
        assert_eq!(
            disconnect_output_action(false, "{soundbar}", hold(), Some("{speakers}"), Some("{cable}")),
            DisconnectOutputAction::Restore("{speakers}".into())
        );

        // Loopback disconnect with unchanged baseline and configured fallback -> switch to fallback
        assert_eq!(
            disconnect_output_action(true, "{soundbar}", None, Some("{speakers}"), Some("{speakers}")),
            DisconnectOutputAction::SwitchFallback { to: "{soundbar}".into(), fallback_restore: None }
        );

        // status.device_unreachable triggers disconnect fallback
        assert!(is_disconnect(&kikulink_core::Msg::new("status.device_unreachable")));
        assert!(is_disconnect(&kikulink_core::Msg::new("status.device_off")));
        assert!(is_disconnect(&kikulink_core::Msg::new("error.connect_link_lost")));
        assert!(is_disconnect(&kikulink_core::Msg::new("error.reconnect_failed")));
        assert!(!is_disconnect(&kikulink_core::Msg::new("status.ready")));
    }

    #[test]
    fn classic_profile_lookup_prefers_last_profile() {
        let p1 = CoreProfile {
            name: "Bose | AAC".into(),
            device_address: "C8:7B:23:4C:3E:82".into(),
            codec: "aac".into(),
            ..CoreProfile::default()
        };
        let p2 = CoreProfile {
            name: "Bose | SBC XQ".into(),
            device_address: "C8:7B:23:4C:3E:82".into(),
            codec: "sbcxq".into(),
            ..CoreProfile::default()
        };
        let le = CoreProfile {
            name: "Buds | LE".into(),
            device_address: "C8:7B:23:4C:3E:82".into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        let list = vec![le, p1, p2];
        assert_eq!(find_classic_profile(&list, "Bose | SBC XQ", "c8:7b:23:4c:3e:82").as_deref(), Some("Bose | SBC XQ"));
        // Falls back to first classic profile when last_profile differs
        assert_eq!(find_classic_profile(&list, "Other", "C8:7B:23:4C:3E:82").as_deref(), Some("Bose | AAC"));
        assert_eq!(find_classic_profile(&list, "Bose | SBC XQ", "00:11:22:33:44:55"), None);
    }

    #[test]
    fn the_session_running_at_shutdown_resumes_at_start() {
        crate::os::install();
        let settings = CoreSettings {
            setup_done: true,
            auto_reconnect: true,
            resume_session: true,
            last_profile: "PX8 | LE".into(),
            ..CoreSettings::default()
        };
        // An LE Audio profile resumes too: LE devices never connect by
        // themselves, so idle listening cannot bring them back
        let le = CoreProfile { name: "PX8 | LE".into(), le_audio: true, ..CoreProfile::default() };
        let list = std::slice::from_ref(&le);
        assert_eq!(session_to_resume(&settings, list, StreamState::Idle, true).as_deref(), Some("PX8 | LE"));
        assert_eq!(session_to_resume(&settings, list, StreamState::Error, true).as_deref(), Some("PX8 | LE"));
        // Something connected meanwhile (the headphones by themselves)
        assert_eq!(session_to_resume(&settings, list, StreamState::Connecting, true), None);
        assert_eq!(session_to_resume(&settings, list, StreamState::Streaming, true), None);
        // After Disconnect or Exit, with reconnecting off, before the setup
        // is done, or with the profile gone
        let stopped = CoreSettings { resume_session: false, ..settings.clone() };
        assert_eq!(session_to_resume(&stopped, list, StreamState::Idle, true), None);
        let off = CoreSettings { auto_reconnect: false, ..settings.clone() };
        assert_eq!(session_to_resume(&off, list, StreamState::Idle, true), None);
        let new = CoreSettings { setup_done: false, ..settings.clone() };
        assert_eq!(session_to_resume(&new, list, StreamState::Idle, true), None);
        assert_eq!(session_to_resume(&settings, &[], StreamState::Idle, true), None);
    }

    #[test]
    fn connect_at_startup_connects_after_disconnect_too() {
        crate::os::install();
        // Discussion #834: the last device on every start, also after
        // Disconnect or Exit and with reconnecting off
        let settings = CoreSettings {
            setup_done: true,
            auto_reconnect: false,
            resume_session: false,
            connect_at_startup: true,
            last_profile: "WH-1000XM5 | LDAC".into(),
            ..CoreSettings::default()
        };
        let p = CoreProfile { name: "WH-1000XM5 | LDAC".into(), ..CoreProfile::default() };
        let list = std::slice::from_ref(&p);
        assert_eq!(session_to_resume(&settings, list, StreamState::Idle, true).as_deref(), Some("WH-1000XM5 | LDAC"));
        // Not while something runs, before the setup is done, or with the
        // profile gone
        assert_eq!(session_to_resume(&settings, list, StreamState::Streaming, true), None);
        let new = CoreSettings { setup_done: false, ..settings.clone() };
        assert_eq!(session_to_resume(&new, list, StreamState::Idle, true), None);
        assert_eq!(session_to_resume(&settings, &[], StreamState::Idle, true), None);
        // Off: only the session running at shutdown
        let off = CoreSettings { connect_at_startup: false, ..settings.clone() };
        assert_eq!(session_to_resume(&off, list, StreamState::Idle, true), None);
    }

    /// Turns the device's Connect automatically off
    fn not_automatic(settings: &mut CoreSettings, address: &str) {
        settings.device_modes.entry(address.into()).or_default().no_auto_connect = true;
    }

    /// Discussion #834: one device is left alone at startup and while idle,
    /// the others connect as before
    #[test]
    fn a_device_not_connected_automatically_is_left_alone() {
        crate::os::install();
        let (bose, sony) = ("C8:7B:23:4C:3E:82", "AC:80:0A:00:00:01");
        let profile = |name: &str, address: &str| CoreProfile {
            name: name.into(),
            device_address: address.into(),
            ..CoreProfile::default()
        };
        // The profile's address in lower case is the same device
        let list = [profile("Bose", &bose.to_lowercase()), profile("Sony", sony)];
        let mut settings = CoreSettings {
            setup_done: true,
            auto_reconnect: true,
            resume_session: true,
            connect_at_startup: true,
            last_profile: "Bose".into(),
            ..CoreSettings::default()
        };
        assert_eq!(session_to_resume(&settings, &list, StreamState::Idle, true).as_deref(), Some("Bose"));

        not_automatic(&mut settings, bose);
        assert_eq!(session_to_resume(&settings, &list, StreamState::Idle, true), None);
        settings.last_profile = "Sony".into();
        assert_eq!(session_to_resume(&settings, &list, StreamState::Idle, true).as_deref(), Some("Sony"));

        // The stack stays up for the other one only
        assert!(wants_idle_listen(&settings, &list, StreamState::Idle));
        assert!(!wants_idle_listen(&settings, &list[..1], StreamState::Idle));
    }

    #[test]
    fn idle_listen_and_device_back_gating() {
        crate::os::install();
        let mut settings = CoreSettings { setup_done: true, auto_reconnect: true, ..CoreSettings::default() };
        settings.last_profile = "Bose | SBC XQ".into();
        let classic = CoreProfile {
            name: "Bose | SBC XQ".into(),
            device_address: "C8:7B:23:4C:3E:82".into(),
            codec: "sbcxq".into(),
            ..CoreProfile::default()
        };
        let list = std::slice::from_ref(&classic);
        assert!(wants_idle_listen(&settings, list, StreamState::Idle));
        assert!(wants_idle_listen(&settings, list, StreamState::Error));
        // Not beside a stream, with reconnecting off (the adapter stays
        // released), or before the setup is done
        assert!(!wants_idle_listen(&settings, list, StreamState::Streaming));
        assert!(!wants_idle_listen(&settings, list, StreamState::Connecting));
        let off = CoreSettings { auto_reconnect: false, ..settings.clone() };
        assert!(!wants_idle_listen(&off, list, StreamState::Idle));
        let new = CoreSettings { setup_done: false, ..settings.clone() };
        assert!(!wants_idle_listen(&new, list, StreamState::Idle));
        // LE Audio devices only: the idle watch connects them when they ask
        // (Discussion #834); not a hearing aid alone
        let le_only = CoreProfile { le_audio: true, ..classic.clone() };
        assert!(settings.le_audio());
        assert!(wants_idle_listen(&settings, &[le_only], StreamState::Idle));
        let aid = CoreProfile { le_audio: true, hearing_aid: true, ..classic };
        assert!(!wants_idle_listen(&settings, &[aid], StreamState::Idle));

        // Manual stop grace blocks immediate DeviceBack bounce, allows later ones
        assert!(allow_device_back(true, None));
        assert!(!allow_device_back(true, Some(Instant::now())));
        if let Some(before) = Instant::now().checked_sub(MANUAL_STOP_GRACE + Duration::from_secs(1)) {
            assert!(allow_device_back(true, Some(before)));
        }
        assert!(allow_device_back(false, Some(Instant::now())));
    }

    #[test]
    fn le_watch_covers_each_earbud_and_finds_its_profile() {
        crate::os::install();
        let sets = le_sets::KnownSets::of(vec![vec!["AA:00:00:00:00:01".into(), "AA:00:00:00:00:02".into()]]);
        let le = |name: &str, addr: &str| CoreProfile {
            name: name.into(),
            device_address: addr.into(),
            le_audio: true,
            ..CoreProfile::default()
        };
        let list = vec![
            le("Buds | LE", "aa:00:00:00:00:01"),
            le("Buds | LE game", "AA:00:00:00:00:01"),
            le("Speaker | LE", "BB:00:00:00:00:01"),
            CoreProfile {
                name: "Bose | SBC".into(),
                device_address: "CC:00:00:00:00:01".into(),
                ..CoreProfile::default()
            },
            CoreProfile { hearing_aid: true, ..le("Aid", "DD:00:00:00:00:01") },
        ];
        // Both earbuds of the set, the speaker; not the classic device or
        // the hearing aid
        let mut settings = CoreSettings::default();
        let watched = le_watch_addresses(&settings, &list, &sets);
        assert_eq!(watched, ["AA:00:00:00:00:01", "AA:00:00:00:00:02", "BB:00:00:00:00:01"]);
        // Connect automatically off for the earbuds: neither one is watched
        not_automatic(&mut settings, "AA:00:00:00:00:01");
        assert_eq!(le_watch_addresses(&settings, &list, &sets), ["BB:00:00:00:00:01"]);
        // The other earbud asks: the device's last profile, else its first
        assert_eq!(
            find_le_profile(&list, "Buds | LE game", "AA:00:00:00:00:02", &sets).as_deref(),
            Some("Buds | LE game")
        );
        assert_eq!(find_le_profile(&list, "Bose | SBC", "AA:00:00:00:00:02", &sets).as_deref(), Some("Buds | LE"));
        assert_eq!(find_le_profile(&list, "", "BB:00:00:00:00:01", &sets).as_deref(), Some("Speaker | LE"));
        assert_eq!(find_le_profile(&list, "", "CC:00:00:00:00:01", &sets), None);
        assert_eq!(find_le_profile(&list, "", "DD:00:00:00:00:01", &sets), None);
    }

    #[test]
    fn secondary_and_assist_adapter_conflicts_are_caught_both_ways() {
        let in_use = vec!["USB\\LIVE_SINK".to_string()];
        assert!(CoreState::secondary_adapter_conflict("usb\\primary", Some("USB\\PRIMARY"), &in_use, "", None));
        assert!(CoreState::secondary_adapter_conflict("usb\\live_sink", None, &in_use, "", None));
        assert!(CoreState::secondary_adapter_conflict("usb\\bcast", None, &[], " USB\\BCAST ", None));
        assert!(CoreState::secondary_adapter_conflict("usb\\assist", None, &[], "", Some(" USB\\ASSIST ")));
        assert!(!CoreState::secondary_adapter_conflict("USB\\FREE", Some("USB\\PRIMARY"), &in_use, "   ", Some("")));
        assert!(!CoreState::secondary_adapter_conflict("USB\\FREE", None, &[], "USB\\BCAST", Some("USB\\ASSIST")));
        let workers = vec!["USB\\SEC".to_string()];
        assert!(CoreState::assist_adapter_in_use("usb\\sec", &workers));
        assert!(!CoreState::assist_adapter_in_use("usb\\other", &workers));
    }

    #[test]
    fn merge_settings_clears_masked_api_key_when_lm_studio_url_changes() {
        let base = CoreSettings {
            lm_studio_url: "https://trusted.local".into(),
            lm_studio_api_key: "sk-real-secret".into(),
            ..CoreSettings::default()
        };
        let mut same_url = test_ipc_settings(&base);
        same_url.lm_studio_api_key = ipc::MASKED_LM_STUDIO_KEY.into();
        let kept = merge_settings(&base, &same_url);
        assert_eq!(kept.lm_studio_api_key, "sk-real-secret");

        let mut other_url = same_url;
        other_url.lm_studio_url = "https://other.example".into();
        let cleared = merge_settings(&base, &other_url);
        assert_eq!(cleared.lm_studio_api_key, "");
    }

    /// A release profiles.json's profiles go to the UI and come back as
    /// they were: every codec option, the kept settings of other cards and
    /// the keys of a later version (only the LE Audio microphone rate older
    /// versions chose goes, as with every save)
    #[test]
    fn release_profiles_travel_to_the_ui_and_back_unchanged() {
        #[derive(serde::Deserialize)]
        struct File {
            profiles: Vec<CoreProfile>,
        }
        let file: File =
            serde_json::from_str(include_str!("../../../../crates/app/core/tests/fixtures/profiles.json")).unwrap();
        for p in &file.profiles {
            let ipc = to_ipc_profile(p, 1023);
            let back = merge_profile(Some(p), &ipc);
            let want =
                CoreProfile { mic_rate: 0, max_media_payload: Some(p.max_media_payload.unwrap_or(1023)), ..p.clone() };
            assert_eq!(back, want, "{}", p.name);
            // Onto nothing stored: the same but the later version's keys
            let fresh = merge_profile(None, &ipc);
            assert_eq!(fresh, CoreProfile { other: Default::default(), ..want }, "{}", p.name);
        }
    }
}
