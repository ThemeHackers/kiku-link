//! Settings > Shortcut keys on macOS: the window's process registers them and
//! sends hotkey.press, as this process has no run loop of an application. On
//! Linux the desktop holds them (desktop_keys.rs).

use std::collections::BTreeMap;
use std::sync::Arc;

use ipc::HotkeyAction;

/// What a key press runs, on the key's own thread
pub type OnPress = Arc<dyn Fn(HotkeyAction) + Send + Sync>;

/// The names of the actions whose key is not in force: none, as the window
/// knows
pub fn apply(_keys: &BTreeMap<String, String>, _on_press: &OnPress) -> Vec<String> {
    Vec::new()
}
