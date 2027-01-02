//! The volume limit of headphones and speakers ([`Settings::volume_limit`]):
//! their own volume (AVRCP absolute volume, LE Audio, hearing aids) never
//! stays above it, whoever moved it. None by default.
//!
//! The broadcast has a limit of its own ([`crate::broadcast_volume`]): it
//! starts low there, where it would only make everyone's headphones quiet.
//!
//! What BlueCaster asks for goes through [`held`]: the slider, the tray, the
//! shortcut keys, the Windows volume, the volume restored on connecting. What
//! a device does by itself (its buttons, a level it kept from another source)
//! is seen by a [`Guard`] and turned down. A device that reports no volume
//! cannot be held: nothing here can set it either.
//!
//! [`Settings::volume_limit`]: crate::settings::Settings::volume_limit

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

pub use auracast::volume::MAX_LEVEL;

/// A level (0..=127); [`MAX_LEVEL`]: no limit
static LIMIT: AtomicU8 = AtomicU8::new(MAX_LEVEL);

/// The limit as a percentage (0..=100); None: none. Streams that play louder
/// are turned down at their next tick; raising it turns nothing up.
pub fn set_limit(percent: Option<u8>) {
    let level = auracast::volume::limit_as_level(percent);
    if LIMIT.swap(level, Ordering::Relaxed) != level {
        tracing::info!("volume limit: {}", percent.map_or_else(|| "none".to_string(), |p| format!("{}%", p.min(100))));
    }
}

/// The limit as a level (0..=127); [`MAX_LEVEL`] when there is none
pub fn limit_level() -> u8 {
    LIMIT.load(Ordering::Relaxed)
}

/// There is a limit
pub fn limited() -> bool {
    limit_level() < MAX_LEVEL
}

/// `level` within the limit
pub fn held(level: u8) -> u8 {
    level.min(limit_level())
}

/// Never louder than this on a first connection with nothing remembered
const FIRST_CONNECT_MAX: u8 = 64;

/// Where a device that connects starts: at its remembered volume `saved`, else
/// at the Windows volume, within `limit`; None: at a level of its own. That
/// one is known only once it plays, so with a limit it does not start there.
pub(crate) fn start_level(saved: Option<u8>, windows: impl FnOnce() -> Option<u8>, limit: u8) -> Option<u8> {
    saved
        .or_else(|| windows().map(|v| v.min(FIRST_CONNECT_MAX)))
        .or_else(|| (limit < MAX_LEVEL).then_some(FIRST_CONNECT_MAX))
        .map(|v| v.min(limit))
}

/// How long a device may take to report a volume it was asked for
const SETTLE: Duration = Duration::from_secs(1);
/// After this many requests it did not follow, it is asked less often
const QUICK_TRIES: u32 = 3;
const SLOW: Duration = Duration::from_secs(10);
/// A device with 16 volume steps can round up by this much: the next request
/// is this far under the limit
const STEP: u8 = 8;

/// Turns one device down that plays above the limit
#[derive(Debug, Default)]
pub struct Guard {
    /// The last request, and how many in a row
    asked: Option<(Instant, u32)>,
}

impl Guard {
    /// The device reports `level` now. Some: the volume to ask it for.
    pub fn check(&mut self, level: Option<u8>) -> Option<u8> {
        self.check_at(level, limit_level(), Instant::now())
    }

    fn check_at(&mut self, level: Option<u8>, limit: u8, now: Instant) -> Option<u8> {
        let level = level?;
        let waiting = self
            .asked
            .is_some_and(|(at, n)| now.saturating_duration_since(at) < if n < QUICK_TRIES { SETTLE } else { SLOW });
        if level <= limit {
            // Right after a request this may be its echo, not yet the volume
            // the device made of it
            if !waiting {
                self.asked = None;
            }
            return None;
        }
        if waiting {
            return None;
        }
        let tries = self.asked.map_or(0, |(_, n)| n);
        self.asked = Some((now, tries + 1));
        let to = if tries == 0 { limit } else { limit.saturating_sub(STEP).max(limit.min(1)) };
        tracing::info!("volume limit: the device is at {level}, turned down to {to}");
        Some(to)
    }
}

/// Keeps a speaker that joins silent while it is not known to play within the
/// limit: its volume is reported only after its audio started. For a moment
/// at most, as some never report one.
#[derive(Debug)]
pub struct StartHold(Option<Instant>);

impl StartHold {
    /// Long enough for a volume connection opened along with the stream and
    /// tried once more
    const LONGEST: Duration = Duration::from_secs(3);

    pub fn start() -> StartHold {
        StartHold::at(limited(), Instant::now())
    }

    fn at(limited: bool, now: Instant) -> StartHold {
        StartHold(limited.then(|| now + Self::LONGEST))
    }

    /// Still silent, with the volume it reports now
    pub fn silent(&mut self, level: Option<u8>) -> bool {
        self.silent_at(level, limit_level(), Instant::now())
    }

    fn silent_at(&mut self, level: Option<u8>, limit: u8, now: Instant) -> bool {
        if self.0.is_some_and(|until| now >= until) || level.is_some_and(|l| l <= limit) {
            self.0 = None;
        }
        self.0.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn a_device_starts_within_the_limit() {
        let start = |saved, windows, limit| start_level(saved, || windows, limit);
        // No limit: as it always was
        assert_eq!(start(Some(110), Some(20), MAX_LEVEL), Some(110));
        assert_eq!(start(None, Some(127), MAX_LEVEL), Some(64));
        assert_eq!(start(None, None, MAX_LEVEL), None);
        // Remembered from before the limit, Windows at 100 %, nothing known
        assert_eq!(start(Some(110), None, 25), Some(25));
        assert_eq!(start(None, Some(127), 25), Some(25));
        assert_eq!(start(None, None, 25), Some(25));
        assert_eq!(start(Some(10), Some(127), 25), Some(10));
    }

    #[test]
    fn a_device_above_the_limit_is_turned_down() {
        let t = Instant::now();
        let mut g = Guard::default();
        // Unknown, or within the limit: left alone
        assert_eq!(g.check_at(None, 25, t), None);
        assert_eq!(g.check_at(Some(25), 25, t), None);
        // No limit: never
        assert_eq!(g.check_at(Some(127), MAX_LEVEL, t), None);
        assert_eq!(g.check_at(Some(100), 25, t), Some(25));
        // It still reports the old volume for a moment: not asked again
        assert_eq!(g.check_at(Some(100), 25, t + MS(200)), None);
        assert_eq!(g.check_at(Some(25), 25, t + MS(400)), None);
        // Later turned up with its own buttons: at once
        assert_eq!(g.check_at(Some(25), 25, t + MS(1200)), None);
        assert_eq!(g.check_at(Some(33), 25, t + MS(1400)), Some(25));
    }

    #[test]
    fn a_device_that_rounds_up_ends_under_the_limit() {
        let t = Instant::now();
        let mut g = Guard::default();
        assert_eq!(g.check_at(Some(100), 25, t), Some(25));
        // The echo of the request, then what the device made of it
        assert_eq!(g.check_at(Some(25), 25, t + MS(200)), None);
        assert_eq!(g.check_at(Some(32), 25, t + MS(400)), None);
        assert_eq!(g.check_at(Some(32), 25, t + MS(1200)), Some(17));
        assert_eq!(g.check_at(Some(24), 25, t + MS(2400)), None);
    }

    #[test]
    fn a_device_that_follows_nothing_is_asked_less_often() {
        let t = Instant::now();
        let mut g = Guard::default();
        let asked = (0..300).filter(|i| g.check_at(Some(127), 25, t + MS(i * 200)).is_some()).count();
        assert!((7..=9).contains(&asked), "{asked} requests in a minute");
        // A limit near the bottom never mutes it on the way
        assert_eq!(Guard { asked: Some((t, 1)) }.check_at(Some(20), 5, t + MS(1500)), Some(1));
        assert_eq!(Guard { asked: Some((t, 1)) }.check_at(Some(20), 0, t + MS(1500)), Some(0));
    }

    #[test]
    fn a_speaker_that_joins_is_silent_until_its_volume_is_within_the_limit() {
        let t = Instant::now();
        assert!(!StartHold::at(false, t).silent_at(None, MAX_LEVEL, t), "no limit");
        let mut h = StartHold::at(true, t);
        assert!(h.silent_at(None, 25, t));
        assert!(h.silent_at(Some(110), 25, t + MS(300)));
        assert!(!h.silent_at(Some(25), 25, t + MS(500)));
        // Once heard it is not silenced again: the guard's part
        assert!(!h.silent_at(Some(40), 25, t + MS(700)));
        // One that never reports a volume is heard after a moment
        let mut h = StartHold::at(true, t);
        assert!(h.silent_at(None, 25, t + MS(2900)) && !h.silent_at(None, 25, t + MS(3000)));
    }
}
