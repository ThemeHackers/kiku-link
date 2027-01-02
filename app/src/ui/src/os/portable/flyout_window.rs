//! The tray flyout's window on the systems that have none: the main window
//! opens instead.

use gpui_kit::App;

use crate::windows;

pub fn toggle(cx: &mut App) {
    show(cx);
}

pub fn show(cx: &mut App) {
    windows::show_main(None, true, cx);
}

pub fn show_with_quick_settings(cx: &mut App) {
    show(cx);
}

/// There is none to hide
pub fn hide(_cx: &mut App) {}
