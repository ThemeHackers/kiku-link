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

/// Win32 errors of an open that tell the device is gone
/// (ERROR_FILE_NOT_FOUND, ERROR_DEVICE_NOT_CONNECTED, ERROR_NO_SUCH_DEVICE)
const GONE_ERRORS: [u32; 3] = [2, 1167, 433];
/// ERROR_ACCESS_DENIED: another program has the adapter open
const IN_USE_ERROR: u32 = 5;

/// The advice for a start that failed with no more to tell. Outside Windows
/// there is no driver to check: the likely cause is that the user may not
/// open the adapter.
pub const START_FAILED: &str = if cfg!(windows) { "error.btstack_init" } else { NO_ACCESS };
const NO_ACCESS: &str = "error.adapter_no_access";

/// The advice for an adapter that something else holds. macOS' own Bluetooth
/// takes USB adapters, and a program cannot take one from it. On Linux the
/// transport takes the adapter from the system's driver, so only another
/// program can hold it.
const HELD: &str = if cfg!(target_os = "macos") { HELD_BY_SYSTEM } else { "error.adapter_in_use" };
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
    if cfg!(windows) { with_drivers(failure, adapters) } else { without_drivers(failure, adapters, HELD) }
}

/// [`diagnose_start`] where adapters need no driver of BlueCaster's: no
/// advice on Windows drivers. `busy`: the message for an adapter that is
/// held, [`HELD`].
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
            if let Some(m) = adapters.iter().find_map(cause) {
                return Some(m);
            }
            if adapters.is_empty() {
                return Some(msg("error.adapter_none"));
            }
            adapters
                .iter()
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
            if *refusal == OpenRefusal::Busy || *code == Some(IN_USE_ERROR) {
                return Some(msg("error.adapter_in_use"));
            }
            let listed = find(instance_id).is_some_and(|a| a.facts.status.present);
            if !listed || *refusal == OpenRefusal::Disconnected || code.is_some_and(|c| GONE_ERRORS.contains(&c)) {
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
pub const KEYS: [&str; 25] = [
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
    fn a_failed_start_names_the_cause() {
        let ok = listed(facts(DriverKind::WinUsb, running()));
        let open = |refusal, code| OpenFailure::Open { instance_id: ID.into(), refusal, code };
        let claim = |refusal, code| OpenFailure::Claim { instance_id: ID.into(), refusal, code };
        // Another program has it
        assert_eq!(diagnosed(open(OpenRefusal::Busy, None), &ok).as_deref(), Some("error.adapter_in_use"));
        assert_eq!(diagnosed(open(OpenRefusal::Other, Some(5)), &ok).as_deref(), Some("error.adapter_in_use"));
        // Unplugged meanwhile
        assert_eq!(diagnosed(open(OpenRefusal::Disconnected, None), &ok).as_deref(), Some("error.adapter_gone"));
        assert_eq!(diagnosed(open(OpenRefusal::Other, Some(1167)), &ok).as_deref(), Some("error.adapter_gone"));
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
