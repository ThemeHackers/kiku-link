//! Keeps the cable as fast as the reading program plays.
//!
//! The cable runs on the PC's clock, and headphones on their own. A
//! difference of 100 ppm is 360 ms in an hour: the program's buffer would run
//! full or empty. The program sends the difference to the driver
//! ([`ioctl::SET_RATE`](crate::ioctl::SET_RATE)), and the speaker then runs
//! faster or slower by that much, so nothing has to be resampled.
//!
//! A program that does not know the difference can find it from how full its
//! buffer is ([`Control`]).

/// The largest correction, in parts per billion: 1000 ppm. Audio clocks are
/// off by 100 ppm at most, usually by less than 50.
pub const MAX_PPB: i32 = 1_000_000;

/// How often [`Control`] gives a new correction
const EVERY_US: u64 = 1_000_000;
/// How quickly it reacts: slow enough that packets which come in lumps do
/// not matter, quick enough that a few ms of buffer last until it has settled
const SECONDS: i64 = 30;

/// Finds the correction that keeps a buffer at its target: a PI controller
#[derive(Debug, Clone)]
pub struct Control {
    target_us: i64,
    /// Sum and number of the fills since `since`
    sum: i64,
    count: i64,
    since: Option<u64>,
    /// The correction that lasts, in ppb
    steady: i64,
}

impl Control {
    /// `target_us`: how much audio the buffer is to hold on average
    pub fn new(target_us: u32) -> Self {
        Self { target_us: i64::from(target_us), sum: 0, count: 0, since: None, steady: 0 }
    }

    /// How much audio the buffer holds at `now_us`. Call it whenever a packet
    /// has just arrived: at other times, the fill also tells how long ago that
    /// was. Returns a new correction once per second,
    /// for [`ioctl::SET_RATE`](crate::ioctl::SET_RATE).
    pub fn observe(&mut self, now_us: u64, fill_us: u32) -> Option<i32> {
        self.sum += i64::from(fill_us);
        self.count += 1;
        let since = *self.since.get_or_insert(now_us);
        let elapsed = now_us.saturating_sub(since);
        if elapsed < EVERY_US {
            return None;
        }
        // Critically damped: the fill in us changes by one per second and ppm
        let missing = self.target_us - self.sum / self.count;
        (self.sum, self.count, self.since) = (0, 0, Some(now_us));
        let max = i64::from(MAX_PPB);
        // A pause of the program is no long time in which the fill was wrong
        let ms = elapsed.min(2 * EVERY_US).cast_signed() / 1000;
        self.steady = (self.steady + missing * ms / (SECONDS * SECONDS)).clamp(-max, max);
        Some((self.steady + missing * 2000 / SECONDS).clamp(-max, max) as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_that_empties_makes_the_cable_faster() {
        let after = |fill: u32| {
            let mut c = Control::new(20_000);
            (0..=100u64).filter_map(|i| c.observe(i * 100_000, fill)).last().unwrap()
        };
        assert_eq!(after(20_000), 0);
        assert!(after(10_000) > 100_000);
        assert!(after(30_000) < -100_000);
    }

    #[test]
    fn the_correction_stays_in_range_and_comes_back() {
        let mut c = Control::new(20_000);
        let mut last = |from: u64, to: u64, fill| {
            (from..to).filter_map(|i| c.observe(i * 100_000, fill)).inspect(|r| assert!(r.abs() <= MAX_PPB)).last()
        };
        assert_eq!(last(0, 36_000, 0), Some(MAX_PPB));
        // An hour at the limit does not take an hour to undo
        assert!(last(36_000, 37_200, 60_000).unwrap() < 0);
    }
}
