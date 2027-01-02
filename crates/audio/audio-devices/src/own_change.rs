//! Tells this process's own change of a device's volume or mute from the
//! user's. Core Audio and PipeWire make a change after the call that asks for
//! it has returned: for a moment the device still reads as before, and the new value
//! then looks like a change somebody else made. Volume sync would send it to
//! the headphones, and the output mute would take the old value for the mute
//! key.
//!
//! So a value just written stands for what the device reads until the change
//! has arrived. Only what cannot come from the write is the user's.

use std::time::{Duration, Instant};

/// A change arrives within this
const LATE: Duration = Duration::from_millis(500);

/// How far from the volume written a device with volume steps may end up
const STEP: f32 = 0.03;

/// The last changes this process made to one device
#[derive(Debug, Default)]
pub(crate) struct OwnChanges {
    volume: Option<Volume>,
    mute: Option<Mute>,
}

#[derive(Debug)]
struct Volume {
    written: f32,
    /// What the device may read on its way there: from the volume before to
    /// the one written, and those of the writes that may still be under way
    low: f32,
    high: f32,
    until: Instant,
    /// What the device made of it. That reads as the volume written for as
    /// long as it stays: a rounded volume is no change either.
    took: Option<f32>,
}

#[derive(Debug)]
struct Mute {
    written: bool,
    until: Instant,
    /// An earlier write may still arrive, so the first reading that fits is
    /// not yet the end
    overlaps: bool,
}

impl OwnChanges {
    /// The volume was set to `written`; the device read `before`
    pub(crate) fn volume_set(&mut self, before: Option<f32>, written: f32, now: Instant) {
        let before = before.unwrap_or(written);
        let (mut low, mut high) = (before.min(written), before.max(written));
        if let Some(earlier) = self.volume.as_ref().filter(|v| now < v.until) {
            low = low.min(earlier.low);
            high = high.max(earlier.high);
        }
        self.volume = Some(Volume { written, low, high, until: now + LATE, took: None });
    }

    /// The volume to report for a device that reads `read`
    pub(crate) fn volume(&mut self, read: f32, now: Instant) -> f32 {
        let Some(own) = self.volume.as_mut() else { return read };
        let near = (read - own.written).abs() <= STEP;
        let ours = if now < own.until {
            near || (own.low..=own.high).contains(&read)
        } else {
            own.took.map_or(near, |took| took == read)
        };
        if !ours {
            self.volume = None;
            return read;
        }
        if near {
            own.took = Some(read);
        }
        own.written
    }

    /// The mute was set to `written`
    pub(crate) fn mute_set(&mut self, written: bool, now: Instant) {
        let overlaps = self.mute.as_ref().is_some_and(|m| now < m.until);
        self.mute = Some(Mute { written, until: now + LATE, overlaps });
    }

    /// The mute to report for a device that reads `read`
    pub(crate) fn muted(&mut self, read: bool, now: Instant) -> bool {
        let Some(own) = self.mute.as_ref() else { return read };
        if now < own.until && (own.overlaps || read != own.written) {
            return own.written;
        }
        // Arrived, or it never will: every reading counts again
        self.mute = None;
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn without_an_own_change_the_reading_counts() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        assert_eq!(own.volume(0.4, t), 0.4);
        assert!(own.muted(true, t));
        assert!(!own.muted(false, t));
    }

    #[test]
    fn a_late_volume_is_no_change() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.volume_set(Some(0.2), 0.6, t);
        // Still the old volume, one on the way, the new one, and later on
        for (read, ms) in [(0.2, 0), (0.4, 100), (0.6, 200), (0.6, 5_000)] {
            assert_eq!(own.volume(read, t + MS * ms), 0.6);
        }
    }

    #[test]
    fn a_volume_the_device_rounds_is_no_change() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.volume_set(Some(0.2), 0.6, t);
        assert_eq!(own.volume(0.2, t), 0.6);
        assert_eq!(own.volume(0.625, t + MS * 200), 0.6);
        assert_eq!(own.volume(0.625, t + MS * 5_000), 0.6);
        // One small step of the volume keys from there is the user's
        assert_eq!(own.volume(0.61, t + MS * 5_200), 0.61);
        // and going back is one too
        assert_eq!(own.volume(0.625, t + MS * 5_400), 0.625);

        // Read for the first time after it arrived
        own.volume_set(Some(0.2), 0.6, t);
        assert_eq!(own.volume(0.59, t + MS * 5_000), 0.6);
        assert_eq!(own.volume(0.6, t + MS * 5_200), 0.6);
    }

    #[test]
    fn the_users_volume_is_reported() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        // At once where the write does not explain it
        own.volume_set(Some(0.2), 0.6, t);
        assert_eq!(own.volume(0.8, t + MS * 100), 0.8);
        assert_eq!(own.volume(0.5, t + MS * 200), 0.5);
        // Else once the write must have arrived
        own.volume_set(Some(0.2), 0.6, t);
        assert_eq!(own.volume(0.4, t + MS * 100), 0.6);
        assert_eq!(own.volume(0.4, t + LATE), 0.4);
    }

    #[test]
    fn volumes_written_in_a_row_arrive_in_a_row() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.volume_set(Some(0.5), 0.7, t);
        own.volume_set(Some(0.5), 0.3, t + MS * 200);
        for (read, ms) in [(0.5, 210), (0.7, 300), (0.3, 400), (0.3, 5_000)] {
            assert_eq!(own.volume(read, t + MS * ms), 0.3);
        }
    }

    #[test]
    fn a_volume_that_could_not_be_read_before_is_no_obstacle() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.volume_set(None, 0.6, t);
        assert_eq!(own.volume(0.6, t), 0.6);
        assert_eq!(own.volume(0.2, t + MS), 0.2);
    }

    #[test]
    fn a_late_mute_is_not_the_mute_key() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.mute_set(true, t);
        assert!(own.muted(false, t + MS * 15));
        assert!(own.muted(true, t + MS * 30));
        // Arrived: from here on an unmute is the user's
        assert!(!own.muted(false, t + MS * 45));
    }

    #[test]
    fn a_mute_that_never_arrives_is_not_claimed() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.mute_set(true, t);
        assert!(own.muted(false, t + MS * 100));
        assert!(!own.muted(false, t + LATE));
    }

    #[test]
    fn mutes_written_in_a_row_arrive_in_a_row() {
        let (mut own, t) = (OwnChanges::default(), Instant::now());
        own.mute_set(true, t);
        own.mute_set(false, t + MS * 10);
        // Before the first one, after it, after the second one
        for (read, ms) in [(false, 20), (true, 30), (false, 40)] {
            assert!(!own.muted(read, t + MS * ms));
        }
        assert!(own.muted(true, t + MS * 10 + LATE));
    }
}
