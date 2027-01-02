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
/// The ceiling the output never passes (a level, 0..=127), whatever the
/// slider, Follow Windows or a connecting device asks. [`MAX_LEVEL`]: no
/// ceiling. Always on; the UI sets it as a percentage.
static LIMIT_LEVEL: AtomicU8 = AtomicU8::new(MAX_LEVEL);

/// A percentage (0..=100) as a level (0..=127); None: no ceiling
pub fn limit_as_level(percent: Option<u8>) -> u8 {
    match percent {
        Some(p) => ((u16::from(p.min(100)) * u16::from(MAX_LEVEL) + 50) / 100) as u8,
        None => MAX_LEVEL,
    }
}

/// The Auracast volume ceiling, as a percentage (0..=100); None: no ceiling.
/// Always in force, every broadcast mode. Lowering it pulls a louder running
/// level straight down to it; raising it leaves the level be, so the volume
/// never jumps up on a change.
pub fn set_limit(percent: Option<u8>) {
    let ceiling = limit_as_level(percent);
    if LIMIT_LEVEL.swap(ceiling, Ordering::Relaxed) != ceiling {
        tracing::info!(
            target: LOG_TARGET,
            "broadcast volume: ceiling {}",
            percent.map_or_else(|| "none".to_string(), |p| format!("{}%", p.min(100)))
        );
        if level() > ceiling {
            set_level(ceiling);
        }
    }
}

/// The ceiling as a level (0..=127); [`MAX_LEVEL`] when there is none
pub fn limit_level() -> u8 {
    LIMIT_LEVEL.load(Ordering::Relaxed)
}

/// Turns speech laid over the broadcast (auracast.announce) down by the
/// ceiling: it takes the music's place after the volume, at full level
pub fn hold_under_limit(samples: &mut [i16]) {
    let ceiling = gain_of(limit_level());
    if ceiling < 1.0 {
        for s in samples {
            *s = (f32::from(*s) * ceiling) as i16;
        }
    }
}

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

/// Sets the level (the running broadcast hears it at its next tick), held
/// under the ceiling ([`set_limit`]) so the slider and the output never pass
/// it, whatever the slider, Follow Windows or a connecting device asks
pub fn set_level(level: u8) {
    let level = level.min(MAX_LEVEL).min(limit_level());
    if LEVEL.swap(level, Ordering::Relaxed) != level {
        tracing::debug!(target: LOG_TARGET, "broadcast volume: level {level} ({}%)", percent(level));
    }
}

/// The gain the encode thread gets for `level`, silent while `silenced`.
/// The level is first held under the ceiling ([`set_limit`]), so the output
/// never passes it whatever set the level.
pub fn apply(level: u8, silenced: bool) {
    GAIN.set(if silenced { 0.0 } else { gain_of(level.min(limit_level())) });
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

    #[test]
    fn the_ceiling_holds_the_output_down() {
        // No ceiling (the default): full level, full output
        assert_eq!(limit_as_level(None), MAX_LEVEL);
        assert_eq!(limit_as_level(Some(100)), MAX_LEVEL);
        assert_eq!(limit_as_level(Some(0)), 0);
        // A 50% ceiling is about -12 dB (half the Windows slider)
        let half = limit_as_level(Some(50));
        assert!((63..=64).contains(&half), "{half}");
        // A level above the ceiling is held to it; one under it is untouched
        assert_eq!(MAX_LEVEL.min(half), half);
        assert_eq!(30u8.min(half), 30);
        assert!(gain_of(MAX_LEVEL.min(half)) < gain_of(MAX_LEVEL));
    }

    #[test]
    fn the_ceiling_moves_the_level_down_but_never_up() {
        // The only test that touches the shared level/ceiling statics
        set_limit(None);
        set_level(MAX_LEVEL);
        assert_eq!(level(), MAX_LEVEL);
        // Lowering the limit pulls the running level down to it
        set_limit(Some(20));
        assert_eq!(level(), limit_as_level(Some(20)));
        // A level set above the limit is held to it
        set_level(MAX_LEVEL);
        assert_eq!(level(), limit_as_level(Some(20)));
        // An announcement is held to it as well
        let mut speech = [i16::MAX, i16::MIN, 0];
        hold_under_limit(&mut speech);
        let peak = f32::from(i16::MAX) * gain_of(limit_as_level(Some(20))) + 1.0;
        assert!(speech[0] > 0 && f32::from(speech[0]) <= peak && f32::from(speech[1]) >= -peak, "{speech:?}");
        // Raising the limit leaves the level where it is (no jump up)
        let low = level();
        set_limit(Some(100));
        assert_eq!(level(), low);
        // No limit: speech as it is
        let mut speech = [i16::MAX, i16::MIN];
        hold_under_limit(&mut speech);
        assert_eq!(speech, [i16::MAX, i16::MIN]);
        // Put the statics back for any other test
        set_limit(None);
        set_level(MAX_LEVEL);
    }
}
