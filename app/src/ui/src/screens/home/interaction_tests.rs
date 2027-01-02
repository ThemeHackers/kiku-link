//! Home as the user sees it: the maker's app hint no longer banners over
//! the cards while the stream that fell back plays; the codec badge's
//! warning icon carries the full text as its tooltip instead.

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::testing::{Answer, Harness, device, profile, snapshot};

const ADDR: &str = "0A:00:00:00:00:03";
const PROFILE: &str = "Test Buds (LDAC)";
const HINT: &str = "To use LDAC, turn it on in the Sony app. Also turn off connecting to two devices at once.";

/// LDAC chosen, AAC streams; `message` is the core's
fn state(message: Value) -> Value {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["devices"] = json!([device(ADDR, "Test Buds")]);
    s["profiles"] = json!([profile(PROFILE, ADDR, "Test Buds", json!({"codec": "ldac"}))]);
    s["active_profile"] = json!(PROFILE);
    s["stream"] = json!({"state": "streaming", "message": message, "profile": PROFILE,
        "info": {"codec": "AAC", "bitrate_kbps": 256, "sample_rate": 48000, "channels": 2,
            "source_sample_rate": 48000, "source_channels": 2, "source_bits": 32,
            "requested_codec": "LDAC", "requested_in_use": false}});
    s
}

fn open(cx: &mut TestAppContext, message: Value) -> (Harness, AnyWindowHandle) {
    let mut h = Harness::start(cx, state(message));
    h.answer("audio.devices", Answer::Ok(json!([])));
    let (w, _) = h.open_sized(cx, (1000., 900.), |window, cx| cx.new(|cx| Home::new(window, cx)));
    (h, w)
}

fn banner_shown(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) -> bool {
    h.on(cx, w, |window, _| window.try_find_by_label(HINT).is_some_and(|e| e.visible()))
}

#[gpui_kit::test]
fn the_makers_app_hint_no_longer_banners_over_home(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, json!({"key": "status.connected_fallback_app", "args": ["LDAC", "Sony"]}));
    // No banner line over the cards any more: Home passes hint_shown=false,
    // so the codec badge's warning tooltip gives the full maker's-app text
    // (that text itself is covered by ui-model's fallback_help tests; the
    // badge stands in the card's own view, outside this query's root scope)
    assert!(!banner_shown(&mut h, cx, w));
    // Another reason for the fallback: still no banner
    h.edit(cx, |s| s["stream"]["message"] = json!({"key": "status.connected_fallback", "args": ["LDAC", "AAC"]}));
    assert!(!banner_shown(&mut h, cx, w));
    h.edit(cx, |s| s["stream"]["message"] = json!({"key": "status.connected_fallback_app", "args": ["LDAC", "Sony"]}));
    assert!(!banner_shown(&mut h, cx, w));
    // And none with the stream gone either
    h.edit(cx, |s| {
        s["stream"]["state"] = json!("idle");
        s["stream"]["info"] = Value::Null;
    });
    assert!(!banner_shown(&mut h, cx, w));
}

const ASK: &str = "Is Test Buds working well with LDAC?";

/// LDAC streams, and the core asks for a device report
fn open_asking(cx: &mut TestAppContext) -> (Harness, AnyWindowHandle) {
    let (mut h, w) = open(cx, json!({"key": "status.connected", "args": ["LDAC"]}));
    h.answer("report.works_answered", Answer::Ok(Value::Null));
    assert!(!shown(&mut h, cx, w, ASK));
    h.edit(cx, |s| {
        s["works_report"] = json!({"device": "Test Buds", "codecs": [{"codec": "LDAC", "minutes": 45}]});
    });
    assert!(shown(&mut h, cx, w, ASK));
    (h, w)
}

fn shown(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, label: &str) -> bool {
    h.on(cx, w, |window, _| window.try_find_by_label(label).is_some_and(|e| e.visible()))
}

#[gpui_kit::test]
fn the_device_report_question_goes_with_its_answer(cx: &mut TestAppContext) {
    let (mut h, w) = open_asking(cx);
    h.edit(cx, |s| s["works_report"] = Value::Null);
    assert!(!shown(&mut h, cx, w, ASK));
}

#[gpui_kit::test]
fn closing_the_question_answers_it(cx: &mut TestAppContext) {
    let (mut h, w) = open_asking(cx);
    h.on(cx, w, |window, cx| window.click("works-dismiss", cx));
    assert_eq!(h.calls("report.works_answered").len(), 1);
    assert!(h.calls("settings.set").is_empty());
}

#[gpui_kit::test]
fn dont_ask_again_turns_the_setting_off(cx: &mut TestAppContext) {
    let (mut h, w) = open_asking(cx);
    h.on(cx, w, |window, cx| window.click("works-never", cx));
    let saved = h.calls("settings.set");
    assert_eq!(saved.last().map(|p| &p["settings"]["ask_device_report"]), Some(&json!(false)));
}

/// Home with what every window has at its root: a banner keeps its id from
/// frame to frame, which a click on its button needs
struct Framed(Entity<Home>);

impl Render for Framed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone()).child(ui::frame_drawn())
    }
}

/// The adapter does not answer: a short error with Restart device, and the
/// advice to unplug it only once that restart did not help (issue #1162)
#[gpui_kit::test]
fn the_advice_to_unplug_the_adapter_follows_its_restart(cx: &mut TestAppContext) {
    let message = json!({"key": "error.btstack_no_answer", "args": []});
    let advice = ui_model::i18n::t("error.btstack_no_answer");
    let silent = |fix: Value| {
        json!([{
            "instance_id": "A", "vid": 0x8087, "pid": 0x0032, "display_name": "Test adapter", "device_name": "",
            "vendor": "Intel", "driver": "winusb", "driver_service": "", "realtek_chip": null,
            "firmware_present": null, "firmware_files": [],
            "health": {"issue": "not_responding", "message": message, "fix": fix}
        }])
    };
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["adapter"] = json!({"status": "error", "error": message, "adapters": silent(json!("restart"))});
    let mut h = Harness::start(cx, s);
    h.answer("audio.devices", Answer::Ok(json!([])));
    h.answer("adapter.repair", Answer::Ok(json!([])));
    let (w, _) = h.open_sized(cx, (1000., 900.), |window, cx| {
        let home = cx.new(|cx| Home::new(window, cx));
        cx.new(|_| Framed(home))
    });
    // The text the panel is built with
    let text = |h: &mut Harness, cx: &mut TestAppContext| {
        let message = serde_json::from_value(message.clone()).unwrap();
        h.on(cx, w, |_, cx| crate::ui::stream::error_message(&message, cx))
    };
    assert_eq!(text(&mut h, cx), "The Bluetooth adapter is not responding.");
    h.on(cx, w, |window, cx| window.click("home-error-fix", cx));
    assert_eq!(h.calls("adapter.repair"), [json!({"instance_id": "A", "action": "restart"})]);
    // The next start failed too
    h.edit(cx, |s| s["adapter"]["adapters"] = silent(Value::Null));
    assert_eq!(text(&mut h, cx), advice);
}
