//! Classic surround's delay measurement: short clicks added to a stream's
//! left and right channel on a schedule of the performance counter, which every
//! process of the machine shares. Each core's encode threads add them at the
//! frames captured at the clicks' times (the capture ring knows when its
//! frames came), so a microphone at the listener hears when each speaker
//! plays what was captured at a known moment: the speakers' delays against
//! each other, whichever core and adapter they are on.
//!
//! Process-wide and off by default (one atomic load per round).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The clicks' schedule: every `period_us` from `epoch_us` (µs on
/// [`now_us`]), the left channel's `left_us` and the right's `right_us`
/// later (none: no click on that side)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub epoch_us: u64,
    pub period_us: u64,
    pub left_us: Option<u64>,
    pub right_us: Option<u64>,
}

static ON: AtomicBool = AtomicBool::new(false);
static SCHEDULE: Mutex<Option<Schedule>> = Mutex::new(None);
/// Classic surround's rear as a second stream of this process (its lanes
/// 2 and 3): its own schedule
static REAR: Mutex<Option<Schedule>> = Mutex::new(None);

/// The click's length
pub const CLICK_MS: f64 = 4.0;
/// Its level (a quarter of full scale: audible, never loud)
const LEVEL: f32 = 0.25;
/// Its sweep (Hz): through what any speaker plays
const FROM_HZ: f64 = 1_000.0;
const TO_HZ: f64 = 5_000.0;

/// One moment on the two clocks: this process's [`Instant`], and the µs of
/// the clock every process of this PC shares
static SHARED_CLOCK: OnceLock<(Instant, u64)> = OnceLock::new();

/// Ties [`now_us`] to the clock every process of this PC shares: `us` was
/// that clock's time at `at`. The core sets it once at start, before any
/// stream, so this crate stays free of Win32. It hands over a moment, not a
/// function: [`now_us`] runs once per captured buffer, and calls nothing
/// but [`Instant::now`] there (the same performance counter on Windows).
pub fn set_shared_clock(at: Instant, us: u64) {
    let _ = SHARED_CLOCK.set((at, us));
}

/// Now in µs on the performance counter: never set or slewed by time sync,
/// and the same in every process of this PC (both cores of classic
/// surround) once [`set_shared_clock`] was called; until then the µs since
/// the first call
pub fn now_us() -> u64 {
    static OWN_CLOCK: OnceLock<(Instant, u64)> = OnceLock::new();
    let (at, us) = *SHARED_CLOCK.get().unwrap_or_else(|| OWN_CLOCK.get_or_init(|| (Instant::now(), 0)));
    us + at.elapsed().as_micros() as u64
}

/// Starts (or with none stops) the clicks of this process's streams
pub fn set(s: Option<Schedule>) {
    *SCHEDULE.lock().unwrap_or_else(|e| e.into_inner()) = s;
    ON.store(s.is_some(), Ordering::Release);
}

pub fn schedule() -> Option<Schedule> {
    if !ON.load(Ordering::Acquire) {
        return None;
    }
    *SCHEDULE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The rear's clicks when it is a second stream of this process (none:
/// the rear plays elsewhere, or no clicks)
pub fn set_rear(s: Option<Schedule>) {
    *REAR.lock().unwrap_or_else(|e| e.into_inner()) = s;
}

/// The schedule of a stream whose lanes start at `first`: the rear's own
/// when set here, else this process's
pub fn schedule_for(first: usize) -> Option<Schedule> {
    let s = schedule()?;
    if first >= 2
        && let Some(r) = *REAR.lock().unwrap_or_else(|e| e.into_inner())
    {
        return Some(r);
    }
    Some(s)
}

/// The click's sample `i` of `len` (a Hann-windowed sweep)
pub fn click_sample(i: usize, len: usize) -> f32 {
    if len < 2 || i >= len {
        return 0.0;
    }
    let x = i as f64 / (len - 1) as f64;
    // A linear sweep over the click's length
    let (f0, f1) = (FROM_HZ, TO_HZ);
    let window = 0.5 - 0.5 * (std::f64::consts::TAU * x).cos();
    let phase = std::f64::consts::TAU * (f0 * x + 0.5 * (f1 - f0) * x * x) * (CLICK_MS / 1000.0);
    (LEVEL as f64 * window * phase.sin()) as f32
}

/// The tone under the clicks: speakers that sleep in silence (and miss a
/// click's start waking) get audio all along. Deep (below what small
/// speakers play), far below the clicks' sweep: the microphone's match does
/// not take it for a click
pub const WAKE_HZ: f64 = 40.0;
const WAKE_LEVEL: f64 = 0.03;

/// The tone set (Hz, level as a fraction of full scale; 0 Hz: none)
static WAKE: Mutex<(f64, f64)> = Mutex::new((WAKE_HZ, WAKE_LEVEL));

/// Sets the tone: `hz` (none: off) at `db` dBFS
pub fn set_wake(tone: Option<(u32, i16)>) {
    let w = tone.map_or((0.0, 0.0), |(hz, db)| (f64::from(hz), 10f64.powf(f64::from(db) / 20.0)));
    *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = w;
}

/// The tone in force: none when off or above what `rate` carries
fn wake(rate: u32) -> Option<(f64, f64)> {
    let (hz, level) = *WAKE.lock().unwrap_or_else(|e| e.into_inner());
    (hz > 0.0 && level > 0.0 && hz < f64::from(rate) / 2.0).then_some((hz, level))
}

/// Adds the wake tone to a round (both channels), its phase from the
/// capture time, so rounds join up
pub fn apply_wake(rate: u32, first_us: u64, frames: usize, mut add: impl FnMut(usize, usize, f32)) {
    let Some((hz, level)) = wake(rate) else { return };
    // The phase at the round's first frame, from the time within the tone's
    // whole cycles (no precision lost on a large clock)
    let cycle_us = 1e6 / hz;
    let t0 = (first_us as f64 % cycle_us) / 1e6;
    for f in 0..frames {
        let t = t0 + f as f64 / f64::from(rate);
        let v = (level * (std::f64::consts::TAU * hz * t).sin()) as f32;
        add(f, 0, v);
        add(f, 1, v);
    }
}

/// The click at `rate` (Hz) as samples
pub fn click(rate: u32) -> Vec<f32> {
    let len = (f64::from(rate) * CLICK_MS / 1000.0).round() as usize;
    (0..len).map(|i| click_sample(i, len)).collect()
}

/// Adds the clicks due in a round: `frames` interleaved frames of `ch`
/// channels (the first two the left and right), its first captured at
/// `first_us`, at `rate`. `add(frame, channel, value)` adds to a sample.
pub fn apply(s: &Schedule, rate: u32, first_us: u64, frames: usize, mut add: impl FnMut(usize, usize, f32)) {
    if rate == 0 || frames == 0 || s.period_us == 0 {
        return;
    }
    let len = (f64::from(rate) * CLICK_MS / 1000.0).round() as usize;
    let us_per_frame = 1e6 / f64::from(rate);
    let round_end_us = first_us + (frames as f64 * us_per_frame) as u64;
    for (side, off) in [(0, s.left_us), (1, s.right_us)] {
        let Some(off) = off else { continue };
        let start = s.epoch_us + off;
        // The clicks that may overlap the round: from the one before it
        let click_us = (CLICK_MS * 1000.0) as u64 + s.period_us;
        let from = first_us.saturating_sub(click_us);
        let mut k = if from <= start { 0 } else { (from - start) / s.period_us };
        loop {
            let at = start + k * s.period_us;
            if at >= round_end_us {
                break;
            }
            // The round's frame the click starts at (may be before it)
            let j0 = ((at as f64 - first_us as f64) / us_per_frame).round() as i64;
            for i in 0..len {
                let j = j0 + i as i64;
                if j >= 0 && (j as usize) < frames {
                    add(j as usize, side, click_sample(i, len));
                }
            }
            k += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wake_tone_is_quiet_and_joins_up_between_rounds() {
        let rate = 48_000;
        // One round of 481 frames, and a round starting at its last frame
        let mut a = vec![0f32; 481];
        apply_wake(rate, 1_000_000, 481, |f, c, v| {
            if c == 0 {
                a[f] = v;
            }
        });
        let mut b = 0f32;
        apply_wake(rate, 1_010_000, 1, |_, c, v| {
            if c == 0 {
                b = v;
            }
        });
        assert!(a.iter().all(|v| v.abs() <= 0.0301));
        assert!(a.iter().any(|v| v.abs() > 0.029));
        assert!((b - a[480]).abs() < 1e-3, "{b} {}", a[480]);
        // Set: off adds nothing; 100 Hz at -20 dBFS peaks at a tenth
        set_wake(None);
        let mut n = 0;
        apply_wake(rate, 1_000_000, 480, |_, _, _| n += 1);
        assert_eq!(n, 0);
        set_wake(Some((100, -20)));
        let mut peak = 0f32;
        apply_wake(rate, 1_000_000, 480, |_, _, v| peak = peak.max(v.abs()));
        assert!((0.099..=0.1001).contains(&peak), "{peak}");
        set_wake(Some((40, -30)));
    }

    #[test]
    fn a_click_lands_on_the_frame_captured_at_its_time() {
        let s = Schedule { epoch_us: 1_000_000, period_us: 1_000_000, left_us: Some(0), right_us: Some(500_000) };
        let rate = 48_000;
        // A round of 10 ms captured from 1.5 s - 1 ms: the right click at 1 ms in
        let first = 1_499_000;
        let mut hits = Vec::new();
        apply(&s, rate, first, 480, |f, c, v| {
            if v != 0.0 {
                hits.push((f, c));
            }
        });
        assert!(hits.iter().all(|&(_, c)| c == 1));
        let first_frame = hits.iter().map(|&(f, _)| f).min().unwrap();
        assert!((47..=49).contains(&first_frame), "{first_frame}");
        // None in a round between the clicks
        let mut none = 0;
        apply(&s, rate, 1_200_000, 480, |_, _, _| none += 1);
        assert_eq!(none, 0);
    }

    #[test]
    fn the_click_is_short_and_quiet() {
        let c = click(48_000);
        assert_eq!(c.len(), 192);
        assert!(c.iter().all(|v| v.abs() <= 0.25));
        assert!(c.iter().any(|v| v.abs() > 0.1));
    }
}
