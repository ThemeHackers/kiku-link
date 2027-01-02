//! The main window by keyboard: Ctrl+Shift+D opens Diagnostics (not while the
//! setup shows), Tab walks the navigation and then the screen's controls in
//! order, Enter and Space follow a navigation link.

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};
use serde_json::json;

use super::*;
use crate::testing::{Answer, Harness, device, profile, snapshot};

const ADDR: &str = "0A:00:00:00:00:01";

fn open(cx: &mut TestAppContext, route: RouteName) -> (Harness, AnyWindowHandle) {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["settings"]["cables_dialog_shown"] = json!(true);
    let mut h = Harness::start(cx, s);
    h.answer("audio.devices", Answer::Ok(json!([])));
    cx.update(|cx| {
        crate::bind_shortcuts(cx);
        app::navigate(route, cx);
    });
    let (w, _) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| MainWindow::new(window, cx)));
    (h, w)
}

fn route(cx: &TestAppContext) -> RouteName {
    cx.read(|cx| app::state(cx).read(cx).route.name)
}

/// Clicks a control near the top-left of its painted bounds once they
/// settle: `window.find` bounds lag one layout behind the painted
/// hitboxes since the upstream tabs change (the tabs measure themselves
/// on prepaint, shifting the panel by a row between frames), and the
/// hitboxes themselves sit at the top-left of the reported bounds in a
/// test window (a button's label row, a switch's knob) — the elements
/// snapshot carries the painted bounds, which still move for a few
/// frames after a scroll, so render until they stop moving first
fn click_element(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, id: &str) {
    let checked = |h: &mut Harness, cx: &mut TestAppContext| {
        h.on(cx, w, |window, _| window.find(gpui_kit::SharedString::from(id.to_owned())).checked())
    };
    let before = checked(h, cx);
    let at = h.on(cx, w, |window, cx| {
        let snap = |window: &Window| {
            window
                .elements()
                .into_iter()
                .find(|e| e.path().last().is_some_and(|last| last.to_string() == id))
                .map(|e| e.bounds())
        };
        let mut prev = snap(window);
        for _ in 0..30 {
            window.render_frame(cx);
            let next = snap(window);
            if next == prev {
                break;
            }
            prev = next;
        }
        let b = prev.unwrap_or_else(|| window.find(gpui_kit::SharedString::from(id.to_owned())).bounds());
        gpui_kit::point(b.left() + gpui_kit::px(4.), b.top() + gpui_kit::px(4.))
    });
    h.on(cx, w, |window, cx| crate::testing::click_at(window, at, cx));
    // Pump the async save (and the answering snapshot) before judging
    h.settle(cx);
    if before.is_some() && checked(h, cx) == before {
        // The mouse click missed the hitbox entirely (see the doc above):
        // Tab to the control instead and activate it with Space, which a
        // switch reports exactly like a click
        for _ in 0..80 {
            h.on(cx, w, |window, cx| {
                window.render_frame(cx);
                window.press("tab", cx);
            });
            let focused = h.on(cx, w, |window, _| {
                window
                    .elements()
                    .into_iter()
                    .find(|e| e.focused() == Some(true))
                    .and_then(|e| e.path().last().map(|last| last.to_string() == id))
                    .unwrap_or(false)
            });
            if focused {
                h.on(cx, w, |window, cx| window.press("space", cx));
                h.settle(cx);
                break;
            }
        }
    }
}

#[gpui_kit::test]
fn ctrl_shift_d_opens_diagnostics(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, RouteName::Settings);
    h.on(cx, w, |window, cx| window.press("ctrl-shift-d", cx));
    assert_eq!(route(cx), RouteName::Diagnostics);
}

#[gpui_kit::test]
fn ctrl_shift_d_does_nothing_while_the_setup_shows(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, RouteName::Settings);
    cx.update(|cx| app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx)));
    h.settle(cx);
    h.on(cx, w, |window, cx| window.press("ctrl-shift-d", cx));
    assert_eq!(route(cx), RouteName::Settings);
}

/// What has the keyboard: a control registered for tests by its id, else "?"
fn focused(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) -> String {
    h.on(cx, w, |window, _| {
        window
            .elements()
            .into_iter()
            .filter(|e| e.focused() == Some(true))
            .map(|e| format!("{:?}", e.path().last()))
            .next_back()
            .unwrap_or_else(|| "?".into())
    })
}

#[gpui_kit::test]
fn tab_walks_the_navigation_then_every_setting_in_order(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, RouteName::Settings);
    let mut seen = Vec::new();
    for _ in 0..68 {
        h.on(cx, w, |window, cx| window.press("tab", cx));
        seen.push(focused(&mut h, cx, w));
    }
    let at = |id: &str| seen.iter().position(|s| s.contains(&format!("\"{id}\"")));
    // Every control of the General tab is reached, in the screen's order;
    // "Start minimized" is off while "Start with Windows" is, and skipped.
    // The other tabs' controls are not on the screen
    let order = [
        "language",
        "start-with-windows",
        "minimize-to-tray",
        "flyout-from",
        "notify-connected",
        "battery-low",
        "quit",
    ];
    assert_eq!(at("start-minimized"), None);
    assert_eq!(at("check-update"), None);
    let places: Vec<Option<usize>> = order.iter().map(|id| at(id)).collect();
    for (id, p) in order.iter().zip(&places) {
        assert!(p.is_some(), "Tab never reached {id}: {seen:?}");
    }
    let places: Vec<usize> = places.into_iter().flatten().collect();
    assert!(places.windows(2).all(|p| p[0] < p[1]), "out of order: {order:?} at {places:?} in {seen:?}");
    // The navigation's links come before the screen (a wide window has no
    // navigation button): they take the keyboard too (not registered for
    // tests: "?"). Eight with developer mode off (Home, Codecs, Devices,
    // Adapter, Diagnostics, Processes, Settings, About).
    let links = seen[..places[0]].iter().filter(|s| *s == "?").count();
    assert!(links >= 8, "{links} navigation links reached: {seen:?}");
}

/// The controls the keyboard should reach: every one registered for tests
/// that is shown, can be used and takes keys, by its path
fn controls(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) -> Vec<String> {
    use gpui_kit::Role;
    h.on(cx, w, |window, _| {
        window
            .elements()
            .into_iter()
            .filter(|e| e.visible() && e.disabled() != Some(true))
            .filter(|e| {
                matches!(
                    e.role(),
                    Some(
                        Role::Button | Role::Switch | Role::CheckBox | Role::TextInput | Role::SpinButton | Role::Link
                    )
                )
            })
            .map(|e| format!("{:?}", e.path()))
            .collect()
    })
}

/// Tab pressed until the keyboard is back where it started (at most
/// `max` times): what had it each time, by path ("?" for one not registered)
fn tab_round(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, max: usize) -> Vec<String> {
    let path = |h: &mut Harness, cx: &mut TestAppContext| {
        h.on(cx, w, |window, _| {
            window
                .elements()
                .into_iter()
                .filter(|e| e.focused() == Some(true))
                .map(|e| format!("{:?}", e.path()))
                .next_back()
                .unwrap_or_else(|| "?".into())
        })
    };
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..max {
        h.on(cx, w, |window, cx| window.press("tab", cx));
        let now = path(h, cx);
        // Round: the first control registered for tests has the keyboard again
        if now != "?" && seen.iter().find(|s| *s != "?") == Some(&now) {
            return seen;
        }
        seen.push(now);
    }
    panic!("Tab never came back to the first control in {max} presses: {seen:?}");
}

/// Every control of the screen takes the keyboard in one round of Tab, and
/// the round ends where it began (nothing keeps the keyboard); with a saved
/// device and its profile, so the screens show their device controls
fn check_tab_round(route: RouteName, cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, route);
    h.edit(cx, |s| {
        s["devices"] = json!([device(ADDR, "Test Phones")]);
        s["profiles"] = json!([profile("Test Phones | Auto", ADDR, "Test Phones", json!({}))]);
        s["active_profile"] = json!("Test Phones | Auto");
    });
    let seen = tab_round(&mut h, cx, w, 200);
    let missed: Vec<String> = controls(&mut h, cx, w).into_iter().filter(|c| !seen.contains(c)).collect();
    assert!(missed.is_empty(), "{route:?}: Tab never reached {missed:?}; it went {seen:?}");
    // No control twice in one round: the keyboard is not caught in a loop
    let mut sorted: Vec<&String> = seen.iter().filter(|s| *s != "?").collect();
    sorted.sort();
    let before = sorted.len();
    sorted.dedup();
    assert_eq!(sorted.len(), before, "{route:?}: a control came twice in one round: {seen:?}");
}

#[gpui_kit::test]
fn tab_reaches_every_control_of_home(cx: &mut TestAppContext) {
    check_tab_round(RouteName::Home, cx);
}

#[gpui_kit::test]
fn tab_reaches_every_control_of_codecs(cx: &mut TestAppContext) {
    check_tab_round(RouteName::Codecs, cx);
}

#[gpui_kit::test]
fn tab_reaches_every_control_of_audio_devices(cx: &mut TestAppContext) {
    check_tab_round(RouteName::Devices, cx);
}

#[gpui_kit::test]
fn tab_reaches_every_control_of_adapter(cx: &mut TestAppContext) {
    check_tab_round(RouteName::Adapter, cx);
}

#[gpui_kit::test]
fn tab_reaches_every_control_of_diagnostics(cx: &mut TestAppContext) {
    check_tab_round(RouteName::Diagnostics, cx);
}

#[gpui_kit::test]
fn tab_reaches_every_control_of_processes(cx: &mut TestAppContext) {
    check_tab_round(RouteName::Processes, cx);
}

#[gpui_kit::test]
fn enter_and_space_follow_a_navigation_link(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, RouteName::Settings);
    // Home's link, then Codecs'
    h.on(cx, w, |window, cx| {
        window.press("tab", cx);
        window.press("tab", cx);
    });
    h.on(cx, w, |window, cx| window.press("enter", cx));
    assert_eq!(route(cx), RouteName::Codecs, "the second link is Codecs");
    h.on(cx, w, |window, cx| {
        window.press("shift-tab", cx);
        window.press("space", cx);
    });
    assert_eq!(route(cx), RouteName::Home);
}

#[gpui_kit::test]
fn sidebar_device_remove_confirms_without_navigating(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let (mut h, w) = open(cx, RouteName::Settings);
    h.answer("device.forget", Answer::Ok(serde_json::Value::Null));
    h.edit(cx, |s| {
        s["devices"] = json!([device(ADDR, "Test Phones")]);
        s["profiles"] = json!([profile("Test Phones | Auto", ADDR, "Test Phones", json!({}))]);
        s["active_profile"] = json!("Test Phones | Auto");
    });
    // Clicking remove opens the dialog without navigating the pill to Home
    h.on(cx, w, |window, cx| window.click(("status-pill-forget", 0usize), cx));
    assert_eq!(route(cx), RouteName::Settings);
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
    h.on(cx, w, |window, cx| window.click("dialog-cancel", cx));
    assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
    assert!(h.calls("device.forget").is_empty());

    // Confirming forgets the device and closes the dialog
    h.on(cx, w, |window, cx| window.click(("status-pill-forget", 0usize), cx));
    h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
    let sent = h.calls("device.forget");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["address"], ADDR);
    assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn home_device_card_remove_confirms_and_forgets(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let (mut h, w) = open(cx, RouteName::Home);
    h.answer("device.forget", Answer::Ok(serde_json::Value::Null));
    h.edit(cx, |s| {
        s["devices"] = json!([device(ADDR, "Test Phones")]);
        s["profiles"] = json!([profile("Test Phones | Auto", ADDR, "Test Phones", json!({}))]);
        s["active_profile"] = json!("Test Phones | Auto");
    });
    let forget_id = SharedString::from(format!("forget-{}", ui_model::profile::device_key(ADDR, false)));
    h.on(cx, w, |window, cx| window.click(forget_id, cx));
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
    h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
    let sent = h.calls("device.forget");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["address"], ADDR);
    assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn hid_warning_badge_shows_in_sidebar_and_opens_turn_off_dialog(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let (mut h, w) = open(cx, RouteName::Home);
    h.edit(cx, |s| {
        s["settings"]["developer_mode"] = json!(true);
        s["settings"]["hid_host"] = json!(true);
        s["devices"] = json!([device(ADDR, "Test Phones")]);
    });
    let (path, badge, pill) = h.on(cx, w, |window, _| {
        let el = window.find("hid-notice-off");
        (format!("{:?}", el.path()), el.bounds(), window.find(("status-pill-open", 0usize)).bounds())
    });
    // Badge sits inside the sidebar above the device cards
    assert!(path.contains("\"nav\""), "expected badge inside nav, got {path}");
    assert!(badge.bottom() <= pill.top(), "expected badge above device pill: {badge:?} vs {pill:?}");
    h.on(cx, w, |window, cx| window.click("hid-notice-off", cx));
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
}

fn open_main(
    cx: &mut TestAppContext,
    route: RouteName,
    mut edit: impl FnMut(&mut serde_json::Value),
) -> (Harness, AnyWindowHandle) {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["settings"]["cables_dialog_shown"] = json!(true);
    edit(&mut s);
    let mut h = Harness::start(cx, s);
    h.answer("audio.devices", Answer::Ok(json!([])));
    h.answer("audio.apps", Answer::Ok(json!([])));
    cx.update(|cx| {
        crate::bind_shortcuts(cx);
        app::navigate(route, cx);
    });
    let (w, _) = h.open_sized(cx, (960., 640.), |window, cx| cx.new(|cx| MainWindow::new(window, cx)));
    (h, w)
}

#[gpui_kit::test]
fn new_feature_media_eq_autoeq_and_ai_fit_and_open_inside_960x640_dialog(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::px;

    let _autoeq_guard = crate::host::mock_autoeq(
        Some(Box::new(|_| Ok("- [Test Phones](./oratory1990/over-ear/Test%20Phones) by oratory1990\n".into()))),
        Some(Box::new(|_, _| Ok("Preamp: -3.0 dB\nFilter 1: ON PK Fc 100 Hz Gain 3.0 dB Q 0.71\n".into()))),
    );
    let key = ui_model::profile::device_key(ADDR, false);
    let (mut h, w) = open_main(cx, RouteName::Devices, |s| {
        s["devices"] = json!([device(ADDR, "Test Phones")]);
        s["profiles"] = json!([profile("Test Phones | Auto", ADDR, "Test Phones", json!({}))]);
        s["active_profile"] = json!("Test Phones | Auto");
    });
    h.on(cx, w, move |window, cx| crate::ui::media_eq::open_editor(key, window, cx));
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "open_editor should open dialog");

    let (viewport, toggle_bounds, ai_bounds, reset_bounds) = h.on(cx, w, |window, _| {
        (
            window.viewport_size(),
            window.find("eq-autoeq-toggle").bounds(),
            window.find("eq-ai-generate").bounds(),
            window.find("eq-reset").bounds(),
        )
    });
    assert!(
        toggle_bounds.bottom() <= viewport.height,
        "eq-autoeq-toggle clipped below 640px window! toggle={toggle_bounds:?}, viewport={viewport:?}"
    );
    assert!(
        ai_bounds.bottom() <= viewport.height,
        "eq-ai-generate clipped below 640px window! ai={ai_bounds:?}, viewport={viewport:?}"
    );
    assert!(
        reset_bounds.bottom() <= viewport.height,
        "eq-reset clipped below 640px window! reset={reset_bounds:?}, viewport={viewport:?}"
    );

    // Expanded AutoEq search drawer + results stay inside the 640px viewport
    h.on(cx, w, |window, cx| window.click("eq-autoeq-toggle", cx));
    h.settle(cx);
    let (refresh_bounds, pick_bounds) = h.on(cx, w, |window, _| {
        assert!(window.try_find("eq-autoeq-refresh").is_some(), "eq-autoeq-toggle did not open browser");
        assert!(window.try_find("autoeq-pick-0").is_some(), "AutoEq results did not appear");
        (window.find("eq-autoeq-refresh").bounds(), window.find("autoeq-pick-0").bounds())
    });
    assert!(
        refresh_bounds.bottom() <= viewport.height && refresh_bounds.origin.y >= px(0.),
        "eq-autoeq-refresh outside 640px viewport: {refresh_bounds:?} in {viewport:?}"
    );
    assert!(
        pick_bounds.bottom() <= viewport.height && pick_bounds.origin.y >= px(0.),
        "autoeq-pick-0 outside 640px viewport: {pick_bounds:?} in {viewport:?}"
    );

    // Clicking autoeq-pick-0 loads preview and scrolls Apply into view
    h.on(cx, w, |window, cx| window.click("autoeq-pick-0", cx));
    h.settle(cx);
    let apply_bounds = h.on(cx, w, |window, _| {
        assert!(window.try_find("eq-ai-apply").is_some(), "autoeq-pick-0 did not open preview");
        window.find("eq-ai-apply").bounds()
    });
    assert!(
        apply_bounds.bottom() <= viewport.height && apply_bounds.origin.y >= px(0.),
        "eq-ai-apply outside 640px viewport: {apply_bounds:?} in {viewport:?}"
    );
    h.on(cx, w, |window, cx| window.click("eq-ai-apply", cx));
    assert!(!h.calls("profile.save").is_empty(), "eq-ai-apply should save AutoEq profile");
    drop(_autoeq_guard);

    // Local AI prompt + Generate also stays inside the 640px viewport and applies cleanly
    let _ai_guard = crate::host::mock_lm_studio(
        None,
        Some(Box::new(|_| {
            Ok(crate::host::LmStudioReply {
                model: "llama-3.2".into(),
                content: "Filter 1: ON PK Fc 1000 Hz Gain +2.0 dB Q 1.0\nAI boost".into(),
            })
        })),
    );
    assert!(h.on(cx, w, |window, _| window.try_find("eq-ai-generate").is_some()));
    // Focus prompt input (by Tab from eq-enable or pressing prompt bounds) and test AI generate -> apply
    let prompt_at = h.on(cx, w, |window, _| {
        let btn = window.find("eq-ai-generate").bounds();
        gpui_kit::point(btn.origin.x - px(40.), btn.center().y)
    });
    h.on(cx, w, |window, cx| {
        crate::testing::click_at(window, prompt_at, cx);
        window.input("punchy vocal boost", cx);
    });
    h.on(cx, w, |window, cx| window.click("eq-ai-generate", cx));
    h.settle(cx);
    let ai_apply_bounds = h.on(cx, w, |window, _| {
        assert!(window.try_find("eq-ai-apply").is_some(), "eq-ai-generate did not show Apply inside dialog");
        window.find("eq-ai-apply").bounds()
    });
    assert!(
        ai_apply_bounds.bottom() <= viewport.height && ai_apply_bounds.origin.y >= px(0.),
        "AI eq-ai-apply outside 640px viewport: {ai_apply_bounds:?} in {viewport:?}"
    );
    h.on(cx, w, |window, cx| window.click("eq-ai-apply", cx));
}

#[gpui_kit::test]
fn new_feature_settings_ai_test_and_sidebar_tools_developer_open(cx: &mut TestAppContext) {
    let _guard = crate::host::mock_lm_studio(Some(Box::new(|_, _| Ok(vec!["qwen2.5-7b".into()]))), None);
    let (mut h, w) = open_main(cx, RouteName::Settings, |s| {
        s["settings"]["developer_mode"] = json!(true);
    });
    // The AI section lives on the Advanced tab
    let adv_tab = h.on(cx, w, |window, _| {
        window
            .elements()
            .into_iter()
            .find(|e| {
                let p = format!("{:?}", e.path());
                p.contains("\"settings-tabs\"") && p.contains("Integer(3)")
            })
            .map(|e| e.bounds().center())
            .expect("Advanced settings tab")
    });
    h.on(cx, w, |window, cx| crate::testing::click_at(window, adv_tab, cx));
    h.settle(cx);
    for _ in 0..40 {
        // Fully inside, like the auto-restore scroll above: the click
        // lands on the center, which must be inside the viewport too
        let ready = h.on(cx, w, |window, _| {
            let el = window.find("lm-studio-refresh");
            el.visible() && el.bounds().bottom() <= window.viewport_size().height
        });
        if ready {
            break;
        }
        h.on(cx, w, |window, cx| {
            crate::testing::wheel_at(window, gpui_kit::point(gpui_kit::px(500.), gpui_kit::px(300.)), -4., cx)
        });
    }
    h.on(cx, w, |window, cx| window.click("lm-studio-refresh", cx));
    h.settle(cx);
    assert!(h.on(cx, w, |window, _| window.find("lm-studio-refresh").visible()));

    // Verify Developer and Tools nav entries in sidebar both open when navigated
    cx.update(|cx| app::navigate(RouteName::Tools, cx));
    h.settle(cx);
    assert_eq!(route(cx), RouteName::Tools);
    cx.update(|cx| app::navigate(RouteName::Developer, cx));
    h.settle(cx);
    assert_eq!(route(cx), RouteName::Developer);
}

#[gpui_kit::test]
fn new_feature_adapter_restore_and_dual_buttons_open_dialogs(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;

    let (mut h, w) = open_main(cx, RouteName::Adapter, |s| {
        s["adapter"]["recorded_drivers"] = json!(1);
        s["adapter"]["unattached_recorded"] = json!(1);
        s["adapter"]["adapters"] = json!([
            {
                "instance_id": "USB\\VID_0001",
                "display_name": "Intel Wireless Bluetooth",
                "device_name": "Intel Wireless Bluetooth",
                "vid": 32903,
                "pid": 51,
                "driver": "winusb",
                "driver_service": "WinUSB",
                "firmware_files": [],
                "active": false,
                "windows_paired_hid": 2,
                "bluetooth": true,
                "vendor": "Intel",
                "usb_speed": "Full",
                "recorded_driver": true
            },
            {
                "instance_id": "USB\\VID_0BDA&PID_8771",
                "display_name": "TP-Link UB500",
                "device_name": "TP-Link UB500",
                "vid": 3034,
                "pid": 34673,
                "driver": "bluetooth",
                "driver_service": "BTHUSB",
                "firmware_files": [],
                "realtek_chip": "RTL8761BU",
                "active": false,
                "windows_paired_hid": 0,
                "bluetooth": true,
                "vendor": "Realtek",
                "usb_speed": "Full",
                "recorded_driver": false
            }
        ]);
    });
    h.answer("adapter.restore_recorded", Answer::Ok(json!([])));
    h.answer("adapter.assign_winusb", Answer::Ok(json!([])));
    h.answer(
        "adapter.recorded_list",
        Answer::Ok(json!([{ "instance_id": "USB\\VID_0001", "name": "Intel Wireless Bluetooth", "present": true }])),
    );
    h.answer("adapter.forget_recorded", Answer::Ok(json!(null)));

    assert!(h.on(cx, w, |window, _| window.try_find("adapter-restore-all").is_some()));
    h.on(cx, w, |window, cx| window.click("adapter-restore-all", cx));
    h.settle(cx);
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "adapter-restore-all must open the manage dialog");
    // Forgetting the one record asks inline, under its row, in the same dialog
    h.on(cx, w, |window, cx| window.click("recorded-forget-USB\\VID_0001", cx));
    h.settle(cx);
    assert!(
        h.on(cx, w, |window, cx| window.has_active_dialog(cx)),
        "manage dialog stays open while forgetting asks inline"
    );
    h.on(cx, w, |window, cx| window.click("recorded-forget-confirm-USB\\VID_0001", cx));
    h.settle(cx);
    assert_eq!(h.calls("adapter.forget_recorded").len(), 1);
    assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "manage dialog closes after forgetting");

    h.on(cx, w, |window, cx| window.click("adapter-restore-all", cx));
    h.settle(cx);
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "adapter-restore-all must open the manage dialog");
    h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
    assert_eq!(h.calls("adapter.restore_recorded").len(), 1);

    h.on(cx, w, |window, cx| window.click("dual-use-dedicated", cx));
    assert_eq!(
        h.calls("settings.set").last().unwrap()["settings"]["adapter_id"],
        json!("USB\\VID_0BDA&PID_8771"),
        "dual-use-dedicated must save recommended dedicated adapter"
    );

    h.on(cx, w, |window, cx| window.click("dual-assign-winusb", cx));
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "dual-assign-winusb must open confirm dialog");
    h.on(cx, w, |window, cx| window.click("dialog-cancel", cx));

    // When no WinUSB adapter is attached yet, restore-recorded-banner also shows and opens the manage dialog
    h.edit(cx, |s| {
        s["adapter"]["adapters"][0]["driver"] = json!("bluetooth");
    });
    h.on(cx, w, |window, cx| window.click("restore-recorded-banner", cx));
    h.settle(cx);
    assert!(
        h.on(cx, w, |window, cx| window.has_active_dialog(cx)),
        "restore-recorded-banner must open the manage dialog"
    );
    h.on(cx, w, |window, cx| window.click("dialog-cancel", cx));
}

#[gpui_kit::test]
fn glass_opacity_setting_repaints_the_palette(cx: &mut TestAppContext) {
    use crate::theme::ActivePalette as _;

    let (mut h, _w) = open(cx, RouteName::Settings);
    assert_eq!(cx.read(|cx| crate::theme::current_appearance(cx).opacity), 100);
    assert_eq!(cx.read(|cx| cx.palette().surface.a), 1.0);

    cx.update(|cx| app::save_settings(|s| s.glass_opacity = 55, cx));
    h.settle(cx);

    let (opacity, surface) = cx.read(|cx| (crate::theme::current_appearance(cx).opacity, cx.palette().surface.a));
    assert_eq!(opacity, 55);
    assert!(surface < 1.0, "surface stays see-through at 55%: {surface}");
}

#[gpui_kit::test]
fn new_feature_settings_presets_and_auto_restore_work(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};

    let (mut h, w) = open_main(cx, RouteName::Settings, |_| {});
    // Scroll down until auto-restore-driver sits fully inside 960x640: its
    // top edge entering the viewport is not enough, the click lands on its
    // center, which must be inside too
    for _ in 0..30 {
        let ready = h.on(cx, w, |window, _| {
            let el = window.find("auto-restore-driver");
            el.visible() && el.bounds().bottom() <= window.viewport_size().height
        });
        if ready {
            break;
        }
        h.on(cx, w, |window, cx| crate::testing::wheel_at(window, point(px(500.), px(300.)), -3., cx));
    }
    click_element(&mut h, cx, w, "auto-restore-driver");
    assert_eq!(h.calls("settings.set").last().unwrap()["settings"]["auto_restore_driver"], json!(true));

    // The AI presets live on the Advanced tab: scroll back to the top
    // first (the auto-restore scroll above moved the tab bar off-screen)
    let mut adv_tab = None;
    for _ in 0..40 {
        let found = h.on(cx, w, |window, _| {
            window.elements().into_iter().find_map(|e| {
                let p = format!("{:?}", e.path());
                (p.contains("\"settings-tabs\"") && p.contains("Integer(3)"))
                    .then(|| e.bounds())
                    .filter(|b| b.origin.y >= gpui_kit::px(0.))
                    .map(|b| b.center())
            })
        });
        if let Some(at) = found {
            adv_tab = Some(at);
            break;
        }
        h.on(cx, w, |window, cx| crate::testing::wheel_at(window, point(px(500.), px(300.)), 4., cx));
    }
    let adv_tab = adv_tab.expect("Advanced settings tab");
    h.on(cx, w, |window, cx| crate::testing::click_at(window, adv_tab, cx));
    h.settle(cx);
    for _ in 0..20 {
        let ready = h.on(cx, w, |window, _| {
            let el = window.find("lm-preset-ollama");
            el.visible() && el.bounds().bottom() <= window.viewport_size().height
        });
        if ready {
            break;
        }
        h.on(cx, w, |window, cx| crate::testing::wheel_at(window, point(px(500.), px(300.)), -4., cx));
    }
    click_element(&mut h, cx, w, "lm-preset-ollama");
    assert_eq!(
        h.calls("settings.set").last().unwrap()["settings"]["lm_studio_url"],
        json!(crate::host::OLLAMA_BASE_URL)
    );
    click_element(&mut h, cx, w, "lm-preset-llamacpp");
    assert_eq!(
        h.calls("settings.set").last().unwrap()["settings"]["lm_studio_url"],
        json!(crate::host::LLAMA_CPP_BASE_URL)
    );
    click_element(&mut h, cx, w, "lm-preset-lmstudio");
    assert_eq!(
        h.calls("settings.set").last().unwrap()["settings"]["lm_studio_url"],
        json!(crate::host::LM_STUDIO_DEFAULT_URL)
    );
}

#[gpui_kit::test]
fn auto_restore_driver_requires_welcome_feature(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};

    let (mut h, w) = open_main(cx, RouteName::Settings, |s| {
        s["service_mode"] = json!(true);
    });
    h.core.update(cx, |core, cx| {
        core.on_message(
            ipc::ServerMessage::Welcome {
                protocol: 1,
                server: "core 0.3.0-beta.1".into(),
                features: vec!["rfcomm".into()],
            },
            cx,
        );
    });
    h.settle(cx);
    for _ in 0..30 {
        let ready = h.on(cx, w, |window, _| {
            let el = window.find("auto-restore-driver");
            el.visible() && el.bounds().bottom() <= window.viewport_size().height
        });
        if ready {
            break;
        }
        h.on(cx, w, |window, cx| crate::testing::wheel_at(window, point(px(500.), px(300.)), -3., cx));
    }
    assert_eq!(h.on(cx, w, |window, _| window.find("auto-restore-driver").disabled()), Some(true));
    click_element(&mut h, cx, w, "auto-restore-driver");
    assert!(h.calls("settings.set").is_empty());

    h.core.update(cx, |core, cx| {
        core.on_message(
            ipc::ServerMessage::Welcome {
                protocol: 1,
                server: "core 0.3.0-beta.1".into(),
                features: ipc::FEATURES.iter().map(|f| (*f).to_string()).collect(),
            },
            cx,
        );
    });
    h.settle(cx);
    assert_ne!(h.on(cx, w, |window, _| window.find("auto-restore-driver").disabled()), Some(true));
    click_element(&mut h, cx, w, "auto-restore-driver");
    assert_eq!(h.calls("settings.set").last().unwrap()["settings"]["auto_restore_driver"], json!(true));
}

#[gpui_kit::test]
fn new_feature_developer_features_switches_and_peripherals_dialog_work(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;

    let (mut h, w) = open_main(cx, RouteName::Developer, |s| {
        s["settings"]["developer_mode"] = json!(true);
        s["settings"]["dev_features"]["peripherals"] = json!(false);
    });
    // The tool switches live on the Tools page, not in a Features group:
    // pick "Choose tools" (the segmented control's last entry) to see them
    cx.update(|cx| app::navigate(RouteName::Tools, cx));
    h.settle(cx);
    let choose_tools = h.on(cx, w, |window, _| {
        window
            .elements()
            .into_iter()
            .filter_map(|e| {
                let p = format!("{:?}", e.path());
                let at = p.find("\"dev-tool\"")?;
                let tail = &p[at..];
                let open = tail.find("Integer(")? + "Integer(".len();
                let close = tail[open..].find(')')? + open;
                let idx: usize = tail[open..close].parse().ok()?;
                Some((idx, e.bounds().center()))
            })
            .max_by_key(|(idx, _)| *idx)
            .map(|(_, at)| at)
            .expect("dev-tool segmented control")
    });
    h.on(cx, w, |window, cx| crate::testing::click_at(window, choose_tools, cx));
    h.settle(cx);
    // The tool switches render in one scroll: find the auracast switch
    for _ in 0..40 {
        let ready = h.on(cx, w, |window, _| {
            let el = window.find("dev-feature-auracast");
            el.visible() && el.bounds().bottom() <= window.viewport_size().height
        });
        if ready {
            break;
        }
        h.on(cx, w, |window, cx| {
            crate::testing::wheel_at(window, gpui_kit::point(gpui_kit::px(500.), gpui_kit::px(300.)), -4., cx)
        });
    }
    assert!(h.on(cx, w, |window, _| window.try_find("dev-feature-auracast").is_some()));

    h.on(cx, w, |window, cx| window.click("dev-feature-auracast", cx));
    assert_eq!(h.calls("settings.set").last().unwrap()["settings"]["dev_features"]["auracast"], json!(false));

    h.answer("hid.code", Answer::Ok(json!("1234")));
    for _ in 0..40 {
        let ready = h.on(cx, w, |window, _| {
            let el = window.find("dev-feature-peripherals");
            el.visible() && el.bounds().bottom() <= window.viewport_size().height
        });
        if ready {
            break;
        }
        h.on(cx, w, |window, cx| {
            crate::testing::wheel_at(window, gpui_kit::point(gpui_kit::px(500.), gpui_kit::px(300.)), -4., cx)
        });
    }
    h.on(cx, w, |window, cx| window.click("dev-feature-peripherals", cx));
    assert!(
        h.on(cx, w, |window, cx| window.has_active_dialog(cx)),
        "dev-feature-peripherals should open confirmation dialog"
    );
    h.on(cx, w, |window, cx| window.click("dialog-cancel", cx));
}

#[gpui_kit::test]
fn new_feature_devices_auto_mic_buttons_work(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["settings"]["cables_dialog_shown"] = json!(true);
    s["devices"] = json!([device(ADDR, "Test Phones")]);
    s["profiles"] = json!([profile("Test Phones | Auto", ADDR, "Test Phones", json!({"headset_mic": "auto"}))]);
    s["active_profile"] = json!("Test Phones | Auto");
    let mut h = Harness::start(cx, s);
    h.answer(
        "audio.devices",
        Answer::Ok(json!([
            {"id": "spk-1", "name": "Speakers", "is_default": true, "vb_cable": false, "hifi_cable": false, "capture_is_default": false}
        ])),
    );
    h.answer("audio.apps", Answer::Ok(json!([])));
    h.answer("audio.install_vb_cable", Answer::Ok(json!(true)));
    h.answer("audio.auto_configure_mic", Answer::Ok(json!(true)));
    cx.update(|cx| {
        crate::bind_shortcuts(cx);
        app::navigate(RouteName::Devices, cx);
    });
    let (w, _) = h.open_sized(cx, (960., 640.), |window, cx| cx.new(|cx| MainWindow::new(window, cx)));
    h.settle(cx);

    let setup_id = SharedString::from(format!("auto-mic-setup-{ADDR}"));
    assert!(h.on(cx, w, |window, _| window.try_find(setup_id.clone()).is_some()), "auto-mic-setup should exist");
    // Scroll if needed
    for _ in 0..8 {
        if h.on(cx, w, |window, _| window.find(setup_id.clone()).visible()) {
            break;
        }
        h.on(cx, w, |window, cx| {
            crate::testing::wheel_at(window, gpui_kit::point(gpui_kit::px(500.), gpui_kit::px(300.)), -3., cx)
        });
    }
    h.on(cx, w, |window, cx| window.click(setup_id, cx));
    h.settle(cx);
    assert_eq!(h.calls("audio.install_vb_cable").len(), 1);
    assert_eq!(h.calls("audio.auto_configure_mic").len(), 1);
}

#[gpui_kit::test]
fn new_feature_devices_auto_configure_mic_button_works(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["settings"]["cables_dialog_shown"] = json!(true);
    s["devices"] = json!([device(ADDR, "Test Phones")]);
    s["profiles"] = json!([profile("Test Phones | Auto", ADDR, "Test Phones", json!({"headset_mic": "off"}))]);
    s["active_profile"] = json!("Test Phones | Auto");
    let mut h = Harness::start(cx, s);
    h.answer(
        "audio.devices",
        Answer::Ok(json!([
            {"id": "spk-1", "name": "Speakers", "is_default": true, "vb_cable": false, "hifi_cable": false, "capture_is_default": false},
            {"id": "vb-1", "name": "CABLE Input (VB-Audio Virtual Cable)", "is_default": false, "vb_cable": true, "hifi_cable": false, "capture_is_default": false}
        ])),
    );
    h.answer("audio.apps", Answer::Ok(json!([])));
    h.answer("audio.auto_configure_mic", Answer::Ok(json!(true)));
    cx.update(|cx| {
        crate::bind_shortcuts(cx);
        app::navigate(RouteName::Devices, cx);
    });
    let (w, _) = h.open_sized(cx, (960., 640.), |window, cx| cx.new(|cx| MainWindow::new(window, cx)));
    h.settle(cx);

    let cfg_id = SharedString::from(format!("auto-mic-configure-{ADDR}"));
    assert!(h.on(cx, w, |window, _| window.try_find(cfg_id.clone()).is_some()), "auto-mic-configure should exist");
    // Scroll until the button's center is inside the window: visible() alone
    // is true for a button peeking in at the bottom edge, whose center a
    // click would miss
    for _ in 0..24 {
        let clickable = h.on(cx, w, |window, _| {
            let snap = window.find(cfg_id.clone());
            snap.visible() && snap.bounds().center().y < window.bounds().size.height
        });
        if clickable {
            break;
        }
        h.on(cx, w, |window, cx| {
            crate::testing::wheel_at(window, gpui_kit::point(gpui_kit::px(500.), gpui_kit::px(300.)), -3., cx)
        });
    }
    h.on(cx, w, |window, cx| window.click(cfg_id, cx));
    h.settle(cx);
    assert_eq!(h.calls("audio.auto_configure_mic").len(), 1);
}

#[gpui_kit::test]
fn new_feature_setup_dual_adapter_pick_recommended_works(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(false);
    s["adapter"]["adapters"] = json!([
        {
            "instance_id": "USB\\VID_0001",
            "display_name": "Intel Wireless Bluetooth",
            "device_name": "Intel Wireless Bluetooth",
            "vid": 32903,
            "pid": 51,
            "driver": "winusb",
            "driver_service": "WinUSB",
            "firmware_files": [],
            "active": false,
            "windows_paired_hid": 2,
            "bluetooth": true,
            "vendor": "Intel",
            "usb_speed": "Full",
            "recorded_driver": false
        },
        {
            "instance_id": "USB\\VID_0BDA&PID_8771",
            "display_name": "TP-Link UB500",
            "device_name": "TP-Link UB500",
            "vid": 3034,
            "pid": 34673,
            "driver": "bluetooth",
            "driver_service": "BTHUSB",
            "firmware_files": [],
            "realtek_chip": "RTL8761BU",
            "active": false,
            "windows_paired_hid": 0,
            "bluetooth": true,
            "vendor": "Realtek",
            "usb_speed": "Full",
            "recorded_driver": false
        }
    ]);
    let mut h = Harness::start(cx, s);
    h.answer("audio.devices", Answer::Ok(json!([])));
    cx.update(|cx| app::navigate(RouteName::Setup, cx));
    let (w, _) = h.open_sized(cx, (760., 640.), |window, cx| cx.new(|cx| MainWindow::new(window, cx)));
    // Step 0 is the Adapter step: dual-adapter banner renders setup-pick-recommended immediately
    assert!(
        h.on(cx, w, |window, _| window.try_find("setup-pick-recommended").is_some()),
        "setup-pick-recommended must render on dual-adapter step"
    );
    h.on(cx, w, |window, cx| window.click("setup-pick-recommended", cx));
    // Picking recommended selects it so the button disappears
    assert!(h.on(cx, w, |window, _| window.try_find("setup-pick-recommended").is_none()));
}

#[gpui_kit::test]
fn new_feature_developer_tabs_and_tools_all_open_via_clicks(cx: &mut TestAppContext) {
    let (mut h, w) = open_main(cx, RouteName::Developer, |s| {
        s["settings"]["developer_mode"] = json!(true);
    });
    // Cycle through top Developer tabs (Features, Stream, Logging, Debug, Verify;
    // the adapter's sections are on the Adapters page's Developer tab)
    for idx in 0..=4 {
        let tab_pos = h.on(cx, w, |window, _| {
            window
                .elements()
                .into_iter()
                .find(|e| {
                    let p = format!("{:?}", e.path());
                    p.contains("\"developer-tabs\"") && p.contains(&format!("Integer({idx})"))
                })
                .map(|e| e.bounds().center())
                .unwrap_or_else(|| panic!("developer-tabs tab {idx} missing"))
        });
        h.on(cx, w, |window, cx| crate::testing::click_at(window, tab_pos, cx));
    }
}

#[gpui_kit::test]
fn homes_add_device_opens_the_dialog_on_devices(cx: &mut TestAppContext) {
    let (mut h, w) = open(cx, RouteName::Home);
    let button =
        h.on(cx, w, |window, _| ["home-add-first", "home-add"].into_iter().find(|id| window.try_find(*id).is_some()));
    let button = button.expect("Home offers to add a device");
    assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
    h.on(cx, w, |window, cx| window.click(button, cx));
    assert_eq!(route(cx), RouteName::Devices);
    assert!(h.on(cx, w, |window, cx| window.has_active_dialog(cx)), "the dialog is open at once");
    assert!(h.on(cx, w, |window, _| window.try_find("scan").is_some()), "with the scan in it");
    // Asked for once: leaving and coming back opens nothing
    h.on(cx, w, |window, cx| window.close_dialog(cx));
    cx.update(|cx| app::navigate(RouteName::Home, cx));
    h.settle(cx);
    cx.update(|cx| app::navigate(RouteName::Devices, cx));
    h.settle(cx);
    assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn opacity_slider_saves_on_release_and_recovers_from_failure(cx: &mut TestAppContext) {
    use crate::theme::ActivePalette as _;
    use gpui_kit::{MouseButton, point};

    let (mut h, w) = open(cx, RouteName::Settings);
    // The painted bounds once settled (see click_element: aim at the
    // previous frame's, where the hitbox still is), then press there
    let bounds = h.on(cx, w, |window, cx| {
        let snap = |window: &Window| {
            window
                .elements()
                .into_iter()
                .find(|e| e.path().last().is_some_and(|last| last.to_string() == "slider-bar-container"))
                .map(|e| e.bounds())
        };
        let mut prev = snap(window);
        let mut older = prev;
        for _ in 0..30 {
            window.render_frame(cx);
            let next = snap(window);
            if next == prev {
                break;
            }
            older = prev;
            prev = next;
        }
        older.unwrap_or_else(|| window.within("glass-opacity").find("slider-bar-container").bounds())
    });
    let y = bounds.center().y;
    let start = point(bounds.left() + bounds.size.width * 0.25, y);
    h.on(cx, w, |window, cx| {
        crate::testing::press_at(window, start, MouseButton::Left, 1, cx);
        crate::testing::move_to(window, point(bounds.left() + bounds.size.width * 0.3, y), true, cx);
        crate::testing::release_at(window, point(bounds.left() + bounds.size.width * 0.3, y), MouseButton::Left, 1, cx);
    });
    h.settle(cx);
    let saved = h.calls("settings.set").last().expect("release saves glass_opacity")["settings"]["glass_opacity"]
        .as_u64()
        .unwrap();
    assert!((40..100).contains(&saved), "expected clamped lowered opacity, got {saved}");
    let before_fail_alpha = cx.read(|cx| cx.palette().surface.a);

    // Failed settings.set clears opacity_pending cleanly without crashing or changing palette
    h.answer("settings.set", Answer::Err("failed".into()));
    let next = point(bounds.left() + bounds.size.width * 0.5, y);
    h.on(cx, w, |window, cx| {
        crate::testing::press_at(window, next, MouseButton::Left, 1, cx);
        crate::testing::release_at(window, next, MouseButton::Left, 1, cx);
    });
    h.settle(cx);
    let surface_alpha = cx.read(|cx| cx.palette().surface.a);
    assert!(
        (surface_alpha - before_fail_alpha).abs() < 0.01,
        "expected palette surface alpha to remain at {before_fail_alpha}, got {surface_alpha}"
    );
}

#[gpui_kit::test]
fn devices_fallback_output_shows_missing_name_and_disables_auto_connect_when_reconnect_off(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["setup_done"] = json!(true);
    s["settings"]["cables_dialog_shown"] = json!(true);
    s["settings"]["fallback_output_id"] = json!("{missing-spk}");
    s["settings"]["fallback_output_name"] = json!("USB Speakers");
    s["settings"]["auto_reconnect"] = json!(false);
    s["settings"]["auto_connect_paired"] = json!(false);
    let mut h = Harness::start(cx, s);
    h.answer(
        "audio.devices",
        Answer::Ok(json!([{"id": "{spk}", "name": "Realtek Speakers", "is_default": false, "is_virtual": false}])),
    );
    cx.update(|cx| {
        crate::bind_shortcuts(cx);
        app::navigate(RouteName::Devices, cx);
    });
    let (w, _) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| MainWindow::new(window, cx)));
    h.settle(cx);

    // Disabled while auto_reconnect is off: clicking does not call settings.set
    assert_eq!(h.on(cx, w, |window, _| window.find("auto-connect-paired").disabled()), Some(true));
    h.on(cx, w, |window, cx| window.click("auto-connect-paired", cx));
    h.settle(cx);
    assert!(h.calls("settings.set").is_empty());

    // Turning auto_reconnect on enables auto-connect-paired
    h.edit(cx, |s| s["settings"]["auto_reconnect"] = json!(true));
    assert_eq!(h.on(cx, w, |window, _| window.find("auto-connect-paired").disabled()), None);
    h.on(cx, w, |window, cx| window.click("auto-connect-paired", cx));
    h.settle(cx);
    assert_eq!(h.calls("settings.set").last().unwrap()["settings"]["auto_connect_paired"], json!(true));

    // Selecting a connected fallback output saves both id and name
    h.on(cx, w, |window, cx| window.click("fallback-output", cx));
    h.settle(cx);
    let choice_pos = h.on(cx, w, |window, _| window.within("popup-menu").find_all("choice")[2].bounds().center());
    h.on(cx, w, |window, cx| crate::testing::click_at(window, choice_pos, cx));
    h.settle(cx);
    let calls = h.calls("settings.set");
    let saved = &calls.last().unwrap()["settings"];
    assert_eq!(saved["fallback_output_id"], json!("{spk}"));
    assert_eq!(saved["fallback_output_name"], json!("Realtek Speakers"));
}

/// Removing the service takes the window's core away: what is left to do is
/// told on the connection screen and after it, until the user closes it
#[gpui_kit::test]
fn a_failed_removal_is_told_after_the_window_connected_again(cx: &mut TestAppContext) {
    use crate::host::{ServiceOutcome, ServiceSetupResult, ServiceState, TestSetup};
    use crate::screens::service_addon;
    use ui_model::i18n::t;
    let shown = |h: &mut Harness, cx: &mut TestAppContext, w| {
        h.on(cx, w, |window, _| {
            window.elements().iter().any(|e| format!("{:?}", e.path().last()).contains("service-error-dismiss"))
        })
    };
    let (mut h, w) = open(cx, RouteName::Home);
    let state = h.fake.snapshot();
    for (outcome, text) in [
        (ServiceOutcome::DataLeft, t("ui.service.data_left")),
        (ServiceOutcome::Failed { code: 5 }, ui_model::t!("ui.service.failed", 5)),
    ] {
        let (end, ended) = tokio::sync::oneshot::channel();
        cx.update(|cx| {
            cx.set_global(TestSetup(std::sync::Mutex::new(Some(ended))));
            service_addon::offer_removal(w, cx);
        });
        h.settle(cx);
        h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
        h.reconnect(cx);
        assert!(!shown(&mut h, cx, w));
        assert!(end.send(ServiceSetupResult { outcome, service: ServiceState::NotAdded }).is_ok());
        h.settle(cx);
        assert!(!h.on(cx, w, |window, cx| window.has_active_dialog(cx)));
        assert_eq!(cx.read(|cx| app::state(cx).read(cx).service_error.clone()), Some(text.into()));
        assert!(shown(&mut h, cx, w), "not on the connection screen");
        h.push(cx, state.clone());
        assert!(shown(&mut h, cx, w), "not on the page");
        h.on(cx, w, |window, cx| window.click("service-error-dismiss", cx));
        assert!(!shown(&mut h, cx, w));
    }
}
