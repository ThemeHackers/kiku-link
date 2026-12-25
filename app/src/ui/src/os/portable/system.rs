//! What os/windows/system.rs has, for the other systems: the toolkit does
//! what they need, so most of it does nothing.

use gpui_kit::{App, Window};

use crate::offers::Offers;

/// What the screens offer here
pub const OFFERS: Offers = Offers::PORTABLE;

/// The accent colour of each theme ("#rrggbb")
pub struct AccentColors {
    pub light: String,
    pub dark: String,
}

/// Text spoken: mono 16-bit PCM and its sample rate
pub struct Speech {
    pub samples: Vec<i16>,
    pub rate: u32,
}

/// Only Windows 11 has the Mica backdrop and the Quick Settings
pub fn mica_supported() -> bool {
    false
}

/// Windows are known by the toolkit's own handles only
pub fn hwnd(_window: &Window) -> isize {
    0
}

/// Not known here: a minimized window counts as shown
pub fn is_minimized(_hwnd: isize) -> bool {
    false
}

/// The title bar follows the system's theme
pub fn theme_title_bar(_hwnd: isize, _dark: bool, _rgb: (u8, u8, u8)) {}

/// The icon is the application's, not the window's
pub fn set_window_icons(_hwnd: isize) -> bool {
    true
}

/// The main window keeps the minimum it was made with, the setup's
pub fn raise_min_width(_hwnd: isize, _raise: u16) -> bool {
    true
}

/// A window here may be larger than the screen
pub fn lift_max_size(_hwnd: isize) -> bool {
    true
}

/// Brings the app to the front; the window itself follows with
/// `activate_window`
pub fn to_front(_hwnd: isize, cx: &App) {
    cx.activate(true);
}

/// The system reports a wheel notch as one line
pub fn wheel_scroll_lines() -> u32 {
    1
}

/// Not read here: the window keeps its own accent colour
pub fn accent_colors() -> Option<AccentColors> {
    None
}

/// No voice here yet
pub fn speak(_text: &str, _lang: &str) -> Result<Speech, String> {
    Err("no speech on this system yet".into())
}

/// No capture of one application here yet
pub fn captures_apps() -> bool {
    false
}
