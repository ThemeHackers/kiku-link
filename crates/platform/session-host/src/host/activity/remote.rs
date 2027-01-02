//! [`ActivityHost`] through the session agent: the core's watches there and
//! what the agent last reported ([`Mirror`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::Duration;

use audio_capture::CaptureError;

use super::{ActivityHost, Event, GROUP, OP_TIMEOUT, RecordingWatch, Request, Watch};
use crate::host::devices::capture_error;
use crate::hub::{AgentInfo, Hub};
use crate::wire::{decode, decode_reply, to_body};
use crate::{HostError, RemoteHost};

/// Above this many processes known, the exited ones are forgotten
const PRUNE_ABOVE: usize = 32;

impl Drop for RecordingWatch {
    fn drop(&mut self) {
        if let Watch::Remote { hub, watch, .. } = &self.0 {
            lock(&MIRROR).recordings.remove(watch);
            if let Some(agent) = hub.agent() {
                hub.notify(agent.generation, GROUP, to_body(&Request::Unwatch { watch: *watch }));
            }
        }
    }
}

struct Recording {
    device: String,
    every_ms: u32,
    /// Applications that never count as recording (executable file names)
    ignore: Vec<String>,
    active: Arc<AtomicBool>,
    /// The agent generation whose event set `active` last (0: none)
    heard: u64,
}

impl Recording {
    /// The reply to the watch's request. The agent reads the state for the
    /// reply before it sends the watch's first event, but the hub's thread
    /// may take that event in before the asking thread has the reply: an
    /// event of the same agent is always the newer one.
    fn answered(&self, generation: u64, active: bool) {
        if self.heard != generation {
            self.active.store(active, Ordering::Release);
        }
    }
}

/// The core's watches in the agent, and what the agent last reported
#[derive(Default)]
struct Mirror {
    /// Process -> (the agent generation that knows it, exited)
    processes: HashMap<u32, (u64, bool)>,
    recordings: HashMap<u64, Recording>,
}

impl Mirror {
    fn event(&mut self, generation: u64, event: &Event) {
        match event {
            Event::Ready => {}
            // Also of a process not known yet: the agent reports only what
            // it was asked to watch, and the exit may overtake the reply
            // that says it runs
            Event::Exited { pid } => self.watched(generation, *pid, true),
            Event::Recording { watch, active } => {
                if let Some(r) = self.recordings.get_mut(watch) {
                    r.heard = generation;
                    r.active.store(*active, Ordering::Release);
                }
            }
        }
    }

    /// What is known of a process: Some(exited) once an agent watched it
    fn process(&self, pid: u32) -> Option<bool> {
        self.processes.get(&pid).map(|(_, exited)| *exited)
    }

    /// What the agent said of a process. An exit stays: a reply that says
    /// it runs was read before.
    fn watched(&mut self, generation: u64, pid: u32, exited: bool) {
        let exited = exited || self.process(pid) == Some(true);
        if self.processes.len() >= PRUNE_ABOVE {
            self.processes.retain(|_, (_, exited)| !*exited);
        }
        self.processes.insert(pid, (generation, exited));
    }
}

static MIRROR: LazyLock<Mutex<Mirror>> = LazyLock::new(|| Mutex::new(Mirror::default()));
static ATTACHED: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A request that waits at most [`OP_TIMEOUT`], and not at all while no
/// agent is connected
fn quick<T: serde::de::DeserializeOwned>(hub: &Hub, request: &Request) -> Result<(T, AgentInfo), HostError> {
    if hub.agent().is_none() {
        return Err(HostError::NoAgent);
    }
    let timeout = OP_TIMEOUT.min(hub.request_timeout());
    let (body, agent) = hub.request_on(GROUP, to_body(request), timeout)?;
    Ok((decode_reply(body)?, agent))
}

/// Takes in the agent's events and gives each new agent the watches (once
/// per hub)
fn attach(hub: &Arc<Hub>) {
    let mut attached = lock(&ATTACHED);
    if attached.as_ref().and_then(Weak::upgrade).is_some_and(|h| Arc::ptr_eq(&h, hub)) {
        return;
    }
    *attached = Some(Arc::downgrade(hub));
    *lock(&MIRROR) = Mirror::default();
    let weak = Arc::downgrade(hub);
    // On the hub's thread: no requests here
    hub.on_event(GROUP, move |body| {
        let Ok(event) = decode::<Event>(body) else { return };
        let Some(hub) = weak.upgrade() else { return };
        if event == Event::Ready {
            let weak = weak.clone();
            let spawned = std::thread::Builder::new().name("activity-resync".into()).spawn(move || {
                if let Some(hub) = weak.upgrade() {
                    resync(&hub);
                }
            });
            if let Err(e) = spawned {
                tracing::warn!("activity: not given to the new session agent: {e}");
            }
            return;
        }
        if let Some(agent) = hub.agent() {
            lock(&MIRROR).event(agent.generation, &event);
        }
    });
}

/// A new agent: the processes not exited and the recording watches again
fn resync(hub: &Hub) {
    let (processes, recordings) = {
        let m = lock(&MIRROR);
        let processes: Vec<u32> = m.processes.iter().filter(|(_, (_, exited))| !exited).map(|(p, _)| *p).collect();
        let recordings: Vec<(u64, String, u32, Vec<String>)> =
            m.recordings.iter().map(|(w, r)| (*w, r.device.clone(), r.every_ms, r.ignore.clone())).collect();
        (processes, recordings)
    };
    if processes.is_empty() && recordings.is_empty() {
        return;
    }
    let mut failed = 0;
    for pid in &processes {
        match quick::<bool>(hub, &Request::WatchProcess { pid: *pid }) {
            Ok((exited, agent)) => {
                let mut m = lock(&MIRROR);
                if m.processes.contains_key(pid) {
                    m.watched(agent.generation, *pid, exited);
                }
            }
            Err(_) => failed += 1,
        }
    }
    for (watch, device, every_ms, ignore) in &recordings {
        let request =
            Request::WatchRecording { watch: *watch, device: device.clone(), every_ms: *every_ms, ignore: ignore.clone() };
        match quick::<Option<bool>>(hub, &request) {
            Ok((Some(active), agent)) => {
                if let Some(r) = lock(&MIRROR).recordings.get(watch) {
                    r.answered(agent.generation, active);
                }
            }
            Ok((None, _)) | Err(_) => failed += 1,
        }
    }
    tracing::info!(
        "activity: given to the new session agent ({} process(es), {} recording watch(es), {failed} failed)",
        processes.len(),
        recordings.len()
    );
}

impl ActivityHost for RemoteHost {
    fn find_process(&self, exe: &str) -> Option<u32> {
        quick(self.hub(), &Request::FindProcess { exe: exe.to_string() }).map(|(p, _)| p).unwrap_or_else(|e| {
            tracing::debug!("activity: the process was not looked for: {e}");
            None
        })
    }

    fn process_exited(&self, process_id: u32) -> bool {
        let hub = self.hub();
        attach(hub);
        if let Some(exited) = lock(&MIRROR).process(process_id) {
            // An agent that went: the next gets it again (resync)
            return exited;
        }
        match quick::<bool>(hub, &Request::WatchProcess { pid: process_id }) {
            Ok((exited, agent)) => {
                lock(&MIRROR).watched(agent.generation, process_id, exited);
                exited
            }
            Err(e) => {
                tracing::debug!("activity: the process is not watched: {e}");
                false
            }
        }
    }

    fn mic_capture_active(&self, device_id: &str, ignore: &[String]) -> Result<Option<bool>, CaptureError> {
        quick(self.hub(), &Request::MicCaptureActive { device: device_id.to_string(), ignore: ignore.to_vec() })
            .map(|(a, _)| a)
            .map_err(capture_error)
    }

    fn mic_recorders(&self, device_id: &str) -> Vec<String> {
        quick(self.hub(), &Request::MicRecorders { device: device_id.to_string() }).map(|(r, _)| r).unwrap_or_default()
    }

    fn watch_recording(
        &self,
        device_id: &str,
        every: Duration,
        ignore: &[String],
    ) -> Result<Option<RecordingWatch>, String> {
        let hub = self.hub();
        attach(hub);
        let watch = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
        let every_ms = u32::try_from(every.as_millis()).unwrap_or(u32::MAX).max(1);
        let active = Arc::new(AtomicBool::new(false));
        let recording = Recording {
            device: device_id.to_string(),
            every_ms,
            ignore: ignore.to_vec(),
            active: active.clone(),
            heard: 0,
        };
        lock(&MIRROR).recordings.insert(watch, recording);
        let request =
            Request::WatchRecording { watch, device: device_id.to_string(), every_ms, ignore: ignore.to_vec() };
        let result = quick::<Option<bool>>(hub, &request);
        match result {
            Ok((Some(now), agent)) => {
                if let Some(r) = lock(&MIRROR).recordings.get(&watch) {
                    r.answered(agent.generation, now);
                }
                Ok(Some(RecordingWatch(Watch::Remote { hub: hub.clone(), watch, active })))
            }
            Ok((None, _)) => {
                lock(&MIRROR).recordings.remove(&watch);
                Ok(None)
            }
            Err(e) => {
                lock(&MIRROR).recordings.remove(&watch);
                Err(e.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mirror_follows_the_agents_events() {
        let mut m = Mirror::default();
        assert_eq!(m.process(10), None);
        m.watched(1, 10, false);
        assert_eq!(m.process(10), Some(false));
        m.event(1, &Event::Exited { pid: 10 });
        assert_eq!(m.process(10), Some(true));
        let active = Arc::new(AtomicBool::new(false));
        m.recordings.insert(
            3,
            Recording { device: "d".into(), every_ms: 50, ignore: Vec::new(), active: active.clone(), heard: 0 },
        );
        m.event(1, &Event::Recording { watch: 3, active: true });
        assert!(active.load(Ordering::Acquire));
        m.event(1, &Event::Recording { watch: 4, active: false });
        assert!(active.load(Ordering::Acquire));
    }

    #[test]
    fn an_event_that_overtakes_its_reply_is_kept() {
        let mut m = Mirror::default();
        // The process ended right after the agent answered "runs"
        m.event(1, &Event::Exited { pid: 10 });
        m.watched(1, 10, false);
        assert_eq!(m.process(10), Some(true));
        // Someone began to record right after the agent answered "no"
        let active = Arc::new(AtomicBool::new(false));
        let recording = Recording { device: "d".into(), every_ms: 50, ignore: Vec::new(), active: active.clone(), heard: 0 };
        m.recordings.insert(3, recording);
        m.event(1, &Event::Recording { watch: 3, active: true });
        m.recordings[&3].answered(1, false);
        assert!(active.load(Ordering::Acquire));
        // The next agent's reply is newer than the last one's events
        m.recordings[&3].answered(2, false);
        assert!(!active.load(Ordering::Acquire));
    }

    #[test]
    fn exited_processes_are_pruned() {
        let mut m = Mirror::default();
        for pid in 0..PRUNE_ABOVE as u32 {
            m.watched(1, pid, pid % 2 == 0);
        }
        m.watched(1, 1000, false);
        assert!(m.processes.len() <= PRUNE_ABOVE / 2 + 1);
        assert_eq!(m.process(1), Some(false));
        assert_eq!(m.process(1000), Some(false));
    }

}
