//! No text reaches past its box or is cut off, however long it is: every
//! screen, its tabs and its dialogs in every language, and in one with each
//! text twice over, at the window's smallest and default width (issue #1162:
//! a banner ran out of its card and the window).
//!
//! Text has no element of its own to ask. The window is drawn with all text
//! underlined instead: each line of text then has a painted underline as
//! wide as it, with the clip it is drawn in.

use std::collections::BTreeSet;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyView, AnyWindowHandle, AppContext as _, Context, IntoElement, ParentElement as _, Render, Role, Styled as _,
    TestAppContext, Window, div,
};
use serde_json::{Value, json};

use crate::app::{self, RouteName};
use crate::offers::Offers;
use crate::shell::MainWindow;
use crate::testing::{Answer, Harness};
use crate::windows::SETUP_WIDTH;

/// The smallest and the default window; tall, so that a whole page shows
const WIDTHS: [f32; 2] = [780., 960.];
const HEIGHT: f32 = 9000.;

struct Underlined(AnyView);

impl Render for Underlined {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().underline().child(self.0.clone())
    }
}

/// A line of text or a box in the window, in logical pixels
#[derive(Clone, Copy)]
struct Span {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

/// What is wrong with the frame drawn last
fn overflows(window: &Window) -> Vec<String> {
    let scale = window.scale_factor();
    let span = |b: gpui_kit::Bounds<gpui_kit::ScaledPixels>| Span {
        left: b.left().0 / scale,
        right: b.right().0 / scale,
        top: b.top().0 / scale,
        bottom: b.bottom().0 / scale,
    };
    // Boxes: what has an edge or a fill, but no slider's or switch's parts
    let boxes: Vec<(u32, Span)> = window
        .painted_quads()
        .iter()
        .map(|q| (q.order, span(q.bounds)))
        .filter(|(_, b)| b.right - b.left >= 40. && b.bottom - b.top >= 18.)
        .collect();
    let elements = window.elements();
    // The smallest element a test can find around the text's start
    let around = |line: &Span| {
        let at = gpui_kit::point(gpui_kit::px(line.left + 1.), gpui_kit::px(line.top));
        let of = elements.iter().filter(|e| e.bounds().contains(&at));
        let area = |b: gpui_kit::Bounds<gpui_kit::Pixels>| f32::from(b.size.width) * f32::from(b.size.height);
        let name = |e: &gpui_kit::test::ElementSnapshot| {
            let id = e.path().last().map(ToString::to_string).unwrap_or_default();
            format!("{id} {:?}", e.label().unwrap_or_default())
        };
        let inside = of.min_by(|a, b| area(a.bounds()).total_cmp(&area(b.bounds()))).map(name).unwrap_or_default();
        // What is closest above it tells a text outside every element
        let above = elements.iter().filter(|e| e.visible() && e.bounds().bottom() <= at.y + gpui_kit::px(12.));
        let above = above
            .max_by(|a, b| f32::from(a.bounds().bottom()).total_cmp(&f32::from(b.bounds().bottom())))
            .map(name)
            .unwrap_or_default();
        format!(" in {inside}, below {above}")
    };
    // Menus, lists and dialogs lie over the page: a text in one is not on
    // the page's boxes under it. Each by when its own box was painted.
    let has = |a: &Span, x: f32, y: f32| a.left <= x + 1. && x < a.right && a.top <= y && y < a.bottom;
    let layers: Vec<(u32, Span)> = elements
        .iter()
        .filter(|e| {
            matches!(e.role(), Some(Role::Dialog | Role::AlertDialog | Role::Menu))
                || e.path().last().is_some_and(|id| matches!(id.to_string().as_str(), "popup-menu" | "notice"))
        })
        .filter_map(|e| {
            let near = |a: f32, b: gpui_kit::Pixels| (a - f32::from(b)).abs() < 3.;
            let l = e.bounds();
            let own = |b: &Span| {
                near(b.left, l.left()) && near(b.right, l.right()) && near(b.top, l.top()) && near(b.bottom, l.bottom())
            };
            boxes.iter().rev().find(|(_, b)| own(b)).copied()
        })
        .collect();
    let mut found = Vec::new();
    for u in window.painted_underlines() {
        let (line, clip) = (span(u.bounds), span(u.content_mask.bounds));
        let place = format!("x {:.0}..{:.0}, y {:.0}{}", line.left, line.right, line.top, around(&line));
        if line.right > clip.right + 1. || line.left < clip.left - 1. {
            found.push(format!("cut off at {:.0}..{:.0}: text at {place}", clip.left, clip.right));
        }
        // The text is on a box painted before it that it starts in
        let under = |(order, b): &&(u32, Span)| *order <= u.order && has(b, line.left, line.top);
        let layer = layers.iter().filter(under).map(|(order, _)| *order).max().unwrap_or(0);
        let past = |(order, b): &&(u32, Span)| *order >= layer && line.right > b.right + 1.;
        if let Some((_, b)) = boxes.iter().filter(under).find(past) {
            found.push(format!("past its box {:.0}..{:.0}: text at {place}", b.left, b.right));
        }
    }
    found
}

/// A made-up long text: a device's name or an error from outside
const LONG: &str = "A very long name of a pair of headphones that somebody typed in and never thought of again";

fn state() -> Value {
    let mut s: Value = serde_json::from_str(include_str!("../demo/streaming.json")).expect("the demo state");
    s["settings"]["setup_done"] = json!(true);
    s["settings"]["cables_dialog_shown"] = json!(true);
    s["settings"]["developer_mode"] = json!(true);
    s["settings"]["dev_features"] = serde_json::to_value(ipc::DevFeatures::ALL_ON).unwrap();
    // Everything an adapter's card can tell at once
    let one = s["adapter"]["adapters"][0].clone();
    let adapter = |n: usize, issue: &str, key: &str, fix: Value| {
        let mut a = one.clone();
        a["instance_id"] = json!(format!("USB\\VID_0000&PID_0000\\DEMO{n}"));
        a["windows_name"] = json!(LONG);
        a["address"] = json!("0A:00:00:00:00:01");
        a["restart_needed"] = json!(true);
        a["health"] = json!({"issue": issue, "message": {"key": key, "args": []}, "fix": fix});
        a
    };
    s["adapter"]["adapters"] = json!([
        one,
        adapter(1, "not_responding", "error.btstack_no_answer", json!("restart")),
        adapter(2, "not_responding", "error.btstack_no_answer", Value::Null),
    ]);
    s["adapter"]["hung"] = json!(true);
    s["adapter"]["error"] = json!({"key": "error.btstack_no_answer", "args": []});
    s["v1_running"] = json!(true);
    for d in s["devices"].as_array_mut().unwrap() {
        d["name"] = json!(LONG);
    }
    s
}

fn open(cx: &mut TestAppContext, route: RouteName, width: f32) -> (Harness, AnyWindowHandle) {
    open_with(cx, state(), route, width)
}

fn open_with(cx: &mut TestAppContext, state: Value, route: RouteName, width: f32) -> (Harness, AnyWindowHandle) {
    let mut h = Harness::start(cx, state);
    h.answer(
        "audio.devices",
        Answer::Ok(json!([{"id": "{a}", "name": LONG, "is_default": true, "is_virtual": false}])),
    );
    cx.update(|cx| app::navigate(route, cx));
    let (w, _) = h.open_sized(cx, (width, HEIGHT), |window, cx| {
        let main = cx.new(|cx| MainWindow::new(window, cx));
        cx.new(|_| Underlined(main.into()))
    });
    (h, w)
}

fn check(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, place: &str, all: &mut BTreeSet<String>) {
    let mut look = |frames: usize| {
        for _ in 0..frames {
            cx.executor().advance_clock(std::time::Duration::from_millis(16));
            h.on(cx, w, |window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            });
        }
        h.on(cx, w, |window, _| overflows(window))
    };
    // What a frame measured shows in the next ones (tabs that wrap)
    let mut found = look(3);
    // Something may still be moving to its place, frame by frame: the mark
    // of a chosen tab, the navigation folding
    for _ in 0..8 {
        if found.is_empty() {
            break;
        }
        found = look(8);
    }
    all.extend(found.into_iter().map(|o| format!("{place}: {o}")));
}

/// The tabs' names and places in the window, in the order they are drawn in
fn tabs(
    h: &mut Harness,
    cx: &mut TestAppContext,
    w: AnyWindowHandle,
) -> Vec<(String, gpui_kit::Point<gpui_kit::Pixels>)> {
    h.on(cx, w, |window, _| {
        let tabs = window.elements().into_iter().filter(|e| e.role() == Some(Role::Tab) && e.visible());
        // By place and name: the whole path has the views' numbers in it,
        // which are others in a window opened again
        let mut seen = std::collections::BTreeMap::new();
        tabs.map(|e| {
            let name = format!("{:?} {}", e.path().last(), e.label().unwrap_or_default());
            let n = seen.entry(name.clone()).and_modify(|n| *n += 1).or_insert(0);
            (format!("{name} {n}"), e.bounds().center())
        })
        .collect()
    })
}

/// Opens the tabs of `way`, one inside the other
fn follow(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, way: &[String]) {
    for path in way {
        if let Some((_, at)) = tabs(h, cx, w).into_iter().find(|(p, _)| p == path) {
            h.on(cx, w, |window, cx| crate::testing::click_at(window, at, cx));
        }
    }
}

fn close(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) {
    h.on(cx, w, |window, _| window.remove_window());
}

fn report(all: BTreeSet<String>) {
    assert!(all.is_empty(), "{} texts do not fit:\n{}", all.len(), all.into_iter().collect::<Vec<_>>().join("\n"));
}

/// Every screen and each of its tabs (and their tabs), the setup's steps
/// and the flyout
fn walk(cx: &mut TestAppContext, language: &str, times: usize) {
    ui_model::i18n::for_tests::show(language, times);
    let mut all = BTreeSet::new();
    for width in WIDTHS {
        for route in RouteName::ALL {
            let (mut h, w) = open(cx, route, width);
            let name = format!("{language} x{times} {width} {}", route.as_str());
            check(&mut h, cx, w, &name, &mut all);
            let mut seen = BTreeSet::new();
            while let Some((path, at)) = tabs(&mut h, cx, w).into_iter().find(|(path, _)| !seen.contains(path)) {
                h.on(cx, w, |window, cx| crate::testing::click_at(window, at, cx));
                check(&mut h, cx, w, &format!("{name} tab {}", seen.len()), &mut all);
                seen.insert(path);
            }
            close(&mut h, cx, w);
        }
    }
    setup(cx, language, times, &mut all);
    flyout(cx, language, times, &mut all);
    report(all);
}

/// What the setup shows on each system. The texts are those of the system the
/// tests run on.
const SETUP_OFFERS: [(&str, Offers); 3] = [
    ("windows", Offers::WINDOWS),
    (
        "linux",
        Offers { desktop_tray: true, desktop_keys: true, system_adapters: true, menu_bar: false, ..OTHER_SYSTEM },
    ),
    (
        "macos",
        Offers { desktop_tray: false, desktop_keys: false, system_adapters: false, menu_bar: true, ..OTHER_SYSTEM },
    ),
];
const OTHER_SYSTEM: Offers = Offers { autostart: true, notifications: true, ..Offers::PORTABLE };

/// The setup's steps, in its own window's width. While version 1 runs it
/// tells so and goes no further than the driver.
fn setup(cx: &mut TestAppContext, language: &str, times: usize, all: &mut BTreeSet<String>) {
    for (system, offers) in SETUP_OFFERS {
        for v1 in [true, false] {
            let mut s = state();
            s["v1_running"] = json!(v1);
            s["tray"] = json!(true);
            let (mut h, w) = open_with(cx, s, RouteName::Home, SETUP_WIDTH);
            cx.update(|cx| {
                crate::host::set_offers(offers, cx);
                app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx));
            });
            for step in 1..=4 {
                let place = format!("{language} x{times} {SETUP_WIDTH} setup on {system} step {step} v1={v1}");
                check(&mut h, cx, w, &place, all);
                all.extend(h.on(cx, w, |window, _| squeezed_header(window)).map(|o| format!("{place}: {o}")));
                if step < 4 {
                    h.on(cx, w, |window, cx| window.click("setup-next", cx));
                }
            }
            if !v1 {
                let last = h.on(cx, w, |window, _| window.find_all("setup-finish").len());
                assert_eq!(last, 1, "the setup's last step");
            }
            close(&mut h, cx, w);
        }
        // Without an adapter
        let mut s = state();
        s["adapter"] = json!({"status": "ready", "adapters": []});
        let (mut h, w) = open_with(cx, s, RouteName::Home, SETUP_WIDTH);
        cx.update(|cx| {
            crate::host::set_offers(offers, cx);
            app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx));
        });
        check(&mut h, cx, w, &format!("{language} x{times} {SETUP_WIDTH} setup on {system}, no adapter"), all);
        close(&mut h, cx, w);
    }
}

/// The setup's title and the text below it wrap at the end of their row, not
/// in a column as narrow as the title
fn squeezed_header(window: &Window) -> Option<String> {
    /// The icon beside them, with its gap
    const ICON: f32 = 48.;
    let scale = window.scale_factor();
    let lines = window.painted_underlines();
    let lines: Vec<(f32, f32, f32)> = lines
        .iter()
        .map(|u| (u.bounds.top().0 / scale, u.bounds.left().0 / scale, u.bounds.right().0 / scale))
        .collect();
    let left = lines.iter().min_by(|a, b| a.0.total_cmp(&b.0)).expect("the setup's title").1;
    let header: Vec<_> = lines.iter().filter(|l| (l.1 - left).abs() < 1.).collect();
    // The page has the same margin on both sides
    let room = SETUP_WIDTH - (left - ICON) - left;
    let widest = header.iter().map(|l| l.2 - left).fold(0., f32::max);
    // Title and text on a line each, or a line that no word more fits on
    (header.len() > 2 && widest < room * 0.6)
        .then(|| format!("the header has {} lines, at most {widest:.0} of {room:.0} wide", header.len()))
}

/// The flyout while it streams and after an error
fn flyout(cx: &mut TestAppContext, language: &str, times: usize, all: &mut BTreeSet<String>) {
    for failed in [false, true] {
        let mut s = state();
        if failed {
            s["stream"]["state"] = json!("error");
            s["stream"]["message"] = json!({"key": "error.btstack_no_answer", "args": []});
        }
        let mut h = Harness::start(cx, s);
        h.answer("audio.devices", Answer::Ok(json!([])));
        let (w, _) = h.open_sized(cx, (360., 1200.), |window, cx| {
            let flyout = crate::screens::flyout::open(window, cx);
            cx.new(|_| Underlined(flyout))
        });
        check(&mut h, cx, w, &format!("{language} x{times} 360 flyout failed={failed}"), all);
        close(&mut h, cx, w);
    }
}

/// A newer release where the app does not install it, in Settings and in its
/// dialog, with a file for the system and without
#[gpui_kit::test]
fn an_update_to_get_by_hand(cx: &mut TestAppContext) {
    let mut all = BTreeSet::new();
    for (language, times) in ui_model::i18n::LANGUAGES.iter().map(|l| (l.0, 1)).chain([("de", 2)]) {
        ui_model::i18n::for_tests::show(language, times);
        for has_build in [true, false] {
            let update: ipc::UpdateInfo = serde_json::from_value(json!({
                "version": "10.10.10-beta.10.alpha.10", "url": "https://example.com", "prerelease": true,
                "manifest_url": "", "has_build": has_build
            }))
            .unwrap();
            for width in WIDTHS {
                let place = format!("{language} x{times} {width} has_build={has_build}");
                let mut s = state();
                s["update"]["available"] = serde_json::to_value(&update).unwrap();
                let (mut h, w) = open_with(cx, s, RouteName::Settings, width);
                cx.update(|cx| crate::host::set_offers(OTHER_SYSTEM, cx));
                cx.update(app::update_settings);
                h.settle(cx);
                assert!(h.on(cx, w, |window, _| window.try_find("open-download").is_some()), "{place}");
                check(&mut h, cx, w, &format!("{place} settings"), &mut all);
                close(&mut h, cx, w);

                let (mut h, w) = open(cx, RouteName::About, width);
                cx.update(|cx| crate::host::set_offers(OTHER_SYSTEM, cx));
                let u = update.clone();
                h.on(cx, w, |window, cx| crate::screens::status::open_update_dialog(u, "3.2.0".into(), window, cx));
                assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "{place}");
                check(&mut h, cx, w, &format!("{place} dialog"), &mut all);
                close(&mut h, cx, w);
            }
        }
    }
    report(all);
}

/// Linux: how BlueCaster reaches the adapters, chosen or set by the command
/// line, and the headset microphone that needs one of the ways
#[gpui_kit::test]
fn the_adapters_where_there_are_two_ways(cx: &mut TestAppContext) {
    let offers = SETUP_OFFERS[1].1;
    let mut all = BTreeSet::new();
    for (language, times) in ui_model::i18n::LANGUAGES.iter().map(|l| (l.0, 1)).chain([("de", 2)]) {
        ui_model::i18n::for_tests::show(language, times);
        for width in WIDTHS {
            for (route, forced, shown) in [
                (RouteName::Adapter, Value::Null, "adapter-way"),
                (RouteName::Adapter, json!("system"), "adapter-way"),
                (RouteName::Devices, Value::Null, "mic-adapter-note"),
            ] {
                let place = format!("{language} x{times} {width} {} forced={forced}", route.as_str());
                let mut s = state();
                let a = &mut s["adapter"]["adapters"][0];
                a["way"] = json!("system");
                a["way_auto"] = json!("system");
                a["direct_possible"] = json!(true);
                for p in s["profiles"].as_array_mut().unwrap() {
                    p["headset_mic"] = json!("auto");
                }
                s["adapter"]["way_forced"] = forced;
                let (mut h, w) = open_with(cx, s, route, width);
                cx.update(|cx| {
                    crate::host::set_offers(offers, cx);
                    cx.refresh_windows();
                });
                h.settle(cx);
                assert!(h.on(cx, w, |window, _| window.try_find(shown).is_some()), "{place}");
                check(&mut h, cx, w, &place, &mut all);
                close(&mut h, cx, w);
            }
        }
    }
    report(all);
}

/// Data of the service set aside: told on every page until it is dismissed
#[gpui_kit::test]
fn data_set_aside(cx: &mut TestAppContext) {
    let mut all = BTreeSet::new();
    let folders =
        json!([r"C:\ProgramData\BlueCaster.untrusted-1", r"C:\ProgramData\BlueCaster.untrusted-18446744073709551615"]);
    for (language, times) in ui_model::i18n::LANGUAGES.iter().map(|l| (l.0, 1)).chain([("de", 2)]) {
        ui_model::i18n::for_tests::show(language, times);
        for width in WIDTHS {
            let mut s = state();
            s["data_set_aside"] = folders.clone();
            let (mut h, w) = open_with(cx, s, RouteName::Settings, width);
            check(&mut h, cx, w, &format!("{language} x{times} {width}"), &mut all);
            h.on(cx, w, |window, cx| window.click("set-aside-dismiss", cx));
            assert_eq!(h.calls("app.set_aside_seen").len(), 1);
            h.event(cx, json!({"kind": "data_set_aside", "value": []}));
            assert!(h.on(cx, w, |window, _| window.try_find("set-aside-dismiss").is_none()));
            close(&mut h, cx, w);
        }
    }
    report(all);
}

/// Buttons not pressed: the first writes a file to the user's folder
const NOT_PRESSED: [&str; 1] = ["measure-save"];

/// A button or list on the page that is not among `pressed`, and its place
fn next_button(
    h: &mut Harness,
    cx: &mut TestAppContext,
    w: AnyWindowHandle,
    pressed: &BTreeSet<String>,
) -> Option<(String, gpui_kit::Point<gpui_kit::Pixels>)> {
    h.on(cx, w, |window, _| {
        let buttons = window
            .elements()
            .into_iter()
            .filter(|e| matches!(e.role(), Some(Role::Button | Role::ComboBox)) && e.visible());
        buttons
            .filter_map(|e| Some((e.path().last()?.to_string(), e.bounds().center())))
            .find(|(id, _)| !NOT_PRESSED.contains(&id.as_str()) && !pressed.contains(id))
    })
}

/// What each button of `routes` opens: a dialog, a menu, a list or a part
/// of the page. A button that shows on several screens is pressed once.
/// `part` of `of`: the tabs of a screen with much on it, shared out.
fn press_all(cx: &mut TestAppContext, language: &str, times: usize, routes: &[RouteName], (part, of): (usize, usize)) {
    ui_model::i18n::for_tests::show(language, times);
    let mut all = BTreeSet::new();
    let (mut pressed, mut dialogs) = (BTreeSet::new(), 0);
    for &route in routes {
        // The ways to each tab, found while going along
        let (mut ways, mut known) = (vec![Vec::<String>::new()], BTreeSet::new());
        while let Some(way) = ways.pop() {
            let (mut h, mut w) = open(cx, route, WIDTHS[0]);
            follow(&mut h, cx, w, &way);
            for (n, (path, _)) in tabs(&mut h, cx, w).into_iter().enumerate() {
                // A screen in parts: each takes some of its own tabs
                if known.insert(path.clone()) && (!way.is_empty() || n % of == part) {
                    ways.push(way.iter().cloned().chain([path]).collect());
                }
            }
            while let Some((id, at)) = next_button(&mut h, cx, w, &pressed) {
                h.on(cx, w, |window, cx| crate::testing::click_at(window, at, cx));
                let name = format!("{language} x{times} {} {} after {id}", WIDTHS[0], route.as_str());
                check(&mut h, cx, w, &name, &mut all);
                dialogs += usize::from(h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
                pressed.insert(id);
                // Each button from the page as it opens
                close(&mut h, cx, w);
                (h, w) = open(cx, route, WIDTHS[0]);
                follow(&mut h, cx, w, &way);
            }
            close(&mut h, cx, w);
        }
    }
    println!("{} buttons pressed, {dialogs} dialogs", pressed.len());
    assert!(pressed.len() > 3, "the buttons were found: {pressed:?}");
    report(all);
}

/// Words for things that only Windows has
const WINDOWS_WORDS: [&str; 5] = ["Windows", "WinUSB", "Device Manager", "Explorer", "Zadig"];

/// Texts that name such a thing, made on every system but shown on Windows
/// only
const MADE_NOT_SHOWN: [&str; 4] = [
    "capture.volume_indicator",
    "ui.adapter.assign_winusb",
    "ui.adapter.driver_winusb",
    "ui.settings.flyout_from_win11",
];

/// No screen asks for a text about Windows on another system: each screen,
/// its tabs and what its buttons open, with what `offers` has
fn names_no_windows(cx: &mut TestAppContext, offers: Offers) {
    use ui_model::i18n::for_tests::{asked, elsewhere, show};
    show("en", 1);
    let start = |cx: &mut TestAppContext, route: RouteName, way: &[String]| {
        let mut s = state();
        // What the core tells on Windows only
        s["adapter"]["hung"] = json!(false);
        s["v1_running"] = json!(false);
        for a in s["adapter"]["adapters"].as_array_mut().unwrap() {
            a["restart_needed"] = json!(false);
        }
        // The settings file is a copy of one from Windows
        s["settings"]["volume_mixer"] = json!(true);
        s["settings"]["mute_output"] = json!(true);
        s["settings"]["hotkeys"] = json!({"mute_output": "ctrl+alt+m"});
        // An application as the source, which Linux has too
        s["profiles"][0]["capture_mode"] = json!("app");
        // A newer release without a file for the system
        s["update"]["available"] = json!({
            "version": "9.0.0", "url": "https://example.com", "prerelease": false, "manifest_url": "",
            "has_build": false
        });
        let (mut h, w) = open_with(cx, s, RouteName::Home, WIDTHS[0]);
        cx.update(|cx| {
            crate::host::set_offers(offers, cx);
            app::navigate(route, cx);
        });
        // Not the screen as Windows has it, drawn until now
        asked();
        follow(&mut h, cx, w, way);
        (h, w)
    };
    let (mut found, mut seen) = (BTreeSet::new(), BTreeSet::new());
    let mut look = |h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, place: String| {
        h.settle(cx);
        h.on(cx, w, |window, cx| window.render_frame(cx));
        let about_windows = |key: &String| {
            !MADE_NOT_SHOWN.contains(&key.as_str()) && WINDOWS_WORDS.iter().any(|word| elsewhere(key).contains(word))
        };
        let asked = asked();
        found.extend(asked.iter().filter(|key| about_windows(key)).map(|key| format!("{place}: {key}")));
        seen.extend(asked);
    };
    let mut pressed = BTreeSet::new();
    for route in RouteName::ALL {
        let (mut ways, mut known) = (vec![Vec::<String>::new()], BTreeSet::new());
        while let Some(way) = ways.pop() {
            let (mut h, mut w) = start(cx, route, &way);
            look(&mut h, cx, w, format!("{} {way:?}", route.as_str()));
            for (path, _) in tabs(&mut h, cx, w) {
                if known.insert(path.clone()) {
                    ways.push(way.iter().cloned().chain([path]).collect());
                }
            }
            while let Some((id, at)) = next_button(&mut h, cx, w, &pressed) {
                h.on(cx, w, |window, cx| crate::testing::click_at(window, at, cx));
                look(&mut h, cx, w, format!("{} after {id}", route.as_str()));
                pressed.insert(id);
                close(&mut h, cx, w);
                (h, w) = start(cx, route, &way);
            }
            close(&mut h, cx, w);
        }
    }
    assert!(pressed.len() > 30, "the buttons were found: {pressed:?}");
    assert!(seen.contains("ui.default_switch_app"), "an application is the source");
    assert!(seen.contains("ui.update.from_source"), "a newer release");
    for key in ["ui.nav.mixer", "ui.mixer.apps", "capture.mute_output"] {
        assert!(!seen.contains(key), "the volume mixer: {key}");
    }
    assert!(found.is_empty(), "texts about Windows:\n{}", found.into_iter().collect::<Vec<_>>().join("\n"));
}

#[gpui_kit::test]
fn linux_is_told_nothing_about_windows(cx: &mut TestAppContext) {
    names_no_windows(cx, SETUP_OFFERS[1].1);
}

#[gpui_kit::test]
fn macos_is_told_nothing_about_windows(cx: &mut TestAppContext) {
    names_no_windows(cx, Offers { shortcut_keys: true, ..SETUP_OFFERS[2].1 });
}

macro_rules! languages {
    ($($name:ident: $code:literal x $times:literal),* $(,)?) => {
        $(#[gpui_kit::test]
        fn $name(cx: &mut TestAppContext) {
            walk(cx, $code, $times);
        })*

        #[test]
        fn every_language_is_walked() {
            let walked: BTreeSet<&str> = [$($code),*].into();
            let all: BTreeSet<&str> = ui_model::i18n::LANGUAGES.iter().map(|l| l.0).collect();
            assert_eq!(walked, all);
        }
    };
}

languages! {
    english: "en" x 1,
    japanese: "ja" x 1,
    german: "de" x 1,
    french: "fr" x 1,
    spanish: "es" x 1,
    korean: "ko" x 1,
    chinese_simplified: "zh-CN" x 1,
    chinese_traditional: "zh-TW" x 1,
    ukrainian: "uk" x 1,
    russian: "ru" x 1,
    turkish: "tr" x 1,
    portuguese: "pt-BR" x 1,
    every_text_twice_over: "de" x 2,
}

macro_rules! presses {
    ($($name:ident: [$($route:ident),*] $part:literal of $of:literal),* $(,)?) => {
        $(mod $name {
            use super::*;

            #[gpui_kit::test]
            fn russian(cx: &mut TestAppContext) {
                press_all(cx, "ru", 1, &[$(RouteName::$route),*], ($part, $of));
            }

            #[gpui_kit::test]
            fn every_text_twice_over(cx: &mut TestAppContext) {
                press_all(cx, "de", 2, &[$(RouteName::$route),*], ($part, $of));
            }
        })*
    };
}

// In parts, which run at the same time
presses! {
    home_buttons: [Home, Codecs, Mixer] 0 of 1,
    device_buttons: [Devices] 0 of 1,
    diagnostics_buttons: [Diagnostics] 0 of 1,
    developer_buttons: [Developer] 0 of 1,
    tool_buttons_1: [Tools] 0 of 3,
    tool_buttons_2: [Tools] 1 of 3,
    tool_buttons_3: [Tools] 2 of 3,
    adapter_buttons: [Adapter] 0 of 1,
    settings_buttons: [Settings, About] 0 of 1,
}
