//! Home as the user sees it: the maker's app hint no longer banners over
//! the cards while the stream that fell back plays; the codec badge's
//! warning icon carries the full text as its tooltip instead.

use gpui_kit::test::TestQueryExt as _;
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
