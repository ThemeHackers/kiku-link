//! What the menu of macOS' menu bar item shows and does, apart from AppKit
//! (os/macos/status_item.rs), so that the tests run on every system.

use gpui_kit::App;
use ipc::Method;
use ui_model::view::menu_bar::{MenuAction, MenuRow, menu_rows};

use crate::{app, app_menu, windows};

/// The menu for the core's state now
pub fn rows(cx: &App) -> Vec<MenuRow> {
    menu_rows(app::core(cx).read(cx).snap())
}

/// Does what a chosen row says
pub fn choose(action: MenuAction, cx: &mut App) {
    match action {
        MenuAction::Open => windows::show_main(None, true, cx),
        MenuAction::Choose(id) => app::send(Method::TrayChoose { id }, cx),
        MenuAction::Quit => app_menu::quit(cx),
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::{Answer, Harness, snapshot};

    /// The core's menu while earbuds play, with two more devices in a submenu
    fn playing() -> Value {
        let item = |id: &str, label: &str, enabled: bool| json!({"kind": "item", "id": id, "label": label, "enabled": enabled});
        let check = |id: &str, label: &str, checked: bool| json!({"kind": "check", "id": id, "label": label, "enabled": true, "checked": checked});
        let sep = || json!({"kind": "separator"});
        let more = json!({"kind": "submenu", "label": "More devices", "items": [check("profile:2", "Speaker", false)]});
        let mut s = snapshot();
        s["stream"] = json!({
            "state": "streaming", "message": {"key": "status.connected", "args": []}, "profile": "p-buds",
            "battery": 80
        });
        s["tray_menu"] = json!({"tooltip": "BlueCaster - Connected", "items": [
            item("open", "Open BlueCaster", true), sep(),
            check("profile:0", "Buds", true), check("profile:1", "WH-1000XM5", false), more, sep(),
            item("noise", "Noise control", false), check("noise:0", "Off", false), sep(),
            check("mic", "Mute microphone", true), check("eq", "Equalizer", true),
            item("resync", "Reset audio delay", true), item("disconnect", "Disconnect", true), sep(),
            item("exit", "Quit BlueCaster", true),
        ]});
        s
    }

    /// The menu in short: "-" a separator, "# " a text, "[x] " with a check
    /// mark, "( )" around a row that cannot be chosen
    fn shown(cx: &TestAppContext) -> Vec<String> {
        let line = |row| match row {
            MenuRow::Separator => "-".into(),
            MenuRow::Text(text) => format!("# {text}"),
            MenuRow::Item { text, enabled: false, .. } => format!("({text})"),
            MenuRow::Item { text, checked: true, .. } => format!("[x] {text}"),
            MenuRow::Item { text, .. } => text,
        };
        cx.read(rows).into_iter().map(line).collect()
    }

    /// Chooses the row that says `text`, as a click does
    fn click(text: &str, cx: &mut TestAppContext) {
        let action = cx.read(rows).into_iter().find_map(|row| match row {
            MenuRow::Item { text: t, enabled: true, action, .. } if t == text => Some(action),
            _ => None,
        });
        let action = action.unwrap_or_else(|| panic!("no row {text} to choose"));
        cx.update(|cx| choose(action, cx));
    }

    /// A core that sent no menu yet
    #[gpui_kit::test]
    fn without_the_cores_menu_it_opens_and_quits(cx: &mut TestAppContext) {
        let _h = Harness::start(cx, snapshot());
        assert_eq!(shown(cx), ["# Disconnected", "-", "Open BlueCaster", "-", "Quit BlueCaster"]);
    }

    #[gpui_kit::test]
    fn it_shows_the_cores_menu_below_the_connection(cx: &mut TestAppContext) {
        let _h = Harness::start(cx, playing());
        let rows = [
            "# Connected",
            "# Battery 80%",
            "-",
            "Open BlueCaster",
            "-",
            "[x] Buds",
            "WH-1000XM5",
            "-",
            "(More devices)",
            "Speaker",
            "-",
            "(Noise control)",
            "Off",
            "-",
            "[x] Mute microphone",
            "[x] Equalizer",
            "Reset audio delay",
            "Disconnect",
            "-",
            "Quit BlueCaster",
        ];
        assert_eq!(shown(cx), rows);
    }

    #[gpui_kit::test]
    fn a_row_asks_the_core_for_its_item(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, playing());
        h.answer("tray.choose", Answer::Ok(Value::Null));
        for row in ["Speaker", "Off", "Equalizer", "Disconnect"] {
            click(row, cx);
        }
        h.settle(cx);
        let ids: Vec<Value> = h.calls("tray.choose").iter().map(|c| c["id"].clone()).collect();
        assert_eq!(ids, ["profile:2", "noise:0", "eq", "disconnect"]);
    }

    #[gpui_kit::test]
    fn open_opens_the_window_and_quit_ends_the_core(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, playing());
        h.answer("app.quit", Answer::Ok(Value::Null));
        click("Open BlueCaster", cx);
        h.settle(cx);
        assert_eq!(cx.windows().len(), 1);
        assert!(h.calls("app.quit").is_empty());
        click("Quit BlueCaster", cx);
        h.settle(cx);
        assert_eq!(h.calls("app.quit").len(), 1);
        assert!(h.calls("tray.choose").is_empty());
    }
}
