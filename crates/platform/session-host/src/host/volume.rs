//! Group `volume`: an output device's master volume and mute (volume sync,
//! the output mute while streaming), the default output as watched for
//! them, and the per-app Volume Mixer.
//!
//! Volume sync and the output mute tick on the session thread a few times
//! a second. Through the agent nothing of that is a request per tick: the
//! agent watches what the core opened ([`Request::Watch`],
//! [`Request::WatchDefault`]) and sends an event when the volume, the mute
//! or the default output changes; the core reads its copy (remote.rs).
//! Only a change the core makes (a new device, a volume to set, a mute) is
//! a request, and those wait at most [`OP_TIMEOUT`] and not at all while no
//! agent is connected.
//!
//! The output mute is held by the agent: [`OutputVolume::set_muted`]`(true)`
//! asks it to mute the device and keep it muted. The agent watches Windows'
//! mute and volume keys on it itself (every few milliseconds, as the core's
//! own watcher did) and mutes it again, telling the core which key it was
//! ([`on_mute_key`]). When the core goes away (exits or dies) the agent
//! unmutes what it holds. The core keeps the same in its mirror: a new
//! agent gets the held mutes, an unmute the old agent did not get, the
//! watches and the default watch again (its handler says
//! [`Event::Ready`]).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use audio_capture::MixerApp;
use serde::{Deserialize, Serialize};

use crate::{LocalHost, system};

#[cfg(windows)]
mod remote;

pub const GROUP: &str = "volume";

/// How long a change waits for the agent (the session thread waits on it)
pub const OP_TIMEOUT: Duration = Duration::from_secs(2);

/// A watched output's volume and mute. `seq` counts the agent's readings,
/// so an older one never replaces a newer one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub seq: u64,
    /// Master volume scalar 0.0..=1.0; None if it cannot be read
    pub volume: Option<f32>,
    pub muted: Option<bool>,
}

/// The reply to [`Request::SetVolume`]
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SetVolumeReply {
    /// Windows took it
    pub ok: bool,
    /// The level afterwards (the device may have volume steps)
    pub level: Level,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Watches the default output from now on ([`Event::Default`]).
    /// Reply: `Option<String>`, the default output now
    WatchDefault,
    /// Watches an output's volume and mute ([`Event::Level`]). Reply:
    /// [`Level`], or a failure when the device cannot be opened
    Watch { watch: u64, device: String },
    /// Ends a watch (sent without waiting). Reply: null
    Unwatch { watch: u64 },
    /// Sets a watched output's master volume. Reply: [`SetVolumeReply`]
    SetVolume { watch: u64, volume: f32 },
    /// Mutes an output and keeps it muted for the core (Windows' keys
    /// muted again, [`Event::MuteKey`]); unmuted when the core goes away.
    /// Reply: bool, muted now
    HoldMute { device: String },
    /// Lets go of a held mute and unmutes the output. Reply: bool, unmuted
    ReleaseMute { device: String },
    /// Shows Windows' volume indicator with a volume key on the default
    /// output, Volume Up if `up` (`win_sys::volume_indicator::show`; sent
    /// without waiting). Reply: bool, the key went in
    ShowIndicator { up: bool },
    /// Reply: `Vec<MixerApp>`
    MixerApps,
    /// Reply: bool, as [`audio_capture::set_mixer_app`]
    SetMixerApp { key: String, volume: Option<u8>, muted: Option<bool> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// A new agent's handler is ready: the core gives it what it holds
    Ready,
    /// The default output changed (after [`Request::WatchDefault`])
    Default { device: Option<String> },
    /// A watched output's volume or mute changed
    Level { device: String, level: Level },
    /// Windows unmuted a held output: muted again. `volume_changed`: with a
    /// new volume (a volume key), else the mute key.
    MuteKey { device: String, volume_changed: bool },
}

/// The facade's volume methods. Opening and setting block until Windows (or
/// the agent, at most [`OP_TIMEOUT`]) answers: not for the BTstack thread
/// or an audio thread. Reading an opened volume never waits.
pub trait VolumeHost {
    /// The default output device (Console role), for volume sync and the
    /// output mute. Through the agent: as it last reported (watched), None
    /// while no agent is connected.
    fn volume_default_output(&self) -> Option<String>;
    /// Opens an output device's master volume and mute
    fn open_output_volume(&self, device_id: &str) -> Result<OutputVolume, String>;
    /// The apps in the Volume Mixer ([`audio_capture::mixer_apps`])
    fn mixer_apps(&self) -> Vec<MixerApp>;
    /// [`audio_capture::set_mixer_app`]
    fn set_mixer_app(&self, key: &str, volume: Option<u8>, muted: Option<bool>) -> bool;
    /// Whether a held mute is kept muted by the host itself (the agent
    /// watches Windows' keys, [`on_mute_key`]); false: the caller watches
    fn host_keeps_mute(&self) -> bool;
}

impl VolumeHost for LocalHost {
    fn volume_default_output(&self) -> Option<String> {
        audio_capture::default_render_device()
    }

    fn open_output_volume(&self, device_id: &str) -> Result<OutputVolume, String> {
        audio_capture::EndpointVolume::open(Some(device_id))
            .map(|v| OutputVolume(Inner::Local(v)))
            .map_err(|e| e.to_string())
    }

    fn mixer_apps(&self) -> Vec<MixerApp> {
        audio_capture::mixer_apps()
    }

    fn set_mixer_app(&self, key: &str, volume: Option<u8>, muted: Option<bool>) -> bool {
        audio_capture::set_mixer_app(key, volume, muted)
    }

    fn host_keeps_mute(&self) -> bool {
        false
    }
}

/// [`VolumeHost::volume_default_output`] of this process's host
pub fn default_output() -> Option<String> {
    crate::host().volume_default_output()
}

/// [`VolumeHost::open_output_volume`] of this process's host
pub fn open_output_volume(device_id: &str) -> Result<OutputVolume, String> {
    crate::host().open_output_volume(device_id)
}

/// [`VolumeHost::mixer_apps`] of this process's host
pub fn mixer_apps() -> Vec<MixerApp> {
    crate::host().mixer_apps()
}

/// [`VolumeHost::set_mixer_app`] of this process's host
pub fn set_mixer_app(key: &str, volume: Option<u8>, muted: Option<bool>) -> bool {
    crate::host().set_mixer_app(key, volume, muted)
}

/// [`VolumeHost::host_keeps_mute`] of this process's host
pub fn host_keeps_mute() -> bool {
    crate::host().host_keeps_mute()
}

type KeyFn = Arc<dyn Fn(bool) + Send + Sync>;
static MUTE_KEY: Mutex<Option<KeyFn>> = Mutex::new(None);

/// Called (on the hub's thread: it must not block) with `volume_changed`
/// each time the agent mutes a held output again after Windows' mute key
/// (false) or a volume key (true). Replaces an earlier callback.
pub fn on_mute_key(f: impl Fn(bool) + Send + Sync + 'static) {
    *lock(&MUTE_KEY) = Some(Arc::new(f));
}

/// An output device's master volume and mute, in this process or in the
/// agent. Not `Send` in this process (COM): keep it on the thread that
/// opened it.
#[derive(Debug)]
pub struct OutputVolume(Inner);

#[derive(Debug)]
enum Inner {
    Local(audio_capture::EndpointVolume),
    #[cfg(windows)]
    Remote(remote::RemoteVolume),
}

impl OutputVolume {
    /// The endpoint ID it belongs to
    pub fn device_id(&self) -> &str {
        match &self.0 {
            Inner::Local(v) => v.device_id(),
            #[cfg(windows)]
            Inner::Remote(r) => &r.device,
        }
    }

    /// Master volume scalar 0.0..=1.0; None if it cannot be read (or, in
    /// the agent, while no agent watches it)
    pub fn volume(&self) -> Option<f32> {
        match &self.0 {
            Inner::Local(v) => v.volume().ok(),
            #[cfg(windows)]
            Inner::Remote(r) => r.level().and_then(|l| l.volume),
        }
    }

    /// Sets the master volume scalar; false if it failed
    pub fn set_volume(&self, scalar: f32) -> bool {
        match &self.0 {
            Inner::Local(v) => v.set_volume(scalar).is_ok(),
            #[cfg(windows)]
            Inner::Remote(r) => r.set_volume(scalar),
        }
    }

    pub fn muted(&self) -> Option<bool> {
        match &self.0 {
            Inner::Local(v) => v.muted().ok(),
            #[cfg(windows)]
            Inner::Remote(r) => r.level().and_then(|l| l.muted),
        }
    }

    /// Mutes or unmutes; false if it failed. Through the agent, a mute is
    /// held ([`Request::HoldMute`]) and an unmute lets go of it.
    pub fn set_muted(&self, muted: bool) -> bool {
        match &self.0 {
            Inner::Local(v) => v.set_muted(muted).is_ok(),
            #[cfg(windows)]
            Inner::Remote(r) => r.set_muted(muted),
        }
    }

    /// Shows Windows' volume indicator for the default output with a volume
    /// key, Volume Up if `up` (see `win_sys::volume_indicator`). False if
    /// the key did not go in. Through the agent the key goes without
    /// waiting for it.
    pub fn show_indicator(&self, up: bool) -> bool {
        match &self.0 {
            Inner::Local(_) => system::show_volume_indicator(up),
            #[cfg(windows)]
            Inner::Remote(r) => r.show_indicator(up),
        }
    }

    /// Whether a held mute is kept by the host ([`VolumeHost::host_keeps_mute`])
    pub fn keeps_mute(&self) -> bool {
        match &self.0 {
            Inner::Local(_) => false,
            #[cfg(windows)]
            Inner::Remote(_) => true,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode, to_body};

    #[test]
    fn requests_and_events_have_a_stable_shape() {
        let r = Request::Watch { watch: 3, device: "d".into() };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"op":"watch","watch":3,"device":"d"}"#);
        assert_eq!(serde_json::to_string(&Event::Ready).unwrap(), r#"{"kind":"ready"}"#);
        let e = Event::MuteKey { device: "d".into(), volume_changed: true };
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"kind":"mute_key","device":"d","volume_changed":true}"#);
        for r in [Request::WatchDefault, Request::MixerApps, Request::SetVolume { watch: 1, volume: 0.5 }] {
            assert_eq!(decode::<Request>(to_body(&r)).unwrap(), r);
        }
    }

    #[test]
    fn the_local_host_reads_windows() {
        assert_eq!(LocalHost.volume_default_output(), audio_capture::default_render_device());
        assert!(!LocalHost.host_keeps_mute());
        assert!(LocalHost.open_output_volume("no such device").is_err());
        // A system may list its devices without reaching their volume
        if let Some(id) = audio_capture::default_render_device()
            && let Ok(direct) = audio_capture::EndpointVolume::open(Some(&id))
        {
            let v = LocalHost.open_output_volume(&id).unwrap();
            assert_eq!(v.device_id(), id);
            assert!(!v.keeps_mute());
            // Read only: this PC's volume and mute stay as they are
            assert_eq!(v.muted(), direct.muted().ok());
        }
    }
}
