//! The menu of macOS' menu bar item: the tray's menu of the other systems,
//! which the core makes for all of them (app/src/core/src/tray_menu.rs) and
//! sends with its state, below the connection and the battery, which are in
//! the tray icon's tooltip there.
//!
//! The window opens and quits itself; the core does what every other row is
//! for (tray.choose). A submenu's rows are in the menu itself, below its
//! label.

use ipc::{Snapshot, StreamState, TrayItem};

use super::stream::{battery_text, tray_status};
use crate::i18n::t;

/// What choosing a row does
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    /// The core's item of this id
    Choose(String),
    Quit,
}

/// A line of the menu
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuRow {
    /// Only says something
    Text(String),
    Separator,
    Item {
        text: String,
        /// Has a check mark
        checked: bool,
        /// Can be chosen
        enabled: bool,
        action: MenuAction,
    },
}

fn item(text: &str, checked: bool, enabled: bool, id: &str) -> MenuRow {
    let action = match id {
        "open" => MenuAction::Open,
        "exit" => MenuAction::Quit,
        id => MenuAction::Choose(id.into()),
    };
    MenuRow::Item { text: text.into(), checked, enabled, action }
}

fn add(items: &[TrayItem], rows: &mut Vec<MenuRow>) {
    for i in items {
        match i {
            TrayItem::Item { id, label, enabled } => rows.push(item(label, false, *enabled, id)),
            TrayItem::Check { id, label, enabled, checked } => rows.push(item(label, *checked, *enabled, id)),
            // TrayModel::flat_items left none
            TrayItem::Submenu { .. } => {}
            TrayItem::Separator => rows.push(MenuRow::Separator),
        }
    }
}

/// The menu for the core's state; None: not connected to the core
pub fn menu_rows(snap: Option<&Snapshot>) -> Vec<MenuRow> {
    let mut rows = vec![MenuRow::Text(tray_status(snap))];
    // A broadcast goes to no device: no battery
    let connected = snap.filter(|s| s.stream.state == StreamState::Streaming && s.stream.broadcast.is_none());
    if let Some(battery) = connected.and_then(|s| s.stream.battery) {
        rows.push(MenuRow::Text(battery_text(Some(battery))));
    }
    rows.push(MenuRow::Separator);
    match snap.and_then(|s| s.tray_menu.as_ref()) {
        Some(menu) => add(&menu.flat_items(), &mut rows),
        // Without the core, or before its menu: what the window does itself
        None => {
            rows.push(item(&t("tray.open"), false, true, "open"));
            rows.push(MenuRow::Separator);
            // "Quit", as macOS calls it, where Windows says "Exit"
            rows.push(item(&t("ui.settings.quit"), false, true, "exit"));
        }
    }
    rows
}
