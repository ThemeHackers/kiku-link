//! Audio Devices' layout: a device's output and input side by side where
//! the page has room for both, and adding devices from a button.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};
use serde_json::json;

use super::Devices;
use crate::testing::{Harness, device, profile, snapshot};
use crate::ui::codec_dev::SettingsTab;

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
fn reconnecting_paired_headphones_and_the_fallback_output_have_a_place(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, (720., 608.), 0);
    let (reconnect, fallback) = h.on(cx, w, |window, _| {
        (window.try_find("auto-connect-paired").is_some(), window.try_find("fallback-output").is_some())
    });
    assert!(reconnect, "the opt-in reconnect toggle is on the page");
    assert!(fallback, "the output to play on when the headphones disconnect is chosen here");
}

#[gpui_kit::test]
fn adding_devices_is_a_button_not_a_card(cx: &mut TestAppContext) {
    // The smallest main window (780 x 520) less its title bar, the
    // navigation closed; a scan that found more than fits
    let (mut h, w) = open(cx, (728., 488.), 8);
    let (add, scan) =
        h.on(cx, w, |window, _| (window.try_find("devices-add").is_some(), window.try_find("scan").is_some()));
    assert!(add, "the page has the button that opens the dialog");
    assert!(!scan, "the scan is in the dialog only");
}

#[gpui_kit::test]
fn default_output_switching_can_be_turned_off_outside_developer_mode(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["developer_mode"] = json!(false);
    s["devices"] = json!([device(ADDR, "Headset")]);
    s["profiles"] = json!([profile(
        "Headset",
        ADDR,
        "Headset",
        json!({
            "capture_mode": "output",
            "audio_device_id": "{aux}",
            "audio_device_name": "Voicemeeter Aux Input",
            "auto_switch_device": true
        })
    )]);
    let mut h = Harness::start(cx, s);
    h.answer(
        "audio.devices",
        crate::testing::Answer::Ok(json!([
            {"id": "{main}", "name": "Voicemeeter Input", "is_default": true, "is_virtual": true},
            {"id": "{aux}", "name": "Voicemeeter Aux Input", "is_default": false, "is_virtual": false}
        ])),
    );
    // Taller than upstream's window: KikuLink's all-devices card has the
    // extra fallback-output rows, which push the device card down
    let (w, _) = h.open_sized(cx, (900., 1200.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
    h.settle(cx);

    // The Default checkbox beside Output Source is there without developer
    // mode; the settings have no switch of their own for it
    let (per_device, global) = h.on(cx, w, |window, _| {
        (window.try_find("auto-switch").is_some(), window.try_find("auto-switch-output").is_some())
    });
    assert!(per_device, "Output Source shows the Default checkbox outside developer mode");
    assert!(!global, "no second, global switch");

    // Turning the checkbox off saves auto_switch_device = false
    h.on(cx, w, |window, cx| window.click("auto-switch", cx));
    h.settle(cx);
    assert_eq!(h.last_saved()["auto_switch_device"], json!(false));
}

/// Which of the card's rows for every audio device the window shows
fn shown(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, ids: &[&'static str]) -> Vec<bool> {
    let ids = ids.to_vec();
    h.on(cx, w, move |window, _| ids.iter().map(|id| window.try_find(*id).is_some()).collect())
}

const EVERYONE: [&str; 5] = ["volume-sync", "volume-indicator", "media-keys", "auto-reconnect", "connect-at-startup"];
const AWAY: [&str; 3] = ["away-reconnect", "away-reconnect-minutes", "away-reconnect-count"];

/// Volume Sync where the system's volume can be read: Windows and macOS
#[gpui_kit::test]
fn volume_sync_shows_where_the_system_has_it(cx: &mut TestAppContext) {
    use crate::offers::Offers;
    let mut h = Harness::start(cx, snapshot());
    let (w, d) = h.open_sized(cx, (900., 700.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
    for volume_sync in [true, false] {
        cx.update(|cx| {
            crate::host::set_offers(Offers { volume_sync, ..Offers::PORTABLE }, cx);
            d.update(cx, |_, cx| cx.notify());
        });
        h.settle(cx);
        assert_eq!(shown(&mut h, cx, w, &["volume-sync", "auto-reconnect"]), [volume_sync, true]);
    }
    const { assert!(Offers::WINDOWS.volume_sync) };
    assert_eq!(Offers::PORTABLE.volume_sync, cfg!(target_os = "macos"));
}

#[gpui_kit::test]
fn out_of_range_reconnecting_is_set_in_developer_mode_only(cx: &mut TestAppContext) {
    for developer in [false, true] {
        let mut s = snapshot();
        s["settings"]["developer_mode"] = json!(developer);
        s["settings"]["away_reconnect_mode"] = json!("unlimited");
        let mut h = Harness::start(cx, s);
        let (w, d) = h.open_sized(cx, (900., 700.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
        h.settle(cx);

        // Settings first: everyone's rows, the tabs in developer mode only
        assert_eq!(shown(&mut h, cx, w, &["devices-settings-tabs"]), [developer], "developer mode {developer}");
        assert_eq!(shown(&mut h, cx, w, &EVERYONE), [true; 5], "developer mode {developer}");
        assert_eq!(shown(&mut h, cx, w, &AWAY), [false; 3], "developer mode {developer}");

        // The Developer tab: the out-of-range rows instead (a Developer tab
        // left open shows Settings once developer mode is off)
        h.on(cx, w, |_, cx| d.update(cx, |d, cx| d.select_tab(SettingsTab::Developer, cx)));
        h.settle(cx);
        assert_eq!(shown(&mut h, cx, w, &AWAY), [developer; 3], "developer mode {developer}");
        assert_eq!(shown(&mut h, cx, w, &EVERYONE), [!developer; 5], "developer mode {developer}");
    }
}

#[gpui_kit::test]
fn child_rows_are_indented_under_their_parent(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["developer_mode"] = json!(true);
    let mut h = Harness::start(cx, s);
    let (w, d) = h.open_sized(cx, (900., 700.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
    h.settle(cx);
    // The tabs start where the card's rows start
    let left = |h: &mut Harness, cx: &mut TestAppContext, id: &'static str| {
        h.on(cx, w, move |window, _| window.find(id).bounds().left())
    };
    let edge = left(&mut h, cx, "devices-settings-tabs");
    assert!(left(&mut h, cx, "volume-indicator-row") > edge, "the volume indicator is under Volume Sync");

    h.on(cx, w, |_, cx| d.update(cx, |d, cx| d.select_tab(SettingsTab::Developer, cx)));
    h.settle(cx);
    let minutes = left(&mut h, cx, "away-reconnect-minutes-row");
    assert!(minutes > edge, "Try every is under the mode");
    assert_eq!(left(&mut h, cx, "away-reconnect-count-row"), minutes, "Attempts lines up with Try every");
}
