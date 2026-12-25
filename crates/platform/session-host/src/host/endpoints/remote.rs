//! [`EndpointsHost`] through the session agent, which watches and sends the
//! changes as events.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use audio_capture::AudioApp;

use super::{App, Changed, EndpointsHost, EndpointsWatch, Event, GROUP, Msg, Request, stopper};
use crate::RemoteHost;
use crate::hub::Hub;
use crate::wire::{decode, to_body};

/// How long the watch's start waits for the agent; without one, the next
/// agent starts it
const WATCH_TIMEOUT: Duration = Duration::from_secs(3);

/// Asks the agent to watch; false if it did not get there
fn watch_through(hub: &Hub) -> bool {
    match hub.request_on(GROUP, to_body(&Request::Watch), WATCH_TIMEOUT) {
        Ok(_) => true,
        Err(e) => {
            tracing::info!("audio endpoints: not watched yet ({e}), again when a session agent connects");
            false
        }
    }
}

impl EndpointsHost for RemoteHost {
    fn watch_endpoints(&self, changed: Changed) -> Result<EndpointsWatch, String> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let active = Arc::new(AtomicBool::new(true));
        let weak = Arc::downgrade(&self.hub);
        let (on, signal) = (active.clone(), tx.clone());
        // On the hub's thread: never blocks
        self.hub.on_event(GROUP, move |body| {
            if !on.load(Ordering::Acquire) {
                return;
            }
            match decode::<Event>(body) {
                Ok(Event::Changed) => {
                    let _ = signal.send(Msg::Changed);
                }
                Ok(Event::Ready) => {
                    let (weak, signal) = (weak.clone(), signal.clone());
                    let spawned = std::thread::Builder::new().name("audio-endpoints-sync".into()).spawn(move || {
                        if let Some(hub) = weak.upgrade()
                            && watch_through(&hub)
                        {
                            tracing::debug!("audio endpoints: watched by the new session agent");
                        }
                        // A change may have come while no agent watched
                        let _ = signal.send(Msg::Changed);
                    });
                    if let Err(e) = spawned {
                        tracing::warn!("audio endpoints: not watched by the new session agent: {e}");
                    }
                }
                Err(_) => tracing::debug!("audio endpoints: an event not understood"),
            }
        });
        let thread = std::thread::Builder::new()
            .name("audio-endpoints-events".into())
            .spawn(move || {
                while let Ok(Msg::Changed) = rx.recv() {
                    changed();
                }
            })
            .map_err(|e| e.to_string())?;
        watch_through(&self.hub);
        let hub = self.hub.clone();
        let stop = stopper(tx, thread);
        Ok(EndpointsWatch {
            stop: Some(Box::new(move || {
                active.store(false, Ordering::Release);
                stop();
                if let Some(agent) = hub.agent() {
                    hub.notify(agent.generation, GROUP, to_body(&Request::Unwatch));
                }
            })),
        })
    }

    fn audio_apps(&self) -> Vec<AudioApp> {
        let me = std::process::id();
        match self.call::<Vec<App>>(GROUP, &Request::AudioApps) {
            Ok(list) => list.into_iter().filter(|a| a.process_id != me).map(AudioApp::from).collect(),
            Err(e) => {
                tracing::warn!("session host: audio apps not listed: {e}");
                Vec::new()
            }
        }
    }
}
