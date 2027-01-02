//! The Bluetooth host: BTstack on its own thread, operated through
//! [`BtHost`].
//!
//! The run loop thread owns all BTstack state (`app::HostApp`). The calls on
//! [`BtHost`] send it jobs and wait for their outcome with timeouts, and can
//! be cancelled from another thread ([`Canceller`]) — the synchronous model
//! of v1's BtStackTransport, which core's state machine builds on. Media
//! packets take a lock-free queue ([`MediaSink`]).

#![forbid(unsafe_code)]

// What a stack is started with (crate bt-config) at its old paths
pub use bt_config::{
    APP_LOCAL_NAME, AfhClassification, AfhSource, HostConfig, LeConfig, LeKeysConfig, afh, local_name,
};
mod app;
// bt-api's role traits on BtHost (what vendor-control takes)
mod bt_api_impl;
mod btstack_codec;
mod chip_setup;
// Controller bring-up (crate bt-chips, no stack in it) at its old paths
pub use bt_chips::{
    atheros, bringup, broadcom, chips, driver_facts, driver_package, firmware_pick, intel, mediatek, probe, qualcomm,
    realtek_btnic, script, tool,
};
use bt_chips::{driver_files, mtk_debug_steps};
// The HCI capture (crate bt-hci) at its old path
pub use bt_hci::capture;
pub mod debug_command;
pub mod esco_watch;
pub mod events;
pub mod hid;
pub mod l2cap;
mod l2cap_closes;
mod l2cap_configs;
mod le;
// The key files (crate bt-store) at their old paths
pub use bt_store::{le_bond_file, le_gatt_cache, link_keys};
pub mod le_import;
pub mod le_survey;
pub mod link_details;
pub use media_queue::media;
pub mod outputs;
pub mod rfcomm;
pub mod sdp_services;
mod shared;
pub mod sink;
pub mod stall_watch;
pub mod stats;
pub mod voice;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use bt_api::a2dp::{self, A2dpSetup, CapsObserver, EndpointDef, RawSep, RemoteSeps, SepHint, SetConfiguration};
pub use bt_api::a2dp::{BusyStart, ConfigureError, ConnectFailure, ReconnectError, Reconnected};
pub use bt_api::adapter::{Canceller, FirmwareFailure, InitFailure};
pub use bt_api::avrcp::VolumeWatch;
pub use bt_api::discovery::DiscoveredDevice;
pub use bt_api::events::{Button, HostEvent, MediaKey};
pub use bt_api::on_air::{
    big_disturbed_ago, big_disturbed_within, big_set_up_ago, big_set_up_within, broadcast_on_air, last_player_command,
    note_big_slow, receiver_silenced, set_big_interleaved, set_keep_big_with_links, set_player_forward,
    set_silenced_receivers, silenced_receivers,
};
pub use bt_api::pairing::PairingBackup;
pub use bt_api::tuning::{
    CigOverrides, GAME_FLUSH_TIMEOUT_DEFAULT, SEND_LEAD_MAX, game_mic, set_buffer_margin, set_buffer_trim,
    set_cig_overrides, set_fast_realign, set_game_flush_timeout, set_game_mic, set_game_mode,
    set_game_presentation_delay, set_le_side_names, set_mic_game_any_chip, set_realign_off, set_send_lead,
};
use bt_hci::{Controller, TransportKind, TransportSource, UsbNeeds};
use bt_store::saver::{SAVE_LIMIT, Saver};
use btstack_sys::{AclState, Remote, Stack};

use app::{HostApp, Job, Setup};
pub use btstack_sys::{CtkdOutcome, ImportedLeBond, LeBondAdded, LeKeys, expect_transport_loss, set_ctkd};
use tool::Tool;

pub use bt_store::le_sets::{forget as le_forget_stored_sirk, stored_sets as le_stored_sets};
pub use capture::{HciCapture, Keep as CaptureKeep, MASKED_NOTE};
pub use driver_files::{
    LoadedFirmware, Rejected as RejectedFirmware, loaded_firmware, package_inf as driver_package_inf,
    package_version as driver_package_version,
};
pub use events::{addr_str, parse_addr};
pub use hid::{HidConfig, HidCounters, HidEvent, HidProfilerSnapshot, Passkey};
pub use l2cap::{L2capAccept, L2capCloseReason, L2capError, L2capEvent, L2capOpened, L2capReply, L2capSink};
pub use le::api::{
    LE_CONNECT_BUSY, LE_CONNECT_TIMED_OUT, LE_LINK_DOWN, LE_NO_ANSWER, LE_NO_LINK, LE_PAIRING_NOT_ASKED,
    LE_PAIRING_REFUSED, LE_SECURING_CUT,
};
pub use le::core::LeLinkParams;
pub use le::gatt_client::{GattChar as LeGattChar, GattService as LeGattService};
pub use le::iso_recv::{
    ISO_STATUS_LOST, ISO_STATUS_POSSIBLY_INVALID, ISO_STATUS_VALID, LeRxHandle, LeRxStats, LeRxStream, MAX_RX_SDU,
    RxSdu,
};
pub use le::modules::asha::{
    AshaSink, INTERVAL_20_MS as ASHA_INTERVAL_20_MS, LATENCY as ASHA_LATENCY, SDU_BYTES as ASHA_SDU_BYTES,
    SUPERVISION_TIMEOUT as ASHA_SUPERVISION_TIMEOUT, UUID_AUDIO_CONTROL_POINT as ASHA_AUDIO_CONTROL_POINT,
    UUID_AUDIO_STATUS as ASHA_AUDIO_STATUS, UUID_LE_PSM_OUT as ASHA_LE_PSM_OUT,
    UUID_READ_ONLY_PROPERTIES as ASHA_READ_ONLY_PROPERTIES, UUID_SERVICE_ASHA as ASHA_SERVICE,
    UUID_VOLUME as ASHA_VOLUME, level_of_volume as asha_level_of_volume, volume_of_level as asha_volume_of_level,
};
pub use le::{
    HearingAidAdvert, LeAddr, LeDeviceId, LeDeviceInfo, LeReconfigureError, LeScanResult, LeSduSink, LeStreamRequest,
    LeStreamStarted, LeStreamStats, LeStreamStatus,
};
pub use media::{MediaPacket, MediaSink};
pub use rfcomm::{
    MAX_SEND_BYTES as RFCOMM_MAX_SEND_BYTES, OPEN_DEADLINE as RFCOMM_OPEN_DEADLINE, RfcommCloseReason, RfcommError,
    RfcommEvent, RfcommOpened, RfcommReply, RfcommSink, is_voice_service, parse_uuid, uuid_str,
};
pub use sdp_services::{DeviceId, ID_SOURCE_BLUETOOTH, ID_SOURCE_USB, SdpRecord, ServicesError, device_id};
use shared::{CLOSING_SUSPEND, Shared, Wait};
pub use stats::{
    EncodeTiming, EncodeTotals, LinkDetails, LinkMode, LinkRadio, LinkStats, LiveCodec, MaxGauge, RemoteFeatures,
    RemoteVersion, StreamTiming, configured_media_flush_ms, media_flush_ms,
};
pub use voice::{HeadsetMic, HostError, VoiceEvent, VoiceRx, VoiceTx};

const INIT_TIMEOUT: Duration = Duration::from_secs(30);
/// No HCI event at all this long after power on: the controller does not
/// answer HCI Reset (BTstack resends it every 200 ms)
const INIT_NO_ANSWER: Duration = Duration::from_secs(5);
/// How often the wait for the initialization looks at the time
const INIT_CHECK: Duration = Duration::from_millis(100);
/// Must exceed the HCI page timeout (~20 s)
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A background auto-connect page waits up to this long before aborting so
/// user actions or another paired device connecting are not blocked for 30 s
const BACKGROUND_PAGE_TIMEOUT: Duration = Duration::from_secs(8);
/// A channel the device accepted and has not configured after this: it
/// never will (a Sony ULT WEAR answers within 50 ms, or not at all, #602).
/// The connect starts over on a new link instead of waiting for
/// CONNECT_TIMEOUT.
const CONFIG_STALL: Duration = Duration::from_secs(4);
const STREAM_TIMEOUT: Duration = Duration::from_secs(10);
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// A link whose device stopped answering ends at its supervision timeout
/// at the latest (20 s by default)
const UNANSWERED_LINK_WAIT: Duration = Duration::from_secs(25);
/// How long the AVRCP / HFP closes of an A2DP release may take before the
/// link is dropped anyway (headphones answer them in about 30 ms)
const PROFILE_CLOSE_WAIT: Duration = Duration::from_secs(1);
/// The capability discovery on an A2DP connection the device opened
const DEVICE_A2DP_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the device may take to encrypt the link itself after its
/// encryption collided with ours (MOMENTUM True Wireless 5: 3 s, #671)
const DEVICE_ENCRYPTION_WAIT: Duration = Duration::from_secs(6);
/// A job the run loop should take at once
const JOB_TIMEOUT: Duration = Duration::from_secs(5);

/// What wakes the BTstack thread after the encode thread queued a media
/// packet ([`media::queue`])
pub(crate) fn media_wake(remote: Remote) -> media::WakeFn {
    Arc::new(move || remote.wake())
}

/// An RFCOMM channel open: the BTstack thread answers by its deadline
/// (rfcomm::OPEN_DEADLINE); this only guards against a run loop that hangs
const RFCOMM_OPEN_TIMEOUT: Duration = Duration::from_secs(22);
/// One inquiry of a scan: 8 x 1.28 s = 10.24 s, BlueZ's and Android's
const INQUIRY_UNITS: u8 = 8;
/// One remote name request, then it is cancelled: a device in range answers
/// within a second or two, one that does not would hold the controller for
/// the page timeout (~20 s, gap_setup)
const NAME_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// A cancelled name request completes at once
const NAME_CANCEL_TIMEOUT: Duration = Duration::from_secs(2);
/// The name requests after an inquiry, all together: at most this long, at
/// least the scan's time left or else [`NAME_REQUESTS_AFTER`]
const NAME_REQUESTS_BUDGET: Duration = Duration::from_secs(12);
/// The name requests after the scan's last inquiry
const NAME_REQUESTS_AFTER: Duration = Duration::from_secs(5);
/// Wait for the BTstack thread to end at shutdown: 10 s while the PC is awake
const THREAD_END_STEP: Duration = Duration::from_millis(20);
const THREAD_END_STEPS: u32 = 500;
/// connect_retrying: attempts in all
pub const CONNECT_ATTEMPTS: u32 = 3;

/// A long unanswered page has already used up a full connection wait.
/// A lost link or a simultaneous incoming page can still recover quickly.
/// `unanswered`: the time spent on attempts without an answer. Pairing again
/// and waiting for the device's own link do not count.
fn retry_transient(failure: ConnectFailure, attempt: u32, unanswered: Duration) -> bool {
    attempt < CONNECT_ATTEMPTS
        && match failure {
            ConnectFailure::NoAnswer => unanswered < CONNECT_TIMEOUT,
            ConnectFailure::LinkLost | ConnectFailure::Crossed => true,
            _ => false,
        }
}

/// How long the link a device opens itself may take to come up after the
/// controller refused our page for it
const CROSSED_LINK_TIMEOUT: Duration = Duration::from_secs(5);

static FIRMWARE_FAILURE: std::sync::Mutex<Option<FirmwareFailure>> = std::sync::Mutex::new(None);

/// Why the last loader failed, after [`InitFailure::FirmwareMissing`] or
/// [`InitFailure::FirmwareFailed`]
pub fn firmware_failure() -> Option<FirmwareFailure> {
    FIRMWARE_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn set_firmware_failure(f: Option<FirmwareFailure>) {
    *FIRMWARE_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = f;
}

/// Settings and readings shared with the BTstack thread without locks
pub(crate) struct Controls {
    /// Last volume the headphones reported (0..127), -1 unknown; what the
    /// encode thread watches ([`BtHost::volume_watch`])
    pub volume: Arc<AtomicI32>,
    /// Queued volume request, -1 none
    pub volume_request: AtomicI32,
    /// Volume to set when AVRCP connects, -1 keep the headphones' own
    pub restore_volume: AtomicI32,
    /// HFP microphone gain (+VGM, 0..15) the voice link gets
    /// ([`BtHost::set_mic_gain`]); the HFP default until set
    pub mic_gain: AtomicU32,
    pub media_keys: AtomicBool,
    afh_policy: Mutex<String>,
    pub afh_version: AtomicU32,
    /// [`BtHost::set_busy_start`]
    busy_start: Mutex<Option<BusyStart>>,
    /// The stream on the link needs the radio time page scan takes
    pub quiet_scan: AtomicBool,
    /// It has to get off channels that lose packets
    pub leave_bad_channels: AtomicBool,
    /// The stream was just set up: its first Start is still to come
    first_start: AtomicBool,
    /// Upper limit of the media payload, for streams established afterwards
    pub media_payload_limit: AtomicU32,
}

impl Controls {
    pub fn afh_policy(&self) -> String {
        self.afh_policy.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn busy_start(&self) -> Option<BusyStart> {
        *self.busy_start.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// An authentication that failed because it collided with one the device
/// started (Command Disallowed, LMP transaction collision), not because the
/// device refused the link key
fn auth_collision(status: u8) -> bool {
    use btstack_sys::consts::{
        ERROR_CODE_COMMAND_DISALLOWED, ERROR_CODE_DIFFERENT_TRANSACTION_COLLISION,
        ERROR_CODE_LMP_ERROR_TRANSACTION_COLLISION,
    };
    matches!(
        status,
        ERROR_CODE_COMMAND_DISALLOWED
            | ERROR_CODE_LMP_ERROR_TRANSACTION_COLLISION
            | ERROR_CODE_DIFFERENT_TRANSACTION_COLLISION
    )
}

/// An Encryption Change that failed because the device started encryption
/// at the same moment (LMP Error / Different Transaction Collision), not
/// because the device refused the link key
pub(crate) fn encryption_collision(status: u8) -> bool {
    use btstack_sys::consts::{ERROR_CODE_DIFFERENT_TRANSACTION_COLLISION, ERROR_CODE_LMP_ERROR_TRANSACTION_COLLISION};
    matches!(status, ERROR_CODE_LMP_ERROR_TRANSACTION_COLLISION | ERROR_CODE_DIFFERENT_TRANSACTION_COLLISION)
}

/// What became of a link whose encryption collided with the device's own
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceEncryption {
    /// The device encrypted the link itself: it is ready for a connection
    Encrypted,
    /// It did not within [`DEVICE_ENCRYPTION_WAIT`], or the link went down
    NotEncrypted,
    Cancelled,
}

/// The stream of the last successful configuration, for [`BtHost::reconnect`]
struct LastStream {
    addr: [u8; 6],
    config: SetConfiguration,
    /// What the device offered then
    caps: RemoteSeps,
}

/// An A2DP connection that came up, the device's own or ours
enum A2dpUp {
    /// With the capabilities BTstack discovered
    Caps(RemoteSeps),
    /// The device configured and opened the stream itself: BTstack then
    /// discovers no capabilities, or stops discovering them
    Stream((u8, Option<Vec<u8>>)),
}

/// Outcome of a single `SET_CONFIGURATION` attempt inside [`BtHost::configure`].
enum SetConfigOutcome {
    Configured(u16),
    /// BTstack rejected the request locally with `ERROR_CODE_COMMAND_DISALLOWED`
    /// (typically because the remote device configured the stream concurrently).
    CommandDisallowed,
    Failed(ConfigureError),
}

/// What an A2DP connection the device opened brought: the stream it
/// configured itself first (replaced or taken over, never configured again:
/// SBC XQ on headphones that opened their stream before we were ready),
/// else the capabilities discovered
fn a2dp_up_from_state(s: &shared::State) -> Option<A2dpUp> {
    if let Some(configured) = s.stream_config.clone() {
        Some(A2dpUp::Stream(configured))
    } else if s.connected {
        Some(A2dpUp::Caps(s.remote_caps.clone()))
    } else {
        None
    }
}

/// The device configured and opened the stream on the current A2DP
/// connection itself
fn device_opened_stream(s: &shared::State) -> bool {
    s.stream_done == Some(true) && s.stream_config.is_some()
}

/// Why the wait for AFH before a stream's first Start is over
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfhWait {
    /// The link went down or the user cancelled
    Ended,
    /// The device started the stream itself
    Streaming,
    /// The link hops over a map as asked for
    InForce,
}

/// What ended the wait for AFH on the link `handle`; None: it goes on
fn afh_wait_over(s: &shared::State, handle: u16) -> Option<AfhWait> {
    if s.cancel || !s.connected || s.a2dp_con_handle != Some(handle) {
        Some(AfhWait::Ended)
    } else if s.streaming {
        Some(AfhWait::Streaming)
    } else if s.afh_in_force {
        Some(AfhWait::InForce)
    } else {
        None
    }
}

pub struct BtHost {
    shared: Arc<Shared>,
    controls: Arc<Controls>,
    stats: Arc<LinkStats>,
    jobs: mpsc::Sender<Job>,
    remote: Remote,
    thread: Mutex<Option<JoinHandle<()>>>,
    media: Mutex<Option<MediaSink>>,
    events: Mutex<Option<mpsc::Receiver<HostEvent>>>,
    tcp: bool,
    remote_addr: Mutex<Option<[u8; 6]>>,
    last: Mutex<Option<LastStream>>,
    capture: HciCapture,
    /// LE Audio is configured (HostConfig::le_audio was Some)
    le_on: bool,
    /// The LE core runs: LE Audio, GATT-only (HostConfig::le_gatt), or
    /// keyboards and mice (which may be LE devices) without it
    le_core_on: bool,
    /// GATT-only was configured (HostConfig::le_gatt)
    le_gatt_on: bool,
    /// HFP audio is offered (HostConfig::voice)
    voice_on: bool,
    /// The HID host runs (HostConfig::hid was Some)
    hid_on: bool,
    /// Hearing aids (HostConfig::asha)
    asha_on: bool,
    hid_counters: Arc<HidCounters>,
    hid_profiler: Arc<hid::HidProfiler>,
    /// Where the HID host's input goes (with hid_on)
    hid_sink: Option<Arc<dyn hid_input::sink::InputSink>>,
    /// What the LE worker API reads without a round trip
    le: Arc<le::core::LeShared>,
    /// More headphones (developer mode): the further headphones' slots
    outputs: Arc<outputs::OutputsShared>,
    /// Writes the pairing files; None: the BTstack thread does
    saver: Option<Arc<Saver>>,
}

/// What this stack tells a USB transport; `voice` (HostConfig::voice): USB
/// carries SCO over interface 1 (an H2 transport), otherwise it has no SCO
/// path at all
fn usb_needs(voice: bool) -> UsbNeeds {
    // Realtek controllers BTstack's driver knows, and a few others that do
    // not identify as Bluetooth class
    let mut known = btstack_sys::realtek_usb_ids();
    // Network adapters have some of these IDs, too: there the class decides
    known.retain(|&(vid, pid)| !chips::also_network(vid, pid));
    known.extend([(0x0A12, 0x0001), (0x8087, 0x0029), (0x8087, 0x0032)]);
    UsbNeeds { sco: voice, known, mediatek: chips::mediatek_usb_ids().collect() }
}

/// BTstack's Realtek firmware table: VID, PID, firmware name ("rtl8852bu_fw").
/// The callers of bt-chips hand it over as data (its `btstack_table`
/// arguments).
pub fn realtek_usb_firmware() -> &'static [(u16, u16, &'static str)] {
    btstack_sys::realtek_usb_firmware()
}

/// The BTstack thread raises its priority (MMCSS "Pro Audio" on Windows, as
/// the encode thread and the USB ACL writer: every media packet passes
/// through it) through a hook core installs, so this crate stays free of
/// Win32. What the hook returns is dropped when the thread ends.
pub type ThreadPriorityHook = fn() -> Box<dyn std::any::Any>;

static RUNLOOP_PRIORITY_HOOK: std::sync::OnceLock<ThreadPriorityHook> = std::sync::OnceLock::new();

pub fn set_runloop_priority_hook(hook: ThreadPriorityHook) {
    let _ = RUNLOOP_PRIORITY_HOOK.set(hook);
}

/// What runs when a BTstack check fails, before the process ends: the crash
/// report, from a hook core installs. Gets "BTstack check failed:
/// <file>:<line>".
pub type CheckFailedHook = fn(&str);

static CHECK_FAILED_HOOK: std::sync::OnceLock<CheckFailedHook> = std::sync::OnceLock::new();

pub fn set_check_failed_hook(hook: CheckFailedHook) {
    let _ = CHECK_FAILED_HOOK.set(hook);
}

/// On the BTstack thread
fn check_failed(reason: &str) {
    // A crash report that names the check: at once, the disk may hang
    if let Some(hook) = CHECK_FAILED_HOOK.get() {
        hook(reason);
    }
    // On Windows the hook has waited, and no time is left for this one
    if !bt_store::saver::settle_in_a_crash() {
        tracing::error!("the pairing files were not saved in time");
    }
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_else(|| ".".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectMode {
    Foreground,
    Background,
}

impl BtHost {
    /// Starts BTstack on `transport` and waits until HCI works
    pub fn start(
        config: HostConfig,
        transport: Box<dyn TransportSource>,
        stats: Arc<LinkStats>,
    ) -> Result<BtHost, InitFailure> {
        let host = BtHost::launch(config, transport, stats, None)?;
        match host.wait_init() {
            Ok(()) => Ok(host),
            Err(f) => {
                drop(host); // shuts the stack down, releasing the adapter
                Err(f)
            }
        }
    }

    /// A chip tool (crate::tool: the probe, a script) on the adapter
    /// `transport` opens, in place of HCI init. The stack is shut down
    /// afterwards, releasing the adapter. Err only when no stack could run
    /// at all.
    pub fn run_tool(
        config: HostConfig,
        transport: Box<dyn TransportSource>,
        tool: Tool,
    ) -> Result<probe::ProbeReport, InitFailure> {
        let (tx, rx) = mpsc::channel();
        let limit = tool.limit();
        let host = BtHost::launch(config, transport, Arc::new(LinkStats::default()), Some((tx, tool)))?;
        let report = rx.recv_timeout(limit).unwrap_or_else(|_| tool::failed(tool::TOO_LATE));
        drop(host);
        Ok(report)
    }

    /// BTstack on its thread with the transport: HCI init (or the Intel
    /// loader first), or with `tool` that instead, its report to the sender
    fn launch(
        mut config: HostConfig,
        transport: Box<dyn TransportSource>,
        stats: Arc<LinkStats>,
        tool: Option<(mpsc::Sender<probe::ProbeReport>, Tool)>,
    ) -> Result<BtHost, InitFailure> {
        let (probe, tool) = match tool {
            Some((tx, tool)) => (Some(tx), Some(tool)),
            None => (None, None),
        };
        let shared = Arc::new(Shared::default());
        let outputs_shared = Arc::new(outputs::OutputsShared::default());
        let controls = Arc::new(Controls {
            volume: Arc::new(AtomicI32::new(-1)),
            volume_request: AtomicI32::new(-1),
            restore_volume: AtomicI32::new(-1),
            mic_gain: AtomicU32::new(u32::from(voice::MIC_GAIN_DEFAULT)),
            media_keys: AtomicBool::new(true),
            afh_policy: Mutex::new("auto".into()),
            afh_version: AtomicU32::new(0),
            busy_start: Mutex::new(None),
            quiet_scan: AtomicBool::new(false),
            leave_bad_channels: AtomicBool::new(false),
            first_start: AtomicBool::new(false),
            media_payload_limit: AtomicU32::new(
                media::clamp_media_payload_limit(config.media_payload_limit as u32) as u32
            ),
        });
        let saver = Saver::start()
            .map_err(|e| {
                tracing::warn!("no thread to save the pairing files ({e}), audio may stop while they are saved")
            })
            .ok()
            .map(Arc::new);
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let (events_tx, events_rx) = mpsc::channel::<HostEvent>();
        let (remote_tx, remote_rx) = mpsc::channel::<(Remote, MediaSink)>();
        let shared_radio = transport.kind() == TransportKind::SharedRadio;
        let tcp = transport.kind() == TransportKind::Tcp;
        let controller = Controller::of(&*transport);
        let capture = config.capture.clone();
        let le_on = config.le_audio.is_some();
        let le_gatt_on = config.le_gatt;
        let voice_on = config.voice;
        let hid_on = config.hid.is_some();
        let asha_on = config.asha;
        // The sink is chosen here, so that the core can ask it what reached
        // Windows (hid_sink) while the engine passes input to it
        let hid_sink = config.hid.as_mut().map(|h| {
            let sink = hid::sink_for(h);
            h.sink = Some(sink.clone());
            sink
        });
        // Keyboards and mice over LE, hearing aids and GATT-only companions
        // need the LE core, also without LE Audio
        let le_core_on = le_on || hid_on || asha_on || le_gatt_on;
        let hid_counters = Arc::new(HidCounters::default());
        let hid_counters_app = hid_counters.clone();
        let hid_profiler = Arc::new(hid::HidProfiler::default());
        let hid_profiler_app = hid_profiler.clone();
        let le_shared = Arc::new(le::core::LeShared::default());
        tracing::debug!(
            "host start: transport {:?}, realtek pid 0x{:04X} files {:?}, intel loader {}, mediatek loader {}, qualcomm loader {}, atheros loader {}, realtek driver chip {:04X?}, broadcom {:04X?}, payload limit {}, le audio {}, battery {}",
            transport,
            config.realtek_pid,
            config.realtek_files,
            config.intel_loader,
            config.mediatek_loader,
            config.qualcomm_loader,
            config.atheros_loader,
            config.realtek_driver_chip,
            config.broadcom_ids,
            config.media_payload_limit,
            le_on,
            config.battery
        );
        let thread = {
            let (shared, controls, stats) = (shared.clone(), controls.clone(), stats.clone());
            let (le_shared, le_jobs) = (le_shared.clone(), jobs_tx.clone());
            let outputs_app = outputs_shared.clone();
            let le_events = events_tx.clone();
            let hid_events = events_tx.clone();
            let saver = saver.clone();
            std::thread::Builder::new()
                .name("bt-runloop".into())
                .spawn(move || {
                    let _priority = RUNLOOP_PRIORITY_HOOK.get().map(|h| h());
                    let folder = config.firmware_dir.clone().unwrap_or_else(exe_dir);
                    // A tool runs in place of the loaders and HCI init
                    let loader = match tool {
                        Some(_) => None,
                        None => chip_setup::firmware_loader(controller, &config, &folder),
                    };
                    let HostConfig {
                        link_key_file,
                        firmware_dir: _,
                        realtek_pid,
                        realtek_files,
                        realtek_firmware_file,
                        realtek_config_file,
                        intel_loader: _,
                        mediatek_loader: _,
                        qualcomm_loader: _,
                        atheros_loader: _,
                        realtek_driver_chip: _,
                        realtek_adapter: _,
                        broadcom_ids,
                        broadcom_marks,
                        media_payload_limit: _,
                        capture,
                        afh,
                        le_audio,
                        le_keys,
                        le_gatt,
                        hid,
                        asha,
                        battery,
                        voice,
                        on_loader,
                        local_name,
                        firmware_adapter,
                        a2dp,
                    } = config;
                    let failed_shared = shared.clone();
                    btstack_sys::on_check_failed(check_failed);
                    let app_saver = saver.clone();
                    let result = btstack_sys::run(move |stack, remote| {
                        // LE Audio, keyboards and mice, or the LE keys of
                        // classic devices (SM): the controller's LE support
                        // visible to BTstack (before hci_init / the transport)
                        if le_audio.is_some() || le_keys.is_some() || le_gatt || hid.is_some() || asha || shared_radio {
                            stack.set_le_hidden(false);
                        }
                        // Keyboards and mice without LE Audio: the
                        // controller resolves the private addresses of the
                        // bonded ones (LE Audio's connection code, which the
                        // hearing aids use too, works with those addresses:
                        // never with LE Audio or hearing aids)
                        if hid.is_some() && le_audio.is_none() && !asha {
                            stack.set_address_resolution_hidden(false);
                        }
                        let hid_engine =
                            hid::HidEngine::new_shared(hid.as_ref(), hid_counters_app, hid_profiler_app, hid_events, app_saver.clone());
                        let bridge_jobs = le_jobs.clone();
                        hid_engine.borrow_mut().start_bridge(move || {
                            if bridge_jobs.send(Box::new(|app, stack| app.flush_bridge(stack))).is_ok() {
                                remote.wake();
                            }
                        });
                        // HFP audio: HCI init's SCO commands (flow control,
                        // erroneous data reporting) only for a stack with voice
                        if voice {
                            stack.set_sco_hidden(false);
                        }
                        // LE Audio's profiles only with LE Audio; keyboards
                        // and mice, hearing aids, or GATT-only companions
                        // alone get the LE core (HID over GATT, ASHA, or
                        // plain scan/GATT/SM) and the bonds of le_keys
                        let audio = le_audio.is_some();
                        let le_config = le_audio.or_else(|| {
                            (hid.is_some() || asha || le_gatt).then(|| LeConfig {
                                bonds_file: le_keys.as_ref().map(|k| k.bonds_file.clone()),
                                imported_bonds_file: le_keys.as_ref().and_then(|k| k.imported_bonds_file.clone()),
                                ..LeConfig::default()
                            })
                        });
                        let le = le_config.map(|cfg| {
                            let poster = le::core::LePoster::new(le_jobs, remote);
                            let mut core = le::core::LeCore::new(
                                cfg,
                                le_shared,
                                controls.clone(),
                                poster,
                                le_events,
                                battery,
                                local_name.clone(),
                                audio,
                                asha,
                                hid.as_ref().map(|_| hid_engine.clone()),
                            );
                            core.capture = capture.clone();
                            core.saver = app_saver.clone();
                            core
                        });
                        capture.reset_tracking();
                        let logger = capture.clone();
                        let closes = shared.clone();
                        stack.set_packet_logger(Some(Box::new(move |t, incoming, p| {
                            closes.track_l2cap_closes(t, incoming, p);
                            closes.track_l2cap_configs(t, incoming, p);
                            // What the controller actually set for a link (vs
                            // what was asked): the CE-length hint is not
                            // reported back, so this shows whether an interval
                            // or latency change took
                            if incoming && t == btstack_sys::consts::HCI_EVENT_PACKET {
                                if let Some(u) = btstack_sys::events::le_connection_update_complete(p) {
                                    if u.status == 0 {
                                        tracing::info!(
                                            "LE connection update complete: handle 0x{:04x}, granted interval {:.2} ms, latency {}, supervision {} ms",
                                            u.handle,
                                            f64::from(u.interval) * 1.25,
                                            u.latency,
                                            u32::from(u.timeout) * 10,
                                        );
                                    } else {
                                        tracing::warn!(
                                            "LE connection update rejected: handle 0x{:04x}, status 0x{:02x} (the link keeps its old parameters)",
                                            u.handle,
                                            u.status,
                                        );
                                    }
                                }
                                // A Command Status that rejects the update
                                // (opcode 0x2013) yields no completion event,
                                // so the rejection would otherwise be silent
                                if let Some((status, 0x2013)) = btstack_sys::events::command_status(p)
                                    && status != 0
                                {
                                    tracing::warn!("LE connection update command rejected: status 0x{status:02x}");
                                }
                            }
                            logger.log_packet(t, incoming, p)
                        })));
                        let (sink, consumer, media_streaming) = media::queue(stats.clone(), media_wake(remote));
                        let _ = remote_tx.send((remote, sink));
                        let setup = Setup {
                            controller,
                            shared_radio,
                            link_key_file,
                            saver: app_saver,
                            firmware_dir: folder,
                            realtek_pid: if controller.is_adapter() { realtek_pid } else { 0 },
                            realtek_files,
                            realtek_firmware_file,
                            realtek_config_file,
                            broadcom_ids,
                            broadcom_marks,
                            battery,
                            voice,
                            on_loader,
                            probe,
                            local_name,
                            le_keys,
                            hid,
                            hid_engine,
                            firmware_adapter,
                            a2dp,
                        };
                        let mut app = HostApp::new(
                            shared,
                            controls,
                            stats,
                            jobs_rx,
                            events_tx,
                            consumer,
                            media_streaming,
                            setup,
                            afh,
                            le,
                        );
                        app.outputs = outputs::Outputs::new(outputs_app, app.setup.a2dp.source.clone());
                        // What this start's loader reads (the Adapters page)
                        driver_files::reset_loaded();
                        set_firmware_failure(None);
                        let backend = transport.backend(usb_needs(voice));
                        if let Some(tool) = tool {
                            // A tool, no HCI init (also over TCP: the
                            // emulator's controller)
                            stack.install_transport(backend);
                            app.start_tool(stack, tool);
                        } else if let Some(loader) = loader {
                            // A shared radio's adapter: the loader has it to
                            // itself, through the adapter's link; the shared
                            // radio opens it again afterwards
                            match transport.shared_adapter_backend(usb_needs(false)) {
                                Some(adapter) => {
                                    app.after_loader = Some(backend);
                                    stack.install_transport(adapter);
                                }
                                None => stack.install_transport(backend),
                            }
                            app.start_firmware_loader(stack, loader);
                        } else {
                            app.setup_hci_and_power_on(stack, Some(backend));
                        }
                        Box::new(app)
                    });
                    if result.is_err() {
                        failed_shared.update(|s| s.init_done = Some(Err(InitFailure::Busy)));
                    }
                    // The stores are gone: nothing is handed over any more.
                    // Here too, as nobody may wait for this thread by now.
                    if let Some(saver) = saver {
                        saver.finish();
                    }
                    tracing::info!("BTstack run loop exited");
                })
                .map_err(|_| InitFailure::Failed)?
        };
        let (remote, sink) = match remote_rx.recv_timeout(JOB_TIMEOUT) {
            Ok(r) => r,
            Err(_) => {
                let _ = thread.join();
                return Err(shared.lock().init_done.and_then(|r| r.err()).unwrap_or(InitFailure::Failed));
            }
        };
        let host = BtHost {
            shared,
            controls,
            stats,
            jobs: jobs_tx,
            remote,
            thread: Mutex::new(Some(thread)),
            media: Mutex::new(Some(sink)),
            events: Mutex::new(Some(events_rx)),
            tcp,
            remote_addr: Mutex::new(None),
            last: Mutex::new(None),
            capture,
            le_on,
            le_core_on,
            le_gatt_on,
            voice_on,
            hid_on,
            asha_on,
            hid_counters,
            hid_profiler,
            hid_sink,
            le: le_shared,
            outputs: outputs_shared,
            saver,
        };
        Ok(host)
    }

    fn wait_init(&self) -> Result<(), InitFailure> {
        let started = Instant::now();
        // Asked again and again: with a controller that sends nothing, no
        // change of the state ends the wait once INIT_NO_ANSWER has passed
        let r = self.shared.wait_checking(INIT_TIMEOUT, INIT_CHECK, false, |s| {
            if s.init_done.is_some() {
                return true;
            }
            // A controller that answers nothing will not answer later either
            s.power_on_at.is_some_and(|t| t.elapsed() >= INIT_NO_ANSWER) && self.shared.controller_events() == 0
        });
        let s = self.shared.lock();
        tracing::debug!(
            "init wait: {r:?} after {} ms, init_done {:?}, controller events {}, realtek rom {}",
            started.elapsed().as_millis(),
            s.init_done,
            self.shared.controller_events(),
            s.realtek_rom
        );
        match (r, s.init_done) {
            (_, Some(Ok(()))) => {
                tracing::info!("HCI ready after {} ms", started.elapsed().as_millis());
                Ok(())
            }
            (_, Some(Err(f))) => {
                tracing::error!("HCI initialization failed: {f:?}");
                Err(f)
            }
            (Wait::Done, None) => {
                tracing::error!(
                    "HCI initialization failed: the controller did not answer HCI Reset within {} ms",
                    INIT_NO_ANSWER.as_millis()
                );
                Err(InitFailure::NoAnswer)
            }
            _ => {
                tracing::error!("HCI initialization timed out");
                Err(InitFailure::Timeout)
            }
        }
    }

    /// Runs `f` on the BTstack thread and returns its result; None if the run
    /// loop did not take it within `timeout` (it may still run later)
    fn call<R: Send + 'static>(
        &self,
        timeout: Duration,
        f: impl FnOnce(&mut HostApp, &Stack) -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |app, stack| {
            let _ = tx.send(f(app, stack));
        });
        self.jobs.send(job).ok()?;
        self.remote.wake();
        let r = rx.recv_timeout(timeout).ok();
        if r.is_none() {
            tracing::warn!("the BTstack run loop did not take a request within {} ms", timeout.as_millis());
        }
        r
    }

    /// Runs `f` on the BTstack thread without waiting
    fn post(&self, f: impl FnOnce(&mut HostApp, &Stack) + Send + 'static) {
        if self.jobs.send(Box::new(f)).is_ok() {
            self.remote.wake();
        }
    }

    pub fn stats(&self) -> &Arc<LinkStats> {
        &self.stats
    }

    pub fn capture(&self) -> &HciCapture {
        &self.capture
    }

    pub fn canceller(&self) -> Canceller {
        let shared = self.shared.clone();
        Canceller::new(move || shared.update(|s| s.cancel = true))
    }

    /// Events that happen without a call (once; None afterwards)
    pub fn take_events(&self) -> Option<mpsc::Receiver<HostEvent>> {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The media queue's producer end, for the encode thread; give it back
    /// with [`BtHost::return_media_sink`] when the stream ends
    pub fn take_media_sink(&self) -> Option<MediaSink> {
        self.media.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn return_media_sink(&self, sink: MediaSink) {
        *self.media.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink);
    }

    pub fn hci_ready(&self) -> bool {
        self.shared.lock().hci_ready
    }

    /// The Realtek controller runs its ROM code: the firmware was not loaded
    pub fn realtek_rom_firmware(&self) -> bool {
        self.shared.lock().realtek_rom
    }

    /// The controller's own address, once it has answered
    /// The headphones' battery level in percent, once they reported it
    pub fn battery(&self) -> Option<u8> {
        self.shared.lock().battery
    }

    pub fn local_address(&self) -> Option<String> {
        self.shared.lock().local_address.clone()
    }

    /// The HCI version the controller reports (the Bluetooth core version:
    /// 12 = 5.3), once it is the running firmware's: after init, and on a
    /// Realtek adapter after the download was read back (issue #427)
    pub fn hci_version(&self) -> Option<u8> {
        let s = self.shared.lock();
        s.hci_version.filter(|_| s.hci_version_settled)
    }

    /// The controller's Bluetooth SIG company ID (its chip's maker), once it
    /// has answered Read Local Version
    pub fn controller_company(&self) -> Option<u16> {
        self.shared.lock().controller_company
    }

    /// The controller has LE Audio's isochronous channels (its supported
    /// commands at HCI init; also known with LE Audio off). Streaming still
    /// needs ISO buffers ([`BtHost::le_iso_buffers`]).
    pub fn le_audio_capable(&self) -> bool {
        self.shared.lock().le_audio_capable
    }

    // ---- RFCOMM client channels ----

    /// Opens an RFCOMM channel to the service `uuid` of `addr`, the device
    /// being streamed to, over the link the stack has to it (it never
    /// connects for this: else [`RfcommError::NotConnected`]). Answered
    /// within [`RFCOMM_OPEN_DEADLINE`]. `sink` receives the channel's data
    /// and its close, on the BTstack thread.
    pub fn rfcomm_open(&self, addr: [u8; 6], uuid: [u8; 16], sink: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        self.rfcomm_open_service(addr, rfcomm::Service::Uuid(uuid), sink)
    }

    /// [`BtHost::rfcomm_open`] of a server channel of `addr`, for a service
    /// its SDP does not list
    pub fn rfcomm_open_channel(
        &self,
        addr: [u8; 6],
        channel: u8,
        sink: RfcommSink,
    ) -> Result<RfcommOpened, RfcommError> {
        self.rfcomm_open_service(addr, rfcomm::Service::Channel(channel), sink)
    }

    fn rfcomm_open_service(
        &self,
        addr: [u8; 6],
        service: rfcomm::Service,
        sink: RfcommSink,
    ) -> Result<RfcommOpened, RfcommError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            // Only to the device being streamed to, once connected (not
            // while the connection is set up, which may be given up on):
            // its channels close with the A2DP connection (close_device)
            if app.a2dp_cid == 0 || app.remote_addr != Some(addr) || !app.shared.lock().connected {
                let _ = tx.send(Err(RfcommError::NotConnected));
                return;
            }
            app.rfcomm.open(s, addr, service, sink, tx)
        });
        match rx.recv_timeout(RFCOMM_OPEN_TIMEOUT) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // The run loop did not answer: the channel is closed if it
                // opens later
                tracing::warn!("RFCOMM: open to {} timed out", addr_str(&addr));
                Err(RfcommError::NoAnswer)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RfcommError::NotConnected),
        }
    }

    /// Queues `data` on channel `id`, without waiting: the order of the
    /// calls is the order on the air. The reply tells whether it was queued.
    pub fn rfcomm_send(&self, id: u32, data: Vec<u8>) -> RfcommReply {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            let _ = tx.send(app.rfcomm.send(s, id, &data));
        });
        RfcommReply::new(rx, JOB_TIMEOUT)
    }

    /// Closes channel `id` after what was queued before, without waiting
    /// (no [`RfcommEvent::Closed`] follows)
    pub fn rfcomm_close(&self, id: u32) -> RfcommReply {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            let _ = tx.send(app.rfcomm.close(s, id));
        });
        RfcommReply::new(rx, JOB_TIMEOUT)
    }

    // ---- classic L2CAP channels ----

    /// Opens a basic-mode L2CAP channel to `psm` of `addr`, the device being
    /// streamed to, over the link the stack has to it (it never connects
    /// for this: else [`L2capError::NotConnected`]). `sink` receives the
    /// channel's packets and its close, on the BTstack thread.
    pub fn l2cap_open(&self, addr: [u8; 6], psm: u16, sink: L2capSink) -> Result<L2capOpened, L2capError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            if !app.streams_to(addr) {
                let _ = tx.send(Err(L2capError::NotConnected));
                return;
            }
            app.l2cap.open(s, addr, psm, sink, tx)
        });
        match rx.recv_timeout(RFCOMM_OPEN_TIMEOUT) {
            Ok(r) => r,
            // The channel is closed if it opens later
            Err(mpsc::RecvTimeoutError::Timeout) => Err(L2capError::NoAnswer),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(L2capError::NotConnected),
        }
    }

    /// Channels `addr`, the device being streamed to, opens to `psm` are
    /// offered to `accept` until [`BtHost::l2cap_unlisten`] or the end of
    /// the A2DP connection. Returns the listener's id.
    pub fn l2cap_listen(&self, addr: [u8; 6], psm: u16, accept: L2capAccept) -> Result<u32, L2capError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            let r = if app.streams_to(addr) {
                app.l2cap.listen(s, addr, psm, accept)
            } else {
                Err(L2capError::NotConnected)
            };
            let _ = tx.send(r);
        });
        rx.recv_timeout(JOB_TIMEOUT).unwrap_or(Err(L2capError::NoAnswer))
    }

    pub fn l2cap_unlisten(&self, id: u32) -> L2capReply {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            let _ = tx.send(app.l2cap.unlisten(s, id));
        });
        L2capReply::new(rx, JOB_TIMEOUT)
    }

    /// Queues one packet on channel `id`, without waiting: the order of the
    /// calls is the order on the air
    pub fn l2cap_send(&self, id: u32, data: Vec<u8>) -> L2capReply {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            let _ = tx.send(app.l2cap.send(s, id, data));
        });
        L2capReply::new(rx, JOB_TIMEOUT)
    }

    /// Closes channel `id` after what was queued before, without waiting
    /// (no [`L2capEvent::Closed`] follows)
    pub fn l2cap_close(&self, id: u32) -> L2capReply {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| {
            let _ = tx.send(app.l2cap.close(s, id));
        });
        L2capReply::new(rx, JOB_TIMEOUT)
    }

    // ---- scanning ----

    /// GAP inquiry for about `seconds` ([`BtHost::scan_with`])
    pub fn scan(&self, seconds: u32) -> Vec<DiscoveredDevice> {
        self.scan_with(seconds, &mut |_| {})
    }

    /// GAP inquiry for about `seconds` (3..60): inquiries of 10.24 s one
    /// after the other, as BlueZ and Android run them (a device one misses
    /// answers the next), with the name requests for devices that did not
    /// send their name in between. `on_found` gets the list each time a
    /// device answers or a name comes, so it can be shown at once;
    /// [`BtHost::stop_scan`] ends the scan early.
    pub fn scan_with(&self, seconds: u32, on_found: &mut dyn FnMut(&[DiscoveredDevice])) -> Vec<DiscoveredDevice> {
        if !self.hci_ready() {
            return Vec::new();
        }
        let total = Duration::from_secs(seconds.clamp(3, 600).into());
        tracing::info!("starting inquiry (~{} s)", total.as_secs());
        let deadline = Instant::now() + total;
        let mut shown = self.shared.update(|s| {
            s.cancel = false;
            s.scan_stop = false;
            s.discovered.clear();
            s.discovered_paging.clear();
            s.inquiry_done = true;
            s.found_rev
        });
        let mut asked = Vec::new();
        let mut first = true;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            // The last inquiry may run a little over rather than be too
            // short to find anything
            if !first && left < Duration::from_secs(2) {
                break;
            }
            first = false;
            let units = left.as_millis().div_ceil(1280).clamp(2, INQUIRY_UNITS.into()) as u8;
            if !self.inquiry(units, &mut shown, on_found) {
                break;
            }
            let budget = deadline.saturating_duration_since(Instant::now());
            let names_until = Instant::now() + budget.clamp(NAME_REQUESTS_AFTER, NAME_REQUESTS_BUDGET);
            self.request_names(names_until, &mut asked, &mut shown, on_found);
            if self.scan_stopped() {
                break;
            }
        }
        let found = self.shared.lock().discovered.clone();
        tracing::info!("inquiry complete, {} device(s) found", found.len());
        found
    }

    /// A plain LE scan of about `seconds` (2..30), for Adapter > Share with
    /// Windows: every advertiser heard, strongest first. None while no
    /// stack runs or an LE Audio scan runs.
    pub fn le_survey(&self, seconds: u32) -> Option<Vec<le_survey::NearbyLe>> {
        if !self.hci_ready() {
            return None;
        }
        if self.call(JOB_TIMEOUT, |app, stack| app.start_le_survey(stack)) != Some(true) {
            return None;
        }
        std::thread::sleep(Duration::from_secs(seconds.clamp(2, 30).into()));
        self.call(JOB_TIMEOUT, |app, stack| app.stop_le_survey(stack))
    }

    /// Ends a running scan early: it returns what it found so far
    pub fn stop_scan(&self) {
        // cancel ends the LE scan of a scan too
        self.shared.update(|s| {
            s.scan_stop = true;
            s.cancel = true;
        });
    }

    /// The running (or last) scan was stopped
    pub fn scan_stopped(&self) -> bool {
        let s = self.shared.lock();
        s.scan_stop || s.cancel
    }

    /// Hands the scan's list to `on_found` when it changed since `shown`
    fn report_found(&self, shown: &mut u64, on_found: &mut dyn FnMut(&[DiscoveredDevice])) {
        let list = {
            let s = self.shared.lock();
            if s.found_rev == *shown {
                return;
            }
            *shown = s.found_rev;
            s.discovered.clone()
        };
        tracing::debug!("scan: {} device(s) listed", list.len());
        on_found(&list);
    }

    /// One inquiry of `units` x 1.28 s; the devices are reported as they
    /// answer. False when the scan ends here (stopped, or no inquiry).
    fn inquiry(&self, units: u8, shown: &mut u64, on_found: &mut dyn FnMut(&[DiscoveredDevice])) -> bool {
        self.shared.update(|s| s.inquiry_done = false);
        match self.call(JOB_TIMEOUT, move |_, s| s.inquiry_start(units)) {
            Some(0) => {}
            r => {
                tracing::warn!("gap_inquiry_start failed ({r:?})");
                self.shared.update(|s| s.inquiry_done = true);
                return false;
            }
        }
        let until = Instant::now() + Duration::from_millis(units as u64 * 1280 + 5000);
        loop {
            let rev = *shown;
            let w = self.shared.wait(until.saturating_duration_since(Instant::now()), false, |s| {
                s.inquiry_done || s.scan_stop || s.cancel || s.found_rev != rev
            });
            self.report_found(shown, on_found);
            if self.shared.lock().inquiry_done {
                return !self.scan_stopped();
            }
            let stopped = self.scan_stopped();
            if stopped || w == Wait::TimedOut {
                if stopped {
                    tracing::debug!("scan stopped");
                } else {
                    tracing::warn!("inquiry timed out");
                }
                self.call(Duration::from_secs(2), |_, s| s.inquiry_stop());
                // Inquiry Cancel completes it (BTstack reports that as the
                // inquiry's end)
                let _ = self.shared.wait(Duration::from_secs(2), false, |s| s.inquiry_done);
                self.shared.update(|s| s.inquiry_done = true);
                return false;
            }
        }
    }

    /// Asks the devices found without a name (none in their extended
    /// inquiry response) for it, one at a time and each once a scan: audio
    /// devices first, until `until`. Between inquiries: a page during an
    /// inquiry stalls many controllers.
    fn request_names(
        &self,
        until: Instant,
        asked: &mut Vec<[u8; 6]>,
        shown: &mut u64,
        on_found: &mut dyn FnMut(&[DiscoveredDevice]),
    ) {
        let mut ask: Vec<(bool, [u8; 6], u8, u16)> = {
            let s = self.shared.lock();
            if s.scan_stop || s.cancel {
                return;
            }
            s.discovered
                .iter()
                .filter(|d| d.name.is_empty() && !asked.contains(&d.addr))
                .filter_map(|d| {
                    let &(_, psrm, clock) = s.discovered_paging.iter().find(|x| x.0 == d.addr)?;
                    Some((d.is_audio(), d.addr, psrm, clock))
                })
                .collect()
        };
        if ask.is_empty() {
            return;
        }
        ask.sort_by_key(|x| !x.0);
        tracing::debug!("name requests: {} device(s) without a name", ask.len());
        for (audio, addr, psrm, clock) in ask {
            tracing::debug!(
                "name request: {} (audio {audio}, psrm {psrm}, clock offset 0x{clock:04X})",
                addr_str(&addr)
            );
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                tracing::info!("no time left to ask the other devices for their names");
                break;
            }
            asked.push(addr);
            self.shared.update(|s| s.name_done = false);
            if self.call(JOB_TIMEOUT, move |_, s| s.remote_name_request(&addr, psrm, clock | 0x8000)) != Some(0) {
                tracing::warn!("remote name request to {} not sent", addr_str(&addr));
                continue;
            }
            let _ = self.shared.wait(left.min(NAME_REQUEST_TIMEOUT), false, |s| s.name_done || s.scan_stop || s.cancel);
            let stopped = self.scan_stopped();
            if !self.shared.lock().name_done {
                if !stopped {
                    tracing::warn!("remote name request to {} timed out", addr_str(&addr));
                }
                // A device that does not answer would hold the controller
                // for the page timeout; cancelled, the request completes at
                // once (BTstack runs one at a time)
                self.call(JOB_TIMEOUT, move |_, s| s.cmd_remote_name_request_cancel(&addr));
                if self.shared.wait(NAME_CANCEL_TIMEOUT, false, |s| s.name_done) != Wait::Done {
                    tracing::warn!("remote name request to {} did not end", addr_str(&addr));
                    break;
                }
            }
            self.report_found(shown, on_found);
            if stopped {
                tracing::debug!("name requests stopped");
                break;
            }
        }
    }

    // ---- connection ----

    /// Connects A2DP signaling to `addr` and discovers its codecs
    pub fn connect(&self, addr: [u8; 6]) -> Result<RemoteSeps, ConnectFailure> {
        self.connect_with(addr, ConnectMode::Foreground, &|| false)
    }

    /// Background auto-connect page to `addr` with a shorter wait and
    /// interruptible polling via `cancelled`, never marking the stack stalled
    /// merely because the remote headphones are still off
    pub fn page_device(&self, addr: [u8; 6], cancelled: &dyn Fn() -> bool) -> Result<RemoteSeps, ConnectFailure> {
        self.connect_with(addr, ConnectMode::Background, cancelled)
    }

    fn connect_with(
        &self,
        addr: [u8; 6],
        mode: ConnectMode,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<RemoteSeps, ConnectFailure> {
        if cancelled() {
            return Err(ConnectFailure::Cancelled);
        }
        if !self.hci_ready() {
            tracing::debug!("connect {}: HCI not ready", addr_str(&addr));
            return Err(ConnectFailure::Other);
        }
        if self.stalled() {
            tracing::debug!("connect {}: stack stalled", addr_str(&addr));
            self.set_failure(ConnectFailure::Stalled);
            return Err(ConnectFailure::Stalled);
        }
        *self.remote_addr.lock().unwrap_or_else(|e| e.into_inner()) = Some(addr);
        self.shared.update(|s| {
            s.disconnect_occurred = false;
            s.last_connect_failure = None;
            // The link the device opened itself (turned on) is up already:
            // no Connection Complete names it
            s.target_acl_handle = s.acl_link_to(&addr);
            s.target_acl_down_reason = 0;
            s.target_auth_status = None;
            s.target_encrypted = false;
            s.target_encryption_collision = None;
            // A fresh user-initiated operation: clear a cancel left by an
            // earlier stop, or the wait below aborts at once
            s.cancel = false;
            s.connect_done = None;
        });
        tracing::info!(
            "{} {}",
            if mode == ConnectMode::Background { "paging" } else { "connecting to" },
            addr_str(&addr)
        );
        let adopted = self.caps_from_device(addr);
        self.shared.update(|s| {
            if adopted.is_none() {
                s.remote_caps = Default::default();
            }
            s.stream_done = None;
        });
        if let Some(remote) = adopted {
            return Ok(remote);
        }
        if cancelled() {
            return Err(ConnectFailure::Cancelled);
        }
        if !self.release_leftover_avdtp(addr)
            && let Err(f) = self.drop_unanswered_link(addr)
        {
            self.set_failure(f);
            return Err(f);
        }
        match self.establish_and_wait_with(addr, mode, cancelled)? {
            A2dpUp::Caps(remote) => Ok(remote),
            // Set up while BTstack discovered the capabilities for ours: our
            // connection replaces it, as above
            A2dpUp::Stream(_) => {
                tracing::info!("{} set up the stream itself during the connect: connecting again", addr_str(&addr));
                self.release_leftover_avdtp(addr);
                match self.establish_and_wait_with(addr, mode, cancelled)? {
                    A2dpUp::Caps(remote) => Ok(remote),
                    A2dpUp::Stream(_) => {
                        tracing::warn!("{} set up the stream itself again", addr_str(&addr));
                        self.abort_pending_connection();
                        self.set_failure(ConnectFailure::Other);
                        Err(ConnectFailure::Other)
                    }
                }
            }
        }
    }

    /// The capabilities of an A2DP connection the device opened itself, as
    /// headphones turned on while the PC is idle do. Closing it to open our
    /// own makes some (Sony) end the link and leave the PC's pages
    /// unanswered for a while (issue #602). None without one, or when the
    /// device configured the stream itself: our connection replaces that.
    fn caps_from_device(&self, addr: [u8; 6]) -> Option<RemoteSeps> {
        match self.a2dp_from_device(addr)? {
            A2dpUp::Caps(remote) => {
                tracing::info!("{} connected A2DP itself, connecting over it", addr_str(&addr));
                Some(remote)
            }
            A2dpUp::Stream(_) => None,
        }
    }

    fn set_failure(&self, f: ConnectFailure) {
        self.shared.update(|s| s.last_connect_failure = Some(f));
    }

    pub fn last_connect_failure(&self) -> Option<ConnectFailure> {
        self.shared.lock().last_connect_failure
    }

    /// Opens our A2DP connection to `addr` and waits for its capabilities,
    /// or for the stream the device sets up itself meanwhile
    fn establish_and_wait(&self, addr: [u8; 6]) -> Result<A2dpUp, ConnectFailure> {
        self.establish_and_wait_with(addr, ConnectMode::Foreground, &|| false)
    }

    fn establish_and_wait_with(
        &self,
        addr: [u8; 6],
        mode: ConnectMode,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<A2dpUp, ConnectFailure> {
        let started = Instant::now();
        if let Err(f) = self.wait_for_closing_link_until(addr, cancelled) {
            self.set_failure(f);
            return Err(f);
        }
        if cancelled() {
            self.set_failure(ConnectFailure::Cancelled);
            return Err(ConnectFailure::Cancelled);
        }
        match self.call(JOB_TIMEOUT, move |app, s| app.establish(s, addr)) {
            Some(Ok(())) => {}
            r => {
                tracing::warn!("a2dp_source_establish_stream failed ({r:?})");
                self.set_failure(ConnectFailure::Other);
                return Err(ConnectFailure::Other);
            }
        }
        let waited = self.wait_for_connect_with(mode, cancelled);
        // An SDP query that never opened its channel leaves it armed
        self.call(Duration::from_secs(2), |_, s| s.secure_next_sdp(None));
        let waited = match waited {
            Ok(w) => w,
            Err((cid, waited)) => {
                tracing::warn!(
                    "the device accepted channel 0x{cid:04x} but has not configured it after {} ms: dropping the link to start over",
                    waited.as_millis()
                );
                self.abort_pending_connection();
                self.set_failure(ConnectFailure::LinkLost);
                return Err(ConnectFailure::LinkLost);
            }
        };
        match waited {
            Wait::Done => {}
            w => {
                let cancelled = w == Wait::Cancelled || cancelled();
                tracing::warn!("connection {}", if cancelled { "cancelled" } else { "timed out" });
                let stuck = if cancelled {
                    false
                } else {
                    match mode {
                        ConnectMode::Foreground => self.check_stalled(addr),
                        ConnectMode::Background => self.check_background_stalled(),
                    }
                };
                if !stuck && !cancelled {
                    // An answer that never came (e.g. a lost SDP response)
                    self.set_failure(ConnectFailure::LinkLost);
                    self.classify_link_lost();
                }
                let f = if stuck {
                    ConnectFailure::Stalled
                } else if cancelled {
                    ConnectFailure::Cancelled
                } else {
                    self.last_connect_failure().unwrap_or(ConnectFailure::LinkLost)
                };
                tracing::debug!(
                    "connect {}: wait ended {w:?} after {} ms, stuck {stuck}, failure {f:?}",
                    addr_str(&addr),
                    started.elapsed().as_millis()
                );
                self.abort_pending_connection();
                let f = if !stuck && !cancelled && mode == ConnectMode::Foreground && self.page_outlived_cancel() {
                    ConnectFailure::Stalled
                } else {
                    f
                };
                // Set after the abort, whose failed CONNECTION_ESTABLISHED is
                // classified as a lost link
                self.set_failure(f);
                return Err(f);
            }
        }
        let opened = {
            let s = self.shared.lock();
            (s.connect_done != Some(true) && device_opened_stream(&s)).then(|| s.stream_config.clone()).flatten()
        };
        if let Some(configured) = opened {
            // Issue #775: headphones turned back on (EDIFIER W830NB) did so
            // during our capability discovery, which BTstack then left
            // unfinished, and nothing came until the wait timed out
            tracing::info!(
                "{} configured and opened the stream itself during the capability discovery",
                addr_str(&addr)
            );
            return Ok(A2dpUp::Stream(configured));
        }
        if self.shared.lock().connect_done != Some(true) {
            self.classify_link_lost();
            let f = self.last_connect_failure().unwrap_or(ConnectFailure::Other);
            tracing::debug!("connect {}: failed after {} ms ({f:?})", addr_str(&addr), started.elapsed().as_millis());
            self.abort_pending_connection();
            self.set_failure(f);
            return Err(f);
        }
        let caps = self.shared.lock().remote_caps.clone();
        tracing::debug!(
            "connect {}: signaling up after {} ms, remote caps {caps:?}",
            addr_str(&addr),
            started.elapsed().as_millis()
        );
        Ok(A2dpUp::Caps(caps))
    }

    /// Waits for the connect to finish, or for the stream the device opens
    /// itself, up to `CONNECT_TIMEOUT` (or `BACKGROUND_PAGE_TIMEOUT` when
    /// background paging). Err: a channel on the target link stalled
    /// ([`CONFIG_STALL`]), with its ID and wait.
    fn wait_for_connect_with(&self, mode: ConnectMode, cancelled: &dyn Fn() -> bool) -> Result<Wait, (u16, Duration)> {
        let (timeout, slice) = match mode {
            ConnectMode::Foreground => (CONNECT_TIMEOUT, Duration::from_millis(250)),
            ConnectMode::Background => (BACKGROUND_PAGE_TIMEOUT, Duration::from_millis(100)),
        };
        let deadline = Instant::now() + timeout;
        loop {
            if cancelled() {
                return Ok(Wait::Cancelled);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let w = self.shared.wait(left.min(slice), true, |s| s.connect_done.is_some() || device_opened_stream(s));
            if w != Wait::TimedOut {
                return Ok(w);
            }
            if cancelled() {
                return Ok(Wait::Cancelled);
            }
            if left <= slice {
                return Ok(Wait::TimedOut);
            }
            let handle = self.shared.lock().target_acl_handle;
            if let Some(stall) = handle.and_then(|h| self.shared.l2cap_config_stalled(h, CONFIG_STALL)) {
                return Err(stall);
            }
        }
    }

    /// Waits until a link to `addr` that is going down has gone. BTstack
    /// drops a Create Connection meanwhile without a word: the SDP query
    /// behind it then waits for a link nobody pages, every later connection
    /// queues behind that query, and nothing moves until the device connects
    /// by itself (a session restarted just after its link came up).
    fn wait_for_closing_link_until(&self, addr: [u8; 6], cancelled: &dyn Fn() -> bool) -> Result<(), ConnectFailure> {
        let deadline = Instant::now() + DISCONNECT_TIMEOUT;
        let mut last_kick = Instant::now();
        while self.call(Duration::from_secs(2), move |_, s| s.acl_state(&addr)) == Some(AclState::Closing) {
            if self.shared.lock().cancel || cancelled() {
                return Err(ConnectFailure::Cancelled);
            }
            if Instant::now() >= deadline {
                tracing::warn!("the link to {} did not go down", addr_str(&addr));
                // A link stuck Closing outlives paging retries on this stack:
                // mark it stalled so the session restarts the stack (HCI
                // reset) before connecting again
                self.shared.update(|s| s.stalled = true);
                return Err(ConnectFailure::LinkLost);
            }
            // Re-send the disconnect about once a second: the first one can
            // go into a USB-suspended controller that never wakes for it, a
            // later transfer does wake it (and the command then lands)
            if last_kick.elapsed() >= Duration::from_secs(1)
                && let Some(handle) = self.shared.lock().acl_link_to(&addr)
            {
                last_kick = Instant::now();
                let _ = self.call(Duration::from_secs(2), move |_, s| {
                    s.disconnect(handle);
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    /// LinkLost -> Refused when the device ended the link itself
    fn classify_link_lost(&self) {
        if self.last_connect_failure() != Some(ConnectFailure::LinkLost) {
            return;
        }
        // L2CAP reports a link that went down as "baseband disconnect" before
        // HCI Disconnection Complete reaches us: wait for it to learn why
        self.shared.wait(Duration::from_millis(1000), false, |s| {
            s.target_acl_down_reason != 0 || s.target_acl_handle.is_none()
        });
        let reason = self.shared.lock().target_acl_down_reason;
        tracing::debug!("link lost: ACL down reason 0x{reason:02X} ({})", events::hci_error_string(reason));
        use btstack_sys::consts::*;
        if matches!(
            reason,
            ERROR_CODE_REMOTE_USER_TERMINATED_CONNECTION
                | ERROR_CODE_REMOTE_DEVICE_TERMINATED_CONNECTION_DUE_TO_LOW_RESOURCES
                | ERROR_CODE_REMOTE_DEVICE_TERMINATED_CONNECTION_DUE_TO_POWER_OFF
        ) {
            tracing::info!("the device ended the link itself (0x{reason:02x})");
            self.set_failure(ConnectFailure::Refused);
        }
    }

    /// The stack cannot be used any more: the transport lost the adapter, or
    /// a connect wait timed out on a controller that stopped answering. Shut
    /// down and start a new BtHost.
    pub fn stalled(&self) -> bool {
        self.shared.lock().stalled
    }

    /// After a connect wait timed out: is the stack stuck rather than the
    /// remote silent? Sets stalled.
    fn check_stalled(&self, addr: [u8; 6]) -> bool {
        if self.stalled() {
            return true;
        }
        let why = match self.call(Duration::from_secs(2), move |_, s| s.acl_state(&addr)) {
            None => Some("the BTstack run loop does not respond"),
            // A page can outrun the page timeout and still end (issue #86:
            // 27 s on an RTL8761B): the abort cancels it, and a retry needs
            // no new stack while the controller answers
            Some(_) if !self.controller_responds(Duration::from_secs(2)) => {
                Some("the controller does not answer HCI commands")
            }
            // A failed page ends the wait: neither a link nor a page means
            // the connection never paged (wait_for_closing_link), and only
            // a new stack or the device itself moves it
            Some(AclState::None) => Some("the connection never paged the device"),
            _ => None,
        };
        let Some(why) = why else {
            tracing::debug!("stall check: the stack answers, the remote was silent");
            return false;
        };
        tracing::error!("Bluetooth stack stalled: {why}");
        self.shared.update(|s| s.stalled = true);
        true
    }

    /// Background page stall check: only marks stalled when the controller
    /// stops answering HCI commands, never because remote headphones stayed off
    fn check_background_stalled(&self) -> bool {
        if self.stalled() {
            return true;
        }
        if !self.controller_responds(Duration::from_secs(2)) {
            tracing::error!("Bluetooth stack stalled: the controller does not answer HCI commands");
            self.shared.update(|s| s.stalled = true);
            return true;
        }
        false
    }

    /// After the abort of a timed out connection: a page its cancel did not
    /// end stays in the way of every retry. Sets stalled.
    fn page_outlived_cancel(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.call(Duration::from_secs(2), |app, s| app.still_paging(s)) == Some(true) {
            if Instant::now() >= deadline {
                tracing::error!("Bluetooth stack stalled: the controller never finished the connection");
                self.shared.update(|s| s.stalled = true);
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Whether the controller still answers an HCI command (Read BD_ADDR)
    /// within `timeout`; false when the adapter is gone or BTstack can no
    /// longer send commands (e.g. after the PC slept with the adapter open)
    pub fn controller_responds(&self, timeout: Duration) -> bool {
        if !self.hci_ready() || self.stalled() {
            return false;
        }
        let deadline = Instant::now() + timeout;
        self.shared.update(|s| {
            s.probe_answered = false;
            s.probe_pending = true;
        });
        // A command still waiting for its answer holds the next one back
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.call(left.max(Duration::from_millis(1)), |app, s| app.probe(s)) {
                Some(true) => break,
                Some(false) if !left.is_zero() => std::thread::sleep(Duration::from_millis(50)),
                _ => {
                    tracing::warn!("no HCI command could be sent for {} ms", timeout.as_millis());
                    self.shared.update(|s| s.probe_pending = false);
                    return false;
                }
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let answered = self.shared.wait(left, false, |s| s.probe_answered) == Wait::Done;
        self.shared.update(|s| s.probe_pending = false);
        if !answered {
            tracing::warn!("the controller did not answer HCI Read BD_ADDR within {} ms", timeout.as_millis());
        } else {
            tracing::debug!(
                "controller probe: answered within {} ms",
                timeout.saturating_sub(deadline.saturating_duration_since(Instant::now())).as_millis()
            );
        }
        answered
    }

    /// [`BtHost::connect`], tried again after a transient failure (no answer,
    /// link lost) up to [`CONNECT_ATTEMPTS`] times: a link can fail right
    /// after it came up and work on the next attempt. After an
    /// authentication failure (stale link key: the device was reset or paired
    /// elsewhere) the key is dropped and pairing tried once more; when that
    /// pairing fails too (the device is not in pairing mode), the key is
    /// stored again. An authentication that collided with the device's own
    /// (Command Disallowed, LMP transaction collision: the key is fine) is
    /// tried once more with the key kept.
    pub fn connect_retrying(
        &self,
        addr: [u8; 6],
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
    ) -> Result<RemoteSeps, ConnectFailure> {
        let mut dropped = None;
        let result = self.connect_retrying_keys(addr, cancelled, on_retry, &mut dropped);
        if result.is_err()
            && let Some((key, key_type)) = dropped
        {
            let restored = self
                .call(Duration::from_secs(2), move |_, s| {
                    // A key from a pairing that did succeed stays
                    let absent = s.link_key(&addr).is_none();
                    if absent {
                        s.store_link_key(&addr, &key, key_type);
                    }
                    absent
                })
                .unwrap_or(false);
            if restored {
                tracing::info!("pairing again failed: the dropped link key of {} is stored again", addr_str(&addr));
            }
        }
        result
    }

    /// The HCI status of the failed authentication on the link just tried.
    /// BTstack reports the failed L2CAP channel before the Authentication
    /// Complete reaches our handler, so it may take a moment.
    fn target_auth_status(&self) -> Option<u8> {
        let _ = self.shared.wait(Duration::from_millis(300), false, |s| s.target_auth_status.is_some());
        self.shared.lock().target_auth_status
    }

    fn connect_retrying_keys(
        &self,
        addr: [u8; 6],
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
        dropped: &mut Option<([u8; 16], i32)>,
    ) -> Result<RemoteSeps, ConnectFailure> {
        let mut repaired = false;
        let mut collided = false;
        let mut crossed = false;
        let mut paged_again = false;
        let mut older_key_tried = false;
        // The key that just failed is one an LE pairing derived
        let mut failed_key_from_le = false;
        let mut attempt = 1;
        let mut unanswered = Duration::ZERO;
        loop {
            if cancelled() {
                return Err(ConnectFailure::Cancelled);
            }
            let started = Instant::now();
            // A link already up: the one a codec switch kept, which the
            // device may still be closing
            let reused = self.shared.lock().acl_link_to(&addr).is_some();
            let err = match self.connect(addr) {
                Ok(caps) => return Ok(caps),
                Err(e) => e,
            };
            tracing::debug!(
                "connect attempt {attempt}/{CONNECT_ATTEMPTS} to {}: {err:?} (re-paired {repaired})",
                addr_str(&addr)
            );
            if cancelled() {
                return Err(ConnectFailure::Cancelled);
            }
            if err == ConnectFailure::AuthFailed
                && !collided
                && let Some(status) = self.encryption_collided()
            {
                // Issue #671: the device paged the PC and encrypted the link
                // at the moment we did. The key is fine: pairing again would
                // drop it and fail on headphones not in pairing mode.
                collided = true;
                tracing::warn!(
                    "encryption collided with the device's own (0x{status:02X}): waiting for the device to encrypt the link"
                );
                on_retry(attempt + 1, CONNECT_ATTEMPTS);
                match self.wait_for_device_encryption(addr, cancelled) {
                    DeviceEncryption::Cancelled => return Err(ConnectFailure::Cancelled),
                    DeviceEncryption::Encrypted => {
                        tracing::info!("the device encrypted the link itself: connecting over it");
                    }
                    DeviceEncryption::NotEncrypted => {
                        tracing::info!("the device did not encrypt the link: connecting over a new link");
                        self.drop_acl_link(Duration::from_secs(5));
                        for _ in 0..10 {
                            if cancelled() {
                                return Err(ConnectFailure::Cancelled);
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
                continue;
            }
            if err == ConnectFailure::AuthFailed && !repaired {
                let status = self.target_auth_status();
                let collision = status.is_some_and(auth_collision);
                // The stored key encrypted the link: the device took it, and
                // the failure came from the link going down (BTstack drops a
                // link when the device's RFCOMM request reaches the host
                // before the Encryption Change). Pairing again would drop a
                // good key and fail on headphones not in pairing mode.
                let encrypted = self.shared.lock().target_encrypted;
                if (collision || encrypted) && !collided {
                    collided = true;
                    if encrypted {
                        tracing::warn!(
                            "authentication failed (0x{:02X}) after the stored link key encrypted the link: trying again with it",
                            status.unwrap_or(0)
                        );
                    } else {
                        tracing::warn!(
                            "authentication collided with the device's own (0x{:02X}): trying again with the stored link key",
                            status.unwrap_or(0)
                        );
                    }
                    on_retry(attempt + 1, CONNECT_ATTEMPTS);
                    self.drop_acl_link(Duration::from_secs(5));
                    for _ in 0..10 {
                        if cancelled() {
                            return Err(ConnectFailure::Cancelled);
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    continue;
                }
                // Issue #671: an LE pairing replaced the classic key with
                // one derived from it, and the device (OnePlus Buds Pro 4)
                // kept using its older one. That key comes back once
                // before pairing again, which needs pairing mode.
                if !older_key_tried {
                    older_key_tried = true;
                    // JBL Tour Pro 3 agree to a derived key over LE and turn
                    // it down here: remembered, so their next LE pairing
                    // leaves the classic key alone (the store logs it). Not
                    // when the key encrypted the link or the authentication
                    // collided: the device took the key (#602).
                    failed_key_from_le = app::key_turned_down(collision, encrypted)
                        && self
                            .call(Duration::from_secs(2), move |_, s| s.refuse_link_key_from_le(&addr))
                            .unwrap_or(false);
                    // A restored older key (#671) leaves the mark: the
                    // derived key was turned down all the same
                    let restored = self
                        .call(Duration::from_secs(2), move |_, s| s.restore_replaced_link_key(&addr))
                        .unwrap_or(false);
                    if restored {
                        failed_key_from_le = false;
                        tracing::warn!(
                            "authentication failed with the link key an LE pairing gave: trying the older one again"
                        );
                        on_retry(attempt + 1, CONNECT_ATTEMPTS);
                        self.drop_acl_link(Duration::from_secs(5));
                        for _ in 0..10 {
                            if cancelled() {
                                return Err(ConnectFailure::Cancelled);
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    }
                }
                repaired = true;
                tracing::warn!("authentication failed, dropping the stored link key and pairing again");
                tracing::debug!("authentication status {status:02X?}");
                *dropped = self
                    .call(Duration::from_secs(2), move |_, s| {
                        let key = s.link_key(&addr);
                        s.drop_link_key(&addr);
                        key
                    })
                    .flatten();
                if failed_key_from_le {
                    // Not stored again when the pairing fails: the device
                    // does not take it, and with no key it pairs once in
                    // pairing mode
                    *dropped = None;
                }
                on_retry(attempt + 1, CONNECT_ATTEMPTS);
                self.drop_acl_link(Duration::from_secs(5));
                continue;
            }
            if err == ConnectFailure::Refused && reused && !paged_again {
                // Issue #671: after a codec switch kept the link, Sennheiser
                // MOMENTUM headphones ended it as the new connection began
                // (the profiles of the stream before had just closed). A new
                // page a moment later connects.
                paged_again = true;
                tracing::info!("the device ended the link that was already up: connecting again with a new link");
                on_retry(attempt + 1, CONNECT_ATTEMPTS);
                self.drop_acl_link(Duration::from_secs(5));
                for _ in 0..10 {
                    if cancelled() {
                        return Err(ConnectFailure::Cancelled);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
            if err == ConnectFailure::Crossed && !crossed {
                // Headphones that were just turned on page the PC they used
                // last. The controller then refuses our page, and the link
                // of theirs comes up a moment later: connect over that one.
                crossed = true;
                let up = self.shared.wait(CROSSED_LINK_TIMEOUT, true, |s| s.acl_link_to(&addr).is_some());
                if up == Wait::Cancelled || cancelled() {
                    return Err(ConnectFailure::Cancelled);
                }
                tracing::info!(
                    "the device was connecting at the same moment: {}",
                    if up == Wait::Done {
                        "connecting over its link"
                    } else {
                        "its link did not come up, trying again"
                    }
                );
                continue;
            }
            if err == ConnectFailure::NoAnswer {
                unanswered += started.elapsed();
            }
            if !retry_transient(err, attempt, unanswered) {
                tracing::debug!(
                    "connect: stopping after {attempt} attempt(s), {} ms without an answer ({err:?})",
                    unanswered.as_millis()
                );
                return Err(err);
            }
            tracing::warn!("connection attempt {attempt}/{CONNECT_ATTEMPTS} failed ({err:?}), trying again");
            attempt += 1;
            on_retry(attempt, CONNECT_ATTEMPTS);
            self.drop_acl_link(Duration::from_secs(5));
            // Give both controllers a moment before paging again
            for _ in 0..10 {
                if cancelled() {
                    return Err(ConnectFailure::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// HCI Disconnect of the ACL link to the last remote, waiting for
    /// Disconnection Complete. A link that came up and then went silent
    /// otherwise stays until the supervision timeout, and the next attempt
    /// would reuse it. Closing the profiles does not end a link either:
    /// BTstack looks for an idle one only once, 10 s after it came up, so
    /// the link of a stream stays and keeps the headphones from going to
    /// another device (issue #270).
    ///
    /// AVRCP and HFP closes sent with the A2DP release are given
    /// [`PROFILE_CLOSE_WAIT`] to be confirmed first: Airoha-based Sony
    /// headphones stopped answering pages, also from phones, after the link
    /// went down 20 ms after those closes (issue #602). The L2CAP channels
    /// closed on the way (RFCOMM's goes after its last DLC) are confirmed
    /// within the same time.
    pub fn drop_acl_link(&self, timeout: Duration) {
        if !self.hci_ready() {
            return;
        }
        let started = Instant::now();
        let closing = self.shared.lock().profiles_closing;
        if closing != 0 {
            let done = self.shared.wait(PROFILE_CLOSE_WAIT, false, |s| s.profiles_closing == 0);
            tracing::debug!(
                "drop ACL: profile closes 0x{closing:02X} {} after {} ms",
                if done == Wait::Done { "confirmed" } else { "not confirmed" },
                started.elapsed().as_millis()
            );
        }
        // BTstack sends the channel closes that follow a confirmed one (the
        // RFCOMM multiplexer's) in the same run loop pass: a job runs after
        // them
        let _ = self.call(Duration::from_secs(2), |_, _| ());
        let open = self.shared.l2cap_closes_open();
        if open != 0 {
            let left = PROFILE_CLOSE_WAIT.saturating_sub(started.elapsed()).max(Duration::from_millis(200));
            let done = self.shared.wait_l2cap_closes(left);
            tracing::debug!(
                "drop ACL: {open} L2CAP close(s) {} after {} ms",
                if done == Wait::Done { "confirmed" } else { "not confirmed" },
                started.elapsed().as_millis()
            );
        }
        self.shared.update(|s| {
            s.acl_down = false;
            s.profiles_closing = 0;
        });
        if self.call(Duration::from_secs(2), |app, s| app.drop_acl(s)) != Some(true) {
            tracing::debug!("drop ACL: no link to drop");
            return;
        }
        if self.shared.wait(timeout, false, |s| s.acl_down) != Wait::Done {
            tracing::warn!("no Disconnection Complete within {} ms", timeout.as_millis());
            // One more disconnect (the first can go into a USB-suspended
            // controller that never wakes for it), then give the stack up
            // as stalled: the session restarts it (HCI reset) instead of
            // paging against a link that never goes down
            let _ = self.call(Duration::from_secs(2), |app, s| app.drop_acl(s));
            if self.shared.wait(Duration::from_secs(2), false, |s| s.acl_down) != Wait::Done {
                tracing::warn!("drop ACL: the link still did not go down; the stack will be restarted");
                self.shared.update(|s| s.stalled = true);
            }
        }
    }

    /// Closes an AVDTP connection BTstack still knows for `addr`. False when
    /// the device did not confirm the release: BTstack keeps the connection
    /// and refuses a new one on that link.
    fn release_leftover_avdtp(&self, addr: [u8; 6]) -> bool {
        self.shared.update(|s| s.released = false);
        let Some(wait) = self.call(Duration::from_secs(2), move |app, s| app.release_leftover(s, addr)).flatten()
        else {
            return true;
        };
        tracing::debug!("leftover AVDTP connection to {} released (wait {wait})", addr_str(&addr));
        // An open signaling channel is released asynchronously; one that
        // never opened is freed at once
        let mut answered = true;
        if wait && self.shared.wait(DISCONNECT_TIMEOUT, false, |s| s.released) != Wait::Done {
            tracing::warn!("leftover AVDTP release timed out");
            answered = false;
        }
        self.call(Duration::from_secs(2), |app, s| app.forget_connection(s));
        self.shared.update(|s| {
            s.connected = false;
            s.streaming = false;
            s.disconnect_occurred = false;
            s.connect_done = None;
            s.stream_done = None;
            s.stream_config = None;
        });
        answered
    }

    /// Ends the link to `addr` after the device left a release unconfirmed,
    /// and waits until it is down. Issue #671: MOMENTUM True Wireless 5
    /// stopped answering on the link after a host-timed aptX Adaptive
    /// stream was suspended. They paged the PC again once the link timed
    /// out (20 s); until then every connect over the old link failed and
    /// ended with the pairing-mode error.
    fn drop_unanswered_link(&self, addr: [u8; 6]) -> Result<(), ConnectFailure> {
        let Some(handle) = self.shared.lock().acl_link_to(&addr) else {
            return Ok(());
        };
        tracing::warn!("{} does not answer on its link: dropping it before connecting again", addr_str(&addr));
        self.call(Duration::from_secs(2), move |_, s| s.disconnect(handle));
        let down = self.shared.wait(UNANSWERED_LINK_WAIT, true, |s| s.acl_link_to(&addr) != Some(handle));
        // The new connect looks at its own link only
        self.shared.update(|s| {
            s.target_acl_handle = s.acl_link_to(&addr);
            s.target_acl_down_reason = 0;
            s.disconnect_occurred = false;
        });
        match down {
            Wait::Done => Ok(()),
            Wait::Cancelled => Err(ConnectFailure::Cancelled),
            Wait::TimedOut => {
                tracing::warn!("the link to {} did not go down", addr_str(&addr));
                Err(ConnectFailure::LinkLost)
            }
        }
    }

    /// Closes the classic link to `addr` that no stream uses, for its LE
    /// side: JBL Tour Pro 3 (Airoha) left LE connects unanswered while the
    /// classic link of a finished stream stayed up (HFP held it), and their
    /// earbud stopped advertising over LE. The link of the last stream goes
    /// as at a stream's end (profile closes confirmed first, issue #602),
    /// another one at once. True if a link was up.
    pub fn release_classic_link(&self, addr: [u8; 6]) -> bool {
        let Some(handle) = self.shared.lock().acl_link_to(&addr) else {
            return false;
        };
        tracing::info!("{}: closing its classic link", addr_str(&addr));
        let ours = self.call(Duration::from_secs(2), move |app, _| app.remote_addr == Some(addr)) == Some(true);
        if ours {
            self.drop_acl_link(Duration::from_secs(3));
        }
        if self.shared.lock().acl_link_to(&addr) == Some(handle) {
            self.call(Duration::from_secs(2), move |_, s| s.disconnect(handle));
            if self.shared.wait(Duration::from_secs(3), true, |s| s.acl_link_to(&addr) != Some(handle)) != Wait::Done {
                tracing::warn!("the classic link to {} did not go down", addr_str(&addr));
            }
        }
        true
    }

    /// After a failed or timed-out connect the AVDTP connection may still be
    /// alive inside BTstack, and the next establish would fail with
    /// COMMAND_DISALLOWED. Also the disconnect of a live one.
    fn abort_pending_connection(&self) {
        self.shared.update(|s| s.released = false);
        let wait = self.call(JOB_TIMEOUT, |app, s| app.abort(s)).unwrap_or(false);
        tracing::debug!("abort pending connection: release wait {wait}");
        // A plain wait, not a cancellable one: cleanup must finish even when
        // a user stop latched the cancel
        if wait && self.shared.wait(DISCONNECT_TIMEOUT, false, |s| s.released) != Wait::Done {
            tracing::warn!("AVDTP signaling release timed out");
        }
        // This was never a live stream: the release / HCI disconnect handlers
        // must not make the streaming loop think a connection was lost
        self.call(Duration::from_secs(2), |app, s| app.forget_connection(s));
        self.shared.update(|s| {
            s.connected = false;
            s.streaming = false;
            s.disconnect_occurred = false;
            s.connect_done = None;
            s.stream_done = None;
            s.stream_config = None;
        });
    }

    /// SET_CONFIGURATION and wait for the stream. Returns the media payload
    /// size to encode for.
    ///
    /// If the remote device already sent `AVDTP_SI_SET_CONFIGURATION` during the
    /// window between capability discovery and this call (moving BTstack out of
    /// `A2DP_DISCOVERY_DONE`), adopts that stream when it matches `config` or
    /// replaces only the AVDTP signaling channel on the existing ACL link and
    /// configures once cleanly.
    pub fn configure(&self, config: &SetConfiguration) -> Result<u16, ConfigureError> {
        if !self.shared.lock().connected {
            tracing::debug!("configure: not connected");
            return Err(ConfigureError::NotConnected);
        }
        tracing::debug!("configure: {config:?}");
        if let Some(theirs) = self.shared.lock().stream_config.clone() {
            return self.resolve_remote_configured(config, theirs);
        }
        match self.send_and_wait_set_config(config) {
            SetConfigOutcome::Configured(mtu) => Ok(mtu),
            SetConfigOutcome::CommandDisallowed => {
                if let Some(theirs) = self.shared.lock().stream_config.clone() {
                    self.resolve_remote_configured(config, theirs)
                } else {
                    Err(ConfigureError::Refused)
                }
            }
            SetConfigOutcome::Failed(e) => Err(e),
        }
    }

    fn send_and_wait_set_config(&self, config: &SetConfiguration) -> SetConfigOutcome {
        self.shared.update(|s| s.stream_done = None);
        let c = config.clone();
        match self.call(JOB_TIMEOUT, move |app, s| app.set_config(s, &c)) {
            Some(0) => {}
            Some(status) if status == btstack_sys::consts::ERROR_CODE_COMMAND_DISALLOWED => {
                tracing::warn!("set configuration disallowed (0x{status:02x})");
                return SetConfigOutcome::CommandDisallowed;
            }
            r => {
                tracing::warn!("set configuration failed ({r:?})");
                return SetConfigOutcome::Failed(ConfigureError::Refused);
            }
        }
        if self.shared.wait(STREAM_TIMEOUT, true, |s| s.stream_done.is_some()) != Wait::Done {
            tracing::warn!("stream configuration timed out or cancelled");
            return SetConfigOutcome::Failed(ConfigureError::NoAnswer);
        }
        let s = self.shared.lock();
        if s.stream_done != Some(true) {
            tracing::debug!("configure: stream not established ({:?})", s.stream_done);
            return SetConfigOutcome::Failed(ConfigureError::Refused);
        }
        let mtu = s.media_mtu;
        let caps = s.remote_caps.clone();
        drop(s);
        tracing::debug!("configure: stream established, media payload {mtu}");
        self.controls.first_start.store(true, Ordering::Release);
        self.remember_stream(config, caps);
        SetConfigOutcome::Configured(mtu)
    }

    /// Waits for a matching remote-configured stream to finish opening its media
    /// channel and adopts it without touching the AVDTP signaling channel.
    fn try_adopt_configured_stream(&self, config: &SetConfiguration, theirs: &(u8, Option<Vec<u8>>)) -> Option<u16> {
        let matches = self.call(Duration::from_secs(2), {
            let c = config.clone();
            let t = theirs.clone();
            move |app, _| app.stream_config_matches(&c, &t)
        }) == Some(true);
        if !matches {
            return None;
        }
        if self.shared.lock().stream_done.is_none() {
            let _ = self.shared.wait(DEVICE_A2DP_TIMEOUT, true, |s| s.stream_done.is_some());
        }
        if self.shared.lock().stream_done != Some(true) {
            tracing::warn!("remote configured matching stream but media channel did not open");
            return None;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.call(Duration::from_secs(2), |app, s| app.a2dp_query_pending(s)) == Some(true) {
            if Instant::now() >= deadline || self.shared.lock().cancel {
                tracing::warn!("no answer to our AVDTP query: adopting remote-configured stream anyway");
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let adopted = self.call(Duration::from_secs(2), {
            let c = config.clone();
            let t = theirs.clone();
            move |app, _| app.adopt_device_stream(&c, &t)
        }) == Some(true);
        if !adopted {
            return None;
        }
        let (mtu, caps) = {
            let mut s = self.shared.lock();
            // When the remote configured the stream during AVDTP replacement,
            // CAPABILITIES_COMPLETE never fired to set `connected = true`; mark
            // it connected now so `start_stream()` can proceed on the adopted stream.
            s.connected = true;
            s.disconnect_occurred = false;
            s.last_connect_failure = None;
            (s.media_mtu, s.remote_caps.clone())
        };
        tracing::info!(
            "adopted stream remote configured itself ({}, local SEID {}, mtu {mtu})",
            config.label,
            theirs.0
        );
        self.remember_stream(config, caps);
        Some(mtu)
    }

    /// Resolves a remote-initiated `SET_CONFIGURATION` that arrived after
    /// capability discovery: reuses it when it matches `config`, otherwise
    /// resets only AVDTP signaling on the existing ACL link and configures once.
    fn resolve_remote_configured(
        &self,
        config: &SetConfiguration,
        theirs: (u8, Option<Vec<u8>>),
    ) -> Result<u16, ConfigureError> {
        if let Some(mtu) = self.try_adopt_configured_stream(config, &theirs) {
            return Ok(mtu);
        }
        let Some(addr) = *self.remote_addr.lock().unwrap_or_else(|e| e.into_inner()) else {
            return Err(ConfigureError::NotConnected);
        };
        tracing::info!(
            "{} configured the stream itself (local SEID {}), not as {} would be: replacing AVDTP on existing link",
            addr_str(&addr),
            theirs.0,
            config.label
        );
        self.release_leftover_avdtp(addr);
        match self.establish_and_wait(addr) {
            Ok(A2dpUp::Caps(new_caps)) => {
                let mut next = config.clone();
                if let Some(sep) = new_caps.seps.iter().find(|s| s.codec_type == config.codec_type) {
                    next.remote_seid = sep.seid;
                }
                match self.send_and_wait_set_config(&next) {
                    SetConfigOutcome::Configured(mtu) => Ok(mtu),
                    SetConfigOutcome::CommandDisallowed => Err(ConfigureError::Refused),
                    SetConfigOutcome::Failed(e) => Err(e),
                }
            }
            Ok(A2dpUp::Stream(theirs2)) => {
                if let Some(mtu) = self.try_adopt_configured_stream(config, &theirs2) {
                    return Ok(mtu);
                }
                tracing::warn!(
                    "{} configured a mismatched stream again during AVDTP replacement (local SEID {})",
                    addr_str(&addr),
                    theirs2.0
                );
                Err(ConfigureError::Refused)
            }
            Err(f) => {
                tracing::warn!("replacing remote-configured AVDTP for {} failed: {f:?}", addr_str(&addr));
                Err(if f == ConnectFailure::NoAnswer { ConfigureError::NoAnswer } else { ConfigureError::Refused })
            }
        }
    }

    fn remember_stream(&self, config: &SetConfiguration, caps: RemoteSeps) {
        if let Some(addr) = *self.remote_addr.lock().unwrap_or_else(|e| e.into_inner()) {
            *self.last.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(LastStream { addr, config: config.clone(), caps });
        }
    }

    /// How the streams set up from now on start ([`BusyStart`]), reconnects
    /// included
    pub fn set_busy_start(&self, busy: Option<BusyStart>) {
        *self.controls.busy_start.lock().unwrap_or_else(|e| e.into_inner()) = busy;
    }

    /// Waits until the link hops over a channel map as asked for, `timeout`
    /// at most: a busy stream leaves a Realtek controller no air time to
    /// assess the channels, and AFH may then never come on. The stream starts
    /// either way; false only when the link went down or the user cancelled.
    /// Other makers' controllers were not tried: they start at once. So does a
    /// link whose central is the device (headphones that connected to the PC
    /// themselves): the channel map is theirs to decide, and may never leave
    /// out what we ask for.
    fn wait_for_afh(&self, timeout: Duration) -> bool {
        if self.controller_company() != Some(btstack_sys::consts::COMPANY_ID_REALTEK) {
            return true;
        }
        let Some(handle) = self.shared.update(|s| {
            s.afh_in_force = false;
            s.a2dp_con_handle
        }) else {
            return true;
        };
        if self.call(JOB_TIMEOUT, move |_, stack| stack.acl_role_central(handle)).flatten() == Some(false) {
            tracing::info!("start stream: the device is the central of the link, not waiting for AFH");
            return true;
        }
        let started = Instant::now();
        tracing::debug!("start stream: waiting for AFH on 0x{handle:04X}");
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            if left.is_zero() {
                tracing::warn!("start stream: AFH not on after {} ms, starting without", started.elapsed().as_millis());
                return true;
            }
            self.post(move |app, stack| app.read_afh_map(stack, handle));
            self.shared.wait(left.min(Duration::from_millis(250)), true, |s| afh_wait_over(s, handle).is_some());
            match afh_wait_over(&self.shared.lock(), handle) {
                Some(AfhWait::Ended) => return false,
                Some(AfhWait::Streaming) => {
                    tracing::info!("start stream: the device started it after {} ms", started.elapsed().as_millis());
                    return true;
                }
                Some(AfhWait::InForce) => {
                    tracing::info!("start stream: AFH on after {} ms", started.elapsed().as_millis());
                    return true;
                }
                None => {}
            }
        }
    }

    /// AVDTP Start; waits until it is acknowledged. The first one of a busy
    /// stream ([`BtHost::set_busy_start`]) waits for AFH before.
    pub fn start_stream(&self) -> bool {
        if !self.shared.lock().connected {
            tracing::debug!("start stream: not connected");
            return false;
        }
        if self.controls.first_start.swap(false, Ordering::AcqRel) {
            let busy = self.controls.busy_start();
            // KIKULINK_AFH_LEARN=0 leaves the channels to the controller,
            // KIKULINK_QUIET_SCAN=0 keeps page scan on
            let on = |name| std::env::var(name).map_or(true, |v| v.trim() != "0");
            let leave = busy.is_some_and(|b| b.leave_bad_channels) && on("KIKULINK_AFH_LEARN");
            self.controls.leave_bad_channels.store(leave, Ordering::Release);
            self.controls.quiet_scan.store(busy.is_some() && on("KIKULINK_QUIET_SCAN"), Ordering::Release);
            if busy.is_some_and(|b| !self.wait_for_afh(b.afh_wait)) {
                tracing::debug!("start stream: link lost or cancelled while waiting for AFH");
                return false;
            }
            // The device sent its own Start meanwhile: BTstack drops ours on
            // a stream that plays, and no answer would come
            if self.shared.lock().streaming {
                return true;
            }
        }
        self.shared.update(|s| s.start_done = None);
        match self.call(JOB_TIMEOUT, |app, s| app.start_stream(s)) {
            Some(0) => {}
            r => {
                tracing::warn!("start stream failed ({r:?})");
                return false;
            }
        }
        if self.shared.wait(STREAM_TIMEOUT, true, |s| s.start_done.is_some()) != Wait::Done {
            tracing::warn!("stream start timed out or cancelled");
            return false;
        }
        let done = self.shared.lock().start_done;
        tracing::debug!("start stream: {done:?}");
        done == Some(true)
    }

    /// AVDTP Suspend, then AVDTP Start once the Suspend is answered
    /// ([`CLOSING_SUSPEND`], as [`BtHost::disconnect`] waits for it): a Start
    /// sent while the Suspend is pending never goes out, BTstack's initiator
    /// has one command in flight. The headphones start their buffer from
    /// scratch. False if either step failed.
    pub fn restart_stream(&self) -> bool {
        if !self.shared.lock().streaming {
            tracing::debug!("restart stream: not streaming");
            return false;
        }
        self.stop_stream();
        if self.shared.wait(PROFILE_CLOSE_WAIT, false, |s| s.profiles_closing & CLOSING_SUSPEND == 0) != Wait::Done {
            tracing::warn!("restart stream: the suspend was not answered");
            return false;
        }
        self.start_stream()
    }

    /// Suspend only a playing stream. Unlike shutdown, keep sending on
    /// rejection and wait for the answer before allowing another Start.
    pub fn suspend_idle_stream(&self) -> bool {
        self.call(JOB_TIMEOUT, |app, s| app.streaming && app.request_suspend(s)) == Some(true)
            && self.shared.wait(STREAM_TIMEOUT, true, |s| s.profiles_closing & CLOSING_SUSPEND == 0) == Wait::Done
            && self.is_connected()
            && !self.is_streaming()
    }

    /// AVDTP Suspend
    pub fn stop_stream(&self) {
        if !self.shared.lock().streaming {
            return;
        }
        tracing::debug!("stop stream: suspending");
        self.call(JOB_TIMEOUT, |app, s| app.pause_stream(s));
        self.shared.update(|s| s.streaming = false);
    }

    /// Opens the HFP audio connection on the current service level
    /// connection (needs [`HostConfig::voice`]). `tx` supplies payload bytes
    /// on the BTstack thread, `rx` receives payloads there, from
    /// [`VoiceEvent::Established`] until [`VoiceEvent::Released`] or
    /// [`BtHost::voice_stop`]. The result of the connection comes as
    /// [`HostEvent::Voice`].
    pub fn voice_start(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>, as_call: bool) -> Result<(), HostError> {
        self.call(JOB_TIMEOUT, move |app, s| {
            let enabled = app.setup.voice;
            let acl = app.hfp_acl;
            app.voice.start(s, enabled, acl, tx, rx, as_call)
        })
        .unwrap_or(Err(HostError::NoAnswer))
    }

    /// The best voice codec the next audio connections may use (HFP codec
    /// id: 1 CVSD, 2 mSBC, 3 LC3-SWB; None: Auto, the best both sides
    /// have). One the headphones lack falls back to the next lower one
    /// ([`voice::ag_codecs`]); an audio connection open now keeps its codec.
    pub fn voice_codec(&self, max: Option<u8>) {
        self.call(JOB_TIMEOUT, move |app, s| {
            let (enabled, acl) = (app.setup.voice, app.hfp_acl);
            app.voice.set_max_codec(s, enabled, acl, max)
        });
    }

    /// Turns the A2DP sink tool on ([`sink`]): other devices can find the
    /// PC for `setup.visible`, connect and stream to it; the media packets
    /// go to `setup.media`. The source's state lives in the returned
    /// [`sink::SinkShared`]. None when the stack did not answer.
    pub fn sink_enable(&self, setup: sink::SinkSetup) -> Option<Arc<sink::SinkShared>> {
        self.call(JOB_TIMEOUT, move |app, s| {
            let events = app.events.clone();
            let endpoints = app.setup.a2dp.sink.clone();
            app.sink.enable(s, setup, &endpoints, &events);
            app.sink.shared.clone()
        })
    }

    /// Turns the A2DP sink tool off: a source's connection closes, the
    /// stack offers what it did before
    pub fn sink_disable(&self) {
        self.call(JOB_TIMEOUT, |app, s| app.sink.disable(s, app::CLASS_OF_DEVICE, app::TARGET_FEATURES));
    }

    /// The A2DP sink tool's state
    pub fn sink_state(&self) -> Option<sink::SinkState> {
        self.call(JOB_TIMEOUT, |app, _| app.sink.shared.state())
    }

    /// The stack offers HFP audio ([`HostConfig::voice`])
    pub fn voice_enabled(&self) -> bool {
        self.voice_on
    }

    /// An HFP audio connection (SCO/eSCO) is up now: background LE work
    /// (scans, GATT connects) should pause so it does not share the radio
    /// with the voice link
    pub fn voice_active(&self) -> bool {
        self.voice_on && self.call(JOB_TIMEOUT, |app, _| app.voice.audio_acl().is_some()).unwrap_or(false)
    }

    /// The stack runs the HID host ([`HostConfig::hid`])
    pub fn hid_enabled(&self) -> bool {
        self.hid_on
    }

    /// Where the HID host's input goes: what reached Windows from which
    /// device, and the self-test. None without the HID host.
    pub fn hid_sink(&self) -> Option<Arc<dyn hid_input::sink::InputSink>> {
        self.hid_sink.clone()
    }

    /// What the HID host did so far (counts only)
    pub fn hid_counters(&self) -> &Arc<HidCounters> {
        &self.hid_counters
    }

    /// Snapshot of HID report intervals & polling rate across connected devices.
    pub fn hid_profiler(&self) -> HidProfilerSnapshot {
        self.hid_profiler.snapshot()
    }

    /// Resets HID latency profiler counters.
    pub fn hid_profiler_reset(&self) {
        self.hid_profiler.reset();
    }

    /// The keyboards and mice that may connect from now on, classic and LE;
    /// the links of the others are closed (empty lists close all). LE ones
    /// are connected in the background whenever they advertise.
    pub fn hid_set_devices(&self, devices: Vec<[u8; 6]>, le_devices: Vec<LeAddr>) {
        self.post(move |app, s| {
            app.hid.set_devices(s, devices);
            if let Some(le) = app.le.as_mut().filter(|le| le.initialized()) {
                le.run(s, |ctx| ctx.hid_set_le(le_devices));
            }
        });
    }

    /// The stack can connect LE keyboards and mice: its LE core runs, HCI
    /// works and the adapter has LE. False for a while after the start.
    pub fn hid_le_ready(&self) -> bool {
        self.hid_on && self.le_core_ready() && self.le.le_supported.load(Ordering::Acquire)
    }

    /// The adapter turned out to have no Bluetooth LE (known once HCI
    /// works)
    pub fn hid_le_unavailable(&self) -> bool {
        self.hid_on && self.le_core_ready() && !self.le.le_supported.load(Ordering::Acquire)
    }

    /// Connects an LE keyboard or mouse on the list (pairing it first if
    /// needed): in the background, as soon as it advertises; a device that
    /// refused pairing before is tried again. [`HostEvent::Hid`] tells when
    /// it is connected.
    pub fn hid_le_connect(&self, addr: LeAddr) -> Result<(), u8> {
        if !self.le_core_on {
            return Err(btstack_sys::consts::ERROR_CODE_COMMAND_DISALLOWED);
        }
        self.call(JOB_TIMEOUT, move |app, s| match app.le.as_mut().filter(|le| le.initialized()) {
            Some(le) => le.run(s, |ctx| ctx.hid_le_connect(addr)),
            None => Err(btstack_sys::consts::ERROR_CODE_COMMAND_DISALLOWED),
        })
        .unwrap_or(Err(0xFF))
    }

    /// Opens the HID channels to a device on the list (pairing it first if
    /// needed). [`HostEvent::Hid`] tells how it went.
    pub fn hid_connect(&self, addr: [u8; 6]) -> Result<(), u8> {
        self.call(JOB_TIMEOUT, move |app, s| app.hid.connect(s, addr)).unwrap_or(Err(0xFF))
    }

    pub fn hid_disconnect(&self, addr: [u8; 6]) {
        self.post(move |app, s| app.hid.disconnect(s, addr));
    }

    /// Shows the connected classic keyboard `addr` to Windows as a virtual
    /// USB keyboard ([`HidConfig::virtual_keyboard`]; None: none). Only for
    /// a model that keyboard can stand for; see
    /// `HidHost::virtual_keyboard`.
    pub fn hid_virtual_keyboard(&self, addr: Option<[u8; 6]>) {
        if self.hid_on {
            self.post(move |app, _| app.hid.virtual_keyboard(addr));
        }
    }

    /// The user adds the keyboard or mouse `addr`: until
    /// [`BtHost::hid_pairing_end`], its pairing may show a number the user
    /// types on it ([`HidEvent::Passkey`]). Every other device pairs as
    /// before. Returns the window's generation for hid_pairing_end.
    pub fn hid_pairing_begin(&self, addr: [u8; 6], le: bool) -> u32 {
        let generation = hid::next_pairing_generation();
        if self.hid_on {
            self.post(move |app, s| app.setup.hid_engine.borrow_mut().pairing_begin(s, addr, le, generation));
        }
        generation
    }

    /// Ends the pairing window of `addr` (with `generation`: only that one)
    pub fn hid_pairing_end(&self, addr: [u8; 6], generation: Option<u32>) {
        if self.hid_on {
            self.post(move |app, s| app.setup.hid_engine.borrow_mut().pairing_end(s, Some(&addr), generation));
        }
    }

    /// The keyboards and mice connected now
    pub fn hid_connected(&self) -> Vec<[u8; 6]> {
        self.call(JOB_TIMEOUT, |app, _| app.hid.connected()).unwrap_or_default()
    }

    /// What [`BtHost::voice_start`] would answer now, without opening
    /// anything: Ok when the audio connection can be asked for; Refused
    /// when the controller cannot carry SCO over the transport
    pub fn voice_check(&self) -> Result<(), HostError> {
        self.call(JOB_TIMEOUT, |app, s| app.voice.check(app.setup.voice, app.hfp_acl, s.transport_is_h2()))
            .unwrap_or(Err(HostError::NoAnswer))
    }

    /// Takes over an audio connection the headphones opened themselves
    /// ([`VoiceEvent::Established`] with [`BtHost::voice_start`] answering
    /// Busy): `tx` and `rx` carry it from now on. NotConnected when none is
    /// open, Busy when it already has its `tx` / `rx`, Refused when SCO
    /// cannot flow on it.
    pub fn voice_attach(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>) -> Result<(), HostError> {
        self.call(JOB_TIMEOUT, move |app, s| app.voice.attach(s, tx, rx)).unwrap_or(Err(HostError::NoAnswer))
    }

    /// Closes the HFP audio connection (if any); `tx` and `rx` are dropped
    /// on the BTstack thread. [`VoiceEvent::Released`] follows (at once
    /// when BTstack refuses the release).
    pub fn voice_stop(&self) -> Result<(), HostError> {
        self.call(JOB_TIMEOUT, |app, s| {
            if let Some(e) = app.voice.stop(s) {
                let _ = app.events.send(e);
            }
        })
        .ok_or(HostError::NoAnswer)
    }

    pub fn disconnect(&self) {
        self.controls.quiet_scan.store(false, Ordering::Release);
        self.controls.leave_bad_channels.store(false, Ordering::Release);
        self.stop_stream();
        // The Suspend is answered before its channels close: they used to
        // close 1 ms after it (issue #602)
        if self.shared.lock().profiles_closing & CLOSING_SUSPEND != 0 {
            let started = Instant::now();
            let done = self.shared.wait(PROFILE_CLOSE_WAIT, false, |s| s.profiles_closing & CLOSING_SUSPEND == 0);
            tracing::debug!(
                "disconnect: suspend {} after {} ms",
                if done == Wait::Done { "answered" } else { "not answered" },
                started.elapsed().as_millis()
            );
        }
        tracing::info!("disconnecting A2DP");
        self.abort_pending_connection();
    }

    /// True when the active adapter's link-key store holds a classic link key
    /// for `addr` (the device has already been paired with this adapter).
    pub fn has_link_key(&self, addr: [u8; 6]) -> bool {
        self.call(Duration::from_secs(2), move |_, s| s.link_key(&addr).is_some()).unwrap_or(false)
    }

    /// Drops `addr`'s link key from the running stack and the files (every
    /// adapter's): the device can no longer connect by itself. False when
    /// the stack did not answer.
    pub fn forget_link_key(&self, addr: [u8; 6]) -> bool {
        // Without LE Audio the LE keys derived from the link key go with it
        // (with it they are the LE Audio device's bond, forgotten there)
        let le_keys_too = !self.le_on;
        self.forget_link_key_and(addr, move |s| {
            if le_keys_too {
                s.delete_le_keys_of_classic(&addr);
            }
        })
    }

    /// Drops the link key and does `more` on the BTstack thread, then drops
    /// the key from the other adapters' files on this one
    fn forget_link_key_and(&self, addr: [u8; 6], more: impl FnOnce(&Stack) + Send + 'static) -> bool {
        let until = Instant::now() + SAVE_LIMIT;
        let files = self.call(SAVE_LIMIT, move |app, s| {
            s.drop_link_key(&addr);
            more(s);
            let files = app.link_key_files();
            if let Some(files) = &files {
                files.forget_link_key_in_shared(&addr);
            }
            files
        });
        let answered = files.is_some();
        // Dropped before the wait
        if let Some(files) = files.flatten() {
            files.forget_link_key_in_others(&addr);
        }
        self.wait_saved(until);
        answered
    }

    /// The pairing files are on the disk after this, unless that takes until
    /// `until`. For the calls that change them for a user, on the caller's
    /// thread, [`SAVE_LIMIT`] after they began. With a disk that takes longer
    /// they still say what the stack did: it has done it, and the saver's
    /// thread writes the files once it can. As "no answer" the caller would
    /// edit the files as well, or lose the keys it took out.
    fn wait_saved(&self, until: Instant) {
        if let Some(saver) = &self.saver {
            saver.wait_until(until);
        }
    }

    /// Takes the pairing keys of `addr` out of the running stack, the
    /// adapter's own ones only (its link key with `classic`, its LE bonds
    /// with `le`), and hands them back for [`BtHost::restore_pairing`]: the
    /// next connection pairs anew, and if that fails the keys go back. The
    /// other adapters' keys of the device stay (they may still work there).
    /// None when the stack did not answer.
    pub fn take_pairing(&self, addr: [u8; 6], classic: bool, le: bool) -> Option<PairingBackup> {
        let until = Instant::now() + SAVE_LIMIT;
        let taken = self.call(SAVE_LIMIT, move |app, s| {
            let link_key = if classic { s.link_key(&addr) } else { None };
            if link_key.is_some() {
                s.drop_link_key(&addr);
            }
            let le_bonds = if le { s.le_bonds_of(&addr) } else { Vec::new() };
            for b in &le_bonds {
                s.le_delete_bonding(b.identity_addr_type, &b.identity_addr);
            }
            tracing::info!(
                "pairing of {} taken out on this adapter: link key {}, {} LE bond(s)",
                addr_str(&addr),
                if link_key.is_some() { "yes" } else { "none" },
                le_bonds.len()
            );
            PairingBackup { addr, adapter: app.adapter_address(), link_key, le_bonds }
        });
        self.wait_saved(until);
        taken
    }

    /// Puts back what [`BtHost::take_pairing`] took, where the device has
    /// no new keys yet (a pairing anew that succeeded stays). How many keys
    /// went back; None when they could not go back now (the stack did not
    /// answer, or it runs another adapter): the caller keeps the backup.
    pub fn restore_pairing(&self, backup: &PairingBackup) -> Option<usize> {
        let backup = backup.clone();
        let until = Instant::now() + SAVE_LIMIT;
        let back = self.call(SAVE_LIMIT, move |app, s| {
            if backup.adapter.is_some() && app.adapter_address() != backup.adapter {
                tracing::warn!("pairing of {}: another adapter runs now, not put back", addr_str(&backup.addr));
                return None;
            }
            let mut back = 0;
            if let Some((key, key_type)) = backup.link_key
                && s.link_key(&backup.addr).is_none()
            {
                s.store_link_key(&backup.addr, &key, key_type);
                back += 1;
            }
            if s.le_bonds_of(&backup.addr).is_empty() {
                back += backup.le_bonds.iter().filter(|b| s.restore_le_bond(b)).count();
            }
            tracing::info!("pairing of {}: {back} key(s) put back", addr_str(&backup.addr));
            Some(back)
        });
        self.wait_saved(until);
        back.flatten()
    }

    /// Drops the LE bond of the identity `addr` (and the SIRK kept with it)
    /// from the running stack, which writes its bonds file. False when no
    /// stack with LE holds the bonds: the caller edits the files
    /// ([`le_bond_file::forget`], [`le_forget_stored_sirk`]).
    pub fn forget_le_bond(&self, addr: [u8; 6]) -> bool {
        let until = Instant::now() + SAVE_LIMIT;
        let files = self.call(SAVE_LIMIT, move |app, s| {
            if !s.le_initialized() {
                return None;
            }
            let entries: Vec<_> = (0..s.le_device_db_max_count())
                .filter_map(|i| s.le_device_db_info(i))
                .filter(|e| e.addr == addr)
                .collect();
            for e in &entries {
                s.le_delete_bonding(e.addr_type, &e.addr);
            }
            let files = app.le_bond_files();
            if let Some(le) = app.le.as_mut().filter(|le| le.initialized()) {
                le.run(s, |ctx| le::modules::csip::forget_stored(ctx, addr));
            }
            Some(files)
        });
        let Some(files) = files.flatten() else { return false };
        if let Some(files) = files {
            files.forget_le_bond_in_others(&addr);
        }
        self.wait_saved(until);
        true
    }

    /// Drops `addr`'s link key alone from the running stack and its file
    /// (one from an LE pairing, issue #86). False when the stack did not
    /// answer.
    pub fn forget_link_key_only(&self, addr: [u8; 6]) -> bool {
        self.forget_link_key_and(addr, |_| {})
    }

    /// Stores a link key in the running stack and its file (one taken from
    /// Windows): the device connects with it from then on. False when the
    /// stack did not answer.
    pub fn store_link_key(&self, addr: [u8; 6], key: [u8; 16], key_type: i32) -> bool {
        let until = Instant::now() + SAVE_LIMIT;
        let stored = self.call(SAVE_LIMIT, move |_, s| s.store_link_key(&addr, &key, key_type));
        self.wait_saved(until);
        stored.is_some()
    }

    /// The LE keys of the classic device `addr` (derived from its link key,
    /// see [`set_ctkd`]), else why there are none; None when the stack did
    /// not answer
    pub fn le_keys(&self, addr: [u8; 6]) -> Option<Result<LeKeys, CtkdOutcome>> {
        self.call(Duration::from_secs(2), move |_, s| s.le_keys_or_why(&addr))
    }

    /// Adds an LE bond of the classic device `classic` taken from Windows
    /// (see [`le_import`] while LE is off); None when the stack did not
    /// answer
    pub fn add_le_bond(&self, classic: [u8; 6], bond: ImportedLeBond) -> Option<LeBondAdded> {
        let until = Instant::now() + SAVE_LIMIT;
        let added = self.call(SAVE_LIMIT, move |_, s| s.add_le_bond_of_classic(&classic, &bond));
        self.wait_saved(until);
        added
    }

    /// The service records `addr` lists in SDP, asked over the link the
    /// stack has to it (it never connects for this). Answered within
    /// [`sdp_services::DEADLINE`] and a little more.
    pub fn device_services(&self, addr: [u8; 6]) -> Result<Vec<SdpRecord>, ServicesError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |app, s| app.sdp_services.start(s, addr, tx));
        match rx.recv_timeout(sdp_services::DEADLINE + Duration::from_secs(2)) {
            Ok(r) => {
                if let Ok(records) = &r {
                    let id = device_id(records);
                    self.post(move |app, _| app.device_id_read(addr, id));
                }
                r
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(ServicesError::NoAnswer),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ServicesError::NotConnected),
        }
    }

    /// The name `addr` gives now, asked over the link the stack has to it:
    /// a profile may carry another (issue #237: an old one without it).
    /// None when it does not answer.
    pub fn remote_name(&self, addr: [u8; 6]) -> Option<String> {
        self.shared.update(|s| {
            s.name_done = false;
            s.remote_name = None;
        });
        // Sent directly: a command in flight may hold it back a moment
        let mut sent = false;
        for _ in 0..10 {
            if self.call(JOB_TIMEOUT, move |_, s| s.cmd_remote_name_request(&addr)) == Some(0) {
                sent = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !sent {
            tracing::warn!("remote name request to {} not sent", addr_str(&addr));
            return None;
        }
        if self.shared.wait(NAME_REQUEST_TIMEOUT, true, |s| s.name_done) != Wait::Done {
            tracing::warn!("remote name request to {} timed out", addr_str(&addr));
            self.call(JOB_TIMEOUT, move |_, s| s.cmd_remote_name_request_cancel(&addr));
            let _ = self.shared.wait(NAME_CANCEL_TIMEOUT, false, |s| s.name_done);
            return None;
        }
        self.shared.lock().remote_name.take().filter(|(a, _)| *a == addr).map(|(_, name)| name)
    }

    pub fn is_connected(&self) -> bool {
        self.shared.lock().connected
    }

    pub fn is_streaming(&self) -> bool {
        self.shared.lock().streaming
    }

    /// The headphones ended the last lost connection themselves: turned off
    /// (Remote Device Terminated due to Power Off) or switched away by their
    /// user (Remote User Terminated). Not a link that faded (out of range).
    pub fn lost_to_the_device(&self) -> bool {
        matches!(self.shared.lock().link_lost_reason, 0x13 | 0x15)
    }

    /// The device opened a link to the PC since the last call (resets), as
    /// headphones turned back on do
    pub fn device_came_back(&self, addr: [u8; 6]) -> bool {
        self.link_came_up() == Some(addr)
    }

    /// The device that last opened a link to the PC since the last call
    /// (resets), whichever it is
    pub fn link_came_up(&self) -> Option<[u8; 6]> {
        self.shared.update(|s| std::mem::take(&mut s.acl_up_from))
    }

    /// Whether another device opened an ACL link to the PC since the last
    /// [`Self::link_came_up`] check (non-consuming)
    pub fn has_other_link_came_up(&self, addr: [u8; 6]) -> bool {
        self.shared.lock().acl_up_from.is_some_and(|a| a != addr)
    }

    /// How long the ACL link to `addr` has been up, if it is
    pub fn link_age(&self, addr: [u8; 6]) -> Option<Duration> {
        self.shared.lock().acl_link_age(&addr)
    }

    /// The device opened an ACL link to the PC itself (turned on, it
    /// connected to the PC), it is still up, and no stream ran on it yet.
    /// Not the link of a stream that just ended. Claims it: true once.
    pub fn take_link_from_device(&self, addr: [u8; 6]) -> bool {
        self.shared
            .update(|s| s.acl_links.iter_mut().find(|(_, a, own)| *a == addr && *own).map(|l| l.2 = false).is_some())
    }

    /// Once per lost connection (resets)
    pub fn check_disconnected(&self) -> bool {
        self.shared.update(|s| std::mem::take(&mut s.disconnect_occurred))
    }

    /// Ends blocking waits (a user stop). Stays in effect for reconnect
    /// attempts until the next user-initiated connect or scan.
    pub fn cancel_pending_waits(&self) {
        self.shared.update(|s| s.cancel = true);
    }

    pub fn media_mtu(&self) -> u16 {
        match self.shared.lock().media_mtu {
            0 => 679,
            m => m,
        }
    }

    pub fn remote_caps(&self) -> RemoteSeps {
        self.shared.lock().remote_caps.clone()
    }

    /// Connects again to the last device and starts the stream. The
    /// configuration is built anew from the capabilities the device lists
    /// now by `rebuild` (its SEIDs or codec settings may have changed, as v1
    /// read them afresh); None from it: the device no longer offers the
    /// stream.
    pub fn reconnect(
        &self,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        let Some((addr, config, caps)) = self
            .last
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|l| (l.addr, l.config.clone(), l.caps.clone()))
        else {
            tracing::warn!("cannot reconnect: no earlier stream");
            return Err(ReconnectError::Failed);
        };
        if !self.hci_ready() || self.stalled() {
            tracing::warn!("cannot reconnect: the Bluetooth adapter stopped working");
            return Err(ReconnectError::Failed);
        }
        // The cancel of a user stop stays latched across reconnect attempts:
        // a stop arriving between attempts must not be swallowed
        if self.shared.lock().cancel {
            tracing::info!("reconnect aborted (cancel requested)");
            return Err(ReconnectError::Failed);
        }
        match self.a2dp_from_device(addr) {
            Some(A2dpUp::Caps(remote)) => {
                tracing::info!("{} connected A2DP itself, starting the stream on it", addr_str(&addr));
                self.shared.update(|s| {
                    s.disconnect_occurred = false;
                    s.stream_done = None;
                    s.start_done = None;
                    s.last_connect_failure = None;
                });
                return self.configure_and_start(remote, &config, rebuild);
            }
            Some(A2dpUp::Stream(configured)) => {
                if let Some(r) = self.start_device_stream(addr, caps.clone(), &configured, rebuild) {
                    return r;
                }
            }
            None => {}
        }
        self.shared.update(|s| {
            s.connected = false;
            s.streaming = false;
            s.remote_caps = Default::default();
            s.disconnect_occurred = false;
            s.connect_done = None;
            s.stream_done = None;
            s.start_done = None;
            s.last_connect_failure = None;
        });
        tracing::info!("reconnecting to {}", addr_str(&addr));
        tracing::debug!("reconnect: previous configuration {config:?}");
        let up = match self.establish_again(addr) {
            Ok(up) => up,
            // Issue #671: the device's encryption collided with ours. It may
            // encrypt the link itself a moment later; else a new link.
            Err(ConnectFailure::AuthFailed) if let Some(status) = self.encryption_collided() => {
                let cancelled = || self.shared.lock().cancel;
                tracing::warn!(
                    "the device's encryption collided with ours (0x{status:02X}): waiting for the device to encrypt the link"
                );
                match self.wait_for_device_encryption(addr, &cancelled) {
                    DeviceEncryption::Cancelled => return Err(ReconnectError::Failed),
                    DeviceEncryption::Encrypted => {
                        tracing::info!("the device encrypted the link itself: reconnecting over it");
                    }
                    DeviceEncryption::NotEncrypted => {
                        tracing::info!("the device did not encrypt the link: reconnecting over a new link");
                        self.drop_acl_link(Duration::from_secs(5));
                        for _ in 0..10 {
                            if cancelled() {
                                return Err(ReconnectError::Failed);
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
                match self.establish_again(addr) {
                    Ok(up) => up,
                    Err(_) => {
                        tracing::warn!("reconnection failed");
                        return Err(ReconnectError::Failed);
                    }
                }
            }
            // Issue #775: on the link headphones turned back on opened, every
            // authentication of ours collided with theirs (EDIFIER W830NB,
            // 0x2A three times). A link of our own, as Connect opens, works.
            Err(ConnectFailure::AuthFailed) if let Some(status) = self.auth_collided() => {
                tracing::warn!(
                    "the device's authentication collided with ours (0x{status:02X}): reconnecting over a new link"
                );
                self.drop_acl_link(Duration::from_secs(5));
                for _ in 0..10 {
                    if self.shared.lock().cancel {
                        return Err(ReconnectError::Failed);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                match self.establish_again(addr) {
                    Ok(up) => up,
                    Err(_) => {
                        tracing::warn!("reconnection failed");
                        return Err(ReconnectError::Failed);
                    }
                }
            }
            Err(_) => {
                tracing::warn!("reconnection failed");
                return Err(ReconnectError::Failed);
            }
        };
        let remote = match up {
            A2dpUp::Caps(remote) => remote,
            A2dpUp::Stream(configured) => {
                if let Some(r) = self.start_device_stream(addr, caps, &configured, rebuild) {
                    return r;
                }
                match self.establish_again(addr) {
                    Ok(A2dpUp::Caps(remote)) => remote,
                    _ => {
                        tracing::warn!("reconnection failed");
                        return Err(ReconnectError::Failed);
                    }
                }
            }
        };
        self.configure_and_start(remote, &config, rebuild)
    }

    /// The A2DP connection of a reconnect, over the link to `addr` that is up
    /// or a new one
    fn establish_again(&self, addr: [u8; 6]) -> Result<A2dpUp, ConnectFailure> {
        self.shared.update(|s| {
            s.target_acl_handle = s.acl_link_to(&addr);
            s.target_acl_down_reason = 0;
            s.target_auth_status = None;
            s.target_encrypted = false;
            s.target_encryption_collision = None;
        });
        self.release_leftover_avdtp(addr);
        self.establish_and_wait(addr)
    }

    /// The failed authentication on the link just tried collided with one
    /// the device started (Command Disallowed, LMP transaction collision):
    /// the link key is fine. Its HCI status, None for any other failure.
    fn auth_collided(&self) -> Option<u8> {
        self.target_auth_status().filter(|&s| auth_collision(s))
    }

    /// The encryption on the link just tried collided with the device's own
    /// (issue #671): its HCI status. BTstack fails the channel on the
    /// Encryption Change itself, so it is in by then.
    fn encryption_collided(&self) -> Option<u8> {
        self.shared.lock().target_encryption_collision
    }

    /// Waits for the device to encrypt the link to `addr` after its
    /// encryption collided with ours
    fn wait_for_device_encryption(&self, addr: [u8; 6], cancelled: &dyn Fn() -> bool) -> DeviceEncryption {
        let until = Instant::now() + DEVICE_ENCRYPTION_WAIT;
        loop {
            let (encrypted, up) = {
                let s = self.shared.lock();
                (s.target_encrypted, s.acl_link_to(&addr).is_some())
            };
            if !up {
                return DeviceEncryption::NotEncrypted;
            }
            if encrypted {
                return DeviceEncryption::Encrypted;
            }
            if cancelled() {
                return DeviceEncryption::Cancelled;
            }
            if Instant::now() >= until {
                return DeviceEncryption::NotEncrypted;
            }
            let _ = self.shared.wait(Duration::from_millis(100), false, |s| s.target_encrypted);
        }
    }

    /// An A2DP connection the device opened itself, as headphones turned
    /// back on may do: closing it to open our own makes them announce a
    /// disconnect (issue #270). BTstack first gives the device a moment to
    /// configure the stream; when it does, BTstack discovers no
    /// capabilities. None without such a connection, or when neither comes.
    fn a2dp_from_device(&self, addr: [u8; 6]) -> Option<A2dpUp> {
        if self.call(Duration::from_secs(2), move |app, s| app.has_a2dp_from_device(s, addr)) != Some(true) {
            return None;
        }
        if self.shared.wait(DEVICE_A2DP_TIMEOUT, true, |s| s.connected || device_opened_stream(s)) != Wait::Done {
            tracing::debug!("the A2DP connection of {} reported no capabilities", addr_str(&addr));
            return None;
        }
        a2dp_up_from_state(&self.shared.lock())
    }

    /// Streams on the stream the device configured and opened itself, when
    /// it is the one we would set up: the capabilities of the last stream
    /// stand in for the ones not discovered. None: it is not, and the
    /// connection is replaced by ours.
    fn start_device_stream(
        &self,
        addr: [u8; 6],
        remote: RemoteSeps,
        configured: &(u8, Option<Vec<u8>>),
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Option<Result<Reconnected, ReconnectError>> {
        let config = rebuild(&remote)?;
        let c = config.clone();
        let theirs = configured.clone();
        if self.call(Duration::from_secs(2), move |app, _| app.adopt_device_stream(&c, &theirs)) != Some(true) {
            tracing::info!(
                "{} configured the stream itself (local SEID {}, {:?}), not as {} would be: replacing it",
                addr_str(&addr),
                configured.0,
                configured.1.as_deref().unwrap_or_default(),
                config.label
            );
            return None;
        }
        tracing::info!("{} opened the stream itself, starting {} on it", addr_str(&addr), config.label);
        self.shared.update(|s| {
            s.remote_caps = remote.clone();
            s.connected = true;
            s.disconnect_occurred = false;
            s.start_done = None;
            s.last_connect_failure = None;
        });
        let mtu = self.media_mtu();
        self.controls.first_start.store(true, Ordering::Release);
        self.remember_stream(&config, remote.clone());
        // Set up during our capability discovery: BTstack would take the
        // START accept for the answer it still waits for, and never stream
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.call(Duration::from_secs(2), |app, s| app.a2dp_query_pending(s)) == Some(true) {
            if Instant::now() >= deadline || self.shared.lock().cancel {
                tracing::warn!("no answer to our AVDTP query: starting the stream anyway");
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !self.start_stream() {
            tracing::warn!("reconnect: stream start failed");
            self.disconnect();
            return Some(Err(ReconnectError::Failed));
        }
        tracing::info!("reconnected and streaming (mtu {mtu})");
        Some(Ok(Reconnected { remote, config, mtu }))
    }

    /// The stream of a connection just (re)established, with a configuration
    /// built from the capabilities it reported: what [`BtHost::reconnect`]
    /// does after connecting, for a caller that connected with
    /// [`BtHost::connect`] (a new stack)
    pub fn configure_and_start(
        &self,
        remote: RemoteSeps,
        before: &SetConfiguration,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        let Some(config) = rebuild(&remote) else {
            tracing::warn!("reconnect: the device no longer offers {}", before.label);
            self.disconnect();
            return Err(ReconnectError::CodecGone);
        };
        if config != *before {
            tracing::info!("reconnect: the device's capabilities changed: {before:?} -> {config:?}");
        }
        let mtu = match self.configure(&config) {
            Ok(m) => m,
            Err(_) => {
                tracing::warn!("reconnect: codec configuration failed");
                self.disconnect();
                return Err(ReconnectError::Failed);
            }
        };
        if !self.start_stream() {
            tracing::warn!("reconnect: stream start failed");
            self.disconnect();
            return Err(ReconnectError::Failed);
        }
        tracing::info!("reconnected and streaming (mtu {mtu})");
        Ok(Reconnected { remote, config, mtu })
    }

    // ---- volume, buttons, AFH ----

    /// Headphone volume over AVRCP absolute volume (0..127): the last value
    /// they reported, None while unknown
    pub fn remote_volume(&self) -> Option<u8> {
        u8::try_from(self.controls.volume.load(Ordering::Acquire)).ok()
    }

    /// For the encode thread: whether the headphones' volume is 0 (sent or
    /// reported). Many headphones still play faintly at absolute volume
    /// 0, so the audio is silenced there too (issue #86).
    pub fn volume_watch(&self) -> VolumeWatch {
        VolumeWatch::new(self.controls.volume.clone())
    }

    /// HFP microphone gain (+VGM, 0..15) for the voice link: a link opened
    /// later gets it, one that is up now at once
    pub fn set_mic_gain(&self, gain: u8) {
        tracing::debug!("microphone gain request: {gain}");
        self.controls.mic_gain.store(u32::from(gain.min(15)), Ordering::Release);
        self.post(|app, stack| app.sync_microphone_gain(stack));
    }

    /// Sets the headphones' volume; while one request is in flight, newer
    /// values replace the queued one
    pub fn request_volume(&self, volume: u8) {
        tracing::debug!("volume request: {volume}");
        self.controls.volume_request.store(volume.min(127) as i32, Ordering::Release);
        self.post(move |app, s| {
            app.sync_speaker_gain(s, Some(volume));
            app.send_pending_volume(s)
        });
    }

    /// Volume to set as soon as AVRCP connects, before any audio (None: keep
    /// the headphones' own). Follows the headphones' volume when the link
    /// drops, so a reconnect restores the last one.
    pub fn set_restore_volume(&self, volume: Option<u8>) {
        tracing::debug!("restore volume: {volume:?}");
        self.controls.restore_volume.store(volume.map_or(-1, |v| v.min(127) as i32), Ordering::Release);
    }

    pub fn restore_volume(&self) -> Option<u8> {
        u8::try_from(self.controls.restore_volume.load(Ordering::Acquire)).ok()
    }

    /// Headphone buttons as media keys ([`HostEvent::MediaKey`]), default on
    pub fn set_media_keys(&self, enabled: bool) {
        tracing::debug!("media keys: {enabled}");
        self.controls.media_keys.store(enabled, Ordering::Release);
    }

    /// AFH policy: "auto", "off", Wi-Fi channels such as "6,11" or
    /// "blend-mild" / "-medium" / "-strong" (experimental); takes
    /// effect immediately, also on a running link
    pub fn set_afh_policy(&self, policy: &str) {
        let mut p = self.controls.afh_policy.lock().unwrap_or_else(|e| e.into_inner());
        if *p != policy {
            tracing::debug!("AFH policy: {:?} -> {policy:?}", *p);
            *p = policy.to_string();
            drop(p);
            self.refresh_afh();
        }
    }

    /// Triggers an immediate AFH host channel re-classification (BR/EDR and BLE),
    /// e.g. when the PC's 2.4 GHz Wi-Fi channel changes.
    pub fn refresh_afh(&self) {
        self.controls.afh_version.fetch_add(1, Ordering::AcqRel);
        self.post(|app, s| {
            let _ = app.classify_afh_now(s);
        });
    }

    /// Upper limit of the media payload (clamped to the valid range); applies
    /// to streams established afterwards
    pub fn set_media_payload_limit(&self, limit: u16) {
        tracing::debug!("media payload limit: {limit} (clamped {})", media::clamp_media_payload_limit(limit as u32));
        self.controls
            .media_payload_limit
            .store(media::clamp_media_payload_limit(limit as u32) as u32, Ordering::Release);
    }

    pub fn is_tcp(&self) -> bool {
        self.tcp
    }

    /// Powers HCI off (releasing the adapter, also while it is still
    /// initializing) and stops the BTstack thread. Afterwards every call
    /// fails; a new stack needs a new BtHost.
    pub fn shutdown(&self) {
        self.stop_thread(false);
    }

    /// Shutdown for an adapter that went away as expected (the PC is going
    /// to sleep): no HCI power off, which cannot reach it any more, and a
    /// thread still closing the device is left to end on its own (after
    /// resume) without an error
    pub fn shutdown_lost(&self) {
        self.stop_thread(true);
    }

    fn stop_thread(&self, lost: bool) {
        let Some(thread) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        if lost {
            tracing::info!("the Bluetooth adapter went away, closing it without HCI power off");
        } else {
            self.power_off();
        }
        self.remote.request_exit();
        // The run loop deinitializes BTstack and closes the transport. The
        // wait counts steps, not the clock: Windows' clock goes on in sleep,
        // and the PC may sleep right in this wait
        let mut steps = 0;
        while !thread.is_finished() && steps < THREAD_END_STEPS {
            std::thread::sleep(THREAD_END_STEP);
            steps += 1;
        }
        if thread.is_finished() {
            let _ = thread.join();
        } else if lost {
            tracing::info!("the BTstack thread is still closing the Bluetooth adapter");
        } else {
            tracing::error!("the BTstack thread did not end");
        }
        if let Some(saver) = &self.saver {
            saver.finish();
        }
        self.shared.update(|s| {
            s.hci_ready = false;
            s.connected = false;
            s.streaming = false;
        });
        tracing::info!("BTstack shut down");
    }

    fn power_off(&self) {
        tracing::info!("powering off HCI");
        self.shared.update(|s| s.hci_off = false);
        let dispatched = self.call(Duration::from_secs(3), |_, s| {
            if s.hci_initialized() && s.hci_state() != btstack_sys::HciState::Off {
                s.power_off();
                true
            } else {
                false
            }
        });
        match dispatched {
            Some(true) => {
                if self.shared.wait(Duration::from_secs(5), false, |s| s.hci_off) == Wait::Done {
                    tracing::info!("HCI powered off");
                } else {
                    tracing::warn!("HCI power off timed out");
                }
            }
            Some(false) => tracing::debug!("power off: HCI not on, nothing to do"),
            None => tracing::warn!("the run loop did not take the power off request"),
        }
    }
}

impl Drop for BtHost {
    fn drop(&mut self) {
        self.stop_thread(false);
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn short_unanswered_pages_retry_until_the_budget_or_attempts_run_out() {
        use ConnectFailure::NoAnswer;
        assert!(retry_transient(NoAnswer, 1, Duration::from_secs(5)));
        assert!(!retry_transient(NoAnswer, 1, CONNECT_TIMEOUT));
        assert!(!retry_transient(NoAnswer, 2, CONNECT_TIMEOUT + Duration::from_millis(1)));
        assert!(!retry_transient(NoAnswer, CONNECT_ATTEMPTS, Duration::ZERO));
    }

    #[test]
    fn interrupted_links_keep_their_retries_and_permanent_failures_have_none() {
        use ConnectFailure::*;
        for reason in [LinkLost, Crossed] {
            assert!(retry_transient(reason, 1, CONNECT_TIMEOUT));
            assert!(!retry_transient(reason, CONNECT_ATTEMPTS, Duration::ZERO));
        }
        for reason in [Refused, AuthFailed, Cancelled, Stalled] {
            assert!(!retry_transient(reason, 1, Duration::ZERO));
        }
    }
}

#[cfg(test)]
mod collision_tests {
    use super::{auth_collision, encryption_collision};

    #[test]
    fn an_encryption_collision_is_no_refused_key() {
        // Issue #671: MOMENTUM True Wireless 5 encrypting the link it opened
        assert!(encryption_collision(0x2A));
        assert!(encryption_collision(0x23));
        // A missing key or a failed authentication is one
        assert!(!encryption_collision(0x06));
        assert!(!encryption_collision(0x05));
        // Command Disallowed collides only with an authentication
        assert!(!encryption_collision(0x0C));
        assert!(auth_collision(0x0C));
    }
}

#[cfg(test)]
mod a2dp_from_device_tests {
    use super::*;

    #[test]
    fn device_configured_stream_takes_precedence_over_connected_caps() {
        let mut s = shared::State::default();
        assert!(a2dp_up_from_state(&s).is_none());

        s.connected = true;
        assert!(matches!(a2dp_up_from_state(&s), Some(A2dpUp::Caps(_))));

        // Headphones (e.g. Bose QC 45) discovered capabilities AND opened a stream
        // themselves before connect() ran: must report Stream so connect()
        // replaces it instead of calling set_config() on an already-open stream.
        let configured = (6u8, None);
        s.stream_config = Some(configured.clone());
        assert!(matches!(a2dp_up_from_state(&s), Some(A2dpUp::Stream(c)) if c == configured));
    }
}

#[cfg(test)]
mod afh_wait_tests {
    use super::*;

    #[test]
    fn the_wait_for_afh_ends_with_the_link_the_map_or_the_devices_own_start() {
        let mut s = shared::State { connected: true, a2dp_con_handle: Some(0x0B), ..Default::default() };
        assert_eq!(afh_wait_over(&s, 0x0B), None);
        s.afh_in_force = true;
        assert_eq!(afh_wait_over(&s, 0x0B), Some(AfhWait::InForce));
        // The device sent its own Start, with AFH on or not
        s.streaming = true;
        assert_eq!(afh_wait_over(&s, 0x0B), Some(AfhWait::Streaming));
        s.afh_in_force = false;
        assert_eq!(afh_wait_over(&s, 0x0B), Some(AfhWait::Streaming));
        // Another link, none, or cancelled
        assert_eq!(afh_wait_over(&s, 0x0C), Some(AfhWait::Ended));
        s.cancel = true;
        assert_eq!(afh_wait_over(&s, 0x0B), Some(AfhWait::Ended));
        s.cancel = false;
        s.connected = false;
        assert_eq!(afh_wait_over(&s, 0x0B), Some(AfhWait::Ended));
    }
}
