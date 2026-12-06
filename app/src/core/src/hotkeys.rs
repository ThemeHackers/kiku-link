//! System-wide global hotkeys (`Settings.resync_hotkey`, `connect_hotkey`,
//! `low_latency_hotkey`, `eq_cycle_hotkey`, `mic_mute_hotkey`). Registered on
//! the desktop's session; disabled in Windows service mode.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use win_sys::hotkey::Hotkey;

use crate::state::CoreState;

struct Registered {
    spec: String,
    _hotkey: Hotkey,
}

type HotkeyHandler = fn(&Arc<CoreState>);

static ACTIVE: LazyLock<Mutex<HashMap<&'static str, Registered>>> = LazyLock::new(Default::default);

/// Synchronizes Win32 global hotkeys with the current `Settings`.
pub fn apply(state: &Arc<CoreState>) {
    if kikulink_core::paths::service_mode() {
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clear();
        return;
    }
    let s = state.service.settings();
    let desired: [(&'static str, &str, HotkeyHandler); 5] = [
        ("resync", s.resync_hotkey.trim(), on_resync),
        ("connect", s.connect_hotkey.trim(), on_connect),
        ("low_latency", s.low_latency_hotkey.trim(), on_low_latency),
        ("eq_cycle", s.eq_cycle_hotkey.trim(), on_eq_cycle),
        ("mic_mute", s.mic_mute_hotkey.trim(), on_mic_mute),
    ];

    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    for (slot, spec, handler) in desired {
        if active.get(slot).is_some_and(|r| r.spec == spec) {
            continue;
        }
        active.remove(slot);
        if spec.is_empty() {
            tracing::info!("hotkey[{slot}]: cleared");
            continue;
        }
        let weak: Weak<CoreState> = Arc::downgrade(state);
        match Hotkey::register(spec, move || {
            if let Some(st) = weak.upgrade() {
                // Dispatch off the Win32 GetMessage thread so slow IPC/BT calls never stall hotkeys.
                std::thread::spawn(move || handler(&st));
            }
        }) {
            Ok(hk) => {
                tracing::info!("hotkey[{slot}]: registered {spec}");
                active.insert(slot, Registered { spec: spec.to_string(), _hotkey: hk });
            }
            Err(e) => {
                tracing::warn!("hotkey[{slot}]: {spec:?} not registered ({e})");
            }
        }
    }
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
    #[test]
    fn eq_cycle_wraps_zero_to_five() {
        assert_eq!(crate::state::next_eq_preset(0), 1);
        assert_eq!(crate::state::next_eq_preset(5), 0);
        assert_eq!(crate::state::next_eq_preset(99), 0);
    }
}
