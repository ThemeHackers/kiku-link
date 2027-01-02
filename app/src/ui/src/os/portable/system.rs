//! What os/windows/system.rs has, for the other systems: the toolkit does
//! what they need, so most of it does nothing.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, PathPromptOptions, Task, Window};

use crate::offers::Offers;

/// What the screens offer here
pub const OFFERS: Offers = Offers::PORTABLE;

/// The session has a screen to open a window on. Without one the toolkit makes
/// windows that nobody sees, and on a Wayland display that does not answer or
/// has no keyboard and pointer it panics.
pub fn has_display() -> bool {
    cfg!(target_os = "macos") || names_display(|name| std::env::var_os(name)) && wayland_usable()
}

/// The toolkit takes Wayland whenever the session names one, X11 or not
#[cfg(target_os = "linux")]
fn wayland_usable() -> bool {
    let display = std::env::var_os("WAYLAND_DISPLAY").filter(|v| !v.is_empty());
    display.is_none_or(|display| linux_sys::wayland::usable(Path::new(&display)))
}

#[cfg(not(target_os = "linux"))]
fn wayland_usable() -> bool {
    true
}

/// The variables that name the session's Wayland or X11 display
fn names_display(var: impl Fn(&str) -> Option<OsString>) -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"].into_iter().any(|name| var(name).is_some_and(|v| !v.is_empty()))
}

const NO_DIALOG: &str = "the dialog did not open";

/// Asks in the system's Save dialog where a file goes, `name` suggested
/// -> the path, None when cancelled. `extension` (without the dot) is added
/// to a name typed without one ([`ui_host::shell::with_extension`]).
pub fn pick_save_path(name: &str, extension: &'static str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    let rx = cx.prompt_for_new_path(&ui_host::shell::save_folder(), Some(name));
    cx.background_spawn(async move {
        let picked = rx.await.map_err(|_| NO_DIALOG.to_owned())?.map_err(|e| e.to_string())?;
        // A dangling link counts as a file that is there
        let exists = |p: &Path| p.symlink_metadata().is_ok();
        Ok(picked.map(|path| ui_host::shell::with_extension(path, extension, exists)))
    })
}

/// Asks in the system's Open dialog for one file -> its path, None when
/// cancelled. The dialog lists every file: what reads the file refuses
/// one that is not what it expects.
pub fn pick_open_path(_extension: &'static str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
    cx.background_spawn(async move {
        let picked = rx.await.map_err(|_| NO_DIALOG.to_owned())?.map_err(|e| e.to_string())?;
        Ok(picked.and_then(|paths| paths.into_iter().next()))
    })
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

/// Brings the window to the front with a token of the desktop's. Only Wayland
/// has them: on X11 `activate_window` is enough.
#[cfg(target_os = "linux")]
pub fn activate_with(window: &Window, token: &str) {
    match linux_sys::wayland::activate(window, token) {
        Ok(()) => tracing::debug!("the desktop was asked to show the window"),
        Err(e) => tracing::debug!("the desktop was not asked to show the window: {e}"),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn activate_with(_window: &Window, _token: &str) {}

/// The system reports a wheel notch as one line
pub fn wheel_scroll_lines() -> u32 {
    1
}

/// The accent colours of macOS; None on the other systems
pub use ui_host::shell::accent_colors;

pub use crate::voice::{available as has_voice, speak};

/// Whether BlueCaster can capture one application here
pub fn captures_apps() -> bool {
    cfg!(any(target_os = "macos", target_os = "linux"))
}

#[cfg(test)]
mod tests {
    use super::names_display;

    #[test]
    fn either_display_will_do() {
        let with = |set: &'static [(&str, &str)]| {
            names_display(|name| set.iter().find(|(n, _)| *n == name).map(|(_, value)| value.into()))
        };
        assert!(with(&[("WAYLAND_DISPLAY", "wayland-0")]));
        assert!(with(&[("DISPLAY", ":0")]));
        assert!(!with(&[]));
        assert!(!with(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", "")]));
    }
}
