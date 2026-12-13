//! kikulink-island.exe: the KikuLink Island overlay process. It shows the
//! stream's state and values in a small frameless pill on the desktop and
//! nothing else: no main window, no tray icon. The window process
//! (kikulink.exe) starts it while the island is on in Settings; it runs
//! detached from that process — its life follows its own connection to
//! the core (it ends when the core says goodbye), so it outlives a closed
//! or quit window and the next launch adopts it. One island runs per
//! session (a single-instance mutex); a launch that finds one already
//! running ends at once. It keeps no state of its own beyond the window:
//! the snapshot comes from kikulink-core.exe (a second client of its
//! pipe, next to the window process' own connection) and the place it was
//! dragged to goes back there through the same settings.
//!
//! It is a process of the signed-in user's session, deliberately not a
//! Windows service: a service runs in session 0 and cannot draw on the
//! interactive desktop.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "island-shot")]
mod shot;
mod state;
mod theme;
mod view;
mod window;

use gpui_kit::{AsyncApp, QuitMode};
use ipc::ServerMessage;
use ui_host::HostEvent;
use win_sys::single_instance::SingleInstance;

fn main() {
    #[cfg(feature = "island-shot")]
    if shot::wanted() {
        shot::run();
        std::process::exit(shot::exit_code());
    }

    ui_host::logging::set_old_app_check();
    let log = ui_host::logging::init();
    // One island per session (per install identifier, so a development
    // build runs beside the installed app, as the window process does)
    let mutex_name = format!("{}-island-sim", ui_host::single_instance::identifier());
    let instance = match SingleInstance::acquire(&mutex_name) {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            tracing::info!("[island] another island already runs");
            return;
        }
        Err(e) => {
            tracing::warn!("[island] cannot take the single-instance mutex: {e}");
            return;
        }
    };
    tracing::info!("kikulink-island {} starting", env!("CARGO_PKG_VERSION"));

    let (host, mut events) = ui_host::start();
    gpui_kit::application().with_quit_mode(QuitMode::Explicit).run(move |cx| {
        // The island window is a tool window (no taskbar button), but keep
        // the installed app's identity so a development build groups apart
        cx.set_app_identity(&ui_host::single_instance::identifier(), "KikuLink Island");
        gpui_kit::init(cx);
        theme::register_fonts(cx);
        state::init(host, cx);
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Some(event) = events.recv().await {
                cx.update(|cx| match event {
                    HostEvent::Message(value) => match serde_json::from_value::<ServerMessage>(value) {
                        Ok(message) => state::on_message(message, cx),
                        Err(e) => tracing::debug!("[island] a message of the core was not read: {e}"),
                    },
                    // The core connection ended (the app is quitting): the
                    // island ends with it instead of outliving it
                    HostEvent::Exit => cx.quit(),
                    _ => {}
                });
            }
        })
        .detach();
    });

    tracing::info!("[island] exiting");
    drop(instance);
    drop(log);
}
