//! The application on the BTstack thread ([`btstack_sys::App`]): setup of
//! HCI and the profiles, event handling, the jobs the callers of
//! [`crate::BtHost`] send, and the media sender.
//!
//! Ported from v1's BtStackTransport (btstack_transport.cpp); the comments
//! keep v1's reasons.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bt_api::{RemoteSeps, SetConfiguration};
use bt_config::loader_failure;
use bt_hci::{Controller, HciBackend};
use bt_store::saver::{Forgetting, Saver};
use btstack_sys::consts::*;
use btstack_sys::{AclState, App, AvdtpState, HciState, Source, Stack};

use crate::bringup::{self, ChipLoader};
use crate::chip_setup::FirmwareLoader;
use crate::esco_watch::{EscoWatch, Verdict};
use crate::events::{addr_at, addr_str, event_type, hci_error_string, le16, le24, subevent, u8_at};
use crate::l2cap::L2cap;
use crate::le::core::LeCore;
use crate::le::iso_send::TIMER_ISO;
use crate::le::modules::hogp::HogpModule;
use crate::link_details::{self, LinkTracker};
use crate::link_keys::FileLinkKeyStore;
use crate::media::{MediaPacket, RTP_HEADER_SIZE};
use crate::probe::ProbeReport;
use crate::rfcomm::{Rfcomm, TIMER_RFCOMM};
use crate::sdp_services::SdpServices;
use crate::shared::{CLOSING_AVRCP, CLOSING_HFP, CLOSING_SUSPEND, Shared};
use crate::stats::LinkStats;
use crate::tool::{self, Tool};
use crate::{AfhClassification, Button, ConnectFailure, Controls, DiscoveredDevice, HostEvent, InitFailure, MediaKey};
use crate::{atheros, broadcom, intel, mediatek, qualcomm, realtek_btnic};

mod bad_channels;
mod lost_reports;

pub(crate) type Job = Box<dyn FnOnce(&mut HostApp, &Stack) + Send>;

pub(crate) const TIMER_AFH: u32 = 1;
pub(crate) const TIMER_PLAYBACK: u32 = 2;
/// Read the version again after a Realtek download (HCI was busy)
const TIMER_RTK_VERIFY: u32 = 5;
/// The chip loader's answer timeout (crate::bringup)
const TIMER_LOADER: u32 = 7;
/// One of our link detail commands still unanswered (link_details.rs)
const TIMER_LINK_COMMAND: u32 = 8;
/// The stream's rate after a voice link (crate::esco_watch)
const TIMER_ESCO_WATCH: u32 = 9;
/// Packets waiting on a stream that takes none (crate::stall_watch)
const TIMER_STALL_WATCH: u32 = 10;
/// The keyboards' lights follow Windows' lock keys (crate::hid)
const TIMER_HID_LEDS: u32 = 11;
/// Restarting a stream the sink suspended itself: a long-press function on
/// Wuqi/QCY earbuds (ANC/game mode switch) suspends A2DP media, and START is
/// the source's to send — without it the stream stays dead while the link
/// looks connected, until the user reconnects
const TIMER_SUSPEND_RESTART: u32 = 18;
/// While a voice link is up: the SCO transport handing no more send
/// tokens (its thread stopped) must end the link, not silence it
const TIMER_SCO_WATCH: u32 = 17;
const SCO_WATCH_MS: u32 = 1_000;
/// Settle before the first restart attempt (the mode switch is still running)
const SUSPEND_RESTART_FIRST_MS: u32 = 300;
/// Gap between further attempts while the sink refuses the start
const SUSPEND_RESTART_STEP_MS: u32 = 900;
/// Attempts per sink-suspend episode (a later burst of audio re-arms them)
const SUSPEND_RESTART_TRIES: u8 = 6;
/// Cadence once the fast tries are spent: the sink may refuse START for a
/// whole voice session on the other multipoint device, far longer than the
/// fast tries span — keep asking slowly instead of leaving the stream dead
const SUSPEND_RESTART_SLOW_MS: u32 = 5000;
/// The next step of the map a running stream moves to (bad_channels.rs)
const TIMER_BAD_CHANNELS: u32 = 19;
/// The media rests to see what the controller holds (lost_reports.rs)
const TIMER_RECOUNT: u32 = 20;
/// A role switch to central the piconet clock reading waits for
/// (link_details.rs). Not 14 or 15: btstack-sys keeps those for itself and
/// never hands them to the app.
const TIMER_CENTRAL_WAIT: u32 = 16;
const RTK_VERIFY_RETRY_MS: u32 = 100;
const RTK_VERIFY_TRIES: u8 = 20;
/// Each L2CAP packet starts with a 4-byte header
const L2CAP_HEADER_SIZE: usize = 4;

/// One radio reading per tick (RSSI and the AFH map in turn)
const AFH_TICK_MS: u32 = 2500;
/// Fallback periodic Wi-Fi / Blend re-classification every 10 s (real-time
/// changes also trigger `classify_afh_now` immediately via `BtHost::refresh_afh`)
const AFH_CLASSIFY_EVERY_TICKS: u32 = 4;
const PLAYBACK_TICK_MS: u32 = 1000;
/// No audio for ~2 s = paused
const PLAYBACK_IDLE_TICKS: u32 = 2;
/// Let the player react to a button before the capture check takes over
const PLAYBACK_HOLD: Duration = Duration::from_millis(3000);
/// One volume command at a time; a lost response must not block for good
const VOLUME_RESPONSE_TIMEOUT: Duration = Duration::from_millis(1000);
/// The shared radio's LE scan, in 0.625 ms units: 160 ms interval, 10 ms window
const SHARED_RADIO_SCAN_INTERVAL: u16 = 0x0100;
const SHARED_RADIO_SCAN_WINDOW: u16 = 0x0010;

/// What the BTstack thread needs to set up HCI
pub(crate) struct Setup {
    /// Whether the controller is an adapter this stack sets up
    pub controller: Controller,
    /// The shared radio: one LE peripheral of Windows' on this adapter
    pub shared_radio: bool,
    pub link_key_file: Option<PathBuf>,
    /// Writes the pairing files on its own thread: this one also paces the
    /// audio. None: it could not start, and this one writes them.
    pub saver: Option<Arc<Saver>>,
    pub firmware_dir: PathBuf,
    pub realtek_pid: u16,
    /// Realtek firmware / config file stems (no extension) of the chip
    pub realtek_files: Option<(String, String)>,
    /// HostConfig::realtek_firmware_file
    pub realtek_firmware_file: Option<PathBuf>,
    /// HostConfig::realtek_config_file
    pub realtek_config_file: Option<PathBuf>,
    pub broadcom_ids: Vec<(u16, u16)>,
    /// HostConfig::broadcom_marks
    pub broadcom_marks: Option<std::sync::Arc<dyn broadcom::PatchMarks>>,
    /// HFP audio gateway for the headphones' battery level
    pub battery: bool,
    /// The HFP audio gateway also offers the audio connection
    /// (HostConfig::voice)
    pub voice: bool,
    /// Told where a loader is (HostConfig::on_loader)
    pub on_loader: Option<crate::bringup::LoaderHook>,
    /// Run a chip tool instead of HCI init (BtHost::run_tool): its report
    pub probe: Option<mpsc::Sender<ProbeReport>>,
    /// HostConfig::local_name
    pub local_name: String,
    /// HostConfig::le_keys
    pub le_keys: Option<crate::LeKeysConfig>,
    /// HostConfig::hid
    pub hid: Option<crate::HidConfig>,
    /// What classic and LE keyboards and mice share (the LE core has it too)
    pub hid_engine: crate::hid::SharedHid,
    /// HostConfig::firmware_adapter
    pub firmware_adapter: Option<(u16, u16)>,
    /// HostConfig::a2dp
    pub a2dp: bt_api::A2dpSetup,
}

/// The files of one kind: the shared one with the adapters' ones beside it.
/// The running stack changes what it holds; the others are changed on the
/// thread of the caller, as they may have to be read from the disk. A device
/// is forgotten in them, and the stack does not stop before this is dropped.
pub(crate) struct HeldFile {
    shared: PathBuf,
    /// The one the stack holds
    held: PathBuf,
    /// Before `saver`: dropped first, so a last saver never waits for it
    _forgetting: Forgetting,
    saver: Option<Arc<Saver>>,
}

impl HeldFile {
    /// Until the adapter's address is read the stack holds the shared file
    fn new(shared: PathBuf, adapter: Option<[u8; 6]>, saver: Option<Arc<Saver>>) -> HeldFile {
        let held = adapter.map_or_else(|| shared.clone(), |local| crate::le_bond_file::adapter_file(&shared, &local));
        HeldFile { shared, held, saver, _forgetting: Forgetting::begin() }
    }

    /// Drops `addr`'s LE bonds from the files the stack does not hold
    pub fn forget_le_bond_in_others(&self, addr: &[u8; 6]) {
        match crate::le_bond_file::forget_except(&self.shared, Some(&self.held), addr, self.saver.as_ref()) {
            Ok(n) => tracing::debug!("LE bond forgotten: {n} more in the other adapters' files"),
            Err(e) => {
                tracing::warn!("LE bond forgotten: another adapter's bonds file cannot be changed ({})", e.kind())
            }
        }
    }

    /// Drops `addr`'s link key from the shared file, and what else is known
    /// of the device. On the BTstack thread, with the key it holds: one
    /// stored later stays.
    pub fn forget_link_key_in_shared(&self, addr: &[u8; 6]) {
        crate::link_keys::forget_shared(&self.shared, Some(&self.held), addr, self.saver.as_ref());
    }

    /// Drops `addr`'s link key from the other adapters' files
    pub fn forget_link_key_in_others(&self, addr: &[u8; 6]) {
        crate::link_keys::forget_in_others(&self.shared, Some(&self.held), addr, self.saver.as_ref());
    }
}

/// Audio (major 0x04), Hi-Fi audio device (minor 0x28), audio service: an
/// A2DP source (the A2DP sink tool has its own while on)
pub(crate) const CLASS_OF_DEVICE: u32 = 0x200428;
/// The AVRCP target's features: category 1 (player), where the headphones'
/// buttons arrive
pub(crate) const TARGET_FEATURES: u16 = AVRCP_FEATURE_MASK_CATEGORY_PLAYER_OR_RECORDER;

/// AVDTP signal identifiers (AVDTP 8.5)
const AVDTP_SI_SET_CONFIGURATION: u8 = 0x03;
const AVDTP_SI_START: u8 = 0x07;
const AVDTP_SI_SUSPEND: u8 = 0x09;

/// LMP subversions Realtek chips report while running their ROM code,
/// before a firmware download (BTstack's btstack_chipset_realtek.c)
fn is_realtek_rom_lmp(lmp_subver: u16) -> bool {
    matches!(lmp_subver, 0x1200 | 0x8723 | 0x8821 | 0x8761 | 0x8822 | 0x8852 | 0x8851)
}

/// The newest HCI version a Realtek ROM code with this LMP subversion
/// reports, where a controller with built-in firmware reports the same
/// subversion with a newer one: the RTL8761BU's ROM code reports HCI 10
/// (issue #808), an ASUS USB-BT600 on its built-in firmware 0x8761 with
/// HCI 14. None: no such controller known, the subversion alone decides.
fn realtek_rom_max_hci(lmp_subver: u16) -> Option<u8> {
    match lmp_subver {
        0x8761 => Some(10),
        _ => None,
    }
}

/// Whether a failed classic authentication says the device turned the
/// stored key down ([`btstack_sys::LinkKeyStore::refuse_from_le`]): not when that key
/// encrypted the link or the authentication collided with the device's own
/// (#602), which a second try may still hit; the device took the key
pub(crate) fn key_turned_down(collision: bool, encrypted: bool) -> bool {
    !(collision || encrypted)
}

/// A Realtek controller on its ROM code: an LMP subversion of
/// [`is_realtek_rom_lmp`] at an HCI version the ROM code reports
/// ([`realtek_rom_max_hci`])
fn is_realtek_rom(lmp_subver: u16, hci_ver: u8) -> bool {
    is_realtek_rom_lmp(lmp_subver) && realtek_rom_max_hci(lmp_subver).is_none_or(|max| hci_ver <= max)
}

/// The warning for a controller of a vendor whose chips need a firmware
/// download (MediaTek, Qualcomm, Atheros) when no loader of ours ran
/// without error in this run: a chip none of them covers, or a loader that
/// failed. None after a loader's success (its firmware loaded or running
/// already) and for the emulator's virtual controller.
fn missing_loader_warning(company: u16, loader_ok: bool, virtual_controller: bool) -> Option<String> {
    if loader_ok || virtual_controller || !matches!(company, 0x0046 | 0x001D | 0x0045) {
        return None;
    }
    let name = crate::chips::company_name(company).unwrap_or("unknown");
    Some(format!(
        "no firmware loader ran for this {name} controller; it runs the firmware it has (ROM only, unless Windows loaded one)"
    ))
}

/// A Realtek controller runs its ROM code while no Realtek setup ran: no
/// chip of BTstack's table configured (`realtek_pid` 0) and no loader of ours
/// loaded it ([`is_realtek_rom`])
fn rom_without_setup(
    company: u16,
    lmp_subver: u16,
    hci_ver: u8,
    realtek_pid: u16,
    loader_ok: bool,
    virtual_controller: bool,
) -> bool {
    company == COMPANY_ID_REALTEK
        && realtek_pid == 0
        && !loader_ok
        && !virtual_controller
        && is_realtek_rom(lmp_subver, hci_ver)
}

pub(crate) struct HostApp {
    pub shared: Arc<Shared>,
    pub controls: Arc<Controls>,
    pub stats: Arc<LinkStats>,
    pub jobs: mpsc::Receiver<Job>,
    pub events: mpsc::Sender<HostEvent>,
    pub media: rtrb::Consumer<MediaPacket>,
    /// The encode thread queues packets only while this is set
    pub media_streaming: crate::media::StreamingFlag,
    pub setup: Setup,
    /// The transport HCI runs on once the firmware loader is done, in place
    /// of the loader's own (the shared radio)
    pub after_loader: Option<Box<dyn HciBackend>>,
    pub afh: Option<Box<dyn crate::AfhSource>>,
    /// LE Audio (experimental): None while off
    pub le: Option<LeCore>,
    /// RFCOMM client channels of IPC clients
    pub rfcomm: Rfcomm,
    /// Classic L2CAP channels of vendor control protocols
    pub l2cap: L2cap,
    /// A device's services asked for (developer mode)
    pub sdp_services: SdpServices,
    /// A plain LE scan runs ([`crate::BtHost::le_survey`]): what it heard
    pub le_survey: Option<crate::le_survey::Survey>,

    // ---- connection (BTstack thread only) ----
    pub a2dp_cid: u16,
    pub avrcp_cid: u16,
    pub local_seid: u8,
    pub remote_seid: u8,
    pub remote_addr: Option<[u8; 6]>,
    /// The device of the AVRCP link (it may not be the A2DP one: an
    /// Auracast receiver such as Xiaomi Buds 5 connects its own)
    avrcp_addr: Option<[u8; 6]>,
    /// ACL handle of the HFP service level connection, once up
    pub hfp_acl: Option<u16>,
    /// The HFP audio connection (headset microphone)
    pub voice: crate::voice::Voice,
    /// Keyboards and mice (experimental, HostConfig::hid)
    pub hid: crate::hid::HidHost,
    /// The A2DP sink tool (developer mode): off unless the core turns it on
    pub sink: crate::sink::Sink,
    /// More headphones (developer mode): further A2DP source connections
    pub outputs: crate::outputs::Outputs,
    pub streaming: bool,
    /// What the configured stream is called (SetConfiguration::label)
    pub stream_codec: Option<&'static str>,
    /// The local endpoints' SEIDs by their tags (EndpointDef::tag)
    pub endpoints: HashMap<u16, u8>,
    pub can_send_requested: bool,
    /// Stream timing (stats.timing): when the pending can-send request was
    /// made, the last media packet sent, the last Number Of Completed
    /// Packets event
    can_send_asked: Option<Instant>,
    media_started: Option<Instant>,
    last_media_sent: Option<Instant>,
    last_completed: Option<Instant>,
    /// SEP discovery in progress
    sep_sinks: u8,
    sep_sinks_in_use: u8,
    /// Capabilities of the discovery in progress
    caps: RemoteSeps,

    // ---- init / chipset ----
    init_started: Instant,
    /// Manufacturer the controller reported in this init (Read Local Version)
    controller_company: Option<u16>,
    /// Adapters > Developer's command (crate::debug_command): waiting to be
    /// sent, then its opcode until the answer comes
    debug_command: Option<Vec<u8>>,
    debug_command_sent: Option<u16>,
    /// Packets the controller reported completed (Number Of Completed
    /// Packets), by connection handle; logged when the handle disconnects,
    /// so a CIS that never had one shows 0 (issue #86: MediaTek ISO)
    completed_by_handle: std::collections::BTreeMap<u16, u64>,
    rtk_version_seen: bool,
    rtk_lmp_first: u16,
    rtk_hci_first: u8,
    rtk_verify_pending: bool,
    /// Version reads left before the download stays "not verified"
    rtk_verify_tries: u8,
    bcm_checked: bool,
    /// The chip bring-up before HCI init (raw transport): Intel's firmware
    /// download
    loader: Option<Box<dyn ChipLoader>>,
    /// The step and percent last told to setup.on_loader
    loader_shown: Option<(&'static str, Option<u8>)>,
    /// A chip loader finished without error in this run (its firmware
    /// loaded, or running already): no "no loader" warning then
    loader_ok: bool,
    /// The loader's last step that sent the chip something ("download"),
    /// for the error when it stops part way (issue #692)
    loader_step: &'static str,
    /// The controller answered the loader at least once
    loader_answered: bool,

    // ---- AVRCP ----
    volume_in_flight: Option<Instant>,
    playback_status: u8,
    playback_prev_frames: u64,
    playback_idle_ticks: u32,
    playback_hold_until: Instant,
    /// The controller's flush count last added to stats.controller_flushes
    flushes_seen: u32,

    // ---- AFH ----
    afh_sent_map: Option<[u8; 10]>,
    le_afh_sent_map: Option<[u8; 5]>,
    le_afh_pending: Option<[u8; 5]>,
    afh_policy_version_seen: Option<u32>,
    afh_ticks: u32,
    /// The controller's recent AFH maps ("blend") and the link they are of
    afh_history: crate::afh::ControllerHistory,
    afh_history_handle: Option<u16>,
    bad: bad_channels::BadChannels,
    lost: lost_reports::LostReports,
    /// Page scan is off for a busy stream
    page_scan_off: bool,
    /// The adapter whose own LE bonds file this run uses (set once HCI init
    /// read its address)
    le_bonds_adapter: Option<[u8; 6]>,
    /// The adapter whose own link key file this run uses (set once HCI
    /// init read its address; crate::link_keys)
    link_keys_adapter: Option<[u8; 6]>,
    /// The next radio reading is RSSI (else the AFH map). Its own toggle: a
    /// classification sent on a tick must not always skip the same reading
    read_rssi_next: bool,

    // ---- link details ----
    link: LinkTracker,
    /// ACL handle of the started stream (its controller backlog)
    media_acl: Option<u16>,
    /// The stream's rate after a voice link (#86)
    esco: EscoWatch,
    /// A stream whose link takes no packets any more (#86)
    stall: crate::stall_watch::StallWatch,
    /// The stream is down but should be playing — the sink suspended it
    /// itself, or our soft reset after voice-assistant interference did:
    /// restarting it with START is the source's job, or it stays dead until
    /// a reconnect
    sink_suspended: bool,
    /// START attempts left for the current recovery episode
    suspend_restarts: u8,
    /// The one warn for this episode already logged (slow-retry mode)
    suspend_warned: bool,
    /// HFP was let go on purpose to end a headphones-opened audio or
    /// voice-recognition session: the service level connection is opened
    /// again when its release lands (see the VR ACTIVATED arm)
    hfp_reopen: bool,
}

/// The SET_CONFIGURATION of `config` from the local endpoint `local` on the
/// A2DP connection `cid` (the stream's, or a further headphone's,
/// [`crate::outputs`]); BTstack's request status
pub(crate) fn send_config(stack: &Stack, cid: u16, local: u8, config: &SetConfiguration) -> u8 {
    crate::btstack_codec::set_configuration(stack, cid, local, config)
}

/// An A2DP connection the device opened after our connect to it failed
/// (not one cancelled), while nothing streams: the core may connect over it
pub(crate) fn device_a2dp_after_failure(from_device: bool, s: &crate::shared::State) -> bool {
    from_device
        && !s.connected
        && !s.streaming
        && s.last_connect_failure.is_some_and(|f| f != ConnectFailure::Cancelled)
}

/// Why the signaling connection failed. Page timeout, or a device that never
/// took the connection: no answer. Connection / L2CAP RTX timeout, a
/// connection BTstack gave up on, or an SDP query cut off: the link came up
/// and then carried nothing.
pub(crate) fn signaling_failure(status: u8) -> ConnectFailure {
    match status {
        ERROR_CODE_PAGE_TIMEOUT | ERROR_CODE_CONNECTION_ACCEPT_TIMEOUT_EXCEEDED => ConnectFailure::NoAnswer,
        L2CAP_CONNECTION_RESPONSE_RESULT_REFUSED_SECURITY
        | L2CAP_CONNECTION_PIN_OR_LINK_KEY_MISSING
        | ERROR_CODE_AUTHENTICATION_FAILURE
        | ERROR_CODE_PIN_OR_KEY_MISSING => ConnectFailure::AuthFailed,
        ERROR_CODE_CONNECTION_TIMEOUT
        | ERROR_CODE_LMP_RESPONSE_TIMEOUT
        | ERROR_CODE_LMP_ERROR_TRANSACTION_COLLISION
        | ERROR_CODE_DIFFERENT_TRANSACTION_COLLISION
        | ERROR_CODE_CONTROLLER_BUSY
        | ERROR_CODE_CONNECTION_FAILED_TO_BE_ESTABLISHED
        | L2CAP_CONNECTION_RESPONSE_RESULT_RTX_TIMEOUT
        | L2CAP_CONNECTION_BASEBAND_DISCONNECT
        | SDP_QUERY_INCOMPLETE
        | ERROR_CODE_UNSPECIFIED_ERROR => ConnectFailure::LinkLost,
        ERROR_CODE_ACL_CONNECTION_ALREADY_EXISTS => ConnectFailure::Crossed,
        _ => ConnectFailure::Other,
    }
}

/// A plain LE scan beside a stream: 15 ms of every 100 ms (0.625 ms units),
/// leaving the radio to classic audio
const SURVEY_STREAMING: (u16, u16) = (0x00A0, 0x0018);
/// Without a stream: 30 ms of every 60 ms
const SURVEY_IDLE: (u16, u16) = (0x0060, 0x0030);

impl HostApp {
    /// Starts a plain LE scan ([`crate::BtHost::le_survey`]); false while
    /// an LE Audio scan runs. The shared radio's own scan runs already,
    /// and is left as it is.
    pub(crate) fn start_le_survey(&mut self, stack: &Stack) -> bool {
        if self.le.as_ref().is_some_and(|le| le.scanning()) || self.le_survey.is_some() {
            return false;
        }
        self.le_survey = Some(crate::le_survey::Survey::default());
        if !self.setup.shared_radio {
            let (interval, window) = if self.streaming { SURVEY_STREAMING } else { SURVEY_IDLE };
            stack.le_set_scan_params(true, interval, window, 0);
            stack.le_start_scan();
        }
        tracing::info!("LE survey: scan started");
        true
    }

    pub(crate) fn stop_le_survey(&mut self, stack: &Stack) -> Vec<crate::le_survey::NearbyLe> {
        let Some(mut survey) = self.le_survey.take() else { return Vec::new() };
        if !self.setup.shared_radio && !self.le.as_ref().is_some_and(|le| le.scanning()) {
            stack.le_stop_scan();
        }
        let found = survey.take();
        tracing::info!("LE survey: {} advertiser(s)", found.len());
        found
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shared: Arc<Shared>,
        controls: Arc<Controls>,
        stats: Arc<LinkStats>,
        jobs: mpsc::Receiver<Job>,
        events: mpsc::Sender<HostEvent>,
        media: rtrb::Consumer<MediaPacket>,
        media_streaming: crate::media::StreamingFlag,
        setup: Setup,
        afh: Option<Box<dyn crate::AfhSource>>,
        le: Option<LeCore>,
    ) -> HostApp {
        let hid =
            crate::hid::HidHost::new(setup.hid_engine.clone(), setup.hid.as_ref().and_then(|h| h.virtual_keyboard));
        HostApp {
            shared,
            controls,
            stats,
            jobs,
            events,
            media,
            media_streaming,
            setup,
            after_loader: None,
            afh,
            le,
            rfcomm: Rfcomm::default(),
            l2cap: L2cap::default(),
            sdp_services: SdpServices::default(),
            le_survey: None,
            a2dp_cid: 0,
            avrcp_cid: 0,
            local_seid: 0,
            remote_seid: 0,
            remote_addr: None,
            avrcp_addr: None,
            hfp_acl: None,
            voice: Default::default(),
            hid,
            sink: Default::default(),
            outputs: Default::default(),
            streaming: false,
            stream_codec: None,
            endpoints: HashMap::new(),
            can_send_requested: false,
            can_send_asked: None,
            media_started: None,
            last_media_sent: None,
            last_completed: None,
            sep_sinks: 0,
            sep_sinks_in_use: 0,
            caps: Default::default(),
            init_started: Instant::now(),
            controller_company: None,
            debug_command: None,
            debug_command_sent: None,
            completed_by_handle: Default::default(),
            rtk_version_seen: false,
            rtk_lmp_first: 0,
            rtk_hci_first: 0,
            rtk_verify_pending: false,
            rtk_verify_tries: 0,
            bcm_checked: false,
            loader: None,
            loader_shown: None,
            loader_ok: false,
            loader_step: "",
            loader_answered: false,
            volume_in_flight: None,
            playback_status: AVRCP_PLAYBACK_STATUS_STOPPED,
            playback_prev_frames: 0,
            playback_idle_ticks: 0,
            playback_hold_until: Instant::now(),
            flushes_seen: 0,
            afh_sent_map: None,
            le_afh_sent_map: None,
            le_afh_pending: None,
            afh_policy_version_seen: None,
            afh_ticks: 0,
            afh_history: Default::default(),
            afh_history_handle: None,
            bad: Default::default(),
            lost: Default::default(),
            page_scan_off: false,
            le_bonds_adapter: None,
            link_keys_adapter: None,
            read_rssi_next: true,
            link: LinkTracker::default(),
            media_acl: None,
            esco: EscoWatch::default(),
            stall: Default::default(),
            sink_suspended: false,
            suspend_restarts: 0,
            suspend_warned: false,
            hfp_reopen: false,
        }
    }

    /// The Device ID record `addr` lists, for the link's details
    pub(crate) fn device_id_read(&mut self, addr: [u8; 6], id: Option<crate::sdp_services::DeviceId>) {
        self.link.device_id_read(addr, id);
        self.publish_link();
    }

    /// The A2DP link's details into the stats (cleared without one)
    fn publish_link(&self) {
        let handle = self.shared.lock().a2dp_con_handle;
        self.link.publish(&self.stats, handle);
    }

    /// What the controller holds of the stream's link now
    fn sample_controller_backlog(&self, stack: &Stack) {
        if let Some(n) = self.media_acl.and_then(|h| stack.acl_packets_in_controller(h)) {
            self.stats.record_controller_backlog(n);
        }
    }

    fn init_failed(&self, failure: InitFailure) {
        self.shared.update(|s| {
            if s.init_done.is_none() {
                s.init_done = Some(Err(failure));
            }
        });
    }

    // ======================================================================
    // Setup
    // ======================================================================

    /// The chip's firmware loader on the transport installed already, then
    /// HCI init (on `after_loader`, if there is one)
    pub fn start_firmware_loader(&mut self, stack: &Stack, loader: FirmwareLoader) {
        match loader {
            FirmwareLoader::Intel => self.start_intel_loader(stack),
            FirmwareLoader::MediaTek => self.start_mediatek_loader(stack),
            FirmwareLoader::Qualcomm => self.start_qualcomm_loader(stack),
            FirmwareLoader::Atheros => self.start_atheros_loader(stack),
            FirmwareLoader::RealtekDriver { chip, file } => self.start_realtek_driver_loader(stack, chip, file),
            FirmwareLoader::Broadcom => self.start_broadcom_loader(stack),
        }
    }

    /// The Intel firmware download (crate::intel), then HCI init. Intel
    /// controllers start in a bootloader after a cold boot; with the
    /// firmware running the loader is done after one command. The firmware
    /// folder first, then Intel's Windows driver.
    fn start_intel_loader(&mut self, stack: &Stack) {
        let (dir, adapter) = (self.setup.firmware_dir.clone(), self.setup.firmware_adapter);
        tracing::info!("Intel adapter: checking bootloader firmware");
        let loader = intel::Loader::new(crate::firmware_pick::reader(dir, adapter, intel::SOURCE))
            .with_driver(Box::new(move |req| intel::driver::from_windows_driver_for(req, adapter)));
        self.start_loader(stack, Box::new(loader));
    }

    /// The MediaTek MT79xx firmware download (crate::mediatek), then HCI
    /// init: the firmware folder first, then MediaTek's Windows driver
    /// (crate::firmware_pick)
    fn start_mediatek_loader(&mut self, stack: &Stack) {
        let (dir, adapter) = (self.setup.firmware_dir.clone(), self.setup.firmware_adapter);
        tracing::info!("MediaTek adapter: checking its firmware");
        let loader = mediatek::Loader::new(crate::firmware_pick::reader(dir, adapter, mediatek::SOURCE));
        // Adapters > Developer: a register write and the command before reset
        let command = crate::debug_command::get().filter(|_| crate::debug_command::before_reset());
        let loader =
            crate::mtk_debug_steps::DebugSteps::wrap(Box::new(loader), crate::debug_command::register(), command);
        self.start_loader(stack, loader);
    }

    /// The Qualcomm rampatch and NVM download (crate::qualcomm), then HCI
    /// init: the firmware folder first, then Qualcomm's Windows driver
    fn start_qualcomm_loader(&mut self, stack: &Stack) {
        let (dir, adapter) = (self.setup.firmware_dir.clone(), self.setup.firmware_adapter);
        tracing::info!("Qualcomm adapter: checking its firmware");
        let loader = qualcomm::Loader::new(crate::firmware_pick::reader(dir, adapter, qualcomm::SOURCE));
        self.start_loader(stack, Box::new(loader));
    }

    /// The Qualcomm Atheros AR30xx patch and system configuration download
    /// (crate::atheros), then HCI init: the firmware folder first, then
    /// Qualcomm Atheros' Windows driver
    fn start_atheros_loader(&mut self, stack: &Stack) {
        let (dir, adapter) = (self.setup.firmware_dir.clone(), self.setup.firmware_adapter);
        tracing::info!("Qualcomm Atheros adapter: checking its firmware");
        let loader = atheros::Loader::new(crate::firmware_pick::reader(dir, adapter, atheros::SOURCE));
        self.start_loader(stack, Box::new(loader));
    }

    /// The download of a Realtek chip whose firmware only Realtek's Windows
    /// driver has (crate::realtek_btnic), then HCI init: the firmware folder
    /// first, then the driver
    fn start_realtek_driver_loader(&mut self, stack: &Stack, chip: &'static str, file: &'static str) {
        let (dir, adapter) = (self.setup.firmware_dir.clone(), self.setup.firmware_adapter);
        tracing::info!("Realtek {chip}: checking its firmware");
        let loader =
            realtek_btnic::Loader::new(crate::firmware_pick::reader(dir, adapter, realtek_btnic::SOURCE), chip, file);
        self.start_loader(stack, Box::new(loader));
    }

    /// The patch of Broadcom's Windows driver (crate::broadcom), then HCI
    /// init: the firmware folder first, then the driver
    fn start_broadcom_loader(&mut self, stack: &Stack) {
        let dir = self.setup.firmware_dir.clone();
        tracing::info!("Broadcom adapter: checking its patch");
        // No .hcd in the folder: BTstack's PatchRAM check after Read Local
        // Version has nothing to do
        self.bcm_checked = true;
        let adapter = self.setup.firmware_adapter;
        let mut loader = broadcom::Loader::new(crate::firmware_pick::reader(dir, adapter, broadcom::SOURCE));
        if let Some(marks) = self.setup.broadcom_marks.clone() {
            loader = loader.with_marks(marks, env!("CARGO_PKG_VERSION"));
        }
        self.start_loader(stack, Box::new(loader));
    }

    /// A tool (the chip probe, a chip script) on the transport installed
    /// already, in place of HCI init: its report goes to `setup.probe`
    pub fn start_tool(&mut self, stack: &Stack, tool: Tool) {
        let loader = tool.loader(&self.setup.firmware_dir);
        self.start_loader(stack, loader);
    }

    /// A chip bring-up (crate::bringup) on the transport installed already,
    /// then HCI init
    fn start_loader(&mut self, stack: &Stack, mut loader: Box<dyn ChipLoader>) {
        crate::set_firmware_failure(None);
        self.loader_step = "";
        self.loader_answered = false;
        if !stack.raw_begin() {
            tracing::error!("could not open the Bluetooth adapter");
            if let Some(tx) = self.setup.probe.take() {
                let _ = tx.send(tool::failed(tool::NOT_OPENED));
            }
            self.init_failed(InitFailure::Failed);
            return;
        }
        let actions = loader.start();
        self.loader = Some(loader);
        self.run_loader(stack, actions);
    }

    fn run_loader(&mut self, stack: &Stack, actions: Vec<bringup::Action>) {
        let mut actions: std::collections::VecDeque<_> = actions.into();
        while let Some(action) = actions.pop_front() {
            let failed = match action {
                // Done at once; what the loader answers runs before the
                // actions after it
                bringup::Action::UsbControl(request) => {
                    let result = stack.raw_control(&request);
                    self.loader_answered |= result.is_ok();
                    if let Some(loader) = self.loader.as_mut() {
                        for a in loader.on_control(result).into_iter().rev() {
                            actions.push_front(a);
                        }
                    }
                    None
                }
                bringup::Action::Command(c) => {
                    (!stack.raw_send(HCI_COMMAND_DATA_PACKET, &c)).then_some("the adapter does not take commands")
                }
                bringup::Action::BulkCommand(c) => {
                    (!stack.raw_send_bulk_command(&c)).then_some("the adapter does not take commands")
                }
                bringup::Action::Bootloader(on) => {
                    stack.set_bootloader(on);
                    None
                }
                bringup::Action::Timer(ms) => {
                    (!stack.timer_start(TIMER_LOADER, ms)).then_some("the loader's timer could not be started")
                }
                bringup::Action::Done(result) => {
                    self.loader_done(stack, result);
                    return;
                }
            };
            if let Some(why) = failed {
                self.loader_done(stack, Err(bringup::LoadError::Host(why)));
                return;
            }
        }
        self.show_loader();
    }

    /// Tells HostConfig::on_loader where the loader is, when its step or
    /// percent changed (not for the tools, whose reports say it)
    fn show_loader(&mut self) {
        if let Some(step) = self.loader.as_ref().map(|l| l.step()).filter(|s| !s.is_empty()) {
            self.loader_step = step;
        }
        let (Some(loader), Some(hook)) = (self.loader.as_ref(), self.setup.on_loader.as_ref()) else { return };
        if self.setup.probe.is_some() || loader.step().is_empty() {
            return;
        }
        let percent = loader.progress().filter(|(_, all)| *all > 0).map(|(n, all)| (n * 100 / all).min(100) as u8);
        let now = (loader.step(), percent);
        if self.loader_shown == Some(now) {
            return;
        }
        self.loader_shown = Some(now);
        hook(&bringup::LoaderProgress { vendor: loader.vendor(), step: now.0.to_owned(), percent, done: None });
    }

    /// The loader's end, for HostConfig::on_loader
    fn show_loader_done(&mut self, vendor: &'static str, step: String, ok: bool) {
        self.loader_shown = None;
        if let (Some(hook), None) = (self.setup.on_loader.as_ref(), self.setup.probe.as_ref()) {
            hook(&bringup::LoaderProgress { vendor, step, percent: None, done: Some(ok) });
        }
    }

    fn loader_done(&mut self, stack: &Stack, result: Result<bringup::Outcome, bringup::LoadError>) {
        stack.timer_stop(TIMER_LOADER);
        let Some(mut loader) = self.loader.take() else { return };
        // The probe: no HCI init after it. Raw mode stays until the stack is
        // shut down, so BTstack gets no packet
        if let Some(tx) = self.setup.probe.take() {
            let mut report = loader.take_report().unwrap_or_default();
            if let Err(e) = &result {
                report.error = Some(e.to_string());
            }
            report.usb = stack.usb_descriptors();
            let _ = tx.send(report);
            return;
        }
        let vendor = loader.vendor();
        match result {
            Ok(outcome) => {
                stack.raw_end();
                if outcome == bringup::Outcome::Rom {
                    crate::driver_files::note_rom();
                }
                let said = match outcome {
                    bringup::Outcome::AlreadyRunning => "firmware running already".to_owned(),
                    bringup::Outcome::Loaded { firmware, detail: Some(detail) } => {
                        format!("firmware {firmware} loaded ({detail})")
                    }
                    bringup::Outcome::Loaded { firmware, detail: None } => format!("firmware {firmware} loaded"),
                    bringup::Outcome::Rom => "ROM firmware, nothing to load".to_owned(),
                    // Only from the probe, which returned above
                    bringup::Outcome::Probed => String::new(),
                };
                tracing::info!("{vendor} controller: {said}");
                self.loader_ok = true;
                self.show_loader_done(vendor, said, true);
                let next = self.after_loader.take();
                if next.is_some() {
                    // Free the adapter for the transport that takes it over
                    stack.close_installed_transport();
                }
                self.setup_hci_and_power_on(stack, next);
            }
            // Raw mode stays to the end of the run: hci_init has not run, so
            // BTstack must get no packet (late answers go to the app, which
            // drops them), and the transport keeps its bootloader mode (the
            // controller is still in its bootloader)
            Err(e) => {
                // File names only: the firmware folder's path holds the
                // user's name
                let step = self.loader_step;
                let answered = self.loader_answered;
                match &e {
                    bringup::LoadError::MissingFile(file) => {
                        let files = loader.missing_file_hint(file);
                        tracing::error!(
                            "{vendor} firmware download failed: {file} was not found in the firmware folder or \
                             the vendor's Windows driver. Put {files} in the firmware folder and connect again."
                        );
                    }
                    e if step.is_empty() => tracing::error!("{vendor} firmware download failed: {e}"),
                    e => tracing::error!("{vendor} firmware download failed at the step \"{step}\": {e}"),
                }
                let said = match &e {
                    bringup::LoadError::MissingFile(file) => format!("{} missing", loader.missing_file_hint(file)),
                    e => e.to_string(),
                };
                self.show_loader_done(vendor, said, false);
                // The adapter's start fails with the advice to replug it, or
                // with the files to get
                let missing = match &e {
                    bringup::LoadError::MissingFile(file) => loader.missing_files(file),
                    _ => Vec::new(),
                };
                let (failure, mut why) =
                    loader_failure(vendor, &e, missing, &crate::driver_files::loaded_firmware(), step, answered);
                // Whether the vendor's driver is there: "install it" or "its
                // version has no firmware for this adapter"
                if let Some(crate::FirmwareFailure::Missing { folder: false, driver_installed, .. }) = &mut why {
                    *driver_installed = self
                        .setup
                        .firmware_adapter
                        .and_then(|(vid, pid)| crate::driver_facts::vendor_driver_installed(vid, pid));
                }
                crate::set_firmware_failure(why);
                self.init_failed(failure);
            }
        }
    }

    /// hci_init() through hci_power_control(ON). Directly from the init
    /// closure, or once the Intel firmware download has finished (then the
    /// transport is installed already: `backend` is None).
    pub fn setup_hci_and_power_on(&mut self, stack: &Stack, backend: Option<Box<dyn HciBackend>>) {
        match backend {
            Some(b) => stack.hci_init(b),
            None => stack.hci_init_installed(),
        }
        let pid = self.setup.realtek_pid;
        if pid != 0 {
            tracing::info!("Realtek adapter PID 0x{pid:04X}");
            // The driver opens the .bin files (csrc/realtek.c); the
            // extension-less copies earlier versions made are not needed
            if let Some((fw, cfg)) = self.setup.realtek_files.clone() {
                remove_alias(&self.setup.firmware_dir, &fw);
                remove_alias(&self.setup.firmware_dir, &cfg);
            }
            // BTstack reads the file itself, by its path
            self.setup.realtek_firmware_file = self
                .setup
                .realtek_firmware_file
                .take()
                .and_then(|p| bt_chips::driver_files::path_to_read(&p, &self.setup.firmware_dir));
            let driver_fw = self.setup.realtek_firmware_file.as_ref().map(|p| p.to_string_lossy().into_owned());
            // Realtek's Windows driver's firmware, or the custom files
            for (kind, p) in
                [("firmware", &self.setup.realtek_firmware_file), ("config", &self.setup.realtek_config_file)]
            {
                if let Some(p) = p {
                    tracing::info!(
                        "Realtek {kind}: {} ({} bytes) instead of the chip's file in the firmware folder",
                        p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
                        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
                    );
                }
            }
            let own_cfg = self.setup.realtek_config_file.as_ref().map(|p| p.to_string_lossy().into_owned());
            stack.realtek_setup(
                pid,
                &self.setup.firmware_dir.to_string_lossy(),
                driver_fw.as_deref(),
                own_cfg.as_deref(),
            );
            stack.set_chipset_realtek();
        } else {
            tracing::info!("no Realtek PID configured, skipping the Realtek chipset init");
        }

        tracing::debug!(
            "hci setup: link key file {:?}, battery (HFP) {}, LE Audio {}, controller {:?}",
            self.setup.link_key_file,
            self.setup.battery,
            self.le.is_some(),
            self.setup.controller
        );
        // The shared file until the adapter's address is read, then the
        // adapter's own (use_adapter_link_keys)
        self.link_keys_adapter = None;
        match &self.setup.link_key_file {
            Some(file) => {
                let shared = FileLinkKeyStore::open(file).saved_by(self.setup.saver.clone());
                stack.set_link_key_store(Some(Box::new(shared)));
            }
            None => stack.set_link_key_store(None),
        }
        // Page timeout ~20 s (0x8000 * 0.625 ms)
        stack.gap_setup(CLASS_OF_DEVICE, 0x8000, &self.setup.local_name);
        // L2CAP before any profile: it registers with HCI for Connection
        // Complete events
        stack.l2cap_init();
        // Before any link opens: the flush timeout is written when one does
        self.flushes_seen = 0;
        self.apply_media_flush(stack, crate::stats::configured_media_flush_ms());
        stack.sdp_init();
        stack.add_hci_event_handler();
        stack.a2dp_source_init();
        stack.avrcp_init();
        // Controller category 2 (monitor / amplifier): our CT sends absolute
        // volume; target category 1 (player): the headphones' buttons
        stack.sdp_register_records(AVRCP_FEATURE_MASK_CATEGORY_MONITOR_OR_AMPLIFIER, TARGET_FEATURES);
        self.register_endpoints(stack);
        // Battery level: HFP's service level connection; with voice
        // (headset microphone, developer mode) also the audio connection
        if self.setup.battery || self.setup.voice {
            stack.hfp_ag_init(self.setup.voice);
            self.voice.on_ag_init();
        }
        // Keyboards and mice (experimental, developer mode; issue #413)
        if self.setup.hid.is_some() {
            self.hid.stack_init(stack);
            stack.timer_start(TIMER_HID_LEDS, crate::hid::LEDS_TICK_MS);
        }
        // LE Audio (developer mode): SM, GATT client / server, ISO. Without
        // it only SM and the bonds file, for the LE keys of classic devices
        // (issue #86); nothing of LE Audio runs then.
        // The bonds of the adapter itself follow once its address is read
        // (use_adapter_bonds), with the LE keys taken from Windows
        self.le_bonds_adapter = None;
        if let Some(le) = self.le.as_mut() {
            le.stack_init(stack);
        } else if let Some(keys) = self.setup.le_keys.as_ref().filter(|_| !stack.le_initialized()) {
            tracing::info!("LE keys: initializing (SM, bonds)");
            let shared = crate::le_bond_file::TlvFile::open(&keys.bonds_file);
            stack.le_init(Box::new(shared.saved_by(self.setup.saver.clone())));
        }
        // The Realtek driver sends vendor commands before HCI Reset (reading
        // the LMP subversion); without custom pre-init that step runs in the
        // download's slot and the download never happens
        if pid != 0 {
            stack.enable_custom_pre_init();
        }
        self.controller_company = None;
        self.rtk_version_seen = false;
        self.rtk_lmp_first = 0;
        self.rtk_hci_first = 0;
        self.rtk_verify_pending = false;
        self.rtk_verify_tries = 0;
        self.init_started = Instant::now();
        self.shared.update(|s| {
            s.power_on_at = Some(Instant::now());
            s.realtek_rom = false;
            s.hci_version_settled = false;
        });
        tracing::info!("hci_init done, powering on");
        if stack.power_on().is_err() {
            tracing::error!("could not open the Bluetooth adapter");
            // Issue #81: an RTL8852BU whose firmware was missing failed here
            // with "failed to initialize WinUSB (error 50)", which reads as
            // a driver problem; the firmware was all it lacked
            let missing = self.missing_realtek_files(true);
            if !missing.is_empty() {
                tracing::warn!(
                    "the Realtek firmware is missing too ({} in the firmware folder): add it, then start again",
                    missing.join(", ")
                );
            }
            self.init_failed(InitFailure::Failed);
        }
    }

    /// The chip's Realtek files not in the firmware folder ("rtl8852bu_fw.bin"),
    /// the config file too if `with_config`
    fn missing_realtek_files(&self, with_config: bool) -> Vec<String> {
        let Some((fw, cfg)) = self.setup.realtek_files.as_ref().filter(|_| self.setup.realtek_pid != 0) else {
            return Vec::new();
        };
        let dir = &self.setup.firmware_dir;
        // Realtek's Windows driver's file stands in for the firmware (the
        // custom firmware's is the folder's own: checked as one)
        let fw = (!self.setup.realtek_firmware_file.as_ref().is_some_and(|p| p.is_file())).then_some(fw);
        [fw, with_config.then_some(cfg)]
            .into_iter()
            .flatten()
            // The driver also takes the extension-less file alone
            .filter(|s| !dir.join(format!("{s}.bin")).is_file() && !dir.join(s.as_str()).is_file())
            .map(|s| format!("{s}.bin"))
            .collect()
    }

    /// Read the version after the Realtek download; the result decides
    /// between "loaded" and the ROM code (on_local_version)
    fn verify_realtek_download(&mut self, stack: &Stack) {
        if stack.cmd_read_local_version() == ERROR_CODE_SUCCESS {
            self.rtk_verify_pending = true;
        } else if self.rtk_verify_tries > 0 {
            // HCI is busy right after start-up: again a moment later
            tracing::debug!("realtek verify: HCI busy, retrying ({} tries left)", self.rtk_verify_tries);
            self.rtk_verify_tries -= 1;
            stack.timer_start(TIMER_RTK_VERIFY, RTK_VERIFY_RETRY_MS);
        } else {
            tracing::info!(
                "Realtek firmware download ran (ROM LMP subversion 0x{:04X}); not verified",
                self.rtk_lmp_first
            );
            self.shared.update(|s| s.hci_version_settled = true);
        }
    }

    fn register_endpoints(&mut self, stack: &Stack) {
        for (slot, ep) in self.setup.a2dp.source.iter().enumerate() {
            match stack.create_stream_endpoint(slot, ep.codec_type, &ep.caps, &ep.config) {
                Some(seid) => {
                    tracing::debug!("registered the {} endpoint (SEID {seid})", ep.label);
                    self.endpoints.insert(ep.tag, seid);
                }
                None => tracing::warn!("failed to register the {} endpoint", ep.label),
            }
        }
    }

    // ======================================================================
    // Jobs (called through BtHost)
    // ======================================================================

    /// a2dp_source_establish_stream; resets the capability discovery
    pub fn establish(&mut self, stack: &Stack, addr: [u8; 6]) -> Result<(), u8> {
        self.remote_addr = Some(addr);
        self.caps = Default::default();
        self.sep_sinks = 0;
        self.sep_sinks_in_use = 0;
        self.stream_codec = None;
        // Packets of a previous stream must not go out on this one
        while self.media.pop().is_ok() {}
        self.can_send_requested = false;
        tracing::debug!("establish: {} (acl {:?})", addr_str(&addr), stack.acl_state(&addr));
        // Authenticate and encrypt before the SDP query, as Windows does.
        // Some headphones (Sony ULT WEAR) ignore L2CAP on a link that is not
        // authenticated yet and drop it after 10 s (issue #602).
        stack.secure_next_sdp(Some(&addr));
        self.update_media_flush(stack);
        match stack.a2dp_establish_stream(&addr) {
            Ok(cid) => {
                tracing::debug!("establish: a2dp cid 0x{cid:04X}");
                self.a2dp_cid = cid;
                Ok(())
            }
            Err(status) => {
                stack.secure_next_sdp(None);
                tracing::debug!("establish: refused 0x{status:02X} ({})", hci_error_string(status));
                Err(status)
            }
        }
    }

    /// Closes an AVDTP connection to `addr` BTstack still knows (left over
    /// when a stream was given up on), which would make
    /// a2dp_source_establish_stream fail with COMMAND_DISALLOWED. Returns
    /// whether a release event follows.
    pub fn release_leftover(&mut self, stack: &Stack, addr: [u8; 6]) -> Option<bool> {
        let (state, cid) = stack.avdtp_state_for_addr(&addr);
        tracing::debug!("leftover AVDTP for {}: {state:?} (cid 0x{cid:04X})", addr_str(&addr));
        if state == AvdtpState::None {
            return None;
        }
        tracing::info!("closing a leftover AVDTP connection (cid 0x{cid:04x}) first");
        stack.a2dp_disconnect(cid);
        Some(state == AvdtpState::Open)
    }

    /// `addr` has the current A2DP connection open. Called between attempts,
    /// when none of ours is left: it is one the device opened.
    pub fn has_a2dp_from_device(&self, stack: &Stack, addr: [u8; 6]) -> bool {
        let (state, cid) = stack.avdtp_state_for_addr(&addr);
        tracing::debug!("A2DP of {}: {state:?} (cid 0x{cid:04X}, ours 0x{:04X})", addr_str(&addr), self.a2dp_cid);
        state == AvdtpState::Open && cid == self.a2dp_cid
    }

    /// The answer to an AVDTP query of ours is still awaited on the current
    /// A2DP connection
    pub fn a2dp_query_pending(&self, stack: &Stack) -> bool {
        self.a2dp_cid != 0 && stack.avdtp_query_pending(self.a2dp_cid)
    }

    /// True when `configured` uses our local endpoint for `config.tag` and the
    /// exact codec information of `config`.
    pub fn stream_config_matches(&self, config: &SetConfiguration, configured: &(u8, Option<Vec<u8>>)) -> bool {
        let ours = self.endpoints.get(&config.tag).copied();
        let same = configured.1.as_ref() == Some(&config.info);
        ours == Some(configured.0) && same
    }

    /// Takes the stream the device configured and opened itself for
    /// `config`: our endpoint for its codec, the same codec information.
    /// BTstack gives none for SBC and AAC (crate::btstack_codec): those are
    /// never taken.
    pub fn adopt_device_stream(&mut self, config: &SetConfiguration, configured: &(u8, Option<Vec<u8>>)) -> bool {
        if !self.stream_config_matches(config, configured) {
            return false;
        }
        self.stream_codec = Some(config.label);
        // Packets of a previous stream must not go out on this one
        while self.media.pop().is_ok() {}
        self.can_send_requested = false;
        true
    }

    /// Tears down a half-open or open AVDTP connection after a failed or
    /// cancelled connect, or for a disconnect. Returns whether a release
    /// event follows.
    pub fn abort(&mut self, stack: &Stack) -> bool {
        if self.a2dp_cid == 0 {
            tracing::debug!("abort: no a2dp cid");
            return false;
        }
        tracing::debug!("abort: cid 0x{:04X} {:?}", self.a2dp_cid, stack.avdtp_state_for_cid(self.a2dp_cid));
        match stack.avdtp_state_for_cid(self.a2dp_cid) {
            // Already finalized by BTstack (e.g. signaling connect failed)
            AvdtpState::None => false,
            // Signaling channel up: normal close, RELEASED follows
            AvdtpState::Open => {
                stack.a2dp_disconnect(self.a2dp_cid);
                true
            }
            // Not open yet (SDP query / waiting for L2CAP): the disconnect
            // emits a failed CONNECTION_ESTABLISHED and frees the connection
            // at once, but a pending outgoing L2CAP channel would be
            // orphaned: drop the ACL too if it is up. A page still running
            // has no valid handle: it is cancelled, or the next connection
            // waits behind its SDP query until the page times out
            AvdtpState::Pending => {
                stack.a2dp_disconnect(self.a2dp_cid);
                if let Some(addr) = self.remote_addr {
                    match stack.acl_state(&addr) {
                        AclState::Open(handle) => {
                            tracing::debug!("abort: dropping ACL handle 0x{handle:04X} of the pending connection");
                            stack.disconnect(handle);
                        }
                        AclState::Paging => {
                            tracing::info!("cancelling the page of {}", addr_str(&addr));
                            stack.cmd_create_connection_cancel(&addr);
                        }
                        _ => {}
                    }
                }
                false
            }
        }
    }

    /// The device being streamed to, connected (not while the connection is
    /// set up, which may be given up on)
    pub fn streams_to(&self, addr: [u8; 6]) -> bool {
        self.a2dp_cid != 0 && self.remote_addr == Some(addr) && self.shared.lock().connected
    }

    /// After an abort: this was never a live stream. RFCOMM channels to the
    /// device go too, in case no signaling release came to close them.
    pub fn forget_connection(&mut self, stack: &Stack) {
        tracing::debug!("forget connection (cid 0x{:04X}, streaming {})", self.a2dp_cid, self.streaming);
        if let Some(addr) = self.remote_addr {
            self.rfcomm.close_device(stack, addr);
            self.l2cap.close_device(stack, addr);
        }
        self.a2dp_cid = 0;
        self.set_streaming(false);
        self.send_link_reads(stack);
        self.can_send_requested = false;
    }

    /// HCI Disconnect of the ACL link to the remote. True if one is going down.
    pub fn drop_acl(&mut self, stack: &Stack) -> bool {
        let Some(addr) = self.remote_addr else { return false };
        let state = stack.acl_state(&addr);
        tracing::debug!("drop ACL: {} {state:?}", addr_str(&addr));
        match state {
            AclState::Open(handle) => {
                // Logged here, before HCI Disconnect: its Disconnection
                // Complete can be logged before the caller's thread goes on
                tracing::info!("dropping the ACL link");
                stack.disconnect(handle) == ERROR_CODE_SUCCESS
            }
            _ => false,
        }
    }

    pub fn set_config(&mut self, stack: &Stack, config: &SetConfiguration) -> u8 {
        let Some(&local) = self.endpoints.get(&config.tag) else {
            tracing::debug!("set configuration: no local endpoint for {}", config.label);
            return ERROR_CODE_COMMAND_DISALLOWED;
        };
        self.local_seid = local;
        self.remote_seid = config.remote_seid;
        self.stream_codec = Some(config.label);
        // A sink's delay report, if any, follows the configuration: it can
        // come before the stream is open (STREAM_ESTABLISHED)
        self.stats.set_sink_delay(None);
        self.esco.reconfigured();
        // Another stream setting (chosen by hand): the bit rate asked for
        // again, lowered only after the next voice link
        if self.esco.is_lowered() {
            tracing::info!("stream after the voice link: new configuration, the full bit rate again");
            self.stop_esco_watch(stack);
        }
        let cid = self.a2dp_cid;
        tracing::debug!(
            "set configuration: cid 0x{cid:04X}, local SEID {local}, remote SEID {}, {} type 0x{:02X} {:02X?}",
            config.remote_seid,
            config.label,
            config.codec_type,
            config.info
        );
        let status = send_config(stack, cid, local, config);
        tracing::debug!("set configuration: request status 0x{status:02X}");
        status
    }

    pub fn start_stream(&mut self, stack: &Stack) -> u8 {
        if self.a2dp_cid == 0 || self.local_seid == 0 {
            tracing::debug!("start: no stream (cid 0x{:04X}, local SEID {})", self.a2dp_cid, self.local_seid);
            return ERROR_CODE_COMMAND_DISALLOWED;
        }
        let status = stack.a2dp_start_stream(self.a2dp_cid, self.local_seid);
        tracing::debug!(
            "start: AVDTP start (cid 0x{:04X}, local SEID {}) status 0x{status:02X}",
            self.a2dp_cid,
            self.local_seid
        );
        status
    }

    pub fn pause_stream(&mut self, stack: &Stack) {
        // Our own suspend (stop, resync, codec switch): no sink-restart episode
        self.sink_suspended = false;
        self.suspend_restarts = 0;
        self.suspend_warned = false;
        stack.timer_stop(TIMER_SUSPEND_RESTART);
        self.request_suspend(stack);
        self.set_streaming(false);
        self.send_link_reads(stack);
    }

    /// Leave media state alone until the peer accepts the request.
    pub fn request_suspend(&mut self, stack: &Stack) -> bool {
        if self.a2dp_cid != 0 && self.local_seid != 0 {
            let status = stack.a2dp_pause_stream(self.a2dp_cid, self.local_seid);
            tracing::debug!(
                "suspend: AVDTP suspend (cid 0x{:04X}, local SEID {}) status 0x{status:02X}",
                self.a2dp_cid,
                self.local_seid
            );
            if status == ERROR_CODE_SUCCESS {
                self.shared.update(|s| s.profiles_closing |= CLOSING_SUSPEND);
                return true;
            }
        }
        false
    }

    /// Paging long after the page timeout: the controller lost the Create
    /// Connection, or BTstack never got to send it
    pub fn still_paging(&self, stack: &Stack) -> bool {
        self.remote_addr.is_some_and(|a| stack.acl_state(&a) == AclState::Paging)
    }

    /// Sends HCI Read BD_ADDR for a liveness probe. False if HCI cannot send
    /// a command now (one still waits for its answer).
    pub fn probe(&mut self, stack: &Stack) -> bool {
        if !stack.can_send_command_now() {
            tracing::trace!("probe: HCI busy");
            return false;
        }
        let status = stack.cmd_read_bd_addr();
        tracing::debug!("probe: Read BD_ADDR sent (0x{status:02X})");
        status == ERROR_CODE_SUCCESS
    }

    /// While a voice link is open, gives the headphones the volume as their
    /// HFP speaker gain (+VGS): the voice link plays at that gain, and the
    /// AVRCP volume does not reach it. `volume` None: the current one.
    pub fn sync_speaker_gain(&mut self, stack: &Stack, volume: Option<u8>) {
        let Some(acl) = self.voice.audio_acl() else { return };
        let c = &self.controls;
        let volume = volume.or_else(|| {
            [
                c.volume_request.load(Ordering::Acquire),
                c.volume.load(Ordering::Acquire),
                c.restore_volume.load(Ordering::Acquire),
            ]
            .into_iter()
            .find_map(|v| u8::try_from(v).ok())
        });
        let Some(volume) = volume else {
            tracing::debug!("HFP: volume unknown, the headphones keep their speaker gain");
            return;
        };
        let gain = crate::voice::speaker_gain(volume);
        let status = stack.hfp_ag_set_speaker_gain(acl, gain);
        tracing::debug!("HFP: speaker gain {gain} for volume {volume} (0x{status:02x})");
    }

    /// While a voice link is open, gives the headphones their microphone's
    /// HFP gain (+VGM): the one [`crate::BtHost::set_mic_gain`] stored
    pub fn sync_microphone_gain(&mut self, stack: &Stack) {
        let Some(acl) = self.voice.audio_acl() else { return };
        let gain = self.controls.mic_gain.load(Ordering::Acquire).min(15) as u8;
        let status = stack.hfp_ag_set_microphone_gain(acl, gain);
        tracing::debug!("HFP: microphone gain {gain} (0x{status:02x})");
    }

    /// AT+VGS: the headphones changed their speaker gain on the voice link
    /// (their buttons): it becomes the volume, so Windows follows and A2DP
    /// comes back at the same level
    fn on_speaker_gain(&mut self, stack: &Stack, gain: u8) {
        if self.voice.audio_acl().is_none() {
            tracing::debug!("HFP: headphones' speaker gain {gain} (no voice link, AVRCP keeps the volume)");
            return;
        }
        let current = self.controls.volume.load(Ordering::Acquire);
        if u8::try_from(current).is_ok_and(|v| crate::voice::speaker_gain(v) == gain) {
            return;
        }
        let volume = crate::voice::gain_volume(gain);
        tracing::info!("HFP: headphones' speaker gain {gain} = volume {volume}");
        self.controls.volume.store(i32::from(volume), Ordering::Release);
        let _ = self.events.send(HostEvent::Volume(volume));
        if self.avrcp_cid != 0 {
            self.controls.volume_request.store(i32::from(volume), Ordering::Release);
            self.send_pending_volume(stack);
        }
    }

    /// Sends the queued volume request, if AVRCP is free
    pub fn send_pending_volume(&mut self, stack: &Stack) {
        if self.avrcp_cid == 0 {
            return;
        }
        if self.volume_in_flight.is_some_and(|t| t.elapsed() < VOLUME_RESPONSE_TIMEOUT) {
            tracing::debug!("volume: a request is in flight, queued");
            return;
        }
        if let Some(t) = self.volume_in_flight {
            tracing::debug!("volume: no response for {} ms, sending the next", t.elapsed().as_millis());
        }
        let v = self.controls.volume_request.swap(-1, Ordering::AcqRel);
        if v < 0 {
            return;
        }
        let status = stack.avrcp_set_absolute_volume(self.avrcp_cid, v as u8);
        if status != ERROR_CODE_SUCCESS {
            tracing::debug!("volume: set absolute volume {v} busy (0x{status:02X}), kept queued");
            // Busy with another AVRCP command: keep it unless a newer one came
            let _ = self.controls.volume_request.compare_exchange(-1, v, Ordering::AcqRel, Ordering::Acquire);
            return;
        }
        tracing::debug!("volume: set absolute volume {v} sent (avrcp cid 0x{:04X})", self.avrcp_cid);
        self.volume_in_flight = Some(Instant::now());
        self.controls.volume.store(v, Ordering::Release);
    }

    // ======================================================================
    // Media
    // ======================================================================

    /// The stream started or stopped. Packets left from before a suspend or
    /// a lost link are stale: dropped before the encode thread may queue
    /// again (v1 flushed after a reconnect).
    fn set_streaming(&mut self, on: bool) {
        if on != self.streaming {
            self.stall.reset();
            if self.lost.counting() {
                self.lost.put_off();
                self.bad.rest_over();
            }
            let completed = self.media_completed();
            if on {
                self.esco.stream_started(Instant::now(), completed);
            } else {
                self.esco.stream_stopped(Instant::now(), completed);
                // Sniff allowed again; goes out with the next link command
                // (send_link_reads)
                self.link.stream_stopped(self.media_acl);
            }
        }
        if on && !self.streaming {
            let stale = self.media.slots();
            if stale > 0 {
                if let Ok(chunk) = self.media.read_chunk(stale) {
                    chunk.commit_all();
                }
                tracing::info!("dropped {stale} media packet(s) queued before the stream started");
            }
            self.stats.queue_depth.store(0, Ordering::Relaxed);
            self.stats.queue_wait_ms.store(0, Ordering::Relaxed);
        }
        if on != self.streaming {
            tracing::debug!(
                "media: streaming {on} (codec {:?}, cid 0x{:04X}, local SEID {})",
                self.stream_codec,
                self.a2dp_cid,
                self.local_seid
            );
        }
        self.streaming = on;
        self.media_streaming.store(on, Ordering::Release);
        // Gaps are measured within one started stream
        self.can_send_asked = None;
        self.media_started = on.then(Instant::now);
        self.last_media_sent = None;
        self.last_completed = None;
    }

    /// Packets the controller completed on the stream's link so far
    fn media_completed(&self) -> u64 {
        self.media_acl.and_then(|h| self.completed_by_handle.get(&h).copied()).unwrap_or(0)
    }

    /// A second of [`EscoWatch`]: the bit rate lowered when the stream came
    /// out of a voice link slow
    fn esco_tick(&mut self, stack: &Stack) {
        let Some(acl) = self.esco.watching() else { return };
        let keep = bt_api::media_tuning::keep_bitrate_on_slow_link();
        if keep && self.esco.is_lowered() {
            tracing::info!("stream after the voice link: the full bit rate again (developer mode keeps it)");
            self.stop_esco_watch(stack);
            return;
        }
        let completed = (self.streaming && self.media_acl == Some(acl)).then(|| self.media_completed());
        match self.esco.tick(Instant::now(), completed) {
            Verdict::Wait => {}
            Verdict::Good { rate } => {
                tracing::info!("stream after the voice link: {rate} packets/s, as before");
            }
            Verdict::Lower { rate, before } => {
                if keep {
                    tracing::warn!(
                        "stream after the voice link: {rate} packets/s of {before} before; the full bit rate kept (developer mode)"
                    );
                    self.esco.stop();
                } else {
                    tracing::warn!(
                        "stream after the voice link: {rate} packets/s of {before} before; lowering the bit rate until \
                         the next voice link or another stream setting"
                    );
                    self.stats.slow_link.store(true, Ordering::Release);
                }
            }
        }
        if self.esco.watching().is_some() {
            stack.timer_start(TIMER_ESCO_WATCH, crate::esco_watch::TICK.as_millis() as u32);
        }
    }

    /// A second of the SCO watchdog while a voice link is up: the USB
    /// SCO thread can stop without a send failing (its reads cannot be
    /// submitted, the adapter went away), after which no SCO token
    /// arrives to notice the transport broke. This timer needs no
    /// token: it gives the link up through the same event a failing
    /// send gives, and re-arms itself only while the link is up.
    fn sco_watch_tick(&mut self, stack: &Stack) {
        if let Some(e) = self.voice.transport_broken(stack) {
            let _ = self.events.send(e);
            return;
        }
        if self.voice.link_up() {
            stack.timer_start(TIMER_SCO_WATCH, SCO_WATCH_MS);
        }
    }

    /// A second of [`crate::stall_watch::StallWatch`] while streaming: a link
    /// that takes no packets any more is dropped, and the session connects
    /// again (its disconnection is a lost connection)
    fn stall_tick(&mut self, stack: &Stack) {
        let Some(acl) = self.media_acl.filter(|_| self.streaming) else { return };
        self.recount_if_in_doubt(stack, Instant::now());
        let waiting = stack.acl_packets_in_controller(acl).unwrap_or(0);
        if let Some(took) = self.stall.tick(Instant::now(), self.media_completed(), waiting) {
            tracing::warn!(
                "stream: no packet completed for {} s with {waiting} waiting in the controller; dropping the link to connect again",
                took.as_secs()
            );
            // Not a slow link: no lowered bit rate, no voice link to put it right
            self.stop_esco_watch(stack);
            if self.drop_acl(stack) {
                return;
            }
            tracing::warn!("stream: the stalled link could not be dropped");
        }
        stack.timer_start(TIMER_STALL_WATCH, crate::stall_watch::TICK.as_millis() as u32);
    }

    /// Schedules putting the stream back up after something on the
    /// earbuds' side took the audio path away without (or before) an A2DP
    /// suspend reached us — a voice-assistant prompt (long press) opening
    /// SCO through HFP, refused or not. Still streaming: a soft reset
    /// (SUSPEND, then START after `delay_ms`) wakes firmware that left its
    /// DSP silent with nothing on the signaling channel. Already suspended:
    /// (re)arms the START retries. No-op without a stream to save.
    fn schedule_soft_recovery(&mut self, stack: &Stack, delay_ms: u32) {
        if self.a2dp_cid == 0 || self.local_seid == 0 {
            return;
        }
        if self.streaming {
            tracing::info!("stream: soft reset after voice-assistant interference (suspend, then start)");
            self.pause_stream(stack);
        }
        if self.suspend_restarts == 0 {
            self.suspend_restarts = SUSPEND_RESTART_TRIES;
        }
        self.sink_suspended = true;
        self.suspend_warned = false;
        if !stack.timer_start(TIMER_SUSPEND_RESTART, delay_ms) {
            tracing::warn!("stream: the suspend-restart timer could not be started; the stream stays suspended");
        }
    }

    /// One restart attempt for a stream the sink suspended itself (see
    /// [`TIMER_SUSPEND_RESTART`]): START is the source's to send, and the
    /// sink (a mode switch still running, or a call in progress) may refuse
    /// the first ones. A successful send clears the episode when the
    /// streaming event lands; remaining tries cover it never arriving.
    fn suspend_restart_tick(&mut self, stack: &Stack) {
        if self.streaming || !self.sink_suspended {
            self.suspend_restarts = 0;
            return;
        }
        if self.a2dp_cid == 0 || self.local_seid == 0 {
            self.sink_suspended = false;
            self.suspend_restarts = 0;
            self.suspend_warned = false;
            return;
        }
        if self.voice.wants_audio() {
            // Our own voice link has the earbuds' audio path: a START now
            // would collide with the call (the core sends one when the call
            // ends). Keep the episode and look again slowly meanwhile.
            tracing::debug!("stream: restart waits while the voice link is up");
            stack.timer_start(TIMER_SUSPEND_RESTART, SUSPEND_RESTART_SLOW_MS);
            return;
        }
        if self.suspend_restarts > 0 {
            self.suspend_restarts -= 1;
        }
        let status = self.start_stream(stack);
        if status == ERROR_CODE_SUCCESS {
            tracing::info!("stream: restart sent after the sink suspended it ({} tries left)", self.suspend_restarts);
            // STREAMING_STARTED clears the episode. The remaining tries
            // cover it never arriving; with none left, keep checking slowly
            // instead of leaving the stream dead (a voice session on the
            // other multipoint device can refuse START for a long while)
            let step = if self.suspend_restarts > 0 { SUSPEND_RESTART_STEP_MS } else { SUSPEND_RESTART_SLOW_MS };
            stack.timer_start(TIMER_SUSPEND_RESTART, step);
            return;
        }
        tracing::debug!(
            "stream: restart after sink suspend refused (0x{status:02X}, {} tries left)",
            self.suspend_restarts
        );
        if self.suspend_restarts > 0 {
            stack.timer_start(TIMER_SUSPEND_RESTART, SUSPEND_RESTART_STEP_MS);
        } else {
            if !self.suspend_warned {
                self.suspend_warned = true;
                tracing::warn!(
                    "stream: the sink keeps refusing the restart (a voice session elsewhere?); \
                     retrying slowly until it takes it or the stream stops"
                );
            }
            stack.timer_start(TIMER_SUSPEND_RESTART, SUSPEND_RESTART_SLOW_MS);
        }
    }

    /// The watch ends: the full bit rate again
    fn stop_esco_watch(&mut self, stack: &Stack) {
        self.esco.stop();
        stack.timer_stop(TIMER_ESCO_WATCH);
        self.stats.slow_link.store(false, Ordering::Release);
    }

    fn drop_stale_media(&mut self, stack: &Stack, now: Instant) {
        if !self.streaming {
            return;
        }
        let spared = self.bad.spared_wait(self.media_held(stack));
        let dropped = crate::media::drop_stale_later(&mut self.media, &self.stats, now, spared);
        if dropped > 0 {
            let n = self.stats.queue_drops.load(Ordering::Relaxed);
            if n <= 10 || n.is_power_of_two() {
                tracing::debug!(
                    "media: dropped {dropped} old packet(s), {} queued, {n} queue drop(s) so far",
                    self.media.slots()
                );
            }
        }
    }

    /// Developer mode's limit on the media link's ACL packets in the
    /// controller is reached: the next packet waits for a completed one
    fn controller_full(&self, stack: &Stack) -> bool {
        let max = u32::from(bt_api::media_tuning::controller_media_max());
        max != 0 && self.media_acl.and_then(|h| stack.acl_packets_in_controller(h)).is_some_and(|n| n >= max)
    }

    fn kick_media(&mut self, stack: &Stack) {
        if self.bad.rests() {
            // The next packet queued asks again
            return;
        }
        if self.streaming && !self.can_send_requested && self.a2dp_cid != 0 && !self.media.is_empty() {
            if self.controller_full(stack) {
                // Number Of Completed Packets asks again
                return;
            }
            self.can_send_requested = true;
            self.can_send_asked = Some(Instant::now());
            tracing::trace!("media: request can send now (queued {})", self.media.slots());
            stack.a2dp_request_can_send_now(self.a2dp_cid, self.local_seid);
        }
    }

    fn can_send_now(&mut self, stack: &Stack) {
        self.can_send_requested = false;
        let now = Instant::now();
        if let Some(asked) = self.can_send_asked.take() {
            self.stats.timing.can_send_wait_us.record_duration(now - asked);
        }
        self.drop_stale_media(stack, now);
        if let Ok(packet) = self.media.pop() {
            let depth = self.media.slots() as u32;
            self.stats.queue_depth.store(depth, Ordering::Relaxed);
            // Remote L2CAP MTU minus the RTP header; aptX / aptX LL go
            // without one
            let max = stack
                .a2dp_max_media_payload_size(self.a2dp_cid, self.local_seid)
                .map(|m| if packet.rtp { m as usize } else { m as usize + RTP_HEADER_SIZE });
            let payload = packet.payload();
            if bt_api::media_tuning::packet_dump() && packet.rtp {
                static DUMPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if DUMPED.fetch_add(1, Ordering::Relaxed) < 6 {
                    let head: Vec<String> = payload.iter().take(24).map(|b| format!("{b:02X}")).collect();
                    tracing::info!(
                        "media packet: {} bytes, ts {}: {}",
                        payload.len(),
                        packet.timestamp,
                        head.join(" ")
                    );
                }
            }
            if max.is_some_and(|m| payload.len() <= m) {
                let status = if packet.rtp {
                    stack.a2dp_send_media_payload_rtp(
                        self.a2dp_cid,
                        self.local_seid,
                        u8::from(packet.marker),
                        packet.timestamp,
                        payload,
                    )
                } else {
                    stack.a2dp_send_media_packet(self.a2dp_cid, self.local_seid, payload)
                };
                if status == ERROR_CODE_SUCCESS {
                    if let Some(last) = self.last_media_sent.replace(now) {
                        self.stats.timing.send_gap_us.record_duration(now - last);
                    } else if let Some(started) = self.media_started {
                        tracing::info!(
                            "media: first packet handed to the stack {} ms after START",
                            (now - started).as_millis()
                        );
                    }
                    self.stats.packets_sent.fetch_add(1, Ordering::Relaxed);
                    let bytes = payload.len() + if packet.rtp { RTP_HEADER_SIZE } else { 0 };
                    self.stats.bytes_sent.fetch_add(bytes as u64, Ordering::Relaxed);
                    // The L2CAP packet in ACL packets of the controller's size
                    let acl_len = usize::from(stack.max_acl_data_packet_length()).max(1);
                    let acl = (bytes + L2CAP_HEADER_SIZE).div_ceil(acl_len);
                    self.stats.acl_packets_sent.fetch_add(acl as u64, Ordering::Relaxed);
                    self.sample_controller_backlog(stack);
                    self.bad.handed(stack);
                    tracing::trace!(
                        "media: sent {} bytes, ts {}, marker {}, rtp {}, queued {depth}",
                        payload.len(),
                        packet.timestamp,
                        packet.marker,
                        packet.rtp
                    );
                } else {
                    let n = self.stats.send_errors.fetch_add(1, Ordering::Relaxed) + 1;
                    if n <= 10 || n.is_power_of_two() {
                        tracing::debug!(
                            "media: send failed 0x{status:02X} ({} bytes, ts {}), {n} send error(s) so far",
                            payload.len(),
                            packet.timestamp
                        );
                    }
                }
            } else {
                let n = self.stats.send_errors.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= 10 || n.is_power_of_two() {
                    tracing::debug!(
                        "media: packet of {} bytes over the max payload {max:?}, dropped, {n} send error(s) so far",
                        payload.len()
                    );
                }
            }
        } else {
            tracing::trace!("media: can send now, queue empty");
        }
        // Chain the next one; when empty, the next queued packet wakes us
        self.kick_media(stack);
    }

    // ======================================================================
    // HCI events
    // ======================================================================

    fn handle_hci(&mut self, stack: &Stack, p: &[u8]) {
        let Some(ev) = event_type(p) else { return };
        // Events from the controller (not BTstack's own 0x60..0xFE)
        if ev < 0x60 || ev == HCI_EVENT_VENDOR_SPECIFIC {
            self.shared.count_controller_event();
        }
        if ev == HCI_EVENT_NUMBER_OF_COMPLETED_PACKETS && self.streaming {
            let now = Instant::now();
            if let Some(last) = self.last_completed.replace(now) {
                self.stats.timing.completed_gap_us.record_duration(now - last);
            }
            self.stats.timing.completed_events.fetch_add(1, Ordering::Relaxed);
            // BTstack counted the completed packets before passing it on
            self.sample_controller_backlog(stack);
            for (handle, n) in btstack_sys::events::completed_packets(p) {
                if self.lost.own(handle, n) {
                    continue;
                }
                if self.media_acl == Some(handle) {
                    self.lost.completed(now);
                }
                self.count_tries(stack, now, handle, n.into());
            }
            self.recount_if_in_doubt(stack, now);
            self.map_waits_for_the_controller(stack);
            // A packet held back by developer mode's limit may go now
            self.drop_stale_media(stack, now);
            self.kick_media(stack);
        }
        if self.link.on_hci(ev, p, self.streaming) {
            self.publish_link();
        }
        if ev == HCI_EVENT_NUMBER_OF_COMPLETED_PACKETS {
            tracing::trace!("HCI completed packets: {:02X?}", p.get(2..));
            for (handle, n) in btstack_sys::events::completed_packets(p) {
                *self.completed_by_handle.entry(handle).or_default() += u64::from(n);
            }
        }
        // The controller's SCO buffer length, which BTstack's H2 path
        // asserts on (crate::voice)
        if let Some(b) = btstack_sys::events::read_buffer_size(p) {
            self.voice.on_buffer_size(&b);
        }
        match ev {
            BTSTACK_EVENT_STATE => match u8_at(p, 2) {
                Some(state @ (1 | 3..)) => tracing::debug!("HCI state {state} ({:?})", stack.hci_state()),
                Some(2) => self.on_working(stack),
                Some(0) => {
                    tracing::info!("HCI state OFF");
                    stack.timer_stop(TIMER_AFH);
                    stack.timer_stop(TIMER_PLAYBACK);
                    stack.timer_stop(TIMER_RTK_VERIFY);
                    stack.timer_stop(TIMER_LINK_COMMAND);
                    stack.timer_stop(TIMER_SCO_WATCH);
                    self.stats.with_radio(|r| *r = Default::default());
                    self.link.reset();
                    self.media_acl = None;
                    self.stop_esco_watch(stack);
                    self.publish_link();
                    self.shared.update(|s| {
                        s.hci_ready = false;
                        s.hci_off = true;
                    });
                }
                _ => {}
            },
            // The transport finished writing a packet. Over USB a Command
            // Complete can arrive before the write of its command finished,
            // and BTstack takes no command until then: a link reading queued
            // at that moment (the piconet clock a source-timed stream waits
            // for, issue #671) goes out now.
            HCI_EVENT_TRANSPORT_PACKET_SENT => self.send_link_reads(stack),
            HCI_EVENT_COMMAND_STATUS => {
                if let (Some(status), Some(opcode)) = (u8_at(p, 2), le16(p, 4))
                    && self.debug_command_sent == Some(opcode)
                {
                    self.debug_command_sent = None;
                    tracing::info!(
                        "debug command 0x{opcode:04X}: Command Status 0x{status:02X} ({})",
                        hci_error_string(status)
                    );
                }
                if let (Some(status), Some(opcode)) = (u8_at(p, 2), le16(p, 4))
                    && status != ERROR_CODE_SUCCESS
                {
                    tracing::debug!("HCI command 0x{opcode:04X} status 0x{status:02X} ({})", hci_error_string(status));
                    // An inquiry the controller refused: BTstack goes idle
                    // without an Inquiry Complete, the scan would wait for it
                    if opcode == HCI_OPCODE_INQUIRY {
                        self.shared.update(|s| s.inquiry_done = true);
                    }
                }
                self.send_link_reads(stack);
            }
            HCI_EVENT_COMMAND_COMPLETE => {
                let opcode = le16(p, 3).unwrap_or(0);
                if self.debug_command_sent == Some(opcode) {
                    self.debug_command_sent = None;
                    let status = u8_at(p, 5).unwrap_or(0xFF);
                    let local = self.shared.lock().local_address.clone();
                    tracing::info!(
                        "debug command 0x{opcode:04X}: Command Complete 0x{status:02X} ({}), return {}",
                        hci_error_string(status),
                        return_bytes(p.get(6..).unwrap_or_default(), local.as_deref())
                    );
                }
                tracing::trace!("HCI command complete 0x{opcode:04X} status {:?}", u8_at(p, 5));
                if let Some(status) = u8_at(p, 5)
                    && status != ERROR_CODE_SUCCESS
                {
                    tracing::debug!(
                        "HCI command 0x{opcode:04X} complete with 0x{status:02X} ({})",
                        hci_error_string(status)
                    );
                }
                if opcode == HCI_OPCODE_READ_LOCAL_VERSION_INFORMATION && p.len() >= 14 {
                    self.on_local_version(stack, p);
                }
                if opcode == HCI_OPCODE_READ_BD_ADDR {
                    // Status, then the address little-endian
                    if p.len() >= 12 && p[5] == 0 {
                        let a: Vec<String> = p[6..12].iter().rev().map(|b| format!("{b:02X}")).collect();
                        let addr = a.join(":");
                        tracing::debug!("controller address {addr}");
                        self.shared.update(|s| s.local_address = Some(addr));
                        let mut local = [0u8; 6];
                        for (o, b) in local.iter_mut().zip(p[6..12].iter().rev()) {
                            *o = *b;
                        }
                        self.use_adapter_link_keys(stack, local);
                        self.use_adapter_bonds(stack, local);
                    }
                    self.shared.update(|s| {
                        if s.probe_pending {
                            s.probe_pending = false;
                            s.probe_answered = true;
                        }
                    });
                }
                self.on_radio_command_complete(stack, opcode, p);
                self.send_link_reads(stack);
            }
            HCI_EVENT_USER_CONFIRMATION_REQUEST => {
                // Just Works
                if let Some(addr) = addr_at(p, 2) {
                    tracing::info!("accepting pairing with {}", addr_str(&addr));
                    stack.ssp_confirmation_response(&addr);
                }
            }
            HCI_EVENT_PIN_CODE_REQUEST => {
                let Some(addr) = addr_at(p, 2) else { return };
                // A keyboard being added (legacy pairing): a PIN of
                // KikuLink's, shown to the user, who types it on the
                // keyboard. Neither address nor PIN in the log.
                let pin = crate::hid::Passkey::random();
                if self.setup.hid_engine.borrow_mut().passkey_shown(&[addr], pin) {
                    tracing::info!("hid: legacy pairing of the new device, answering with the number shown");
                    stack.pin_code_response(&addr, &pin.digits());
                    return;
                }
                // Legacy pairing: the default PIN
                tracing::info!("PIN code requested by {} (legacy pairing), answering 0000", addr_str(&addr));
                stack.pin_code_response(&addr, "0000");
            }
            HCI_EVENT_USER_PASSKEY_NOTIFICATION => {
                // The device types the number (only the device being added
                // as a keyboard is answered as a display, see shim.c)
                let (Some(addr), Some(value)) = (addr_at(p, 2), p.get(8..12)) else { return };
                let mut v = [0u8; 4];
                v.copy_from_slice(value);
                let passkey = crate::hid::Passkey::new(u32::from_le_bytes(v));
                if !self.setup.hid_engine.borrow_mut().passkey_shown(&[addr], passkey) {
                    tracing::warn!("pairing: a device asks for a number to be typed on it, which is not shown");
                }
            }
            // Security steps, logged so that an authentication failure
            // shows which side refused (BTstack answers these itself)
            HCI_EVENT_LINK_KEY_REQUEST => {
                if let Some(addr) = addr_at(p, 2) {
                    tracing::info!("link key requested for {}", addr_str(&addr));
                }
            }
            HCI_EVENT_LINK_KEY_NOTIFICATION => {
                // The key itself (bytes 8..24) is never logged
                if let (Some(addr), Some(kind)) = (addr_at(p, 2), u8_at(p, 24)) {
                    tracing::info!("new link key from pairing with {} (type {kind})", addr_str(&addr));
                    // A keyboard being added paired (legacy pairing ends here)
                    self.setup.hid_engine.borrow_mut().pairing_end(stack, Some(&addr), None);
                }
            }
            HCI_EVENT_IO_CAPABILITY_RESPONSE => {
                if let (Some(addr), Some(io), Some(oob), Some(auth)) =
                    (addr_at(p, 2), u8_at(p, 8), u8_at(p, 9), u8_at(p, 10))
                {
                    tracing::info!(
                        "pairing: {} answers IO capability {io}, OOB {oob}, authentication requirements 0x{auth:02X}",
                        addr_str(&addr)
                    );
                }
            }
            HCI_EVENT_SIMPLE_PAIRING_COMPLETE => {
                if let (Some(status), Some(addr)) = (u8_at(p, 2), addr_at(p, 3)) {
                    if status == 0 {
                        tracing::info!("pairing with {} complete", addr_str(&addr));
                    } else {
                        tracing::warn!(
                            "pairing with {} failed: 0x{status:02X} ({})",
                            addr_str(&addr),
                            hci_error_string(status)
                        );
                    }
                    // A keyboard being added: its number goes away, and
                    // pairing is as usual again
                    self.setup.hid_engine.borrow_mut().pairing_end(stack, Some(&addr), None);
                }
            }
            HCI_EVENT_AUTHENTICATION_COMPLETE => {
                if let (Some(status), Some(handle)) = (u8_at(p, 2), le16(p, 3)) {
                    let handle = handle & 0x0FFF;
                    // What connect_retrying decides on: a key the device
                    // refused vs. a collision with its own authentication
                    self.shared.update(|s| {
                        if s.target_acl_handle == Some(handle) {
                            s.target_auth_status = Some(status);
                        }
                    });
                    if status == 0 {
                        tracing::info!("authentication complete (handle 0x{handle:04x})");
                    } else {
                        tracing::warn!(
                            "authentication failed (handle 0x{handle:04x}): 0x{status:02X} ({})",
                            hci_error_string(status)
                        );
                    }
                }
            }
            // LE links log theirs in le::core
            HCI_EVENT_ENCRYPTION_CHANGE => {
                if let (Some(status), Some(handle), Some(on)) = (u8_at(p, 2), le16(p, 3), u8_at(p, 5)) {
                    let handle = handle & 0x0FFF;
                    if self.shared.lock().target_acl_handle == Some(handle) {
                        if status == 0 {
                            if on != 0 {
                                self.shared.update(|s| s.target_encrypted = true);
                            }
                            tracing::info!("encryption {} (handle 0x{handle:04x})", if on != 0 { "on" } else { "off" });
                        } else {
                            tracing::warn!(
                                "encryption failed (handle 0x{handle:04x}): 0x{status:02X} ({})",
                                hci_error_string(status)
                            );
                            // Issue #671: the device encrypted the link it
                            // opened at the same moment. BTstack fails the
                            // channel waiting for security, and the key is
                            // fine: connect_retrying waits for the device's
                            // encryption instead of pairing again.
                            if crate::encryption_collision(status) {
                                self.shared.update(|s| s.target_encryption_collision = Some(status));
                            }
                        }
                    }
                }
            }
            HCI_EVENT_CONNECTION_REQUEST => {
                let Some(addr) = addr_at(p, 2) else { return };
                tracing::debug!("HCI connection request from {}", addr_str(&addr));
                if u8_at(p, 11) != Some(1) {
                    // A voice link on a link that is up already
                    return;
                }
                // Before Connection Complete, where the flush timeout is set
                self.update_media_flush(stack);
                // A synchronous link (SCO/eSCO) the headphones ask for
                // themselves — a voice-assistant prompt — while the headset
                // microphone is off: BTstack has not accepted it yet (it
                // auto-accepts ACL only), so refuse it with the synchronous
                // opcode 0x042A (reason 0x0D is the only family the spec
                // allows there) and put A2DP back up afterwards. With voice
                // on, an incoming SCO can be a call answered on the earbuds:
                // the HFP layer decides about that one, not this.
                if sync_request_refused(u8_at(p, 8), self.setup.voice) {
                    // Only onto a free HCI command slot: cmd_raw into a busy
                    // one is refused by BTstack anyway, and an unaccepted SCO
                    // request simply never connects (the recovery below still
                    // puts A2DP back up either way)
                    let mut cmd = vec![0x2A, 0x04, 7];
                    cmd.extend(addr.iter().rev());
                    cmd.push(0x0D);
                    let status = if stack.can_send_command_now() {
                        stack.cmd_raw(&cmd)
                    } else {
                        tracing::debug!(
                            "HCI: command slot busy, SCO/eSCO request from {} left unaccepted",
                            addr_str(&addr)
                        );
                        0xFF
                    };
                    tracing::warn!(
                        "HCI: refused incoming SCO/eSCO request from {} (status 0x{status:02X})",
                        addr_str(&addr)
                    );
                    self.schedule_soft_recovery(stack, 400);
                } else {
                    // BTstack accepts ACL; the link that comes up is the device's own
                    tracing::debug!("HCI connection request from {}", addr_str(&addr));
                    self.shared.update(|s| {
                        if !s.acl_requests.contains(&addr) {
                            s.acl_requests.push(addr);
                        }
                    });
                }
            }
            HCI_EVENT_META_GAP => {
                // An LE link of ours: its remote controller is read (LeCore
                // keeps the company, issue #799)
                if let Some(c) = btstack_sys::events::le_connection_complete(p)
                    && c.status == ERROR_CODE_SUCCESS
                    && c.role == 0
                {
                    self.link.le_connected(c.handle & 0x0FFF, c.peer_addr);
                    self.send_link_reads(stack);
                }
            }
            HCI_EVENT_CONNECTION_COMPLETE => {
                let (Some(status), Some(handle), Some(addr)) = (u8_at(p, 2), le16(p, 3), addr_at(p, 5)) else {
                    return;
                };
                tracing::debug!(
                    "HCI connection complete: {} status 0x{status:02X}, handle 0x{:04X}, link type {:?}, encryption {:?}, target {}",
                    addr_str(&addr),
                    handle & 0x0FFF,
                    u8_at(p, 11),
                    u8_at(p, 12),
                    self.remote_addr == Some(addr)
                );
                if status != 0 {
                    self.shared.update(|s| s.acl_requests.retain(|&a| a != addr));
                    tracing::warn!(
                        "HCI connection to {} failed: 0x{status:02X} ({})",
                        addr_str(&addr),
                        hci_error_string(status)
                    );
                } else {
                    let by_device = self.shared.lock().acl_requests.contains(&addr);
                    let acl = handle & 0x0FFF;
                    tracing::info!(
                        "HCI ACL connection established to {} (opened by {})",
                        addr_str(&addr),
                        if by_device { "the device" } else { "this PC" }
                    );
                    self.link.connected(stack, acl, addr, by_device);
                    if self.hid.allowed(&addr) {
                        self.link.hid_connected(acl);
                        self.send_link_reads(stack);
                    }
                    let target = self.remote_addr == Some(addr);
                    let acl = u8_at(p, 11) == Some(1);
                    let notify_idle = self.shared.update(|s| {
                        s.acl_up_from = Some(addr);
                        s.acl_requests.retain(|&a| a != addr);
                        s.acl_links.retain(|&(_, a, _)| a != addr);
                        s.acl_links.push((handle & 0x0FFF, addr, by_device));
                        s.last_link_up = Some((addr, Instant::now()));
                        if target {
                            s.target_acl_down_reason = 0;
                            s.target_acl_handle = Some(handle & 0x0FFF);
                            s.target_encrypted = false;
                            s.target_encryption_collision = None;
                        }
                        by_device && acl && !s.connected && !s.streaming
                    });
                    if notify_idle {
                        let _ = self.events.send(HostEvent::DeviceConnected(addr));
                    }
                }
            }
            GAP_EVENT_INQUIRY_RESULT => {
                let (Some(addr), Some(psrm), Some(cod), Some(clock), Some(rssi)) =
                    (addr_at(p, 2), u8_at(p, 8), le24(p, 9), le16(p, 12), u8_at(p, 15))
                else {
                    return;
                };
                let name = if u8_at(p, 25) == Some(1) {
                    let len = u8_at(p, 26).unwrap_or(0) as usize;
                    p.get(27..27 + len).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default()
                } else {
                    String::new()
                };
                let line =
                    format!("inquiry result: {} CoD=0x{cod:06X} RSSI={} name=“{name}”", addr_str(&addr), rssi as i8);
                let d = DiscoveredDevice { addr, name, class_of_device: cod, rssi: rssi as i8 };
                // A device answers again and again (inquiry with RSSI / EIR):
                // the repeats at trace
                if self.shared.update(|s| !s.inquiry_done && s.add_found(d, psrm, clock)) {
                    tracing::info!("{line}");
                } else {
                    tracing::trace!("{line}");
                }
            }
            HCI_EVENT_REMOTE_NAME_REQUEST_COMPLETE => {
                let (Some(status), Some(addr)) = (u8_at(p, 2), addr_at(p, 3)) else { return };
                // Up to 248 bytes, NUL-terminated when shorter
                let raw = p.get(9..).unwrap_or_default();
                let raw = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
                let name = String::from_utf8_lossy(raw).trim().to_string();
                tracing::info!(
                    "remote name of {}: status 0x{status:02X} name={}",
                    addr_str(&addr),
                    format_args!("“{name}”")
                );
                self.shared.update(|s| {
                    if status == 0 && !name.is_empty() {
                        s.set_found_name(&addr, &name);
                        s.remote_name = Some((addr, name));
                    }
                    s.name_done = true;
                });
            }
            GAP_EVENT_INQUIRY_COMPLETE => {
                tracing::debug!("inquiry complete (status {:?})", u8_at(p, 2));
                self.shared.update(|s| s.inquiry_done = true);
            }
            // What the voice link runs with on the air (#86: to tell a
            // link that sounds bad from one that does not)
            HCI_EVENT_SYNCHRONOUS_CONNECTION_COMPLETE => {
                let (Some(status), Some(link_type), Some(interval), Some(window), Some(air)) =
                    (u8_at(p, 2), u8_at(p, 11), u8_at(p, 12), u8_at(p, 13), u8_at(p, 18))
                else {
                    return;
                };
                if status == 0 {
                    tracing::info!(
                        "SCO link: {}, interval {interval} slots, retransmission window {window} slots, rx {} / tx {} bytes, air mode {air}",
                        if link_type == 2 { "eSCO" } else { "SCO" },
                        le16(p, 14).unwrap_or(0),
                        le16(p, 16).unwrap_or(0)
                    );
                    if let Some(addr) = addr_at(p, 5) {
                        self.link.voice_link_started(addr);
                        self.send_link_reads(stack);
                    }
                }
            }
            HCI_EVENT_DISCONNECTION_COMPLETE => {
                let (Some(handle), Some(reason)) = (le16(p, 3), u8_at(p, 5)) else { return };
                let handle = handle & 0x0FFF;
                tracing::info!(
                    "HCI disconnection (handle 0x{handle:04x}, reason 0x{reason:02x}: {}), {} packet(s) completed by the controller",
                    hci_error_string(reason),
                    self.completed_by_handle.remove(&handle).unwrap_or(0)
                );
                // The audio connection's SCO link: released even if HFP
                // never says so
                if u8_at(p, 2) == Some(0) {
                    // Its ACL link gets its packet types set again, and the
                    // stream's rate is watched: the controller can stay
                    // slow after eSCO (#86)
                    if let Some(acl) = self.voice.acl_of_sco(handle) {
                        self.link.voice_link_ended(acl, self.media_acl == Some(acl));
                        self.send_link_reads(stack);
                        if self.media_acl == Some(acl) {
                            // The full bit rate again: the voice link may
                            // have put the link right
                            self.stats.slow_link.store(false, Ordering::Release);
                            if self.esco.voice_link_ended(Instant::now(), acl) {
                                stack.timer_start(TIMER_ESCO_WATCH, crate::esco_watch::TICK.as_millis() as u32);
                            }
                        }
                    }
                    if self.esco.watching() == Some(handle) {
                        self.stop_esco_watch(stack);
                    }
                    if let Some(e) = self.voice.on_disconnected(handle) {
                        let _ = self.events.send(e);
                    }
                }
                let lost = self.shared.update(|s| {
                    s.acl_down = true;
                    // An ACL link (not a voice link) went down: nothing on
                    // it can confirm a close any more
                    if s.acl_links.iter().any(|&(h, _, _)| h == handle) {
                        s.profiles_closing = 0;
                    }
                    s.acl_links.retain(|&(h, _, _)| h != handle);
                    if s.target_acl_handle == Some(handle) {
                        s.target_acl_down_reason = reason;
                        s.target_acl_handle = None;
                    }
                    // Other links (e.g. a device used before that drops its
                    // idle link a moment later) must not end this stream
                    if let Some(a2dp) = s.a2dp_con_handle
                        && a2dp != handle
                    {
                        tracing::info!("not the A2DP link (handle 0x{a2dp:04x}), stream unaffected");
                        return false;
                    }
                    // Also when A2DP was released just before (headphones
                    // switched off release it first, then the link)
                    if s.a2dp_con_handle.take().is_some() || s.connected || s.streaming {
                        s.link_lost_reason = reason;
                    }
                    if s.connected || s.streaming {
                        s.connected = false;
                        s.streaming = false;
                        s.disconnect_occurred = true;
                        return true;
                    }
                    false
                });
                self.link.disconnected(handle);
                self.sink.link_down(handle);
                self.publish_link();
                if self.media_acl == Some(handle) {
                    self.media_acl = None;
                    self.bad.link_over();
                    self.stats.controller_backlog.store(0, Ordering::Relaxed);
                }
                tracing::debug!(
                    "disconnection of handle 0x{handle:04X}: a2dp link lost {lost}, hfp acl {:?}, streaming {}",
                    self.hfp_acl,
                    self.streaming
                );
                if lost {
                    self.set_streaming(false);
                    // Headphones coming back page the PC
                    self.update_page_scan(stack);
                    self.send_link_reads(stack);
                    self.can_send_requested = false;
                    self.stats.queue_depth.store(0, Ordering::Relaxed);
                    self.stats.queue_wait_ms.store(0, Ordering::Relaxed);
                    tracing::warn!("connection lost");
                    let _ = self.events.send(HostEvent::ConnectionLost);
                }
                self.update_media_flush(stack);
            }
            HCI_EVENT_A2DP_META if !self.outputs.owns(le16(p, 3).unwrap_or(0)) => self.handle_a2dp(stack, p),
            HCI_EVENT_AVRCP_META => self.handle_avrcp(stack, p),
            _ => {}
        }
    }

    fn on_working(&mut self, stack: &Stack) {
        let elapsed = self.init_started.elapsed().as_millis();
        tracing::info!("HCI ready (took {elapsed} ms)");
        // A Realtek download read back below settles the HCI version later
        let mut verifying = false;
        tracing::debug!(
            "realtek check: pid 0x{:04X}, version seen {}, first LMP subversion 0x{:04X}, HCI version {} (ROM {})",
            self.setup.realtek_pid,
            self.rtk_version_seen,
            self.rtk_lmp_first,
            self.rtk_hci_first,
            is_realtek_rom(self.rtk_lmp_first, self.rtk_hci_first)
        );
        if self.setup.realtek_pid != 0 {
            if self.rtk_version_seen {
                // Judged by the LMP subversion, as BTstack's Realtek driver
                // does: firmware loaded in an earlier session survives until
                // the adapter loses power, and the download is then skipped.
                // An ASUS USB-BT600 on its built-in firmware reports the ROM
                // code's 0x8761 with a newer HCI version (issue #808).
                if !is_realtek_rom(self.rtk_lmp_first, self.rtk_hci_first) {
                    tracing::info!(
                        "Realtek firmware already running, from an earlier session or built in (LMP subversion 0x{:04X}, HCI version {}), download skipped",
                        self.rtk_lmp_first,
                        self.rtk_hci_first
                    );
                } else if let [fw, ..] = self.missing_realtek_files(false).as_slice() {
                    // Issue #81: without the firmware file there was nothing
                    // to download, the controller stays on its ROM code
                    tracing::warn!(
                        "Realtek firmware NOT loaded (LMP subversion 0x{:04X} is the ROM code; {fw} missing in the firmware folder)",
                        self.rtk_lmp_first
                    );
                    self.shared.update(|s| s.realtek_rom = true);
                } else {
                    // HCI init read the version only before the download
                    self.rtk_verify_tries = RTK_VERIFY_TRIES;
                    verifying = true;
                    self.verify_realtek_download(stack);
                }
            } else if let Some(company) = self.controller_company.filter(|&c| c != COMPANY_ID_REALTEK) {
                // Another adapter on WinUSB opened instead of the Realtek
                // one: its quick init says nothing about Realtek firmware
                tracing::warn!(
                    "the opened controller is {} (company 0x{company:04X}), not the Realtek chip 0x{:04X} the setup is for: no Realtek firmware check",
                    crate::chips::company_name(company).unwrap_or("unknown"),
                    self.setup.realtek_pid
                );
            } else if elapsed < 500 {
                tracing::warn!("HCI init took < 500 ms: Realtek firmware likely NOT loaded");
                self.shared.update(|s| s.realtek_rom = true);
            }
        }
        // The shared radio: Windows' scans see what this one reports (the
        // broker forwards the selected peripheral's advertisements). Active,
        // a 10 ms window every 160 ms, leaving the radio to classic audio.
        if self.setup.shared_radio
            && stack.le_supported()
            && stack.le_set_scan_params(true, SHARED_RADIO_SCAN_INTERVAL, SHARED_RADIO_SCAN_WINDOW, 0)
                == ERROR_CODE_SUCCESS
        {
            stack.le_start_scan();
            tracing::info!("shared radio: observing LE advertisements during classic audio");
        }
        self.completed_by_handle.clear();
        // MediaTek controllers: the ISO setup command, or Adapters > Developer's
        // (set to go before reset, the MediaTek loader sent that already)
        self.debug_command_sent = None;
        self.debug_command = crate::debug_command::after_init(self.controller_company == Some(0x0046));
        crate::le::iso_send::depth_for_controller(self.controller_company == Some(0x0046));
        self.send_debug_command(stack);
        let le_audio_capable = stack.controller_iso() == Some(true);
        tracing::info!(
            "controller: LE Audio isochronous channels {}",
            if le_audio_capable { "supported" } else { "not supported" }
        );
        self.shared.update(|s| {
            s.hci_ready = true;
            s.hci_off = false;
            s.le_audio_capable = le_audio_capable;
            s.init_done = Some(Ok(()));
            if !verifying {
                s.hci_version_settled = true;
            }
        });
        self.afh_ticks = 0;
        self.afh_policy_version_seen = None;
        self.afh_sent_map = None;
        self.link.reset();
        self.afh_history.clear();
        self.afh_history_handle = None;
        self.bad = Default::default();
        self.set_page_scan(stack, true);
        stack.timer_start(TIMER_AFH, 200);
    }

    /// The LE bonds files, if there are any
    pub(crate) fn le_bond_files(&self) -> Option<HeldFile> {
        let shared = match self.le.as_ref() {
            Some(le) => le.shared_bonds_file().map(std::path::Path::to_path_buf),
            None => self.setup.le_keys.as_ref().map(|k| k.bonds_file.clone()),
        };
        Some(HeldFile::new(shared?, self.le_bonds_adapter, self.setup.saver.clone()))
    }

    /// The link key files, if there are any
    pub(crate) fn link_key_files(&self) -> Option<HeldFile> {
        Some(HeldFile::new(self.setup.link_key_file.clone()?, self.link_keys_adapter, self.setup.saver.clone()))
    }

    /// The adapter in use, once HCI init read its address (its link keys
    /// and LE bonds are its own files from then on)
    pub(crate) fn adapter_address(&self) -> Option<[u8; 6]> {
        self.link_keys_adapter
    }

    /// HCI init read the adapter's address: its own link keys from now on
    /// (once per run; a later Read BD_ADDR is a probe)
    fn use_adapter_link_keys(&mut self, stack: &Stack, local: [u8; 6]) {
        if self.link_keys_adapter.is_some() {
            return;
        }
        self.link_keys_adapter = Some(local);
        if let Some(file) = &self.setup.link_key_file {
            let own = FileLinkKeyStore::open_for_adapter(file, &local);
            stack.set_link_key_store(Some(Box::new(own.saved_by(self.setup.saver.clone()))));
        }
    }

    /// HCI init read the adapter's address: LE uses that adapter's own
    /// bonds from now on (once per run; a later Read BD_ADDR is a probe)
    fn use_adapter_bonds(&mut self, stack: &Stack, local: [u8; 6]) {
        if self.le_bonds_adapter.is_some() || !stack.le_initialized() {
            return;
        }
        self.le_bonds_adapter = Some(local);
        if let Some(le) = self.le.as_mut() {
            le.use_adapter_bonds(stack, &local);
        } else if let Some(keys) = self.setup.le_keys.as_ref() {
            let own = crate::le_bond_file::TlvFile::open_for_adapter(&keys.bonds_file, &local);
            stack.le_replace_store(Box::new(own.saved_by(self.setup.saver.clone())));
            if let Some(imported) = keys.imported_bonds_file.as_deref() {
                crate::le_import::apply(stack, imported, self.setup.saver.as_ref());
            }
        }
    }

    fn on_local_version(&mut self, stack: &Stack, p: &[u8]) {
        // Command Complete: [5] status [6] HCI version [9] LMP version
        // [10..11] manufacturer [12..13] LMP subversion
        if u8_at(p, 5) != Some(0) {
            tracing::debug!("Read Local Version failed (status {:?})", u8_at(p, 5));
            return;
        }
        let hci_ver = u8_at(p, 6).unwrap_or(0);
        if let Some(v) = u8_at(p, 6) {
            self.shared.update(|s| s.hci_version = Some(v));
        }
        let manufacturer = le16(p, 10).unwrap_or(0);
        let lmp_subver = le16(p, 12).unwrap_or(0);
        tracing::debug!(
            "local version: HCI revision 0x{:04X}, LMP version {}, state {:?}, verify pending {}",
            le16(p, 7).unwrap_or(0),
            u8_at(p, 9).unwrap_or(0),
            stack.hci_state(),
            self.rtk_verify_pending
        );
        tracing::info!(
            "controller: company 0x{manufacturer:04X} ({}), HCI version {hci_ver}, LMP subversion 0x{lmp_subver:04X}",
            crate::chips::company_name(manufacturer).unwrap_or("unknown")
        );
        self.controller_company = Some(manufacturer);
        self.shared.update(|s| s.controller_company = Some(manufacturer));
        if manufacturer == COMPANY_ID_REALTEK && self.setup.realtek_pid != 0 {
            // The first read of an init comes before the firmware download
            if !self.rtk_version_seen {
                self.rtk_lmp_first = lmp_subver;
                self.rtk_hci_first = hci_ver;
            }
            self.rtk_version_seen = true;
            if self.rtk_verify_pending {
                self.rtk_verify_pending = false;
                self.shared.update(|s| s.hci_version_settled = true);
                if is_realtek_rom(lmp_subver, hci_ver) {
                    tracing::warn!(
                        "Realtek firmware NOT loaded (LMP subversion 0x{lmp_subver:04X} is the ROM code); check the firmware files"
                    );
                    self.shared.update(|s| s.realtek_rom = true);
                } else {
                    tracing::info!(
                        "Realtek firmware loaded (LMP subversion 0x{:04X} -> 0x{lmp_subver:04X})",
                        self.rtk_lmp_first
                    );
                }
            }
        }
        // A Realtek controller no Realtek setup ran for (an ID no table
        // knows, issue #808): on its ROM code, firmware the stack never
        // loads. Told as the Realtek ROM case is, once per start.
        if rom_without_setup(
            manufacturer,
            lmp_subver,
            hci_ver,
            self.setup.realtek_pid,
            self.loader_ok,
            !self.setup.controller.is_adapter(),
        ) && !self.shared.lock().realtek_rom
        {
            tracing::warn!(
                "Realtek controller on its ROM code (LMP subversion 0x{lmp_subver:04X}) and no Realtek firmware set up for it: \
                 it cannot connect or stream"
            );
            crate::driver_files::note_rom();
            self.shared.update(|s| s.realtek_rom = true);
        }
        if let Some(why) = missing_loader_warning(manufacturer, self.loader_ok, !self.setup.controller.is_adapter()) {
            tracing::warn!("{why}");
        }
        // Broadcom (Cypress / Infineon map to it inside BTstack): the
        // PatchRAM goes in during custom init, which follows this command;
        // after the upload BTstack resets without re-reading the version
        if self.bcm_checked || self.setup.realtek_pid != 0 || !self.setup.controller.is_adapter() {
            return;
        }
        if manufacturer != COMPANY_ID_BROADCOM || stack.hci_state() != HciState::Initializing {
            return;
        }
        self.bcm_checked = true;
        tracing::debug!(
            "broadcom: looking for PatchRAM in the firmware folder for adapters {:04X?}",
            self.setup.broadcom_ids
        );
        match bt_chips::broadcom_hcd::find(&self.setup.firmware_dir, &self.setup.broadcom_ids) {
            Some(path) => {
                tracing::info!("Broadcom PatchRAM {}", crate::driver_files::file_name(&path));
                stack.set_chipset_bcm(&path.to_string_lossy());
            }
            None => {
                tracing::info!("Broadcom controller: no usable .hcd in the firmware folder, running ROM firmware");
                crate::driver_files::note_rom();
            }
        }
    }

    // ======================================================================
    // A2DP / AVDTP
    // ======================================================================

    fn handle_sep(&mut self, p: &[u8]) {
        if event_type(p) != Some(HCI_EVENT_AVDTP_META) {
            return;
        }
        match subevent(p) {
            Some(AVDTP_SUBEVENT_SIGNALING_SEP_FOUND) => {
                let (seid, in_use, media, sep_type) = (
                    u8_at(p, 5).unwrap_or(0),
                    u8_at(p, 6).unwrap_or(0) != 0,
                    u8_at(p, 7).unwrap_or(0xFF),
                    u8_at(p, 8).unwrap_or(0xFF),
                );
                if sep_type == AVDTP_SINK && media == AVDTP_AUDIO {
                    self.sep_sinks += 1;
                    if in_use {
                        self.sep_sinks_in_use += 1;
                    }
                }
                tracing::info!(
                    "remote SEP {seid}: {} {}{}",
                    if sep_type == AVDTP_SINK { "sink" } else { "source" },
                    if media == AVDTP_AUDIO { "audio" } else { "other" },
                    if in_use { ", IN USE (codec not queried)" } else { "" }
                );
            }
            Some(AVDTP_SUBEVENT_SIGNALING_SEP_DICOVERY_DONE) => {
                // Counted per discovery: a later one replaces the result
                tracing::debug!(
                    "SEP discovery done: {} audio sink(s), {} in use",
                    self.sep_sinks,
                    self.sep_sinks_in_use
                );
                self.caps.audio_sinks = self.sep_sinks;
                self.caps.audio_sinks_in_use = self.sep_sinks_in_use;
                self.sep_sinks = 0;
                self.sep_sinks_in_use = 0;
                if self.caps.audio_sinks_in_use > 0 {
                    tracing::info!(
                        "remote SEPs in use by another connection: {} of {} audio sink SEP(s); their codecs stay unavailable \
                         while the device streams to it (e.g. a phone on a dual connection)",
                        self.caps.audio_sinks_in_use,
                        self.caps.audio_sinks
                    );
                }
            }
            _ => {}
        }
    }

    fn handle_a2dp(&mut self, stack: &Stack, p: &[u8]) {
        match subevent(p) {
            Some(A2DP_SUBEVENT_SIGNALING_CONNECTION_ESTABLISHED) => {
                let (Some(cid), Some(handle), Some(status)) = (le16(p, 3), le16(p, 11), u8_at(p, 13)) else { return };
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    // Late event of an old / aborted connection: must not
                    // clobber the one being established
                    tracing::info!(
                        "ignoring a signaling event of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                // Ours has its cid from establish: none is the device's own
                let from_device = self.a2dp_cid == 0;
                self.a2dp_cid = cid;
                if status != ERROR_CODE_SUCCESS {
                    tracing::warn!("signaling connection failed (0x{status:02x})");
                    let failure = signaling_failure(status);
                    tracing::debug!(
                        "signaling connection failed: cid 0x{cid:04X}, status 0x{status:02X} ({}) -> {failure:?}",
                        hci_error_string(status)
                    );
                    self.shared.update(|s| {
                        s.last_connect_failure = Some(failure);
                        s.connect_done = Some(false);
                    });
                } else {
                    tracing::info!("signaling connection established (cid 0x{cid:04x}, handle 0x{handle:04x})");
                    // Not done yet: the capability discovery follows, also
                    // on a connection the device opened
                    self.caps = Default::default();
                    let after_failure = self.shared.update(|s| {
                        s.a2dp_con_handle = Some(handle & 0x0FFF);
                        // A device may configure and open the stream itself
                        s.stream_config = None;
                        s.stream_done = None;
                        device_a2dp_after_failure(from_device, s)
                    });
                    // Issue #671: our connect failed on the link the device
                    // opened, and the device set up A2DP on it a moment
                    // later. Reported as the device connecting, so that the
                    // core connects again and streams over it.
                    if after_failure && let Some(addr) = addr_at(p, 5) {
                        tracing::info!("the device opened A2DP itself after the connect failed");
                        let _ = self.events.send(HostEvent::DeviceConnected(addr));
                    }
                    self.link.a2dp_opened(stack, handle & 0x0FFF);
                    self.publish_link();
                    self.send_link_reads(stack);
                }
            }
            Some(
                e @ (A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CAPABILITY
                | A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CAPABILITY
                | A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CAPABILITY),
            ) => {
                let Some(sep) = crate::btstack_codec::raw_sep(p) else { return };
                let seid = sep.seid;
                match e {
                    A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CAPABILITY => {
                        tracing::debug!(
                            "SEID {seid} codec capability (header {:02X?}): {:02X?}",
                            p.get(3..11),
                            sep.info
                        )
                    }
                    A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CAPABILITY => {
                        tracing::debug!("SEID {seid} SBC capability event: {:02X?}", p.get(3..))
                    }
                    _ => tracing::debug!("SEID {seid} AAC capability event: {:02X?}", p.get(3..)),
                }
                let hint = self.setup.a2dp.observer.sep(&sep);
                self.caps.seps.push(sep);
                // A source-timed stream (aptX Adaptive, the profile's
                // choice, made in the core) starts from a piconet clock
                // reading and follows the later ones: ask for it before
                // the stream is set up
                if hint.wants_link_clock {
                    // Not held while the command goes out
                    let handle = self.shared.lock().a2dp_con_handle;
                    if let Some(handle) = handle {
                        if self.link.piconet_clock_wanted(handle) {
                            // We are the peripheral: central first
                            // (issue #671), then the reading
                            tracing::info!("role switch: asking to be the central of the A2DP link");
                            if stack.request_central(handle) == ERROR_CODE_SUCCESS {
                                stack
                                    .timer_start(TIMER_CENTRAL_WAIT, link_details::CENTRAL_WAIT.as_millis() as u32 + 1);
                            } else {
                                self.link.central_answered(handle);
                            }
                        }
                        self.send_link_reads(stack);
                    }
                }
                if let Some(line) = hint.log {
                    tracing::info!("{line}");
                }
            }
            Some(A2DP_SUBEVENT_SIGNALING_CAPABILITIES_COMPLETE) => {
                tracing::info!("capability discovery complete ({})", self.setup.a2dp.observer.summary(&self.caps));
                let caps = self.caps.clone();
                tracing::debug!("remote SEPs: {caps:?}");
                self.shared.update(|s| {
                    s.remote_caps = caps;
                    s.connected = true;
                    s.connect_done = Some(true);
                });
                // AVRCP for volume and buttons
                if let Some(addr) = self.remote_addr
                    && let Err(status) = stack.avrcp_connect(&addr)
                {
                    tracing::warn!("AVRCP connect request failed (0x{status:02x})");
                } else {
                    tracing::debug!("AVRCP connect requested");
                }
            }
            Some(A2DP_SUBEVENT_SIGNALING_CAPABILITIES_DONE) => {
                tracing::debug!("capabilities of SEID {:?} done", u8_at(p, 5));
            }
            Some(A2DP_SUBEVENT_COMMAND_ACCEPTED) => {
                tracing::debug!(
                    "A2DP command accepted (cid 0x{:04X}, local SEID {:?}, initiator {:?}, signal {:02X?})",
                    le16(p, 3).unwrap_or(0),
                    u8_at(p, 5),
                    u8_at(p, 6),
                    u8_at(p, 7)
                );
            }
            Some(A2DP_SUBEVENT_STREAM_STOPPED) => {
                tracing::debug!("stream stopped (local SEID {:?})", u8_at(p, 5));
            }
            Some(A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CONFIGURATION)
            | Some(A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CONFIGURATION)
            | Some(A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CONFIGURATION) => {
                let cid = le16(p, 3).unwrap_or(0);
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    tracing::debug!(
                        "ignoring codec configuration of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                tracing::debug!("codec configuration event: {:02X?}", p.get(2..));
                let local = u8_at(p, 5).unwrap_or(0);
                tracing::info!("codec configured (local {local}, remote {})", u8_at(p, 6).unwrap_or(0));
                let info = crate::btstack_codec::configured_info(p);
                self.shared.update(|s| s.stream_config = Some((local, info)));
            }
            Some(A2DP_SUBEVENT_STREAM_ESTABLISHED) => {
                let cid = le16(p, 3).unwrap_or(0);
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    tracing::debug!(
                        "ignoring stream established of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                let status = u8_at(p, 13).unwrap_or(0xFF);
                tracing::debug!(
                    "stream established event: cid 0x{cid:04X}, local SEID {:?}, remote SEID {:?}, status 0x{status:02X}",
                    u8_at(p, 11),
                    u8_at(p, 12)
                );
                if status != ERROR_CODE_SUCCESS {
                    tracing::warn!("stream establishment failed (0x{status:02x})");
                    self.shared.update(|s| s.stream_done = Some(false));
                    return;
                }
                self.local_seid = u8_at(p, 11).unwrap_or(0);
                self.remote_seid = u8_at(p, 12).unwrap_or(0);
                let remote_mtu = stack.a2dp_max_media_payload_size(self.a2dp_cid, self.local_seid).unwrap_or(679);
                // Encoders size packets from this; the limit also keeps every
                // payload within a queue slot
                let limit = self.controls.media_payload_limit.load(Ordering::Acquire) as u16;
                let mtu = remote_mtu.min(limit);
                tracing::info!(
                    "stream established (local {}, remote {}, mtu {remote_mtu}, used {mtu}, limit {limit})",
                    self.local_seid,
                    self.remote_seid
                );
                self.shared.update(|s| {
                    s.media_mtu = mtu;
                    s.stream_done = Some(true);
                });
                self.connect_hfp(stack);
            }
            Some(A2DP_SUBEVENT_SIGNALING_DELAY_REPORTING_CAPABILITY) => {
                tracing::debug!("remote SEID {} supports delay reporting", u8_at(p, 5).unwrap_or(0));
            }
            Some(A2DP_SUBEVENT_SIGNALING_DELAY_REPORT) => {
                // The sink's playout delay, from when a packet arrives until
                // it is heard, in 100 us units (AVDTP 8.19); sent after the
                // configuration and again when it changes
                let delay = le16(p, 6).unwrap_or(0);
                tracing::info!("device delay report: {:.1} ms", f64::from(delay) / 10.0);
                self.stats.set_sink_delay(Some(delay));
            }
            Some(A2DP_SUBEVENT_STREAM_STARTED) => {
                let cid = le16(p, 3).unwrap_or(0);
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    tracing::debug!(
                        "ignoring stream started of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                tracing::info!("streaming started");
                self.media_acl = self.shared.lock().a2dp_con_handle;
                self.sample_controller_backlog(stack);
                self.stats.mark_stream_start();
                self.link.stream_started(self.media_acl);
                self.watch_air(stack);
                // Measured on RTL8761BU; not tried on other makers' controllers
                if self.controller_company == Some(COMPANY_ID_REALTEK)
                    && std::env::var("KIKULINK_SHORT_POLL").map_or(true, |v| v.trim() != "0")
                {
                    self.link.short_poll(self.media_acl);
                }
                self.send_link_reads(stack);
                self.publish_link();
                self.set_streaming(true);
                self.sink_suspended = false;
                self.suspend_restarts = 0;
                self.suspend_warned = false;
                stack.timer_start(TIMER_STALL_WATCH, crate::stall_watch::TICK.as_millis() as u32);
                self.can_send_requested = false;
                self.shared.update(|s| {
                    s.streaming = true;
                    s.start_done = Some(true);
                });
                self.kick_media(stack);
            }
            Some(A2DP_SUBEVENT_STREAMING_CAN_SEND_MEDIA_PACKET_NOW) => self.can_send_now(stack),
            Some(A2DP_SUBEVENT_STREAM_SUSPENDED) => {
                let cid = le16(p, 3).unwrap_or(0);
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    tracing::debug!(
                        "ignoring stream suspended of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                tracing::info!("stream suspended");
                // Ours (stop/resync/codec switch) or the sink's own (a
                // long-press mode switch on the earbuds, a call)? Only the
                // sink's is ours to undo: if nobody sends START again, the
                // stream stays dead while the link looks connected
                let ours = self.shared.lock().profiles_closing & CLOSING_SUSPEND != 0;
                self.set_streaming(false);
                self.send_link_reads(stack);
                self.shared.update(|s| {
                    s.streaming = false;
                    // A suspended stream stays configured and open: a
                    // device's own one is still taken over, not configured
                    s.profiles_closing &= !CLOSING_SUSPEND;
                });
                if !ours && self.a2dp_cid != 0 && self.local_seid != 0 {
                    self.sink_suspended = true;
                    self.suspend_restarts = SUSPEND_RESTART_TRIES;
                    self.suspend_warned = false;
                    tracing::info!("stream: the sink suspended it; restarting shortly");
                    if !stack.timer_start(TIMER_SUSPEND_RESTART, SUSPEND_RESTART_FIRST_MS) {
                        tracing::warn!(
                            "stream: the suspend-restart timer could not be started; the stream stays suspended"
                        );
                    }
                }
            }
            Some(A2DP_SUBEVENT_STREAM_RELEASED) => {
                let cid = le16(p, 3).unwrap_or(0);
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    tracing::debug!(
                        "ignoring stream released of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                tracing::info!("stream released");
                self.sink_suspended = false;
                self.suspend_restarts = 0;
                self.suspend_warned = false;
                stack.timer_stop(TIMER_SUSPEND_RESTART);
                self.set_streaming(false);
                self.send_link_reads(stack);
                self.shared.update(|s| {
                    s.streaming = false;
                    s.profiles_closing &= !CLOSING_SUSPEND;
                    s.stream_config = None;
                    s.stream_done = None;
                });
            }
            Some(A2DP_SUBEVENT_SIGNALING_CONNECTION_RELEASED) => {
                let cid = le16(p, 3).unwrap_or(0);
                if self.a2dp_cid != 0 && cid != self.a2dp_cid {
                    // Late release of an old / aborted connection
                    tracing::info!(
                        "ignoring a signaling release of stale cid 0x{cid:04x} (current 0x{:04x})",
                        self.a2dp_cid
                    );
                    return;
                }
                // Closes the headphones still have to confirm: the link is
                // dropped after them (drop_acl_link), as some firmware hangs
                // when the link goes down with these closes open (issue #602)
                let mut closing = 0;
                if self.avrcp_cid != 0 {
                    if stack.avrcp_disconnect(self.avrcp_cid) == ERROR_CODE_SUCCESS {
                        closing |= CLOSING_AVRCP;
                    }
                    self.avrcp_cid = 0;
                    self.avrcp_addr = None;
                }
                if let Some(acl) = self.hfp_acl.take() {
                    if let Some(e) = self.voice.stop(stack) {
                        let _ = self.events.send(e);
                    }
                    if stack.hfp_ag_release(acl) == ERROR_CODE_SUCCESS {
                        closing |= CLOSING_HFP;
                    }
                }
                // A Suspend still open is answered on the channel just
                // closed, or never
                self.shared.update(|s| s.profiles_closing = (s.profiles_closing & !CLOSING_SUSPEND) | closing);
                if let Some(addr) = self.remote_addr {
                    self.rfcomm.close_device(stack, addr);
                    self.l2cap.close_device(stack, addr);
                }
                self.shared.update(|s| s.battery = None);
                if self.a2dp_cid == 0 {
                    // No current connection: wake a pending disconnect wait,
                    // but report no loss
                    tracing::info!("signaling connection released (cid 0x{cid:04x}, no current connection)");
                    self.shared.update(|s| s.released = true);
                    return;
                }
                tracing::info!("signaling connection released (cid 0x{cid:04x})");
                self.a2dp_cid = 0;
                self.stop_esco_watch(stack);
                self.set_streaming(false);
                self.send_link_reads(stack);
                self.can_send_requested = false;
                self.stats.queue_depth.store(0, Ordering::Relaxed);
                self.stats.set_sink_delay(None);
                self.shared.update(|s| {
                    // Released before the capability discovery finished (the
                    // device ended the link right after accepting the
                    // channel, #671): the connect fails now instead of at its
                    // timeout. BtHost::connect learns from the link's
                    // disconnection reason whether the device ended it.
                    if s.connect_done.is_none() && !s.connected {
                        tracing::debug!("signaling released before the capability discovery finished");
                        s.last_connect_failure.get_or_insert(ConnectFailure::LinkLost);
                        s.connect_done = Some(false);
                    }
                    s.connected = false;
                    s.streaming = false;
                    s.disconnect_occurred = true;
                    s.link_lost_reason = 0;
                    s.stream_config = None;
                    s.stream_done = None;
                    s.released = true;
                });
                let _ = self.events.send(HostEvent::ConnectionLost);
            }
            Some(A2DP_SUBEVENT_COMMAND_REJECTED) => {
                // 12111: cid, local seid, is initiator, signal identifier.
                // A rejected SET_CONFIGURATION / START of ours ends its wait
                // now instead of at the timeout (BTstack reports neither as
                // a failed STREAM_ESTABLISHED / STREAM_STARTED).
                let initiator = u8_at(p, 6).unwrap_or(0) != 0;
                let signal = u8_at(p, 7).unwrap_or(0);
                tracing::debug!(
                    "A2DP command rejected: cid 0x{:04X}, local SEID {:?}, waits (stream, start): {:?}",
                    le16(p, 3).unwrap_or(0),
                    u8_at(p, 5),
                    {
                        let s = self.shared.lock();
                        (s.stream_done, s.start_done)
                    }
                );
                tracing::warn!(
                    "A2DP command rejected (signal 0x{signal:02x}{})",
                    if initiator { "" } else { ", remote's" }
                );
                if initiator {
                    match signal {
                        AVDTP_SI_SET_CONFIGURATION => self.shared.update(|s| {
                            s.stream_done.get_or_insert(false);
                        }),
                        AVDTP_SI_START => self.shared.update(|s| {
                            s.start_done.get_or_insert(false);
                        }),
                        AVDTP_SI_SUSPEND => self.shared.update(|s| s.profiles_closing &= !CLOSING_SUSPEND),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    // ======================================================================
    // AVRCP
    // ======================================================================

    /// Opens the HFP service level connection to the headphones, where they
    /// report their battery (the headphones may also open it themselves)
    fn connect_hfp(&mut self, stack: &Stack) {
        if !(self.setup.battery || self.setup.voice) || self.hfp_acl.is_some() {
            tracing::debug!(
                "HFP: not connecting (battery {}, voice {}, acl {:?})",
                self.setup.battery,
                self.setup.voice,
                self.hfp_acl
            );
            return;
        }
        let Some(addr) = self.remote_addr else { return };
        let status = stack.hfp_ag_connect(&addr);
        tracing::info!("HFP: opening the service level connection to {} (0x{status:02x})", addr_str(&addr));
    }

    fn handle_hfp(&mut self, stack: &Stack, p: &[u8]) {
        self.voice.on_hf_activity();
        match subevent(p) {
            Some(HFP_SUBEVENT_SERVICE_LEVEL_CONNECTION_ESTABLISHED) => {
                let status = u8_at(p, 5).unwrap_or(0xFF);
                if status == 0 {
                    self.hfp_acl = le16(p, 3);
                    self.voice.on_slc_established();
                    tracing::debug!("HFP: service level connection on ACL {:04X?}", self.hfp_acl);
                    tracing::info!("HFP: service level connection established");
                    // The voice codecs the headphones listed (AT+BAC): the
                    // Codecs screen shows them (issue #86)
                    if let Some(acl) = self.hfp_acl {
                        let codecs: Vec<&'static str> =
                            stack.hfp_ag_remote_codecs(acl).into_iter().filter_map(crate::voice::codec_key).collect();
                        tracing::info!("HFP: the headphones' voice codecs: {}", codecs.join(", "));
                        let _ = self.events.send(HostEvent::VoiceCodecs(codecs));
                    }
                } else {
                    tracing::info!("HFP: service level connection failed (0x{status:02x})");
                    // RFCOMM DM: the headphones have HFP but refuse it to us,
                    // seen while a phone held it (multipoint)
                    if status == ERROR_CODE_CONNECTION_REJECTED_DUE_TO_LIMITED_RESOURCES {
                        tracing::info!("HFP: refused by the headphones (another device may hold HFP): battery unknown");
                        self.shared.update(|s| s.battery = None);
                        let _ = self.events.send(HostEvent::BatteryRefused);
                    }
                }
            }
            Some(HFP_SUBEVENT_SERVICE_LEVEL_CONNECTION_RELEASED) => {
                tracing::info!("HFP: service level connection released");
                self.hfp_acl = None;
                stack.timer_stop(TIMER_SCO_WATCH);
                self.shared.update(|s| s.profiles_closing &= !CLOSING_HFP);
                if let Some(e) = self.voice.on_released() {
                    let _ = self.events.send(e);
                }
                // Let go on purpose to end a headphones-opened audio or
                // voice-recognition session (see Voice::stop and the VR
                // ACTIVATED arm): open it again while the device stays
                // connected, or the microphone and battery stay gone
                if (std::mem::take(&mut self.hfp_reopen) || self.voice.take_reopen()) && self.a2dp_cid != 0 {
                    self.connect_hfp(stack);
                }
            }
            Some(HFP_SUBEVENT_AUDIO_CONNECTION_ESTABLISHED) => {
                // Ours (a voice session asked for it) or the headphones'
                // own (an AT+BCC answer — a voice-assistant prompt)?
                let ours = self.voice.wants_audio();
                if let Some(e) = self.voice.on_established(stack, p) {
                    let _ = self.events.send(e);
                }
                if self.voice.link_up() {
                    stack.timer_start(TIMER_SCO_WATCH, SCO_WATCH_MS);
                }
                if !ours && !self.setup.voice {
                    // The headset microphone is off: this audio connection
                    // exists only for the prompt. Close it and put A2DP
                    // back up (soft reset), or the earbuds stay silent.
                    if let Some(acl) = self.voice.audio_acl() {
                        let status = stack.hfp_ag_audio_release(acl);
                        tracing::warn!(
                            "HFP: closing a headphones-opened audio connection (microphone off, 0x{status:02X})"
                        );
                        if status == ERROR_CODE_COMMAND_DISALLOWED {
                            // A voice-recognition session is holding it open
                            // (see the VR ACTIVATED arm): end the service
                            // level connection, which tears SCO down with it
                            let st = stack.hfp_ag_release(acl);
                            tracing::warn!(
                                "HFP: service level connection released to free the audio connection (0x{st:02X})"
                            );
                            if st == ERROR_CODE_SUCCESS {
                                self.hfp_reopen = true;
                            }
                        }
                    }
                    self.schedule_soft_recovery(stack, 400);
                } else {
                    self.sync_speaker_gain(stack, None);
                    // The microphone gain the app asks for, never the
                    // headphones' maximum on its own (issue #86)
                    self.sync_microphone_gain(stack);
                }
            }
            Some(HFP_SUBEVENT_VOICE_RECOGNITION_ACTIVATED) => {
                // The headphones opened a voice-recognition session
                // (AT+BVRA=1, a long-press prompt) although our AG never
                // advertises the feature (+BRSF bit 2 stays clear) and
                // BTstack's state machine accepted it anyway, opening SCO.
                // Deactivating answers 0x11 (the feature is not advertised,
                // +BRSF bit 2 clear), and while VR is latched releasing the
                // audio answers COMMAND_DISALLOWED: the session would hold
                // SCO, and the A2DP stream with it, forever. Ending the
                // service level connection tears down SCO and the VR state
                // together; it is opened again once the release lands, so
                // the microphone and battery come back without waiting for
                // a stream restart.
                let status = u8_at(p, 5).unwrap_or(0xFF);
                tracing::warn!("HFP: voice recognition activated by the headphones (status 0x{status:02X}); ending it");
                if let Some(acl) = le16(p, 3) {
                    let released = if self.voice.wants_audio() {
                        let st = stack.hfp_ag_deactivate_voice_recognition(acl);
                        if st == ERROR_CODE_SUCCESS {
                            tracing::info!("HFP: voice recognition deactivated (0x{st:02X})");
                            false
                        } else {
                            // Our own voice link is up, but BTstack refuses
                            // to end VR — the audio release is refused too
                            // while VR is latched (COMMAND_DISALLOWED):
                            // end the service level connection instead
                            let rel = stack.hfp_ag_release(acl);
                            tracing::warn!(
                                "HFP: voice recognition cannot be deactivated (0x{st:02X}); service level connection released to end it (0x{rel:02X})"
                            );
                            rel == ERROR_CODE_SUCCESS
                        }
                    } else {
                        let st = stack.hfp_ag_release(acl);
                        tracing::warn!("HFP: service level connection released to end voice recognition (0x{st:02X})");
                        st == ERROR_CODE_SUCCESS
                    };
                    if released {
                        self.hfp_reopen = true;
                    }
                }
                self.schedule_soft_recovery(stack, 400);
            }
            Some(HFP_SUBEVENT_VOICE_RECOGNITION_DEACTIVATED) => {
                tracing::debug!("HFP: voice recognition deactivated by the headphones");
            }
            Some(HFP_SUBEVENT_MICROPHONE_VOLUME) => {
                if let Some(gain) = u8_at(p, 5) {
                    tracing::info!("HFP: headphones' microphone gain {gain}");
                }
            }
            Some(HFP_SUBEVENT_SPEAKER_VOLUME) => {
                if let Some(gain) = u8_at(p, 5) {
                    self.on_speaker_gain(stack, gain);
                }
            }
            Some(HFP_SUBEVENT_AUDIO_CONNECTION_RELEASED) => {
                stack.timer_stop(TIMER_SCO_WATCH);
                if let Some(e) = self.voice.on_released() {
                    let _ = self.events.send(e);
                }
            }
            // AT+BIEV: HF indicator 2, 0..100 percent
            Some(HFP_SUBEVENT_HF_INDICATOR) => {
                tracing::debug!("HFP: HF indicator {:04X?} = {:?}", le16(p, 5), u8_at(p, 7));
                if le16(p, 5) == Some(HFP_HF_INDICATOR_UUID_BATTERY_LEVEL)
                    && let Some(v) = u8_at(p, 7)
                {
                    tracing::info!("HFP: battery level {v}% (HF indicator)");
                    self.report_battery(v.min(100));
                }
            }
            // AT+IPHONEACCEV (Apple accessories): 0..9
            Some(HFP_SUBEVENT_APPLE_BATTERY_LEVEL) => {
                if let Some(v) = u8_at(p, 3) {
                    // 0 is 0-10%, 9 is 90-100% (as Android shows it)
                    let pct = (v.min(9) + 1) * 10;
                    tracing::info!("HFP: battery level {v} of 0-9 = {pct}% (Apple accessory)");
                    self.report_battery(pct);
                }
            }
            Some(sub) => tracing::debug!("HFP: subevent 0x{sub:02X}"),
            None => {}
        }
    }

    fn report_battery(&mut self, percent: u8) {
        self.shared.update(|s| s.battery = Some(percent));
        let _ = self.events.send(HostEvent::Battery(percent));
    }

    fn handle_avrcp(&mut self, stack: &Stack, p: &[u8]) {
        match subevent(p) {
            Some(AVRCP_SUBEVENT_CONNECTION_ESTABLISHED) => {
                let (Some(status), Some(cid)) = (u8_at(p, 3), le16(p, 4)) else { return };
                tracing::debug!(
                    "AVRCP connection event: cid 0x{cid:04X}, status 0x{status:02X} ({}), a2dp cid 0x{:04X}",
                    hci_error_string(status),
                    self.a2dp_cid
                );
                if status != ERROR_CODE_SUCCESS {
                    tracing::warn!("AVRCP connection failed (0x{status:02x})");
                    return;
                }
                if self.a2dp_cid == 0 {
                    // Requested at capability discovery, but A2DP was torn
                    // down before it came up: an orphan AVRCP link keeps the
                    // ACL open and makes the next avrcp_connect fail
                    tracing::info!("AVRCP connected (cid 0x{cid:04x}) after A2DP closed, disconnecting");
                    stack.avrcp_disconnect(cid);
                    return;
                }
                self.avrcp_cid = cid;
                self.avrcp_addr = crate::events::addr_at(p, 6);
                tracing::info!(
                    "AVRCP connected (cid 0x{cid:04x}{})",
                    self.avrcp_addr.map(|a| format!(", {}", addr_str(&a))).unwrap_or_default()
                );
                self.volume_in_flight = None;
                // Remembered volume first, while AVRCP is idle, so the audio
                // does not start at the headphones' own (maybe loud) level
                let restore = self.controls.restore_volume.load(Ordering::Acquire);
                if restore >= 0 {
                    tracing::info!("AVRCP: restoring volume {restore} ({}%)", restore * 100 / 127);
                    self.controls.volume_request.store(restore, Ordering::Release);
                    self.send_pending_volume(stack);
                }
                let notify = stack.avrcp_enable_notification(cid, AVRCP_NOTIFICATION_EVENT_VOLUME_CHANGED);
                // Target side: buttons arrive as pass-through commands; the
                // playback status lets the headphones pick play or pause
                let support = stack.avrcp_target_support_event(cid, AVRCP_NOTIFICATION_EVENT_PLAYBACK_STATUS_CHANGED);
                tracing::debug!(
                    "AVRCP: volume notification 0x{notify:02X}, playback status event 0x{support:02X}, restore {restore}"
                );
                self.playback_status = AVRCP_PLAYBACK_STATUS_STOPPED;
                self.playback_prev_frames = self.stats.capture_frames.load(Ordering::Relaxed);
                self.playback_idle_ticks = 0;
                self.playback_hold_until = Instant::now();
                stack.timer_start(TIMER_PLAYBACK, PLAYBACK_TICK_MS);
            }
            Some(AVRCP_SUBEVENT_CONNECTION_RELEASED) => {
                tracing::info!("AVRCP disconnected (cid 0x{:04x})", le16(p, 3).unwrap_or(0));
                stack.timer_stop(TIMER_PLAYBACK);
                self.avrcp_cid = 0;
                self.avrcp_addr = None;
                self.shared.update(|s| s.profiles_closing &= !CLOSING_AVRCP);
                // A reconnect restores the volume the headphones had last
                let c = &self.controls;
                let v = c.volume.load(Ordering::Acquire);
                if c.restore_volume.load(Ordering::Acquire) >= 0 && v >= 0 {
                    tracing::debug!("AVRCP: restore volume follows the last one, {v}");
                    c.restore_volume.store(v, Ordering::Release);
                }
                c.volume.store(-1, Ordering::Release);
                c.volume_request.store(-1, Ordering::Release);
            }
            Some(AVRCP_SUBEVENT_NOTIFICATION_VOLUME_CHANGED) => {
                let vol = u8_at(p, 6).unwrap_or(0);
                tracing::info!("AVRCP volume changed to {vol} ({}%)", vol as u32 * 100 / 127);
                self.controls.volume.store(vol as i32, Ordering::Release);
                self.sync_speaker_gain(stack, Some(vol));
                let _ = self.events.send(HostEvent::Volume(vol));
                // AVRCP needs a new registration after each notification
                stack.avrcp_enable_notification(self.avrcp_cid, AVRCP_NOTIFICATION_EVENT_VOLUME_CHANGED);
                self.send_pending_volume(stack);
            }
            Some(AVRCP_SUBEVENT_SET_ABSOLUTE_VOLUME_RESPONSE) => {
                let vol = u8_at(p, 6).unwrap_or(0);
                tracing::info!("AVRCP absolute volume confirmed: {vol} ({}%)", vol as u32 * 100 / 127);
                self.volume_in_flight = None;
                self.controls.volume.store(vol as i32, Ordering::Release);
                // The UI follows what the headphones took, not only their own changes
                let _ = self.events.send(HostEvent::Volume(vol));
                self.send_pending_volume(stack);
            }
            Some(AVRCP_SUBEVENT_OPERATION) => {
                if le16(p, 3) != Some(self.avrcp_cid) {
                    tracing::debug!(
                        "AVRCP operation on cid {:04X?} ignored (current 0x{:04X})",
                        le16(p, 3),
                        self.avrcp_cid
                    );
                    return;
                }
                let (Some(op), Some(pressed)) = (u8_at(p, 5), u8_at(p, 6)) else { return };
                tracing::debug!("AVRCP operation 0x{op:02X} {}", if pressed != 0 { "pressed" } else { "released" });
                self.on_button(stack, op, pressed != 0);
            }
            Some(AVRCP_SUBEVENT_PLAY_STATUS_QUERY) => {
                // GetPlayStatus: no track length or position to report
                if let Some(cid) = le16(p, 3) {
                    tracing::debug!("AVRCP play status query (cid 0x{cid:04X}), status {}", self.playback_status);
                    stack.avrcp_target_play_status(cid, 0xFFFF_FFFF, 0xFFFF_FFFF, self.playback_status);
                }
            }
            _ => {}
        }
    }

    fn on_button(&mut self, stack: &Stack, op: u8, pressed: bool) {
        // A receiver of the broadcast not let to control the player (the
        // AVRCP link's device, which may not be the A2DP one)
        if let Some(addr) = [self.avrcp_addr, self.remote_addr].into_iter().flatten().find(crate::receiver_silenced) {
            if pressed {
                tracing::info!("AVRCP button 0x{op:02x} from {} ignored (Auracast receiver)", addr_str(&addr));
            }
            return;
        }
        // The IPC clients get every known button, press and release, also
        // with the media keys off
        if let Some(button) = avrcp_button(op) {
            let _ = self.events.send(HostEvent::Button { button, pressed, le_audio: false });
        }
        // A button sends a press and then a release; act on the press
        if !pressed {
            return;
        }
        // PLAY on the earbuds while a sink-suspended stream is down is the
        // user asking for their music back: put the stream up again even
        // with media keys off (the media-key path below may also fire)
        if op == AVRCP_OPERATION_ID_PLAY && self.sink_suspended && !self.streaming {
            tracing::info!("stream: PLAY pressed while sink-suspended; restarting");
            self.schedule_soft_recovery(stack, SUSPEND_RESTART_FIRST_MS);
        }
        let key = match op {
            // Windows has one Play/Pause key. Headphones send PLAY or PAUSE
            // by what they believe the state is, which may be stale: a
            // toggle always does what the tap meant.
            AVRCP_OPERATION_ID_PLAY | AVRCP_OPERATION_ID_PAUSE => MediaKey::PlayPause,
            AVRCP_OPERATION_ID_STOP => MediaKey::Stop,
            AVRCP_OPERATION_ID_FORWARD => MediaKey::Next,
            AVRCP_OPERATION_ID_BACKWARD => MediaKey::Previous,
            _ => {
                // FAST_FORWARD / REWIND have no Windows media key; VOLUME_UP /
                // DOWN come from headphones without absolute volume, which
                // set their own level
                tracing::info!("AVRCP button 0x{op:02x} ignored");
                return;
            }
        };
        if !self.controls.media_keys.load(Ordering::Acquire) {
            tracing::info!("AVRCP button {key:?} ignored (media keys off)");
            return;
        }
        tracing::info!("AVRCP button {key:?} -> media key");
        let _ = self.events.send(HostEvent::MediaKey(key));
        // Tell the headphones the state the button asked for right away; the
        // capture check takes over once the player had time to react
        let status = match op {
            AVRCP_OPERATION_ID_PLAY => AVRCP_PLAYBACK_STATUS_PLAYING,
            AVRCP_OPERATION_ID_PAUSE => AVRCP_PLAYBACK_STATUS_PAUSED,
            AVRCP_OPERATION_ID_STOP => AVRCP_PLAYBACK_STATUS_STOPPED,
            _ => return,
        };
        self.set_playback_status(stack, status, "button");
        self.playback_hold_until = Instant::now() + PLAYBACK_HOLD;
        self.playback_idle_ticks = 0;
        self.playback_prev_frames = self.stats.capture_frames.load(Ordering::Relaxed);
    }

    fn set_playback_status(&mut self, stack: &Stack, status: u8, why: &str) {
        self.outputs.set_playback_status(stack, status);
        if self.avrcp_cid == 0 || status == self.playback_status {
            return;
        }
        let name = |s: u8| match s {
            AVRCP_PLAYBACK_STATUS_STOPPED => "stopped",
            AVRCP_PLAYBACK_STATUS_PLAYING => "playing",
            AVRCP_PLAYBACK_STATUS_PAUSED => "paused",
            _ => "other",
        };
        tracing::info!("AVRCP playback status {} -> {} ({why})", name(self.playback_status), name(status));
        self.playback_status = status;
        stack.avrcp_target_set_playback_status(self.avrcp_cid, status);
    }

    /// Sets the controller's flush timeout for the ACL links opened from now
    /// on (0 = off)
    fn apply_media_flush(&mut self, stack: &Stack, flush_ms: u16) {
        stack.enable_media_flush(flush_ms);
        crate::stats::set_media_flush_applied(flush_ms);
        if flush_ms > 0 {
            tracing::info!("A2DP media: the controller drops audio it could not deliver within {flush_ms} ms");
        } else if bt_api::media_tuning::media_flush_off() {
            tracing::info!("A2DP media: controller flush off (developer mode)");
        } else {
            tracing::info!("A2DP media: controller flush off (KIKULINK_MEDIA_FLUSH_MS=0)");
        }
    }

    /// The next ACL link gets the flush timeout developer mode set
    /// meanwhile. Only while no link is open: a link set up with the flush
    /// timeout must keep media flush's handling of a flush.
    fn update_media_flush(&mut self, stack: &Stack) {
        let flush_ms = crate::stats::configured_media_flush_ms();
        if flush_ms != crate::stats::media_flush_ms() && self.shared.lock().acl_links.is_empty() {
            // The controller's count starts again at 0
            self.count_flushes(stack);
            self.flushes_seen = 0;
            self.apply_media_flush(stack, flush_ms);
        }
    }

    /// Adds the media packets the controller dropped since the last call to
    /// stats.controller_flushes (core's loss resync reads it)
    fn count_flushes(&mut self, stack: &Stack) {
        let flushes = stack.flush_occurred_count();
        // The count starts again with a new stack (enable_media_flush)
        let new = if flushes >= self.flushes_seen { flushes - self.flushes_seen } else { flushes };
        self.flushes_seen = flushes;
        if new > 0 {
            self.stats.controller_flushes.fetch_add(u64::from(new), Ordering::Relaxed);
        }
    }

    fn playback_tick(&mut self, stack: &Stack) {
        self.count_flushes(stack);
        // Loopback capture gets no audio while nothing plays: audio arriving
        // means playing, none for a while means paused
        let frames = self.stats.capture_frames.load(Ordering::Relaxed);
        // A measurement feeds the stream its own test signal (clicks and a
        // tone) while Windows plays nothing, so the capture is silent though
        // the speakers must stay awake to be heard: count it as audio
        let audio = frames != self.playback_prev_frames || self.stats.measuring.load(Ordering::Relaxed);
        self.playback_prev_frames = frames;
        // Audio flowing again after a silence, while a sink-suspended stream
        // is still down (its restart tries ran out during a long suspend,
        // e.g. a call): try once more, the sink may take the start now
        if audio
            && self.playback_idle_ticks > 0
            && self.sink_suspended
            && !self.streaming
            && self.suspend_restarts == 0
            && self.a2dp_cid != 0
        {
            self.suspend_restarts = SUSPEND_RESTART_TRIES;
            tracing::info!("stream: audio flowing again while sink-suspended; restarting it");
            stack.timer_start(TIMER_SUSPEND_RESTART, SUSPEND_RESTART_FIRST_MS);
        }
        self.playback_idle_ticks = if audio { 0 } else { self.playback_idle_ticks + 1 };
        if Instant::now() < self.playback_hold_until {
            return;
        }
        if audio {
            self.set_playback_status(stack, AVRCP_PLAYBACK_STATUS_PLAYING, "audio");
        } else if self.playback_idle_ticks >= PLAYBACK_IDLE_TICKS
            && self.playback_status == AVRCP_PLAYBACK_STATUS_PLAYING
        {
            self.set_playback_status(stack, AVRCP_PLAYBACK_STATUS_PAUSED, "no audio");
        }
    }

    // ======================================================================
    // AFH classification and radio readings
    // ======================================================================

    /// The next link detail reading, with a deadline for its answer
    fn send_link_reads(&mut self, stack: &Stack) {
        if self.link.send_next(stack) {
            stack.timer_start(TIMER_LINK_COMMAND, link_details::COMMAND_TIMEOUT.as_millis() as u32);
        }
    }

    /// A link detail command went unanswered. BTstack's slot stays taken
    /// until a Command Complete / Status comes, which would stop every later
    /// command (RSSI, AFH, the liveness probe, connects). Releasing it with a
    /// Command Status of our own is the safest way on: BTstack keeps nothing
    /// else for these commands, and a late answer only sets the slot free
    /// again. Not sending them at all would lose the remote chip for every
    /// controller that answers; a stall check would take the whole stack down
    /// for one diagnostics reading.
    fn link_command_timeout(&mut self, stack: &Stack) {
        let now = Instant::now();
        let Some(opcode) = self.link.overdue(now) else {
            // Fired early by the run loop's clock: wait for the rest, or the
            // unanswered command would hold the slot until the link ends
            if let Some(rest) = self.link.due_in(now) {
                stack.timer_start(TIMER_LINK_COMMAND, rest.as_millis() as u32 + 1);
            }
            return;
        };
        // Still held, and only by ours: no answer of any kind came since
        if stack.hci_state() == HciState::Working && !stack.can_send_command_now() {
            stack.release_command_slot(opcode, ERROR_CODE_UNKNOWN_HCI_COMMAND);
        }
    }
    /// Adapters > Developer's command once BTstack can send one (HCI ready,
    /// then each AFH tick until it went)
    fn send_debug_command(&mut self, stack: &Stack) {
        if self.debug_command.is_none() || !stack.can_send_command_now() {
            return;
        }
        let Some(packet) = self.debug_command.take() else { return };
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        let status = stack.cmd_raw(&packet);
        if packet == crate::debug_command::ISO_SETUP {
            tracing::info!("MediaTek controller: ISO setup command (FD98 56 01) sent: 0x{status:02X}");
        } else {
            tracing::info!("{}: 0x{status:02X}", crate::debug_command::sent(&packet));
        }
        if status == ERROR_CODE_SUCCESS {
            self.debug_command_sent = Some(opcode);
        }
    }

    /// Recomputes and sends AFH host channel classification immediately when
    /// changed and HCI is ready. Returns true if an HCI command was sent.
    /// If HCI is busy while a change is pending, `afh_policy_version_seen` is
    /// cleared so the next `afh_tick` retries without waiting for a full cycle.
    pub(crate) fn classify_afh_now(&mut self, stack: &Stack) -> bool {
        if !self.shared.lock().hci_ready {
            return false;
        }
        let version = self.controls.afh_version.load(Ordering::Acquire);
        let policy = self.controls.afh_policy();
        let c: Option<AfhClassification> = self.afh.as_mut().and_then(|a| a.classify(&policy, &self.afh_history));
        self.stats.with_radio(|r| {
            r.afh_usable = c.as_ref().map(|c| c.usable);
            r.afh_avoided = c.as_ref().map(|c| c.avoided.clone()).unwrap_or_default();
        });
        // Nothing to pass and nothing passed before: leave the controller alone
        let changed = match (&c, &self.afh_sent_map) {
            (Some(c), Some(sent)) => &c.map != sent,
            (Some(_), None) => true,
            (None, sent) => sent.is_some(),
        };
        tracing::debug!(
            "AFH classify: policy {policy:?} (version {version}), result {:?}, changed {changed}",
            c.as_ref().map(|c| (&c.avoided, c.usable, c.map))
        );
        if changed && !stack.can_send_command_now() {
            tracing::debug!("AFH: HCI busy, classification sent on a later tick");
            self.afh_policy_version_seen = None;
            return false;
        }
        if changed {
            // All channels "unknown" clears the host classification
            let map = c.as_ref().map(|c| c.map).unwrap_or([0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]);
            stack.cmd_set_afh_classification(&map);
            tracing::info!(
                "AFH host classification: {}",
                match &c {
                    Some(c) => format!("avoid Wi-Fi {} ({} of 79 channels usable)", c.avoided, c.usable),
                    None => "cleared".into(),
                }
            );
            self.afh_sent_map = c.map(|c| c.map);
            if self.le.is_some() || self.setup.le_keys.is_some() {
                let le_map = crate::afh::br_map_to_le_map(&map);
                if self.le_afh_sent_map != Some(le_map) {
                    self.le_afh_pending = Some(le_map);
                }
            }
            self.afh_history.host_changed();
            self.afh_policy_version_seen = Some(version);
            return true;
        }
        self.afh_policy_version_seen = Some(version);
        false
    }

    fn afh_tick(&mut self, stack: &Stack) {
        if !self.shared.lock().hci_ready {
            return;
        }
        self.send_debug_command(stack);
        self.update_page_scan(stack);
        let version = self.controls.afh_version.load(Ordering::Acquire);
        let classify =
            self.afh_policy_version_seen != Some(version) || self.afh_ticks.is_multiple_of(AFH_CLASSIFY_EVERY_TICKS);
        self.afh_ticks += 1;

        // 1. The classification, when it changes (one command per tick)
        if classify && self.classify_afh_now(stack) {
            return;
        }

        // 1b. Pending LE Host Channel Classification (one command per tick)
        if let Some(le_map) = self.le_afh_pending
            && (self.le.is_some() || self.setup.le_keys.is_some())
            && stack.can_send_command_now()
        {
            stack.cmd_le_set_host_channel_classification(&le_map);
            tracing::info!(
                "LE AFH host classification: {} of {} BLE data channels usable",
                crate::afh::le_count(&le_map),
                crate::afh::LE_CHANNELS
            );
            self.le_afh_sent_map = Some(le_map);
            self.le_afh_pending = None;
            return;
        }

        // 2. The channels that lose packets, left out of the map
        if self.leave_bad_channels(stack) {
            return;
        }

        // 3. Readings of the current link: RSSI and AFH map in turn
        let handle = self.shared.lock().a2dp_con_handle;
        let Some(handle) = handle else {
            // An LE Audio stream: the RSSI of its LE link (issue #86: Link
            // Quality showed nothing); the AFH map is BR/EDR only
            let le = self.le.as_ref().and_then(|le| le.streaming_acl());
            self.stats.with_radio(|r| {
                if le.is_none() {
                    r.rssi = None;
                }
                r.afh_in_use = None;
                r.afh_map = None;
            });
            if let Some(acl) = le
                && stack.can_send_command_now()
            {
                stack.cmd_read_rssi(acl);
            }
            self.publish_link();
            return;
        };
        if !stack.can_send_command_now() {
            return;
        }
        self.read_rssi_next = !self.read_rssi_next;
        if !self.read_rssi_next {
            stack.cmd_read_rssi(handle);
            // Failed contacts and link quality follow, one command at a time
            self.link.poll(stack, handle);
            self.publish_link();
        } else {
            stack.cmd_read_afh_channel_map(handle);
        }
    }

    /// Reads the AFH map of the link `handle` out of turn, for
    /// [`crate::BtHost::start_stream`]
    pub(crate) fn read_afh_map(&mut self, stack: &Stack, handle: u16) {
        if !stack.can_send_command_now() || self.shared.lock().a2dp_con_handle != Some(handle) {
            return;
        }
        if !self.start_off_bad_channels(stack) {
            stack.cmd_read_afh_channel_map(handle);
        }
    }

    /// Page scan off while a busy stream plays: the controller listens
    /// 11.25 ms of every 1.28 s for devices that want to connect (Core 6.2,
    /// Vol 4 Part E 6.1 and 6.2, defaults BTstack keeps), about 0.9 % of the
    /// air time. The headphones' own channels need no page. Kept on for what
    /// does: classic keyboards and mice, further headphones and the A2DP sink
    /// tool. Off all the time the LE Audio sink tool is on: a phone that
    /// knows the PC from before must connect over LE, not as an A2DP source.
    pub(crate) fn update_page_scan(&mut self, stack: &Stack) {
        let le_sink = self.le.as_ref().is_some_and(|le| le.sink_on());
        let quiet = self.streaming
            && self.controller_company == Some(COMPANY_ID_REALTEK)
            && self.controls.quiet_scan.load(Ordering::Acquire)
            && self.setup.hid.is_none()
            && !self.outputs.in_use()
            && !self.sink.shared.state().on;
        self.set_page_scan(stack, !quiet && !le_sink);
    }

    fn set_page_scan(&mut self, stack: &Stack, on: bool) {
        if on != self.page_scan_off {
            return;
        }
        self.page_scan_off = !on;
        stack.gap_connectable(on);
        tracing::info!("page scan {}", if on { "on again" } else { "off" });
    }

    fn on_radio_command_complete(&mut self, stack: &Stack, opcode: u16, p: &[u8]) {
        let rp = p.get(5..).unwrap_or(&[]);
        // A reading of the A2DP sink tool's source: not the stream's link
        if self.sink.on_radio(opcode, rp) {
            return;
        }
        match opcode {
            HCI_OPCODE_SET_AFH_HOST_CHANNEL_CLASSIFICATION => {
                if rp.first().is_some_and(|&s| s != ERROR_CODE_SUCCESS) {
                    tracing::warn!("AFH host classification refused (0x{:02x})", rp[0]);
                }
                self.map_taken_in(stack);
            }
            HCI_OPCODE_READ_CLOCK if rp.len() >= 7 && rp[0] == ERROR_CODE_SUCCESS => {
                let handle = u16::from_le_bytes([rp[1], rp[2]]) & 0x0FFF;
                self.clock_read(handle, u32::from_le_bytes([rp[3], rp[4], rp[5], rp[6]]));
            }
            HCI_OPCODE_LE_SET_HOST_CHANNEL_CLASSIFICATION => {
                if rp.first().is_some_and(|&s| s != ERROR_CODE_SUCCESS) {
                    tracing::warn!("LE AFH host classification refused (0x{:02x})", rp[0]);
                }
            }
            HCI_OPCODE_READ_RSSI if rp.len() >= 4 => {
                let ok = rp[0] == ERROR_CODE_SUCCESS;
                tracing::trace!("radio: RSSI {} (status 0x{:02X})", rp[3] as i8, rp[0]);
                self.stats.with_radio(|r| r.rssi = ok.then_some(rp[3] as i8));
            }
            HCI_OPCODE_READ_AFH_CHANNEL_MAP if rp.len() >= 14 => {
                // status, handle, mode, map[10]
                let map = if rp[0] != ERROR_CODE_SUCCESS {
                    None
                } else if rp[3] == 1 {
                    let mut m = [0u8; 10];
                    m.copy_from_slice(&rp[4..14]);
                    m[9] &= 0x7F; // bit 79 is reserved
                    Some(m)
                } else {
                    Some(crate::afh::Classification::all_usable().map)
                };
                let handle = u16::from_le_bytes([rp[1], rp[2]]) & 0x0FFF;
                if let Some(m) = map {
                    self.map_reported(stack, handle, m);
                }
                // Where the packets' tries tell which map is in force, that one
                let map_in_use = self.bad.map(handle).or(map);
                let in_use = map_in_use.as_ref().map(|m| crate::afh::count(m) as u32);
                // "blend" learns from the maps of the current link; AFH off
                // (mode 0) says nothing about the channels
                if self.afh_history_handle != Some(handle) {
                    self.afh_history.clear();
                    self.afh_history_handle = Some(handle);
                }
                if let (Some(m), 1) = (&map, rp[3]) {
                    let told = self.map_told();
                    self.afh_history.record(m, told.as_ref());
                    // Not before the policy in force now went out
                    if self.policy_known() && crate::afh::in_force(m, told.as_ref()) {
                        self.shared.update(|s| s.afh_in_force |= s.a2dp_con_handle == Some(handle));
                    }
                }
                tracing::debug!(
                    "radio: AFH mode {}, {in_use:?} channels in use, map {:02X?} (status 0x{:02X})",
                    rp[3],
                    &rp[4..14],
                    rp[0]
                );
                self.stats.with_radio(|r| {
                    r.afh_in_use = in_use;
                    r.afh_map = map_in_use;
                });
            }
            _ => {}
        }
    }

    /// What Windows sent the devices it sees as USB devices, and what still
    /// waits for them
    pub(crate) fn flush_bridge(&mut self, stack: &Stack) {
        let Some(bridge) = self.setup.hid_engine.borrow().bridge() else { return };
        let mut le = self.le.as_mut().filter(|le| le.initialized());
        while let Some((addr, service, report)) = bridge.take() {
            if let Some(report) = self.hid.send_to(stack, addr, report)
                && let Some(le) = &mut le
            {
                le.run(stack, move |ctx| HogpModule::to_device(ctx, addr, service, report));
            }
        }
        self.hid.send_all_waiting(stack);
        if let Some(le) = le {
            le.run(stack, HogpModule::send_waiting);
        }
    }

    /// Windows' lock keys read; every keyboard that shows other lights is
    /// sent them (also one connected since the last tick whose report could
    /// not go out yet)
    fn hid_leds_tick(&mut self, stack: &Stack) {
        self.flush_bridge(stack);
        let (has_connected, has_leds) = {
            let mut engine = self.setup.hid_engine.borrow_mut();
            engine.poll_leds();
            (!engine.connected().is_empty(), engine.leds().is_some())
        };
        if !has_connected {
            return;
        }
        // Always drain Windows' virtual USB output reports even if lock-key
        // LED polling hasn't yielded a mask yet.
        self.hid.flush_usb_output(stack);
        if !has_leds {
            return;
        }
        self.hid.sync_leds(stack);
        if let Some(le) = self.le.as_mut().filter(|le| le.initialized()) {
            le.run(stack, HogpModule::sync_leds);
        }
    }
}

impl App for HostApp {
    fn on_packet(&mut self, stack: &Stack, source: Source, packet_type: u8, channel: u16, packet: &[u8]) {
        // RFCOMM's data packets as well as its events
        if source == Source::Rfcomm {
            self.rfcomm.on_packet(stack, packet_type, channel, packet);
            return;
        }
        // Classic L2CAP's data packets as well as its events
        if source == Source::L2capClassic {
            self.l2cap.on_packet(stack, packet_type, channel, packet);
            return;
        }
        // SCO data as well as HCI_EVENT_SCO_CAN_SEND_NOW
        if source == Source::Sco {
            if let Some(e) = self.voice.on_sco(stack, packet_type, packet) {
                let _ = self.events.send(e);
            }
            return;
        }
        // The A2DP sink tool's media packets
        if source == Source::SinkMedia {
            self.sink.on_media(channel as u8, packet);
            return;
        }
        // LE Audio's ISO data (a headset microphone) as well as its events
        if source == Source::Iso {
            if let Some(le) = self.le.as_mut() {
                le.on_iso(stack, packet_type, packet);
            }
            return;
        }
        if packet_type != HCI_EVENT_PACKET {
            return;
        }
        // The audio channels of hearing aids (ASHA)
        if source == Source::L2capCbm {
            if let Some(le) = self.le.as_mut() {
                le.on_l2cap_cbm(stack, packet);
            }
            return;
        }
        match source {
            Source::Hci => {
                if let Some(survey) = self.le_survey.as_mut()
                    && let Some(r) = btstack_sys::events::adv_report(packet)
                {
                    survey.on_report(&r);
                }
                self.handle_hci(stack, packet);
                if let Some(le) = self.le.as_mut() {
                    let found = le.scan_found();
                    le.on_hci(stack, packet);
                    // An LE Audio advertiser listed: a classic scan running
                    // beside the LE one shows it at once (BtHost::scan_with)
                    if le.scan_found() != found {
                        self.shared.update(|s| s.found_rev += 1);
                    }
                }
            }
            Source::A2dp => {
                // A further headphone's connection (more headphones,
                // developer mode): its own handling
                let limit = self.controls.media_payload_limit.load(Ordering::Acquire) as u16;
                if self.outputs.on_a2dp(stack, packet, limit, &*self.setup.a2dp.observer) {
                    return;
                }
                // The A2DP sink tool's connections are not the source role's:
                // every A2DP event has its cid at byte 3. While the tool is
                // on, a connection a device opens is the tool's; the source
                // role's is the one KikuLink opened (establish)
                let cid = le16(packet, 3).unwrap_or(0);
                if self.sink.on()
                    && subevent(packet) == Some(A2DP_SUBEVENT_SIGNALING_CONNECTION_ESTABLISHED)
                    && cid != self.a2dp_cid
                {
                    self.sink.claim(cid);
                }
                if self.sink.owns(cid) {
                    tracing::trace!("A2DP sink: source role event {:02X?} of its connection ignored", packet.get(2));
                } else {
                    self.handle_a2dp(stack, packet)
                }
            }
            Source::AvdtpSink => {
                if !self.outputs.on_avdtp(packet) && !self.sink.on_avdtp(stack, packet) {
                    self.handle_sep(packet);
                }
            }
            Source::Hfp => {
                // A further headphone's HFP (acl handle at byte 3): the
                // stream's headphones keep battery and voice
                if self.outputs.owns_acl(le16(packet, 3).unwrap_or(0)) {
                    tracing::debug!("more headphones: HFP event {:02X?} of a further headphone ignored", packet.get(2));
                } else if event_type(packet) == Some(HCI_EVENT_HFP_META) {
                    self.handle_hfp(stack, packet)
                }
            }
            Source::SdpClient => self.rfcomm.on_sdp(stack, packet),
            Source::SdpServices => self.sdp_services.on_event(packet),
            Source::Hid => {
                if event_type(packet) == Some(HCI_EVENT_HID_META) {
                    self.hid.on_event(stack, packet)
                }
            }
            Source::Rfcomm | Source::Sco | Source::L2capCbm | Source::L2capClassic | Source::SinkMedia => {}
            Source::Avrcp | Source::AvrcpController | Source::AvrcpTarget => {
                if event_type(packet) == Some(HCI_EVENT_AVRCP_META) {
                    match self.outputs.on_avrcp(stack, packet) {
                        crate::outputs::AvrcpTaken::No => {}
                        crate::outputs::AvrcpTaken::Yes => return,
                        // A TWS pair's second: its buttons as the stream's
                        crate::outputs::AvrcpTaken::Button(op, pressed) => {
                            self.on_button(stack, op, pressed);
                            return;
                        }
                        crate::outputs::AvrcpTaken::PlayStatus(cid) => {
                            stack.avrcp_target_play_status(cid, 0xFFFF_FFFF, 0xFFFF_FFFF, self.playback_status);
                            return;
                        }
                    }
                    if self.sink.takes_avrcp(packet, self.remote_addr) {
                        self.sink.on_avrcp(stack, source, packet)
                    } else {
                        self.handle_avrcp(stack, packet)
                    }
                }
            }
            // LE (only after Stack::le_init)
            Source::Sm => {
                if let Some(le) = self.le.as_mut() {
                    le.on_sm(stack, packet);
                }
            }
            Source::GattClient => {
                if let Some(le) = self.le.as_mut() {
                    le.on_gatt(stack, packet);
                }
            }
            Source::AttServer => {
                if let Some(le) = self.le.as_mut() {
                    le.on_att_event(packet);
                }
            }
            Source::Iso => {}
        }
    }

    fn on_wake(&mut self, stack: &Stack) {
        while let Ok(job) = self.jobs.try_recv() {
            job(self, stack);
        }
        if stack.transport_failed() {
            let first = self.shared.update(|s| !std::mem::replace(&mut s.stalled, true));
            if first {
                tracing::debug!("transport failed: stack marked stalled (hci {:?})", stack.hci_state());
                let _ = self.events.send(HostEvent::TransportFailed);
            }
        }
        self.drop_stale_media(stack, Instant::now());
        self.kick_media(stack);
        self.outputs.drop_stale(Instant::now());
        self.outputs.kick_all(stack);
    }

    fn on_timer(&mut self, stack: &Stack, id: u32) {
        match id {
            TIMER_AFH => {
                self.afh_tick(stack);
                stack.timer_start(TIMER_AFH, AFH_TICK_MS);
            }
            TIMER_PLAYBACK => {
                self.playback_tick(stack);
                stack.timer_start(TIMER_PLAYBACK, PLAYBACK_TICK_MS);
            }
            TIMER_RTK_VERIFY => self.verify_realtek_download(stack),
            TIMER_LINK_COMMAND => self.link_command_timeout(stack),
            TIMER_CENTRAL_WAIT => {
                self.link.central_overdue(Instant::now());
                self.send_link_reads(stack);
            }
            TIMER_ESCO_WATCH => self.esco_tick(stack),
            TIMER_SCO_WATCH => self.sco_watch_tick(stack),
            TIMER_STALL_WATCH => self.stall_tick(stack),
            TIMER_SUSPEND_RESTART => self.suspend_restart_tick(stack),
            TIMER_BAD_CHANNELS => self.bad_channels_timer(stack),
            TIMER_RECOUNT => self.recount_tick(stack),
            crate::sink::TIMER_SINK_VISIBLE => self.sink.visible_timeout(stack),
            crate::sink::TIMER_SINK_RADIO => {
                let features = self.sink.acl().and_then(|h| self.link.features(h));
                if self.sink.radio_tick(stack, features) {
                    stack.timer_start(crate::sink::TIMER_SINK_RADIO, crate::sink::RADIO_TICK_MS);
                }
            }
            TIMER_HID_LEDS => {
                self.hid_leds_tick(stack);
                stack.timer_start(TIMER_HID_LEDS, crate::hid::LEDS_TICK_MS);
            }
            TIMER_LOADER => {
                if let Some(loader) = self.loader.as_mut() {
                    let actions = loader.on_timeout();
                    self.run_loader(stack, actions);
                }
            }
            TIMER_RFCOMM => self.rfcomm.on_timer(stack),
            TIMER_LE => {
                if let Some(le) = self.le.as_mut() {
                    le.on_timer(stack);
                }
            }
            TIMER_ISO => {
                if let Some(le) = self.le.as_mut() {
                    le.on_iso_timer(stack);
                }
            }
            _ => {}
        }
    }

    fn on_raw_packet(&mut self, stack: &Stack, packet_type: u8, packet: &[u8]) {
        if packet_type != HCI_EVENT_PACKET {
            return;
        }
        if let Some(loader) = self.loader.as_mut() {
            self.loader_answered = true;
            let actions = loader.on_event(packet);
            self.run_loader(stack, actions);
        }
    }

    fn on_exit(&mut self, stack: &Stack) {
        tracing::debug!("run loop exit (a2dp cid 0x{:04X}, avrcp cid 0x{:04X})", self.a2dp_cid, self.avrcp_cid);
        self.set_streaming(false);
        self.outputs.stop();
        self.rfcomm.stop();
        self.l2cap.stop();
        // Nothing may stay pressed in Windows
        self.hid.stop();
        if let Some(le) = self.le.as_mut() {
            le.stack_deinit(stack);
        }
    }

    fn on_att_read(&mut self, stack: &Stack, con: u16, handle: u16, offset: u16) -> Result<Vec<u8>, u8> {
        match self.le.as_mut() {
            Some(le) => le.att_read(stack, con, handle, offset),
            None => Err(ATT_ERROR_READ_NOT_PERMITTED),
        }
    }

    fn on_att_write(&mut self, stack: &Stack, write: &btstack_sys::AttWriteRequest) -> u8 {
        match self.le.as_mut() {
            Some(le) => le.att_write(stack, write),
            None => ATT_ERROR_WRITE_NOT_PERMITTED,
        }
    }
}

/// Earlier versions copied (hard linked) "${stem}.bin" to "${stem}" for
/// BTstack's Realtek driver, which now opens the .bin itself: delete such a
/// copy. One that differs from the .bin, or has no .bin beside it, is the
/// user's own and stays. The sizes go to the log, for telling why the
/// firmware was not loaded.
fn remove_alias(dir: &Path, stem: &str) {
    if stem.is_empty() {
        return;
    }
    let alias = dir.join(stem);
    let source = dir.join(format!("{stem}.bin"));
    let alias_data = std::fs::read(&alias).ok();
    let Ok(source_data) = std::fs::read(&source) else {
        match alias_data {
            Some(a) => tracing::info!("{stem}.bin missing, using {stem} ({} bytes)", a.len()),
            None => tracing::warn!("firmware file missing in the firmware folder: {stem}.bin"),
        }
        return;
    };
    tracing::info!("{stem}.bin: {} bytes", source_data.len());
    if alias_data.is_some_and(|a| a == source_data) {
        match std::fs::remove_file(&alias) {
            Ok(()) => tracing::info!("deleted {stem}, a copy of {stem}.bin"),
            Err(e) => tracing::warn!("could not delete {stem}: {}", e.kind()),
        }
    }
}

/// The button of an AVRCP pass-through operation; None for one that has
/// no name in the IPC (numbers, channels, menus)
/// An incoming synchronous link (HCI link types SCO 0x00 / eSCO 0x02) is
/// refused when the headset microphone is off: nobody asked for a voice
/// link, and accepting one (a voice-assistant prompt) takes the earbuds'
/// DSP away from A2DP. ACL (0x01) and voice-on requests pass through.
fn sync_request_refused(link_type: Option<u8>, voice: bool) -> bool {
    matches!(link_type, Some(0x00 | 0x02)) && !voice
}

fn avrcp_button(op: u8) -> Option<Button> {
    Some(match op {
        AVRCP_OPERATION_ID_PLAY => Button::Play,
        AVRCP_OPERATION_ID_PAUSE => Button::Pause,
        AVRCP_OPERATION_ID_STOP => Button::Stop,
        AVRCP_OPERATION_ID_FORWARD => Button::Next,
        AVRCP_OPERATION_ID_BACKWARD => Button::Previous,
        AVRCP_OPERATION_ID_FAST_FORWARD => Button::FastForward,
        AVRCP_OPERATION_ID_REWIND => Button::Rewind,
        AVRCP_OPERATION_ID_VOLUME_UP => Button::VolumeUp,
        AVRCP_OPERATION_ID_VOLUME_DOWN => Button::VolumeDown,
        AVRCP_OPERATION_ID_MUTE => Button::Mute,
        _ => return None,
    })
}

/// A debug command's return parameters as hex bytes for the log, the
/// controller's own address (little-endian, as HCI carries it) replaced:
/// the diagnostics mask only addresses written as addresses
fn return_bytes(bytes: &[u8], local_address: Option<&str>) -> String {
    let le: Option<Vec<u8>> = local_address.and_then(crate::parse_addr).map(|a| a.iter().rev().copied().collect());
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if le.as_deref().is_some_and(|le| bytes[i..].starts_with(le)) {
            out.push("<adapter>".to_string());
            i += 6;
        } else {
            out.push(format!("{:02X}", bytes[i]));
            i += 1;
        }
    }
    format!("[{}]", out.join(" "))
}

#[cfg(test)]
mod tests {
    use super::{
        ConnectFailure, avrcp_button, key_turned_down, missing_loader_warning, return_bytes, signaling_failure,
        sync_request_refused,
    };
    use crate::Button;
    use btstack_sys::consts::*;

    /// Two uses of one id share one timer: each restarts or stops the
    /// other's, and the ids btstack-sys keeps never reach the app.
    #[test]
    fn every_timer_has_its_own_id() {
        let ids = [
            ("AFH", super::TIMER_AFH),
            ("playback", super::TIMER_PLAYBACK),
            ("LE", TIMER_LE),
            ("ISO", crate::le::iso_send::TIMER_ISO),
            ("Realtek verify", super::TIMER_RTK_VERIFY),
            ("RFCOMM", crate::rfcomm::TIMER_RFCOMM),
            ("loader", super::TIMER_LOADER),
            ("link command", super::TIMER_LINK_COMMAND),
            ("eSCO watch", super::TIMER_ESCO_WATCH),
            ("stall watch", super::TIMER_STALL_WATCH),
            ("HID lights", super::TIMER_HID_LEDS),
            ("bad channels", super::TIMER_BAD_CHANNELS),
            ("recount", super::TIMER_RECOUNT),
            ("sink visible", crate::sink::TIMER_SINK_VISIBLE),
            ("sink radio", crate::sink::TIMER_SINK_RADIO),
            ("central wait", super::TIMER_CENTRAL_WAIT),
            ("early ACL", TIMER_EARLY_ACL),
            ("encryption gate", TIMER_ENCRYPTION_GATE),
        ];
        for (i, (name, id)) in ids.iter().enumerate() {
            assert!(*id < TIMER_IDS, "{name}: id {id} is past the shim's timers");
            for (other, other_id) in &ids[..i] {
                assert_ne!(id, other_id, "{name} and {other} share timer id {id}");
            }
        }
    }

    #[test]
    fn a2dp_the_device_opens_after_a_failed_connect_is_reported() {
        use super::device_a2dp_after_failure;
        let mut s = crate::shared::State::default();
        // Nothing tried: the ACL event reported the device already
        assert!(!device_a2dp_after_failure(true, &s));
        // Issue #671: the connect failed on the device's link
        s.last_connect_failure = Some(ConnectFailure::AuthFailed);
        assert!(device_a2dp_after_failure(true, &s));
        // Ours, not the device's
        assert!(!device_a2dp_after_failure(false, &s));
        // A connection up already, or a stream
        s.connected = true;
        assert!(!device_a2dp_after_failure(true, &s));
        s.connected = false;
        s.streaming = true;
        assert!(!device_a2dp_after_failure(true, &s));
        s.streaming = false;
        // The user stopped it
        s.last_connect_failure = Some(ConnectFailure::Cancelled);
        assert!(!device_a2dp_after_failure(true, &s));
    }

    #[test]
    fn a_key_that_encrypted_the_link_or_collided_was_not_turned_down() {
        assert!(key_turned_down(false, false));
        assert!(!key_turned_down(true, false));
        assert!(!key_turned_down(false, true));
        assert!(!key_turned_down(true, true));
    }

    #[test]
    fn loader_errors_become_firmware_errors() {
        use super::{is_realtek_rom, loader_failure, rom_without_setup};
        use crate::bringup::LoadError;
        use crate::driver_files::{LoadedFirmware, Rejected};
        use crate::{FirmwareFailure, InitFailure};
        let none = LoadedFirmware::default();
        let missing = LoadError::MissingFile("BT_RAM_CODE_MT7925_1_1_hdr.bin".into());
        // Every vendor's missing file is a firmware error; Intel's go in
        // the folder, the others' come from the driver
        assert_eq!(
            loader_failure("MediaTek", &missing, vec![], &none, "chip ID", true),
            (
                InitFailure::FirmwareMissing,
                Some(FirmwareFailure::Missing {
                    vendor: "MediaTek".into(),
                    files: vec!["BT_RAM_CODE_MT7925_1_1_hdr.bin".into()],
                    folder: false,
                    driver_installed: None,
                })
            )
        );
        let sfi = LoadError::MissingFile("ibt-0040-0041.sfi".into());
        let files = vec!["ibt-0040-0041.sfi".to_string(), "ibt-0040-0041.ddc".to_string()];
        assert!(matches!(
            loader_failure("Intel", &sfi, files, &none, "version", true).1,
            Some(FirmwareFailure::Missing { folder: true, ref files, .. }) if files.len() == 2
        ));
        // Only a broken copy in the firmware folder: delete or replace it
        let broken = LoadedFirmware {
            rejected: vec![Rejected {
                file: "BT_RAM_CODE_MT7925_1_1_hdr.bin".into(),
                folder: true,
                why: "a web page, not firmware".into(),
            }],
            ..LoadedFirmware::default()
        };
        assert_eq!(
            loader_failure("MediaTek", &missing, vec![], &broken, "chip ID", true).1,
            Some(FirmwareFailure::Invalid { vendor: "MediaTek".into(), file: "BT_RAM_CODE_MT7925_1_1_hdr.bin".into() })
        );
        // A file refused after reading: the folder's is invalid, the
        // driver's means the driver is the wrong one
        let bad = LoadError::BadFile { file: "AthrBT_0x00000302.dfu".into(), why: "made for another ROM version" };
        let from_folder =
            LoadedFirmware { folder_files: vec!["AthrBT_0x00000302.dfu".into()], ..LoadedFirmware::default() };
        assert!(matches!(
            loader_failure("Qualcomm", &bad, vec![], &from_folder, "version", true).1,
            Some(FirmwareFailure::Invalid { .. })
        ));
        assert!(matches!(
            loader_failure("Qualcomm", &bad, vec![], &none, "version", true).1,
            Some(FirmwareFailure::Missing { folder: false, .. })
        ));
        // Stopped part way: the step (issue #692)
        assert_eq!(
            loader_failure("MediaTek", &LoadError::Timeout("download"), vec![], &none, "download", true),
            (
                InitFailure::FirmwareFailed,
                Some(FirmwareFailure::Download { vendor: "MediaTek".into(), step: "download".into() })
            )
        );
        // Not one answer since the loader began (issue #1162)
        assert_eq!(
            loader_failure("Intel", &LoadError::Timeout("Read Version"), vec![], &none, "Read Version", false),
            (InitFailure::NoAnswer, None)
        );
        // Before any step, a chip it does not know, a replug: as before
        assert_eq!(
            loader_failure("MediaTek", &LoadError::Host("x"), vec![], &none, "", true),
            (InitFailure::Failed, None)
        );
        assert_eq!(
            loader_failure("MediaTek", &LoadError::Unsupported("x"), vec![], &none, "chip ID", true),
            (InitFailure::Failed, None)
        );
        let replug = LoadError::Replug(Box::new(LoadError::Timeout("patch download")));
        assert_eq!(
            loader_failure("Broadcom", &replug, vec![], &none, "download", true),
            (InitFailure::NeedsReplug, None)
        );

        // A Realtek ROM with no setup (issue #808), and the cases that are not
        assert!(rom_without_setup(0x005D, 0x8761, 10, 0, false, false), "issue #808's ROM code");
        assert!(!rom_without_setup(0x005D, 0x8761, 14, 0, false, false), "built-in firmware (ASUS USB-BT600)");
        assert!(rom_without_setup(0x005D, 0x8852, 14, 0, false, false), "no HCI limit known for 0x8852");
        assert!(!rom_without_setup(0x005D, 0x8761, 10, 0x8771, false, false), "the Realtek setup checks its own");
        assert!(!rom_without_setup(0x005D, 0x8852, 10, 0, true, false), "a loader of ours loaded it");
        assert!(!rom_without_setup(0x005D, 0x1234, 10, 0, false, false), "firmware runs");
        assert!(!rom_without_setup(0x000F, 0x8761, 10, 0, false, false), "not Realtek");
        assert!(!rom_without_setup(0x005D, 0x8761, 10, 0, false, true), "the emulator");

        // The Realtek setup's own check (issue #808: an ASUS USB-BT600 with
        // Custom chosen showed "Firmware not loaded" on its built-in firmware)
        assert!(is_realtek_rom(0x8761, 10), "the RTL8761BU's ROM code");
        assert!(!is_realtek_rom(0x8761, 14), "built-in firmware (ASUS USB-BT600)");
        assert!(!is_realtek_rom(0xDFC6, 10), "RTL8761BU firmware loaded");
        assert!(is_realtek_rom(0x8852, 14), "no HCI limit known for 0x8852");
    }

    #[test]
    fn avrcp_operations_name_their_buttons() {
        assert_eq!(avrcp_button(AVRCP_OPERATION_ID_PLAY), Some(Button::Play));
        assert_eq!(avrcp_button(AVRCP_OPERATION_ID_PAUSE), Some(Button::Pause));
        assert_eq!(avrcp_button(AVRCP_OPERATION_ID_FORWARD), Some(Button::Next));
        assert_eq!(avrcp_button(AVRCP_OPERATION_ID_BACKWARD), Some(Button::Previous));
        assert_eq!(avrcp_button(AVRCP_OPERATION_ID_FAST_FORWARD), Some(Button::FastForward));
        assert_eq!(avrcp_button(AVRCP_OPERATION_ID_VOLUME_DOWN), Some(Button::VolumeDown));
        // A number key
        assert_eq!(avrcp_button(0x20), None);
    }

    #[test]
    fn incoming_sync_links_are_refused_only_without_voice() {
        // SCO (0x00) and eSCO (0x02) with the microphone off: refused
        assert!(sync_request_refused(Some(0x00), false));
        assert!(sync_request_refused(Some(0x02), false));
        // With voice on, an incoming SCO can be a call answered on the buds
        assert!(!sync_request_refused(Some(0x00), true));
        assert!(!sync_request_refused(Some(0x02), true));
        // ACL (0x01) always passes, and so does an unparsable link type
        assert!(!sync_request_refused(Some(0x01), false));
        assert!(!sync_request_refused(None, false));
    }

    #[test]
    fn counts_completed_packets_by_handle() {
        let p = [0x13, 9, 2, 0x00, 0x04, 1, 0, 0x00, 0x22, 3, 0];
        let counts = |p: &[u8]| btstack_sys::events::completed_packets(p).collect::<Vec<_>>();
        assert_eq!(counts(&p), [(0x0400, 1), (0x0200, 3)]);
        // More entries announced than sent, or none at all: what is there
        assert_eq!(counts(&p[..9]), [(0x0400, 1)]);
        assert_eq!(counts(&p[..2]), []);
    }

    #[test]
    fn hides_the_adapter_address_in_debug_command_returns() {
        let addr = "00:11:22:33:44:55";
        let bytes = [0x01, 0x55, 0x44, 0x33, 0x22, 0x11, 0x00, 0x7F];
        assert_eq!(return_bytes(&bytes, Some(addr)), "[01 <adapter> 7F]");
        assert_eq!(return_bytes(&[0x08, 0x01], Some(addr)), "[08 01]");
        assert_eq!(return_bytes(&[], None), "[]");
    }

    #[test]
    fn no_loader_warning_after_a_loader_ran() {
        // MediaTek with our loader done (#86): no warning
        assert_eq!(missing_loader_warning(0x0046, true, false), None);
        // No loader for the chip, or it failed: the warning stays
        let w = missing_loader_warning(0x0046, false, false).unwrap();
        assert!(w.starts_with("no firmware loader ran for this MediaTek controller"), "{w}");
        assert!(missing_loader_warning(0x001D, false, false).is_some());
        assert!(missing_loader_warning(0x0045, false, false).is_some());
        // Vendors without a download, and the emulator
        assert_eq!(missing_loader_warning(0x005D, false, false), None);
        assert_eq!(missing_loader_warning(0x0046, false, true), None);
    }

    #[test]
    fn a_device_that_never_answered_is_not_told_to_pair() {
        // The ACL page ran out, and an SDP query cut off by a lost link
        assert_eq!(signaling_failure(0x04), ConnectFailure::NoAnswer);
        assert_eq!(signaling_failure(0x10), ConnectFailure::NoAnswer);
        assert_eq!(signaling_failure(0x81), ConnectFailure::LinkLost);
        for transient in [0x22, 0x23, 0x2A, 0x3A, 0x3E] {
            assert_eq!(signaling_failure(transient), ConnectFailure::LinkLost);
        }
        assert_eq!(crate::events::hci_error_string(0x3A), "Controller Busy");
        assert_eq!(signaling_failure(0x05), ConnectFailure::AuthFailed);
        assert_eq!(signaling_failure(0x66), ConnectFailure::AuthFailed);
    }

    #[test]
    fn a_page_refused_for_the_devices_own_is_tried_again() {
        // Headphones that were just turned on page the PC while it pages them
        assert_eq!(signaling_failure(0x0B), ConnectFailure::Crossed);
    }
}
