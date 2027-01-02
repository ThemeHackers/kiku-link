//! The channel hopping box typed into: Manual takes a list of Wi-Fi
//! channels (1-14, in any order and form ui_model::view::adapter
//! parse_afh_channels reads) when it is left or Enter is pressed; anything
//! else is not saved; Auto shows what it avoids and takes no typing.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use serde_json::json;

use super::*;
use crate::testing::{Harness, snapshot};

fn open(cx: &mut TestAppContext, afh: &str) -> (Harness, AnyWindowHandle, Entity<Adapter>) {
    let mut s = snapshot();
    s["settings"]["afh"] = json!(afh);
    let mut h = Harness::start(cx, s);
    let (w, a) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Adapter::new(window, cx)));
    // AFH is on the Bluetooth settings tab
    h.on(cx, w, |_, cx| a.update(cx, |a, cx| a.select_tab(AdapterTab::Bluetooth, cx)));
    (h, w, a)
}

/// The box takes the keys one at a time, as the user types (it shows the
/// adapter's state again whenever it draws)
fn type_channels(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, a: &Entity<Adapter>, text: &str) {
    let input = cx.read(|cx| a.read(cx).afh_input.clone());
    h.on(cx, w, |window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    // Select all and delete, then what the box shows is told before it draws
    cx.update_window(w, |_, window, cx| {
        window.press("secondary-a", cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("backspace").unwrap(), cx);
    })
    .unwrap();
    h.settle(cx);
    h.type_text(cx, w, text);
}

fn saved_afh(h: &Harness) -> Vec<String> {
    h.calls("settings.set").iter().map(|p| p["settings"]["afh"].as_str().unwrap_or_default().to_owned()).collect()
}

#[gpui_kit::test]
fn manual_channels_are_saved_when_entered(cx: &mut TestAppContext) {
    let (mut h, w, a) = open(cx, "1,6");
    type_channels(&mut h, cx, w, &a, " 11 , 1 6 ");
    assert_eq!(cx.read(|cx| a.read(cx).afh_channels.clone()), " 11 , 1 6 ");
    assert!(saved_afh(&h).is_empty(), "saved while typing");
    h.key(cx, w, "enter");
    assert_eq!(saved_afh(&h), ["1,6,11"]);
    // Out of range or no number: kept in the box, not saved
    for bad in ["15", "0", "6;11", "abc"] {
        type_channels(&mut h, cx, w, &a, bad);
        h.key(cx, w, "enter");
        assert_eq!(saved_afh(&h).len(), 1, "{bad:?} saved");
        assert!(cx.read(|cx| afh_channels_bad(true, &a.read(cx).afh_channels)));
    }
    // An empty box saves nothing either
    type_channels(&mut h, cx, w, &a, "");
    h.key(cx, w, "enter");
    assert_eq!(saved_afh(&h).len(), 1);
    // Left with Tab
    type_channels(&mut h, cx, w, &a, "0x3,13");
    h.key(cx, w, "tab");
    assert_eq!(saved_afh(&h).last().map(String::as_str), Some("3,13"));
}

/// The box being typed into is never put back to what it showed before,
/// whatever is drawn between two keys: Ctrl+A and Backspace as two separate
/// presses, each followed by a frame, empty it, and a new state from the core
/// while it has the keyboard leaves what is typed. The old UI's input kept
/// its own text until left.
#[gpui_kit::test]
fn the_box_being_typed_into_is_never_put_back(cx: &mut TestAppContext) {
    let (mut h, w, a) = open(cx, "1,6");
    let input = cx.read(|cx| a.read(cx).afh_input.clone());
    let shown = |cx: &TestAppContext| cx.read(|cx| input.read(cx).value().to_string());
    h.on(cx, w, |window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    h.on(cx, w, |window, cx| window.press("secondary-a", cx));
    h.on(cx, w, |window, cx| window.press("backspace", cx));
    assert_eq!(shown(cx), "");
    h.on(cx, w, |window, cx| window.input("11", cx));
    assert_eq!(shown(cx), "11");
    // The core's state changes meanwhile (another setting): the box keeps it
    h.edit(cx, |s| s["settings"]["media_keys"] = json!(true));
    assert_eq!(shown(cx), "11");
    assert!(saved_afh(&h).is_empty(), "saved while typing");
    // Left: saved, and shown as typed
    h.key(cx, w, "tab");
    assert_eq!(saved_afh(&h), ["11"]);
    assert_eq!(shown(cx), "11");
}

#[gpui_kit::test]
fn auto_takes_no_typing(cx: &mut TestAppContext) {
    let (mut h, w, a) = open(cx, "auto");
    type_channels(&mut h, cx, w, &a, "6");
    h.key(cx, w, "enter");
    assert!(saved_afh(&h).is_empty());
    assert_eq!(cx.read(|cx| a.read(cx).afh_input.read(cx).value().to_string()), "");
}

/// The adapter's developer settings: a Developer tab in developer mode only
#[gpui_kit::test]
fn the_developer_tab_holds_the_adapters_developer_settings(cx: &mut TestAppContext) {
    for developer in [false, true] {
        let mut s = snapshot();
        s["settings"]["developer_mode"] = json!(developer);
        let mut h = Harness::start(cx, s);
        let (w, a) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Adapter::new(window, cx)));
        h.settle(cx);
        let shows = |h: &mut Harness, cx: &mut TestAppContext, id: &'static str| {
            h.on(cx, w, move |window, _| window.try_find(id).is_some())
        };
        assert!(!shows(&mut h, cx, "dev-mtk-iso-bulk"), "developer mode {developer}");
        h.on(cx, w, |_, cx| a.update(cx, |a, cx| a.select_tab(AdapterTab::Developer, cx)));
        h.settle(cx);
        for id in ["dev-feature-realtek-package-patch", "dev-adapter-filter", "dev-mtk-iso-bulk"] {
            assert_eq!(shows(&mut h, cx, id), developer, "{id}, developer mode {developer}");
        }
        // Outside developer mode the adapters show instead
        assert_eq!(cx.read(|cx| a.read(cx).tab), if developer { AdapterTab::Developer } else { AdapterTab::Adapters });
    }
}

/// No driver to change: the card has its firmware only
#[gpui_kit::test]
fn a_system_without_drivers_shows_none(cx: &mut TestAppContext) {
    use crate::offers::Offers;
    let mut s = snapshot();
    s["adapter"]["adapters"] = json!([{
        "instance_id": "usb-1", "vid": 0x0BDA, "pid": 0x8771, "display_name": "Adapter", "device_name": "",
        "vendor": "Realtek", "driver": "winusb", "driver_service": "WinUSB", "realtek_chip": null,
        "firmware_present": null, "firmware_files": [],
    }]);
    let mut h = Harness::start(cx, s);
    let (w, a) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Adapter::new(window, cx)));
    for (offers, there) in [(Offers::WINDOWS, true), (Offers::PORTABLE, false)] {
        cx.update(|cx| {
            crate::host::set_offers(offers, cx);
            a.update(cx, |_, cx| cx.notify());
        });
        h.settle(cx);
        let shown = |h: &mut Harness, cx: &mut TestAppContext, part: &str| {
            h.on(cx, w, |window, _| window.try_find(key_id(part, "usb-1")).is_some())
        };
        assert_eq!(shown(&mut h, cx, "restore"), there);
        assert!(shown(&mut h, cx, "fold"));
    }
}

/// Without a driver box the card itself says why the adapter cannot be
/// used, folded too, and the page does not repeat it
#[gpui_kit::test]
fn a_system_without_drivers_says_why_an_adapter_is_refused(cx: &mut TestAppContext) {
    use crate::offers::Offers;
    let refused = json!({ "key": "error.adapter_no_access", "args": [] });
    let mut s = snapshot();
    s["adapter"]["status"] = json!("error");
    s["adapter"]["error"] = refused.clone();
    s["adapter"]["adapters"] = json!([{
        "instance_id": "usb-1", "vid": 0x0BDA, "pid": 0x8771, "display_name": "Adapter", "device_name": "",
        "vendor": "Realtek", "driver": "winusb", "driver_service": "", "realtek_chip": null,
        "firmware_present": null, "firmware_files": [],
        "health": { "issue": "problem", "message": refused },
    }]);
    let mut h = Harness::start(cx, s);
    let (w, a) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Adapter::new(window, cx)));
    for (offers, drivers) in [(Offers::PORTABLE, false), (Offers::WINDOWS, true)] {
        for folded in [false, true] {
            cx.update(|cx| {
                crate::host::set_offers(offers, cx);
                a.update(cx, |a, cx| {
                    a.folded.insert("usb-1".into(), folded);
                    cx.notify();
                });
            });
            h.settle(cx);
            let shown = |h: &mut Harness, cx: &mut TestAppContext, id: ElementId| {
                h.on(cx, w, move |window, _| window.try_find(id).is_some())
            };
            assert_eq!(shown(&mut h, cx, key_id("health", "usb-1")), !drivers, "drivers {drivers}, folded {folded}");
            assert!(!shown(&mut h, cx, key_id("repair", "usb-1")));
            assert!(!shown(&mut h, cx, "adapter-error-copy".into()));
        }
    }
}

/// How BlueCaster reaches the adapters: a choice on Linux only, Automatic
/// with the way it picks; none while the command line set the way
#[gpui_kit::test]
fn the_way_to_the_adapters_is_chosen_where_there_are_two(cx: &mut TestAppContext) {
    use crate::offers::Offers;
    const LINUX: Offers = Offers { system_adapters: true, ..Offers::PORTABLE };
    const MACOS: Offers = Offers { system_adapters: false, ..Offers::PORTABLE };
    let adapter = json!({
        "instance_id": "usb-1", "vid": 0x0BDA, "pid": 0x8771, "display_name": "Adapter", "device_name": "",
        "vendor": "Realtek", "driver": "winusb", "driver_service": "", "realtek_chip": null,
        "firmware_present": null, "firmware_files": [],
        "way": "system", "way_auto": "system", "direct_possible": true,
    });
    let start = |cx: &mut TestAppContext, offers, adapters, forced| {
        let mut s = snapshot();
        s["adapter"]["adapters"] = adapters;
        s["adapter"]["way_forced"] = forced;
        let mut h = Harness::start(cx, s);
        let (w, a) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Adapter::new(window, cx)));
        cx.update(|cx| {
            crate::host::set_offers(offers, cx);
            a.update(cx, |_, cx| cx.notify());
        });
        h.settle(cx);
        (h, w)
    };
    let label = |h: &mut Harness, cx: &mut TestAppContext, w| {
        h.on(cx, w, |window, _| window.try_find("adapter-way").map(|e| e.label().unwrap_or_default().to_owned()))
    };
    for offers in [Offers::WINDOWS, MACOS] {
        let (mut h, w) = start(cx, offers, json!([adapter]), json!(null));
        assert_eq!(label(&mut h, cx, w), None);
    }
    let (mut h, w) = start(cx, LINUX, json!([adapter]), json!(null));
    assert_eq!(label(&mut h, cx, w).as_deref(), Some("Adapter access: Auto (System driver)"));
    h.on(cx, w, |window, cx| window.click("adapter-way", cx));
    let direct = h.on(cx, w, |window, _| window.find_all("choice")[1].bounds().center());
    h.on(cx, w, |window, cx| crate::testing::click_at(window, direct, cx));
    h.settle(cx);
    let saved: Vec<_> = h.calls("settings.set").iter().map(|p| p["settings"]["adapter_way"].clone()).collect();
    assert_eq!(saved, ["direct"]);
    // Also without an adapter: the way chosen may be why there is none
    let (mut h, w) = start(cx, LINUX, json!([]), json!(null));
    assert_eq!(label(&mut h, cx, w).as_deref(), Some("Adapter access: Auto"));
    // Set by the command line: shown, and nothing opens
    let (mut h, w) = start(cx, LINUX, json!([adapter]), json!("direct"));
    assert_eq!(label(&mut h, cx, w).as_deref(), Some("Adapter access: Direct"));
    h.on(cx, w, |window, cx| window.click("adapter-way", cx));
    assert!(h.on(cx, w, |window, _| window.find_all("choice").is_empty()));
    assert!(h.calls("settings.set").is_empty());
}
