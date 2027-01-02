//! BlueCaster's own Bluetooth stack as the core sees it: [`StackHost`] has
//! every role of `bt_api`, so it is a `bt_api::Host`.
//!
//! bt-stack runs the protocols and tells what happened. What to do about it
//! is decided here: how often to connect, when a link key is dropped and
//! when it comes back, what counts as a lost connection. The rules are
//! bt-host's, and so is the wording of the log lines the diagnostics read.
//!
//! | File | What |
//! |:--|:--|
//! | `config.rs` | [`HostConfig`], what a stack is started from |
//! | `firmware.rs` | the chip loader that runs first, and its failure |
//! | `state.rs` | what is known of the links and the stream |
//! | `watcher.rs` | the stack's events: state, `HostEvent`s, log lines |
//! | `policy.rs` | connecting, trying again, reconnecting |
//! | `stream.rs` | role `A2dpSource` |
//! | `adapter.rs`, `avrcp.rs`, `discovery.rs`, `links.rs`, `pairing.rs` | the roles of these names |
//! | `rfcomm.rs`, `l2cap.rs`, `sdp.rs` | the same: a maker's own services on the device |
//! | `outputs.rs` | the same: more headphones beside the stream's |
//! | `details.rs` | what the controllers tell of a link, for the statistics |
//! | `keys.rs` | the link keys, for the stack and for `Pairing` |
//! | `bonds.rs` | the same for LE keys, and those classic devices give |
//! | `le.rs` | roles `GattClient` and `LeCentral` |
//! | `adverts.rs` | what LE devices advertise |
//! | `le_audio/` | roles `LeUnicast`, `Auracast` and `LeSinkTool`, and the profiles around them |
//! | `hid/` | role `Hid`: keyboards and mice |
//! | `sink.rs` | role `SinkTool` |
//! | `voice.rs` | role `Voice`, and the battery level |
//! | `afh.rs` | the channels Bluetooth leaves to Wi-Fi |

#![forbid(unsafe_code)]

mod adapter;
mod adverts;
mod afh;
mod avrcp;
mod bonds;
mod config;
mod details;
mod discovery;
mod firmware;
mod hid;
mod keys;
mod l2cap;
mod le;
mod le_audio;
mod links;
mod outputs;
mod pairing;
mod policy;
mod rfcomm;
mod sdp;
mod sink;
mod state;
mod stream;
#[cfg(test)]
mod tests;
mod voice;
mod watcher;

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bt_api::{HostEvent, InitFailure};
use bt_chips::probe::ProbeReport;
use bt_chips::{broadcom_voice, mtk_command, quirks};
use bt_hci::{Controller, TransportKind, TransportSource};
use bt_stack::{Canceller, Fault, LocalEndpoint, Refusal, Setup, Stack, StartError, Tuning, VoiceError};
use bt_store::saver::Saver;
use hid_types::HidCounters;
use media_queue::LinkStats;

pub use afh::{ChannelChoice, ChannelChooser};
pub use bonds::BondFiles;

/// Whether the private address `addr` is of the device with the identity
/// resolving key `irk`
pub fn resolves(irk: &[u8; 16], addr: [u8; 6]) -> bool {
    bt_stack::resolves(irk, bt_stack::BdAddr(addr))
}

pub use bt_stack::ToolSetup;
pub use config::{HostConfig, LeAudio, LeSetup};
pub use firmware::{ChipFirmware, Firmware, firmware_failure};
/// Adapters > Developer: SDUs queued per CIS on a MediaTek controller for the
/// next streams; 0: the default
pub use le_audio::set_debug_depth as set_iso_queue;
pub use watcher::expect_transport_loss;

use bonds::Bonds;
use keys::{Keys, StackKeys};
use state::{LastStream, Shared, lock};
use watcher::Watcher;

/// Audio (major 0x04), Hi-Fi audio device (minor 0x28), audio service
const CLASS_OF_DEVICE: u32 = 0x20_0428;
const PAGE_TIMEOUT: Duration = Duration::from_millis(20_480);

/// A running stack and everything the core asks of it
pub struct StackHost {
    stack: Arc<Stack>,
    canceller: Canceller,
    shared: Arc<Shared>,
    keys: Keys,
    bonds: Bonds,
    saver: Option<Arc<Saver>>,
    devices: Arc<le::Devices>,
    /// The LE Audio thread, which hearing aids, keyboards and mice need too.
    /// None: no LE devices are asked for, only classic devices' LE keys.
    profiles: Option<le_audio::Profiles>,
    le_audio: bool,
    asha: bool,
    /// Windows' LE devices are on the same controller
    shares_radio: bool,
    a2dp: bt_api::A2dpSetup,
    voice: voice::Settings,
    stats: Arc<LinkStats>,
    events: Mutex<Option<Receiver<HostEvent>>>,
    /// What [`bt_api::A2dpSource::reconnect`] sets up again
    last: Mutex<Option<LastStream>>,
    afh: Option<afh::Worker>,
    /// How streams start that are set up from now on
    busy_start: Mutex<Option<bt_api::BusyStart>>,
    /// See [`HostConfig::rtl8761bu`]
    rtl8761bu: bool,
    /// The stream was just set up: its first start is still to come
    first_start: AtomicBool,
    /// The channels to the device's own services
    rfcomm: Arc<rfcomm::Open>,
    rfcomm_turn: rfcomm::Turn,
    l2cap: Arc<rfcomm::Open>,
    l2cap_listeners: Arc<rfcomm::Open>,
    /// Held by the one question for a device's services
    services: Mutex<()>,
    /// None: started without keyboards and mice
    hid: Option<hid::Keyboards>,
    hid_counters: Arc<HidCounters>,
}

fn tuning() -> Tuning {
    use bt_api::media_tuning as m;
    Tuning {
        controller_media_max: m::controller_media_max(),
        packet_dump: m::packet_dump(),
        media_flush_off: m::media_flush_off(),
        keep_bitrate_on_slow_link: m::keep_bitrate_on_slow_link(),
    }
}

/// How long the controller keeps audio it could not send. Developer mode's
/// switch is not in it: [`tuning`] has that one.
fn media_flush() -> Option<Duration> {
    Some(bt_config::media_flush::chosen_media_flush_ms())
        .filter(|&ms| ms > 0)
        .map(|ms| Duration::from_millis(ms.into()))
}

fn init_failure(e: &StartError, adapter: Option<(u16, u16)>) -> InitFailure {
    match e {
        StartError::Firmware(why) => firmware::failed(why, adapter),
        StartError::Open(why) => {
            tracing::error!("could not open the Bluetooth adapter: {why}");
            InitFailure::Failed
        }
        StartError::Controller(Fault::NoAnswer) => {
            tracing::error!("HCI initialization failed: {e}");
            InitFailure::NoAnswer
        }
        StartError::Controller(Fault::StoppedAnswering) => {
            tracing::error!("HCI initialization timed out: {e}");
            InitFailure::Timeout
        }
        _ => {
            tracing::error!("HCI initialization failed: {e}");
            InitFailure::Failed
        }
    }
}

/// Right after HCI init, once per start (a start loads the firmware and
/// resets the controller): the command a MediaTek controller needs to send
/// LE Audio, or the one typed in under Adapters > Developer. The watcher logs
/// the answer; nothing waits for it.
fn prepare_mediatek(stack: &Stack, le_audio: bool) {
    let mediatek = stack.controller().manufacturer == mtk_command::COMPANY_ID;
    let Some(packet) = mtk_command::after_init(mediatek) else { return };
    let is_iso_setup = packet == mtk_command::ISO_SETUP;
    if is_iso_setup && !le_audio {
        return;
    }
    if is_iso_setup {
        tracing::info!("MediaTek controller: ISO setup command (FD98 56 01) sent");
    } else {
        tracing::info!("{}", mtk_command::sent(&packet));
    }
    send_packet(stack, &packet);
}

/// The same for a Broadcom controller whose voice links go over USB: it
/// sends their audio to its PCM pins until it is told otherwise.
fn prepare_broadcom(stack: &Stack, voice_over_usb: bool, voice: bool) {
    if !voice_over_usb || stack.controller().manufacturer != broadcom_voice::COMPANY_ID {
        return;
    }
    // The adapter or the link to it may have no isochronous pipes. (Only a
    // stack with voice can tell)
    if voice && stack.check_voice() == Err(VoiceError::Refused(Refusal::NoPath)) {
        return;
    }
    tracing::info!("Broadcom controller: voice over USB command (0xFC1C) sent");
    send_packet(stack, &broadcom_voice::SCO_OVER_USB);
}

/// A command packet: opcode, length, parameters
fn send_packet(stack: &Stack, packet: &[u8]) {
    stack.send_command(u16::from_le_bytes([packet[0], packet[1]]), packet[3..].to_vec());
}

/// A chip tool (the probe, a script) on the adapter the transport opens, in
/// place of a stack. What went wrong is in the report.
pub fn run_tool(setup: ToolSetup) -> ProbeReport {
    // What an earlier start read is out of date
    firmware::forget();
    bt_stack::run_tool(setup)
}

impl StackHost {
    /// Starts the stack on `transport` and waits until its controller is set
    /// up. `stats` is kept up to date from then on.
    pub fn start(
        config: HostConfig,
        transport: Box<dyn TransportSource>,
        stats: Arc<LinkStats>,
    ) -> Result<StackHost, InitFailure> {
        let started = Instant::now();
        tracing::info!("hci_init done, powering on");
        let HostConfig {
            local_name,
            link_key_file,
            media_payload_limit,
            capture,
            a2dp,
            channels,
            rtl8761bu,
            thread_priority,
            firmware,
            le,
            battery,
            voice,
            hid,
            usb,
        } = config;
        let adapter = firmware.as_ref().and_then(|f| f.adapter);
        let loader = firmware::setup(firmware);
        let over_usb = transport.kind() == TransportKind::Usb;
        // An adapter that got no firmware from here
        let bare = Controller::of(&*transport).is_adapter() && loader.is_none();
        let shares_radio = transport.kind() == TransportKind::SharedRadio;
        // The other host may have voice links while this one wants none
        let voice_over_usb = over_usb && voice || shares_radio && transport.carries_sco();
        let (events, events_out) = mpsc::channel();
        let shared = Arc::new(Shared::new(events.clone(), stats.clone()));
        let saver = Saver::start()
            .map_err(|e| {
                tracing::warn!("no thread to save the pairing files ({e}), audio may stop while they are saved")
            })
            .ok()
            .map(Arc::new);
        let keys = Keys::new(link_key_file, saver.clone());
        let le_audio = le.as_ref().is_some_and(|le| le.audio.is_some());
        let asha = le.as_ref().is_some_and(|le| le.asha);
        let hid_le = le.is_some() && hid.is_some();
        if le_audio {
            tracing::info!("LE Audio: initializing (SM, GATT client / server, ISO)");
        } else if asha || hid_le {
            let whom = match (asha, hid_le) {
                (true, true) => "hearing aids, keyboards and mice",
                (true, false) => "hearing aids",
                (false, _) => "keyboards and mice",
            };
            tracing::info!("LE: initializing for {whom} (SM, GATT client)");
        } else if le.is_some() {
            tracing::info!("LE keys: initializing (SM, bonds)");
        }
        let cross_keys = le.as_ref().is_some_and(|le| le.cross_keys);
        let (bonds, audio) =
            le.map(|le| (Bonds::new(le.files, cross_keys, saver.clone()), le.audio)).unwrap_or_default();
        let (inputs, told) = mpsc::channel();
        let devices = Arc::<le::Devices>::default();
        let hid_counters = Arc::<HidCounters>::default();
        let hid = hid.map(|c| {
            let stores = (bonds.clone(), keys.clone());
            let (counters, saver) = (hid_counters.clone(), saver.clone());
            hid::Keyboards::new(c, counters, shared.clone(), stores, saver, capture.clone(), devices.clone())
        });
        let setup = Setup {
            config: bt_stack::Config {
                local_name: local_name.clone(),
                class_of_device: CLASS_OF_DEVICE,
                page_timeout: PAGE_TIMEOUT,
                pair_incoming: false,
                media_flush: media_flush(),
                endpoints: a2dp
                    .source
                    .iter()
                    .map(|e| LocalEndpoint { codec_type: e.codec_type, info: e.caps.clone() })
                    .collect(),
                le: bonds.is_on() || shares_radio,
                battery,
                voice,
                hid: hid.is_some(),
                random: bt_stack::random,
            },
            transport,
            usb,
            loader,
            capture: capture.clone(),
            keys: Box::new(StackKeys { keys: keys.clone(), bonds: bonds.clone() }),
            stats: stats.clone(),
            observer: Box::new(Watcher::new(
                shared.clone(),
                keys.clone(),
                bonds.clone(),
                devices.clone(),
                (le_audio || asha || hid_le).then(|| le_audio::LePoster::new(inputs.clone())),
                hid.as_ref().map(|(h, _)| h.watcher()),
                a2dp.observer.clone(),
            )),
            tuning,
            thread_priority,
        };
        let stack = Arc::new(Stack::start(setup).map_err(|e| init_failure(&e, adapter))?);
        let c = stack.controller();
        if bare && quirks::realtek_without_firmware(c.manufacturer, c.lmp_subversion, c.hci_version) {
            tracing::error!("this Realtek adapter runs without its firmware, and none was loaded");
            return Err(InitFailure::NotSupported);
        }
        if let Some(why) = firmware::missing_loader_warning(c.manufacturer).filter(|_| bare) {
            tracing::warn!("{why}");
        }
        prepare_mediatek(&stack, le_audio);
        prepare_broadcom(&stack, voice_over_usb, voice);
        stack.set_cross_keys(cross_keys);
        // Measured on RTL8761BU; not tried on other makers' controllers
        stack.set_short_poll(c.manufacturer == afh::REALTEK && stream::not_turned_off("BLUECASTER_SHORT_POLL"));
        if let Some(le) = c.le.as_ref().filter(|_| le_audio) {
            let (count, len) = (le.iso_packets, le.iso_len);
            tracing::info!("LE Audio: ready (controller ISO buffers: {count} x {len} bytes)");
        }
        let hid_le_ready = hid_le && c.le.is_some();
        if hid_le_ready && !le_audio {
            tracing::info!("LE: ready for keyboards and mice (the PC resolves private addresses)");
        }
        shared.update(|s| s.ready = true);
        tracing::info!("HCI ready (took {} ms)", started.elapsed().as_millis());
        let profiles = (le_audio || asha || hid_le).then(|| {
            let start = le_audio::Start {
                stack: stack.clone(),
                bonds: bonds.clone(),
                saver: saver.clone(),
                capture,
                local_name,
                media_keys: shared.media_keys.clone(),
                link_stats: stats.clone(),
                priority: thread_priority,
                setup: audio,
                asha,
                hid: hid_le,
                battery,
                events,
            };
            le_audio::Profiles::start(start, inputs, told).map_err(|e| {
                tracing::error!("LE Audio: no thread: {e}");
                InitFailure::Failed
            })
        });
        let (hid, hid_told) = hid.unzip();
        if channels.is_none() {
            // Nothing to avoid
            stack.set_afh_channels(None, false);
        }
        let host = StackHost {
            profiles: profiles.transpose()?,
            canceller: stack.canceller(),
            afh: channels.map(|c| afh::Worker::start(c, stack.clone(), shared.clone())),
            stack,
            shared,
            keys,
            bonds,
            saver,
            devices,
            voice: voice::Settings::new(voice),
            le_audio,
            asha,
            shares_radio,
            a2dp,
            stats,
            events: Mutex::new(Some(events_out)),
            last: Mutex::new(None),
            busy_start: Mutex::new(None),
            rtl8761bu,
            first_start: AtomicBool::new(false),
            rfcomm: Arc::default(),
            rfcomm_turn: rfcomm::Turn::default(),
            l2cap: Arc::default(),
            l2cap_listeners: Arc::default(),
            services: Mutex::new(()),
            hid,
            hid_counters,
        };
        if let Some((hid, told)) = host.hid.as_ref().zip(hid_told) {
            hid.start(&host.stack, told, hid_le_ready).map_err(|e| {
                tracing::error!("hid: no thread: {e}");
                InitFailure::Failed
            })?;
        }
        bt_api::A2dpSource::set_media_payload_limit(&host, media_payload_limit);
        if shares_radio {
            host.scan_for_windows();
        }
        Ok(host)
    }

    fn stop(&self, lost: bool) {
        // Links that go down from here on were not lost
        self.shared.update(|s| s.leaving = true);
        if let Some(afh) = &self.afh {
            afh.stop();
        }
        // First of all what is held on the keyboards is let go
        if let Some(hid) = &self.hid {
            hid.close();
        }
        if let Some(p) = &self.profiles {
            p.end();
        }
        self.stack.stop(lost);
        if let Some(hid) = &self.hid {
            hid.join();
        }
        // The threads that change files are gone
        if let Some(saver) = &self.saver {
            saver.finish();
        }
        self.shared.update(|s| s.end_stream());
        *lock(&self.last) = None;
    }
}

impl Drop for StackHost {
    fn drop(&mut self) {
        self.stop(false);
    }
}
