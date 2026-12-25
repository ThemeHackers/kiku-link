//! Shortcut keys where the core cannot register any yet

use gpui_kit::Keystroke;

/// No press is recorded
pub fn spec_of(_k: &Keystroke) -> Option<String> {
    None
}

/// No key is in force
pub fn normalize(_spec: &str) -> Option<String> {
    None
}
