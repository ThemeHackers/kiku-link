//! Automatic playback ducking while the headset microphone is active.
//! Uses a smooth gain ramp (`pipeline::gain::GainHandle`) shared across active
//! playback streams so voice calls / team comms stay audible without clicks.

use std::sync::{LazyLock, Mutex};

use pipeline::gain::GainHandle;

static GAIN: LazyLock<GainHandle> = LazyLock::new(GainHandle::default);
static STATE: LazyLock<Mutex<DuckState>> = LazyLock::new(Default::default);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DuckState {
    enabled: bool,
    percent: u8,
    mic_active: bool,
}

impl Default for DuckState {
    fn default() -> Self {
        Self { enabled: false, percent: 50, mic_active: false }
    }
}

/// Playback gain handle used for smooth mic-ducking transitions.
pub fn handle() -> GainHandle {
    GAIN.clone()
}

fn target_gain(s: DuckState) -> f32 {
    if s.enabled && s.mic_active { f32::from(s.percent.min(100)) / 100.0 } else { 1.0 }
}

/// Applies the user's ducking preference (`settings.mic_ducking_enabled` / `percent`).
pub fn configure(enabled: bool, percent: u8) {
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    s.enabled = enabled;
    s.percent = percent.min(100);
    let g = target_gain(*s);
    drop(s);
    GAIN.set(g);
}

/// Updates whether the headset microphone is currently carrying voice.
pub fn set_mic_active(active: bool) {
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.mic_active == active {
        return;
    }
    s.mic_active = active;
    let g = target_gain(*s);
    drop(s);
    GAIN.set(g);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_gain_ducks_only_when_enabled_and_active() {
        assert_eq!(target_gain(DuckState { enabled: false, percent: 30, mic_active: true }), 1.0);
        assert_eq!(target_gain(DuckState { enabled: true, percent: 30, mic_active: false }), 1.0);
        assert!((target_gain(DuckState { enabled: true, percent: 40, mic_active: true }) - 0.4).abs() < 1e-6);
        assert_eq!(target_gain(DuckState { enabled: true, percent: 250, mic_active: true }), 1.0);
    }
}
