//! The application's menu bar on macOS, with the keys every Mac application
//! has, and what ends the application there.
//!
//! Closing the window ends nothing: BlueCaster stays in the Dock, the stream
//! goes on, and a click on the Dock icon opens the window again. Quit ends
//! the window's process and the core, as Exit in the tray menu does on
//! Windows. The item in the menu bar (os/macos/status_item.rs) is the
//! window process's and goes with it, so a core left behind would stream
//! with nothing on the screen that says so. Quit in the Dock's
//! menu and a logout end the process without the menu's action, so the core
//! is also told as the process ends ([`install`]).

use std::time::Duration;

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, AsyncApp, FutureExt as _, Global, KeyBinding, Menu, MenuItem, OsAction, Task, actions};
use ipc::Method;
use ui_model::i18n::t;

use crate::app::{self, RouteName};
use crate::windows;

actions!(app_menu, [About, Settings, Hide, HideOthers, ShowAll, Quit, CloseWindow, Minimize]);

/// How long Quit waits for the core's answer: one that hangs must not keep
/// the application open
const ANSWER_WAIT: Duration = Duration::from_secs(3);

/// The core is ending or was asked to
#[derive(Default)]
struct CoreEnds(bool);

impl Global for CoreEnds {}

/// The core said that it ends: nothing left to ask of it
pub fn core_ends(cx: &mut App) {
    cx.default_global::<CoreEnds>().0 = true;
}

/// Asks the core to end, once -> done when it answered
fn end_core(cx: &mut App) -> Task<()> {
    if std::mem::replace(&mut cx.default_global::<CoreEnds>().0, true) {
        return Task::ready(());
    }
    let answer = app::request::<serde_json::Value>(Method::AppQuit, cx);
    cx.background_executor().spawn(async move {
        // Not connected: there is no core to end
        let _ = answer.await;
    })
}

/// Ends the core, then this process
pub fn quit(cx: &mut App) {
    let ended = end_core(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let _ = ended.with_timeout(ANSWER_WAIT, cx.background_executor()).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// The main window on `route`; the setup keeps its place
fn open(route: RouteName, cx: &mut App) {
    if !app::state(cx).read(cx).setup_active {
        app::navigate(route, cx);
    }
    windows::show_main(None, true, cx);
}

/// The menus' keys and actions, and the menus. Actions on a window wait for
/// the end of the key press or click: until then the window is in use.
pub fn install(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    cx.on_action(|_: &About, cx| cx.defer(|cx| open(RouteName::About, cx)));
    cx.on_action(|_: &Settings, cx| cx.defer(|cx| open(RouteName::Settings, cx)));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| quit(cx));
    cx.on_action(|_: &CloseWindow, cx| cx.defer(windows::close_main));
    cx.on_action(|_: &Minimize, cx| cx.defer(windows::minimize_main));
    cx.on_app_quit(end_core).detach();
    set(cx);
}

/// The menus in the language chosen. Their keys are read from the bindings,
/// so these come first.
pub fn set(cx: &App) {
    cx.set_menus([
        Menu::new("BlueCaster").items([
            MenuItem::action(t("help.about_title"), About),
            MenuItem::separator(),
            MenuItem::action(t("menu.app.settings"), Settings),
            MenuItem::separator(),
            MenuItem::action(t("menu.app.hide"), Hide),
            MenuItem::action(t("menu.app.hide_others"), HideOthers),
            MenuItem::action(t("menu.app.show_all"), ShowAll),
            MenuItem::separator(),
            MenuItem::action(t("ui.settings.quit"), Quit),
        ]),
        Menu::new(t("menu.edit")).items([
            MenuItem::os_action(t("menu.edit.undo"), Undo, OsAction::Undo),
            MenuItem::os_action(t("menu.edit.redo"), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t("menu.edit.cut"), Cut, OsAction::Cut),
            MenuItem::os_action(t("menu.edit.copy"), Copy, OsAction::Copy),
            MenuItem::os_action(t("menu.edit.paste"), Paste, OsAction::Paste),
            MenuItem::os_action(t("menu.edit.select_all"), SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(t("menu.window")).items([
            MenuItem::action(t("menu.window.minimize"), Minimize),
            MenuItem::action(t("menu.window.close"), CloseWindow),
        ]),
    ]);
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AnyWindowHandle, TestAppContext};
    use serde_json::Value;

    use super::*;
    use crate::offers::Offers;
    use crate::testing::{Answer, Harness, snapshot};

    /// The application as main.rs sets it up on macOS, its window open
    fn start(cx: &mut TestAppContext) -> (Harness, AnyWindowHandle) {
        let mut h = Harness::start(cx, snapshot());
        cx.update(|cx| {
            crate::host::set_offers(Offers { menu_bar: true, ..Offers::PORTABLE }, cx);
            install(cx);
            windows::show_main(None, true, cx);
        });
        h.settle(cx);
        h.answer("app.quit", Answer::Ok(Value::Null));
        (h, window(cx))
    }

    fn window(cx: &mut TestAppContext) -> AnyWindowHandle {
        let open = cx.windows();
        assert_eq!(open.len(), 1, "one window is open");
        open[0]
    }

    fn route(cx: &TestAppContext) -> RouteName {
        cx.read(|cx| app::state(cx).read(cx).route.name)
    }

    /// Every item has its text
    #[gpui_kit::test]
    fn the_menus_are_named_in_the_language(cx: &mut TestAppContext) {
        let (_h, _) = start(cx);
        let menus = cx.read(|cx| cx.get_menus()).unwrap();
        let names: Vec<String> = menus.iter().map(|m| m.name.to_string()).collect();
        assert_eq!(names, ["BlueCaster", "Edit", "Window"]);
        for item in menus.iter().flat_map(|m| &m.items) {
            if let gpui_kit::OwnedMenuItem::Action { name, .. } = item {
                assert!(!name.contains('.'), "{name} has no text");
            }
        }
    }

    #[gpui_kit::test]
    fn cmd_q_ends_the_core_once(cx: &mut TestAppContext) {
        let (mut h, w) = start(cx);
        h.key(cx, w, "cmd-q");
        h.settle(cx);
        assert_eq!(h.calls("app.quit").len(), 1);
        // The process ends then, which asks for nothing more
        cx.quit();
        assert_eq!(h.calls("app.quit").len(), 1);
    }

    /// Quit in the Dock's menu, a logout
    #[gpui_kit::test]
    fn the_core_ends_with_the_process(cx: &mut TestAppContext) {
        let (h, _) = start(cx);
        cx.quit();
        assert_eq!(h.calls("app.quit").len(), 1);
    }

    #[gpui_kit::test]
    fn a_core_that_ended_is_asked_nothing(cx: &mut TestAppContext) {
        let (h, _) = start(cx);
        cx.update(core_ends);
        cx.quit();
        assert!(h.calls("app.quit").is_empty());
    }

    /// Whatever "Minimize to System Tray" says, which belongs to a tray
    #[gpui_kit::test]
    fn closing_the_window_leaves_the_core_alone(cx: &mut TestAppContext) {
        for to_tray in [true, false] {
            let (mut h, w) = start(cx);
            h.edit(cx, |s| s["settings"]["minimize_to_tray"] = to_tray.into());
            h.key(cx, w, "cmd-w");
            h.settle(cx);
            assert!(cx.windows().is_empty());
            assert!(h.calls("app.quit").is_empty() && h.calls("app.hidden_to_tray").is_empty());
            // The Dock icon
            cx.update(|cx| windows::show_main(None, true, cx));
            h.settle(cx);
            let w = window(cx);
            h.key(cx, w, "cmd-w");
            h.settle(cx);
        }
    }

    #[gpui_kit::test]
    fn settings_open_in_the_window_or_a_new_one(cx: &mut TestAppContext) {
        let (mut h, w) = start(cx);
        h.key(cx, w, "cmd-,");
        h.settle(cx);
        assert_eq!((route(cx), window(cx)), (RouteName::Settings, w));
        h.key(cx, w, "cmd-w");
        h.settle(cx);
        // None is open: the menu opens one
        cx.update(|cx| open(RouteName::About, cx));
        h.settle(cx);
        window(cx);
        assert_eq!(route(cx), RouteName::About);
    }

    /// The first-run setup keeps the window
    #[gpui_kit::test]
    fn settings_wait_for_the_setup(cx: &mut TestAppContext) {
        let (mut h, w) = start(cx);
        cx.update(|cx| app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx)));
        let before = route(cx);
        h.key(cx, w, "cmd-,");
        h.settle(cx);
        assert_eq!(route(cx), before);
    }
}
