//! The core's notifications on macOS (Event::Notification): the window's
//! process shows them. It is the application macOS knows, and the core has
//! no bundle of its own. When the user is asked is in notices.rs.
//!
//! Not run on a Mac yet.

use gpui_kit::{App, AsyncApp, Global};
use mac_sys::notifications::{Center, Notification, Permission as Told};
use tokio::sync::mpsc;

use crate::notices::{Due, Permission, Step, page};
use crate::{host, windows};

/// From the system's threads
enum Heard {
    Permission(Told),
    Answered(bool),
    Clicked(Option<String>),
}

struct Shown {
    center: Center,
    heard: mpsc::UnboundedSender<Heard>,
    due: Due,
    permission: Option<Told>,
}

impl Global for Shown {}

/// Notifications can be shown from now on. A program outside of an
/// application bundle has none, and the settings do not offer them.
pub fn install(cx: &mut App) {
    let (heard, mut hear) = mpsc::unbounded_channel();
    let clicked = heard.clone();
    let center = Center::new(move |page| {
        let _ = clicked.send(Heard::Clicked(page));
    });
    let Some(center) = center else {
        return tracing::info!("notifications: none, the program is in no application bundle");
    };
    cx.set_global(Shown { center, heard, due: Due::default(), permission: None });
    refresh(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(heard) = hear.recv().await {
            cx.update(|cx| on_heard(heard, cx));
        }
    })
    .detach();
}

/// Asks macOS what the permission is now, which the user can change in
/// System Settings; the settings offer notifications accordingly
pub fn refresh(cx: &App) {
    let Some(shown) = cx.try_global::<Shown>() else { return };
    let heard = shown.heard.clone();
    shown.center.permission(move |p| {
        let _ = heard.send(Heard::Permission(p));
    });
}

/// The core has something to tell
pub fn show(n: ipc::Notification, cx: &mut App) {
    if cx.has_global::<Shown>() {
        cx.global_mut::<Shown>().due.add(n);
        refresh(cx);
    }
}

fn on_heard(heard: Heard, cx: &mut App) {
    match heard {
        Heard::Permission(told) => {
            follow(told, cx);
            let step = cx.global_mut::<Shown>().due.told(match told {
                Told::NotAsked => Permission::NotAsked,
                Told::Denied => Permission::Denied,
                Told::Allowed => Permission::Allowed,
            });
            run(step, cx);
        }
        Heard::Answered(allowed) => {
            follow(if allowed { Told::Allowed } else { Told::Denied }, cx);
            let step = cx.global_mut::<Shown>().due.answered(allowed);
            run(step, cx);
        }
        Heard::Clicked(url) => match page(url.as_deref()) {
            Some(url) => host::open_url(url, cx),
            None => windows::show_main(None, true, cx),
        },
    }
}

/// Where the user denied them, the settings offer no notifications
fn follow(told: Told, cx: &mut App) {
    let shown = cx.global_mut::<Shown>();
    if shown.permission.replace(told) == Some(told) {
        return;
    }
    tracing::info!("notifications: {told:?}");
    let mut offers = host::offers(cx);
    offers.notifications = told != Told::Denied;
    host::set_offers(offers, cx);
    cx.refresh_windows();
}

fn run(step: Step, cx: &App) {
    let shown = cx.global::<Shown>();
    match step {
        Step::Nothing => {}
        Step::Ask => {
            let heard = shown.heard.clone();
            shown.center.ask(move |allowed| {
                let _ = heard.send(Heard::Answered(allowed));
            });
        }
        Step::Show(notices) => {
            for n in notices {
                let n = Notification { title: n.title, text: n.text, page: n.url };
                shown.center.show(&n, |result| {
                    if let Err(e) = result {
                        tracing::warn!("notification: {e}");
                    }
                });
            }
        }
    }
}
