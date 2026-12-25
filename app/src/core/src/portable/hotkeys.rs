//! Settings > Shortcut keys on other systems than Windows: no key is
//! registered yet, and the settings say so for each one.

use std::collections::BTreeMap;
use std::sync::Arc;

use ipc::HotkeyAction;

/// What a key press runs, on the key's own thread
pub type OnPress = Arc<dyn Fn(HotkeyAction) + Send + Sync>;

/// The names of the actions whose key is not in force: every one that has a
/// key in `keys`
pub fn apply(keys: &BTreeMap<String, String>, _on_press: &OnPress) -> Vec<String> {
    HotkeyAction::ALL
        .into_iter()
        .map(|a| a.as_str())
        .filter(|a| keys.get(*a).is_some_and(|k| !k.is_empty()))
        .map(str::to_owned)
        .collect()
}
