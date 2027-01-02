//! Which controller to open and how to bring it up: the Realtek chip for the
//! firmware download (setting, or the detected adapter as v1's "Auto"), the
//! Intel bootloader download and Broadcom PatchRAM, and the
//! AFH classification from the PC's Wi-Fi.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bt_chips::chips::{self, ChipVendor};
use bt_chips::driver_package;
use bt_config::afh;
use bt_config::{AfhClassification, AfhSource, HostConfig};
use driver_info::DriverKind;
use driver_info::usb::{UsbClass, UsbDevice};
use hci_transport::{LinkMethod, TransportConfig};

use crate::adapter_registry::{Role, left_to_others, registry};
use crate::adapter_way::{self, Way};
use crate::settings::Settings;

/// A USB Bluetooth adapter as the UI and the stack setup see it
#[derive(Debug, Clone)]
pub struct Adapter {
    pub device: UsbDevice,
    /// Realtek PID for the firmware lookup (also for OEM adapters)
    pub realtek_pid: Option<u16>,
    pub vendor: ChipVendor,
    pub display_name: String,
    /// The chip as this PC's driver package for the USB ID told it, for an
    /// ID BlueCaster's tables do not know ([`from_driver_package`])
    pub from_driver: Option<driver_package::Identified>,
    /// The way to it where there are two (Linux); None: this system has one
    pub way: Option<Way>,
    /// The way that Automatic picks, whatever Settings::adapter_way says
    pub auto_way: Option<Way>,
}

impl Adapter {
    /// A Realtek chip whose firmware only Realtek's Windows driver has
    /// (bt_chips::realtek_btnic): by its USB ID, else by its driver package
    pub fn realtek_driver_chip(&self) -> Option<&'static str> {
        if let Some((chip, _)) = bt_chips::realtek_btnic::chip(self.device.vid, self.device.pid) {
            return Some(chip);
        }
        match self.from_driver.as_ref()?.realtek? {
            driver_package::RealtekChip::Driver(chip) => Some(chip),
            driver_package::RealtekChip::Family(_) => None,
        }
    }

    /// No table of BlueCaster knows the chip of its USB ID: Realtek's VID
    /// alone does not tell the chip either
    fn unknown_to_tables(&self) -> bool {
        self.realtek_pid.is_none()
            && bt_chips::realtek_btnic::chip(self.device.vid, self.device.pid).is_none()
            && matches!(self.vendor, ChipVendor::Unknown | ChipVendor::Realtek)
    }
}

/// The chip of an adapter no table knows, as the driver packages of `index`
/// tell it (bt_chips::driver_package): the vendor, and for Realtek the chip
/// when its firmware files name one. A fallback only: an adapter a table
/// knows keeps what the table says, and one under Realtek's VID takes only
/// a Realtek package's word.
pub fn from_driver_package(a: &mut Adapter, index: &driver_package::Index) {
    if a.from_driver.is_some() || !a.unknown_to_tables() {
        return;
    }
    let (vid, pid) = (a.device.vid, a.device.pid);
    let Some(found) = driver_package::identify_usb(index, vid, pid) else { return };
    if a.vendor == ChipVendor::Realtek && found.vendor != ChipVendor::Realtek {
        return;
    }
    a.vendor = found.vendor;
    if let Some(driver_package::RealtekChip::Family(chip_pid)) = found.realtek {
        a.realtek_pid = Some(chip_pid);
    }
    a.display_name = match found.realtek {
        Some(driver_package::RealtekChip::Driver(chip)) => chips::chip_display_name(chip, vid, pid),
        _ => chips::display_name(vid, pid, a.realtek_pid, a.vendor),
    };
    a.from_driver = Some(found);
}

/// Present USB devices that look like Bluetooth adapters (any driver).
/// `probe_winusb` opens WinUSB-bound ones for a moment (not while the stack
/// has the adapter open). `filter` (Settings::adapter_filter) leaves out
/// the devices that only look like one.
pub fn adapters(probe_winusb: bool, filter: bool) -> Vec<Adapter> {
    scan(probe_winusb, filter).0
}

/// `adapters`, and how many USB devices Windows could not read at all
/// (`UsbDevice::unreadable`): one may be an adapter whose chip hung
pub fn scan(probe_winusb: bool, filter: bool) -> (Vec<Adapter>, usize) {
    let ids = crate::stack::realtek_usb_firmware();
    let devices = match crate::os_hooks::os().usb_devices(probe_winusb) {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("cannot list USB devices: {e}");
            return (Vec::new(), 0);
        }
    };
    let unreadable = devices.iter().filter(|d| d.unreadable()).count();
    if unreadable > 0 {
        tracing::info!("{unreadable} USB device(s) Windows cannot read");
    }
    let adapters = devices
        .into_iter()
        .filter_map(|mut d| {
            // No driver to assign outside Windows: an adapter the tables know
            // by its ID alone (vendor class) is open to BlueCaster, too
            let realtek_pid = chips::resolve_realtek_pid(d.vid, d.pid, ids);
            if cfg!(not(windows))
                && (realtek_pid.is_some() || known_adapter_id(d.vid, d.pid))
                && !network_adapter(&d)
            {
                d.driver_kind = DriverKind::WinUsb;
            }
            // The shared radio's controller for Windows (USB/IP): Windows'
            // own, never BlueCaster's to take
            if (d.vid, d.pid) == hci_transport::shared::VIRTUAL_CONTROLLER_USB_ID {
                return None;
            }
            // A vendor's filter over Windows' Bluetooth driver tells a chip
            // the USB ID does not (#616: Barrot's brbtusb)
            let vendor = bt_chips::driver_facts::vendor_with_filters(
                chips::vendor_for_usb(d.vid, d.pid, realtek_pid),
                d.driver_kind == DriverKind::Bluetooth,
                &d.driver,
            );
            // Earlier versions listed some hubs, so one may be on WinUSB; it
            // is not listed now, and so not restored from the Adapters page
            if d.is_hub() && d.driver_kind.is_bluecaster() {
                static WARNED: std::sync::Once = std::sync::Once::new();
                WARNED.call_once(|| {
                    tracing::warn!(
                        "adapter: {:04X}:{:04X} is a USB hub on driver {:?}, not an adapter: devices on it do not work \
                         until its original driver is restored in Device Manager",
                        d.vid,
                        d.pid,
                        d.driver_kind
                    );
                });
            }
            // A chip maker's VID alone (a vendor-class adapter without a
            // driver) unless the device says it is something else: a CSR
            // headset charging, a MediaTek phone, or a debug interface with
            // its own driver (Qualcomm's of an audio dongle)
            let by_vid = chips::is_bluetooth_vendor_vid(d.vid, d.pid);
            let candidate = is_candidate(&d, realtek_pid.is_some(), by_vid);
            let hidden = if filter && candidate { hidden_by_filter(&d, realtek_pid.is_some()) } else { None };
            let bluetooth = candidate && hidden.is_none();
            if let Some(why) = hidden {
                tracing::debug!(
                    "adapter: {:04X}:{:04X} {:?} hidden by the filter: {why} (driver {:?}, class {:?}, functions {:?})",
                    d.vid,
                    d.pid,
                    d.name,
                    d.driver_kind,
                    d.usb_class,
                    d.function_classes
                );
            } else if by_vid && !bluetooth {
                tracing::debug!(
                    "adapter: {:04X}:{:04X} {:?} skipped: {} VID, but class {:?} / functions {:?}",
                    d.vid,
                    d.pid,
                    d.name,
                    vendor.name(),
                    d.usb_class,
                    d.function_classes
                );
            }
            if bluetooth {
                tracing::debug!(
                    "adapter: {:04X}:{:04X} {:?} driver {:?}, realtek pid {realtek_pid:04X?}, vendor {}, class {:?}, problem {:?}, probe {:?}",
                    d.vid,
                    d.pid,
                    d.name,
                    d.driver_kind,
                    vendor.name(),
                    d.usb_class,
                    d.problem_code,
                    d.probe
                );
            } else {
                tracing::trace!("adapter: {:04X}:{:04X} {:?} skipped, not Bluetooth", d.vid, d.pid, d.name);
            }
            let mut a = bluetooth.then(|| Adapter {
                display_name: chips::display_name(d.vid, d.pid, realtek_pid, vendor),
                device: d,
                realtek_pid,
                vendor,
                from_driver: None,
                way: None,
                auto_way: None,
            })?;
            // An ID no table knows: the driver packages as far as read (a
            // first call starts reading them; the list after it has them)
            if a.unknown_to_tables()
                && let Some(index) = driver_package::this_pc_if_ready()
            {
                from_driver_package(&mut a, &index);
            }
            Some(a)
        })
        .collect();
    let adapters = if adapter_way::CHOICE { adapter_way::join(adapters, crate::os_hooks::os()) } else { adapters };
    (adapters, unreadable)
}

/// A device whose USB ID Bluetooth chips and network adapters share, and
/// that does not say Bluetooth. BlueCaster's own driver proves nothing here:
/// it runs what it was given.
fn network_adapter(d: &UsbDevice) -> bool {
    chips::also_network(d.vid, d.pid)
        && !(d.driver_kind == DriverKind::Bluetooth
            || d.has_bluetooth_compat_id()
            || d.usb_class == Some(UsbClass::BLUETOOTH)
            || d.function_classes.contains(&UsbClass::BLUETOOTH)
            || d.winusb_bluetooth().is_some())
}

/// Known to be a [`network_adapter`]. A composite device on WinUSB shows no
/// class until it is probed, so nothing is known of it before.
pub fn not_bluetooth(d: &UsbDevice) -> bool {
    let class_known = d.usb_class.is_some() || matches!(d.probe, Some(Ok(_)));
    class_known && network_adapter(d)
}

/// A device the adapter list takes without the filter: on WinUSB, saying
/// Bluetooth, a Realtek chip of the firmware tables, or a chip maker's VID
/// unless its class says otherwise. No [`network_adapter`].
fn is_candidate(d: &UsbDevice, realtek: bool, by_vid: bool) -> bool {
    // A hub is never an adapter, even one given WinUSB by hand: it would
    // take the hub and every device below it offline
    if d.is_hub() {
        return false;
    }
    // One bound to BlueCaster stays listed, so that its driver can be restored
    // ([`usable`] leaves it out)
    if network_adapter(d) {
        return d.driver_kind.is_bluecaster();
    }
    d.looks_like_bluetooth() || realtek || (by_vid && !d.other_class())
}

/// Why Settings::adapter_filter leaves a candidate out, if it does: the
/// device only looks like an adapter. Never one that says Bluetooth, nor
/// one whose USB ID a chip table knows.
fn hidden_by_filter(d: &UsbDevice, realtek: bool) -> Option<&'static str> {
    if d.says_bluetooth() || realtek || known_adapter_id(d.vid, d.pid) {
        return None;
    }
    if d.driver_kind.is_bluecaster() && d.other_class() {
        return Some("on WinUSB, but its class is not a Bluetooth adapter's");
    }
    if d.vendor_function() {
        return Some("a vendor-class function with a driver of its own");
    }
    None
}

/// The USB ID of an adapter BlueCaster's tables name: a vendor-class
/// adapter, an OEM adapter with a Realtek chip, an adapter of Broadcom's
/// Windows driver, or a chip with a loader
fn known_adapter_id(vid: u16, pid: u16) -> bool {
    usb_known_ids(&[]).contains(&(vid, pid))
        || chips::LOADER_CHIPS.iter().any(|c| (c.1, c.2) == (vid, pid))
        || chips::QUALCOMM_AR30XX.contains(&(vid, pid))
}

/// A USB device Windows cannot read while no adapter is on WinUSB, after a
/// stack of BlueCaster ran on one: most likely that adapter, its chip hung
/// (issue #86, after a crash). Only a power cycle brings it back. Never on
/// the other systems: they list no device they could not read, and the
/// window's advice is for Windows.
pub fn hung_adapter(unreadable: usize, winusb_present: bool, used_before: bool) -> bool {
    cfg!(windows) && unreadable > 0 && !winusb_present && used_before
}

/// A stack of BlueCaster ran on an adapter of this PC at some time (it
/// remembered the controller's HCI version)
pub fn used_before(dir: &Path) -> bool {
    load_caps(dir).values().any(|c| c.hci_version.is_some())
}

/// Vendor-class (FF/01/01) controllers v1's WinUSB transport knew built in
/// (BTstack's list): they do not identify as Bluetooth class
const BUILTIN_VENDOR_CLASS: &[(u16, u16)] = &[
    (0x0A5C, 0x21E8), // BCM20702A0, DeLOCK Bluetooth 4.0
    (0x0B05, 0x17CB), // BCM20702A0, ASUS BT400
    (0x0A5C, 0x22BE), // BCM20702B0, generic class 1
    (0x2FE3, 0x0100), // nRF5x Zephyr USB HCI
    (0x2FE3, 0x000B),
];

/// VID:PIDs the USB transport opens besides Bluetooth-class devices (bt-host
/// adds BTstack's Realtek table, CSR and Intel): v1's built-in vendor-class
/// list, the OEM adapters with a Realtek chip, the adapters of Broadcom's
/// Windows driver (bt_chips::broadcom), and the WinUSB adapters whose
/// interface 0 was found to be vendor-class Bluetooth with the HCI pipes.
/// Without the IDs network adapters have, too: those go by the class.
pub fn usb_known_ids(vendor_class: &[(u16, u16)]) -> Vec<(u16, u16)> {
    let mut ids: Vec<(u16, u16)> = BUILTIN_VENDOR_CLASS.to_vec();
    ids.extend(chips::OEM_TABLE.iter().map(|m| (m.vid, m.pid)).filter(|&(vid, pid)| !chips::also_network(vid, pid)));
    // The adapters of Broadcom's Windows driver, some of them vendor-class
    let broadcom = bt_chips::broadcom::ADAPTERS.iter().map(|a| (a.0, a.1));
    for id in broadcom.chain(vendor_class.iter().copied()) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// The firmware of Realtek's Windows driver that stands in for the firmware
/// folder's `fw_stem` ("rtl8761bu_fw", ".bin" allowed) where the driver on
/// this PC has the chip's in a format BTstack's download reads (issue #86).
/// No config file is needed with it.
pub fn realtek_driver_firmware(fw_stem: &str) -> Option<std::path::PathBuf> {
    bt_chips::realtek_btnic::driver_firmware(fw_stem.strip_suffix(".bin").unwrap_or(fw_stem))
}

/// The same, from the driver package whose INF names the
/// adapter's USB VID:PID ([`bt_chips::realtek_btnic::own_driver_firmware`])
pub fn realtek_own_driver_firmware(fw_stem: &str, vid: u16, pid: u16) -> Option<std::path::PathBuf> {
    bt_chips::realtek_btnic::own_driver_firmware(fw_stem.strip_suffix(".bin").unwrap_or(fw_stem), vid, pid)
}

/// The USB ID of the adapter a firmware loader of `config` runs for, in the
/// order bt_host starts them: the first free one of that loader's vendor
fn firmware_adapter(config: &HostConfig, detected: &[&Adapter]) -> Option<(u16, u16)> {
    let ar30xx = |a: &Adapter| chips::QUALCOMM_AR30XX.contains(&(a.device.vid, a.device.pid));
    let first = |test: &dyn Fn(&Adapter) -> bool| {
        detected.iter().find(|a| !a.device.in_use() && test(a)).map(|a| (a.device.vid, a.device.pid))
    };
    if config.intel_loader {
        first(&|a| a.vendor == ChipVendor::Intel)
    } else if config.mediatek_loader {
        first(&|a| a.vendor == ChipVendor::MediaTek)
    } else if config.qualcomm_loader {
        first(&|a| a.vendor == ChipVendor::Qualcomm && !ar30xx(a))
    } else if config.atheros_loader {
        first(&|a| a.vendor == ChipVendor::Qualcomm && ar30xx(a))
    } else if config.realtek_driver_chip.is_some() {
        config.realtek_driver_chip
    } else {
        config.broadcom_ids.first().copied()
    }
}

/// The first free Realtek adapter whose chip needs firmware that Realtek's
/// Windows driver is not the only one to have
fn realtek_adapter(detected: &[&Adapter]) -> Option<(u16, u16)> {
    let built_in = |id: (u16, u16)| chips::realtek_other_chip(id.0, id.1).is_some_and(|c| c.built_in_firmware);
    detected
        .iter()
        .filter(|a| a.vendor == ChipVendor::Realtek && a.realtek_driver_chip().is_none() && !a.device.in_use())
        .map(|a| (a.device.vid, a.device.pid))
        .find(|id| !built_in(*id))
}

/// A stack can open the adapter: it is on WinUSB, or on BlueCaster's own
/// driver while that is turned on (Settings::own_driver, developer mode).
/// One on the own driver while it is off stays listed, bound to
/// BlueCaster: the Adapters page offers its restore, and a start that
/// finds only it says why (adapter_health).
/// Nor can a stack open one that neither way of this system reaches
/// (adapter_way), and none may open a network adapter that was given WinUSB.
pub fn usable(a: &Adapter, own_driver: bool) -> bool {
    if matches!(a.way, Some(Way::Refused(_))) {
        return false;
    }
    if not_bluetooth(&a.device) {
        return false;
    }
    match a.device.driver_kind {
        DriverKind::WinUsb => true,
        DriverKind::OwnDriver => own_driver,
        _ => false,
    }
}

/// How a stack reaches an adapter of this driver: through the link of the
/// method it is bound by
pub fn link_of(kind: DriverKind) -> LinkMethod {
    match kind {
        DriverKind::OwnDriver => LinkMethod::Driver,
        _ => LinkMethod::WinUsb,
    }
}

/// The link a stack opens its adapter with: the chosen (or named) adapter's;
/// with none chosen WinUSB while an adapter is on it (as before the own
/// driver existed), else the own driver's when an adapter is on that
fn pick_link(chosen: Option<&Adapter>, usable: &[&Adapter]) -> LinkMethod {
    if let Some(a) = chosen {
        return link_of(a.device.driver_kind);
    }
    if usable.iter().any(|a| a.device.driver_kind == DriverKind::WinUsb) {
        LinkMethod::WinUsb
    } else if usable.iter().any(|a| a.device.driver_kind == DriverKind::OwnDriver) {
        LinkMethod::Driver
    } else {
        LinkMethod::WinUsb
    }
}

/// The adapter of `id` (Settings::adapter_id, any case) among those a stack
/// can open, if no other program has it; None for an empty `id`
fn chosen_adapter<'a>(winusb: &[&'a Adapter], id: &str) -> Option<&'a Adapter> {
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    winusb.iter().copied().find(|a| a.device.instance_id.eq_ignore_ascii_case(id) && !a.device.in_use())
}

/// The adapter the transport was told to open (`-u` on the command line: an
/// instance ID, or a VID:PID for the first such adapter), as
/// [`chosen_adapter`] finds the settings' one. The outer None: none was
/// named
fn named_adapter<'a>(
    winusb: &[&'a Adapter],
    instance_id: Option<&str>,
    vid_pid: Option<(u16, u16)>,
) -> Option<Option<&'a Adapter>> {
    if let Some(id) = instance_id {
        return Some(chosen_adapter(winusb, id));
    }
    let vid_pid = vid_pid?;
    Some(winusb.iter().copied().find(|a| (a.device.vid, a.device.pid) == vid_pid && !a.device.in_use()))
}

/// The adapter `id` (Settings::adapter_id's form) is on WinUSB (or the own
/// driver, [`usable`]) and free, or none is chosen: a stack started now
/// opens that one, not the first adapter found
pub fn chosen_present(id: &str, filter: bool, own_driver: bool) -> bool {
    if id.trim().is_empty() {
        return true;
    }
    let present = adapters(false, filter);
    let winusb: Vec<&Adapter> = present.iter().filter(|a| usable(a, own_driver)).collect();
    chosen_adapter(&winusb, id).is_some()
}

/// A stack started now finds its adapter: `id` is on WinUSB (or the own
/// driver, [`usable`]) and no program has it open. `id`:
/// Settings::adapter_id's form, the shared radio's "VID:PID", or empty for
/// any adapter.
pub fn free_winusb_present(id: &str, filter: bool, own_driver: bool) -> bool {
    let present = adapters(false, filter);
    let mut free = present.iter().filter(|a| usable(a, own_driver) && !a.device.in_use());
    let id = id.trim();
    if id.is_empty() {
        return free.next().is_some();
    }
    match vid_pid(id) {
        Some(ids) => free.any(|a| (a.device.vid, a.device.pid) == ids),
        None => free.any(|a| a.device.instance_id.eq_ignore_ascii_case(id)),
    }
}

/// The link to open the adapter of `instance_id` with, when it is named
/// after [`configure`] ran (a chip tool's adapter): the own driver's while
/// that is on and the adapter is on it, else WinUSB's (an adapter on the own
/// driver then fails to open, and the start says why)
pub fn link_for_instance(instance_id: &str, filter: bool, own_driver: bool) -> LinkMethod {
    let id = instance_id.trim();
    let on_own = adapters(false, filter)
        .iter()
        .any(|a| a.device.driver_kind == DriverKind::OwnDriver && a.device.instance_id.eq_ignore_ascii_case(id));
    if on_own && own_driver { LinkMethod::Driver } else { LinkMethod::WinUsb }
}

/// The link the shared radio opens its adapter (`id`, "VID:PID") with, as
/// [`pick_link`] picks a chosen adapter's: see [`shared_radio_link_in`]
pub fn shared_radio_link(id: &str, filter: bool, own_driver: bool) -> Option<LinkMethod> {
    shared_radio_link_in(id, &adapters(false, filter), own_driver)
}

/// The link of the adapter of those USB IDs the shared transport opens: a
/// free one before one in use, one on WinUSB before one on BlueCaster's own
/// driver (two adapters of one model cannot be told apart by their IDs;
/// WinUSB comes first, as before the own driver existed). The own driver
/// counts only while it is on (`own_driver`, [`usable`]). None: every
/// adapter of those IDs is on the own driver while it is off, so the stack
/// runs without sharing. With no such adapter at all (unplugged, or `id`
/// is no "VID:PID"), WinUSB: the shared radio's open then says why.
fn shared_radio_link_in(id: &str, present: &[Adapter], own_driver: bool) -> Option<LinkMethod> {
    let Some(ids) = vid_pid(id.trim()) else { return Some(LinkMethod::WinUsb) };
    let same: Vec<&Adapter> = present.iter().filter(|a| (a.device.vid, a.device.pid) == ids).collect();
    let open_now: Vec<&Adapter> = same.iter().copied().filter(|a| usable(a, own_driver)).collect();
    let chosen =
        open_now.iter().copied().min_by_key(|a| (a.device.in_use(), a.device.driver_kind != DriverKind::WinUsb));
    if chosen.is_none() && same.iter().any(|a| a.device.driver_kind == DriverKind::OwnDriver) {
        return None;
    }
    Some(pick_link(chosen, &open_now))
}

/// "VID:PID" (four hex digits each) as numbers; None for an instance ID
fn vid_pid(id: &str) -> Option<(u16, u16)> {
    let (vid, pid) = id.split_once(':')?;
    let hex = |s: &str| (s.len() == 4).then(|| u16::from_str_radix(s, 16).ok()).flatten();
    Some((hex(vid)?, hex(pid)?))
}

/// The adapter a stack opens first (Settings::adapter_id's form): for a
/// broadcast in developer mode the Auracast adapter when one is set,
/// otherwise the adapter to use
pub fn adapter_for(settings: &Settings, broadcast: bool) -> &str {
    let auracast = settings.auracast_adapter_id.trim();
    if broadcast && settings.debug_mode && !auracast.is_empty() { auracast } else { settings.adapter_id.trim() }
}

/// How long a stack's start waits for a read of the driver packages that
/// runs when an adapter no table knows is present: the first read after
/// Windows started measured 16 s on a cold disk; the start waits rather
/// than leave the adapter unknown
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(180);

/// Fills the chipset part of `config`, and which adapter `transport` opens
/// and how, from the settings and the present adapters
pub fn configure(config: &mut HostConfig, transport: &mut TransportConfig, settings: &Settings, config_dir: &Path) {
    config.afh = Some(Box::new(WifiAfh::default()));
    // The shared radio's adapter: its loader (Intel, MediaTek) prefers the
    // adapter's own driver package, read now (the loader never waits)
    if let TransportConfig::SharedRadio { adapter, link, .. } = &*transport {
        if *link == LinkMethod::Driver {
            tracing::info!("adapter: the shared radio opens its adapter through BlueCaster's own driver");
        }
        config.firmware_adapter = vid_pid(adapter);
        if config.firmware_adapter.is_some() {
            let _ = driver_package::this_pc_within(Duration::from_secs(10));
        }
        return;
    }
    if !matches!(*transport, TransportConfig::Usb(_)) {
        return; // no chipset to set up: virtual, or the system's driver did it
    }
    let auto = chips::is_auto_chip(settings.bt_chip_pid, &settings.bt_chip_fw_stem);
    // The stack is not running yet (start and restart shut the old one
    // down first): the probe reads interface 0 of each WinUSB adapter, as
    // v1 did before opening one, and tells one another program holds
    let mut present = adapters(true, settings.adapter_filter_on());
    // Adapters on BlueCaster's own driver, while it is on: probed through
    // that driver as WinUSB ones are above (whether another program holds
    // one, and a vendor-class interface 0)
    #[cfg(windows)]
    if settings.own_driver() {
        for a in present.iter_mut().filter(|a| a.device.driver_kind == DriverKind::OwnDriver) {
            a.device.probe = Some(hci_transport::usb_link::probe::probe_own_driver(&a.device.instance_id));
        }
    }
    // An adapter no table knows takes the chip its driver package tells
    // before a loader is chosen: the read is waited for here, while the
    // Connect shows the stack starting (the core starts the read when it
    // starts; only the first after Windows started takes long)
    if present.iter().any(|a| a.from_driver.is_none() && a.unknown_to_tables()) {
        if driver_package::reading() {
            tracing::info!("adapter: one no table knows: waiting for the driver packages before the start");
        }
        if let Some(index) = driver_package::this_pc_within(START_WAIT) {
            for a in &mut present {
                from_driver_package(a, &index);
            }
        }
    }
    // With no adapter named on the command line: those other roles have are
    // left to them (a child process knows of none, its adapter is named)
    if let TransportConfig::Usb(sel) = &mut *transport
        && sel.instance_id.is_none()
        && sel.vid_pid.is_none()
    {
        let excluded = |id: &str| sel.excluded.iter().any(|x| x.eq_ignore_ascii_case(id));
        let free: Vec<&str> = present
            .iter()
            .filter(|a| usable(a, settings.own_driver()) && !a.device.in_use())
            .map(|a| a.device.instance_id.as_str())
            .filter(|id| !excluded(id))
            .collect();
        let claimed: Vec<(Role, String)> =
            registry().of_others(Role::MainStack).into_iter().filter(|(_, id)| !excluded(id)).collect();
        for (role, id) in left_to_others(&free, &settings.adapter_id, &claimed) {
            tracing::info!("adapter: one is left to another role ({role:?})");
            sel.excluded.push(id);
        }
    }
    // An adapter of another role (the A2DP sink tool's, developer mode) is
    // not this stack's: its chip counts for nothing here
    let excluded = match &*transport {
        TransportConfig::Usb(sel) => sel.excluded.clone(),
        _ => Vec::new(),
    };
    let usable_now: Vec<&Adapter> = present
        .iter()
        .filter(|a| usable(a, settings.own_driver()))
        .filter(|a| !excluded.iter().any(|x| a.device.instance_id.eq_ignore_ascii_case(x)))
        .collect();
    // The link follows what the adapter is bound to: the chosen (or named)
    // one's, else WinUSB's while an adapter is on it. Only the adapters of
    // that link count below (chip, loaders): the transport opens no other.
    let named_any = match &*transport {
        TransportConfig::Usb(sel) => named_adapter(&usable_now, sel.instance_id.as_deref(), sel.vid_pid),
        _ => None,
    };
    let link = pick_link(named_any.unwrap_or_else(|| chosen_adapter(&usable_now, &settings.adapter_id)), &usable_now);
    let winusb: Vec<&Adapter> = usable_now.iter().copied().filter(|a| link_of(a.device.driver_kind) == link).collect();
    if let TransportConfig::Usb(sel) = &mut *transport {
        sel.link = link;
        if link == LinkMethod::Driver {
            tracing::info!("adapter: opening through BlueCaster's own driver");
            // The own driver runs only adapters BlueCaster bound to it:
            // each is an adapter, whatever class its interface 0 names
            for a in &winusb {
                let id = (a.device.vid, a.device.pid);
                if !sel.known.contains(&id) {
                    sel.known.push(id);
                }
            }
        }
    }
    tracing::debug!(
        "adapter: {} present, {} on the {link:?} link, chip setting pid {:04X} stem {:?} (auto {auto})",
        present.len(),
        winusb.len(),
        settings.bt_chip_pid,
        settings.bt_chip_fw_stem
    );
    if let TransportConfig::Usb(sel) = &mut *transport {
        let vendor_class: Vec<(u16, u16)> = winusb
            .iter()
            .filter(|a| a.device.winusb_bluetooth() == Some(true))
            .map(|a| (a.device.vid, a.device.pid))
            .collect();
        for (vid, pid) in &vendor_class {
            tracing::info!("vendor-class (FF/01/01) adapter {vid:04X}:{pid:04X}: the transport may open it");
        }
        // Adapters whose chip their driver package told
        let from_driver = winusb.iter().filter(|a| a.from_driver.is_some()).map(|a| (a.device.vid, a.device.pid));
        for id in usb_known_ids(&vendor_class).into_iter().chain(from_driver) {
            if !sel.known.contains(&id) {
                sel.known.push(id);
            }
        }
        tracing::debug!("adapter: usb selector {sel:?}");
    }
    // The adapter chosen in the settings, when it is on WinUSB and free: it
    // is opened first, and only its chip counts for the Realtek setup and
    // the vendor firmware loaders (an Intel card beside it on WinUSB would
    // otherwise send the Intel bootloader commands to the chosen one)
    // An adapter named on the command line is the only one the transport
    // opens: the settings' choice counts for nothing then
    let named = match &*transport {
        TransportConfig::Usb(sel) => named_adapter(&winusb, sel.instance_id.as_deref(), sel.vid_pid),
        _ => None,
    };
    let chosen = named.unwrap_or_else(|| chosen_adapter(&winusb, &settings.adapter_id));
    if named.is_none() && !settings.adapter_id.is_empty() && chosen.is_none() {
        // Not its instance ID: that ends in the adapter's serial number or
        // address, and logs are sent to others
        tracing::warn!("adapter: the chosen adapter is not on WinUSB or not free: the first one found is used");
    }
    if let (TransportConfig::Usb(sel), Some(a)) = (&mut *transport, chosen) {
        tracing::info!("adapter: {:04X}:{:04X} (chosen) is opened first", a.device.vid, a.device.pid);
        sel.preferred = Some(a.device.instance_id.clone());
    }
    let detected: Vec<&Adapter> = chosen.map_or_else(|| winusb.clone(), |a| vec![a]);
    // Custom: custom_fw.bin and custom_config.bin, downloaded as the
    // adapter's own chip's files are. BTstack picks the download by the
    // chip's PID and knows no 0xFFFF (issue #808: nothing was loaded).
    let custom = settings.bt_chip_pid == chips::CUSTOM_CHIP_PID;
    let pid = if custom {
        chips::resolve_chip_pid(0, "", detected.iter().map(|a| a.realtek_pid))
    } else {
        chips::resolve_chip_pid(settings.bt_chip_pid, &settings.bt_chip_fw_stem, detected.iter().map(|a| a.realtek_pid))
    };
    if pid != 0 {
        let chip_name = chips::realtek_chip_name(pid);
        // The adapter's own VID:PID when it differs from the PID BTstack is
        // given (a family's other PID, an OEM adapter): "0BDA:4853 -> 0xB85B"
        let usb = winusb
            .iter()
            .find(|a| a.realtek_pid == Some(pid) && (a.device.vid, a.device.pid) != (chips::REALTEK_VID, pid))
            .map(|a| format!("{:04X}:{:04X} -> ", a.device.vid, a.device.pid))
            .unwrap_or_default();
        tracing::info!(
            "chip: {} ({usb}0x{pid:04X}){}",
            chip_name.unwrap_or("unknown"),
            if auto {
                " (auto)"
            } else if custom {
                " with the custom firmware"
            } else {
                ""
            }
        );
        // BlueCaster's own stack asks the chip itself
        if chip_name.is_none() && settings.bt_chip_fw_stem.is_empty() && !crate::stack::own_stack() {
            tracing::warn!(
                "chip 0x{pid:04X} is not in BlueCaster's chip table: choose its firmware on the Adapter screen (Firmware), else no firmware file is checked or prepared for it"
            );
        }
        config.realtek_pid = pid;
        // The transport opens the first WinUSB adapter it can: with another
        // one on WinUSB too (a built-in Intel chosen by mistake), BTstack
        // would bring that one up with this chip's setup, and its quick init
        // read as "firmware not loaded". The adapter of this chip goes first.
        if let TransportConfig::Usb(sel) = &mut *transport
            && chosen.is_none()
            && winusb.len() > 1
            && let Some(a) = winusb.iter().find(|a| a.realtek_pid == Some(pid) && !a.device.in_use())
        {
            tracing::info!(
                "{} adapters on WinUSB: {:04X}:{:04X} (the Realtek chip's) is opened first",
                winusb.len(),
                a.device.vid,
                a.device.pid
            );
            sel.preferred = Some(a.device.instance_id.clone());
        }
    } else if custom {
        tracing::warn!(
            "custom firmware: the adapter is no Realtek chip BlueCaster knows, so custom_fw.bin is not loaded (the adapter runs the firmware it has)"
        );
    } else {
        tracing::info!(
            "no Realtek chip {}, skipping the Realtek chipset init",
            if auto { "detected" } else { "selected" }
        );
    }
    let files_pid = if custom && pid != 0 { chips::CUSTOM_CHIP_PID } else { pid };
    config.realtek_files = chips::firmware_files(files_pid, &settings.bt_chip_fw_stem).map(|(fw, cfg)| {
        let stem = |s: String| s.strip_suffix(".bin").map(str::to_owned).unwrap_or(s);
        (stem(fw), stem(cfg))
    });
    tracing::debug!("adapter: realtek pid {pid:04X}, firmware files {:?}", config.realtek_files);
    // Realtek's Windows driver's firmware first (issue #86), else the
    // firmware folder's; custom firmware: the folder's only
    if pid != 0
        && let Some((fw, cfg)) = &config.realtek_files
    {
        if custom {
            let dir = crate::paths::firmware_dir(config_dir);
            config.realtek_firmware_file = Some(dir.join(format!("{fw}.bin")));
            config.realtek_config_file = Some(dir.join(format!("{cfg}.bin")));
        } else if settings.realtek_custom_firmware {
            tracing::info!("custom firmware: the firmware folder's {fw}");
        } else {
            // The adapter's own driver package first (its
            // vendor's board-tuned firmware), else the newest generic one.
            // The adapter is the one the transport opens first (see above).
            let own = detected
                .iter()
                .find(|a| a.realtek_pid == Some(pid) && !a.device.in_use())
                .and_then(|a| realtek_own_driver_firmware(fw, a.device.vid, a.device.pid));
            config.realtek_firmware_file = own.or_else(|| realtek_driver_firmware(fw));
            // Another chip of BTstack's table: the patch of the adapter's
            // own driver package, by its content, only when the firmware
            // folder has no usable file (a working folder setup stays).
            // Proven on the RTL8761B only: the others in developer mode
            // (Adapters > Developer), else the folder or the download offer
            if config.realtek_firmware_file.is_none()
                && settings.realtek_package_patch(fw)
                && chips::firmware_file_state(&crate::paths::firmware_dir(config_dir).join(format!("{fw}.bin")))
                    != chips::FileState::Ok
                && let Some(a) = detected.iter().find(|a| a.realtek_pid == Some(pid) && !a.device.in_use())
                && let Some(index) = driver_package::this_pc_within(std::time::Duration::from_secs(10))
            {
                config.realtek_firmware_file = bt_chips::realtek_btnic::own_package_patch_by_content(
                    &index.packages(a.device.vid, a.device.pid),
                    fw,
                );
                if let Some(p) = &config.realtek_firmware_file {
                    tracing::info!(
                        "{fw}.bin missing or not usable in the firmware folder: {} of the adapter's own driver package",
                        p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
                    );
                }
            }
            if config.realtek_firmware_file.is_none() {
                tracing::info!("no firmware for this chip in Realtek's Windows driver on this PC: the folder's {fw}");
            }
        }
    }
    if settings.bt_chip_pid != chips::NON_REALTEK_CHIP_PID {
        config.realtek_adapter = realtek_adapter(&detected);
    }
    if pid == 0 {
        // Other vendors: Intel needs its bootloader
        // firmware, Broadcom may take a PatchRAM
        // One held by another program cannot be loaded either (v1 skipped
        // it too)
        config.intel_loader = detected.iter().any(|a| a.vendor == ChipVendor::Intel && !a.device.in_use());
        for a in detected.iter().filter(|a| {
            matches!(a.vendor, ChipVendor::Intel | ChipVendor::MediaTek | ChipVendor::Qualcomm) && a.device.in_use()
        }) {
            tracing::info!(
                "{} adapter {:04X}:{:04X} is in use by another program: no firmware download for it",
                a.vendor.name(),
                a.device.vid,
                a.device.pid
            );
        }
        // MediaTek: only the chips its loader knows, never one in use
        config.mediatek_loader = detected.iter().any(|a| {
            a.vendor == ChipVendor::MediaTek
                && chips::chip_supported(a.vendor, a.device.vid, a.device.pid)
                && !a.device.in_use()
        });
        // Qualcomm: the same; the AR30xx have a loader of their own
        let ar30xx = |a: &Adapter| chips::QUALCOMM_AR30XX.contains(&(a.device.vid, a.device.pid));
        config.qualcomm_loader = detected.iter().any(|a| {
            a.vendor == ChipVendor::Qualcomm
                && !ar30xx(a)
                && chips::chip_supported(a.vendor, a.device.vid, a.device.pid)
                && !a.device.in_use()
        });
        config.atheros_loader =
            detected.iter().any(|a| a.vendor == ChipVendor::Qualcomm && ar30xx(a) && !a.device.in_use());
        // A Realtek chip whose firmware comes from Realtek's Windows driver
        // (the RTL8852BD): the first one present, never one in use
        config.realtek_driver_chip = detected
            .iter()
            .find(|a| a.vendor == ChipVendor::Realtek && a.realtek_driver_chip().is_some() && !a.device.in_use())
            .map(|a| (a.device.vid, a.device.pid));
        config.broadcom_ids = detected
            .iter()
            .filter(|a| a.vendor == ChipVendor::Broadcom)
            .map(|a| (a.device.vid, a.device.pid))
            .collect();
        config.broadcom_marks = Some(std::sync::Arc::new(BroadcomPatchMarks { dir: config_dir.to_path_buf() }));
        // The adapter the loader runs for: its driver packages' files come
        // first. The packages are read now (the loader never waits for them)
        config.firmware_adapter = firmware_adapter(config, &detected);
        if config.firmware_adapter.is_some() {
            let _ = driver_package::this_pc_within(std::time::Duration::from_secs(10));
        }
        tracing::debug!(
            "adapter: intel bootloader download {}, mediatek download {}, qualcomm download {}, atheros download {}, realtek driver chip {:04X?}, broadcom patchram ids {:04X?}",
            config.intel_loader,
            config.mediatek_loader,
            config.qualcomm_loader,
            config.atheros_loader,
            config.realtek_driver_chip,
            config.broadcom_ids
        );
        for a in &detected {
            if !chips::chip_supported(a.vendor, a.device.vid, a.device.pid) {
                tracing::warn!(
                    "{} adapter {:04X}:{:04X}: firmware loading for this chip is not implemented; it may not work",
                    a.vendor.name(),
                    a.device.vid,
                    a.device.pid
                );
            }
        }
    }
}

/// AFH host channel classification from the 2.4 GHz channel this PC's Wi-Fi
/// is connected on ("auto"), and for "blend-*" (developer mode) also from
/// Wi-Fi scans and the controller's map
#[derive(Default)]
struct WifiAfh {
    scans: Arc<Mutex<BlendScans>>,
    /// What blend passed last time (its hysteresis)
    blend_previous: Option<[u8; 10]>,
}

fn connected_24ghz() -> Vec<u8> {
    match crate::os_hooks::os().wifi_survey() {
        Ok(s) => s.connected_channels_24ghz(),
        Err(e) => {
            tracing::debug!("Wi-Fi survey failed: {e}");
            Vec::new()
        }
    }
}

/// A fresh Wi-Fi scan this often while "blend" runs. A scan takes the
/// PC's Wi-Fi off its channel for a moment, so not more often.
const BLEND_SCAN_EVERY: Duration = Duration::from_secs(120);
/// How long a scan waits for the access points to answer
const BLEND_SCAN_WAIT: Duration = Duration::from_secs(4);
/// A scan older than this no longer counts
const BLEND_SCAN_MAX_AGE: Duration = Duration::from_secs(600);
/// The scanning thread stops when "blend" has not asked for this long
const BLEND_SCAN_IDLE: Duration = Duration::from_secs(180);

/// The latest scans for "blend", filled by a thread of their own: a scan
/// waits seconds, and the BTstack thread that classifies must not
#[derive(Default)]
struct BlendScans {
    latest: Option<(Instant, Vec<afh::ApReading>)>,
    asked: Option<Instant>,
    running: bool,
    /// The last scan failure logged (logged once per kind)
    failed: Option<os_api::wifi::ScanError>,
}

/// The latest scan for "blend"; starts the scanning thread when it is not
/// running. Only "blend" (developer mode, chosen by the user) gets here:
/// a scan may meet Windows' location setting.
fn blend_scan(scans: &Arc<Mutex<BlendScans>>) -> Option<Vec<afh::ApReading>> {
    let mut s = scans.lock().unwrap_or_else(|e| e.into_inner());
    s.asked = Some(Instant::now());
    if !s.running {
        s.running = true;
        let scans = Arc::clone(scans);
        let spawned = std::thread::Builder::new().name("afh-scan".into()).spawn(move || blend_scan_loop(&scans));
        if let Err(e) = spawned {
            tracing::warn!("AFH blend: no scanning thread ({e})");
            s.running = false;
        }
    }
    s.latest.as_ref().filter(|(at, _)| at.elapsed() < BLEND_SCAN_MAX_AGE).map(|(_, aps)| aps.clone())
}

fn blend_scan_loop(scans: &Mutex<BlendScans>) {
    tracing::debug!("AFH blend: Wi-Fi scans every {} s", BLEND_SCAN_EVERY.as_secs());
    loop {
        let result = crate::os_hooks::os().wifi_scan_24ghz(BLEND_SCAN_WAIT);
        {
            let mut s = scans.lock().unwrap_or_else(|e| e.into_inner());
            match result {
                Ok(aps) => {
                    tracing::debug!(
                        "AFH blend: scan heard {}",
                        aps.iter().map(|a| format!("ch {} {} dBm", a.channel, a.rssi)).collect::<Vec<_>>().join(", ")
                    );
                    let aps = aps.iter().map(|a| afh::ApReading { channel: a.channel, rssi: a.rssi }).collect();
                    s.latest = Some((Instant::now(), aps));
                    s.failed = None;
                }
                Err(e) => {
                    if s.failed != Some(e) {
                        tracing::info!("AFH blend: no Wi-Fi scan ({e:?}), the controller's map alone decides");
                    }
                    s.failed = Some(e);
                    s.latest = None;
                }
            }
        }
        std::thread::sleep(BLEND_SCAN_EVERY);
        let mut s = scans.lock().unwrap_or_else(|e| e.into_inner());
        if s.asked.is_none_or(|t| t.elapsed() > BLEND_SCAN_IDLE) {
            tracing::debug!("AFH blend: Wi-Fi scans stopped");
            s.running = false;
            s.latest = None;
            return;
        }
    }
}

impl AfhSource for WifiAfh {
    fn classify(&mut self, policy: &str, controller: &afh::ControllerHistory) -> Option<AfhClassification> {
        let c = match afh::Policy::parse(policy) {
            afh::Policy::Blend(strictness) => {
                let connected = connected_24ghz();
                let aps = blend_scan(&self.scans);
                let c = afh::blend(&afh::BlendInput {
                    strictness,
                    connected: &connected,
                    aps: aps.as_deref(),
                    controller,
                    previous: self.blend_previous.as_ref(),
                });
                self.blend_previous = c.passed.then_some(c.map);
                c
            }
            _ => {
                self.blend_previous = None;
                afh::classify(policy, connected_24ghz)
            }
        };
        tracing::debug!(
            "afh: policy {policy:?}: passed {}, usable {}, avoided Wi-Fi {:?}",
            c.passed,
            c.usable,
            c.avoided_wifi
        );
        c.passed.then(|| AfhClassification {
            map: c.map,
            usable: c.usable as u32,
            avoided: afh::describe(&c.avoided_wifi),
        })
    }
}

// ---- What BlueCaster learnt about an adapter (adapter_caps.json) ----
//
// One map, three kinds of key:
// - a Bluetooth address ("E8:48:B8:C8:20:00"): that very adapter
// - a USB device instance ID: the address of the adapter plugged in there
//   (`address` only). Two adapters of one model without a USB serial number
//   differ in nothing else Windows tells (issue #786).
// - "VVVV:PPPP": the model. What an adapter shows while its address is not
//   known, and the Broadcom loader's mark.
// An adapter that is no USB device has no model to go by: its place in the
// system ("HCI\SERIAL0-0", its instance ID) has these values as well
// ([`Which::model_key`]).

/// The key versions before had for every adapter that is no USB device. Its
/// values can be any of theirs, so they are left out as the file is read.
const NO_MODEL: &str = "0000:0000";

/// The adapter that remembered values are about
#[derive(Debug, Clone, Copy)]
pub struct Which<'a> {
    pub vid: u16,
    pub pid: u16,
    pub instance_id: &'a str,
}

impl<'a> Which<'a> {
    pub fn of(d: &'a UsbDevice) -> Which<'a> {
        Which { vid: d.vid, pid: d.pid, instance_id: &d.instance_id }
    }

    /// The key of what all adapters of its model share: its USB ID. An
    /// adapter that is no USB device shares nothing: its place (empty when
    /// that is not known).
    pub fn model_key(&self) -> String {
        ipc::usb_id(self.vid, self.pid).unwrap_or_else(|| place_key(self.instance_id))
    }

    /// For the log, which never has an instance ID
    fn shown(&self) -> String {
        ipc::usb_id(self.vid, self.pid).unwrap_or_else(|| "no USB device".into())
    }
}

/// Writes adapter_caps.json (in `adapters\`)
fn write_caps(dir: &Path, caps: &BTreeMap<String, AdapterCaps>) {
    let text = serde_json::to_string_pretty(caps).unwrap_or_default();
    let path = crate::paths::adapter_caps_file(dir);
    if let Err(e) = std::fs::create_dir_all(crate::paths::adapters_dir(dir)).and_then(|()| std::fs::write(&path, text))
    {
        tracing::warn!("cannot write {}: {e}", path.display());
    }
}

/// What BlueCaster learnt about an adapter when a stack ran on it
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct AdapterCaps {
    /// LE Audio's isochronous channels (issue #86)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    le_audio: Option<bool>,
    /// Under an instance ID: the Bluetooth address of the adapter there. Under a VID:PID: the address versions before issue #786 kept
    /// for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    address: Option<String>,
    /// Under an instance ID that names a port (Linux, macOS): the serial
    /// number of the adapter there ([`serial_key`])
    #[serde(default, skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
    /// The HCI version the controller reports (Bluetooth core version)
    /// under a stack of BlueCaster, with the firmware it loaded
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hci_version: Option<u8>,
    /// The HCI version Windows' Bluetooth read, with the firmware its
    /// driver loaded (issue #427: a Realtek driver's may be newer)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows_hci_version: Option<u8>,
    /// Device Manager's name while Windows' Bluetooth ran it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows_name: Option<String>,
    /// The Bluetooth SIG company ID the controller reports (its chip's
    /// maker), as Windows' Bluetooth or a stack of BlueCaster read it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    company: Option<u16>,
    /// The app version Broadcom's patch failed with on it (bt-host's
    /// broadcom loader): while it is this app's, the ROM runs
    #[serde(default, skip_serializing_if = "Option::is_none")]
    broadcom_patch_failed: Option<String>,
    /// The firmware BlueCaster's loader last read from the vendor's Windows
    /// driver for it (the Adapters page, issue #86)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    driver_firmware: Option<ipc::DriverFirmware>,
}

/// The failed-patch marks of bt-host's Broadcom loader, in
/// adapter_caps.json (per VID:PID, with the app version)
pub struct BroadcomPatchMarks {
    pub dir: std::path::PathBuf,
}

impl bt_chips::broadcom::PatchMarks for BroadcomPatchMarks {
    fn failed_with(&self, vid: u16, pid: u16) -> Option<String> {
        load_caps(&self.dir).get(&caps_key(vid, pid)).and_then(|c| c.broadcom_patch_failed.clone())
    }

    fn set_failed(&self, vid: u16, pid: u16, version: Option<&str>) {
        let mut caps = load_caps(&self.dir);
        let entry = caps.entry(caps_key(vid, pid)).or_default();
        if entry.broadcom_patch_failed.as_deref() == version {
            return;
        }
        entry.broadcom_patch_failed = version.map(str::to_owned);
        tracing::debug!(
            "adapter caps: {} Broadcom patch failed {version:?}, saving adapter_caps.json",
            caps_key(vid, pid)
        );
        write_caps(&self.dir, &caps);
    }
}

fn caps_key(vid: u16, pid: u16) -> String {
    format!("{vid:04X}:{pid:04X}")
}

/// The key of a USB device instance ID (Windows compares them without case)
fn place_key(instance_id: &str) -> String {
    instance_id.trim().to_ascii_uppercase()
}

/// The key of a Bluetooth address
fn address_key(address: &str) -> String {
    address.trim().to_ascii_uppercase()
}

fn load_caps(dir: &Path) -> BTreeMap<String, AdapterCaps> {
    let mut caps: BTreeMap<String, AdapterCaps> = std::fs::read_to_string(crate::paths::adapter_caps_file(dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    caps.remove(NO_MODEL);
    caps
}

/// What is remembered about one adapter ([`Known::of`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Remembered {
    /// Its own Bluetooth address, as a stack running on it, Windows'
    /// Bluetooth or [`read_free_addresses`] read it
    pub address: Option<String>,
    /// LE Audio's isochronous channels, as a stack found out; None if none
    /// ran on it yet
    pub le_audio: Option<bool>,
    /// The HCI version its controller reported to a stack of BlueCaster
    pub hci_version: Option<u8>,
    /// The HCI version Windows' Bluetooth read when it last ran the adapter
    pub windows_hci_version: Option<u8>,
    /// Device Manager's name for its radio when Windows' Bluetooth last ran it
    pub windows_name: Option<String>,
    /// The company ID its controller reported (its chip's maker)
    pub company: Option<u16>,
    /// The firmware BlueCaster's loader last read from the vendor's Windows
    /// driver for it
    pub driver_firmware: Option<ipc::DriverFirmware>,
}

/// adapter_caps.json as read once, for a whole adapter list
pub struct Known {
    caps: BTreeMap<String, AdapterCaps>,
}

impl Known {
    pub fn load(dir: &Path) -> Known {
        Known { caps: load_caps(dir) }
    }

    /// What is remembered about the adapter: its own values once its address
    /// is known, else its model's. `alone`: no other present adapter has its
    /// VID:PID, so the address an earlier version kept for the model is its
    /// own.
    pub fn of(&self, a: Which, alone: bool) -> Remembered {
        let address = self
            .caps
            .get(&place_key(a.instance_id))
            .and_then(|c| c.address.clone())
            .or_else(|| self.caps.get(&a.model_key()).filter(|_| alone).and_then(|c| c.address.clone()));
        self.with_address(a, address)
    }

    /// The same for an adapter whose address was read just now
    pub fn with_address(&self, a: Which, address: Option<String>) -> Remembered {
        let model = self.caps.get(&a.model_key());
        let own = address.as_deref().and_then(|a| self.caps.get(&address_key(a)));
        fn pick<T>(
            own: Option<&AdapterCaps>,
            model: Option<&AdapterCaps>,
            f: impl Fn(&AdapterCaps) -> Option<T>,
        ) -> Option<T> {
            own.and_then(&f).or_else(|| model.and_then(&f))
        }
        Remembered {
            le_audio: pick(own, model, |c| c.le_audio),
            hci_version: pick(own, model, |c| c.hci_version),
            windows_hci_version: pick(own, model, |c| c.windows_hci_version),
            windows_name: pick(own, model, |c| c.windows_name.clone()),
            company: pick(own, model, |c| c.company),
            driver_firmware: pick(own, model, |c| c.driver_firmware.clone()),
            address,
        }
    }
}

/// Remembers the adapter's address. The address an earlier version kept for
/// the whole model goes: it was the last adapter's a stack ran on, whichever
/// that was. The place the adapter had before, if it is another.
pub fn save_address(dir: &Path, a: Which, address: &str) -> Option<String> {
    let mut caps = load_caps(dir);
    let (place, address) = (place_key(a.instance_id), address_key(address));
    let before = caps.clone();
    // Plugged in elsewhere before: it is here now
    let mut from = None;
    for (key, c) in caps.iter_mut() {
        if *key != place && key.contains('\\') && c.address.as_deref() == Some(address.as_str()) {
            *c = AdapterCaps::default();
            from = Some(key.clone());
        }
    }
    caps.retain(|key, c| !(key.contains('\\') && *c == AdapterCaps::default()));
    let model = a.model_key();
    let here = caps.entry(place.clone()).or_default();
    // Another adapter than before: what the place kept was that one's
    if here.address.as_ref().is_some_and(|old| *old != address) {
        *here = AdapterCaps::default();
    }
    here.address = Some(address);
    if model != place
        && let Some(model) = caps.get_mut(&model)
    {
        model.address = None;
    }
    if caps == before {
        return None;
    }
    tracing::debug!("adapter caps: {} address read, saving adapter_caps.json", a.shown());
    write_caps(dir, &caps);
    from
}

/// A serial number as adapter_caps.json has it: in the form of Windows'
/// instance IDs, whose last part the diagnostics mask
fn serial_key(d: &UsbDevice, serial: &str) -> String {
    place_key(&format!(r"USB\VID_{:04X}&PID_{:04X}\{serial}", d.vid, d.pid))
}

/// A serial number many adapters have: the default a maker left in, like
/// Realtek's 00E04C000001, or one digit over and over
fn generic_serial(serial: &str) -> bool {
    let s = serial.trim().to_ascii_uppercase();
    s.starts_with("00E04C0000") || s.bytes().all(|b| Some(b) == s.bytes().next())
}

/// The instance ID of an adapter without its last part: its model
fn model_of(instance_id: &str) -> &str {
    instance_id.rsplit_once('\\').map_or("", |(model, _)| model)
}

/// Where the instance IDs name the port an adapter is on (Linux, macOS):
/// remembers the serial number of each present one, and finds the `saved`
/// ones that are on another port now. An adapter is the saved one when it
/// is of the same model and has the Bluetooth address remembered for the
/// saved port, and no other present one has. Only with no address
/// remembered its serial number tells it, unless it is a [`generic_serial`].
/// (from, to).
///
/// The system may tell the address of an adapter no stack ran on at its new
/// port (Linux). Call this before [`save_address`] gets that one: it forgets
/// the port the adapter was on.
pub fn follow_ports(
    dir: &Path,
    saved: &[&str],
    present: &[Adapter],
    serials: &[(String, String)],
) -> Vec<(String, String)> {
    // Asking takes a moment: only for one that is not where it was
    let there = |id: &str| present.iter().any(|a| place_key(&a.device.instance_id) == place_key(id));
    let moved = saved.iter().any(|id| !id.is_empty() && !there(id));
    let radios = if moved { crate::os_hooks::os().radios() } else { Vec::new() };
    follow_ports_told(dir, saved, present, serials, &radios)
}

/// [`follow_ports`]; `radios`: the system's own Bluetooth
fn follow_ports_told(
    dir: &Path,
    saved: &[&str],
    present: &[Adapter],
    serials: &[(String, String)],
    radios: &[os_api::radios::WindowsRadio],
) -> Vec<(String, String)> {
    let mut caps = load_caps(dir);
    let before = caps.clone();
    let usb: Vec<(&Adapter, String, Option<String>)> = present
        .iter()
        .filter(|a| ipc::usb_id(a.device.vid, a.device.pid).is_some())
        .map(|a| {
            let serial = serials.iter().find(|(id, s)| *id == a.device.instance_id && !generic_serial(s));
            (a, place_key(&a.device.instance_id), serial.map(|(_, s)| serial_key(&a.device, s)))
        })
        .collect();
    for (_, place, serial) in &usb {
        // Two with one number: it tells neither
        let own = serial.as_ref().filter(|s| usb.iter().filter(|(_, _, o)| o.as_ref() == Some(*s)).count() == 1);
        let here = caps.entry(place.clone()).or_default();
        // Another adapter than before: what the place kept was that one's
        if own.is_some() && here.serial.is_some() && here.serial.as_ref() != own {
            *here = AdapterCaps::default();
        }
        here.serial = own.cloned();
    }
    let mut moved = Vec::new();
    for id in saved.iter().map(|id| place_key(id)) {
        let taken = |place: &String| saved.iter().any(|s| place_key(s) == *place);
        if id.is_empty() || usb.iter().any(|(_, place, _)| *place == id) || moved.iter().any(|(from, _)| *from == id) {
            continue;
        }
        let Some(old) = caps.get(&id) else { continue };
        let same = |(a, place, _): &&(&Adapter, String, Option<String>)| {
            if model_of(place) != model_of(&id) || taken(place) {
                return false;
            }
            let here = &caps[place];
            // What the place kept may be an earlier adapter's
            let now =
                || radios.iter().find(|r| r.on_device(&a.device.instance_id))?.address.as_deref().map(address_key);
            let Some(address) = &old.address else { return old.serial.is_some() && old.serial == here.serial };
            // Some adapters have their address as the serial number
            let told = || here.serial.as_deref().and_then(|s| serial_address(a.vendor, s)).map(|t| address_key(&t));
            now().or_else(|| here.address.clone()).or_else(told).as_ref() == Some(address)
        };
        let mut found = usb.iter().filter(same);
        if let (Some((a, ..)), None) = (found.next(), found.next()) {
            moved.push((id, a.device.instance_id.clone()));
        }
    }
    for (from, _) in &moved {
        if let Some(c) = caps.get_mut(from) {
            c.serial = None;
        }
    }
    caps.retain(|key, c| !(key.contains('\\') && *c == AdapterCaps::default()));
    if caps != before {
        write_caps(dir, &caps);
    }
    moved
}

/// Changes what is remembered about an adapter: its own entry when its
/// `address` is known, and its model's (what an adapter of this VID:PID
/// shows before its address is read)
fn update(dir: &Path, a: Which, address: Option<&str>, what: &str, change: impl Fn(&mut AdapterCaps)) {
    let mut caps = load_caps(dir);
    let before = caps.clone();
    for key in std::iter::once(a.model_key()).chain(address.map(address_key)).filter(|k| !k.is_empty()) {
        let mut c = caps.get(&key).cloned().unwrap_or_default();
        change(&mut c);
        // Nothing learnt: no entry for it
        if c != AdapterCaps::default() || caps.contains_key(&key) {
            caps.insert(key, c);
        }
    }
    if caps == before {
        return;
    }
    tracing::debug!("adapter caps: {} {what}, saving adapter_caps.json", a.shown());
    write_caps(dir, &caps);
}

/// Remembers what a stack found out about the adapter's LE Audio
pub fn save_le_audio(dir: &Path, a: Which, address: Option<&str>, capable: bool) {
    update(dir, a, address, &format!("LE Audio {capable}"), |c| c.le_audio = Some(capable));
}

/// Remembers the controller's HCI version, as a stack of BlueCaster running
/// on it read it
pub fn save_hci_version(dir: &Path, a: Which, address: Option<&str>, version: u8) {
    update(dir, a, address, &format!("HCI version {version}"), |c| c.hci_version = Some(version));
}

/// Remembers the controller's company ID
pub fn save_company(dir: &Path, a: Which, address: Option<&str>, company: u16) {
    update(dir, a, address, &format!("company 0x{company:04X}"), |c| c.company = Some(company));
}

/// Remembers the firmware a stack's loader read for the adapter: from the
/// vendor's driver, or none once it read the firmware folder's. A loader
/// that read nothing (the firmware runs already) leaves it as it was.
pub fn save_loaded_firmware(
    dir: &Path,
    a: Which,
    address: Option<&str>,
    loaded: &bt_chips::driver_files::LoadedFirmware,
) {
    let firmware = if !loaded.driver_files.is_empty() {
        Some(ipc::DriverFirmware {
            files: loaded.driver_files.clone(),
            version: loaded.driver_version.clone(),
            package: loaded.driver_package.clone(),
        })
    } else if loaded.folder {
        None
    } else {
        return;
    };
    let what = format!("driver firmware {:?}", firmware.as_ref().map(|f| (&f.files, &f.version)));
    update(dir, a, address, &what, |c| c.driver_firmware = firmware.clone());
}

/// What Windows' Bluetooth tells about the adapter while it runs it: its
/// name and the version of the firmware Windows' driver loaded (kept apart
/// from BlueCaster's own). The address goes to [`save_address`].
pub fn save_windows_radio(dir: &Path, a: Which, address: Option<&str>, name: &str, hci_version: Option<u8>) {
    update(dir, a, address, "Windows radio", |c| {
        if !name.is_empty() {
            c.windows_name = Some(name.to_owned());
        }
        if hci_version.is_some() {
            c.windows_hci_version = hci_version;
        }
    });
}

// ---- The address of an adapter no stack has open (issue #786) ----

/// Held while a stack opens its adapter, and while
/// [`read_free_addresses`] has one open: a stack never finds its adapter
/// taken for that moment
static OPENING: Mutex<()> = Mutex::new(());

/// See [`OPENING`]: for the whole start of a stack on a USB adapter
pub fn opening() -> std::sync::MutexGuard<'static, ()> {
    OPENING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The adapters (instance ID, in capitals) asked for their address since
/// they were plugged in
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// How long an adapter has to answer; one that runs answers in a few ms
const ADDRESS_ANSWER: Duration = Duration::from_millis(300);

/// A chip that answers with its own address as it is plugged in: its
/// firmware is in ROM. One a loader of BlueCaster or its Windows driver
/// brings up first may answer with another address, or not at all.
fn answers_from_rom(a: &Adapter, company: Option<u16>) -> bool {
    let vendor = chips::vendor_with_company(a.vendor, company);
    a.realtek_pid.is_none()
        && matches!(vendor, ChipVendor::Unknown | ChipVendor::Csr | ChipVendor::Barrot | ChipVendor::Actions)
}

/// The address of an adapter on BlueCaster's own driver, asked through it
#[cfg(windows)]
fn own_driver_address(instance_id: &str) -> Result<[u8; 6], String> {
    hci_transport::usb_link::probe::read_bd_addr_own_driver(instance_id, ADDRESS_ANSWER)
}

/// The own driver is a Windows driver: no adapter is on it elsewhere
#[cfg(not(windows))]
fn own_driver_address(_instance_id: &str) -> Result<[u8; 6], String> {
    Err(hci_transport::usb_link::Unavailable::NotSupported.to_string())
}

/// Asks each adapter on WinUSB (or the own driver) that nothing has open for its Bluetooth
/// address, once after it appeared, and remembers the address for its USB
/// device: two adapters of one model then show their own (issue #786).
/// `busy`: the adapters a stack has open (instance IDs); `own_driver`:
/// Settings::own_driver (adapters on it are asked only while it is on).
/// Left for the next call while a stack is starting.
pub fn read_free_addresses(dir: &Path, present: &[Adapter], busy: &[String], own_driver: bool) {
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|id| present.iter().any(|a| place_key(&a.device.instance_id) == *id));
    let known = Known::load(dir);
    let free: Vec<&Adapter> = present
        .iter()
        .filter(|a| match a.device.driver_kind {
            DriverKind::WinUsb => !a.device.device_path.is_empty(),
            // Through the driver's own device interface
            DriverKind::OwnDriver => own_driver,
            _ => false,
        })
        .filter(|a| !asked.contains(&place_key(&a.device.instance_id)))
        .filter(|a| !busy.iter().any(|b| b.eq_ignore_ascii_case(&a.device.instance_id)))
        .filter(|a| {
            let model = known.with_address(Which::of(&a.device), None);
            answers_from_rom(a, model.company)
        })
        .collect();
    if free.is_empty() {
        return;
    }
    let Ok(_opening) = OPENING.try_lock() else {
        tracing::debug!("adapter: a stack is starting, {} address(es) read later", free.len());
        return;
    };
    for a in free {
        let (vid, pid) = (a.device.vid, a.device.pid);
        let read = if a.device.driver_kind == DriverKind::OwnDriver {
            own_driver_address(&a.device.instance_id)
        } else {
            crate::os_hooks::os().read_bd_addr(&a.device.device_path, ADDRESS_ANSWER)
        };
        match read {
            Ok(address) => {
                // Never the address itself: logs are sent to others
                tracing::info!("adapter: {vid:04X}:{pid:04X} is not in use, its address was read");
                save_address(dir, Which::of(&a.device), &bt_api::addr_str(&address));
            }
            // Another program has it: asked again later
            Err(e) if e.starts_with("open failed") => {
                tracing::debug!("adapter: {vid:04X}:{pid:04X} address not read: {e}");
                continue;
            }
            Err(e) => tracing::info!("adapter: {vid:04X}:{pid:04X} address not read: {e}"),
        }
        asked.push(place_key(&a.device.instance_id));
    }
}

// The HCI version the Adapters screen shows: the one of the firmware that
/// runs the adapter. On WinUSB that is what BlueCaster's stack read after
/// loading its firmware; under Windows' Bluetooth what Windows reads now.
/// `radio` is Windows' radio of the device, or what Windows stored on the
/// device node (issue #427: it stays after the move to WinUSB, with the
/// version of the firmware Windows' driver had loaded).
pub fn shown_hci_version(winusb: bool, radio: Option<u8>, ours: Option<u8>, windows_saved: Option<u8>) -> Option<u8> {
    if winusb { ours.or(radio).or(windows_saved) } else { radio.or(windows_saved).or(ours) }
}

/// The Bluetooth address a Realtek adapter reports as its USB serial number
/// ("E848B8C82000" on a UB500 whose controller answers E8:48:B8:C8:20:00),
/// from the device's instance ID (`USB\VID_2357&PID_0604\E848B8C82000`).
/// Windows tells it whatever the driver and whether its Bluetooth runs the
/// adapter (a second radio it does not use answers no IOCTL and stores no
/// radio properties: issue #86). None for another vendor, or a device with
/// no serial (Windows then makes up an ID with `&`s) or another kind of one.
pub fn serial_address(vendor: ChipVendor, instance_id: &str) -> Option<String> {
    if vendor != ChipVendor::Realtek {
        return None;
    }
    let serial = instance_id.rsplit('\\').next()?;
    if serial.len() != 12 || !serial.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let addr = u64::from_str_radix(serial, 16).ok()?;
    if addr == 0 || addr == 0xFFFF_FFFF_FFFF {
        return None;
    }
    Some(os_api::radios::format_address(addr))
}

/// The Bluetooth core specification of an HCI version ("5.3" for 12);
/// None for one the table does not know
pub fn bt_core_version(hci_version: u8) -> Option<&'static str> {
    const VERSIONS: [&str; 16] = [
        "1.0b", "1.1", "1.2", "2.0", "2.1", "3.0", "4.0", "4.1", "4.2", "5.0", "5.1", "5.2", "5.3", "5.4", "6.0", "6.1",
    ];
    VERSIONS.get(hci_version as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use driver_info::DriverInfo;
    use driver_info::usb::InterfaceProbe;

    fn device(vid: u16, pid: u16, probe: Option<Result<InterfaceProbe, String>>) -> UsbDevice {
        UsbDevice {
            instance_id: format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\1"),
            device_path: String::new(),
            vid,
            pid,
            name: String::new(),
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: Vec::new(),
            compatible_ids: Vec::new(),
            usb_class: None,
            function_classes: Vec::new(),
            driver: DriverInfo::default(),
            driver_kind: DriverKind::WinUsb,
            problem_code: None,
            probe,
            status: Default::default(),
            functions: Vec::new(),
        }
    }

    /// Adapters no table knows take the chip their driver package tells;
    /// those a table knows, and Realtek's VID with another vendor's
    /// package, keep theirs
    #[test]
    fn the_driver_package_tells_only_unknown_ids() {
        let windows = std::env::temp_dir().join(format!("bc-adapter-drvpkg-{}", std::process::id()));
        let store = windows.join("System32").join("DriverStore").join("FileRepository");
        let package = |dir: &str, ids: &[&str], service: &str, file: &str| {
            let d = store.join(dir);
            std::fs::create_dir_all(&d).unwrap();
            let models: String = ids.iter().map(|id| format!("%D% = Inst, USB\\{id}\r\n")).collect();
            let inf = format!(
                "[Version]\r\nClass=Bluetooth\r\nProvider=OEM\r\nDriverVer=01/01/2025,1.2.3.4\r\n\
                 [Manufacturer]\r\nOEM=M,NTamd64,NTarm64\r\n[M.NTamd64]\r\n{models}[M.NTarm64]\r\n{models}\
                 [Inst.NT]\r\nCopyFiles=@{file}\r\n[Inst.NT.Services]\r\nAddService={service},,S\r\n"
            );
            std::fs::write(d.join("oem.inf"), inf).unwrap();
        };
        package(
            "rtk.inf_amd64_1",
            &["VID_1234&PID_0001", "VID_2357&PID_0604"],
            "RtkBtFilter",
            "rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new.dat",
        );
        package("btnic.inf_amd64_2", &["VID_1234&PID_0002"], "RtkBtFilter2", "rtl8852bd_mp_chip_new.dat");
        package("mtk.inf_amd64_3", &["VID_1234&PID_0003", "VID_0BDA&PID_0003"], "mtkbtfilterx", "mtkbtfilterx.sys");
        let index = driver_package::Index::scan(&windows);
        let _ = std::fs::remove_dir_all(&windows);

        let adapter = |vid, pid| {
            let realtek_pid = chips::resolve_realtek_pid(vid, pid, crate::stack::realtek_usb_firmware());
            let vendor = chips::vendor_for_usb(vid, pid, realtek_pid);
            let mut a = Adapter {
                device: device(vid, pid, None),
                realtek_pid,
                vendor,
                display_name: chips::display_name(vid, pid, realtek_pid, vendor),
                from_driver: None,
                way: None,
                auto_way: None,
            };
            from_driver_package(&mut a, &index);
            a
        };
        // An RTL8761B by its firmware file: BTstack's download for the family
        let rtl = adapter(0x1234, 0x0001);
        assert_eq!((rtl.vendor, rtl.realtek_pid), (ChipVendor::Realtek, Some(0x8771)));
        assert_eq!(rtl.display_name, "RTL8761BU (0x1234:0x0001)");
        assert!(rtl.from_driver.is_some() && rtl.realtek_driver_chip().is_none());
        // A chip whose firmware only Realtek's driver has
        let btnic = adapter(0x1234, 0x0002);
        assert_eq!((btnic.vendor, btnic.realtek_pid), (ChipVendor::Realtek, None));
        assert_eq!(btnic.realtek_driver_chip(), Some("RTL8852BD"));
        assert_eq!(btnic.display_name, "RTL8852BD (0x1234:0x0002)");
        // The family without a loader for it: shown as MediaTek, unsupported
        let mtk = adapter(0x1234, 0x0003);
        assert_eq!(mtk.vendor, ChipVendor::MediaTek);
        assert_eq!(mtk.display_name, "MediaTek (0x1234:0x0003) [unsupported]");
        // Known to the OEM table: nothing changes
        let ub500 = adapter(0x2357, 0x0604);
        assert!(ub500.from_driver.is_none());
        assert_eq!(ub500.realtek_pid, Some(0x8771));
        // Realtek's VID and a MediaTek package: Realtek's VID stays
        let rtk_vid = adapter(0x0BDA, 0x0003);
        assert_eq!((rtk_vid.vendor, rtk_vid.from_driver.is_none()), (ChipVendor::Realtek, true));
        // No package
        assert_eq!(adapter(0x1234, 0x0009).vendor, ChipVendor::Unknown);
    }

    #[test]
    fn the_shared_radio_adapter_is_told_from_an_instance_id() {
        assert_eq!(vid_pid("8087:0033"), Some((0x8087, 0x0033)));
        assert_eq!(vid_pid("0bda:a728"), Some((0x0BDA, 0xA728)));
        assert_eq!(vid_pid(r"USB\VID_0BDA&PID_8771\00E04C239987"), None);
        assert_eq!(vid_pid("8087:33"), None);
        assert_eq!(vid_pid(""), None);
    }

    #[test]
    fn filter_hides_devices_that_only_look_like_an_adapter() {
        let class = |c, s, p| Some(UsbClass { class: c, subclass: s, protocol: p });
        // Listed with the filter on / off
        let listed = |d: &UsbDevice, filter: bool| {
            let by_vid = chips::is_bluetooth_vendor_vid(d.vid, d.pid);
            is_candidate(d, false, by_vid) && !(filter && hidden_by_filter(d, false).is_some())
        };

        // A USB-C dock's Billboard Device, on WinUSB by Windows
        let mut billboard = device(0x2109, 0x8822, None);
        billboard.driver_kind = DriverKind::WinUsb;
        billboard.usb_class = class(0x11, 0, 0);
        assert!(!listed(&billboard, true));
        assert!(listed(&billboard, false));

        // Qualcomm's USB Debug Interface of an audio dongle, its own driver
        let mut debug = device(0x0A12, 0x4000, None);
        debug.driver_kind = DriverKind::Other;
        debug.usb_class = class(0xFF, 0, 0);
        assert!(!listed(&debug, true));
        assert!(listed(&debug, false));
        // The same class without a driver may be an adapter
        debug.driver_kind = DriverKind::None;
        assert!(listed(&debug, true));

        // An adapter on WinUSB: Bluetooth class, vendor class, or no class
        // known (a composite device on WinUSB)
        let mut adapter = device(0x0A12, 0x0001, None);
        adapter.driver_kind = DriverKind::WinUsb;
        for c in [Some(UsbClass::BLUETOOTH), Some(UsbClass::VENDOR_BLUETOOTH), class(0xFF, 0xFF, 0xFF), None] {
            adapter.usb_class = c;
            assert!(listed(&adapter, true), "{c:?}");
        }
        // Another class on WinUSB, but interface 0 read as Bluetooth
        adapter.usb_class = class(0x11, 0, 0);
        assert!(!listed(&adapter, true));
        adapter.probe = Some(Ok(InterfaceProbe { class: UsbClass::BLUETOOTH, num_endpoints: 3, hci_endpoints: true }));
        assert!(listed(&adapter, true));

        // A vendor-class adapter a chip table names keeps its place under
        // its vendor's own driver (a BCM20702A0 before its firmware)
        let mut known = device(0x0A5C, 0x21E8, None);
        known.driver_kind = DriverKind::Other;
        known.usb_class = class(0xFF, 0xFF, 0xFF);
        assert!(known.vendor_function());
        assert!(listed(&known, true));
        // One no table names does not
        let mut unknown = device(0x0A5C, 0x0001, None);
        unknown.driver_kind = DriverKind::Other;
        unknown.usb_class = class(0xFF, 0xFF, 0xFF);
        assert!(!known_adapter_id(unknown.vid, unknown.pid));
        assert!(!listed(&unknown, true));
        assert!(listed(&unknown, false));
        // A Realtek chip of the firmware tables is never hidden
        assert!(hidden_by_filter(&unknown, true).is_none());
    }

    /// Network adapters have the USB IDs of some Realtek Bluetooth chips:
    /// there the class decides
    #[test]
    fn a_network_adapter_with_a_bluetooth_chips_id_is_no_adapter() {
        let class = |c, s, p| UsbClass { class: c, subclass: s, protocol: p };
        let bluetooth = UsbClass::BLUETOOTH;
        let probed = |class| Some(Ok(InterfaceProbe { class, num_endpoints: 3, hci_endpoints: true }));
        for pid in [0x8150, 0x8151, 0x8152, 0x818B] {
            let on = |driver_kind, usb_class| UsbDevice { driver_kind, usb_class, ..device(0x0BDA, pid, None) };
            let adapter = |device: UsbDevice| Adapter {
                realtek_pid: Some(0xB851),
                vendor: ChipVendor::Realtek,
                display_name: String::new(),
                from_driver: None,
                way: None,
                auto_way: None,
                device,
            };
            for c in [class(0xFF, 0xFF, 0), class(0xFF, 0xFF, 0xFF), class(0x02, 0x06, 0)] {
                for kind in [DriverKind::None, DriverKind::Other] {
                    assert!(!is_candidate(&on(kind, Some(c)), true, false), "{pid:04X} {kind:?} {c}");
                }
                // Bound to BlueCaster: listed for the restore, never opened
                for kind in [DriverKind::WinUsb, DriverKind::OwnDriver] {
                    let bound = on(kind, Some(c));
                    assert!(is_candidate(&bound, true, false));
                    assert!(hidden_by_filter(&bound, true).is_none());
                    assert!(not_bluetooth(&bound));
                    assert!(!usable(&adapter(bound), true), "{pid:04X} {kind:?} {c}");
                }
            }
            // No class known at all
            assert!(!is_candidate(&on(DriverKind::None, None), true, false));

            // Bluetooth: the device, a function of a composite one, or its
            // interface 0 as read
            let whole = on(DriverKind::None, Some(bluetooth));
            let compatible = vec![r"USB\Class_E0&SubClass_01&Prot_01".into()];
            let first = UsbDevice { compatible_ids: compatible, ..on(DriverKind::None, None) };
            let functions = vec![class(0xFF, 0xFF, 0xFF), bluetooth];
            let function = UsbDevice { function_classes: functions, ..on(DriverKind::Other, None) };
            let read = UsbDevice { probe: probed(bluetooth), ..on(DriverKind::WinUsb, None) };
            for d in [whole, first, function, read] {
                assert!(is_candidate(&d, true, false));
                assert!(!not_bluetooth(&d));
                assert!(usable(&adapter(UsbDevice { driver_kind: DriverKind::WinUsb, ..d }), false));
            }
            // A composite one on WinUSB: open until its interface 0 is read
            assert!(usable(&adapter(on(DriverKind::WinUsb, None)), false));
            let other = UsbDevice { probe: probed(class(0xFF, 0xFF, 0)), ..on(DriverKind::WinUsb, None) };
            assert!(!usable(&adapter(other), false));
        }
        // Other IDs of the tables need no class
        let known = UsbDevice { driver_kind: DriverKind::None, ..device(0x0BDA, 0x8771, None) };
        assert!(is_candidate(&known, true, false));
    }

    /// A chip maker's VID on a hub is not an adapter (0A5C:4500)
    #[test]
    fn a_hub_with_a_bluetooth_vendors_vid_is_no_candidate() {
        // Broadcom's USB 2.0 Hub of a BCM2046 module: usbhub3's node carries
        // no class triple, only the USB20_HUB compatible ID
        let hub = UsbDevice {
            instance_id: r"USB\VID_0A5C&PID_4500\6&d679fee&0&1".into(),
            compatible_ids: vec![r"USB\USB20_HUB".into()],
            driver: DriverInfo { service: "USBHUB3".into(), class_name: "USB".into(), ..Default::default() },
            driver_kind: DriverKind::classify("USBHUB3", "USB"),
            ..device(0x0A5C, 0x4500, None)
        };
        assert_eq!(hub.driver_kind, DriverKind::Other);
        assert!(hub.is_hub());
        assert!(chips::is_bluetooth_vendor_vid(0x0A5C, 0x4500));
        assert!(!is_candidate(&hub, false, true), "a hub is never a candidate");
        assert_eq!(hidden_by_filter(&hub, false), None); // behavior unchanged

        // A vendor-class adapter is still taken
        let bt400 = UsbDevice {
            usb_class: Some(UsbClass::VENDOR_BLUETOOTH),
            driver_kind: DriverKind::Other,
            ..device(0x0B05, 0x17CB, None)
        };
        assert!(!bt400.is_hub());
        assert!(is_candidate(&bt400, false, true));

        // A hub bound to WinUSB manually is still refused (the fallback):
        // looks_like_bluetooth() is true for any WinUSB device
        let mut bound = hub.clone();
        bound.driver_kind = DriverKind::WinUsb;
        bound.probe = Some(Ok(InterfaceProbe {
            class: UsbClass { class: 0x09, subclass: 0, protocol: 0 },
            num_endpoints: 1,
            hci_endpoints: false,
        }));
        assert!(bound.looks_like_bluetooth());
        assert!(!is_candidate(&bound, false, true));
        // A Realtek chip named by the firmware tables does not rescue it either
        assert!(!is_candidate(&hub, true, true));
    }

    #[test]
    fn a_broadcast_goes_on_the_auracast_adapter() {
        let s = |adapter: &str, auracast: &str, debug_mode: bool| Settings {
            adapter_id: adapter.into(),
            auracast_adapter_id: auracast.into(),
            debug_mode,
            ..Settings::default()
        };
        let both = s("BT600", "NRF", true);
        assert_eq!(adapter_for(&both, true), "NRF");
        assert_eq!(adapter_for(&both, false), "BT600");
        // None set for Auracast: the same adapter as everything else
        assert_eq!(adapter_for(&s("BT600", "", true), true), "BT600");
        assert_eq!(adapter_for(&s("", " ", true), true), "");
        // Developer mode off: Auracast is not offered, its adapter not used
        assert_eq!(adapter_for(&s("BT600", "NRF", false), true), "BT600");
    }

    #[test]
    fn the_chosen_adapter_is_found_when_free() {
        let adapter = |d: UsbDevice| Adapter {
            device: d,
            realtek_pid: None,
            vendor: ChipVendor::Intel,
            display_name: String::new(),
            from_driver: None,
            way: None,
            auto_way: None,
        };
        let intel = adapter(device(0x8087, 0x0033, None));
        let realtek = adapter(device(0x0BDA, 0x8771, None));
        let busy = adapter(device(0x0B05, 0x190E, Some(Err("open failed (error 5): taken".into()))));
        let all = [&intel, &realtek, &busy];
        let found = |id: &str| chosen_adapter(&all, id).map(|a| a.device.pid);
        assert_eq!(found(""), None);
        assert_eq!(found(r"usb\vid_0bda&pid_8771\1"), Some(0x8771));
        assert_eq!(found(r" USB\VID_8087&PID_0033\1 "), Some(0x0033));
        // Another program has it, or it is not on WinUSB (not in the list)
        assert_eq!(found(r"USB\VID_0B05&PID_190E\1"), None);
        assert_eq!(found(r"USB\VID_1234&PID_5678\1"), None);
    }

    /// The choice as each system names an adapter: two of one model differ in
    /// the last part (a serial number on Windows, the port on the others)
    #[test]
    fn the_chosen_one_of_two_alike_is_found_on_each_system() {
        for (first, second) in [("00E04C000001", "00E04C000002"), ("1-4", "1-4.2"), ("14200000", "14210000")] {
            let adapter = |place: &str| Adapter {
                device: UsbDevice {
                    instance_id: format!(r"USB\VID_0BDA&PID_8771\{place}"),
                    ..device(0x0BDA, 0x8771, None)
                },
                realtek_pid: None,
                vendor: ChipVendor::Realtek,
                display_name: String::new(),
                from_driver: None,
                way: None,
                auto_way: None,
            };
            let (first, second) = (adapter(first), adapter(second));
            for a in [&first, &second] {
                let id = &a.device.instance_id;
                let found = chosen_adapter(&[&first, &second], id).map(|a| &a.device.instance_id);
                assert_eq!(found, Some(id));
            }
        }
    }

    #[test]
    fn a_realtek_adapter_is_found_whatever_its_chip() {
        let adapter = |vid, pid, vendor| Adapter {
            device: device(vid, pid, None),
            realtek_pid: None,
            vendor,
            display_name: String::new(),
            from_driver: None,
            way: None,
            auto_way: None,
        };
        let intel = adapter(0x8087, 0x0033, ChipVendor::Intel);
        // Its firmware is Realtek's driver's; it has its own (RTL8761C)
        let driver = adapter(0x0BDA, 0xB853, ChipVendor::Realtek);
        let built_in = adapter(0x0B05, 0x1D70, ChipVendor::Realtek);
        assert_eq!(realtek_adapter(&[&intel, &driver, &built_in]), None);
        // An ID no table has, and a chip without a loader
        for pid in [0x1234, 0xE822] {
            let other = adapter(0x0BDA, pid, ChipVendor::Realtek);
            assert_eq!(realtek_adapter(&[&intel, &driver, &built_in, &other]), Some((0x0BDA, pid)));
        }
    }

    #[test]
    fn the_link_follows_what_each_adapter_is_bound_to() {
        let adapter = |pid: u16, kind: DriverKind| Adapter {
            device: UsbDevice { driver_kind: kind, ..device(0x0BDA, pid, None) },
            realtek_pid: None,
            vendor: ChipVendor::Realtek,
            display_name: String::new(),
            from_driver: None,
            way: None,
            auto_way: None,
        };
        let winusb = adapter(0x8771, DriverKind::WinUsb);
        let own = adapter(0xA728, DriverKind::OwnDriver);
        let windows = adapter(0xB85B, DriverKind::Bluetooth);
        // Usable: WinUSB always, the own driver only while it is on
        assert!(usable(&winusb, false) && usable(&winusb, true));
        assert!(!usable(&own, false) && usable(&own, true));
        assert!(!usable(&windows, true));
        assert_eq!(link_of(DriverKind::OwnDriver), LinkMethod::Driver);
        assert_eq!(link_of(DriverKind::WinUsb), LinkMethod::WinUsb);
        // The chosen adapter's link; none chosen: WinUSB first, as before
        // the own driver existed
        assert_eq!(pick_link(Some(&own), &[&winusb, &own]), LinkMethod::Driver);
        assert_eq!(pick_link(Some(&winusb), &[&winusb, &own]), LinkMethod::WinUsb);
        assert_eq!(pick_link(None, &[&own, &winusb]), LinkMethod::WinUsb);
        assert_eq!(pick_link(None, &[&own]), LinkMethod::Driver);
        // Nothing usable: WinUSB, whose open then says why
        assert_eq!(pick_link(None, &[]), LinkMethod::WinUsb);
    }

    #[test]
    fn the_shared_radio_takes_the_link_of_its_adapter() {
        let adapter = |pid: u16, kind: DriverKind| Adapter {
            device: UsbDevice { driver_kind: kind, ..device(0x8087, pid, None) },
            realtek_pid: None,
            vendor: ChipVendor::Intel,
            display_name: String::new(),
            from_driver: None,
            way: None,
            auto_way: None,
        };
        let winusb = adapter(0x0033, DriverKind::WinUsb);
        let own = adapter(0x0033, DriverKind::OwnDriver);
        let other_own = adapter(0x0026, DriverKind::OwnDriver);
        let windows = adapter(0x0033, DriverKind::Bluetooth);
        let link = |present: &[&Adapter], own_driver| {
            let present: Vec<Adapter> = present.iter().map(|a| (*a).clone()).collect();
            shared_radio_link_in("8087:0033", &present, own_driver)
        };
        // On WinUSB: WinUSB, whether the own driver is on or not
        assert_eq!(link(&[&winusb], false), Some(LinkMethod::WinUsb));
        assert_eq!(link(&[&winusb], true), Some(LinkMethod::WinUsb));
        // On the own driver: shared through it while it is on; while it is
        // off, the stack runs without sharing
        assert_eq!(link(&[&own], true), Some(LinkMethod::Driver));
        assert_eq!(link(&[&own], false), None);
        // Both of one model: WinUSB first; one in use: the free one
        assert_eq!(link(&[&own, &winusb], true), Some(LinkMethod::WinUsb));
        assert_eq!(link(&[&own, &winusb], false), Some(LinkMethod::WinUsb));
        let busy = Adapter {
            device: UsbDevice { probe: Some(Err("open failed (error 5)".into())), ..winusb.device.clone() },
            ..winusb.clone()
        };
        assert!(busy.device.in_use());
        assert_eq!(link(&[&busy, &own], true), Some(LinkMethod::Driver));
        // Another model on the own driver, or the adapter on Windows'
        // driver or unplugged: WinUSB, whose open then says why
        assert_eq!(link(&[&other_own], false), Some(LinkMethod::WinUsb));
        assert_eq!(link(&[&windows], true), Some(LinkMethod::WinUsb));
        assert_eq!(link(&[], true), Some(LinkMethod::WinUsb));
        // The setting's USB IDs, with spaces around them
        let present = [own.clone()];
        assert_eq!(shared_radio_link_in(" 8087:0033 ", &present, true), Some(LinkMethod::Driver));
        assert_eq!(shared_radio_link_in("8087:0033", &present, false), None);
    }

    #[test]
    fn an_adapter_named_on_the_command_line_is_found() {
        let adapter = |d: UsbDevice, vendor| Adapter {
            device: d,
            realtek_pid: None,
            vendor,
            display_name: String::new(),
            from_driver: None,
            way: None,
            auto_way: None,
        };
        let intel = adapter(device(0x8087, 0x0033, None), ChipVendor::Intel);
        let realtek = adapter(device(0x0BDA, 0x8771, None), ChipVendor::Realtek);
        let busy =
            adapter(device(0x0B05, 0x190E, Some(Err("open failed (error 5): taken".into()))), ChipVendor::Realtek);
        let all = [&intel, &realtek, &busy];
        let pid = |named: Option<Option<&Adapter>>| named.map(|a| a.map(|a| a.device.pid));
        // None named: the settings decide
        assert_eq!(pid(named_adapter(&all, None, None)), None);
        assert_eq!(pid(named_adapter(&all, Some(r"usb\vid_0bda&pid_8771\1"), None)), Some(Some(0x8771)));
        assert_eq!(pid(named_adapter(&all, None, Some((0x8087, 0x0033)))), Some(Some(0x0033)));
        // Named, but another program has it or it is not there: not the
        // settings' adapter in its place
        assert_eq!(pid(named_adapter(&all, Some(r"USB\VID_0B05&PID_190E\1"), None)), Some(None));
        assert_eq!(pid(named_adapter(&all, None, Some((0x1234, 0x5678)))), Some(None));
    }

    #[test]
    fn le_audio_remembered_per_adapter() {
        let dir = std::env::temp_dir().join(format!("bluecaster-caps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rtl = r"USB\VID_0BDA&PID_A729\1";
        let of = |vid, pid, instance_id: &str| Known::load(&dir).of(Which { vid, pid, instance_id }, true);
        let realtek = Which { vid: 0x0BDA, pid: 0xA729, instance_id: rtl };
        let intel = Which { vid: 0x8087, pid: 0x0032, instance_id: r"USB\VID_8087&PID_0032\1" };
        assert_eq!(of(0x0BDA, 0xA729, rtl), Remembered::default());
        save_le_audio(&dir, realtek, None, false);
        save_le_audio(&dir, intel, None, true);
        assert_eq!(of(0x0BDA, 0xA729, rtl).le_audio, Some(false));
        assert_eq!(of(0x8087, 0x0032, r"USB\VID_8087&PID_0032\1").le_audio, Some(true));
        assert_eq!(of(0x0BDA, 0xA729, rtl).address, None);
        save_address(&dir, realtek, "00:11:22:33:44:55");
        assert_eq!(of(0x0BDA, 0xA729, rtl).address.as_deref(), Some("00:11:22:33:44:55"));
        assert_eq!(of(0x0BDA, 0xA729, rtl).le_audio, Some(false));
        assert!(std::fs::read_to_string(crate::paths::adapter_caps_file(&dir)).unwrap().contains("\"0BDA:A729\""));
        assert_eq!(of(0x0BDA, 0xA729, rtl).hci_version, None);
        assert!(!used_before(&dir));
        save_hci_version(&dir, realtek, Some("00:11:22:33:44:55"), 10);
        assert!(used_before(&dir));
        assert_eq!(of(0x0BDA, 0xA729, rtl).hci_version, Some(10));
        assert_eq!(of(0x8087, 0x0032, r"USB\VID_8087&PID_0032\1").hci_version, None);
        // Windows' read, with its driver's firmware, is kept apart (#427)
        save_windows_radio(&dir, realtek, None, "Realtek Bluetooth 5.4 Adapter", Some(13));
        let known = of(0x0BDA, 0xA729, rtl);
        assert_eq!((known.hci_version, known.windows_hci_version), (Some(10), Some(13)));
        // The other values stay
        assert_eq!(known.address.as_deref(), Some("00:11:22:33:44:55"));
        assert_eq!(known.le_audio, Some(false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Issue #786: two dongles of one model, no USB serial number
    #[test]
    fn two_adapters_of_one_model_keep_their_own() {
        let dir = std::env::temp_dir().join(format!("bluecaster-caps-twins-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (left, right) = (r"USB\VID_0B05&PID_1D70\6&28E8DB3B&0&1", r"USB\VID_0B05&PID_1D70\6&28E8DB3B&0&2");
        fn at(instance_id: &str) -> Which<'_> {
            Which { vid: 0x0B05, pid: 0x1D70, instance_id }
        }
        let of = |id: &str, alone| Known::load(&dir).of(at(id), alone);
        // What a version before kept for the model: the address of the one
        // a stack ran on last
        let old = r#"{"0B05:1D70": {"le_audio": true, "address": "AA:AA:AA:AA:AA:01", "hci_version": 14}}"#;
        std::fs::create_dir_all(crate::paths::adapters_dir(&dir)).unwrap();
        std::fs::write(crate::paths::adapter_caps_file(&dir), old).unwrap();
        // One of them alone: that address is its own. Both: nobody's.
        assert_eq!(of(left, true).address.as_deref(), Some("AA:AA:AA:AA:AA:01"));
        assert_eq!(of(left, false).address, None);
        assert_eq!(of(right, false).address, None);
        // What the model tells stays for both
        assert_eq!((of(right, false).le_audio, of(right, false).hci_version), (Some(true), Some(14)));

        // Each one's address read: its own, in any case of the instance ID
        save_address(&dir, at(left), "aa:aa:aa:aa:aa:01");
        save_address(&dir, at(right), "AA:AA:AA:AA:AA:02");
        assert_eq!(of(&left.to_lowercase(), false).address.as_deref(), Some("AA:AA:AA:AA:AA:01"));
        assert_eq!(of(right, false).address.as_deref(), Some("AA:AA:AA:AA:AA:02"));
        // The model's address is gone: a third one alone is not the first
        assert_eq!(of(r"USB\VID_0B05&PID_1D70\6&28E8DB3B&0&3", true).address, None);

        // A stack on the right one: its values, not the left one's
        save_hci_version(&dir, at(right), Some("AA:AA:AA:AA:AA:02"), 13);
        save_le_audio(&dir, at(right), Some("AA:AA:AA:AA:AA:02"), false);
        save_hci_version(&dir, at(left), Some("AA:AA:AA:AA:AA:01"), 14);
        save_le_audio(&dir, at(left), Some("AA:AA:AA:AA:AA:01"), true);
        assert_eq!((of(right, false).hci_version, of(right, false).le_audio), (Some(13), Some(false)));
        assert_eq!((of(left, false).hci_version, of(left, false).le_audio), (Some(14), Some(true)));

        // Swapped between the two ports: each address is where it was read
        save_address(&dir, at(left), "AA:AA:AA:AA:AA:02");
        assert_eq!(of(left, false).address.as_deref(), Some("AA:AA:AA:AA:AA:02"));
        assert_eq!(of(right, false).address, None);
        assert_eq!(of(left, false).hci_version, Some(13));
        save_address(&dir, at(right), "AA:AA:AA:AA:AA:01");
        assert_eq!(of(right, false).hci_version, Some(14));
        // Moved to a third port: the old place is forgotten
        let third = r"USB\VID_0B05&PID_1D70\6&28E8DB3B&0&3";
        save_address(&dir, at(third), "AA:AA:AA:AA:AA:01");
        assert_eq!(of(third, false).hci_version, Some(14));
        let text = std::fs::read_to_string(crate::paths::adapter_caps_file(&dir)).unwrap();
        assert!(!text.contains("0&2"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Linux and macOS: the instance ID names the port
    #[test]
    fn a_saved_adapter_is_followed_to_its_new_port() {
        let dir = std::env::temp_dir().join(format!("bluecaster-caps-ports-{}", std::process::id()));
        let fresh = || {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(crate::paths::adapters_dir(&dir)).unwrap();
        };
        let id = |port: &str| format!(r"USB\VID_0BDA&PID_A729\{port}");
        let at = |port: &str| {
            let mut device = device(0x0BDA, 0xA729, None);
            device.instance_id = id(port);
            let vendor = ChipVendor::Realtek;
            Adapter {
                device,
                realtek_pid: None,
                vendor,
                display_name: String::new(),
                from_driver: None,
                way: None,
                auto_way: None,
            }
        };
        // The ports in use, each with its adapter's serial number
        let look = |saved: &[&str], ports: &[(&str, &str)]| {
            let present: Vec<Adapter> = ports.iter().map(|(p, _)| at(p)).collect();
            let serials: Vec<_> =
                ports.iter().filter(|(_, s)| !s.is_empty()).map(|(p, s)| (id(p), (*s).to_owned())).collect();
            let saved: Vec<String> = saved.iter().map(|p| id(p)).collect();
            let saved: Vec<&str> = saved.iter().map(String::as_str).collect();
            follow_ports(&dir, &saved, &present, &serials)
        };
        let address = |port: &str, address: &str| {
            let instance_id = id(port);
            save_address(&dir, Which { vid: 0x0BDA, pid: 0xA729, instance_id: &instance_id }, address)
        };
        let to = |from: &str, to: &str| vec![(id(from), id(to))];

        // By its serial number, and once
        fresh();
        assert_eq!(look(&["1-4"], &[("1-4", "s1"), ("1-7", "s7")]), []);
        assert_eq!(look(&["1-4"], &[]), []);
        assert_eq!(look(&["1-4"], &[("1-5", "S1"), ("1-7", "s7")]), to("1-4", "1-5"));
        assert_eq!(look(&["1-5"], &[("1-5", "s1")]), []);
        // Another of the same model is not it
        assert_eq!(look(&["1-5"], &[("1-6", "s2")]), []);
        // One chosen for something else stays that
        assert_eq!(look(&["1-5", "1-6"], &[("1-6", "s1")]), []);

        // Two with one serial number: neither is told by it
        fresh();
        assert_eq!(look(&["1-4"], &[("1-4", "same"), ("1-5", "same")]), []);
        assert_eq!(look(&["1-4"], &[("1-5", "same")]), []);
        // No serial number, no address: missing, as before
        fresh();
        assert_eq!(look(&["1-4"], &[("1-4", "")]), []);
        assert_eq!(look(&["1-4"], &[("1-5", "")]), []);

        // A number many have tells nothing
        for generic in ["00E04C000001", "00e04c000002", "000000000000", "0"] {
            fresh();
            assert_eq!(look(&["1-4"], &[("1-4", generic)]), []);
            assert_eq!(look(&["1-4"], &[("1-5", generic)]), [], "{generic}");
        }

        // With an address remembered the number is not enough
        fresh();
        address("1-4", "AA:AA:AA:AA:AA:01");
        assert_eq!(look(&["1-4"], &[("1-4", "same")]), []);
        assert_eq!(look(&["1-4"], &[("1-5", "same")]), []);
        address("1-5", "AA:AA:AA:AA:AA:02");
        assert_eq!(look(&["1-4"], &[("1-5", "same")]), []);
        // Saved before serial numbers were kept: the number is the address
        fresh();
        address("1-4", "AA:AA:AA:AA:AA:01");
        assert_eq!(look(&["1-4"], &[("1-5", "AAAAAAAAAA01")]), to("1-4", "1-5"));
        // By the address a stack reads at the new port
        assert_eq!(address("1-5", "AA:AA:AA:AA:AA:01"), Some(id("1-4")));
        assert_eq!(address("1-5", "AA:AA:AA:AA:AA:01"), None);

        // By the address the system tells, before a stack ran at the new port
        let told = |port: &str, address: Option<&str>| os_api::radios::WindowsRadio {
            instance_ids: vec![id(port)],
            name: String::new(),
            address: address.map(str::to_owned),
            hci_version: None,
            lmp_version: None,
            manufacturer: None,
        };
        let look_told = |ports: &[&str], radios: &[os_api::radios::WindowsRadio]| {
            let present: Vec<Adapter> = ports.iter().map(|p| at(p)).collect();
            follow_ports_told(&dir, &[id("1-4").as_str()], &present, &[], radios)
        };
        fresh();
        address("1-4", "AA:AA:AA:AA:AA:01");
        assert_eq!(look_told(&["1-5"], &[told("1-5", None)]), []);
        assert_eq!(look_told(&["1-5"], &[told("1-5", Some("AA:AA:AA:AA:AA:02"))]), []);
        let both = [told("1-5", Some("AA:AA:AA:AA:AA:02")), told("1-6", Some("AA:AA:AA:AA:AA:01"))];
        assert_eq!(look_told(&["1-5", "1-6"], &both), to("1-4", "1-6"));
        // The new port kept the address of an adapter that was there before
        address("1-5", "AA:AA:AA:AA:AA:03");
        assert_eq!(look_told(&["1-5"], &[told("1-5", Some("AA:AA:AA:AA:AA:01"))]), to("1-4", "1-5"));

        // Its serial number again, for the file
        fresh();
        address("1-4", "AA:AA:AA:AA:AA:01");
        assert_eq!(look(&["1-4"], &[("1-5", "AAAAAAAAAA01")]), to("1-4", "1-5"));

        // The diagnostics mask the number as they do Windows' instance IDs
        let mut kept = std::fs::read_to_string(crate::paths::adapter_caps_file(&dir)).unwrap();
        assert!(kept.contains("AAAAAAAAAA01"), "{kept}");
        kept = crate::diag::Masker::default().mask(&kept);
        assert!(!kept.contains("AAAAAAAAAA01"), "{kept}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two built-in adapters that are no USB devices have no USB ID to tell
    /// them apart: each keeps its own values, before and after its address
    /// is known
    #[test]
    fn adapters_that_are_no_usb_devices_share_nothing() {
        let dir = std::env::temp_dir().join(format!("bluecaster-caps-no-usb-{}", std::process::id()));
        std::fs::create_dir_all(crate::paths::adapters_dir(&dir)).unwrap();
        let file = crate::paths::adapter_caps_file(&dir);
        // What an earlier version kept for all of them, beside a dongle's
        let old = r#"{"0000:0000": {"le_audio": true, "hci_version": 14}, "0BDA:A729": {"le_audio": true}}"#;
        std::fs::write(&file, old).unwrap();
        fn at(instance_id: &str) -> Which<'_> {
            Which { vid: 0, pid: 0, instance_id }
        }
        let (serial, pcie) = (at(r"HCI\serial0-0"), at(r"HCI\0000:00:14.7"));
        let of = |a| Known::load(&dir).of(a, false);
        assert_eq!((of(serial), of(pcie)), Default::default());
        let dongle = Which { vid: 0x0BDA, pid: 0xA729, instance_id: r"USB\VID_0BDA&PID_A729\1-4" };
        assert_eq!(of(dongle).le_audio, Some(true));

        // Before the address is known
        save_le_audio(&dir, serial, None, false);
        save_le_audio(&dir, pcie, None, true);
        assert_eq!((of(serial).le_audio, of(pcie).le_audio), (Some(false), Some(true)));
        assert_eq!(of(at(r"hci\SERIAL0-0")).le_audio, Some(false));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(NO_MODEL) && text.contains("0BDA:A729"), "{text}");
        // And after
        save_address(&dir, serial, "AA:AA:AA:AA:AA:01");
        save_address(&dir, pcie, "AA:AA:AA:AA:AA:02");
        save_hci_version(&dir, pcie, Some("AA:AA:AA:AA:AA:02"), 13);
        assert_eq!((of(serial).le_audio, of(serial).hci_version), (Some(false), None));
        assert_eq!((of(pcie).le_audio, of(pcie).hci_version), (Some(true), Some(13)));
        // Another adapter in its place has none of its values
        save_address(&dir, pcie, "AA:AA:AA:AA:AA:03");
        assert_eq!((of(pcie).le_audio, of(pcie).hci_version), (None, None));
        // A radio that tells nothing leaves no entry
        save_windows_radio(&dir, at(r"HCI\mmc1"), None, "", None);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("MMC1"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_rom_chips_are_asked_for_their_address() {
        let adapter = |vid, pid, vendor, realtek_pid| Adapter {
            device: device(vid, pid, None),
            realtek_pid,
            vendor,
            display_name: String::new(),
            from_driver: None,
            way: None,
            auto_way: None,
        };
        assert!(answers_from_rom(&adapter(0x0B05, 0x1D70, ChipVendor::Unknown, None), None));
        assert!(answers_from_rom(&adapter(0x0A12, 0x0001, ChipVendor::Csr, None), None));
        assert!(answers_from_rom(&adapter(0x33FA, 0x0010, ChipVendor::Barrot, None), None));
        // A loader's chip may answer with its ROM's address, or not at all
        assert!(!answers_from_rom(&adapter(0x0BDA, 0x8771, ChipVendor::Realtek, Some(0x8771)), None));
        assert!(!answers_from_rom(&adapter(0x2357, 0x0604, ChipVendor::Unknown, Some(0x8771)), None));
        for vendor in [ChipVendor::Intel, ChipVendor::MediaTek, ChipVendor::Qualcomm, ChipVendor::Broadcom] {
            assert!(!answers_from_rom(&adapter(0x1234, 0x5678, vendor, None), None), "{vendor:?}");
        }
    }

    #[test]
    fn driver_firmware_remembered_per_adapter() {
        let dir = std::env::temp_dir().join(format!("bluecaster-driver-fw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let of = |pid| Which { vid: 0x0E8D, pid, instance_id: r"USB\VID_0E8D\1" };
        let driver_firmware = |pid| Known::load(&dir).of(of(pid), true).driver_firmware;
        let from_driver = bt_chips::driver_files::LoadedFirmware {
            driver_files: vec!["BT_RAM_CODE_MT7925_1_1_hdr.bin".into()],
            driver_version: Some("26.40.3.69".into()),
            folder: false,
            driver_package: Some("mtkbtfilterx.inf".into()),
            ..bt_chips::driver_files::LoadedFirmware::default()
        };
        save_loaded_firmware(&dir, of(0x7925), None, &from_driver);
        let saved = driver_firmware(0x7925).unwrap();
        assert_eq!(saved.files, ["BT_RAM_CODE_MT7925_1_1_hdr.bin"]);
        assert_eq!(saved.version.as_deref(), Some("26.40.3.69"));
        assert_eq!(driver_firmware(0x7922), None);
        // Nothing read (the firmware ran already): kept
        save_loaded_firmware(&dir, of(0x7925), None, &bt_chips::driver_files::LoadedFirmware::default());
        assert!(driver_firmware(0x7925).is_some());
        // The firmware folder's: dropped
        let folder = bt_chips::driver_files::LoadedFirmware { folder: true, ..Default::default() };
        save_loaded_firmware(&dir, of(0x7925), None, &folder);
        assert_eq!(driver_firmware(0x7925), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broadcom_patch_marks_are_kept_per_adapter() {
        use bt_chips::broadcom::PatchMarks;
        let dir = std::env::temp_dir().join(format!("bluecaster-bcm-marks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bt400 = Which { vid: 0x0B05, pid: 0x17CB, instance_id: r"USB\VID_0B05&PID_17CB\1" };
        let hci_version = || Known::load(&dir).of(bt400, true).hci_version;
        save_hci_version(&dir, bt400, None, 6);
        let marks = BroadcomPatchMarks { dir: dir.clone() };
        assert_eq!(marks.failed_with(0x0B05, 0x17CB), None);
        marks.set_failed(0x0B05, 0x17CB, Some("3.0.2"));
        assert_eq!(marks.failed_with(0x0B05, 0x17CB).as_deref(), Some("3.0.2"));
        assert_eq!(marks.failed_with(0x0A5C, 0x21E8), None);
        // The adapter's other values stay; dropping the mark leaves them
        assert_eq!(hci_version(), Some(6));
        marks.set_failed(0x0B05, 0x17CB, None);
        assert_eq!(marks.failed_with(0x0B05, 0x17CB), None);
        assert_eq!(hci_version(), Some(6));
        let text = std::fs::read_to_string(crate::paths::adapter_caps_file(&dir)).unwrap();
        assert!(!text.contains("broadcom_patch_failed"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Run by hand with adapters plugged in (opens the free ones for a moment):
    /// cargo test -p bluecaster-core read_free_adapter_addresses -- --ignored --nocapture
    #[test]
    #[ignore]
    fn read_free_adapter_addresses() {
        crate::os_hooks::install_this_pc();
        let dir = std::env::temp_dir().join(format!("bluecaster-caps-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let present = adapters(false, true);
        read_free_addresses(&dir, &present, &[], false);
        let known = Known::load(&dir);
        for a in &present {
            let r = known.of(Which::of(&a.device), true);
            println!(
                "{:04X}:{:04X} {:?} {} rom {}: address read {}",
                a.device.vid,
                a.device.pid,
                a.device.driver_kind,
                a.vendor.name(),
                answers_from_rom(a, None),
                r.address.is_some()
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Issue #86: after a crash the MT7925 showed as an unknown USB device
    #[test]
    fn hung_adapter_only_when_ours_is_missing() {
        assert_eq!(hung_adapter(1, false, true), cfg!(windows));
        // An adapter on WinUSB works: the unreadable device is another one
        assert!(!hung_adapter(1, true, true));
        // No adapter ever ran here: nothing to say it was ours
        assert!(!hung_adapter(1, false, false));
        assert!(!hung_adapter(0, false, true));
    }

    #[test]
    fn realtek_serial_is_its_address() {
        // A UB500 (Realtek under TP-Link's VID) whose stack read E8:48:B8:C8:20:00
        assert_eq!(
            serial_address(ChipVendor::Realtek, r"USB\VID_2357&PID_0604\E848B8C82000").as_deref(),
            Some("E8:48:B8:C8:20:00")
        );
        assert_eq!(
            serial_address(ChipVendor::Realtek, r"USB\VID_0BDA&PID_A729\00e04c239987").as_deref(),
            Some("00:E0:4C:23:99:87")
        );
        // No serial: Windows' made-up ID
        assert_eq!(serial_address(ChipVendor::Realtek, r"USB\VID_2357&PID_0604\6&28E8DB3B&0&1"), None);
        // Another kind of serial
        assert_eq!(serial_address(ChipVendor::Realtek, r"USB\VID_0BDA&PID_A729\0000000001"), None);
        assert_eq!(serial_address(ChipVendor::Realtek, r"USB\VID_0BDA&PID_A729\00E04C23998Z"), None);
        assert_eq!(serial_address(ChipVendor::Realtek, r"USB\VID_0BDA&PID_A729\000000000000"), None);
        assert_eq!(serial_address(ChipVendor::Realtek, r"USB\VID_0BDA&PID_A729\FFFFFFFFFFFF"), None);
        // Other vendors' serials are not addresses
        assert_eq!(serial_address(ChipVendor::MediaTek, r"USB\VID_0E8D&PID_7925\C0E3502E0009"), None);
        assert_eq!(serial_address(ChipVendor::Intel, r"USB\VID_8087&PID_0033\5&3B72E4CF&0&14"), None);
    }

    #[test]
    fn shown_version_is_the_running_firmwares() {
        // WinUSB: BlueCaster's read (linux-firmware 5.1) over the 5.4 Windows'
        // driver left on the device node, and the other way round
        assert_eq!(shown_hci_version(true, Some(13), Some(10), Some(13)), Some(10));
        assert_eq!(shown_hci_version(true, Some(10), Some(13), None), Some(13));
        // No stack of BlueCaster ran it yet
        assert_eq!(shown_hci_version(true, None, None, Some(13)), Some(13));
        // Windows' Bluetooth runs it
        assert_eq!(shown_hci_version(false, Some(13), Some(10), None), Some(13));
        assert_eq!(shown_hci_version(false, None, Some(10), Some(13)), Some(13));
        assert_eq!(shown_hci_version(false, None, Some(10), None), Some(10));
        assert_eq!(shown_hci_version(false, None, None, None), None);
    }

    #[test]
    fn hci_version_to_core_version() {
        assert_eq!(bt_core_version(0), Some("1.0b"));
        assert_eq!(bt_core_version(6), Some("4.0"));
        assert_eq!(bt_core_version(9), Some("5.0"));
        assert_eq!(bt_core_version(12), Some("5.3"));
        assert_eq!(bt_core_version(14), Some("6.0"));
        assert_eq!(bt_core_version(15), Some("6.1"));
        assert_eq!(bt_core_version(16), None);
        assert_eq!(bt_core_version(0xFF), None);
    }

    #[test]
    fn known_ids_cover_v1s_vendor_class_adapters() {
        let ids = usb_known_ids(&[]);
        // v1's built-in list (BTstack's WinUSB transport)
        for id in [(0x0A5C, 0x21E8), (0x0B05, 0x17CB), (0x0A5C, 0x22BE), (0x2FE3, 0x0100), (0x2FE3, 0x000B)] {
            assert!(ids.contains(&id), "{id:04X?}");
        }
        // The OEM table (TP-Link UB500)
        assert!(ids.contains(&(0x2357, 0x0604)));
        // Not those a network adapter may have
        assert!(ids.iter().all(|&(vid, pid)| !chips::also_network(vid, pid)));
        // An enumerated vendor-class adapter, once
        let ids = usb_known_ids(&[(0x1234, 0x5678), (0x0B05, 0x17CB)]);
        assert_eq!(ids.iter().filter(|&&id| id == (0x1234, 0x5678)).count(), 1);
        assert_eq!(ids.iter().filter(|&&id| id == (0x0B05, 0x17CB)).count(), 1);
    }

    #[test]
    fn probe_tells_vendor_class_and_in_use() {
        let vendor = InterfaceProbe { class: UsbClass::VENDOR_BLUETOOTH, num_endpoints: 3, hci_endpoints: true };
        assert_eq!(device(0x1234, 0x5678, Some(Ok(vendor.clone()))).winusb_bluetooth(), Some(true));
        let no_pipes = InterfaceProbe { hci_endpoints: false, ..vendor };
        assert_eq!(device(0x1234, 0x5678, Some(Ok(no_pipes))).winusb_bluetooth(), None);
        assert!(device(0x8087, 0x0029, Some(Err("open failed (error 5)".into()))).in_use());
        assert!(!device(0x8087, 0x0029, Some(Err("open failed (error 2)".into()))).in_use());
        assert!(!device(0x8087, 0x0029, None).in_use());
    }
}
