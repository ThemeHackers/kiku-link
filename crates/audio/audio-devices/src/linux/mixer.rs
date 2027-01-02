//! Per-app volume on Linux: what the desktop's volume settings list as
//! playing apps ([`crate::streams`]). An app is there while it has a stream,
//! on whichever output device. The session manager stores the volume, so the
//! app starts with it the next time.
//!
//! A stream's volume comes before the output's mute and before the capture,
//! so it works while the output is muted.
//!
//! It has run with PipeWire's own player only, not yet on a Linux desktop.

use crate::{CaptureError, MixerApp, PlayingApp, watch};

/// The log target this module had in audio-capture, which log filters match on
const LOG_TARGET: &str = "audio_capture::mixer";

/// The apps that play, by name (case-insensitive), the system sounds last
pub fn mixer_apps() -> Vec<MixerApp> {
    watch::streams(|s| s.apps()).unwrap_or_else(|e| {
        tracing::debug!(target: LOG_TARGET, "mixer: listing the streams failed: {e}");
        Vec::new()
    })
}

/// Sets the volume (0-100) and / or the mute of an app's streams. False if
/// it has none, or PipeWire cannot be asked.
pub fn set_mixer_app(key: &str, volume: Option<u8>, muted: Option<bool>) -> bool {
    let level = volume.map(|v| f32::from(v.min(100)) / 100.0);
    let r = watch::set_app(key, level, muted);
    tracing::debug!(target: LOG_TARGET, "mixer: volume {volume:?}, muted {muted:?}: {r:?}");
    r.is_ok()
}

/// The programs that have a stream, whether or not it plays right now
pub fn playing_apps() -> Result<Vec<PlayingApp>, CaptureError> {
    watch::streams(|s| s.playing())
}

/// The streams of the app with this key ([`PlayingApp::key`]): the global IDs
/// of their nodes, sorted
pub fn app_streams(key: &str) -> Result<Vec<u32>, CaptureError> {
    watch::streams(|s| s.nodes_of(key))
}
