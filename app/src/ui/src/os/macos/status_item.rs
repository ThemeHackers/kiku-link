//! BlueCaster's item in the menu bar on macOS, beside the clock, with what
//! the tray icon's menu has on Windows: the connection, the window and Quit.
//! It belongs to the window's process, which stays without a window until
//! the user quits it (app_menu.rs); the core has no connection to the screen.

use gpui_kit::{App, AsyncApp, Global};
use mac_sys::status_item::{Image, Row, StatusItem};
use tokio::sync::mpsc;
use ui_model::i18n::t;
use ui_model::view::stream::tray_status;

use crate::{app, app_menu, windows};

/// app/resources/make_icon.py
const IMAGE: Image = Image {
    pngs: &[include_bytes!("../../../resources/menu-bar.png"), include_bytes!("../../../resources/menu-bar@2x.png")],
    size: 18.,
    name: "BlueCaster",
};

const ROWS: [Row; 5] = [Row::Text, Row::Separator, Row::Action, Row::Separator, Row::Action];
/// Their places
const STATUS: usize = 0;
const OPEN: usize = 2;
const QUIT: usize = 4;

struct Shown {
    item: StatusItem,
    texts: [String; 3],
}

impl Global for Shown {}

/// Shows the item for as long as the process runs
pub fn install(cx: &mut App) {
    // A menu's choice comes from AppKit, whatever the application does then
    let (choose, mut chosen) = mpsc::unbounded_channel();
    let made = StatusItem::new(&IMAGE, &ROWS, move |row| {
        let _ = choose.send(row);
    });
    let item = match made {
        Ok(item) => item,
        Err(e) => return tracing::warn!("menu bar item: {e}"),
    };
    tracing::info!("menu bar item shown");
    cx.set_global(Shown { item, texts: Default::default() });
    update(cx);
    // Also when the language changes, which app.rs has applied by then
    cx.observe(&app::core(cx), |_, cx| update(cx)).detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(row) = chosen.recv().await {
            cx.update(|cx| choose_row(row, cx));
        }
    })
    .detach();
}

fn choose_row(row: usize, cx: &mut App) {
    match row {
        OPEN => windows::show_main(None, true, cx),
        QUIT => app_menu::quit(cx),
        _ => {}
    }
}

/// What the rows say, in the order of their places
fn texts(cx: &App) -> [String; 3] {
    [tray_status(app::core(cx).read(cx).snap()), t("tray.open"), t("ui.settings.quit")]
}

fn update(cx: &mut App) {
    let texts = texts(cx);
    let shown = cx.global_mut::<Shown>();
    if shown.texts != texts {
        for (row, text) in [STATUS, OPEN, QUIT].into_iter().zip(&texts) {
            shown.item.set_text(row, text);
        }
        shown.texts = texts;
    }
}

// The item itself needs the application's main thread: ui_smoke.py
#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use serde_json::Value;

    use super::*;
    use crate::testing::{Answer, Harness, snapshot};

    #[gpui_kit::test]
    fn the_rows_have_their_texts(cx: &mut TestAppContext) {
        let _h = Harness::start(cx, snapshot());
        assert_eq!(cx.read(texts), ["Disconnected", "Open BlueCaster", "Quit BlueCaster"]);
        for row in [STATUS, OPEN, QUIT] {
            assert_ne!(ROWS[row], Row::Separator);
        }
    }

    #[gpui_kit::test]
    fn open_opens_the_window_and_quit_ends_the_core(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        h.answer("app.quit", Answer::Ok(Value::Null));
        cx.update(|cx| choose_row(OPEN, cx));
        h.settle(cx);
        assert_eq!(cx.windows().len(), 1);
        assert!(h.calls("app.quit").is_empty());
        cx.update(|cx| choose_row(QUIT, cx));
        h.settle(cx);
        assert_eq!(h.calls("app.quit").len(), 1);
    }
}
