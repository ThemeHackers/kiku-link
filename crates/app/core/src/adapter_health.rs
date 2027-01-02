//! What keeps a Bluetooth adapter from working although its driver looks
//! right, and what fixes it: Device Manager's state of the adapter as
//! AdapterInfo::health (the Adapters screen), and the cause of a failed
//! start of the stack (in place of "check the WinUSB driver").
//!
//! Both are rules on plain values ([`Facts`], hci-transport's
//! [`OpenFailure`]), tested without a device. The messages are the same in
//! both places: an `error.adapter_*` key of app/lang, and the repair the
//! administrator helper can run for it (adapter.repair).

use driver_info::DriverKind;
use driver_info::node::{DevNodeStatus, problem};
use driver_info::usb::UsbDevice;
use driver_info::version::{DriverVer, is_update};
use hci_transport::hci_socket::{OpenFailure as HciSocketFailure, Refusal};
use hci_transport::usb::{OpenFailure, OpenRefusal};
use hci_transport::usb_link::Unavailable;
use ipc::{AdapterHealth, AdapterIssue, Msg, RepairAction};

use crate::silent_adapter::Silent;

/// What the system's error code of a failed open tells
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeMeaning {
    /// The device is gone
    Gone,
    /// Another program has the adapter open
    InUse,
}

/// The code is the system's own: a Win32 error on Windows, an errno elsewhere
/// (the same numbers on Linux and macOS)
fn code_meaning(system: System, code: u32) -> Option<CodeMeaning> {
    let (gone, in_use): (&[u32], u32) = match system {
        // ERROR_FILE_NOT_FOUND, ERROR_DEVICE_NOT_CONNECTED,
        // ERROR_NO_SUCH_DEVICE; ERROR_ACCESS_DENIED
        System::Windows => (&[2, 1167, 433], 5),
        // ENOENT, ENXIO, ENODEV; EBUSY
        System::MacOs | System::Linux => (&[2, 6, 19], 16),
    };
    if code == in_use { Some(CodeMeaning::InUse) } else { gone.contains(&code).then_some(CodeMeaning::Gone) }
}

/// The advice for a start that failed with no more to tell. Outside Windows
/// there is no driver to check: the likely cause is that the user may not
/// open the adapter.
pub const START_FAILED: &str = if cfg!(windows) { "error.btstack_init" } else { NO_ACCESS };
const NO_ACCESS: &str = "error.adapter_no_access";

/// The systems these rules tell apart
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// Adapters need a driver of BlueCaster's: advice on drivers, repairs
    Windows,
    MacOs,
    Linux,
}

impl System {
    pub const HERE: System = if cfg!(windows) {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::MacOs
    } else {
        System::Linux
    };

    /// The advice for an adapter that something else holds. macOS' own
    /// Bluetooth takes USB adapters, and a program cannot take one from it.
    /// On Linux the transport takes the adapter from the system's driver, so
    /// only another program can hold it.
    fn held(self) -> &'static str {
        match self {
            System::MacOs => HELD_BY_SYSTEM,
            System::Windows | System::Linux => "error.adapter_in_use",
        }
    }
}

const HELD_BY_SYSTEM: &str = "error.adapter_system_busy";

/// What the rules look at of one adapter
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Facts {
    pub driver: Option<DriverKind>,
    pub status: DevNodeStatus,
    /// A function of the composite adapter is on WinUSB instead of the
    /// adapter (its interface number)
    pub winusb_function: Option<u8>,
    /// Windows' Bluetooth runs another radio: Windows runs one radio at a
    /// time, so its own driver on this adapter fails with Code 31, which is
    /// no fault of the adapter
    pub other_radio: bool,
    /// The stack could not take the adapter's interface although it is on
    /// WinUSB: the driver is not in effect yet (issue #81)
    pub claim_failed: bool,
    /// A repair of this adapter ran and did not help: the user must act
    pub repair_failed: bool,
    /// A restore left the adapter on WinUSB, and a driver package another
    /// tool generated for it (crate::driver_packages) is still installed
    pub generated_left: bool,
    /// On BlueCaster's own driver while that is turned off
    /// (Settings::own_driver): bound to BlueCaster, but no stack opens it
    pub own_driver_off: bool,
    /// On BlueCaster's own driver, older than the package this BlueCaster
    /// ships
    pub own_driver_outdated: bool,
    /// Bound to BlueCaster, but a network adapter (adapter::not_bluetooth)
    pub not_bluetooth: bool,
    /// Its chip did not answer at the last start of the stack
    /// (crate::silent_adapter)
    pub silent: Option<Silent>,
}

impl Facts {
    /// The facts of a listed device; `own_driver`: Settings::own_driver,
    /// `shipped`: driver_packages::shipped_for
    pub fn of(d: &UsbDevice, own_driver: bool, shipped: Option<DriverVer>) -> Facts {
        Facts {
            driver: Some(d.driver_kind),
            status: d.status,
            winusb_function: d.winusb_function().map(|f| f.interface.unwrap_or(0)),
            own_driver_off: d.driver_kind == DriverKind::OwnDriver && !own_driver,
            own_driver_outdated: d.driver_kind == DriverKind::OwnDriver
                && is_update(shipped, DriverVer::of_device(&d.driver)),
            not_bluetooth: d.driver_kind.is_bluecaster() && crate::adapter::not_bluetooth(d),
            ..Facts::default()
        }
    }
}

fn health(issue: AdapterIssue, message: Msg, fix: Option<RepairAction>) -> Option<AdapterHealth> {
    Some(AdapterHealth { issue, message, fix })
}

fn msg(key: &str) -> Msg {
    Msg::new(key)
}

fn msg_code(key: &str, code: u32) -> Msg {
    Msg { key: key.into(), args: vec![code.to_string()] }
}

/// What keeps the adapter from working, None if nothing does (or nothing
/// BlueCaster can tell: no driver at all shows as such on the card, with
/// its WinUSB button)
pub fn assess(f: &Facts) -> Option<AdapterHealth> {
    let s = &f.status;
    if !s.present {
        return None;
    }
    // Bound to BlueCaster by either method (WinUSB or its own driver)
    let winusb = f.driver.is_some_and(DriverKind::is_bluecaster);
    // Issue #674: WinUSB on the composite adapter's first function
    if f.winusb_function.is_some() {
        return health(AdapterIssue::WrongNode, msg("error.adapter_wrong_node"), Some(RepairAction::MoveDriver));
    }
    // Zadig's package brought it back to WinUSB after a restore
    if f.generated_left && winusb {
        return health(
            AdapterIssue::GeneratedPackage,
            msg("error.adapter_generated_package"),
            Some(RepairAction::RemovePackages),
        );
    }
    // No repair makes it an adapter: the card's Restore original driver
    if f.not_bluetooth {
        return health(AdapterIssue::NotBluetooth, msg("error.adapter_not_bluetooth"), None);
    }
    // The own driver turned off with an adapter still on it: the restore
    // gives it back to Windows (the card's Restore original driver)
    if f.own_driver_off {
        return health(AdapterIssue::OwnDriverOff, msg("error.own_driver_bound_off"), None);
    }
    if s.disabled() {
        return health(AdapterIssue::Disabled, msg("error.adapter_disabled"), Some(RepairAction::Enable));
    }
    // A driver change not in effect: Code 14 or Windows' restart flag, or
    // WinUSB that neither started nor reports a problem, or that the stack
    // could not take
    let not_live = winusb && s.problem.is_none() && (!s.started || f.claim_failed);
    if s.restart_pending() || not_live {
        return if f.repair_failed {
            health(AdapterIssue::RestartPending, msg("error.adapter_replug"), None)
        } else {
            health(AdapterIssue::RestartPending, msg("error.adapter_restart_pending"), Some(RepairAction::Restart))
        };
    }
    let Some(code) = s.problem else {
        // Windows sees nothing wrong with a chip that hangs. On the own
        // driver the core resets the port itself (crate::port_cycle).
        if let Some(silent) = f.silent.filter(|_| f.driver == Some(DriverKind::WinUsb)) {
            let fix = (!silent.reset).then_some(RepairAction::Restart);
            return health(AdapterIssue::NotResponding, msg(silent.message), fix);
        }
        // Nothing is wrong with it. A newer driver than the shipped one is
        // no issue either: the handshake refuses one that does not work.
        return outdated(f);
    };
    match code {
        // The drivers are not installed: the card says "No driver" and
        // offers WinUSB
        problem::FAILED_INSTALL => None,
        // Windows' own driver on the second radio while another runs
        problem::FAILED_ADD if !winusb && f.other_radio => None,
        problem::FAILED_START | problem::FAILED_ADD | problem::FAILED_POST_START => {
            if f.repair_failed {
                health(AdapterIssue::StartFailed, msg_code("error.adapter_faulty", code), None)
            } else {
                health(
                    AdapterIssue::StartFailed,
                    msg_code("error.adapter_start_failed", code),
                    Some(RepairAction::Restart),
                )
            }
        }
        _ if f.repair_failed => health(AdapterIssue::Problem, msg_code("error.adapter_faulty", code), None),
        _ => health(AdapterIssue::Problem, msg_code("error.adapter_problem", code), Some(RepairAction::Restart)),
    }
}

/// AdapterInfo::health of the listed adapter `instance_id`. On Windows that
/// is what the rules on its driver tell (`with_drivers`, [`assess`]). The
/// other systems have no driver to change or repair, so there it is how the
/// last open of this adapter was refused (`failure`), where the user can do
/// something about it. None for a refusal that tells no more: the start's
/// own error stays. Also none for one that was unplugged, as it is listed
/// again.
pub fn card_health(
    system: System,
    instance_id: &str,
    failure: Option<&OpenFailure>,
    with_drivers: impl FnOnce() -> Option<AdapterHealth>,
) -> Option<AdapterHealth> {
    if system == System::Windows {
        return with_drivers();
    }
    let (OpenFailure::Open { instance_id: of, refusal, .. } | OpenFailure::Claim { instance_id: of, refusal, .. }) =
        failure?
    else {
        return None;
    };
    if !of.eq_ignore_ascii_case(instance_id) {
        return None;
    }
    let key = match refusal {
        OpenRefusal::PermissionDenied => NO_ACCESS,
        OpenRefusal::Busy => system.held(),
        OpenRefusal::Disconnected | OpenRefusal::Other => return None,
    };
    health(AdapterIssue::Problem, msg(key), None)
}

/// The update offered for an adapter on an older own driver
fn outdated(f: &Facts) -> Option<AdapterHealth> {
    f.own_driver_outdated
        .then(|| {
            health(AdapterIssue::OwnDriverOutdated, msg("error.driver_outdated"), Some(RepairAction::UpdateDriver))
        })
        .flatten()
}

/// One listed adapter for [`diagnose_start`]
#[derive(Debug, Clone)]
pub struct Listed<'a> {
    pub instance_id: &'a str,
    pub facts: Facts,
}

/// Why the stack could not open an adapter, from how the open failed
/// (hci-transport) and the adapters' state now: the message to show in
/// place of [`START_FAILED`], None when neither tells more
pub fn diagnose_start(failure: Option<&OpenFailure>, adapters: &[Listed]) -> Option<Msg> {
    match System::HERE {
        System::Windows => with_drivers(failure, adapters),
        system => without_drivers(failure, adapters, system.held()),
    }
}

/// [`diagnose_start`] where adapters need no driver of BlueCaster's: no
/// advice on Windows drivers. `busy`: the message for an adapter that is
/// held, [`System::held`].
fn without_drivers(failure: Option<&OpenFailure>, adapters: &[Listed], busy: &str) -> Option<Msg> {
    if let Some(OpenFailure::Open { refusal, .. } | OpenFailure::Claim { refusal, .. }) = failure
        && *refusal == OpenRefusal::PermissionDenied
    {
        return Some(msg(NO_ACCESS));
    }
    with_drivers(failure, adapters).and_then(|m| match m.key.as_str() {
        "error.adapter_in_use" => Some(msg(busy)),
        "error.adapter_none" | "error.adapter_gone" => Some(m),
        // The devices listed are no adapters
        "error.adapter_not_winusb" => Some(msg("error.adapter_none")),
        _ => None,
    })
}

/// [`diagnose_start`] on Windows
fn with_drivers(failure: Option<&OpenFailure>, adapters: &[Listed]) -> Option<Msg> {
    let failure = failure?;
    let find = |id: &str| adapters.iter().find(|a| a.instance_id.eq_ignore_ascii_case(id));
    // An outdated driver explains a refused handshake only
    let cause = |a: &Listed| assess(&a.facts).filter(|h| h.issue != AdapterIssue::OwnDriverOutdated).map(|h| h.message);
    let health_of = |id: &str| find(id).and_then(cause);
    match failure {
        OpenFailure::NoneFound => {
            // A network adapter given WinUSB is no adapter to look for
            let mut adapters = adapters.iter().filter(|a| !a.facts.not_bluetooth).peekable();
            if adapters.peek().is_none() {
                return Some(msg("error.adapter_none"));
            }
            if let Some(m) = adapters.clone().find_map(cause) {
                return Some(m);
            }
            adapters
                .any(|a| !a.facts.driver.is_some_and(DriverKind::is_bluecaster))
                .then(|| msg("error.adapter_not_winusb"))
        }
        OpenFailure::WrongDriver { instance_id, driver } => Some(health_of(instance_id).unwrap_or_else(|| {
            // On the own driver while that is off: listed with it, or not
            // (the facts of another start)
            if driver.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(driver_info::binding::OWN_DRIVER_SERVICE)) {
                msg("error.own_driver_bound_off")
            } else {
                msg("error.adapter_not_winusb")
            }
        })),
        OpenFailure::Open { instance_id, refusal, code } | OpenFailure::Claim { instance_id, refusal, code } => {
            let claim = matches!(failure, OpenFailure::Claim { .. });
            let told = code.and_then(|c| code_meaning(System::HERE, c));
            if *refusal == OpenRefusal::Busy || told == Some(CodeMeaning::InUse) {
                return Some(msg("error.adapter_in_use"));
            }
            let listed = find(instance_id).is_some_and(|a| a.facts.status.present);
            if !listed || *refusal == OpenRefusal::Disconnected || told == Some(CodeMeaning::Gone) {
                return Some(msg("error.adapter_gone"));
            }
            if let Some(m) = health_of(instance_id) {
                return Some(m);
            }
            // WinUSB is on the device, but Windows still runs the old
            // driver: interface 0 cannot be taken (issue #81)
            claim.then(|| msg("error.adapter_restart_pending"))
        }
        OpenFailure::NoHciEndpoints { .. } => Some(msg("error.adapter_wrong_interface")),
        // The driver link's own failures: the adapter's state says nothing
        // about a missing driver or one of another version
        OpenFailure::LinkUnavailable { reason: Unavailable::NotInstalled, .. } => {
            Some(msg("error.driver_package_missing"))
        }
        OpenFailure::LinkUnavailable { reason: Unavailable::Unknown(_), .. } => Some(msg("error.own_driver_unknown")),
        // A core that is not the service (a user's process): the driver's
        // devices let only the service in
        OpenFailure::LinkUnavailable { reason: Unavailable::NeedsService, .. } => {
            Some(msg("error.own_driver_needs_service"))
        }
        // No link to USB adapters on this system: every message here advises
        // on Windows drivers, so the general one stays
        #[cfg(not(windows))]
        OpenFailure::LinkUnavailable { reason: Unavailable::NotSupported, .. } => None,
        // The shipped package is newer: the update makes them match
        OpenFailure::DriverMismatch { instance_id, .. } => Some(
            find(instance_id)
                .and_then(|a| outdated(&a.facts))
                .map_or_else(|| msg("error.own_driver_version"), |h| h.message),
        ),
    }
}

/// Why the controller `name` of the system's driver did not open: the
/// message in place of [`START_FAILED`], None when there is no more to tell
pub fn system_controller_failure(name: &str) -> Option<crate::messages::Msg> {
    let failure = hci_transport::hci_socket::last_open_failure()?;
    let blocked = crate::os_hooks::os().system_controllers().iter().any(|c| c.id == name && c.blocked);
    let key = system_controller_key(failure, blocked);
    tracing::info!("adapter: {name} did not open: {failure} -> {}", key.unwrap_or("no more to tell"));
    key.map(crate::messages::Msg::new)
}

/// `blocked`: the system's wireless switch is off, which a controller that
/// is off may be refused for by another name
fn system_controller_key(failure: HciSocketFailure, blocked: bool) -> Option<&'static str> {
    Some(match failure {
        HciSocketFailure::Refused(Refusal::Permission) => "error.adapter_permission",
        HciSocketFailure::Refused(Refusal::Blocked) => "error.adapter_blocked",
        HciSocketFailure::Refused(Refusal::Busy | Refusal::Other(_)) if blocked => "error.adapter_blocked",
        HciSocketFailure::Refused(Refusal::Busy) => "error.adapter_system_busy",
        HciSocketFailure::Refused(Refusal::Missing | Refusal::BadName) => "error.adapter_none",
        HciSocketFailure::HelperMissing | HciSocketFailure::HelperFailed => "error.adapter_helper_missing",
        HciSocketFailure::Refused(Refusal::Protocol) => "error.adapter_helper_missing",
        HciSocketFailure::Refused(Refusal::Unsupported) | HciSocketFailure::NotSupported => {
            "error.btstack_not_supported"
        }
        HciSocketFailure::Refused(Refusal::Other(_)) => return None,
    })
}

/// Every message these rules give
pub const KEYS: [&str; 26] = [
    NO_ACCESS,
    "error.adapter_permission",
    "error.adapter_system_busy",
    "error.adapter_blocked",
    "error.adapter_helper_missing",
    crate::adapter_way::NEEDS_SYSTEM_DRIVER,
    "error.adapter_wrong_node",
    "error.adapter_generated_package",
    "error.adapter_disabled",
    "error.adapter_restart_pending",
    "error.adapter_replug",
    "error.adapter_start_failed",
    "error.adapter_faulty",
    "error.adapter_problem",
    "error.adapter_none",
    "error.adapter_not_winusb",
    "error.adapter_in_use",
    "error.adapter_gone",
    "error.adapter_wrong_interface",
    "error.adapter_not_bluetooth",
    "error.own_driver_bound_off",
    "error.driver_package_missing",
    "error.own_driver_unknown",
    "error.own_driver_needs_service",
    "error.own_driver_version",
    "error.driver_outdated",
];

/// A message of these rules as the core's own (whose keys are static)
pub fn core_msg(m: &Msg) -> crate::messages::Msg {
    let key = KEYS.iter().find(|k| **k == m.key).copied().unwrap_or(START_FAILED);
    crate::messages::Msg { args: m.args.clone(), ..crate::messages::Msg::new(key) }
}

/// How the open failed, as the log may show it: no instance ID
pub fn failure_summary(failure: &OpenFailure) -> String {
    match failure {
        OpenFailure::NoneFound => "no adapter found".into(),
        OpenFailure::WrongDriver { driver, .. } => format!("not on WinUSB (driver {driver:?})"),
        OpenFailure::Open { refusal, code, .. } => format!("open refused ({refusal:?}, error {code:?})"),
        OpenFailure::Claim { refusal, code, .. } => format!("interface 0 refused ({refusal:?}, error {code:?})"),
        OpenFailure::NoHciEndpoints { .. } => "interface 0 has no HCI endpoints".into(),
        OpenFailure::LinkUnavailable { method, reason } => format!("link method {method:?} not available: {reason}"),
        OpenFailure::DriverMismatch { mismatch, .. } => format!("driver refused: {mismatch}"),
    }
}

/// The request error code for a stack that could not start: "no adapter
/// on WinUSB" has its own (the UI offers WinUSB for it)
pub fn init_error_code(message: &Msg) -> &'static str {
    if message.key == "error.adapter_not_winusb" { "adapter.driver_missing" } else { "adapter.init_failed" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running() -> DevNodeStatus {
        DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() }
    }

    fn with_problem(code: u32) -> DevNodeStatus {
        DevNodeStatus { started: false, problem: Some(code), ..running() }
    }

    fn facts(driver: DriverKind, status: DevNodeStatus) -> Facts {
        Facts { driver: Some(driver), status, ..Facts::default() }
    }

    fn key(f: &Facts) -> Option<(AdapterIssue, String, Vec<String>, Option<RepairAction>)> {
        assess(f).map(|h| (h.issue, h.message.key, h.message.args, h.fix))
    }

    #[test]
    fn a_working_adapter_has_nothing_to_tell() {
        assert_eq!(assess(&facts(DriverKind::WinUsb, running())), None);
        assert_eq!(assess(&facts(DriverKind::Bluetooth, running())), None);
        // Not plugged in: not listed, nothing to tell
        assert_eq!(assess(&Facts::default()), None);
    }

    #[test]
    fn each_problem_code_gets_its_message_and_fix() {
        use AdapterIssue::*;
        let s = |k: &str| k.to_string();
        assert_eq!(
            key(&facts(DriverKind::WinUsb, with_problem(problem::DISABLED))),
            Some((Disabled, s("error.adapter_disabled"), vec![], Some(RepairAction::Enable)))
        );
        assert_eq!(
            key(&facts(DriverKind::WinUsb, with_problem(problem::NEED_RESTART))),
            Some((RestartPending, s("error.adapter_restart_pending"), vec![], Some(RepairAction::Restart)))
        );
        for code in [problem::FAILED_START, problem::FAILED_ADD, problem::FAILED_POST_START] {
            assert_eq!(
                key(&facts(DriverKind::WinUsb, with_problem(code))),
                Some((
                    StartFailed,
                    s("error.adapter_start_failed"),
                    vec![code.to_string()],
                    Some(RepairAction::Restart)
                )),
                "code {code}"
            );
        }
        // No driver: the card's own "No driver" and its WinUSB button
        assert_eq!(assess(&facts(DriverKind::None, with_problem(problem::FAILED_INSTALL))), None);
        // Anything else: the code, and a restart to try
        assert_eq!(
            key(&facts(DriverKind::WinUsb, with_problem(39))),
            Some((Problem, s("error.adapter_problem"), vec![s("39")], Some(RepairAction::Restart)))
        );
    }

    #[test]
    fn winusb_not_in_effect_is_a_pending_restart() {
        // Windows' restart flag without a problem code
        let pending = DevNodeStatus { need_restart: true, ..running() };
        assert_eq!(assess(&facts(DriverKind::WinUsb, pending)).map(|h| h.issue), Some(AdapterIssue::RestartPending));
        // WinUSB that did not start, with no problem code
        let idle = DevNodeStatus { started: false, ..running() };
        assert_eq!(assess(&facts(DriverKind::WinUsb, idle)).map(|h| h.issue), Some(AdapterIssue::RestartPending));
        // ... which is normal for Windows' driver on a second radio
        assert_eq!(assess(&facts(DriverKind::Bluetooth, idle)), None);
        // The stack could not take its interface (error 50, issue #81)
        let f = Facts { claim_failed: true, ..facts(DriverKind::WinUsb, running()) };
        assert_eq!(assess(&f).map(|h| h.issue), Some(AdapterIssue::RestartPending));
    }

    #[test]
    fn a_repair_that_did_not_help_leaves_it_to_the_user() {
        let failed = |status| Facts { repair_failed: true, ..facts(DriverKind::WinUsb, status) };
        let h = assess(&failed(with_problem(problem::NEED_RESTART))).unwrap();
        assert_eq!((h.message.key.as_str(), h.fix), ("error.adapter_replug", None));
        let h = assess(&failed(with_problem(problem::FAILED_POST_START))).unwrap();
        assert_eq!((h.message.key.as_str(), h.fix), ("error.adapter_faulty", None));
        assert_eq!(h.message.args, ["43"]);
        let h = assess(&failed(with_problem(39))).unwrap();
        assert_eq!((h.message.key.as_str(), h.fix), ("error.adapter_faulty", None));
        // Enabling is always offered: the user disabled it again
        assert_eq!(assess(&failed(with_problem(problem::DISABLED))).unwrap().fix, Some(RepairAction::Enable));
    }

    #[test]
    fn a_chip_that_does_not_answer_is_offered_one_restart() {
        let silent = |reset| Some(Silent { message: "error.btstack_no_answer", reset });
        let on = |driver, silent| Facts { silent, ..facts(driver, running()) };
        let told = |fix| Some((AdapterIssue::NotResponding, "error.btstack_no_answer".to_string(), vec![], fix));
        assert_eq!(key(&on(DriverKind::WinUsb, silent(false))), told(Some(RepairAction::Restart)));
        // The reset did not help: the user's step
        assert_eq!(key(&on(DriverKind::WinUsb, silent(true))), told(None));
        // Given back to Windows meanwhile, or reset by the core itself
        assert_eq!(key(&on(DriverKind::Bluetooth, silent(false))), None);
        assert_eq!(key(&on(DriverKind::OwnDriver, silent(false))), None);
        // What Windows tells comes first
        let failed = Facts { silent: silent(false), ..facts(DriverKind::WinUsb, with_problem(43)) };
        assert_eq!(assess(&failed).unwrap().issue, AdapterIssue::StartFailed);
    }

    #[test]
    fn code_31_of_windows_driver_beside_another_radio_is_no_fault() {
        let f = Facts { other_radio: true, ..facts(DriverKind::Bluetooth, with_problem(problem::FAILED_ADD)) };
        assert_eq!(assess(&f), None);
        // Alone, or on WinUSB, it is
        let alone = Facts { other_radio: false, ..f.clone() };
        assert_eq!(assess(&alone).map(|h| h.issue), Some(AdapterIssue::StartFailed));
        let winusb = Facts { driver: Some(DriverKind::WinUsb), ..f };
        assert_eq!(assess(&winusb).map(|h| h.issue), Some(AdapterIssue::StartFailed));
    }

    #[test]
    fn winusb_on_a_function_is_moved_to_the_adapter() {
        let f = Facts { winusb_function: Some(0), ..facts(DriverKind::Other, running()) };
        let h = assess(&f).unwrap();
        assert_eq!((h.issue, h.fix), (AdapterIssue::WrongNode, Some(RepairAction::MoveDriver)));
        assert_eq!(h.message.key, "error.adapter_wrong_node");
    }

    #[test]
    fn a_generated_package_left_after_a_restore_is_offered_for_removal() {
        let f = Facts { generated_left: true, ..facts(DriverKind::WinUsb, running()) };
        let h = assess(&f).unwrap();
        assert_eq!((h.issue, h.fix), (AdapterIssue::GeneratedPackage, Some(RepairAction::RemovePackages)));
        assert_eq!(h.message.key, "error.adapter_generated_package");
        // Back in Windows meanwhile (by hand): nothing to say
        assert_eq!(assess(&Facts { generated_left: true, ..facts(DriverKind::Bluetooth, running()) }), None);
        // The function on WinUSB comes first: moving it is the fix
        let both = Facts { winusb_function: Some(0), ..f };
        assert_eq!(assess(&both).map(|h| h.issue), Some(AdapterIssue::WrongNode));
    }

    const ID: &str = r"USB\VID_0BDA&PID_8771\00E04C239987";

    fn listed(facts: Facts) -> Vec<Listed<'static>> {
        vec![Listed { instance_id: ID, facts }]
    }

    fn diagnosed(failure: OpenFailure, adapters: &[Listed]) -> Option<String> {
        with_drivers(Some(&failure), adapters).map(|m| m.key)
    }

    #[test]
    fn a_controller_of_the_systems_driver_tells_what_to_do() {
        let told = |r| system_controller_key(HciSocketFailure::Refused(r), false);
        assert_eq!(told(Refusal::Permission), Some("error.adapter_permission"));
        assert_eq!(told(Refusal::Busy), Some("error.adapter_system_busy"));
        assert_eq!(told(Refusal::Missing), Some("error.adapter_none"));
        assert_eq!(told(Refusal::Blocked), Some("error.adapter_blocked"));
        assert_eq!(told(Refusal::Unsupported), Some("error.btstack_not_supported"));
        assert_eq!(told(Refusal::Protocol), Some("error.adapter_helper_missing"));
        assert_eq!(told(Refusal::Other(22)), None);
        assert_eq!(system_controller_key(HciSocketFailure::HelperMissing, true), Some("error.adapter_helper_missing"));
        let off = |r| system_controller_key(HciSocketFailure::Refused(r), true);
        assert_eq!(off(Refusal::Busy), Some("error.adapter_blocked"));
        assert_eq!(off(Refusal::Permission), Some("error.adapter_permission"));
        // The Connect page takes each of them for the adapter's
        for r in [Refusal::Permission, Refusal::Busy, Refusal::Blocked, Refusal::Protocol] {
            assert!(crate::service::is_start_error(told(r).unwrap()));
        }
    }

    #[test]
    fn without_windows_drivers_no_message_names_one() {
        let ok = listed(facts(DriverKind::WinUsb, running()));
        let other = listed(facts(DriverKind::Other, running()));
        let told = |f: OpenFailure, adapters: &[Listed]| {
            without_drivers(Some(&f), adapters, "error.adapter_in_use").map(|m| m.key)
        };
        let open = |refusal, code| OpenFailure::Open { instance_id: ID.into(), refusal, code };
        let claim = |refusal, code| OpenFailure::Claim { instance_id: ID.into(), refusal, code };
        // errno EACCES of the open, EPERM of the claim
        assert_eq!(told(open(OpenRefusal::PermissionDenied, Some(13)), &ok).as_deref(), Some(NO_ACCESS));
        assert_eq!(told(claim(OpenRefusal::PermissionDenied, Some(1)), &ok).as_deref(), Some(NO_ACCESS));
        assert_eq!(told(claim(OpenRefusal::Busy, Some(16)), &ok).as_deref(), Some("error.adapter_in_use"));
        assert_eq!(told(open(OpenRefusal::Disconnected, Some(19)), &ok).as_deref(), Some("error.adapter_gone"));
        assert_eq!(told(OpenFailure::NoneFound, &other).as_deref(), Some("error.adapter_none"));
        // Windows' advice (restart it, restore the driver) is left out
        assert_eq!(told(claim(OpenRefusal::Other, Some(22)), &ok), None);
        assert_eq!(told(OpenFailure::NoHciEndpoints { instance_id: ID.into() }, &ok), None);
        assert_eq!(without_drivers(None, &ok, HELD_BY_SYSTEM), None);
        // macOS: kIOReturnExclusiveAccess of the claim
        let held = claim(OpenRefusal::Busy, Some(0xE000_02C5));
        let told = without_drivers(Some(&held), &ok, HELD_BY_SYSTEM).map(|m| m.key);
        assert_eq!(told.as_deref(), Some("error.adapter_system_busy"));
    }

    #[test]
    fn a_card_advises_on_drivers_on_windows_only() {
        let open = |refusal| OpenFailure::Open { instance_id: ID.into(), refusal, code: None };
        let claim = |refusal| OpenFailure::Claim { instance_id: ID.to_lowercase(), refusal, code: None };
        // What Windows' rules make of any refused claim but a busy one
        let pending = || assess(&Facts { claim_failed: true, ..facts(DriverKind::WinUsb, running()) });
        let card = |system, f: &OpenFailure| card_health(system, ID, Some(f), pending);
        let refusals =
            [OpenRefusal::PermissionDenied, OpenRefusal::Busy, OpenRefusal::Disconnected, OpenRefusal::Other];
        for refusal in refusals {
            for f in [open(refusal), claim(refusal)] {
                let windows = card(System::Windows, &f).unwrap();
                assert_eq!((windows.issue, windows.fix), (AdapterIssue::RestartPending, Some(RepairAction::Restart)));
                for system in [System::MacOs, System::Linux] {
                    let told = card(system, &f);
                    let expected = match refusal {
                        OpenRefusal::PermissionDenied => Some(NO_ACCESS),
                        OpenRefusal::Busy if system == System::MacOs => Some("error.adapter_system_busy"),
                        OpenRefusal::Busy => Some("error.adapter_in_use"),
                        OpenRefusal::Disconnected | OpenRefusal::Other => None,
                    };
                    assert_eq!(told.as_ref().map(|h| h.message.key.as_str()), expected, "{system:?} {f:?}");
                    // Nothing to repair, and no restart to wait for
                    assert!(told.is_none_or(|h| h.issue == AdapterIssue::Problem && h.fix.is_none()));
                    // The start says the same, so the page tells it once
                    if expected.is_some() {
                        let adapters = listed(facts(DriverKind::WinUsb, running()));
                        let start = without_drivers(Some(&f), &adapters, system.held()).map(|m| m.key);
                        assert_eq!(start.as_deref(), expected);
                    }
                }
            }
        }
        for system in [System::MacOs, System::Linux] {
            // Another adapter's refusal, no refusal, or none of an adapter
            assert_eq!(card_health(system, "other", Some(&claim(OpenRefusal::Busy)), pending), None);
            assert_eq!(card_health(system, ID, None, pending), None);
            assert_eq!(card(system, &OpenFailure::NoneFound), None);
        }
    }

    #[test]
    fn an_error_code_is_read_as_the_systems_own() {
        use CodeMeaning::{Gone, InUse};
        assert_eq!(code_meaning(System::Windows, 5), Some(InUse));
        for gone in [2, 1167, 433] {
            assert_eq!(code_meaning(System::Windows, gone), Some(Gone));
        }
        assert_eq!(code_meaning(System::Windows, 16), None);
        for system in [System::MacOs, System::Linux] {
            // An I/O error there, not "access denied"
            assert_eq!(code_meaning(system, 5), None);
            assert_eq!(code_meaning(system, 16), Some(InUse));
            for gone in [2, 6, 19] {
                assert_eq!(code_meaning(system, gone), Some(Gone));
            }
            assert_eq!(code_meaning(system, 1167), None);
        }
    }

    #[test]
    fn a_failed_start_names_the_cause() {
        let ok = listed(facts(DriverKind::WinUsb, running()));
        let open = |refusal, code| OpenFailure::Open { instance_id: ID.into(), refusal, code };
        let claim = |refusal, code| OpenFailure::Claim { instance_id: ID.into(), refusal, code };
        // Another program has it
        assert_eq!(diagnosed(open(OpenRefusal::Busy, None), &ok).as_deref(), Some("error.adapter_in_use"));
        // The codes of the system the tests run on
        let (in_use, gone) = if cfg!(windows) { (5, 1167) } else { (16, 19) };
        assert_eq!(diagnosed(open(OpenRefusal::Other, Some(in_use)), &ok).as_deref(), Some("error.adapter_in_use"));
        // Unplugged meanwhile
        assert_eq!(diagnosed(open(OpenRefusal::Disconnected, None), &ok).as_deref(), Some("error.adapter_gone"));
        assert_eq!(diagnosed(open(OpenRefusal::Other, Some(gone)), &ok).as_deref(), Some("error.adapter_gone"));
        assert_eq!(diagnosed(open(OpenRefusal::Other, None), &[]).as_deref(), Some("error.adapter_gone"));
        // WinUSB assigned, Windows still runs the old driver (error 50)
        assert_eq!(
            diagnosed(claim(OpenRefusal::Other, Some(50)), &ok).as_deref(),
            Some("error.adapter_restart_pending")
        );
        // An open that failed otherwise on a healthy adapter: nothing more
        assert_eq!(diagnosed(open(OpenRefusal::Other, Some(31)), &ok), None);
        // Its state tells: disabled, problem code
        let disabled = listed(facts(DriverKind::WinUsb, with_problem(problem::DISABLED)));
        assert_eq!(diagnosed(open(OpenRefusal::Other, Some(31)), &disabled).as_deref(), Some("error.adapter_disabled"));
        let code43 = listed(facts(DriverKind::WinUsb, with_problem(problem::FAILED_POST_START)));
        assert_eq!(diagnosed(claim(OpenRefusal::Other, None), &code43).as_deref(), Some("error.adapter_start_failed"));
        // Not the Bluetooth interface
        assert_eq!(
            diagnosed(OpenFailure::NoHciEndpoints { instance_id: ID.into() }, &ok).as_deref(),
            Some("error.adapter_wrong_interface")
        );
        // The driver link's own failures: the adapter's state tells nothing
        let unavailable = OpenFailure::LinkUnavailable {
            method: hci_transport::LinkMethod::Driver,
            reason: hci_transport::usb_link::Unavailable::NotInstalled,
        };
        assert_eq!(diagnosed(unavailable.clone(), &ok).as_deref(), Some("error.driver_package_missing"));
        let unknown = OpenFailure::LinkUnavailable {
            method: hci_transport::LinkMethod::Driver,
            reason: hci_transport::usb_link::Unavailable::Unknown("error 5".into()),
        };
        assert_eq!(diagnosed(unknown, &ok).as_deref(), Some("error.own_driver_unknown"));
        // A core outside the service: the service, not "in use"
        let needs_service = OpenFailure::LinkUnavailable {
            method: hci_transport::LinkMethod::Driver,
            reason: hci_transport::usb_link::Unavailable::NeedsService,
        };
        assert_eq!(diagnosed(needs_service.clone(), &ok).as_deref(), Some("error.own_driver_needs_service"));
        assert!(failure_summary(&needs_service).starts_with("link method Driver not available: this process may not"));
        assert_eq!(init_error_code(&msg("error.own_driver_needs_service")), "adapter.init_failed");
        assert_eq!(
            failure_summary(&unavailable),
            "link method Driver not available: the BlueCaster driver is not installed"
        );
        let mismatch = OpenFailure::DriverMismatch {
            instance_id: ID.into(),
            mismatch: driver_proto::Mismatch::Major { driver: 2, app: 1 },
        };
        assert_eq!(diagnosed(mismatch.clone(), &ok).as_deref(), Some("error.own_driver_version"));
        // On the own driver while that is off: the start names it, and so
        // does the card
        let wrong = OpenFailure::WrongDriver { instance_id: ID.into(), driver: Some("BlueCasterUsb".into()) };
        assert_eq!(diagnosed(wrong.clone(), &[]).as_deref(), Some("error.own_driver_bound_off"));
        let off = listed(Facts { own_driver_off: true, ..facts(DriverKind::OwnDriver, running()) });
        assert_eq!(diagnosed(wrong, &off).as_deref(), Some("error.own_driver_bound_off"));
        assert_eq!(
            key(&off[0].facts),
            Some((AdapterIssue::OwnDriverOff, "error.own_driver_bound_off".into(), vec![], None))
        );
        // On, it is an adapter like one on WinUSB
        assert_eq!(assess(&facts(DriverKind::OwnDriver, running())), None);
        assert!(failure_summary(&mismatch).starts_with("driver refused: driver protocol 2"));
        // No failure recorded (another transport): no diagnosis
        assert_eq!(diagnose_start(None, &ok), None);
    }

    #[test]
    fn an_older_own_driver_is_offered_the_update() {
        let ver = |t: &str| DriverVer::parse(t);
        let device = |version: &str, day: u8| {
            let mut d = driver_info::usb::UsbDevice {
                instance_id: ID.into(),
                device_path: String::new(),
                vid: 0x0BDA,
                pid: 0x8771,
                name: String::new(),
                bus_reported_name: None,
                manufacturer: String::new(),
                hardware_ids: Vec::new(),
                compatible_ids: Vec::new(),
                usb_class: None,
                function_classes: Vec::new(),
                driver: Default::default(),
                driver_kind: DriverKind::OwnDriver,
                problem_code: None,
                probe: None,
                status: running(),
                functions: Vec::new(),
            };
            d.driver.version = version.into();
            d.driver.date = Some(driver_info::version::DriverDate { year: 2026, month: 12, day });
            d
        };
        let shipped = ver("12/22/2026,0.2.0.0");
        let old = Facts::of(&device("0.1.0.0", 20), true, shipped);
        assert_eq!(
            key(&old),
            Some((
                AdapterIssue::OwnDriverOutdated,
                "error.driver_outdated".into(),
                vec![],
                Some(RepairAction::UpdateDriver)
            ))
        );
        // The same, a newer one, or no package to update to: nothing to tell
        assert_eq!(assess(&Facts::of(&device("0.2.0.0", 22), true, shipped)), None);
        assert_eq!(assess(&Facts::of(&device("0.3.0.0", 24), true, shipped)), None);
        assert_eq!(assess(&Facts::of(&device("0.1.0.0", 20), true, None)), None);
        // WinUSB has no version of ours
        let winusb = UsbDevice { driver_kind: DriverKind::WinUsb, ..device("0.1.0.0", 20) };
        assert_eq!(assess(&Facts::of(&winusb, true, shipped)), None);
        // What keeps the adapter from working comes first
        let off = Facts::of(&device("0.1.0.0", 20), false, shipped);
        assert_eq!(assess(&off).map(|h| h.issue), Some(AdapterIssue::OwnDriverOff));
        let disabled = Facts { status: with_problem(problem::DISABLED), ..old.clone() };
        assert_eq!(assess(&disabled).map(|h| h.issue), Some(AdapterIssue::Disabled));
        // The handshake refused it: the update is the way out
        let mismatch = OpenFailure::DriverMismatch {
            instance_id: ID.into(),
            mismatch: driver_proto::Mismatch::Major { driver: 1, app: 2 },
        };
        assert_eq!(diagnosed(mismatch, &listed(old.clone())).as_deref(), Some("error.driver_outdated"));
        // Any other failure has another cause
        let open = OpenFailure::Open { instance_id: ID.into(), refusal: OpenRefusal::Other, code: Some(31) };
        assert_eq!(diagnosed(open, &listed(old.clone())), None);
        assert_eq!(diagnosed(OpenFailure::NoneFound, &listed(old)), None);
    }

    #[test]
    fn a_network_adapter_on_winusb_says_so_and_is_never_the_cause() {
        let network = Facts { not_bluetooth: true, ..facts(DriverKind::WinUsb, running()) };
        let told = Some((AdapterIssue::NotBluetooth, "error.adapter_not_bluetooth".to_string(), vec![], None));
        assert_eq!(key(&network), told);
        // No repair helps, whatever Windows tells of it
        let failed = Facts { status: with_problem(problem::FAILED_START), ..network.clone() };
        assert_eq!(key(&failed), told);
        let off = Facts { own_driver_off: true, driver: Some(DriverKind::OwnDriver), ..network.clone() };
        assert_eq!(key(&off), told);
        // Alone, there is no adapter; beside one, that one is the cause
        let none_found = |all: Vec<Facts>| {
            let adapters: Vec<_> = all.into_iter().flat_map(listed).collect();
            diagnosed(OpenFailure::NoneFound, &adapters)
        };
        assert_eq!(none_found(vec![network.clone()]).as_deref(), Some("error.adapter_none"));
        let windows = facts(DriverKind::Bluetooth, running());
        assert_eq!(none_found(vec![network.clone(), windows]).as_deref(), Some("error.adapter_not_winusb"));
        let disabled = facts(DriverKind::WinUsb, with_problem(problem::DISABLED));
        assert_eq!(none_found(vec![network, disabled]).as_deref(), Some("error.adapter_disabled"));
    }

    #[test]
    fn messages_reach_the_core_with_their_key_and_code() {
        for key in KEYS {
            assert_eq!(core_msg(&msg(key)).key, key);
        }
        let m = core_msg(&msg_code("error.adapter_start_failed", 43));
        assert_eq!((m.key, m.args), ("error.adapter_start_failed", vec!["43".to_string()]));
        assert_eq!(core_msg(&msg("error.other")).key, START_FAILED);
        // Every key has its English text
        for key in KEYS {
            assert_ne!(crate::messages::Msg::new(key).english(), key, "{key} missing from en.json");
        }
    }

    #[test]
    fn no_adapter_on_winusb_is_told_as_such_or_by_its_state() {
        let windows = listed(facts(DriverKind::Bluetooth, running()));
        let wrong = OpenFailure::WrongDriver { instance_id: ID.into(), driver: Some("BTHUSB".into()) };
        assert_eq!(diagnosed(wrong.clone(), &windows).as_deref(), Some("error.adapter_not_winusb"));
        assert_eq!(diagnosed(OpenFailure::NoneFound, &windows).as_deref(), Some("error.adapter_not_winusb"));
        assert_eq!(init_error_code(&msg("error.adapter_not_winusb")), "adapter.driver_missing");
        assert_eq!(init_error_code(&msg("error.adapter_in_use")), "adapter.init_failed");
        // The composite adapter's function has WinUSB (issue #674)
        let composite = listed(Facts { winusb_function: Some(0), ..facts(DriverKind::Other, running()) });
        assert_eq!(diagnosed(wrong, &composite).as_deref(), Some("error.adapter_wrong_node"));
        assert_eq!(diagnosed(OpenFailure::NoneFound, &composite).as_deref(), Some("error.adapter_wrong_node"));
        // Nothing plugged in
        assert_eq!(diagnosed(OpenFailure::NoneFound, &[]).as_deref(), Some("error.adapter_none"));
        // On WinUSB and fine, yet none found (filtered out): nothing more
        assert_eq!(diagnosed(OpenFailure::NoneFound, &listed(facts(DriverKind::WinUsb, running()))), None);
    }
}
