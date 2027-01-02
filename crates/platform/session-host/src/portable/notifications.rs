//! The core's balloons on Linux, as notifications of the desktop
//! ([`linux_sys::notifications`]).
//!
//! A thread shows them, so the core never waits for the desktop. The log does
//! not have what they say. Not yet seen on a real desktop.

use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};

use linux_sys::notifications::{Notification, Notifier};
use linux_sys::thread_priority::Refusal;

use crate::shell::BalloonModel;

/// False: there is no thread to show it. A desktop that shows no
/// notifications is only known later, and is logged.
pub(crate) fn show(balloon: &BalloonModel) -> bool {
    static BALLOONS: OnceLock<Option<Sender<Notification>>> = OnceLock::new();
    let start = || {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("balloons".into()).spawn(move || show_all(&rx));
        thread.map_err(|e| tracing::warn!("notifications: cannot start the thread: {e}")).ok().map(|_| tx)
    };
    let notification = Notification {
        title: balloon.title.clone(),
        text: balloon.text.clone(),
        page: balloon.url.clone().filter(|url| is_web_page(url)),
    };
    BALLOONS.get_or_init(start).as_ref().is_some_and(|b| b.send(notification).is_ok())
}

fn show_all(balloons: &Receiver<Notification>) {
    // Kept for the clicks on what it showed
    let mut desktop: Option<Notifier> = None;
    while let Ok(notification) = balloons.recv() {
        match show_one(&mut desktop, &notification) {
            Ok(()) => tracing::info!("notification: shown"),
            Err(why) => tracing::info!("notification: not shown: {why}"),
        }
    }
}

fn show_one(desktop: &mut Option<Notifier>, notification: &Notification) -> Result<(), Refusal> {
    // The session's bus went away
    if desktop.as_ref().is_some_and(Notifier::ended) {
        *desktop = None;
    }
    let notifier = match desktop {
        Some(notifier) => notifier,
        None => desktop.insert(Notifier::new(open)?),
    };
    notifier.show(notification)
}

/// Nothing else is opened by a click
fn is_web_page(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Does not wait: xdg-open can run for as long as the browser
fn open(page: &str) {
    let mut opener = Command::new("xdg-open");
    opener.arg(page).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let run = move || match opener.status() {
        Ok(status) if status.success() => tracing::info!("notification: clicked, its page opens"),
        Ok(status) => tracing::warn!("notification: xdg-open: {status}"),
        Err(e) => tracing::warn!("notification: xdg-open: {}", e.kind()),
    };
    if let Err(e) = std::thread::Builder::new().name("open-page".into()).spawn(run) {
        tracing::warn!("notification: cannot start the thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::is_web_page;

    #[test]
    fn a_click_opens_web_pages_only() {
        assert!(is_web_page("https://github.com/x"));
        for other in ["file:///etc/passwd", "/usr/bin/true", "--help", ""] {
            assert!(!is_web_page(other), "{other}");
        }
    }
}
