//! Group `media`: the Windows media session for LE Audio's media control
//! (MCP: what plays, the headset's Play / Pause / Next ... commands) and
//! the media keys of the headphones' AVRCP buttons. Both act in the
//! signed-in user's session (System Media Transport Controls, SendInput).
//!
//! With the local host the core keeps [`smtc::WindowsMedia`] (its own
//! thread reads the session and carries out the commands) and sends media
//! keys itself, as before. With the agent the core's backend is a
//! [`RemoteMedia`]: bt-host calls it on the BTstack thread, so nothing in
//! it waits for the agent.
//!
//! - [`MediaBackend::info`] answers from a cached state that the agent's
//!   events ([`Changed`]) update;
//! - commands and seeks go to a thread of the backend's own
//!   ("mcp-media-agent"), which sends them as requests and hands the result
//!   to the module's `done`;
//! - that thread also watches the agent: when one connects it asks it to
//!   watch the media session ([`Request::Watch`]: the agent's handler
//!   starts its own [`smtc::WindowsMedia`], or le-audio's simulated player
//!   in a dry run) and takes the state from the reply. When the agent goes,
//!   the cached state becomes "no player" until the next agent's watch.
//! - a media key is an event to the agent ([`Request::Key`]), sent without
//!   waiting.
//!
//! When the core goes, the agent's handler is dropped and its watch ends;
//! nothing else is held for the user.

#[cfg(windows)]
mod remote;
#[cfg(windows)]
pub(crate) mod smtc;

/// The backend's trait and state, as bt-host takes them
pub use le_audio::mcp_model::{MediaBackend, MediaInfo};
use serde::{Deserialize, Serialize};

use crate::{LocalHost, system};

#[cfg(windows)]
pub use remote::RemoteMedia;

pub const GROUP: &str = "media";

/// A media key (win_sys::media_keys::MediaKey on the wire)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    PlayPause,
    Stop,
    Next,
    Previous,
}

#[cfg(windows)]
impl From<Key> for win_sys::media_keys::MediaKey {
    fn from(k: Key) -> Self {
        use win_sys::media_keys::MediaKey as M;
        match k {
            Key::PlayPause => M::PlayPause,
            Key::Stop => M::Stop,
            Key::Next => M::Next,
            Key::Previous => M::Previous,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Starts watching the media session (a watch before it ends). Reply:
    /// [`Changed`], the state now; later states come as [`Changed`] events
    Watch { watch: u64, simulated: bool },
    /// Ends a watch (sent without waiting; another watch's id is ignored).
    /// Reply: null
    Unwatch { watch: u64 },
    /// A Media Control Point opcode. Reply: the MCS result code (u8)
    Command { watch: u64, opcode: u8, param: i32 },
    /// A Track Position write (0.01 s). Reply: null
    Seek { watch: u64, position: i32 },
    /// A media key, as an event (no reply). `dry_run`: only logged
    Key { key: Key, dry_run: bool },
}

/// [`MediaInfo`] on the wire: its time as an age, since each process has
/// its own clock ([`mcp_model::now_ms`])
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireInfo {
    pub session: bool,
    pub state: u8,
    pub player: String,
    pub title: String,
    pub duration: i32,
    pub position: i32,
    /// How long ago `position` was read (ms), None: never
    pub age_ms: Option<u64>,
    pub rate: f64,
    #[serde(default)]
    pub seeking_speed: i8,
    pub can_seek: bool,
    #[serde(default)]
    pub can_fast_forward: bool,
    #[serde(default)]
    pub can_rewind: bool,
    pub track: u32,
}

impl WireInfo {
    /// `mi` as of `now_ms` (the sender's clock)
    pub fn from_info(mi: &MediaInfo, now_ms: u64) -> WireInfo {
        WireInfo {
            session: mi.session,
            state: mi.state,
            player: mi.player.clone(),
            title: mi.title.clone(),
            duration: mi.duration,
            position: mi.position,
            age_ms: (mi.updated_ms > 0).then(|| now_ms.saturating_sub(mi.updated_ms)),
            rate: mi.rate,
            seeking_speed: mi.seeking_speed,
            can_seek: mi.can_seek,
            can_fast_forward: mi.can_fast_forward,
            can_rewind: mi.can_rewind,
            track: mi.track,
        }
    }

    /// The state on the receiver's clock (`now_ms`)
    pub fn to_info(&self, now_ms: u64) -> MediaInfo {
        let mut mi = MediaInfo {
            session: self.session,
            state: self.state,
            player: self.player.clone(),
            title: self.title.clone(),
            duration: self.duration,
            position: self.position,
            updated_ms: 0,
            rate: self.rate,
            seeking_speed: self.seeking_speed,
            can_seek: self.can_seek,
            can_fast_forward: self.can_fast_forward,
            can_rewind: self.can_rewind,
            track: self.track,
        };
        if let Some(age) = self.age_ms {
            if age < now_ms {
                mi.updated_ms = now_ms - age;
            } else {
                // Older than this process's clock: move the position on now
                mi.updated_ms = now_ms.max(1);
                mi.position = MediaInfo { updated_ms: 0, ..mi.clone() }.position_now(age);
            }
        }
        mi
    }
}

/// A watch's state: the reply of [`Request::Watch`] and its events
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Changed {
    pub watch: u64,
    /// Counts the watch's states: an older one never replaces a newer
    pub seq: u64,
    pub info: WireInfo,
}

pub trait MediaHost {
    /// The LE Audio media control backend for the next stack. `dry_run`
    /// (`--mcp-dry-run`, `--hci-tcp`): nothing in Windows is read or
    /// controlled; the local host then gives None (bt-host's simulated
    /// player), the agent runs the simulated player itself.
    fn media_backend(&self, dry_run: bool) -> Option<Box<dyn MediaBackend>>;
    /// Presses and releases a media key in the user's session. Never
    /// blocks on the agent (an event). `dry_run`: only logged.
    fn send_media_key(&self, key: Key, dry_run: bool);
}

/// [`MediaHost::media_backend`] of this process's host
pub fn media_backend(dry_run: bool) -> Option<Box<dyn MediaBackend>> {
    crate::host().media_backend(dry_run)
}

/// [`MediaHost::send_media_key`] of this process's host
pub fn send_media_key(key: Key, dry_run: bool) {
    crate::host().send_media_key(key, dry_run)
}

/// The user turned the headphones' buttons on: macOS asks for the permission
/// that they need. Other systems need none.
pub fn ask_for_media_keys() {
    #[cfg(target_os = "macos")]
    system::ask_for_media_keys();
}

/// A media key in this process: pressed (SendInput), or only logged
pub(crate) fn press_key(key: Key, dry_run: bool) {
    if dry_run {
        tracing::info!("media key {key:?}: dry run, not sent");
        return;
    }
    if let Err(e) = system::send_media_key(key) {
        tracing::warn!("media key {key:?}: {e}");
    }
}

impl MediaHost for LocalHost {
    fn media_backend(&self, dry_run: bool) -> Option<Box<dyn MediaBackend>> {
        if dry_run { None } else { Some(system::media_backend()) }
    }

    fn send_media_key(&self, key: Key, dry_run: bool) {
        press_key(key, dry_run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use le_audio::mcp_model::{STATE_PLAYING, STATE_SEEKING};

    #[test]
    fn requests_have_a_stable_shape() {
        let k = Request::Key { key: Key::PlayPause, dry_run: true };
        assert_eq!(serde_json::to_string(&k).unwrap(), r#"{"op":"key","key":"play_pause","dry_run":true}"#);
        let w = Request::Watch { watch: 3, simulated: false };
        assert_eq!(serde_json::to_string(&w).unwrap(), r#"{"op":"watch","watch":3,"simulated":false}"#);
        let c = Request::Command { watch: 3, opcode: 1, param: 0 };
        assert_eq!(serde_json::from_str::<Request>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn the_position_keeps_its_age_across_clocks() {
        let mi = MediaInfo {
            session: true,
            state: STATE_PLAYING,
            player: "p".into(),
            duration: 18000,
            position: 1000,
            updated_ms: 5_000,
            ..MediaInfo::default()
        };
        // Read 2 s ago on the agent's clock
        let wire = WireInfo::from_info(&mi, 7_000);
        assert_eq!(wire.age_ms, Some(2_000));
        let back = wire.to_info(100_000);
        assert_eq!(back.updated_ms, 98_000);
        assert_eq!(back.position_now(100_000), 1200);
        // The receiver's clock is younger than the age: position moved on
        let young = wire.to_info(500);
        assert_eq!(young.position_now(young.updated_ms), 1200);
        // A seek crosses too
        let seek = MediaInfo { state: STATE_SEEKING, seeking_speed: -4, can_rewind: true, ..mi };
        let back = WireInfo::from_info(&seek, 5_000).to_info(5_000);
        assert_eq!(back, seek);
        // Never read
        let none = WireInfo::from_info(&MediaInfo::default(), 7_000);
        assert_eq!(none.age_ms, None);
        assert_eq!(none.to_info(9_000), MediaInfo::default());
    }
}
