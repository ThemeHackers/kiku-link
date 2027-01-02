//! What the window needs of Windows itself (win-sys)

use std::path::PathBuf;

use gpui_kit::{App, AppContext as _, AsyncApp, Task, Window};
use raw_window_handle::RawWindowHandle;
pub use win_sys::accent::accent_colors;
pub use win_sys::speech::speak;
pub use win_sys::window::{is_minimized, lift_max_size, wheel_scroll_lines};

use crate::offers::Offers;

/// What the screens offer here
pub const OFFERS: Offers = Offers::WINDOWS;

/// Windows comes with voices
pub fn has_voice() -> bool {
    true
}

/// The icon resource build.rs embeds app.ico as
const ICON_RESOURCE: u16 = 101;

/// Asks in Windows' Save As dialog, over the main window, where a file
/// goes: `name` suggested, `extension` (without the dot) added to a name
/// typed without one -> the path, None when cancelled
pub fn pick_save_path(name: &str, extension: &'static str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    let rx = ui_host::shell::pick_save_path(crate::windows::main_hwnd(cx), name.to_owned(), extension);
    cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err("the dialog did not open".into())) })
}

/// Asks in Windows' Open dialog for a file of `extension` -> its path,
/// None when cancelled
pub fn pick_open_path(extension: &'static str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    let rx = ui_host::shell::pick_open_path(crate::windows::main_hwnd(cx), extension);
    cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err("the dialog did not open".into())) })
}

/// Mica needs Windows 11 (build 22000). On Windows 10 a transparent window
/// would show the desktop through it, so there the windows stay opaque.
pub fn mica_supported() -> bool {
    windows_version::OsVersion::current().build >= 22000
}

/// A window's Win32 handle (0 when it has none)
pub fn hwnd(window: &Window) -> isize {
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Runs a Win32 call that moves, resizes, shows or activates one of our
/// windows right after the current update. Windows delivers that window's own
/// messages (resize, move, activation, a frame) inside such a call, and GPUI
/// drops them while the app is being updated: the window then kept a stale
/// size or missed a frame. Calls queued this way run in the order queued.
pub fn after_update(cx: &App, call: impl FnOnce() + 'static) {
    cx.spawn(async move |_: &mut AsyncApp| call()).detach();
}

/// The title bar in the app's theme and in the colour `rgb`
#[allow(dead_code)]
pub fn theme_title_bar(hwnd: isize, dark: bool, rgb: (u8, u8, u8)) {
    win_sys::window::set_dark_title_bar(hwnd, dark);
    win_sys::window::set_caption_color(hwnd, rgb);
}

/// The title bar and taskbar icons, from the program's own .ico
pub fn set_window_icons(hwnd: isize) -> bool {
    win_sys::app_icon::set_window_icons(hwnd, ICON_RESOURCE)
}

/// The window's minimum width: `raise` above the one it was made with
pub fn raise_min_width(hwnd: isize, raise: u16) -> bool {
    win_sys::window::raise_min_size(hwnd, raise, 0)
}

/// Brings the main window to the front right after this update, while the
/// click that asked for it still counts: GPUI's own activation runs later,
/// and Windows can refuse it then (issue #671, the flyout beside Quick
/// Settings). Queue this before `activate_window` so that it runs first.
pub fn to_front(hwnd: isize, cx: &App) {
    if hwnd == 0 {
        return;
    }
    after_update(cx, move || {
        if !win_sys::window::bring_to_front(hwnd) {
            tracing::warn!("[main] Windows kept another window in front");
        }
    });
}

/// Windows has no such tokens: `to_front` does it
pub fn activate_with(_window: &Window, _token: &str) {}

/// Whether this Windows can capture one application (build 19041 or
/// later); the core still refuses the stream on an older one
pub fn captures_apps() -> bool {
    windows_version::OsVersion::current().build >= 19041
}
