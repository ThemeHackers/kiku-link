//! How fast a cable's time runs: as fast as the performance counter, or a
//! little faster or slower when the reading program asks for it. The program
//! plays on another clock, such as the one of headphones, and tells the driver
//! how far that is from the PC's (`audio_driver_proto::rate`).
//!
//! Both ends of the cable count the same time, so they stay together. Nothing
//! is resampled: the playing program just delivers its next packet sooner or
//! later.

/// Parts per billion
const BILLION: i128 = 1_000_000_000;

/// Turns the performance counter into a time that runs at another rate
#[derive(Debug, Clone, Copy, Default)]
pub struct Pace {
    /// How much faster than the counter, in parts per billion
    ppb: i32,
    /// The counter when the rate last changed
    counter: u64,
    /// The time then, in billionths of a tick: many changes in a row lose
    /// nothing
    time: i128,
}

impl Pace {
    fn speed(&self) -> i128 {
        BILLION + i128::from(self.ppb)
    }

    fn exact(&self, counter: u64) -> i128 {
        // Before the last change, the time stood where it was then
        self.time + i128::from(counter.saturating_sub(self.counter)) * self.speed()
    }

    /// The time at the counter value `counter`. Never goes back if `counter`
    /// does not.
    pub fn time(&self, counter: u64) -> u64 {
        u64::try_from(self.exact(counter) / BILLION).unwrap_or(u64::MAX)
    }

    /// The first counter value with this time; for a time before the last
    /// change, as if the rate had always been the present one
    pub fn counter(&self, time: u64) -> u64 {
        let left = i128::from(time) * BILLION - self.time;
        // Rounded up
        let ticks = -(-left).div_euclid(self.speed());
        u64::try_from(i128::from(self.counter) + ticks).unwrap_or(0)
    }

    /// Changes the rate from the counter value `counter` on, without a jump
    /// in the time.
    pub fn set(&mut self, counter: u64, ppb: i32) {
        let counter = counter.max(self.counter);
        *self = Self { ppb, counter, time: self.exact(counter) };
    }

    pub fn ppb(&self) -> i32 {
        self.ppb
    }

    /// How long a span of the time takes on the PC's clock, rounded up: a
    /// timer that comes too early would have to look again
    pub fn real(&self, span: u64) -> u64 {
        u64::try_from(-(-i128::from(span) * BILLION).div_euclid(self.speed())).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use audio_driver_proto::rate::{Control, MAX_PPB};

    use super::*;
    use crate::PacketClock;

    const FREQ: u64 = 10_000_000;
    const HOUR: u64 = 3600 * FREQ;

    #[test]
    fn without_a_correction_the_time_is_the_counter() {
        let pace = Pace::default();
        for counter in [0, 1, 77, HOUR, u64::MAX / 2] {
            assert_eq!((pace.time(counter), pace.counter(counter), pace.real(counter)), (counter, counter, counter));
        }
    }

    #[test]
    fn a_rate_is_exact_over_years() {
        let mut pace = Pace::default();
        pace.set(1000, 100_000);
        let year = 365 * 24 * HOUR;
        assert_eq!(pace.time(1000 + 10 * year), 1000 + 10 * year + 10 * year / 10_000);
        pace.set(1000, -MAX_PPB);
        assert_eq!(pace.time(1000 + 10 * year), 1000 + 10 * year - 10 * year / 1000);
    }

    #[test]
    fn changes_neither_jump_nor_lose_anything() {
        let mut pace = Pace::default();
        let (mut counter, mut last) = (0, 0);
        // As often faster as slower: in the end the time is the counter again
        for i in 0..100_000 {
            pace.set(counter, if i % 2 == 0 { 333_333 } else { -333_333 });
            assert!((0..=1).contains(&(pace.time(counter) - last)), "a jump at {counter}");
            counter += 1_003;
            let time = pace.time(counter);
            assert!((1_002..=1_004).contains(&(time - last)));
            last = time;
        }
        assert_eq!(last, counter);
        // A counter value from before the change does not take the time back
        assert!(pace.time(counter - 5_000) >= last - 1_004);
    }

    #[test]
    fn the_counter_comes_back() {
        for ppb in [0, 1, -1, 100_000, MAX_PPB, -MAX_PPB] {
            let mut pace = Pace::default();
            pace.set(5 * FREQ, ppb);
            for time in (5 * FREQ + 1_001..5 * FREQ + 100_000).step_by(997) {
                let counter = pace.counter(time);
                assert!(pace.time(counter) >= time && pace.time(counter - 1) < time, "{ppb}: {time}");
            }
            // Shortly before the change, a packet's end is off by next to nothing
            assert!(pace.counter(5 * FREQ - 100_000).abs_diff(5 * FREQ - 100_000) <= 101);
            for span in [1, 10_000, 33_000] {
                let start = 9 * FREQ + 1;
                assert!(pace.time(start + pace.real(span)) >= pace.time(start) + span);
            }
        }
    }

    /// The reading program's buffer, over `hours`: the cable fills it in
    /// packets of 10 ms, and headphones empty it, also by 10 ms at a time, whose
    /// clock is `ppm(hour)` off. Returns the fullest and the emptiest it was after ten minutes, in
    /// ms, and the last correction in ppm.
    fn play(hours: u64, start: f64, correct: bool, ppm: impl Fn(f64) -> f64) -> (f64, f64, f64) {
        const TARGET: u32 = 40_000;
        let mut clock = PacketClock::new(FREQ, 48_000, 8, 480 * 8).unwrap();
        clock.run(0);
        let (mut pace, mut control) = (Pace::default(), Control::new(TARGET));
        let (mut filled, mut played) = (0, -start * 48.0);
        let (mut most, mut least) = (f64::MIN, f64::MAX);
        // The timer of a stream looks this often
        let step = 33_013;
        for counter in (0..hours * HOUR).step_by(step as usize) {
            let arrived = clock.packet(pace.time(counter)) * 480;
            let new = arrived > filled;
            filled = filled.max(arrived);
            let hour = counter as f64 / HOUR as f64;
            played += step as f64 / FREQ as f64 * 48_000.0 * (1.0 + ppm(hour) / 1e6);
            let fill = (filled as f64 - (played / 480.0).floor() * 480.0) / 48.0;
            if hour > 1.0 / 6.0 {
                (most, least) = (most.max(fill), least.min(fill));
            }
            let fill_us = (fill * 1000.0).max(0.0) as u32;
            if new && let Some(ppb) = control.observe(counter / 10, fill_us).filter(|_| correct) {
                pace.set(counter, ppb);
            }
        }
        (most, least, f64::from(pace.ppb()) / 1000.0)
    }

    #[test]
    fn hours_without_overflow_or_underrun() {
        for off in [-900.0, -100.0, -20.0, 0.0, 100.0, 300.0, 900.0] {
            let (most, least, ppm) = play(6, 40.0, true, |_| off);
            // One packet more or less than the target
            assert!(least >= 30.0 && most <= 50.0, "{off} ppm: {least:.1} to {most:.1} ms");
            assert!((ppm - off).abs() < 5.0, "{ppm} for {off}");
        }
    }

    #[test]
    fn a_clock_that_warms_up_is_followed() {
        let warm = |hour: f64| 150.0 * (1.0 - (-hour * 4.0).exp()) + 10.0 * (hour * 9.0).sin();
        let (most, least, _) = play(6, 80.0, true, warm);
        assert!(least >= 30.0 && most <= 50.0, "{least:.1} to {most:.1} ms");
    }

    /// What the correction is for: without it, 100 ppm are 360 ms per hour
    #[test]
    fn without_a_correction_the_buffer_runs_away() {
        let (_, least, _) = play(1, 40.0, false, |_| 100.0);
        assert!(least < -300.0, "{least}");
    }
}
