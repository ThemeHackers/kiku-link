//! How fast the clock of a Bluetooth link runs against the PC's, from its
//! readings (Read Clock). A stream that is timed by the link's clock (aptX
//! Adaptive) is played on it, so BlueCaster's own cable can follow it: the
//! audio then neither piles up nor runs out.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Readings kept: more than ten minutes of them
const READINGS: usize = 150;
/// One reading is off by some ms, as the command waits its turn: this long
/// a time makes that a few ppm
const SHORTEST: Duration = Duration::from_secs(120);
/// A reading further off than this is of another clock (a role switch), or
/// the clock started over (every 23 hours)
const JUMP_US: i64 = 100_000;
/// Bluetooth and PC clocks are off by less, so more is an error
const MOST_PPM: f64 = 200.0;

/// Finds the difference between the two clocks
#[derive(Debug, Default)]
pub(crate) struct LinkClockRate {
    first: Option<(u32, Instant)>,
    /// µs since the first reading on the PC's clock, and how much further
    /// the link's clock came in that time
    readings: VecDeque<(i64, i64)>,
    ppm: i32,
}

impl LinkClockRate {
    /// The newest reading (the low 32 bits of the clock in µs, and when it
    /// was read), which may be the one from before. Returns how many ppm the
    /// link's clock is faster than the PC's; 0 until that is known.
    pub fn observe(&mut self, reading: Option<(u32, Instant)>) -> i32 {
        let Some((clock, at)) = reading else {
            *self = LinkClockRate::default();
            return 0;
        };
        let (first_clock, first_at) = *self.first.get_or_insert((clock, at));
        let elapsed = at.saturating_duration_since(first_at).as_micros() as i64;
        let last = self.readings.back().copied();
        if last.is_some_and(|(t, _)| t >= elapsed) {
            return self.ppm;
        }
        // Both wrap at 32 bits, and so does what is between them
        let ahead = i64::from(clock.wrapping_sub(first_clock).wrapping_sub(elapsed as u32).cast_signed());
        if (ahead - last.map_or(0, |(_, a)| a)).abs() > JUMP_US {
            *self = LinkClockRate { first: Some((clock, at)), readings: VecDeque::from([(0, 0)]), ppm: 0 };
            return 0;
        }
        if self.readings.len() == READINGS {
            self.readings.pop_front();
        }
        self.readings.push_back((elapsed, ahead));
        if elapsed - self.readings[0].0 >= SHORTEST.as_micros() as i64 {
            self.ppm = self.slope().clamp(-MOST_PPM, MOST_PPM).round() as i32;
        }
        self.ppm
    }

    /// Least squares, then again without the readings that came late, in ppm
    fn slope(&self) -> f64 {
        let (a, b) = line(self.readings.iter());
        let off = |&(t, d): &(i64, i64)| (d as f64 - a - b * t as f64).abs();
        let mean = self.readings.iter().map(off).sum::<f64>() / self.readings.len() as f64;
        line(self.readings.iter().filter(|&r| off(r) <= 2.0 * mean)).1 * 1e6
    }
}

/// The line through the points: its start and its slope
fn line<'a>(points: impl Iterator<Item = &'a (i64, i64)> + Clone) -> (f64, f64) {
    let n = points.clone().count().max(1) as f64;
    let (t, d) = points.clone().fold((0.0, 0.0), |(t, d), p| (t + p.0 as f64 / n, d + p.1 as f64 / n));
    let (mut tt, mut td) = (0.0, 0.0);
    for p in points {
        let x = p.0 as f64 - t;
        tt += x * x;
        td += x * (p.1 as f64 - d);
    }
    let slope = if tt > 0.0 { td / tt } else { 0.0 };
    (d - slope * t, slope)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Readings every 5 s of a clock `ppm` faster than the PC's. They come
    /// up to 3 ms late, and every ninth 20 ms.
    fn run(rate: &mut LinkClockRate, start: Instant, from_s: u64, to_s: u64, ppm: i64, base: u64) -> i32 {
        let mut last = 0;
        for s in (from_s..to_s).step_by(5) {
            let us = s * 1_000_000;
            let clock = base.wrapping_add_signed(us as i64 + us as i64 / 1_000_000 * ppm) as u32;
            let late = if s % 45 == 0 { 20_000 } else { s * 7919 % 3000 };
            let reading = Some((clock, start + Duration::from_micros(us + late)));
            last = rate.observe(reading);
            // The loop asks more often than there are readings
            assert_eq!(rate.observe(reading), last);
        }
        last
    }

    #[test]
    fn the_difference_is_found_and_kept_over_the_wrap() {
        let start = Instant::now();
        for ppm in [0, 35, -60] {
            let mut rate = LinkClockRate::default();
            assert_eq!(run(&mut rate, start, 0, 100, ppm, 1000), 0, "too early");
            let early = run(&mut rate, start, 100, 300, ppm, 1000);
            assert!((early - ppm as i32).abs() <= 8, "{early} for {ppm}");
            // The 32 bits wrap after 72 minutes
            let late = run(&mut rate, start, 300, 9000, ppm, 1000);
            assert!((late - ppm as i32).abs() <= 2, "{late} for {ppm}");
        }
    }

    #[test]
    fn another_clock_starts_over() {
        let start = Instant::now();
        let mut rate = LinkClockRate::default();
        assert_ne!(run(&mut rate, start, 0, 600, 50, 0), 0);
        assert_eq!(run(&mut rate, start, 600, 700, -50, 900_000_000), 0);
        let other = run(&mut rate, start, 700, 1500, -50, 900_000_000);
        assert!((other + 50).abs() <= 3, "{other}");
        // No reading any more: a role switch, or the link is gone
        assert_eq!(rate.observe(None), 0);
        assert!(rate.readings.is_empty());
    }

    #[test]
    fn nonsense_is_limited() {
        let mut rate = LinkClockRate::default();
        assert_eq!(run(&mut rate, Instant::now(), 0, 600, 5000, 0), 200);
    }
}
