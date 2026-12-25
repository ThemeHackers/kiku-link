//! The broadcast's volume: its receivers have no volume of ours to set, so
//! the audio is made quieter before encoding. One level for the broadcast
//! (0..127, as AVRCP's absolute volume); the encode thread reads the gain
//! of that level from a [`GainHandle`] shared with it. Following the volume
//! of a Windows device is the core's (its broadcast_volume.rs).

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

use pipeline::gain::GainHandle;

/// The log target this code had in bluecaster-core's broadcast_volume.rs,
/// which log filters match on
const LOG_TARGET: &str = "bluecaster_core::broadcast_volume";

/// Full volume
pub const MAX_LEVEL: u8 = 127;

static LEVEL: AtomicU8 = AtomicU8::new(MAX_LEVEL);
static GAIN: LazyLock<GainHandle> = LazyLock::new(GainHandle::default);

/// The amplitude of `level`: its share squared, about the curve of the
/// Windows slider (50 % is -12 dB, 10 % -40 dB), 0 silent
pub fn gain_of(level: u8) -> f32 {
    let share = f32::from(level.min(MAX_LEVEL)) / f32::from(MAX_LEVEL);
    share * share
}

/// The gain the broadcast's encode thread reads
pub fn gain() -> GainHandle {
    GAIN.clone()
}

/// The broadcast's level (0..=127), kept between broadcasts
pub fn level() -> u8 {
    LEVEL.load(Ordering::Relaxed)
}

/// Level as the percentage the Windows slider shows (logs)
fn percent(level: u8) -> u32 {
    (u32::from(level) * 100 + 63) / 127
}

/// Sets the level (the running broadcast hears it at its next tick)
pub fn set_level(level: u8) {
    let level = level.min(MAX_LEVEL);
    if LEVEL.swap(level, Ordering::Relaxed) != level {
        tracing::debug!(target: LOG_TARGET, "broadcast volume: level {level} ({}%)", percent(level));
    }
}

/// The gain the encode thread gets for `level`, silent while `silenced`
pub fn apply(level: u8, silenced: bool) {
    GAIN.set(if silenced { 0.0 } else { gain_of(level) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gain_follows_the_level() {
        assert_eq!(gain_of(MAX_LEVEL), 1.0);
        assert_eq!(gain_of(0), 0.0);
        assert_eq!(gain_of(200), 1.0);
        let half = 20.0 * gain_of(64).log10();
        assert!((-12.5..-11.5).contains(&half), "{half} dB");
    }
}
