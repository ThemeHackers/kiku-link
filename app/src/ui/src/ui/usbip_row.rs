//! usbip-win2, which shows Windows the shared adapter and input devices:
//! one line with Install where a feature needs it, gone once it is
//! installed. Its setup takes every USB device away for a few seconds and
//! wants a restart of the PC, so Install asks first. The core fetches
//! usbip-win2's own setup from GitHub (BlueCaster ships none of it).

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AsyncApp, Context, FontWeight, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window, div,
};
use ipc::Method;
use ui_model::i18n::t;
use ui_model::links::LINKS;

use crate::app::{self, NoticeKind};
use crate::host;
use crate::theme::{self, ActivePalette as _};
use crate::ui::dialog::{self, Question};
use crate::ui::{self, ButtonKind, IconName, icon};

pub struct UsbipRow {
    /// None until the core says, and on a system that has none
    installed: Option<bool>,
    busy: bool,
    /// Installed just now: the PC has to restart
    restart: bool,
    /// Install failed (no download, another file there, ...): its page
    failed: bool,
}

impl UsbipRow {
    pub fn new(cx: &mut Context<Self>) -> UsbipRow {
        let task = app::request::<Option<bool>>(Method::AdapterUsbip, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let installed = task.await.ok().flatten();
            let _ = this.update(cx, |row, cx| {
                row.installed = installed;
                cx.notify();
            });
        })
        .detach();
        UsbipRow { installed: None, busy: false, restart: false, failed: false }
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = cx.entity();
        dialog::ask(
            Question::new(t("usbip.install_title")).warn().confirm(t("cables.install")),
            |_, _| {
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .child(div().child(t("usbip.install_text")))
                    .child(div().child(t("usbip.install_games")))
                    .into_any_element()
            },
            move |_, cx| row.update(cx, |row, cx| row.install(cx)),
            window,
            cx,
        );
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.failed = false;
        cx.notify();
        let task = app::request::<bool>(Method::AdapterInstallUsbip, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let answer = task.await;
            let _ = this.update(cx, |row, cx| {
                row.busy = false;
                match answer {
                    Ok(restart) => {
                        row.installed = Some(true);
                        row.restart = restart;
                    }
                    Err(e) => {
                        // Refused while playing, or declined: nothing its page helps with
                        row.failed = !matches!(e.code.as_str(), "usbip.streaming" | "usbip.uac_cancelled");
                        app::notify(app::error_text(&e), NoticeKind::Error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for UsbipRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        if self.restart {
            return div()
                .flex()
                .items_center()
                .gap(theme::S1)
                .text_color(p.warn_text)
                .child(icon(IconName::Warning))
                .child(div().min_w_0().child(t("usbip.restart")));
        }
        if self.installed != Some(false) {
            return div();
        }
        let page = || {
            ui::button("usbip-page", t("cables.download"), ButtonKind::Default)
                .icon(icon(IconName::Open))
                .on_click(|_, _, cx| host::open_url(LINKS.usbip_releases, cx))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::S2)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("usbip-win2"))
            .child(div().text_color(p.text_2).child(t("usbip.open_source")))
            .child(div().flex_1())
            .child(
                ui::button("usbip-install", t("cables.install"), ButtonKind::Default)
                    .icon(icon(IconName::ArrowDownload))
                    .loading(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))),
            )
            .when(self.failed, |d| d.child(page()))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::UsbipRow;
    use crate::testing::{Answer, Harness, snapshot};

    /// Nothing while installed; else Install asks, installs and then says
    /// that the PC has to restart
    #[gpui_kit::test]
    fn installs_after_asking_and_asks_for_a_restart(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        h.answer("adapter.usbip", Answer::Ok(json!(true)));
        let (_, row) = h.open(cx, |_, cx| cx.new(UsbipRow::new));
        h.settle(cx);
        assert_eq!(row.read_with(cx, |r, _| r.installed), Some(true));

        h.answer("adapter.usbip", Answer::Ok(json!(false)));
        h.answer("adapter.install_usbip", Answer::Hold);
        let (w, row) = h.open(cx, |_, cx| cx.new(UsbipRow::new));
        h.settle(cx);
        h.on(cx, w, |window, cx| window.click("usbip-install", cx));
        assert!(h.calls("adapter.install_usbip").is_empty());
        h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
        assert_eq!(h.calls("adapter.install_usbip").len(), 1);
        assert!(row.read_with(cx, |r, _| r.busy));
        h.release(cx, "adapter.install_usbip", Ok(json!(true)));
        row.read_with(cx, |r, _| assert!(!r.busy && r.restart && r.installed == Some(true)));
    }

    /// A failed download offers its page, a declined prompt does not
    #[gpui_kit::test]
    fn a_failure_offers_its_page(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        h.answer("adapter.usbip", Answer::Ok(json!(false)));
        h.answer("adapter.install_usbip", Answer::Hold);
        let (w, row) = h.open(cx, |_, cx| cx.new(UsbipRow::new));
        h.settle(cx);
        for (code, failed) in [("usbip.uac_cancelled", false), ("usbip.download_failed", true)] {
            h.on(cx, w, |window, cx| window.click("usbip-install", cx));
            h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
            h.release(cx, "adapter.install_usbip", Err(code));
            row.read_with(cx, |r, _| assert!(!r.busy && r.failed == failed && r.installed == Some(false)));
        }
    }
}
