//! Settings > Keyboard shortcuts (issue #867): a row's button records the
//! next shortcut pressed; Esc and keys that are no shortcut change nothing;
//! the remove button clears the row. The noise control rows show only where
//! they can work. Settings' tabs: the update notice opens Updates, another
//! tab ends a recording.

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::testing::{Harness, click_at, snapshot};

/// Settings on Shortcuts, in developer mode (every row shows)
fn open(cx: &mut TestAppContext, hotkeys: Value) -> (Harness, AnyWindowHandle, Entity<Settings>) {
    open_with(cx, hotkeys, true, None)
}

fn open_with(
    cx: &mut TestAppContext,
    hotkeys: Value,
    developer_mode: bool,
    buds: Option<Value>,
) -> (Harness, AnyWindowHandle, Entity<Settings>) {
    let mut s = snapshot();
    s["settings"]["hotkeys"] = hotkeys;
    s["settings"]["developer_mode"] = developer_mode.into();
    if let Some(buds) = buds {
        s["stream"]["buds"] = buds;
    }
    let mut h = Harness::start(cx, s);
    let (w, view) = h.open_sized(cx, (1000., 2400.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
    select(&mut h, cx, &view, Tab::Shortcuts);
    (h, w, view)
}

fn select(h: &mut Harness, cx: &mut TestAppContext, view: &Entity<Settings>, tab: Tab) {
    cx.update(|cx| view.update(cx, |v, cx| v.select_tab(tab, cx)));
    h.settle(cx);
}

fn tab(view: &Entity<Settings>, cx: &TestAppContext) -> Tab {
    cx.read(|cx| view.read(cx).tab)
}

fn click(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, id: &str) {
    // `window.find` bounds lag one layout behind the painted hitboxes
    // since the upstream tabs change (the tabs measure on prepaint,
    // shifting the panel between frames), and the hitbox itself sits at
    // the top-left of the reported bounds in a test window: render until
    // the painted bounds stop moving, then click near their top-left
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
        let b = prev.unwrap_or_else(|| window.find(SharedString::from(id.to_owned())).bounds());
        gpui_kit::point(b.left() + gpui_kit::px(4.), b.top() + gpui_kit::px(4.))
    });
    h.on(cx, w, |window, cx| click_at(window, at, cx));
}

fn saved_keys(h: &Harness) -> Value {
    h.calls("settings.set").last().map(|p| p["settings"]["hotkeys"].clone()).expect("settings were saved")
}

fn recording(view: &Entity<Settings>, cx: &TestAppContext) -> Option<RecordTarget> {
    cx.read(|cx| view.read(cx).recording)
}

fn shows(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, id: &str) -> bool {
    h.on(cx, w, |window, _| window.try_find(SharedString::from(id.to_owned())).is_some())
}

#[gpui_kit::test]
fn developer_mode_shows_every_noise_row(cx: &mut TestAppContext) {
    let (mut h, w, _view) = open(cx, json!({}));
    for id in ["key-noise_cancellation", "key-noise_cycle", "key-noise_off"] {
        assert!(shows(&mut h, cx, w, id), "{id}");
    }
}

#[gpui_kit::test]
fn no_noise_rows_without_noise_control(cx: &mut TestAppContext) {
    let (mut h, w, _view) = open_with(cx, json!({"resync": "ctrl+alt+r"}), false, None);
    assert!(shows(&mut h, cx, w, "key-resync"));
    assert!(!shows(&mut h, cx, w, "key-noise_cancellation"));
    assert!(!shows(&mut h, cx, w, "key-noise_off"));
}

#[gpui_kit::test]
fn a_noise_key_set_earlier_keeps_the_rows(cx: &mut TestAppContext) {
    let (mut h, w, _view) = open_with(cx, json!({"noise_cycle": "win+alt+n"}), false, None);
    click(&mut h, cx, w, "key-clear-noise_cycle");
    assert_eq!(saved_keys(&h), json!({}));
}

#[gpui_kit::test]
fn earbuds_with_noise_control_show_the_rows(cx: &mut TestAppContext) {
    let buds = json!({"noise_modes": ["off", "noise_cancellation"], "charging": false});
    let (mut h, w, _view) = open_with(cx, json!({}), false, Some(buds));
    assert!(shows(&mut h, cx, w, "key-noise_off"));
}

// Keys as Windows has them; macOS' are tested in mac_keys.rs
#[cfg(windows)]
#[gpui_kit::test]
fn a_row_records_the_shortcut_pressed(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({"resync": "ctrl+alt+r"}));
    click(&mut h, cx, w, "key-noise_cancellation");
    assert_eq!(recording(&view, cx), Some(RecordTarget::Hotkey(HotkeyAction::NoiseCancellation)));
    // No modifier, or a key a shortcut cannot end with: still waiting
    h.key(cx, w, "n");
    h.key(cx, w, "ctrl-tab");
    assert_eq!(recording(&view, cx), Some(RecordTarget::Hotkey(HotkeyAction::NoiseCancellation)));
    assert!(h.calls("settings.set").is_empty());
    h.key(cx, w, "shift-alt-n");
    assert_eq!(recording(&view, cx), None);
    assert_eq!(saved_keys(&h), json!({"resync": "ctrl+alt+r", "noise_cancellation": "alt+shift+n"}));
}

/// The keys that hand the adapter over record like any other (issue #1225)
#[cfg(windows)]
#[gpui_kit::test]
fn the_adapter_has_a_key_for_each_direction(cx: &mut TestAppContext) {
    let (mut h, w, view) = open_with(cx, json!({}), false, None);
    for id in ["key-disconnect", "key-open_window", "key-open_flyout", "key-adapter_to_windows"] {
        assert!(shows(&mut h, cx, w, id), "{id}");
    }
    click(&mut h, cx, w, "key-adapter_connect");
    assert_eq!(recording(&view, cx), Some(HotkeyAction::AdapterConnect));
    h.key(cx, w, "ctrl-alt-b");
    assert_eq!(saved_keys(&h), json!({"adapter_connect": "ctrl+alt+b"}));
}

/// Types `text` into the search of Shortcuts
fn search(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, view: &Entity<Settings>, text: &str) {
    let input = cx.read(|cx| view.read(cx).key_search.clone());
    h.on(cx, w, |window, cx| {
        input.update(cx, |s, cx| s.focus(window, cx));
        window.press("secondary-a", cx);
        window.press("backspace", cx);
        window.input(text, cx);
    });
}

/// The search keeps the rows it finds, by label, heading or shortcut, and a
/// row found records as ever
#[gpui_kit::test]
fn the_search_filters_the_rows(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({"resync": "ctrl+alt+r"}));
    assert!(shows(&mut h, cx, w, "key-resync") && shows(&mut h, cx, w, "key-mic_mute"));
    search(&mut h, cx, w, &view, "MICROPHONE");
    assert!(shows(&mut h, cx, w, "key-mic_mute"));
    assert!(!shows(&mut h, cx, w, "key-resync") && !shows(&mut h, cx, w, "key-noise_cycle"));
    // By the shortcut a row has
    search(&mut h, cx, w, &view, "ctrl+alt");
    assert!(shows(&mut h, cx, w, "key-resync") && !shows(&mut h, cx, w, "key-mic_mute"));
    // By a heading: all of its rows
    search(&mut h, cx, w, &view, "noise control");
    assert!(shows(&mut h, cx, w, "key-noise_cycle") && shows(&mut h, cx, w, "key-noise_off"));
    assert!(!shows(&mut h, cx, w, "key-resync"));
    // Where the system records a key press
    if cfg!(windows) {
        click(&mut h, cx, w, "key-noise_cycle");
        h.key(cx, w, "ctrl-alt-n");
        assert_eq!(saved_keys(&h), json!({"resync": "ctrl+alt+r", "noise_cycle": "ctrl+alt+n"}));
    }
    // Nothing found, then Esc: every row again
    search(&mut h, cx, w, &view, "zzzz");
    assert!(!shows(&mut h, cx, w, "key-resync") && !shows(&mut h, cx, w, "key-noise_cycle"));
    h.on(cx, w, |window, cx| window.press("escape", cx));
    assert!(shows(&mut h, cx, w, "key-resync") && shows(&mut h, cx, w, "key-mic_mute"));
}

/// The press comes from the test, not the keyboard: no VK_NUMPAD* key is
/// held, so a digit is the one above the letters and a "+" no key at all
/// (the numpad's own keys: shortcut_keys' tests)
// Keys as Windows has them; macOS' are tested in mac_keys.rs
#[cfg(windows)]
#[gpui_kit::test]
fn a_digit_from_the_main_keyboard_stays_a_digit(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({"resync": "ctrl+alt+num1"}));
    click(&mut h, cx, w, "key-mic_mute");
    h.key(cx, w, "ctrl-alt-+");
    h.key(cx, w, "ctrl-alt--");
    assert_eq!(recording(&view, cx), Some(RecordTarget::Hotkey(HotkeyAction::MicMute)));
    h.key(cx, w, "ctrl-alt-1");
    assert_eq!(recording(&view, cx), None);
    assert_eq!(saved_keys(&h), json!({"resync": "ctrl+alt+num1", "mic_mute": "ctrl+alt+1"}));
}

#[gpui_kit::test]
fn esc_leaves_the_shortcut_as_it_was(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({"mic_mute": "ctrl+alt+m"}));
    click(&mut h, cx, w, "key-mic_mute");
    h.key(cx, w, "escape");
    assert_eq!(recording(&view, cx), None);
    assert!(h.calls("settings.set").is_empty());
    // A second click on the row that records stops it too
    click(&mut h, cx, w, "key-mic_mute");
    click(&mut h, cx, w, "key-mic_mute");
    assert_eq!(recording(&view, cx), None);
}

#[gpui_kit::test]
fn the_remove_button_clears_the_row(cx: &mut TestAppContext) {
    let (mut h, w, _view) = open(cx, json!({"resync": "ctrl+alt+r", "noise_adaptive": "win+alt+3"}));
    click(&mut h, cx, w, "key-clear-noise_adaptive");
    assert_eq!(saved_keys(&h), json!({"resync": "ctrl+alt+r"}));
}

#[gpui_kit::test]
fn another_tab_ends_the_recording(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({}));
    click(&mut h, cx, w, "key-resync");
    assert_eq!(recording(&view, cx), Some(RecordTarget::Hotkey(HotkeyAction::Resync)));
    select(&mut h, cx, &view, Tab::General);
    assert_eq!(recording(&view, cx), None);
}

#[gpui_kit::test]
fn island_hotkey_records_and_clears(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["settings"]["island_enabled"] = json!(true);
    let mut h = Harness::start(cx, s);
    let (w, view) = h.open_sized(cx, (1000., 2400.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
    h.settle(cx);
    click(&mut h, cx, w, "island-summon-key");
    assert_eq!(recording(&view, cx), Some(RecordTarget::Island));
    h.key(cx, w, "ctrl-alt-k");
    assert_eq!(recording(&view, cx), None);
    let saved = h.calls("settings.set").last().map(|p| p["settings"]["island_hotkey"].clone()).unwrap();
    assert_eq!(saved, json!("ctrl+alt+k"));
    click(&mut h, cx, w, "island-summon-key-clear");
    let cleared = h.calls("settings.set").last().map(|p| p["settings"]["island_hotkey"].clone()).unwrap();
    assert_eq!(cleared, json!(""));
}

#[gpui_kit::test]
fn the_update_notice_opens_the_updates_tab(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, snapshot());
    let (_, view) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
    h.settle(cx);
    assert_eq!(tab(&view, cx), Tab::General);
    // Asked for while Settings shows
    cx.update(app::update_settings);
    h.settle(cx);
    assert_eq!(tab(&view, cx), Tab::Updates);
}

#[gpui_kit::test]
fn the_update_notice_opens_the_updates_tab_of_a_new_settings(cx: &mut TestAppContext) {
    let mut h = Harness::start(cx, snapshot());
    cx.update(app::update_settings);
    let (_, view) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
    h.settle(cx);
    assert_eq!(tab(&view, cx), Tab::Updates);
}

/// Without a check for updates there is no Updates tab, not even when
/// something asks for it
#[gpui_kit::test]
fn a_system_without_an_update_check_shows_no_updates(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({}));
    let rows = ["check-update", "check-updates", "include-prereleases"];
    const NO_CHECK: Offers = Offers { update_check: false, ..Offers::PORTABLE };
    for (offers, there) in [(Offers::WINDOWS, true), (Offers::PORTABLE, true), (NO_CHECK, false)] {
        cx.update(|cx| host::set_offers(offers, cx));
        select(&mut h, cx, &view, Tab::General);
        assert_eq!(Tab::Updates.offered(&offers), there);
        cx.update(app::update_settings);
        h.settle(cx);
        assert_eq!(tab(&view, cx), if there { Tab::Updates } else { Tab::General });
        for id in rows {
            assert_eq!(shows(&mut h, cx, w, id), there, "{id}");
        }
    }
    assert!(h.calls("app.check_update").is_empty());
}

/// Where the app does not install an update, the release's page is the way:
/// to download it or, without a file for the system, to build it
#[gpui_kit::test]
fn an_update_the_app_does_not_install_leads_to_its_page(cx: &mut TestAppContext) {
    let mut s = snapshot();
    s["update"]["available"] = json!({
        "version": "9.0.0", "url": "https://example.com", "prerelease": false, "manifest_url": ""
    });
    for (offers, has_build, button, from_source) in [
        (Offers::WINDOWS, true, "ui.settings.open_download", false),
        // A core from before `has_build`
        (Offers::WINDOWS, false, "ui.settings.open_download", false),
        (Offers::PORTABLE, true, "ui.settings.open_download", false),
        (Offers::PORTABLE, false, "ui.update.open_releases", true),
    ] {
        s["update"]["available"]["has_build"] = has_build.into();
        let mut h = Harness::start(cx, s.clone());
        cx.update(|cx| host::set_offers(offers, cx));
        // An installed copy on Windows
        cx.update(|cx| host::state(cx).update(cx, |s, _| s.update = UpdatePhase::Idle));
        let (w, view) = h.open_sized(cx, (1000., 1400.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
        select(&mut h, cx, &view, Tab::Updates);
        assert_eq!(shows(&mut h, cx, w, "install-update"), offers.update_install);
        let label = h.on(cx, w, |window, _| window.find("open-download").label().map(|l| l.to_string()));
        assert_eq!(label, Some(t(button)));
        let u = serde_json::from_value(s["update"]["available"].clone()).unwrap();
        let text = cx.read(|cx| update_text(&u, &UpdatePhase::Idle, cx));
        assert_eq!(text, if from_source { t("ui.update.from_source") } else { String::new() });
    }
}

/// Without a tray, start with the system, notifications and shortcut keys:
/// no row for them
#[gpui_kit::test]
fn a_system_without_a_tray_shows_no_tray_settings(cx: &mut TestAppContext) {
    const NOTHING: Offers = Offers { autostart: false, notifications: false, ..Offers::PORTABLE };
    let (mut h, w, view) = open(cx, json!({}));
    let rows =
        ["start-with-windows", "start-minimized", "minimize-to-tray", "flyout-from", "notify-connected", "battery-low"];
    for (offers, there) in [(Offers::WINDOWS, true), (NOTHING, false)] {
        cx.update(|cx| host::set_offers(offers, cx));
        select(&mut h, cx, &view, Tab::Advanced);
        select(&mut h, cx, &view, Tab::General);
        for id in rows {
            assert_eq!(shows(&mut h, cx, w, id), there, "{id}");
        }
        assert!(shows(&mut h, cx, w, "language"));
    }
}

/// macOS, and a Linux desktop without a tray: the window opens at sign-in, as
/// nothing else could show
#[gpui_kit::test]
fn a_start_at_sign_in_without_a_tray_has_no_start_in_the_tray(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({}));
    cx.update(|cx| host::set_offers(Offers { autostart: true, ..Offers::PORTABLE }, cx));
    select(&mut h, cx, &view, Tab::General);
    assert!(!shows(&mut h, cx, w, "start-minimized"));
    click(&mut h, cx, w, "start-with-windows");
    let saved = h.calls("settings.set").last().map(|p| p["settings"]["start_with_windows"].clone());
    assert_eq!(saved, Some(json!(true)));
}

/// Linux has notifications without a tray: only their rows show
#[gpui_kit::test]
fn notifications_need_no_tray(cx: &mut TestAppContext) {
    let (mut h, w, view) = open(cx, json!({}));
    cx.update(|cx| host::set_offers(Offers { notifications: true, ..Offers::PORTABLE }, cx));
    select(&mut h, cx, &view, Tab::Advanced);
    select(&mut h, cx, &view, Tab::General);
    for (id, there) in [("notify-connected", true), ("battery-low", true), ("minimize-to-tray", false)] {
        assert_eq!(shows(&mut h, cx, w, id), there, "{id}");
    }
    const { assert!(Offers::WINDOWS.notifications) };
    assert_eq!(Offers::PORTABLE.notifications, cfg!(target_os = "linux"));
}

/// Linux: the shortcut keys come and go with the desktop's, which the core
/// tells of. A key that the desktop put elsewhere shows as it is there.
#[gpui_kit::test]
fn the_shortcut_keys_follow_the_desktops(cx: &mut TestAppContext) {
    const LINUX: Offers = Offers { desktop_tray: true, desktop_keys: true, ..Offers::PORTABLE };
    let (mut h, w, view) = open(cx, json!({ "resync": "ctrl+f9" }));
    cx.update(|cx| host::set_offers(LINUX, cx));
    for keys in [json!(null), json!({}), json!({ "resync": "Meta+R" })] {
        let there = !keys.is_null();
        h.edit(cx, |s| {
            s["tray"] = true.into();
            s["desktop_keys"] = keys;
        });
        assert_eq!(cx.read(|cx| host::offers(cx).shortcut_keys), there);
        select(&mut h, cx, &view, Tab::Shortcuts);
        assert_eq!(shows(&mut h, cx, w, "key-resync"), there);
        // It opens the tray window of Windows
        assert!(!shows(&mut h, cx, w, "key-open_flyout"));
    }
    assert_eq!(Offers::PORTABLE.desktop_keys, cfg!(target_os = "linux"));
}

/// Linux: the settings about the tray come and go with the desktop's tray,
/// which the core tells of. No flyout, and no text that names Windows.
#[gpui_kit::test]
fn the_tray_settings_follow_the_desktops_tray(cx: &mut TestAppContext) {
    const LINUX: Offers = Offers { desktop_tray: true, autostart: true, ..Offers::PORTABLE };
    let (mut h, w, view) = open(cx, json!({}));
    cx.update(|cx| host::set_offers(LINUX, cx));
    select(&mut h, cx, &view, Tab::General);
    for tray in [false, true, false] {
        h.edit(cx, |s| s["tray"] = tray.into());
        for id in ["start-minimized", "minimize-to-tray"] {
            assert_eq!(shows(&mut h, cx, w, id), tray, "{id}");
        }
        assert!(shows(&mut h, cx, w, "start-with-windows"));
        assert!(!shows(&mut h, cx, w, "flyout-from"));
        assert_eq!(cx.read(host::offers).tray, tray);
        assert!(!cx.read(host::offers).developer_switch("dev-feature-tray-battery"));
    }
    assert_eq!(Offers::PORTABLE.autostart, cfg!(any(target_os = "linux", target_os = "macos")));
    assert_eq!(Offers::PORTABLE.desktop_tray, cfg!(target_os = "linux"));
}
