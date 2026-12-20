//! The own driver's warning, driven as a user does: the danger button stays
//! disabled until the box is ticked, Cancel has the focus (Enter and
//! Escape cancel) and asks the core for nothing, and a confirmation asks the core (never
//! settings.set) to turn the own driver on.

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use serde_json::json;

use super::*;
use crate::testing::{Answer, Blank, Harness, snapshot};

fn open(cx: &mut TestAppContext) -> (Harness, AnyWindowHandle) {
    let mut h = Harness::start(cx, snapshot());
    h.answer("adapter.own_driver_enable", Answer::Ok(json!(null)));
    let (w, _) = h.open(cx, |_, cx| cx.new(|_| Blank));
    h.on(cx, w, open_own_driver_dialog);
    (h, w)
}

fn dialog_open(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) -> bool {
    h.on(cx, w, |window, cx| window.has_active_dialog(cx))
}

fn confirm_enabled(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) -> bool {
    h.on(cx, w, |window, _| window.find("dialog-confirm").disabled() != Some(true))
}

#[gpui_kit::test]
fn the_box_must_be_ticked_before_the_danger_button(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx);
    assert!(dialog_open(&mut h, cx, w));
    assert!(!confirm_enabled(&mut h, cx, w));
    h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
    h.settle(cx);
    assert!(h.calls("adapter.own_driver_enable").is_empty());
    assert!(dialog_open(&mut h, cx, w));
    h.on(cx, w, |window, cx| window.click("own-driver-understood", cx));
    assert!(confirm_enabled(&mut h, cx, w));
    h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
    h.settle(cx);
    assert_eq!(h.calls("adapter.own_driver_enable"), [json!({ "risk_understood": true })]);
    // Never through settings.set, which cannot turn it on
    assert!(h.calls("settings.set").iter().all(|p| p["settings"]["own_driver"] != json!(true)));
    assert!(!dialog_open(&mut h, cx, w));
}

#[gpui_kit::test]
fn cancel_has_the_focus_and_enter_cancels(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx);
    h.settle(cx);
    assert_eq!(h.on(cx, w, |window, _| window.find("dialog-cancel").focused()), Some(true));
    // Ticked or not, Enter presses Cancel
    h.on(cx, w, |window, cx| window.click("own-driver-understood", cx));
    h.on(cx, w, |window, cx| window.press("enter", cx));
    h.settle(cx);
    assert!(!dialog_open(&mut h, cx, w));
    assert!(h.calls("adapter.own_driver_enable").is_empty());
}

#[gpui_kit::test]
fn escape_cancels(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx);
    h.on(cx, w, |window, cx| window.click("own-driver-understood", cx));
    h.on(cx, w, |window, cx| window.press("escape", cx));
    h.settle(cx);
    assert!(!dialog_open(&mut h, cx, w));
    assert!(h.calls("adapter.own_driver_enable").is_empty());
}

#[gpui_kit::test]
fn cancel_keeps_winusb(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx);
    h.on(cx, w, |window, cx| window.click("own-driver-understood", cx));
    h.on(cx, w, |window, cx| window.click("dialog-cancel", cx));
    h.settle(cx);
    assert!(!dialog_open(&mut h, cx, w));
    assert!(h.calls("adapter.own_driver_enable").is_empty());
    assert!(h.calls("settings.set").is_empty());
}

#[gpui_kit::test]
fn a_refusal_keeps_the_dialog_open(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx);
    h.answer("adapter.own_driver_enable", Answer::Err("developer.off".into()));
    h.on(cx, w, |window, cx| window.click("own-driver-understood", cx));
    h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
    h.settle(cx);
    assert_eq!(h.calls("adapter.own_driver_enable").len(), 1);
    assert!(dialog_open(&mut h, cx, w));
}
