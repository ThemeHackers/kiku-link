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

/// The device's own switch: saved for its address, and greyed out while
/// nothing connects automatically
#[gpui_kit::test]
fn a_device_can_be_left_out_of_automatic_connecting(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, (900., 700.), 0);
    h.on(cx, w, |window, cx| window.click("auto-connect", cx));
    h.settle(cx);
    let saved = h.calls("settings.set").last().expect("the settings were saved")["settings"].clone();
    assert_eq!(saved["device_modes"][ADDR]["no_auto_connect"], json!(true));
    assert_eq!(saved["auto_reconnect"], json!(true), "the setting for every device stays");

    h.edit(cx, |s| {
        s["settings"]["auto_reconnect"] = json!(false);
        s["settings"]["connect_at_startup"] = json!(false);
    });
    h.settle(cx);
    let before = h.calls("settings.set").len();
    h.on(cx, w, |window, cx| window.click("auto-connect", cx));
    h.settle(cx);
    assert_eq!(h.calls("settings.set").len(), before, "nothing to turn off");
}

/// Which of the card's rows for every audio device the window shows
fn shown(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, ids: &[&'static str]) -> Vec<bool> {
    let ids = ids.to_vec();
    h.on(cx, w, move |window, _| ids.iter().map(|id| window.try_find(*id).is_some()).collect())
}

const EVERYONE: [&str; 7] = [
    "volume-sync",
    "volume-indicator",
    "volume-limit",
    "switch-calls-output",
    "media-keys",
    "auto-reconnect",
    "connect-at-startup",
];
const AWAY: [&str; 3] = ["away-reconnect", "away-reconnect-minutes", "away-reconnect-count"];

/// Volume Sync where the system's volume can be read: Windows, macOS and
/// Linux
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
    assert_eq!(Offers::PORTABLE.volume_sync, cfg!(any(target_os = "macos", target_os = "linux")));
}

/// The output for calls is switched too only when asked for, and only
/// Windows has one (issue #1308)
#[gpui_kit::test]
fn the_output_for_calls_is_switched_on_request(cx: &mut TestAppContext) {
    use crate::offers::Offers;
    let mut h = Harness::start(cx, snapshot());
    let (w, d) = h.open_sized(cx, (900., 700.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
    for (offers, there) in [(Offers::PORTABLE, false), (Offers::WINDOWS, true)] {
        cx.update(|cx| {
            crate::host::set_offers(offers, cx);
            d.update(cx, |_, cx| cx.notify());
        });
        h.settle(cx);
        assert_eq!(shown(&mut h, cx, w, &["switch-calls-output"]), [there]);
    }
    h.on(cx, w, |window, cx| window.click("switch-calls-output", cx));
    h.settle(cx);
    let saved = h.calls("settings.set").last().expect("the settings were saved")["settings"].clone();
    assert_eq!(saved["switch_calls_output"], json!(true), "it was off");
}

/// The headphones' buttons, where the system's players can be reached
#[gpui_kit::test]
fn media_keys_show_where_the_system_has_them(cx: &mut TestAppContext) {
    use crate::offers::Offers;
    let mut h = Harness::start(cx, snapshot());
    let (w, d) = h.open_sized(cx, (900., 700.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
    for media_keys in [true, false] {
        cx.update(|cx| {
            crate::host::set_offers(Offers { media_keys, ..Offers::PORTABLE }, cx);
            d.update(cx, |_, cx| cx.notify());
        });
        h.settle(cx);
        assert_eq!(shown(&mut h, cx, w, &["media-keys", "auto-reconnect"]), [media_keys, true]);
    }
    assert_eq!(Offers::PORTABLE.media_keys, cfg!(target_os = "linux"));
    assert_eq!(Offers::PORTABLE.media_keys_feature, cfg!(target_os = "macos"));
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
        assert_eq!(shown(&mut h, cx, w, &EVERYONE), [true; 7], "developer mode {developer}");
        assert_eq!(shown(&mut h, cx, w, &AWAY), [false; 3], "developer mode {developer}");

        // The Developer tab: the out-of-range rows instead (a Developer tab
        // left open shows Settings once developer mode is off)
        h.on(cx, w, |_, cx| d.update(cx, |d, cx| d.select_tab(SettingsTab::Developer, cx)));
        h.settle(cx);
        assert_eq!(shown(&mut h, cx, w, &AWAY), [developer; 3], "developer mode {developer}");
        assert_eq!(shown(&mut h, cx, w, &EVERYONE), [!developer; 7], "developer mode {developer}");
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

/// Linux: the system's driver takes no headset microphone, told where the
/// microphone is turned on
#[gpui_kit::test]
fn a_microphone_the_adapter_does_not_carry_is_told_of(cx: &mut TestAppContext) {
    let mut note = |mode: &str, way: serde_json::Value| {
        let mut s = snapshot();
        s["adapter"]["adapters"] = json!([{
            "instance_id": "usb-1", "vid": 0x0BDA, "pid": 0x8771, "display_name": "Adapter", "device_name": "",
            "vendor": "Realtek", "driver": "winusb", "driver_service": "", "realtek_chip": null,
            "firmware_present": null, "firmware_files": [], "way": way, "direct_possible": true,
        }]);
        s["devices"] = json!([device(ADDR, "Headset")]);
        s["profiles"] = json!([profile("Headset", ADDR, "Headset", json!({"headset_mic": mode}))]);
        let mut h = Harness::start(cx, s);
        let (w, _) = h.open_sized(cx, (720., 608.), |window, cx| cx.new(|cx| Devices::new(window, cx)));
        h.on(cx, w, |window, _| window.try_find("mic-adapter-note").map(|e| e.label().unwrap_or_default().to_owned()))
    };
    let text = "The microphone does not work through the system driver. In Adapters, set Adapter access to Direct.";
    assert_eq!(note("auto", json!("system")).as_deref(), Some(text));
    assert_eq!(note("off", json!("system")), None);
    assert_eq!(note("auto", json!("direct")), None);
    assert_eq!(note("auto", json!(null)), None);
}
