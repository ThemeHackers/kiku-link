//! System-wide global hotkeys (`Settings.resync_hotkey`, `connect_hotkey`,
//! `low_latency_hotkey`, `eq_cycle_hotkey`, `mic_mute_hotkey`). Registered on
//! the desktop's session; disabled in Windows service mode.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use win_sys::hotkey::Hotkey;

use crate::state::CoreState;

struct Registered<H = Hotkey> {
    spec: String,
    _hotkey: H,
}

type HotkeyHandler = fn(&Arc<CoreState>);

static ACTIVE: LazyLock<Mutex<HashMap<&'static str, Registered>>> = LazyLock::new(Default::default);

fn desired_hotkeys(s: &kikulink_core::settings::Settings) -> [(&'static str, &str, HotkeyHandler); 5] {
    [
        ("resync", s.resync_hotkey.trim(), on_resync),
        ("connect", s.connect_hotkey.trim(), on_connect),
        ("low_latency", s.low_latency_hotkey.trim(), on_low_latency),
        ("eq_cycle", s.eq_cycle_hotkey.trim(), on_eq_cycle),
        ("mic_mute", s.mic_mute_hotkey.trim(), on_mic_mute),
    ]
}

fn sync_hotkeys<H, F>(
    active: &mut HashMap<&'static str, Registered<H>>,
    desired: [(&'static str, &str, HotkeyHandler); 5],
    mut register: F,
) -> Vec<String>
where
    F: FnMut(&'static str, &str, HotkeyHandler) -> Result<H, String>,
{
    // Pass 1: drop changed or cleared hotkeys before registering replacements so swapping keys works.
    for (slot, spec, _) in desired {
        if (spec.is_empty() || active.get(slot).is_some_and(|r| r.spec != spec))
            && active.remove(slot).is_some()
            && spec.is_empty()
        {
            tracing::info!("hotkey[{slot}]: cleared");
        }
    }

    // Pass 2: register any missing or replaced shortcut keys.
    let mut failed = Vec::new();
    for (slot, spec, handler) in desired {
        if spec.is_empty() || active.contains_key(slot) {
            continue;
        }
        match register(slot, spec, handler) {
            Ok(hk) => {
                tracing::info!("hotkey[{slot}]: registered {spec}");
                active.insert(slot, Registered { spec: spec.to_string(), _hotkey: hk });
            }
            Err(e) => {
                tracing::warn!("hotkey[{slot}]: {spec:?} not registered ({e})");
                failed.push(spec.to_string());
            }
        }
    }
    failed
}

/// Synchronizes Win32 global hotkeys with the current `Settings`.
pub fn apply(state: &Arc<CoreState>) {
    let _ = apply_settings(state, &state.service.settings());
}

/// Registers every shortcut key configured in `s` in two passes (unregister
/// changed/cleared slots first so key swaps succeed) and returns any specs that
/// failed to register (e.g. invalid format, duplicate slot, or held by another app).
pub fn apply_settings(state: &Arc<CoreState>, s: &kikulink_core::settings::Settings) -> Vec<String> {
    if kikulink_core::paths::service_mode() {
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clear();
        return Vec::new();
    }
    let desired = desired_hotkeys(s);
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    sync_hotkeys(&mut active, desired, |_, spec, handler| {
        let weak: Weak<CoreState> = Arc::downgrade(state);
        Hotkey::register(spec, move || {
            if let Some(st) = weak.upgrade() {
                // Dispatch off the Win32 GetMessage thread so slow IPC/BT calls never stall hotkeys.
                std::thread::spawn(move || handler(&st));
            }
        })
    })
}

fn on_resync(state: &Arc<CoreState>) {
    if state.service.request_resync() {
        tracing::info!("hotkey: stream resync requested");
    } else {
        tracing::debug!("hotkey: stream resync pressed while idle");
    }
}

fn on_connect(state: &Arc<CoreState>) {
    state.hotkey_toggle_connect();
}

fn on_low_latency(state: &Arc<CoreState>) {
    state.hotkey_toggle_low_latency();
}

fn on_eq_cycle(state: &Arc<CoreState>) {
    state.hotkey_cycle_eq();
}

fn on_mic_mute(state: &Arc<CoreState>) {
    state.hotkey_toggle_mic_mute();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::rc::Rc;

    #[derive(Debug)]
    struct FakeKey {
        spec: String,
        held: Rc<RefCell<HashSet<String>>>,
    }

    impl Drop for FakeKey {
        fn drop(&mut self) {
            self.held.borrow_mut().remove(&self.spec);
        }
    }

    #[test]
    fn eq_cycle_wraps_zero_to_five() {
        assert_eq!(crate::state::next_eq_preset(0), 1);
        assert_eq!(crate::state::next_eq_preset(5), 0);
        assert_eq!(crate::state::next_eq_preset(99), 0);
    }

    #[test]
    fn sync_hotkeys_supports_swapping_and_reports_conflicts() {
        let held = Rc::new(RefCell::new(HashSet::from(["ctrl+alt+x".to_owned()])));
        let mut active: HashMap<&'static str, Registered<FakeKey>> = HashMap::new();

        let register = |held: &Rc<RefCell<HashSet<String>>>, spec: &str| {
            let mut set = held.borrow_mut();
            if !set.insert(spec.to_owned()) {
                return Err("already registered".to_owned());
            }
            Ok(FakeKey { spec: spec.to_owned(), held: Rc::clone(held) })
        };

        let mut s = kikulink_core::settings::Settings {
            resync_hotkey: "ctrl+alt+r".into(),
            connect_hotkey: "ctrl+alt+c".into(),
            ..Default::default()
        };
        let failed = sync_hotkeys(&mut active, desired_hotkeys(&s), |_, spec, _| register(&held, spec));
        assert!(failed.is_empty());
        assert_eq!(active.len(), 2);

        // Swapping keys across slots succeeds because Pass 1 unregisters old bindings first.
        s.resync_hotkey = "ctrl+alt+c".into();
        s.connect_hotkey = "ctrl+alt+r".into();
        let failed = sync_hotkeys(&mut active, desired_hotkeys(&s), |_, spec, _| register(&held, spec));
        assert!(failed.is_empty());
        assert_eq!(active["resync"].spec, "ctrl+alt+c");
        assert_eq!(active["connect"].spec, "ctrl+alt+r");

        // Assigning an already-held external key reports the conflicting spec without losing existing ones.
        s.low_latency_hotkey = "ctrl+alt+x".into();
        s.eq_cycle_hotkey = "ctrl+alt+c".into();
        let failed = sync_hotkeys(&mut active, desired_hotkeys(&s), |_, spec, _| register(&held, spec));
        assert_eq!(failed, vec!["ctrl+alt+x".to_owned(), "ctrl+alt+c".to_owned()]);
        assert_eq!(active.len(), 2);

        // Clearing releases every registered hotkey cleanly.
        s = kikulink_core::settings::Settings::default();
        let failed = sync_hotkeys(&mut active, desired_hotkeys(&s), |_, spec, _| register(&held, spec));
        assert!(failed.is_empty());
        assert!(active.is_empty());
        assert_eq!(held.borrow().len(), 1);
    }
}
