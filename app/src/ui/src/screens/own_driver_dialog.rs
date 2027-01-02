//! Turning on Developer > Adapters > KikuLink's own driver. A fault in a
//! kernel driver can stop Windows with a blue screen, so the dialog says so
//! plainly, says how to get back, and asks for a tick before its danger
//! button can be pressed; Cancel has the focus when it opens, so Enter and
//! Escape cancel. The core turns the setting on only through
//! adapter.own_driver_enable, never through settings.set; declined, WinUSB
//! stays the method.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::{App, AppContext as _, Entity, IntoElement, ParentElement as _, Styled as _, Window, div};
use ipc::Method;
use ui_model::i18n::t;

use crate::app;
use crate::app::NoticeKind;
use crate::theme;
use crate::ui::dialog::{self, Question};

/// The risks, in the order the dialog lists them
const RISKS: [&str; 5] = [
    "ui.dev.own_driver_risk_untested",
    "ui.dev.own_driver_risk_crash",
    "ui.dev.own_driver_risk_anytime",
    "ui.dev.own_driver_risk_work",
    "ui.dev.own_driver_risk_back",
];

/// Opens the warning; confirmed, the core turns the own driver on
pub fn open_own_driver_dialog(window: &mut Window, cx: &mut App) {
    let understood: Entity<bool> = cx.new(|_| false);
    // Cancel has the focus: Enter and Escape both cancel
    let cancel = cx.focus_handle();
    let question = {
        let (understood, cancel) = (understood.clone(), cancel.clone());
        move |_: &mut Window, cx: &mut App| {
            let mut q = Question::new(t("ui.dev.own_driver_title"))
                .confirm(t("ui.dev.own_driver_confirm"))
                .danger()
                .warn()
                .cancel_focus(cancel.clone());
            q.confirm_disabled = !*understood.read(cx);
            q
        }
    };
    let body = {
        let understood = understood.clone();
        move |_: &mut Window, cx: &mut App| {
            let risks = RISKS.iter().map(|k| {
                div()
                    .flex()
                    .items_start()
                    .gap(theme::S2)
                    .child(div().child("•"))
                    .child(div().flex_1().min_w_0().child(t(k)))
            });
            let checked = *understood.read(cx);
            let understood = understood.clone();
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .child(div().min_w_0().child(t("ui.dev.own_driver_lead")))
                .child(div().flex().flex_col().gap(theme::S1).pl(theme::S2).children(risks))
                .child(
                    Checkbox::new("own-driver-understood")
                        .label(t("ui.dev.own_driver_understood"))
                        .checked(checked)
                        .on_change(move |v: &bool, _, cx| {
                            understood.update(cx, |u, cx| {
                                *u = *v;
                                cx.notify();
                            });
                            cx.refresh_windows();
                        }),
                )
                .into_any_element()
        }
    };
    let busy = dialog::busy_state(cx);
    dialog::ask_run(
        question,
        busy,
        body,
        move |_, cx| {
            let task = app::request::<serde_json::Value>(Method::AdapterOwnDriverEnable { risk_understood: true }, cx);
            cx.spawn(async move |cx| match task.await {
                Ok(_) => true,
                Err(e) => {
                    cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx));
                    false
                }
            })
        },
        window,
        cx,
    );
    window.focus(&cancel, cx);
}

#[cfg(test)]
mod interaction_tests;
