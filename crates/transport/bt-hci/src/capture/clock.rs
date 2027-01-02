//! The times of the records.
//!
//! The system may set the wall clock while the stack runs, and on some
//! machines does so again and again. Whoever reads a capture takes the pace
//! of a stream from its times, so the wall clock only says when a run of the
//! stack began. From then on the monotonic clock counts. If the wall clock
//! was wrong then, all times are: a note in each file tells by how much
//! ([`Clock::note`]).
//!
//! The emulated devices' captures do the same with code of their own: they
//! share none with BlueCaster.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A record's time as the file has it: seconds since 1970 and microseconds,
/// 4 bytes each with the highest one first
pub(super) type Stamp = [u8; 8];

#[derive(Clone, Copy)]
pub(super) struct Clock {
    /// Since 1970
    wall: Duration,
    began: Instant,
}

fn wall_clock() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// Reads the wall clock
impl Default for Clock {
    fn default() -> Clock {
        Clock { wall: wall_clock(), began: Instant::now() }
    }
}

impl Clock {
    /// The time `wall` since 1970 was at `began`
    #[cfg(test)]
    pub fn at(wall: Duration, began: Instant) -> Clock {
        Clock { wall, began }
    }

    pub fn now(&self) -> Stamp {
        self.stamp(Instant::now())
    }

    /// How far the wall clock is from these times now. The times themselves
    /// stay as they are: the packets of one file keep their order and pace.
    pub fn note(&self) -> String {
        self.note_at(wall_clock(), Instant::now())
    }

    fn note_at(&self, wall: Duration, now: Instant) -> String {
        let ahead = wall.as_secs_f64() - self.time(now).as_secs_f64();
        format!("BlueCaster: add {ahead:.1} s to the times in this file for the time on the computer's clock")
    }

    fn time(&self, now: Instant) -> Duration {
        self.wall + now.saturating_duration_since(self.began)
    }

    fn stamp(&self, now: Instant) -> Stamp {
        let time = self.time(now);
        let mut stamp = [0; 8];
        stamp[..4].copy_from_slice(&(time.as_secs() as u32).to_be_bytes());
        stamp[4..].copy_from_slice(&time.subsec_micros().to_be_bytes());
        stamp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_tells_how_far_the_wall_clock_is() {
        let began = Instant::now();
        let clock = Clock::at(Duration::from_secs(1_000), began);
        let add = |wall| {
            let note = clock.note_at(Duration::from_secs(wall), began + Duration::from_secs(5));
            note.split_whitespace().nth(2).unwrap().to_string()
        };
        // Set right after the stack started, and set back
        assert_eq!((add(1_795_000_000), add(1_002)), ("1794998995.0".into(), "-3.0".into()));
    }

    #[test]
    fn the_wall_clock_only_says_when_a_run_began() {
        let began = Instant::now();
        let clock = Clock::at(Duration::new(1_000, 999_990_000), began);
        assert_eq!(clock.stamp(began), [0, 0, 0x03, 0xE8, 0, 0x0F, 0x42, 0x36]);
        // The microseconds stay below a million
        assert_eq!(clock.stamp(began + Duration::from_micros(17)), [0, 0, 0x03, 0xE9, 0, 0, 0, 7]);
        // A time from before the clock was started
        assert_eq!(Clock::at(Duration::from_secs(1), began + Duration::from_secs(5)).stamp(began)[..4], [0, 0, 0, 1]);
        let started = Clock::default();
        let off = started.wall.abs_diff(SystemTime::now().duration_since(UNIX_EPOCH).unwrap());
        assert!(off < Duration::from_secs(60), "{off:?}");
    }
}
