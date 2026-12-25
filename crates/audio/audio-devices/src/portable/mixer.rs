//! The per-app volume where BlueCaster has none yet: no apps to set.

use crate::MixerApp;

/// The apps playing on the default output device
pub fn mixer_apps() -> Vec<MixerApp> {
    Vec::new()
}

/// Sets the volume (0-100) and / or the mute of an app. False if it is not
/// in the mixer
pub fn set_mixer_app(_key: &str, _volume: Option<u8>, _muted: Option<bool>) -> bool {
    false
}
