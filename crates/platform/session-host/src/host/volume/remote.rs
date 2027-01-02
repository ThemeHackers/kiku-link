//! [`VolumeHost`] through the session agent: what the core holds and
//! watches there ([`Mirror`]), and an output's volume as the agent reports
//! it ([`RemoteVolume`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use audio_capture::MixerApp;

use super::{
    Event, GROUP, Inner, Level, MUTE_KEY, OP_TIMEOUT, OutputVolume, Request, SetVolumeReply, VolumeHost, lock,
};
use crate::hub::{AgentInfo, Hub};
use crate::wire::{decode, decode_reply, to_body};
use crate::{HostError, RemoteHost};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    /// Held muted by the agent
    Muted,
    /// To be unmuted (the agent did not confirm yet)
    Unmuted,
}

/// What the core holds and watches in the agent, and what the agent last
/// reported (each value with the agent generation that reported it)
#[derive(Debug, Default)]
struct Mirror {
    default_watched: bool,
    default: Option<(u64, Option<String>)>,
    /// Watch -> device
    watches: HashMap<u64, String>,
    levels: HashMap<String, (u64, Level)>,
    holds: HashMap<String, Want>,
}

impl Mirror {
    /// A reading of `generation`: newer than what is kept, or from a newer
    /// agent
    fn level(&mut self, generation: u64, device: &str, level: Level) {
        match self.levels.get_mut(device) {
            Some((g, l)) if *g == generation && l.seq >= level.seq => {}
            Some(entry) => *entry = (generation, level),
            None => {
                self.levels.insert(device.to_string(), (generation, level));
            }
        }
    }

    /// An event of the agent of `generation`; true for a mute key of a
    /// held output
    fn event(&mut self, generation: u64, event: &Event) -> bool {
        match event {
            Event::Ready => false,
            Event::Default { device } => {
                if self.default_watched {
                    self.default = Some((generation, device.clone()));
                }
                false
            }
            Event::Level { device, level } => {
                if self.watches.values().any(|d| d == device) {
                    self.level(generation, device, *level);
                }
                false
            }
            Event::MuteKey { device, .. } => self.holds.get(device) == Some(&Want::Muted),
        }
    }

    /// The reply to [`Request::WatchDefault`]; the default output as known
    /// now. The agent reads it before it sends the first event, but the
    /// hub's thread may take that event in before the asking thread has the
    /// reply: an event of the same agent is always the newer one.
    fn default_answered(&mut self, generation: u64, device: Option<String>) -> Option<String> {
        match &self.default {
            Some((g, newer)) if *g == generation => newer.clone(),
            _ => {
                self.default = Some((generation, device.clone()));
                device
            }
        }
    }

    fn current_level(&self, generation: u64, device: &str) -> Option<Level> {
        self.levels.get(device).filter(|(g, _)| *g == generation).map(|(_, l)| *l)
    }
}

static MIRROR: LazyLock<Mutex<Mirror>> = LazyLock::new(|| Mutex::new(Mirror::default()));
/// The hub whose agents get [`MIRROR`]
static ATTACHED: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);

/// A request that waits at most [`OP_TIMEOUT`], and not at all while no
/// agent is connected; also says which agent answered
fn quick<T: serde::de::DeserializeOwned>(hub: &Hub, request: &Request) -> Result<(T, AgentInfo), HostError> {
    if hub.agent().is_none() {
        return Err(HostError::NoAgent);
    }
    let timeout = OP_TIMEOUT.min(hub.request_timeout());
    let (body, agent) = hub.request_on(GROUP, to_body(request), timeout)?;
    Ok((decode_reply(body)?, agent))
}

fn generation(hub: &Hub) -> Option<u64> {
    hub.agent().map(|a| a.generation)
}

/// Gives the mirror to each new agent of `hub` and takes in the agent's
/// events (once per hub; a new hub starts with an empty mirror)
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
            let spawned = std::thread::Builder::new().name("volume-resync".into()).spawn(move || {
                if let Some(hub) = weak.upgrade() {
                    resync(&hub);
                }
            });
            if let Err(e) = spawned {
                tracing::warn!("volume: not given to the new session agent: {e}");
            }
            return;
        }
        let Some(generation) = generation(&hub) else { return };
        let key = lock(&MIRROR).event(generation, &event);
        if let (true, Event::MuteKey { volume_changed, .. }) = (key, &event) {
            let f = lock(&MUTE_KEY).clone();
            if let Some(f) = f {
                f(*volume_changed);
            }
        }
    });
}

/// A new agent: the held mutes, the unmutes not confirmed, the default
/// watch and the watches again
fn resync(hub: &Hub) {
    let (holds, default, watches) = {
        let m = lock(&MIRROR);
        let holds: Vec<(String, Want)> = m.holds.iter().map(|(d, w)| (d.clone(), *w)).collect();
        let watches: Vec<(u64, String)> = m.watches.iter().map(|(w, d)| (*w, d.clone())).collect();
        (holds, m.default_watched, watches)
    };
    if holds.is_empty() && !default && watches.is_empty() {
        return;
    }
    let mut failed = 0;
    for (device, want) in &holds {
        match want {
            Want::Muted => {
                if !quick::<bool>(hub, &Request::HoldMute { device: device.clone() }).is_ok_and(|(m, _)| m) {
                    failed += 1;
                }
            }
            Want::Unmuted => match quick::<bool>(hub, &Request::ReleaseMute { device: device.clone() }) {
                Ok(_) => {
                    let mut m = lock(&MIRROR);
                    if m.holds.get(device) == Some(&Want::Unmuted) {
                        m.holds.remove(device);
                    }
                }
                Err(_) => failed += 1,
            },
        }
    }
    if default {
        match quick::<Option<String>>(hub, &Request::WatchDefault) {
            Ok((d, agent)) => {
                lock(&MIRROR).default_answered(agent.generation, d);
            }
            Err(_) => failed += 1,
        }
    }
    for (watch, device) in &watches {
        match quick::<Level>(hub, &Request::Watch { watch: *watch, device: device.clone() }) {
            Ok((level, agent)) => {
                let mut m = lock(&MIRROR);
                if m.watches.contains_key(watch) {
                    m.level(agent.generation, device, level);
                }
            }
            Err(_) => failed += 1,
        }
    }
    tracing::info!(
        "volume: given to the new session agent ({} mute(s), {} watch(es), default watched: {default}, {failed} failed)",
        holds.len(),
        watches.len()
    );
}

impl VolumeHost for RemoteHost {
    fn volume_default_output(&self) -> Option<String> {
        let hub = self.hub();
        attach(hub);
        let current = generation(hub)?;
        {
            let mut m = lock(&MIRROR);
            if m.default_watched {
                return m.default.as_ref().filter(|(g, _)| *g == current).and_then(|(_, d)| d.clone());
            }
            m.default_watched = true;
        }
        match quick::<Option<String>>(hub, &Request::WatchDefault) {
            Ok((d, agent)) => lock(&MIRROR).default_answered(agent.generation, d),
            Err(e) => {
                // Asked again next time; events until then are not taken,
                // so one taken before is not kept either
                let mut m = lock(&MIRROR);
                m.default_watched = false;
                m.default = None;
                drop(m);
                tracing::debug!("volume: the default output is not watched: {e}");
                None
            }
        }
    }

    fn open_output_volume(&self, device_id: &str) -> Result<OutputVolume, String> {
        let hub = self.hub();
        attach(hub);
        let watch = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
        lock(&MIRROR).watches.insert(watch, device_id.to_string());
        match quick::<Level>(hub, &Request::Watch { watch, device: device_id.to_string() }) {
            Ok((level, agent)) => {
                lock(&MIRROR).level(agent.generation, device_id, level);
                Ok(OutputVolume(Inner::Remote(RemoteVolume { hub: hub.clone(), watch, device: device_id.to_string() })))
            }
            Err(e) => {
                lock(&MIRROR).watches.remove(&watch);
                Err(e.to_string())
            }
        }
    }

    fn mixer_apps(&self) -> Vec<MixerApp> {
        self.call(GROUP, &Request::MixerApps).unwrap_or_else(|e| {
            tracing::warn!("session host: the mixer was not read: {e}");
            Vec::new()
        })
    }

    fn set_mixer_app(&self, key: &str, volume: Option<u8>, muted: Option<bool>) -> bool {
        let request = Request::SetMixerApp { key: key.to_string(), volume, muted };
        self.call(GROUP, &request).unwrap_or_else(|e| {
            tracing::warn!("session host: the mixer was not set: {e}");
            false
        })
    }

    fn host_keeps_mute(&self) -> bool {
        true
    }
}

/// An output's volume watched by the agent
pub(super) struct RemoteVolume {
    hub: Arc<Hub>,
    watch: u64,
    pub(super) device: String,
}

impl std::fmt::Debug for RemoteVolume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteVolume").field("watch", &self.watch).finish()
    }
}

impl RemoteVolume {
    /// What the connected agent last reported; None from an agent before
    pub(super) fn level(&self) -> Option<Level> {
        let generation = generation(&self.hub)?;
        lock(&MIRROR).current_level(generation, &self.device)
    }

    pub(super) fn set_volume(&self, scalar: f32) -> bool {
        match quick::<SetVolumeReply>(&self.hub, &Request::SetVolume { watch: self.watch, volume: scalar }) {
            Ok((reply, agent)) => {
                lock(&MIRROR).level(agent.generation, &self.device, reply.level);
                reply.ok
            }
            Err(e) => {
                tracing::debug!("volume: not set: {e}");
                false
            }
        }
    }

    pub(super) fn show_indicator(&self, up: bool) -> bool {
        self.hub
            .agent()
            .is_some_and(|agent| self.hub.notify(agent.generation, GROUP, to_body(&Request::ShowIndicator { up })))
    }

    pub(super) fn set_muted(&self, muted: bool) -> bool {
        let device = self.device.clone();
        if muted {
            lock(&MIRROR).holds.insert(device.clone(), Want::Muted);
            let held = quick::<bool>(&self.hub, &Request::HoldMute { device: device.clone() }).map(|(m, _)| m);
            if !held.as_ref().is_ok_and(|m| *m) {
                let mut m = lock(&MIRROR);
                if m.holds.get(&device) == Some(&Want::Muted) {
                    m.holds.remove(&device);
                }
            }
            held.unwrap_or_else(|e| {
                tracing::debug!("volume: the mute was not held: {e}");
                false
            })
        } else {
            lock(&MIRROR).holds.insert(device.clone(), Want::Unmuted);
            match quick::<bool>(&self.hub, &Request::ReleaseMute { device: device.clone() }) {
                Ok((unmuted, _)) => {
                    let mut m = lock(&MIRROR);
                    if m.holds.get(&device) == Some(&Want::Unmuted) {
                        m.holds.remove(&device);
                    }
                    unmuted
                }
                Err(e) => {
                    // The next agent unmutes it (resync)
                    tracing::debug!("volume: the unmute waits for the next session agent: {e}");
                    false
                }
            }
        }
    }
}

impl Drop for RemoteVolume {
    fn drop(&mut self) {
        lock(&MIRROR).watches.remove(&self.watch);
        if let Some(agent) = self.hub.agent() {
            self.hub.notify(agent.generation, GROUP, to_body(&Request::Unwatch { watch: self.watch }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(seq: u64, volume: f32) -> Level {
        Level { seq, volume: Some(volume), muted: Some(false) }
    }

    #[test]
    fn the_mirror_keeps_the_newest_reading_of_the_current_agent() {
        let mut m = Mirror::default();
        m.watches.insert(1, "spk".into());
        m.level(1, "spk", level(5, 0.5));
        // An older reading (an event overtaken by a reply) is ignored
        assert!(!m.event(1, &Event::Level { device: "spk".into(), level: level(4, 0.2) }));
        assert_eq!(m.current_level(1, "spk").unwrap().volume, Some(0.5));
        m.event(1, &Event::Level { device: "spk".into(), level: level(6, 0.7) });
        assert_eq!(m.current_level(1, "spk").unwrap().volume, Some(0.7));
        // Nothing from the agent before counts for the next one
        assert_eq!(m.current_level(2, "spk"), None);
        // A new agent starts counting anew
        m.event(2, &Event::Level { device: "spk".into(), level: level(1, 0.3) });
        assert_eq!(m.current_level(2, "spk").unwrap().volume, Some(0.3));
        // Devices nobody watches are not kept
        m.event(2, &Event::Level { device: "other".into(), level: level(9, 0.1) });
        assert_eq!(m.current_level(2, "other"), None);
    }

    #[test]
    fn mute_keys_count_only_for_held_outputs() {
        let mut m = Mirror::default();
        let key = Event::MuteKey { device: "spk".into(), volume_changed: false };
        assert!(!m.event(1, &key));
        m.holds.insert("spk".into(), Want::Muted);
        assert!(m.event(1, &key));
        // Let go of (an unmute on its way): a late key is not taken
        m.holds.insert("spk".into(), Want::Unmuted);
        assert!(!m.event(1, &key));
    }

    #[test]
    fn the_default_is_kept_only_while_watched() {
        let mut m = Mirror::default();
        m.event(1, &Event::Default { device: Some("a".into()) });
        assert_eq!(m.default, None);
        m.default_watched = true;
        m.event(1, &Event::Default { device: Some("b".into()) });
        assert_eq!(m.default, Some((1, Some("b".into()))));
    }

    #[test]
    fn a_default_change_that_overtakes_its_reply_is_kept() {
        let mut m = Mirror { default_watched: true, ..Mirror::default() };
        m.event(1, &Event::Default { device: Some("new".into()) });
        assert_eq!(m.default_answered(1, Some("old".into())).as_deref(), Some("new"));
        // The next agent's reply is newer than the last one's events
        assert_eq!(m.default_answered(2, Some("newest".into())).as_deref(), Some("newest"));
        assert_eq!(m.default, Some((2, Some("newest".into()))));
    }
}
