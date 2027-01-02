//! BlueCaster's item in the menu bar on macOS, beside the clock, with what
//! the tray icon and its menu have on Windows (menu_bar.rs): the connection
//! and the core's menu.
//! It belongs to the window's process, which stays without a window until
//! the user quits it (app_menu.rs); the core has no connection to the screen.
//!
//! The menu with devices has not run on a Mac yet.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{App, AsyncApp, Global};
use mac_sys::status_item::{Image, Row, StatusItem};
use tokio::sync::mpsc;
use ui_model::view::menu_bar::MenuRow;

use crate::{app, menu_bar};

/// app/resources/make_icon.py
const IMAGE: Image = Image {
    pngs: &[include_bytes!("../../../resources/menu-bar.png"), include_bytes!("../../../resources/menu-bar@2x.png")],
    size: 18.,
    name: "BlueCaster",
};

struct Shown {
    item: StatusItem,
    /// The rows in the menu, which a choice names by their places
    rows: Rc<RefCell<Vec<MenuRow>>>,
}

impl Global for Shown {}

/// Shows the item for as long as the process runs
pub fn install(cx: &mut App) {
    // A menu's choice comes from AppKit, whatever the application does then
    let (choose, mut chosen) = mpsc::unbounded_channel();
    let rows = Rc::new(RefCell::new(Vec::new()));
    let shown = rows.clone();
    let made = StatusItem::new(&IMAGE, move |row| {
        // Looked up at once: the rows may be others when the choice arrives
        if let Some(MenuRow::Item { action, .. }) = shown.borrow().get(row) {
            let _ = choose.send(action.clone());
        }
    });
    let item = match made {
        Ok(item) => item,
        Err(e) => return tracing::warn!("menu bar item: {e}"),
    };
    tracing::info!("menu bar item shown");
    cx.set_global(Shown { item, rows });
    update(cx);
    // Also when the language changes, which app.rs has applied by then
    cx.observe(&app::core(cx), |_, cx| update(cx)).detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(action) = chosen.recv().await {
            cx.update(|cx| menu_bar::choose(action, cx));
        }
    })
    .detach();
}

fn update(cx: &mut App) {
    let rows = menu_bar::rows(cx);
    let shown = cx.global::<Shown>();
    if *shown.rows.borrow() == rows {
        return;
    }
    let drawn: Vec<Row> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Text(text) => Row::Text(text),
            MenuRow::Separator => Row::Separator,
            MenuRow::Item { text, checked, enabled, .. } => Row::Action { text, checked: *checked, enabled: *enabled },
        })
        .collect();
    shown.item.set_rows(&drawn);
    // Not borrowed while AppKit runs, which may report a choice
    drop(drawn);
    shown.rows.replace(rows);
}
