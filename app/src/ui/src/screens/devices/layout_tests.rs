//! Audio Devices' layout: a device's output and input side by side where
//! the page has room for both, and the card to add devices at the bottom
//! leaving the saved devices their share of a low window.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, px};
use serde_json::json;

use super::Devices;
use crate::testing::{Harness, device, profile, snapshot};
use crate::ui::device_picker::FOUND_MIN_H;

const ADDR: &str = "0A:00:00:00:00:03";

/// The screen in a window as large as the main window's page; `found`
/// more devices a scan found
fn open(cx: &mut TestAppContext, size: (f32, f32), found: usize) -> (Harness, AnyWindowHandle) {
    let mut s = snapshot();
    let mut devices = vec![device(ADDR, "Headset")];
    for i in 0..found {
        devices.push(json!({
            "address": format!("0A:00:00:00:01:{i:02X}"), "name": format!("Found {i}"), "saved": false, "audio": true,
            "rssi": -60
        }));
    }
    s["devices"] = json!(devices);
    s["profiles"] = json!([profile("Headset", ADDR, "Headset", json!({}))]);
    let mut h = Harness::start(cx, s);
    let (w, _) = h.open_sized(cx, size, |window, cx| cx.new(|cx| Devices::new(window, cx)));
    (h, w)
}

#[gpui_kit::test]
fn output_and_input_are_side_by_side_in_the_default_window(cx: &mut TestAppContext) {
    // The page of the 960 px default window, beside its 240 px navigation
    let (mut h, w) = open(cx, (720., 608.), 0);
    let (out, mic) =
        h.on(cx, w, |window, _| (window.find("capture-source").bounds(), window.find("mic-output").bounds()));
    assert!(mic.left() >= out.right(), "the input side is right of the output side: {out:?} {mic:?}");
    assert!(mic.top() < out.bottom() && out.top() < mic.bottom(), "in one line: {out:?} {mic:?}");
}

#[gpui_kit::test]
fn output_and_input_stack_without_room_for_both(cx: &mut TestAppContext) {
    // The navigation opened in the smallest window: 780 - 240
    let (mut h, w) = open(cx, (540., 608.), 0);
    let (out, mic) =
        h.on(cx, w, |window, _| (window.find("capture-source").bounds(), window.find("mic-output").bounds()));
    assert!(mic.top() >= out.bottom(), "the input side is under the output side: {out:?} {mic:?}");
}

#[gpui_kit::test]
fn the_add_card_leaves_the_saved_devices_room_in_the_smallest_window(cx: &mut TestAppContext) {
    // The smallest main window (780 x 520) less its title bar, the
    // navigation closed; a scan that found more than fits
    let (mut h, w) = open(cx, (728., 488.), 8);
    // Scan is in the card's head, the address field's button under the
    // found devices: between them the list, the field's label and the gaps
    let (scan, add) = h.on(cx, w, |window, _| (window.find("scan").bounds(), window.find("use-address").bounds()));
    assert!(add.top() - scan.bottom() <= px(FOUND_MIN_H + 60.), "the found devices scroll: {scan:?} {add:?}");
    assert!(add.bottom() <= px(488.), "the whole card is in the window: {add:?}");
    assert!(scan.top() >= px(488. * 0.4), "the saved devices keep their share: {scan:?}");
}
