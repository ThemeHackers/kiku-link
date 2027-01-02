//! Shortcut keys on Linux: the desktop holds them for the core
//! (linux-sys' shortcuts), and the window records what the user would like

use gpui_kit::{App, Keystroke};
use ipc::Snapshot;
pub use linux_sys::shortcuts::normalize;

/// The actions whose key is not in force: the core hears it from the desktop
pub fn failed(snap: &Snapshot, _cx: &App) -> Vec<String> {
    snap.hotkeys_failed.clone()
}

/// The shortcut a key press records, as saved ("ctrl+alt+r"); None for a press
/// that is not one. The toolkit gives the numpad's digits the names of those
/// above the letters, and a digit with Shift the name of its character, so
/// neither can be told: the first records the digit, the second nothing.
pub fn spec_of(k: &Keystroke) -> Option<String> {
    let m = &k.modifiers;
    let key = k.key.to_lowercase();
    let key = match key.as_str() {
        "add" | "subtract" | "multiply" | "divide" | "decimal" => format!("num{key}"),
        _ => key,
    };
    // Shift alone would take a character from typing
    if !(m.control || m.alt || m.platform) && key.chars().count() == 1 {
        return None;
    }
    let held = [(m.control, "ctrl"), (m.alt, "alt"), (m.shift, "shift"), (m.platform, "win")];
    let mut spec: Vec<&str> = held.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    spec.push(&key);
    normalize(&spec.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_records_a_key_with_a_modifier() {
        let press = |s: &'static str| spec_of(&Keystroke::parse(s).unwrap());
        assert_eq!(press("ctrl-alt-r").as_deref(), Some("ctrl+alt+r"));
        assert_eq!(press("super-shift-n").as_deref(), Some("shift+win+n"));
        assert_eq!(press("shift-f9").as_deref(), Some("shift+f9"));
        assert_eq!(press("ctrl-pageup").as_deref(), Some("ctrl+pageup"));
        assert_eq!(press("ctrl-add").as_deref(), Some("ctrl+numadd"));
        for none in ["r", "f9", "shift-r", "ctrl-tab", "ctrl-!", "escape"] {
            assert_eq!(press(none), None, "{none}");
        }
    }
}
