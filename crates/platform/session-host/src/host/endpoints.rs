//! Group `endpoints`: the system's audio endpoints changing (one came, went,
//! or a default device changed), and the apps that have an
//! audio session (the Application source's list).
//!
//! The watch runs where the endpoints are: in this process
//! ([`LocalHost`]) or in the agent, which sends each change as an
//! [`Event::Changed`]. A new agent says [`Event::Ready`]: the core watches
//! through it again and takes it as a change (one may have come while no
//! agent watched).

#[cfg(any(windows, target_os = "macos"))]
use std::sync::mpsc;
#[cfg(any(windows, target_os = "macos"))]
use std::thread::JoinHandle;

use audio_capture::AudioApp;
use serde::{Deserialize, Serialize};

use crate::{LocalHost, system};

#[cfg(windows)]
mod remote;

pub const GROUP: &str = "endpoints";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Sends [`Event::Changed`] for each change from now on (again: no
    /// second watch). Reply: null
    Watch,
    /// Reply: null
    Unwatch,
    /// Reply: `Vec<App>`
    AudioApps,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// A new connection's handler is up
    Ready,
    /// An endpoint came, went, was enabled or disabled, or a default
    /// device changed
    Changed,
}

/// [`AudioApp`] on the wire
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub process_id: u32,
    pub exe: String,
    pub name: String,
}

impl From<AudioApp> for App {
    fn from(a: AudioApp) -> App {
        App { process_id: a.process_id, exe: a.exe, name: a.name }
    }
}

impl From<App> for AudioApp {
    fn from(a: App) -> AudioApp {
        AudioApp { process_id: a.process_id, exe: a.exe, name: a.name }
    }
}

/// Calls the watch's function until dropped
#[must_use = "the watch ends when this is dropped"]
pub struct EndpointsWatch {
    pub(crate) stop: Option<Box<dyn FnOnce() + Send>>,
}

impl std::fmt::Debug for EndpointsWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EndpointsWatch")
    }
}

impl Drop for EndpointsWatch {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

pub type Changed = Box<dyn Fn() + Send + Sync>;

pub trait EndpointsHost {
    /// Calls `changed` for each change of the system's audio endpoints, on a
    /// thread of its own (it may block; changes meanwhile wait), until the
    /// watch is dropped. One watch per process. Fails where BlueCaster is
    /// not told of such changes.
    fn watch_endpoints(&self, changed: Changed) -> Result<EndpointsWatch, String>;
    /// Apps with an audio session, one per executable, sorted by name
    /// (without this process). Blocks: not for an audio thread.
    fn audio_apps(&self) -> Vec<AudioApp>;
}

/// What a watch's thread is told
#[cfg(any(windows, target_os = "macos"))]
pub(crate) enum Msg {
    Changed,
    Stop,
}

/// Joins `thread` after `tx` said stop
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn stopper(tx: mpsc::Sender<Msg>, thread: JoinHandle<()>) -> Box<dyn FnOnce() + Send> {
    Box::new(move || {
        let _ = tx.send(Msg::Stop);
        let _ = thread.join();
    })
}

impl EndpointsHost for LocalHost {
    fn watch_endpoints(&self, changed: Changed) -> Result<EndpointsWatch, String> {
        system::watch_endpoints(changed)
    }

    fn audio_apps(&self) -> Vec<AudioApp> {
        audio_capture::audio_apps()
    }
}

/// [`EndpointsHost::watch_endpoints`] of this process's host
pub fn watch_endpoints(changed: impl Fn() + Send + Sync + 'static) -> Result<EndpointsWatch, String> {
    EndpointsHost::watch_endpoints(crate::host(), Box::new(changed))
}

/// [`EndpointsHost::audio_apps`] of this process's host
pub fn audio_apps() -> Vec<AudioApp> {
    EndpointsHost::audio_apps(crate::host())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_have_a_stable_shape() {
        assert_eq!(serde_json::to_string(&Request::AudioApps).unwrap(), r#"{"op":"audio_apps"}"#);
        assert_eq!(serde_json::to_string(&Event::Changed).unwrap(), r#"{"kind":"changed"}"#);
        let app = AudioApp { process_id: 4, exe: "a.exe".into(), name: "A (a.exe)".into() };
        assert_eq!(AudioApp::from(App::from(app.clone())), app);
    }

    /// Registers with the system and stops, twice (nothing changes on this
    /// computer)
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_local_watch_starts_and_stops() {
        for _ in 0..2 {
            let watch = LocalHost.watch_endpoints(Box::new(|| {})).unwrap();
            drop(watch);
        }
    }
}
