//! The Bluetooth stack the core runs: the one place that names it. The rest
//! of the core keeps the stack as `Arc<dyn Host>` and calls bt-api's roles.
//! What a stack is started with is bt-config's [`HostConfig`]; the transport
//! goes with it, as bt-hci's `TransportSource`.
//!
//! There are two stacks. BTstack (bt-host) exists on Windows only and is the
//! one that runs there. BlueCaster's own (bt-stack-host) is the only one on
//! other systems; on Windows the environment variable BLUECASTER_STACK=rust
//! chooses it, for development and the emulator.
//!
//! The functions below the start are calls only BTstack has. They go to
//! bt-host on Windows, whichever stack runs: BTstack reads what they set
//! when it starts, and tells nothing while it never ran. Elsewhere they give
//! the answer that fits a stack without the feature.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use bt_api::{FirmwareFailure, Host, InitFailure};
use bt_chips::chips::ChipVendor;
use bt_chips::probe::ProbeReport;
use bt_chips::script::Script;
use bt_chips::{broadcom, chips, firmware_pick, realtek_btnic, realtek_common};
use bt_config::HostConfig;
use bt_config::afh::ControllerHistory;
use bt_hci::UsbNeeds;
use bt_stack_host::{BondFiles, ChannelChoice, ChannelChooser, ChipFirmware, Firmware, LeAudio, LeSetup, StackHost};
use hci_transport::{Transport, TransportConfig};
use media_queue::LinkStats;

/// "rust": BlueCaster's own stack instead of BTstack
#[cfg(windows)]
const STACK_VARIABLE: &str = "BLUECASTER_STACK";

/// A stack to start and the transport it runs on
pub struct StackConfig {
    pub host: HostConfig,
    pub transport: Transport,
}

/// Whether BlueCaster's own stack runs: the only place that decides it
#[cfg(windows)]
pub(crate) fn own_stack() -> bool {
    static OWN: OnceLock<bool> = OnceLock::new();
    *OWN.get_or_init(|| match std::env::var(STACK_VARIABLE).as_deref() {
        Ok("rust") => true,
        Ok("") | Err(_) => false,
        Ok(other) => {
            tracing::warn!("{STACK_VARIABLE}={other}: unknown, BTstack runs");
            false
        }
    })
}

#[cfg(not(windows))]
pub(crate) fn own_stack() -> bool {
    true
}

/// Starts the stack and waits until HCI works
pub fn start(config: StackConfig, stats: Arc<LinkStats>) -> Result<Arc<dyn Host>, InitFailure> {
    if own_stack() {
        tracing::info!("Bluetooth stack: BlueCaster's own");
        return start_own(config, stats);
    }
    start_btstack(config, stats)
}

#[cfg(windows)]
fn start_btstack(config: StackConfig, stats: Arc<LinkStats>) -> Result<Arc<dyn Host>, InitFailure> {
    tracing::info!("Bluetooth stack: BTstack");
    Ok(Arc::new(bt_host::BtHost::start(config.host, Box::new(config.transport), stats)?))
}

#[cfg(not(windows))]
fn start_btstack(_config: StackConfig, _stats: Arc<LinkStats>) -> Result<Arc<dyn Host>, InitFailure> {
    Err(InitFailure::NotSupported)
}

/// What BlueCaster's own stack lacks for this adapter; None: it can start
fn missing_for(config: &StackConfig) -> Option<&'static str> {
    if let TransportConfig::SharedRadio { adapter, .. } = &config.transport.config {
        return unshareable(adapter);
    }
    // The system's driver loaded its firmware, whatever the chip
    if matches!(config.transport.config, TransportConfig::SystemController(_)) {
        return None;
    }
    // One its USB ID does not tell is found out by the loader
    let (vid, pid) = config.host.realtek_adapter?;
    realtek_common::table::not_served(vid, pid).map(|chip| {
        tracing::info!("the adapter's chip: {chip}");
        "it cannot load the firmware of this Realtek adapter"
    })
}

/// Why BlueCaster's own stack cannot share this adapter; None: it can. It
/// loads no firmware into a shared one.
fn unshareable(adapter: &str) -> Option<&'static str> {
    if cfg!(windows) {
        return Some("it does not share an adapter with Windows");
    }
    // The system's driver loaded its firmware, whatever the chip
    if hci_transport::hci_socket::is_controller_name(adapter) {
        return None;
    }
    // Not an adapter's name: the open tells
    let (vid, pid) = driver_info::usb::parse_vid_pid(adapter).or_else(|| {
        let (vid, pid) = adapter.split_once(':')?;
        Some((u16::from_str_radix(vid, 16).ok()?, u16::from_str_radix(pid, 16).ok()?))
    })?;
    let realtek = chips::resolve_realtek_pid(vid, pid, realtek_usb_firmware());
    needs_firmware(chips::vendor_for_usb(vid, pid, realtek), vid, pid)
        .then_some("it can share an adapter that needs firmware only through the system's driver")
}

/// Whether BlueCaster loads firmware into this chip when it opens the
/// adapter itself. One its USB ID does not tell is taken for a chip that
/// needs none, as in a start without sharing.
pub(crate) fn needs_firmware(vendor: ChipVendor, vid: u16, pid: u16) -> bool {
    match vendor {
        ChipVendor::Realtek => !chips::realtek_other_chip(vid, pid).is_some_and(|c| c.built_in_firmware),
        ChipVendor::Intel | ChipVendor::MediaTek | ChipVendor::Qualcomm => true,
        // Its ROM runs too, but not every one without its patch
        ChipVendor::Broadcom => broadcom::patch_files(vid, pid).is_some(),
        ChipVendor::Csr | ChipVendor::Barrot | ChipVendor::Marvell | ChipVendor::Actions | ChipVendor::Unknown => false,
    }
}

/// Whether BlueCaster's own stack can bring up this chip when it opens the
/// adapter itself
pub(crate) fn runs_chip(vendor: ChipVendor, vid: u16, pid: u16) -> bool {
    chips::chip_supported(vendor, vid, pid) && realtek_common::table::not_served(vid, pid).is_none()
}

/// A Realtek chip that takes its firmware as one image
/// (bt_chips::realtek_common), and the files the settings or Realtek's
/// Windows driver give for it. None: no such adapter.
fn realtek_files(host: &HostConfig) -> Option<realtek_common::Files> {
    if host.realtek_pid == 0 && host.realtek_files.is_none() && host.realtek_adapter.is_none() {
        return None;
    }
    let mut files = realtek_common::Files::default();
    match (&host.realtek_firmware_file, &host.realtek_config_file) {
        (Some(firmware), Some(config)) => files.custom = Some((firmware.clone(), config.clone())),
        (driver, _) => files.driver = driver.clone(),
    }
    // A chip chosen by its files only. The others' names the loader knows.
    if host.realtek_pid == 0 {
        files.names = host.realtek_files.as_ref().map(|(fw, cfg)| (format!("{fw}.bin"), format!("{cfg}.bin")));
    }
    Some(files)
}

/// The loader the adapter's chip needs, in the order bt-host asks
fn chip_firmware(host: &HostConfig) -> Option<ChipFirmware> {
    if host.intel_loader {
        return Some(ChipFirmware::Intel);
    }
    if host.mediatek_loader {
        return Some(ChipFirmware::MediaTek);
    }
    if host.qualcomm_loader {
        return Some(ChipFirmware::Qualcomm);
    }
    if host.atheros_loader {
        return Some(ChipFirmware::Atheros);
    }
    if let Some((chip, file)) =
        host.realtek_driver_chip.and_then(|(vid, pid)| realtek_btnic::adapter_chip(vid, pid, realtek_usb_firmware()))
    {
        // Without that driver, some of its chips have files elsewhere
        return Some(if firmware_pick::realtek_without_driver(chip).is_some() {
            ChipFirmware::Realtek(realtek_common::Files::default())
        } else {
            ChipFirmware::RealtekDriver { chip, file }
        });
    }
    if let Some(files) = realtek_files(host) {
        return Some(ChipFirmware::Realtek(files));
    }
    let patched = host.broadcom_ids.iter().any(|&(vid, pid)| broadcom::patch_files(vid, pid).is_some());
    patched.then(|| ChipFirmware::Broadcom { marks: host.broadcom_marks.clone() })
}

/// What the adapter needs before the stack can use it. None for a virtual
/// controller, and for one the system's driver set up.
fn firmware(host: &HostConfig, transport: &TransportConfig) -> Option<Firmware> {
    if !matches!(transport, TransportConfig::Usb(_)) {
        return None;
    }
    let beside_the_program = || std::env::current_exe().ok()?.parent().map(|d| d.to_path_buf());
    Some(Firmware {
        chip: chip_firmware(host)?,
        dir: host.firmware_dir.clone().or_else(beside_the_program).unwrap_or_default(),
        adapter: host.firmware_adapter.or(host.realtek_adapter),
        progress: host.on_loader.clone(),
    })
}

/// LE Audio's devices, or only the LE keys of classic devices
fn le_setup(host: &mut HostConfig) -> Option<LeSetup> {
    let files = match (&host.le_audio, &host.le_keys) {
        (Some(le), _) => BondFiles { bonds: le.bonds_file.clone(), imported: le.imported_bonds_file.clone() },
        (None, Some(k)) => BondFiles { bonds: Some(k.bonds_file.clone()), imported: k.imported_bonds_file.clone() },
        (None, None) if host.asha => BondFiles::default(),
        (None, None) => return None,
    };
    let audio = host.le_audio.take().map(|le| LeAudio {
        bond_dir: le.bond_dir,
        media: le.media,
        ccp_sim: le.ccp_sim,
        ccp_console: le.ccp_console,
    });
    Some(LeSetup { files, audio, asha: host.asha, cross_keys: CTKD.load(Ordering::Relaxed) })
}

fn start_own(config: StackConfig, stats: Arc<LinkStats>) -> Result<Arc<dyn Host>, InitFailure> {
    if let Some(why) = missing_for(&config) {
        tracing::error!("this Bluetooth adapter is not supported by BlueCaster's own stack yet: {why}");
        return Err(InitFailure::NotSupported);
    }
    let StackConfig { mut host, transport } = config;
    let firmware = firmware(&host, &transport.config);
    let le = le_setup(&mut host);
    // The adapter of a loader opens whatever class it names
    let usb = UsbNeeds {
        sco: host.voice,
        known: host.firmware_adapter.into_iter().chain(host.realtek_adapter).collect(),
        mediatek: chips::mediatek_usb_ids().collect(),
    };
    let channels = host.afh.map(|mut source| {
        // This stack does not read the controller's own channel map
        let history = ControllerHistory::default();
        let choose = move |policy: &str| {
            let c = source.classify(policy, &history)?;
            Some(ChannelChoice { map: c.map, usable: c.usable, avoided: c.avoided })
        };
        Box::new(choose) as Box<dyn ChannelChooser>
    });
    let config = bt_stack_host::HostConfig {
        local_name: host.local_name,
        link_key_file: host.link_key_file,
        media_payload_limit: host.media_payload_limit,
        capture: host.capture,
        a2dp: host.a2dp,
        channels,
        thread_priority: Some(|| raise_priority("Bluetooth stack thread")),
        firmware,
        le,
        battery: host.battery,
        voice: host.voice,
        usb,
    };
    Ok(Arc::new(StackHost::start(config, Box::new(transport), stats)?))
}

/// The chip probe in place of a start (`BtHost::probe`)
#[cfg(windows)]
pub fn probe(config: StackConfig) -> Result<ProbeReport, InitFailure> {
    bt_host::BtHost::probe(config.host, Box::new(config.transport))
}

#[cfg(not(windows))]
pub fn probe(_config: StackConfig) -> Result<ProbeReport, InitFailure> {
    Err(InitFailure::NotSupported)
}

/// A chip script in place of a start (`BtHost::run_script`)
#[cfg(windows)]
pub fn run_script(config: StackConfig, script: Script) -> Result<ProbeReport, InitFailure> {
    bt_host::BtHost::run_script(config.host, Box::new(config.transport), script)
}

#[cfg(not(windows))]
pub fn run_script(_config: StackConfig, _script: Script) -> Result<ProbeReport, InitFailure> {
    Err(InitFailure::NotSupported)
}

/// Raises the priority of the calling thread, whose name it gets for the log
type PriorityHook = fn(&'static str) -> Box<dyn Any>;

static PRIORITY_HOOK: OnceLock<PriorityHook> = OnceLock::new();

/// The running stack's thread raises its priority with `hook`: every media
/// packet passes through it
pub fn set_thread_priority_hook(hook: PriorityHook) {
    let _ = PRIORITY_HOOK.set(hook);
    #[cfg(windows)]
    bt_host::set_runloop_priority_hook(|| raise_priority("BTstack thread"));
}

fn raise_priority(thread: &'static str) -> Box<dyn Any> {
    match PRIORITY_HOOK.get() {
        Some(raise) => raise(thread),
        None => Box::new(()),
    }
}

/// `hook` runs when a check in BTstack's C code fails, before the process
/// ends. BlueCaster's own stack has no such check: a bug there is a Rust
/// panic, which the program's panic hook reports.
pub fn set_check_failed_hook(hook: fn(&str)) {
    #[cfg(windows)]
    bt_host::set_check_failed_hook(hook);
    #[cfg(not(windows))]
    let _ = hook;
}

/// Why the last firmware loader failed. For a chip it has no loader for,
/// BlueCaster's own stack says [`InitFailure::NotSupported`] instead.
pub fn firmware_failure() -> Option<FirmwareFailure> {
    #[cfg(windows)]
    if !own_stack() {
        return bt_host::firmware_failure();
    }
    bt_stack_host::firmware_failure()
}

/// The adapter may go away now (the PC is going to sleep): BTstack then logs
/// the loss as information. BlueCaster's own stack logs it as an error; the
/// session waits for the resume either way.
pub fn expect_transport_loss(expected: bool) {
    #[cfg(windows)]
    bt_host::expect_transport_loss(expected);
    #[cfg(not(windows))]
    let _ = expected;
}

/// For BlueCaster's own stack, read when it starts
static CTKD: AtomicBool = AtomicBool::new(false);

/// Asks classic devices for their LE keys
pub fn set_ctkd(enabled: bool) {
    CTKD.store(enabled, Ordering::Relaxed);
    #[cfg(windows)]
    bt_host::set_ctkd(enabled);
}

/// Which firmware each Realtek USB ID takes (VID, PID, firmware name), by
/// the table of the stack that runs: the one its loader goes with
pub fn realtek_usb_firmware() -> &'static [(u16, u16, &'static str)] {
    #[cfg(windows)]
    if !own_stack() {
        return bt_host::realtek_usb_firmware();
    }
    realtek_common::table::USB_FIRMWARE
}

/// Developer > Debug's command and register write for MediaTek controllers
#[cfg(windows)]
pub use bt_host::debug_command;

/// Developer > Debug's command and register write for MediaTek controllers:
/// their firmware loader is BTstack's, so nothing is sent without it
#[cfg(not(windows))]
pub mod debug_command {
    use bt_hci::ControlRequest;

    pub fn parse(_text: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }

    pub fn set(_packet: Option<Vec<u8>>) {}

    pub fn set_before_reset(_on: bool) {}

    pub fn set_iso_queue(_depth: u8) {}

    pub fn parse_register(_text: &str) -> Result<Option<ControlRequest>, String> {
        Ok(None)
    }

    pub fn set_register(_request: Option<ControlRequest>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(transport: TransportConfig) -> StackConfig {
        StackConfig {
            host: HostConfig::new(crate::a2dp_stack::setup()),
            transport: Transport { config: transport, on_shared_radio: None, audio_devices: None },
        }
    }

    #[test]
    fn the_own_stack_refuses_an_adapter_it_cannot_run() {
        let usb = || config(TransportConfig::Usb(Default::default()));
        assert_eq!(missing_for(&config(TransportConfig::Tcp("127.0.0.1:1".into()))), None);
        assert_eq!(missing_for(&usb()), None);
        let refused = |c: StackConfig| start_own(c, Arc::default()).err();
        let shared = |adapter: &str| {
            config(TransportConfig::SharedRadio { adapter: adapter.into(), peers: vec![], link: Default::default() })
        };
        // Intel, Realtek: their firmware is not loaded into a shared adapter
        for adapter in ["8087:0032", r"USB\VID_8087&PID_0032\1-4", "0BDA:8771"] {
            assert_eq!(refused(shared(adapter)), Some(InitFailure::NotSupported), "{adapter}");
        }
        // CSR, and the system's driver with any chip. Never on Windows
        for adapter in ["0A12:0001", r"USB\VID_0A12&PID_0001\1-4", "hci0"] {
            assert_eq!(missing_for(&shared(adapter)).is_some(), cfg!(windows), "{adapter}");
        }
        let mut realtek = usb();
        realtek.host.realtek_adapter = Some((0x2357, 0x0604));
        realtek.host.realtek_pid = 0x8771;
        assert_eq!(missing_for(&realtek), None);
        // RTL8822E
        realtek.host.realtek_adapter = Some((0x0BDA, 0xE822));
        assert!(missing_for(&realtek).unwrap().contains("Realtek"));
        // The same adapter with the firmware of the system's driver
        let mut system = config(TransportConfig::SystemController("hci0".into()));
        system.host.realtek_pid = 0x8771;
        system.host.intel_loader = true;
        assert_eq!(missing_for(&system), None);
        assert!(firmware(&system.host, &system.transport.config).is_none());
        assert_eq!(refused(realtek), Some(InitFailure::NotSupported));
        let shown = crate::service::start_failure_message(InitFailure::NotSupported, None);
        assert_eq!(shown.key, "error.btstack_not_supported");
    }

    #[test]
    fn each_chip_gets_its_own_loader() {
        let usb = TransportConfig::Usb(Default::default());
        let mut host = HostConfig::new(crate::a2dp_stack::setup());
        assert!(firmware(&host, &usb).is_none(), "a chip that needs none");
        // A Broadcom adapter Broadcom's driver has no patch for
        host.broadcom_ids = vec![(0x1234, 0x5678)];
        assert!(chip_firmware(&host).is_none());
        // Realtek: named by a table, by its vendor ID alone, by its files
        let realtek = |host: &HostConfig| match chip_firmware(host) {
            Some(ChipFirmware::Realtek(files)) => files,
            _ => panic!("another loader"),
        };
        host.realtek_adapter = Some((0x0BDA, 0x1234));
        assert!(realtek(&host).names.is_none());
        assert_eq!(firmware(&host, &usb).unwrap().adapter, Some((0x0BDA, 0x1234)));
        host.realtek_pid = 0x8771;
        host.realtek_files = Some(("rtl8761bu_fw".into(), "rtl8761bu_config".into()));
        host.realtek_firmware_file = Some("driver.dat".into());
        let files = realtek(&host);
        assert!(files.names.is_none() && files.custom.is_none() && files.driver.is_some());
        host.realtek_config_file = Some("custom_config.bin".into());
        assert!(realtek(&host).custom.is_some());
        host = HostConfig { realtek_pid: 0, realtek_adapter: None, ..host };
        assert_eq!(realtek(&host).names.unwrap().1, "rtl8761bu_config.bin");
        host.realtek_files = None;
        assert!(chip_firmware(&host).is_none());
        // One whose firmware Realtek's Windows driver has
        host.realtek_driver_chip = Some((0x0BDA, 0xB853));
        assert!(matches!(chip_firmware(&host), Some(ChipFirmware::RealtekDriver { chip: "RTL8852BD", .. })));
        host.realtek_driver_chip = Some((0x0BDA, 0x8922));
        assert_eq!(matches!(chip_firmware(&host), Some(ChipFirmware::Realtek(_))), cfg!(not(windows)));
        host.mediatek_loader = true;
        host.firmware_adapter = Some((0x0E8D, 0x7925));
        assert!(matches!(chip_firmware(&host), Some(ChipFirmware::MediaTek)));
        assert_eq!(firmware(&host, &usb).unwrap().adapter, Some((0x0E8D, 0x7925)));
        assert!(firmware(&host, &TransportConfig::Tcp("127.0.0.1:1".into())).is_none(), "a virtual controller");
        host.intel_loader = true;
        assert!(matches!(chip_firmware(&host), Some(ChipFirmware::Intel)));
    }
}
