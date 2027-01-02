//! The adapter handed over between Windows and BlueCaster from the tray menu
//! and the shortcut keys (issue #1225): the same work as adapter.restore_driver
//! and adapter.assign, without the window.
//!
//! [`offered`] decides what the tray menu offers, and [`step`] what is done.
//! The window asks before some hand-overs (a driver package to remove, a
//! restore that would not reach Windows' driver, BlueCaster's own driver, a
//! keyboard that Windows would lose). Those are never decided here: the
//! window opens on its Adapters page instead ([`Step::Ask`]).

use std::sync::Arc;

use ipc::{AdapterInfo, AdapterIssue, AdapterState, BindingMethod, ErrorInfo, Method, RestoreOutlook};
use serde_json::Value;

use crate::state::CoreState;

/// Who gets the adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    Windows,
    BlueCaster,
}

/// What a hand-over does
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// The adapter with this instance ID back to Windows
    Release(String),
    /// The adapter with this instance ID to BlueCaster, then connect
    Bind(String),
    /// BlueCaster has it already: only connect
    Connect,
    /// Windows has it already
    Nothing,
    /// The user decides in the window; why, for the log
    Ask(&'static str),
}

/// The adapter a hand-over is about
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target<'a> {
    /// BlueCaster has this one
    Ours(&'a AdapterInfo),
    /// Windows has this one, which BlueCaster used before
    Theirs(&'a AdapterInfo),
    /// More than one to choose from, all with this owner
    Several(Owner),
    None,
}

/// The adapter in use, else the one chosen on the Adapters page (`chosen`:
/// Settings.adapter_id), else the only one BlueCaster has, else the only one
/// it used before
fn target<'a>(state: &'a AdapterState, chosen: &str) -> Target<'a> {
    let listed = || state.adapters.iter().filter(|a| !a.not_bluetooth());
    let same = |a: &AdapterInfo, id: &str| a.instance_id.eq_ignore_ascii_case(id.trim());
    if let Some(active) = &state.active {
        let in_use = listed().find(|a| {
            a.usable()
                && match &state.active_instance {
                    Some(id) => same(a, id),
                    None => (a.vid, a.pid) == (active.vid, active.pid),
                }
        });
        if let Some(a) = in_use {
            return Target::Ours(a);
        }
    }
    if !chosen.trim().is_empty()
        && let Some(a) = listed().find(|a| same(a, chosen))
    {
        return if a.usable() { Target::Ours(a) } else { Target::Theirs(a) };
    }
    let one = |mut of: Vec<&'a AdapterInfo>, owner| match of.len() {
        0 => None,
        1 => of.pop().map(|a| if owner == Owner::BlueCaster { Target::Ours(a) } else { Target::Theirs(a) }),
        _ => Some(Target::Several(owner)),
    };
    // AdapterInfo::le_audio is known once BlueCaster ran on the adapter: one
    // it never had is not offered from the tray
    one(listed().filter(|a| a.usable()).collect(), Owner::BlueCaster)
        .or_else(|| one(listed().filter(|a| a.le_audio.is_some()).collect(), Owner::Windows))
        .unwrap_or(Target::None)
}

/// Who the tray menu offers to give the adapter to; None: no such entry
pub(crate) fn offered(state: &AdapterState, chosen: &str) -> Option<Owner> {
    match target(state, chosen) {
        Target::Ours(_) | Target::Several(Owner::BlueCaster) => Some(Owner::Windows),
        Target::Theirs(_) | Target::Several(Owner::Windows) => Some(Owner::BlueCaster),
        Target::None => None,
    }
}

/// Why the window has to ask before `a` goes back to Windows
fn ask_before_release(a: &AdapterInfo) -> Option<&'static str> {
    let Some(p) = &a.driver_packages else { return Some("the driver packages are not read yet") };
    if p.generated.iter().any(|g| !g.in_use_elsewhere) {
        return Some("another tool's driver package goes with the restore");
    }
    // Windows would put it on that package again
    (p.restore_outlook == Some(RestoreOutlook::Generated)).then_some("another tool's driver package blocks the restore")
}

/// Why the window has to ask before BlueCaster takes `a`
fn ask_before_bind(a: &AdapterInfo, own_driver: bool) -> Option<&'static str> {
    if own_driver {
        return Some("BlueCaster's own driver is on");
    }
    if a.vendor_note.as_ref().is_some_and(|n| n.key == "firmware.vendor_unsupported") {
        return Some("BlueCaster does not support the adapter");
    }
    a.health
        .as_ref()
        .is_some_and(|h| h.issue != AdapterIssue::OwnDriverOutdated)
        .then_some("something keeps the adapter from working")
}

/// What giving the adapter to `to` does. `own_driver`: BlueCaster's own
/// driver is turned on (developer mode).
pub(crate) fn step(state: &AdapterState, chosen: &str, own_driver: bool, to: Owner) -> Step {
    let or_ask = |why: Option<&'static str>, go: Step| why.map_or(go, Step::Ask);
    match (target(state, chosen), to) {
        (Target::Ours(a), Owner::Windows) => or_ask(ask_before_release(a), Step::Release(a.instance_id.clone())),
        (Target::Theirs(a), Owner::BlueCaster) => {
            or_ask(ask_before_bind(a, own_driver), Step::Bind(a.instance_id.clone()))
        }
        (Target::Ours(_) | Target::Several(Owner::BlueCaster), Owner::BlueCaster) => Step::Connect,
        (Target::Several(o), to) if o != to => Step::Ask("more than one adapter to choose from"),
        (Target::Theirs(_) | Target::Several(_), Owner::Windows) => Step::Nothing,
        (Target::None, Owner::Windows) => Step::Nothing,
        (Target::None, Owner::BlueCaster) | (Target::Several(_), Owner::BlueCaster) => {
            Step::Ask("no adapter that BlueCaster used before")
        }
    }
}

/// Windows would lose more than headphones with the adapter: a keyboard, a
/// mouse or a phone paired through it. The window names them first.
pub(crate) fn windows_needs(instance_id: &str) -> bool {
    crate::system::bt_paired::devices_through(instance_id).iter().any(|d| !d.is_a2dp_sink())
}

/// The adapter back to Windows, as adapter.restore_driver does it. Blocks
/// until the helper ended (the administrator prompt first).
pub(crate) fn release(state: &Arc<CoreState>, instance_id: &str) -> Result<(), ErrorInfo> {
    if bluecaster_core::paths::service_mode() {
        // Service mode: only an elevated client may ask, as from the window
        let call = Method::AdapterRestoreDriver { instance_id: instance_id.into(), remove_packages: None };
        crate::rules::run_as_admin(&call, &**state, true)?;
    } else {
        crate::driver::restore(state, instance_id, &[])?;
    }
    Ok(())
}

/// The adapter to BlueCaster, as adapter.assign does it. Blocks as
/// [`release`]. True: Windows loads the driver only after a replug or a
/// restart.
pub(crate) fn bind(state: &Arc<CoreState>, instance_id: &str) -> Result<bool, ErrorInfo> {
    let method = BindingMethod::Winusb;
    let list = if bluecaster_core::paths::service_mode() {
        let call = Method::AdapterAssign { instance_id: instance_id.into(), method };
        crate::rules::run_as_admin(&call, &**state, true)?
    } else {
        crate::driver::assign(state, instance_id, method)?
    };
    Ok(needs_replug(list, instance_id))
}

/// AdapterInfo::restart_needed of `instance_id` in adapter.assign's answer
fn needs_replug(list: Value, instance_id: &str) -> bool {
    let list: Vec<AdapterInfo> = serde_json::from_value(list).unwrap_or_default();
    list.iter().any(|a| a.instance_id == instance_id && a.restart_needed)
}

#[cfg(test)]
mod tests {
    use ipc::{AdapterHealth, AdapterStatus, DriverKind, Msg};
    use serde_json::json;

    use super::*;

    /// A Bluetooth adapter BlueCaster used before, its driver packages read
    fn adapter(id: &str, driver: DriverKind) -> AdapterInfo {
        let driver = serde_json::to_value(driver).unwrap();
        serde_json::from_value(json!({
            "instance_id": id, "vid": 0x0BDA, "pid": 0x8771, "display_name": "", "device_name": "", "vendor": "",
            "driver": driver, "driver_service": "", "realtek_chip": null, "firmware_present": null,
            "firmware_files": [], "le_audio": false,
            "driver_packages": {"generated": [], "vendor_driver": "not_installed", "restore_outlook": "windows"}
        }))
        .unwrap()
    }

    fn state(adapters: Vec<AdapterInfo>) -> AdapterState {
        let mut s: AdapterState =
            serde_json::from_value(json!({"status": "stopped", "adapters": [], "error": null})).unwrap();
        assert_eq!(s.status, AdapterStatus::Stopped);
        s.adapters = adapters;
        s
    }

    fn ours(id: &str) -> AdapterInfo {
        adapter(id, DriverKind::Winusb)
    }

    fn theirs(id: &str) -> AdapterInfo {
        adapter(id, DriverKind::Bluetooth)
    }

    fn steps(s: &AdapterState, chosen: &str) -> (Step, Step) {
        (step(s, chosen, false, Owner::Windows), step(s, chosen, false, Owner::BlueCaster))
    }

    fn asks(step: &Step) -> bool {
        matches!(step, Step::Ask(_))
    }

    #[test]
    fn one_adapter_goes_back_and_forth() {
        let s = state(vec![ours("A")]);
        assert_eq!(offered(&s, ""), Some(Owner::Windows));
        assert_eq!(steps(&s, ""), (Step::Release("A".into()), Step::Connect));
        let s = state(vec![theirs("A")]);
        assert_eq!(offered(&s, ""), Some(Owner::BlueCaster));
        assert_eq!(steps(&s, ""), (Step::Nothing, Step::Bind("A".into())));
    }

    #[test]
    fn an_adapter_bluecaster_never_had_is_not_offered() {
        for s in [state(Vec::new()), state(vec![AdapterInfo { le_audio: None, ..theirs("A") }])] {
            assert_eq!(offered(&s, ""), None);
            let (release, bind) = steps(&s, "");
            assert_eq!(release, Step::Nothing);
            assert!(asks(&bind), "the key opens the Adapters page");
        }
        // Chosen on the Adapters page: the user meant this one
        let s = state(vec![AdapterInfo { le_audio: None, ..theirs("A") }]);
        assert_eq!(steps(&s, "a").1, Step::Bind("A".into()));
    }

    #[test]
    fn of_several_the_one_in_use_or_chosen_counts() {
        let mut s = state(vec![ours("A"), ours("B"), theirs("C")]);
        assert_eq!(offered(&s, ""), Some(Owner::Windows));
        let (release, bind) = steps(&s, "");
        assert!(asks(&release));
        assert_eq!(bind, Step::Connect);
        assert_eq!(steps(&s, "b").0, Step::Release("B".into()));
        // The chosen one is Windows' now: that is the one to take back
        assert_eq!(offered(&s, "C"), Some(Owner::BlueCaster));
        assert_eq!(steps(&s, "C"), (Step::Nothing, Step::Bind("C".into())));
        let active = json!({"display_name": "", "vid": 0x0BDA, "pid": 0x8771, "vendor": ""});
        s.active = Some(serde_json::from_value(active).unwrap());
        s.active_instance = Some("B".into());
        assert_eq!(steps(&s, "").0, Step::Release("B".into()));
        // Two that BlueCaster had, none chosen
        let s = state(vec![theirs("A"), theirs("B")]);
        assert_eq!(offered(&s, ""), Some(Owner::BlueCaster));
        assert!(asks(&steps(&s, "").1));
        assert_eq!(steps(&s, "").0, Step::Nothing);
    }

    #[test]
    fn what_the_window_asks_before_a_restore_is_not_decided_here() {
        let with = |packages: Value| {
            let driver_packages = serde_json::from_value(packages).unwrap();
            steps(&state(vec![AdapterInfo { driver_packages, ..ours("A") }]), "").0
        };
        let generated = |elsewhere: bool| {
            json!([{"published": "oem1.inf", "original": "x.inf", "provider": "libwdi", "service": "WinUSB",
                    "in_use_elsewhere": elsewhere}])
        };
        // Not read yet
        assert!(asks(&with(Value::Null)));
        // One that is removed with the user's word
        let one =
            json!({"generated": generated(false), "vendor_driver": "not_installed", "restore_outlook": "windows"});
        assert!(asks(&with(one)));
        // One that stays and keeps the adapter
        let blocked =
            json!({"generated": generated(true), "vendor_driver": "not_installed", "restore_outlook": "generated"});
        assert!(asks(&with(blocked)));
        // One that does not matter
        let other =
            json!({"generated": generated(true), "vendor_driver": "not_installed", "restore_outlook": "recorded"});
        assert_eq!(with(other), Step::Release("A".into()));
    }

    #[test]
    fn what_the_window_asks_before_an_assignment_is_not_decided_here() {
        let s = state(vec![theirs("A")]);
        assert!(asks(&step(&s, "", true, Owner::BlueCaster)), "BlueCaster's own driver");
        let note = Some(Msg::new("firmware.vendor_unsupported"));
        assert!(asks(&steps(&state(vec![AdapterInfo { vendor_note: note, ..theirs("A") }]), "").1));
        let sick = |issue| {
            let health = Some(AdapterHealth { issue, message: Msg::new("error.adapter_disabled"), fix: None });
            state(vec![AdapterInfo { health, ..theirs("A") }])
        };
        assert!(asks(&steps(&sick(AdapterIssue::Disabled), "").1));
        assert_eq!(offered(&sick(AdapterIssue::NotBluetooth), ""), None);
    }

    #[test]
    fn a_driver_that_waits_for_a_replug_is_told() {
        let list = |restart_needed| json!([AdapterInfo { restart_needed, ..ours("A") }, ours("B")]);
        assert!(needs_replug(list(true), "A"));
        assert!(!needs_replug(list(true), "B"));
        assert!(!needs_replug(list(false), "A"));
        assert!(!needs_replug(Value::Null, "A"));
    }
}
