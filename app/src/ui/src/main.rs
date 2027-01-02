//! kikulink.exe: the KikuLink window process. It shows the state of
//! kikulink-core.exe and sends it the user's requests; the core keeps
//! streaming when this process ends.
//!
//! Arguments: `--flyout` opens the tray flyout instead of the main window
//! (the core starts the UI this way when the tray icon is clicked);
//! `--quick-settings` opens it above Quick Settings, which just opened.
//! Both open the main window on the other systems, which have no flyout.
//!
//! What needs the operating system is in os/windows/, and has a twin in
//! os/portable/ for the other systems. What only macOS has is in os/macos/.

#![forbid(unsafe_code)]
// No console window in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod app_menu;
mod core;
mod demo;
#[cfg_attr(windows, path = "os/windows/flyout_window.rs")]
#[cfg_attr(not(windows), path = "os/portable/flyout_window.rs")]
mod flyout_window;
mod host;
#[cfg_attr(windows, path = "os/windows/hotkey.rs")]
#[cfg_attr(target_os = "macos", path = "os/macos/hotkey.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "os/portable/hotkey.rs")]
mod hotkey;
mod island_supervisor;
#[cfg(any(target_os = "macos", test))]
mod mac_keys;
#[cfg(any(target_os = "macos", test))]
mod menu_bar;
#[cfg(any(target_os = "macos", test))]
mod notices;
#[cfg(target_os = "macos")]
#[path = "os/macos/notifications.rs"]
mod notifications;
mod offers;
#[cfg(test)]
mod overflow_tests;
mod screens;
mod shell;
#[cfg(feature = "ui-shot")]
mod shot;
#[cfg(all(test, not(windows)))]
#[path = "os/portable/socket_test.rs"]
mod socket_test;
mod speech;
#[cfg(target_os = "macos")]
#[path = "os/macos/status_item.rs"]
mod status_item;
#[cfg_attr(windows, path = "os/windows/system.rs")]
#[cfg_attr(not(windows), path = "os/portable/system.rs")]
mod system;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod thai_segmenter_tests;
mod theme;
mod ui;
mod ui_state;
#[cfg(not(windows))]
#[path = "os/portable/voice.rs"]
mod voice;
mod windows;

use std::sync::Arc;

use gpui_kit::{App, AppContext as _, AsyncApp, KeyBinding, QuitMode, actions};
use ipc::ServerMessage;
use os_api::Names as _;
use ui_host::HostEvent;
use ui_host::single_instance::{self, Asked, Instance, Launch, Token};

use crate::app::RouteName;
use crate::core::{Core, Transport};

actions!(kikulink, [OpenDiagnostics]);

fn main() {
    #[cfg(not(windows))]
    if !system::has_display() {
        eprintln!(
            "KikuLink's window needs a Wayland or X11 display. To use KikuLink without a window, run kikulink-core."
        );
        std::process::exit(1);
    }
    // The settings folder of 2.0.x is moved by whichever process comes
    // first, but not under a 2.0.x core or v1 that still writes to it (the
    // core stops them and moves it then)
    ui_host::logging::set_old_app_check();
    let log = ui_host::logging::init();
    let launch = Launch::from_args(std::env::args().skip(1));
    let demo = demo::from_env();
    #[cfg(feature = "ui-shot")]
    if shot::wanted() && demo.is_none() {
        eprintln!("ui-shot: KIKULINK_UI_SHOT needs a demo state (KIKULINK_UI_DEMO)");
        std::process::exit(2);
    }
    // A second launch (from the tray or the Start menu) only forwards its
    // arguments to the first and ends before anything else starts
    let mut primary = None;
    if demo.is_none() {
        let asked = Asked { launch, token: Token::of_this_launch() };
        match single_instance::acquire_with(&single_instance::identifier(), &asked) {
            Instance::Secondary => return,
            Instance::Primary(p) => primary = Some(p),
        }
    }
    tracing::info!("kikulink {} starting ({launch:?})", host::VERSION);
    #[cfg(windows)]
    if primary.is_some() {
        ui_host::webview_data::remove_in_background(ui_host::webview_data::LEGACY_IDENTIFIER);
    }
    // <computer> in the masked log, copies and reports
    ui_model::format::know_computers(os_host::HostOs {}.computer_names());
    let launches = primary.as_mut().and_then(|p| p.launches());

    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets).with_quit_mode(QuitMode::Explicit);
    // A click on the Dock icon while no window is open
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| windows::show_main(None, true, cx));
    app.run(move |cx| {
        // The AppUserModelID of the installer's shortcuts, before any window:
        // the taskbar groups the windows under the pinned shortcut
        cx.set_app_identity(&single_instance::identifier(), "KikuLink");
        gpui_kit::init(cx);
        theme::register_fonts(cx);
        let (transport, backend, events): (Arc<dyn Transport>, _, _) = match demo {
            Some((demo, events)) => (demo, None, Some(events)),
            None => {
                let (backend, events) = ui_host::start();
                (Arc::new(host::Connection(backend.clone())), Some(backend), Some(events))
            }
        };
        let status = transport.status();
        let core = cx.new(|_| Core::new(transport));
        app::init(core.clone(), cx);
        host::init(backend, cx);
        theme::apply_appearance(theme::Appearance::default(), cx);
        core.update(cx, |core, cx| core.on_status(status, cx));

        if let Some(mut events) = events {
            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Some(event) = events.recv().await {
                    cx.update(|cx| on_host_event(event, cx));
                }
            })
            .detach();
        }
        if let Some(mut launches) = launches {
            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Some(asked) = launches.recv().await {
                    cx.update(|cx| {
                        on_launch(asked.launch, cx);
                        if let Some(token) = asked.token {
                            windows::activate_main(token.as_str(), cx);
                        }
                    });
                }
            })
            .detach();
        }

        bind_shortcuts(cx);
        if host::offers(cx).menu_bar {
            app_menu::install(cx);
        }
        #[cfg(target_os = "macos")]
        {
            status_item::install(cx);
            notifications::install(cx);
            hotkey::install(cx);
        }

        // A picture without a route is one of Home
        if let Some(route) = demo::route().or_else(|| demo::hidden().then(String::new)) {
            // Demo only: "flyout" shows the tray flyout instead of the main window
            if route == "flyout" {
                flyout_window::show(cx);
            } else {
                if route == "setup" {
                    app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx));
                }
                app::navigate(app::parse_route(&route), cx);
                windows::show_main(None, false, cx);
            }
        } else {
            on_launch(launch, cx);
        }
        // Where the application stays in the Dock, only the user ends it
        if !host::offers(cx).menu_bar {
            windows::start_idle_exit(cx);
        }
        #[cfg(feature = "ui-shot")]
        shot::start(cx);
    });

    tracing::info!("kikulink exiting");
    // The island is its own process: stop it with this one (it also ends
    // on its own when the pid it watches goes away, as a backstop)
    island_supervisor::shutdown();
    // Before a relaunch: the next process must become the first one
    drop(primary);
    ui_host::recovery::relaunch_if_due();
    drop(log);
    #[cfg(feature = "ui-shot")]
    std::process::exit(shot::exit_code());
}

/// Ctrl+Shift+D opens the diagnostics (v1's Debug Console shortcut), not
/// while the first-run setup shows
fn bind_shortcuts(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-shift-d", OpenDiagnostics, None)]);
    cx.on_action(|_: &OpenDiagnostics, cx| {
        if !app::state(cx).read(cx).setup_active {
            app::navigate(RouteName::Diagnostics, cx);
        }
    });
}

fn on_host_event(event: HostEvent, cx: &mut App) {
    match event {
        HostEvent::Message(value) => match serde_json::from_value::<ServerMessage>(value) {
            #[cfg(target_os = "macos")]
            Ok(ServerMessage::Event { event, .. }) if matches!(*event, ipc::Event::Notification(_)) => {
                if let ipc::Event::Notification(n) = *event {
                    notifications::show(n, cx);
                }
            }
            Ok(message) => app::core(cx).update(cx, |core, cx| core.on_message(message, cx)),
            // A message of a newer core: a state event among them leaves a
            // gap in the revisions, and the snapshot asked for then has it
            Err(e) => tracing::debug!("a message of the core was not read: {e}"),
        },
        HostEvent::Status(status) => app::core(cx).update(cx, |core, cx| core.on_status(status.into(), cx)),
        HostEvent::UpdatePhase(phase) => host::on_update_phase(phase, cx),
        HostEvent::Exit => {
            app_menu::core_ends(cx);
            cx.quit();
        }
    }
}

/// This launch, or a second one's arguments
fn on_launch(launch: Launch, cx: &mut App) {
    match launch {
        Launch::Main => windows::show_main(None, true, cx),
        Launch::Flyout => flyout_window::toggle(cx),
        Launch::QuickSettings => flyout_window::show_with_quick_settings(cx),
        Launch::Diagnostics => {
            app::navigate(RouteName::Diagnostics, cx);
            windows::show_main(None, true, cx);
        }
        Launch::Screen(name) => {
            app::navigate(app::parse_route(name), cx);
            windows::show_main(None, true, cx);
        }
        Launch::Adapter => windows::show_main(Some(app::parse_route("adapter")), true, cx),
    }
}
