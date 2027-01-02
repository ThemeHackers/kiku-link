//! The way to each adapter on Linux, where there are two: BlueCaster opens
//! the USB device itself and loads its firmware (direct), or it uses the
//! controller through the system's driver, which a helper program opens
//! ([`hci_transport::hci_socket`]). [`decide`] picks one for an adapter from
//! plain values, [`pick`] the adapter a stack opens.
//!
//! Direct comes first for a chip that runs as it is: that way can carry a
//! voice link, the other cannot. A chip that needs firmware takes the
//! system's driver first, which has loaded it already: BlueCaster's own
//! loaders have not run on hardware yet.
//! Other systems have one way, and nothing here changes what they list.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use bt_chips::chips::{self, ChipVendor};
use bt_chips::firmware_pick;
use driver_info::node::DevNodeStatus;
use driver_info::usb::UsbDevice;
use driver_info::{DriverInfo, DriverKind};
use hci_transport::hci_socket::{Helper, is_controller_name};
use hci_transport::usb::UsbSelector;
use os_api::Os;
use os_api::adapters::SystemController;

use crate::adapter::{Adapter, usable};
use crate::messages::Msg;

/// Whether this system has two ways
pub const CHOICE: bool = cfg!(target_os = "linux");

/// How long a start waits for the system's driver to take an adapter that
/// was just plugged in, or that BlueCaster just gave back
pub(crate) const CONTROLLER_WAIT: Duration = Duration::from_secs(2);

/// Settings::adapter_way
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaySetting {
    #[default]
    Auto,
    Direct,
    System,
}

impl WaySetting {
    /// "auto", "direct" or "system"
    pub fn from_key(key: &str) -> Option<WaySetting> {
        match key.trim() {
            "auto" => Some(WaySetting::Auto),
            "direct" => Some(WaySetting::Direct),
            "system" => Some(WaySetting::System),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            WaySetting::Auto => "auto",
            WaySetting::Direct => "direct",
            WaySetting::System => "system",
        }
    }
}

/// The way to one adapter
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// BlueCaster opens the USB device
    Direct,
    /// Through the system's driver, by the controller's name now ("hci0")
    System(String),
    /// Neither works: the message that tells why (`error.adapter_*`)
    Refused(&'static str),
}

/// Whether BlueCaster can run an adapter's chip when it opens the adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chip {
    /// There is no loader for it
    Unsupported,
    /// Its loader finds no firmware file
    NoFirmware,
    /// Runs once BlueCaster's loader has given it its firmware
    Loads,
    /// Runs as it is
    Runs,
}

/// What [`decide`] looks at
#[derive(Debug, Clone, Copy)]
struct Facts<'a> {
    /// None: no USB device
    usb: Option<Usb>,
    /// The system driver's controller of this adapter
    controller: Option<&'a SystemController>,
    helper: Helper,
}

#[derive(Debug, Clone, Copy)]
struct Usb {
    /// [`os_api::Adapters::may_open`]
    may_open: Option<bool>,
    chip: Chip,
    /// A program has it open
    in_use: bool,
}

const NO_ACCESS: Way = Way::Refused("error.adapter_no_access");
/// The adapter to share needs firmware, which only the system's driver loads
pub(crate) const NEEDS_SYSTEM_DRIVER: &str = "error.shared_needs_system_driver";
/// The headset microphone needs the adapter opened directly
pub const MIC_NEEDS_DIRECT: &str = "status.headset_mic_system_driver";
const NOT_SUPPORTED: Way = Way::Refused("error.btstack_not_supported");
const IN_USE: Way = Way::Refused("error.adapter_in_use");

fn decide(setting: WaySetting, f: Facts) -> Way {
    // The setting is about the choice, which only a USB adapter has
    let Some(usb) = f.usb else { return system(f) };
    match setting {
        WaySetting::Direct => direct(usb),
        WaySetting::System => system(f),
        WaySetting::Auto => {
            let (direct, system) = (direct(usb), system(f));
            match (&direct, &system) {
                (Way::Direct, Way::System(_)) if usb.chip != Chip::Runs => system,
                (Way::Direct, _) => direct,
                (_, Way::System(_)) => system,
                // Neither. A chip that would run needs only the access;
                // without a controller the system's way tells nothing.
                _ if f.controller.is_none() => direct,
                _ if usb.chip != Chip::Unsupported && f.helper == Helper::Missing => direct,
                _ => system,
            }
        }
    }
}

fn direct(usb: Usb) -> Way {
    if usb.chip == Chip::Unsupported {
        NOT_SUPPORTED
    } else if usb.may_open == Some(false) {
        NO_ACCESS
    } else {
        // One without its firmware, too: the start says which file it needs
        Way::Direct
    }
}

fn system(f: Facts) -> Way {
    let Some(controller) = f.controller else {
        return if f.usb.is_some_and(|u| u.in_use) { IN_USE } else { NOT_SUPPORTED };
    };
    match f.helper {
        Helper::Missing => Way::Refused("error.adapter_helper_missing"),
        Helper::NotAllowed => Way::Refused("error.adapter_permission"),
        Helper::Ready if controller.blocked => Way::Refused("error.adapter_blocked"),
        Helper::Ready => Way::System(controller.id.clone()),
    }
}

/// The settings [`crate::adapter::scan`] goes by. One for the process, as it
/// uses one main adapter.
struct Setup {
    setting: WaySetting,
    /// The command line's, in place of the setting
    forced: Option<WaySetting>,
    firmware_dir: PathBuf,
}

static SETUP: Mutex<Setup> =
    Mutex::new(Setup { setting: WaySetting::Auto, forced: None, firmware_dir: PathBuf::new() });

fn setup() -> std::sync::MutexGuard<'static, Setup> {
    SETUP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes Settings::adapter_way, at the start and with each change
pub(crate) fn set(key: &str, config_dir: &Path) {
    let mut s = setup();
    s.setting = WaySetting::from_key(key).unwrap_or_default();
    s.firmware_dir = crate::paths::firmware_dir(config_dir);
}

/// The command line's way, for this run (--adapter-way)
pub fn force(way: WaySetting) {
    setup().forced = Some(way);
}

/// The command line's way, in place of Settings::adapter_way in this run
pub fn forced() -> Option<WaySetting> {
    setup().forced
}

fn setting() -> WaySetting {
    let s = setup();
    s.forced.unwrap_or(s.setting)
}

/// Whether the chip's firmware is on this PC, as its loader looks for it.
/// True for a chip that needs none, or that its USB ID does not tell.
fn firmware_there(a: &Adapter, dir: &Path) -> bool {
    let (vid, pid) = (a.device.vid, a.device.pid);
    if let Some(p) = firmware_pick::preflight(a.vendor, vid, pid, dir, crate::stack::realtek_usb_firmware()) {
        return p.available || p.optional;
    }
    let built_in = chips::realtek_other_chip(vid, pid).is_some_and(|c| c.built_in_firmware);
    let chip = a.realtek_pid.filter(|_| !built_in);
    chip.and_then(|p| chips::firmware_present(dir, p, "")).unwrap_or(true)
}

/// Gives each adapter its way, and adds the controllers of the system's
/// driver that no listed USB device stands for (a built-in one that is not
/// on USB)
pub(crate) fn join(adapters: Vec<Adapter>, os: &dyn Os) -> Vec<Adapter> {
    let dir = setup().firmware_dir.clone();
    let firmware = |a: &Adapter| firmware_there(a, &dir);
    join_with(adapters, os, setting(), hci_transport::hci_socket::helper(), &firmware)
}

fn join_with(
    mut adapters: Vec<Adapter>,
    os: &dyn Os,
    setting: WaySetting,
    helper: Helper,
    firmware_there: &dyn Fn(&Adapter) -> bool,
) -> Vec<Adapter> {
    let mut controllers = os.system_controllers();
    for a in &mut adapters {
        let id = &a.device.instance_id;
        let of_this = |c: &SystemController| c.usb_instance_id.as_ref().is_some_and(|u| u.eq_ignore_ascii_case(id));
        let controller = controllers.iter().position(of_this).map(|i| controllers.remove(i));
        let chip = if !crate::stack::runs_chip(a.vendor, a.device.vid, a.device.pid) {
            Chip::Unsupported
        } else if !firmware_there(a) {
            Chip::NoFirmware
        } else if crate::stack::needs_firmware(a.vendor, a.device.vid, a.device.pid) {
            Chip::Loads
        } else {
            Chip::Runs
        };
        let usb = Usb { may_open: os.may_open(id), chip, in_use: a.device.in_use() };
        set_ways(a, setting, Facts { usb: Some(usb), controller: controller.as_ref(), helper });
    }
    adapters.extend(controllers.iter().map(|c| {
        let mut a = listed(c);
        set_ways(&mut a, setting, Facts { usb: None, controller: Some(c), helper });
        a
    }));
    adapters
}

fn set_ways(a: &mut Adapter, setting: WaySetting, facts: Facts) {
    a.auto_way = Some(decide(WaySetting::Auto, facts));
    set_way(a, decide(setting, facts));
}

/// Whether BlueCaster could open the adapter itself, with the access to it: a
/// USB device whose chip its stack runs. No other one carries a headset
/// microphone.
pub fn direct_possible(a: &Adapter) -> bool {
    runs_directly(a.vendor, a.device.vid, a.device.pid)
}

fn runs_directly(vendor: ChipVendor, vid: u16, pid: u16) -> bool {
    vid != 0 && crate::stack::runs_chip(vendor, vid, pid)
}

/// The message for a microphone that did not open because the adapter carries
/// no voice (`msg`), when the way to it is why: `picked` goes through the
/// system's driver, and BlueCaster could open it itself
pub(crate) fn microphone_message(msg: Msg, picked: Option<&SystemPick>) -> Msg {
    let direct = picked.is_some_and(|p| {
        let (vid, pid) = p.ids;
        runs_directly(chips::vendor_for_usb(vid, pid, None), vid, pid)
    });
    if msg.key == "status.headset_mic_adapter_failed" && direct { Msg::new(MIC_NEEDS_DIRECT) } else { msg }
}

fn set_way(a: &mut Adapter, way: Way) {
    if matches!(way, Way::System(_))
        && let Some(tag) = chips::chip_support_tag(a.vendor, a.device.vid, a.device.pid)
        && let Some(name) = a.display_name.strip_suffix(&format!(" [{tag}]"))
    {
        // The system's driver runs it
        a.display_name = name.to_owned();
    }
    a.way = Some(way);
}

/// A controller as an adapter of the list
fn listed(c: &SystemController) -> Adapter {
    let instance_id = c.instance_id();
    // A USB one that the list left out
    let ids = c.usb_instance_id.as_deref().and_then(usb_ids);
    let vendor = ids.map_or(ChipVendor::Unknown, |(vid, pid)| chips::vendor_for_usb(vid, pid, None));
    let name = format!("Bluetooth adapter ({})", c.id);
    let (vid, pid) = ids.unwrap_or_default();
    Adapter {
        display_name: ids.map_or_else(|| name.clone(), |_| chips::display_name(vid, pid, None, vendor)),
        device: UsbDevice {
            instance_id,
            device_path: String::new(),
            vid,
            pid,
            name,
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: Vec::new(),
            compatible_ids: Vec::new(),
            usb_class: None,
            function_classes: Vec::new(),
            driver: DriverInfo::default(),
            driver_kind: DriverKind::WinUsb,
            problem_code: None,
            probe: None,
            status: DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() },
            functions: Vec::new(),
        },
        realtek_pid: None,
        vendor,
        from_driver: None,
        way: None,
        auto_way: None,
    }
}

/// VID and PID in `USB\VID_0BDA&PID_8771\1-4`
fn usb_ids(instance_id: &str) -> Option<(u16, u16)> {
    let (vid, pid) = instance_id.split('\\').nth(1)?.split_once('&')?;
    let hex = |part: &str, name: &str| u16::from_str_radix(part.strip_prefix(name)?, 16).ok();
    Some((hex(vid, "VID_")?, hex(pid, "PID_")?))
}

/// What a stack opens
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pick {
    /// A USB adapter, chosen among them as on other systems, but never one of
    /// `not`: their way is not direct
    Direct {
        not: Vec<String>,
    },
    System(SystemPick),
    /// There are adapters, and none can be used
    Refused {
        key: &'static str,
        instance_id: String,
    },
}

/// The controller of the system's driver a stack uses
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SystemPick {
    pub controller: String,
    pub ids: (u16, u16),
    pub instance_id: String,
}

/// The adapter a stack opens: the one named (`-u`), and no other; else the
/// `chosen` one (Settings::adapter_id) while it can be used, one opened
/// directly, or the first one. None: there is none, which a USB open tells.
pub(crate) fn pick(present: &[Adapter], named: &UsbSelector, chosen: &str) -> Option<Pick> {
    let is = |a: &Adapter, id: &str| a.device.instance_id.eq_ignore_ascii_case(id.trim());
    let asked = |a: &&Adapter| {
        if named.excluded.iter().any(|x| is(a, x)) {
            return false;
        }
        match (&named.instance_id, named.vid_pid) {
            (Some(id), _) => is(a, id),
            (None, Some(ids)) => (a.device.vid, a.device.pid) == ids,
            (None, None) => true,
        }
    };
    let list: Vec<&Adapter> = present.iter().filter(asked).collect();
    let free = || list.iter().copied().filter(|a| usable(a, false) && !a.device.in_use());
    let not_named = named.instance_id.is_none() && named.vid_pid.is_none();
    let first = free()
        .find(|a| not_named && is(a, chosen))
        .or_else(|| free().find(|a| a.way == Some(Way::Direct)))
        .or_else(|| free().next());
    let Some(a) = first else {
        let refused = |a: &&Adapter| match a.way {
            Some(Way::Refused(key)) => Some(Pick::Refused { key, instance_id: a.device.instance_id.clone() }),
            _ => None,
        };
        let of_chosen = list.iter().find(|a| is(a, chosen)).and_then(refused);
        // One a program holds: opening it tells so
        let held = list.iter().any(|a| usable(a, false));
        return of_chosen.or_else(|| list.iter().find_map(refused).filter(|_| !held));
    };
    Some(match &a.way {
        Some(Way::System(name)) => Pick::System(SystemPick {
            controller: name.clone(),
            ids: (a.device.vid, a.device.pid),
            instance_id: a.device.instance_id.clone(),
        }),
        _ => {
            let not = present.iter().filter(|a| a.way != Some(Way::Direct));
            Pick::Direct { not: not.map(|a| a.device.instance_id.clone()).collect() }
        }
    })
}

/// The shared radio's adapter: how its transport names it, and the pick that
/// goes with it
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shared {
    /// `TransportConfig::SharedRadio::adapter`
    pub adapter: String,
    pub pick: Pick,
}

impl Shared {
    pub(crate) fn instance_id(&self) -> &str {
        match &self.pick {
            Pick::System(p) => &p.instance_id,
            Pick::Refused { instance_id, .. } => instance_id,
            Pick::Direct { .. } => &self.adapter,
        }
    }
}

/// The way to the adapter to share (`named`: Settings::shared_radio_adapter,
/// "VID:PID", an instance ID or "hci0"). None: it is not there, or this
/// system has no choice of ways; the transport's open then tells.
pub(crate) fn share(named: &str, filter: bool) -> Option<Shared> {
    if !CHOICE {
        return None;
    }
    let os = crate::os_hooks::os();
    let present = crate::adapter::adapters(false, filter);
    let helper = hci_transport::hci_socket::helper();
    share_in(named, &present, os, setting(), helper)
}

/// The system's driver comes first here: it loads the firmware of any chip,
/// and the shared radio carries no voice, the reason to open an adapter
/// directly. Directly, only a chip that needs no firmware can be shared.
fn share_in(named: &str, present: &[Adapter], os: &dyn Os, setting: WaySetting, helper: Helper) -> Option<Shared> {
    let controllers = os.system_controllers();
    let named = named.trim();
    let by_name = controllers.iter().find(|c| c.id == named).map(SystemController::instance_id);
    let ids = UsbSelector::from_arg(named).ok().and_then(|s| s.vid_pid);
    let is = |a: &&Adapter| match (&by_name, ids) {
        (Some(id), _) => a.device.instance_id.eq_ignore_ascii_case(id),
        (None, Some(ids)) => (a.device.vid, a.device.pid) == ids,
        (None, None) => a.device.instance_id.eq_ignore_ascii_case(named),
    };
    let a = present.iter().filter(is).min_by_key(|a| a.device.in_use())?;
    let id = &a.device.instance_id;
    let controller = controllers.iter().find(|c| c.instance_id().eq_ignore_ascii_case(id));
    let (vid, pid) = (a.device.vid, a.device.pid);
    let on_usb = vid != 0;
    let chip = if crate::stack::runs_chip(a.vendor, vid, pid) && !crate::stack::needs_firmware(a.vendor, vid, pid) {
        Chip::Runs
    } else {
        Chip::Unsupported
    };
    let usb = on_usb.then(|| Usb { may_open: os.may_open(id), chip, in_use: a.device.in_use() });
    let facts = Facts { usb, controller, helper };
    let way = match (setting, usb) {
        (WaySetting::Direct, Some(usb)) => direct(usb),
        (WaySetting::Auto, Some(usb)) => match (system(facts), direct(usb)) {
            (Way::System(name), _) => Way::System(name),
            (_, Way::Direct) => Way::Direct,
            // What to do about the system's way helps any chip
            (refused, _) => refused,
        },
        _ => system(facts),
    };
    Some(match way {
        Way::System(controller) => Shared {
            adapter: controller.clone(),
            pick: Pick::System(SystemPick { controller, ids: (vid, pid), instance_id: id.clone() }),
        },
        Way::Direct => Shared { adapter: id.clone(), pick: Pick::Direct { not: Vec::new() } },
        way @ Way::Refused(key) => {
            let key =
                if on_usb && chip == Chip::Unsupported && way == NOT_SUPPORTED { NEEDS_SYSTEM_DRIVER } else { key };
            Shared { adapter: named.to_owned(), pick: Pick::Refused { key, instance_id: id.clone() } }
        }
    })
}

/// Whether the refused adapter may get a controller of the system's driver
/// in a moment: one just plugged in has none yet
pub(crate) fn may_come(instance_id: &str) -> bool {
    if setting() == WaySetting::Direct || hci_transport::hci_socket::helper() != Helper::Ready {
        return false;
    }
    let present = crate::os_hooks::os().system_controllers();
    !present.iter().any(|c| c.instance_id().eq_ignore_ascii_case(instance_id))
}

/// `-u hci0`: puts the adapter that is hci0 now in place of the name, which
/// may change when the adapter is plugged in again. Unchanged while there is
/// no such controller.
pub(crate) fn resolve(named: &mut UsbSelector) {
    let Some(name) = named.instance_id.as_deref().filter(|n| is_controller_name(n)) else { return };
    let present = crate::os_hooks::os().system_controllers();
    if let Some(c) = present.iter().find(|c| c.id == name) {
        named.instance_id = Some(c.instance_id());
    }
}

/// The name of the controller to open for the adapter `id`; None: its way is
/// direct (or this system has no other)
pub(crate) fn controller_of(id: &str, present: &[Adapter]) -> Option<String> {
    let a = present.iter().find(|a| a.device.instance_id.eq_ignore_ascii_case(id.trim()))?;
    match &a.way {
        Some(Way::System(name)) => Some(name.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
