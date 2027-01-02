//! The Auracast tab's source and volume: a device as the source goes out
//! with its id and name, on start and while live; the follow switch sends
//! auracast.set_follow_volume and shows what the core keeps (the old UI's
//! Developer.test.tsx is the spec).

use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::testing::{Answer, Harness, snapshot};

const SPEAKERS: &str = "{0.0.0.00000000}.{speakers}";
const MIC: &str = "{0.0.1.00000000}.{mic}";

fn audio_device(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "is_default": false, "is_virtual": false})
}

fn open(cx: &mut TestAppContext, follow: bool) -> (Harness, AnyWindowHandle, Entity<Auracast>) {
    let mut s = snapshot();
    s["settings"]["developer_mode"] = json!(true);
    let mut h = Harness::start(cx, s);
    h.answer("audio.devices", Answer::Ok(json!([audio_device(SPEAKERS, "Speakers (Realtek(R) Audio)")])));
    h.answer("audio.input_devices", Answer::Ok(json!([audio_device(MIC, "Microphone (Realtek(R) Audio)")])));
    h.answer("auracast.follow_volume", Answer::Ok(json!(follow)));
    h.answer("auracast.set_follow_volume", Answer::Ok(json!(false)));
    h.answer("auracast.set_source", Answer::Ok(json!(true)));
    h.answer("auracast.set_quality", Answer::Ok(json!(true)));
    h.answer("stream.start_broadcast", Answer::Ok(Value::Null));
    let (w, view) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Auracast::new(window, cx)));
    (h, w, view)
}

fn choose(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, view: &Entity<Auracast>, source: Source) {
    h.on(cx, w, |_, cx| view.update(cx, |a, cx| a.change_source(source, cx)));
}

fn choices(view: &Entity<Auracast>, cx: &TestAppContext) -> Choices {
    cx.read(|cx| view.read(cx).session.read(cx).choices.clone())
}

#[gpui_kit::test]
fn starts_a_device_broadcast_with_its_id_name_and_follow(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    // Windows' output and recording devices, each under its heading
    let (outputs, inputs) = cx.read(|cx| (view.read(cx).outputs.len(), view.read(cx).inputs.len()));
    assert_eq!((outputs, inputs), (1, 1));
    choose(&mut h, cx, w, &view, Source::Output(SPEAKERS.into()));
    // Not live: nothing goes out yet
    assert!(h.calls("auracast.set_source").is_empty());
    h.on(cx, w, |window, cx| window.click("auracast-follow", cx));
    assert_eq!(h.calls("auracast.set_follow_volume"), [json!({"follow": true})]);
    assert!(choices(&view, cx).follow);
    h.on(cx, w, |window, cx| window.click("auracast-start", cx));
    let start = h.calls("stream.start_broadcast");
    assert_eq!(start.len(), 1);
    assert_eq!(start[0]["source"], "output");
    // Held under the Auracast safety ceiling (default 20 %), so the broadcast
    // starts at the cap (20 % of 127 = 25), not the slider's full level
    assert_eq!(start[0]["volume"], 25);
    assert_eq!(start[0]["source_id"], SPEAKERS);
    assert_eq!(start[0]["source_name"], "Speakers (Realtek(R) Audio)");
    assert_eq!(start[0]["follow_volume"], true);
}

#[gpui_kit::test]
fn a_device_chosen_while_live_goes_out_with_its_id_and_name(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    h.edit(cx, |s| {
        s["stream"] = json!({"state": "streaming", "message": {"key": "status.broadcasting", "args": []}});
    });
    choose(&mut h, cx, w, &view, Source::Input(MIC.into()));
    assert_eq!(
        h.calls("auracast.set_source"),
        [json!({"source": "input", "source_id": MIC, "source_name": "Microphone (Realtek(R) Audio)"})]
    );
    // The stream names nothing yet: the choice stays after the settle time
    cx.executor().advance_clock(Duration::from_millis(SOURCE_SETTLE_MS + 100));
    h.settle(cx);
    assert_eq!(choices(&view, cx).source, Source::Input(MIC.into()));
    // A recording device: nothing to follow, the switch is off
    h.on(cx, w, |window, cx| window.click("auracast-follow", cx));
    assert!(h.calls("auracast.set_follow_volume").is_empty());
}

/// auracast.last_start's answer with this output as its source
fn last_start(id: &str) -> Answer {
    Answer::Ok(json!({"method": "stream.start_broadcast", "params": {
        "name": "Room", "quality": "hq", "source": "output", "source_id": id, "source_name": "Speakers"}}))
}

/// A driver update while the form is open: the device has a new ID, and the
/// core's last broadcast has followed it
fn driver_update(h: &mut Harness, cx: &mut TestAppContext, id: &str) {
    h.answer("audio.devices", Answer::Ok(json!([audio_device(id, "Speakers (2)")])));
    h.answer("auracast.last_start", last_start(id));
    h.edit(cx, |s| s["audio_endpoints"] = json!(s["audio_endpoints"].as_u64().unwrap_or(0) + 1));
    h.settle(cx);
}

/// The volume before a mute can be above a limit set since: unmuting stays
/// under it, and so does the next start. A raised limit turns nothing up.
#[gpui_kit::test]
fn the_volume_stays_under_the_limit(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    let limit = |h: &mut Harness, cx: &mut TestAppContext, pct: Value| {
        h.edit(cx, |s| s["settings"]["dev_debug"] = json!({"auracast_volume_limit": pct}));
        h.settle(cx);
    };
    let level = |cx: &TestAppContext| cx.read(|cx| view.read(cx).volume.read(cx).preset());
    limit(&mut h, cx, Value::Null);
    h.on(cx, w, |_, cx| view.read(cx).volume.clone().update(cx, |v, cx| v.set_preset(127, cx)));
    h.on(cx, w, |window, cx| window.click("volume-mute", cx));
    assert_eq!(level(cx), Some(0));
    limit(&mut h, cx, json!(20));
    h.on(cx, w, |window, cx| window.click("volume-mute", cx));
    assert_eq!(level(cx), Some(25));
    limit(&mut h, cx, Value::Null);
    assert_eq!(level(cx), Some(25));
}

/// The classic speakers have a limit of their own, by the same slider: none
/// until one is set, whatever the broadcast's is
#[gpui_kit::test]
fn the_classic_speakers_have_their_own_limit(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    let classic = |h: &mut Harness, cx: &mut TestAppContext, on: bool| {
        h.on(cx, w, |_, cx| {
            view.update(cx, |a, cx| {
                a.classic_on = on;
                cx.notify();
            })
        });
        h.settle(cx);
    };
    let end = |cx: &TestAppContext| cx.read(|cx| view.read(cx).volume.read(cx).slider_end(cx));
    let shown = |h: &mut Harness, cx: &mut TestAppContext, id: &'static str| {
        h.on(cx, w, move |window, _| window.try_find(id).is_some())
    };
    assert_eq!(end(cx), 20);
    assert!(!shown(&mut h, cx, "classic-volume-limit"));
    classic(&mut h, cx, true);
    assert!(shown(&mut h, cx, "classic-volume-limit"));
    assert_eq!(end(cx), 100);
    h.edit(cx, |s| s["settings"]["volume_limit"] = json!(40));
    h.settle(cx);
    assert_eq!(end(cx), 40);
}

#[gpui_kit::test]
fn an_open_form_follows_its_source_over_a_driver_update(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    choose(&mut h, cx, w, &view, Source::Output(SPEAKERS.into()));
    // Never broadcast: the core knows nothing of this choice
    driver_update(&mut h, cx, "{other}");
    assert_eq!(choices(&view, cx).source, Source::Output(SPEAKERS.into()));
    h.on(cx, w, |window, cx| window.click("auracast-start", cx));
    h.settle(cx);
    driver_update(&mut h, cx, "{second}");
    assert_eq!(choices(&view, cx).source, Source::Output("{second}".into()));
    driver_update(&mut h, cx, "{third}");
    assert_eq!(choices(&view, cx).source, Source::Output("{third}".into()));
    // The next start names the device by the ID it has now
    h.on(cx, w, |window, cx| window.click("auracast-start", cx));
    let start = h.calls("stream.start_broadcast");
    let last = start.last().unwrap();
    assert_eq!((&last["source_id"], &last["source_name"]), (&json!("{third}"), &json!("Speakers (2)")));
}

#[gpui_kit::test]
fn a_form_restored_from_the_last_broadcast_follows_its_source(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["developer_mode"] = json!(true);
    let mut h = Harness::start(cx, s);
    h.answer("audio.devices", Answer::Ok(json!([audio_device(SPEAKERS, "Speakers")])));
    h.answer("audio.input_devices", Answer::Ok(json!([])));
    h.answer("auracast.last_start", last_start(SPEAKERS));
    let (w, view) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Auracast::new(window, cx)));
    h.settle(cx);
    assert_eq!(choices(&view, cx).source, Source::Output(SPEAKERS.into()));
    driver_update(&mut h, cx, "{new}");
    assert_eq!(choices(&view, cx).source, Source::Output("{new}".into()));
    // Another choice stays
    choose(&mut h, cx, w, &view, Source::Tone);
    driver_update(&mut h, cx, "{newer}");
    assert_eq!(choices(&view, cx).source, Source::Tone);
}

#[gpui_kit::test]
fn a_quality_or_latency_chosen_while_live_goes_out_in_place(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    // Not live: kept for the start
    h.on(cx, w, |_, cx| view.update(cx, |a, cx| a.change_quality(Box::new(|c| c.quality = Quality::Sq), cx)));
    assert!(h.calls("auracast.set_quality").is_empty());
    h.edit(cx, |s| {
        s["stream"] = json!({"state": "streaming", "message": {"key": "status.broadcasting", "args": []}});
    });
    h.on(cx, w, |_, cx| view.update(cx, |a, cx| a.change_quality(Box::new(|c| c.latency = Latency::Lowest), cx)));
    assert_eq!(h.calls("auracast.set_quality"), [json!({"quality": "sq", "rear_quality": null, "latency": "lowest"})]);
    assert_eq!(choices(&view, cx).latency, Latency::Lowest);
    // Not taken: the choice goes back
    h.answer("auracast.set_quality", Answer::Ok(json!(false)));
    h.on(cx, w, |_, cx| view.update(cx, |a, cx| a.change_quality(Box::new(|c| c.quality = Quality::Hq), cx)));
    h.settle(cx);
    assert_eq!(choices(&view, cx).quality, Quality::Sq);
}

#[gpui_kit::test]
fn a_matrix_rate_chosen_while_live_goes_out_with_both_pairs(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    h.on(cx, w, |_, cx| {
        view.update(cx, |a, cx| {
            a.set(cx, |c| {
                c.set_channels(Channels::Matrix);
                (c.front_quality, c.rear_quality) = (Quality::Hq, Quality::Hq);
            })
        })
    });
    h.edit(cx, |s| {
        s["stream"] = json!({"state": "streaming", "message": {"key": "status.broadcasting", "args": []}});
    });
    h.on(cx, w, |_, cx| view.update(cx, |a, cx| a.change_quality(Box::new(|c| c.rear_quality = Quality::Sq), cx)));
    assert_eq!(h.calls("auracast.set_quality"), [json!({"quality": "hq", "rear_quality": "sq", "latency": null})]);
}

#[gpui_kit::test]
fn the_follow_switch_shows_what_the_core_keeps(cx: &mut TestAppContext) {
    let (h, _, view) = open(cx, true);
    assert!(choices(&view, cx).follow);
    // Read, not sent back
    assert!(h.calls("auracast.set_follow_volume").is_empty());
}

/// The form's lines share their first two columns: the quality's list and
/// the source's start at the same place and are as wide as a column
#[gpui_kit::test]
fn the_forms_first_columns_line_up(cx: &mut TestAppContext) {
    let (mut h, w, _view) = open(cx, false);
    h.settle(cx);
    let (quality, latency, source) = h.on(cx, w, |window, _| {
        (
            window.find("auracast-quality").bounds(),
            window.find("auracast-latency").bounds(),
            window.find("auracast-source").bounds(),
        )
    });
    assert_eq!(quality.left(), source.left(), "{quality:?} {source:?}");
    // As wide as a column, to the rounding of a pixel
    for b in [quality, latency, source] {
        assert!((b.size.width - crate::ui::CELL_COLUMN).abs() <= gpui_kit::px(1.), "{b:?}");
    }
    assert!(latency.left() > quality.right());
}

/// A connection that breaks for a moment has no state in between, which is
/// not the end of the broadcast: it stays the one started here, so the form
/// stays locked while it comes up again, and its error shows
#[gpui_kit::test]
fn a_broadcast_stays_ours_over_a_new_connection(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, false);
    h.on(cx, w, |window, cx| window.click("auracast-start", cx));
    let session = cx.read(|cx| view.read(cx).session.clone());
    let live = json!({"state": "streaming", "message": {"key": "status.broadcasting", "args": []}});
    h.edit(cx, |s| s["stream"] = live.clone());
    assert!(session.read_with(cx, |s, _| s.s.mine && s.s.on_air));
    let mut state = snapshot();
    state["settings"]["developer_mode"] = json!(true);
    state["stream"] = live;
    h.reconnect(cx);
    h.push(cx, state.clone());
    assert!(session.read_with(cx, |s, _| s.s.mine && s.s.on_air));
    state["stream"] = json!({"state": "reconnecting", "message": {"key": "status.reconnecting", "args": []}});
    h.push(cx, state.clone());
    cx.read(|cx| {
        let a = view.read(cx);
        assert!(session.read(cx).s.locked(&a.stream(cx)));
    });
    state["stream"] = json!({"state": "error", "message": {"key": "status.error", "args": []}});
    h.push(cx, state);
    assert!(session.read_with(cx, |s, _| s.s.failed.is_some()));
}
