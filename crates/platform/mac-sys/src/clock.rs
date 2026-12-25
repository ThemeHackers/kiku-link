//! The clock every process of this Mac shares.

use std::time::Instant;

/// Microseconds on CLOCK_UPTIME_RAW: the same in every process until the Mac
/// restarts, and nobody can set it. It stands still while the Mac sleeps.
/// `Instant` reads this clock on macOS (library/std/src/sys/time/unix.rs).
pub fn uptime_us() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid out pointer. The call fails only for a clock macOS does
    // not know; it has had this one since 10.12.
    unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut time) };
    time.tv_sec.cast_unsigned() * 1_000_000 + time.tv_nsec.cast_unsigned() / 1_000
}

/// One moment as an [`Instant`] and as [`uptime_us`]. The thread can lose the
/// CPU between the two reads: the closest of a few pairs is taken.
pub fn steady_moment() -> (Instant, u64) {
    let read = || {
        let before = Instant::now();
        let us = uptime_us();
        let gap = before.elapsed();
        (gap, before + gap / 2, us)
    };
    let mut best = read();
    for _ in 0..7 {
        let next = read();
        if next.0 < best.0 {
            best = next;
        }
    }
    (best.1, best.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_clock_runs_as_instant_does() {
        let (at, us) = steady_moment();
        std::thread::sleep(Duration::from_millis(20));
        let (later, later_us) = steady_moment();
        let by_instant = (later - at).as_micros() as u64;
        assert!(us > 0 && later_us > us);
        assert!(by_instant.abs_diff(later_us - us) < 1_000, "{by_instant} us, {} us", later_us - us);
    }
}
