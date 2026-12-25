//! Keeping the outputs in step: how much later each one gets the audio, and
//! the line that holds it back.

use std::collections::VecDeque;

/// `us` of audio at `rate`, in frames
pub(crate) fn frames_in(rate: u32, us: u32) -> usize {
    (u64::from(rate) * u64::from(us) / 1_000_000) as usize
}

/// "12 ms", "12.3 ms"
pub(crate) fn ms_text(us: u32) -> String {
    if us.is_multiple_of(1000) { format!("{} ms", us / 1000) } else { format!("{:.1} ms", f64::from(us) / 1000.0) }
}

/// How much later each headphone gets the audio (us): the stream's
/// (`primary`, its delay) and the further ones (`outs`: delay, developer
/// offset). A delay is what the headphone reports plus what the modules of
/// its encode thread take; one that reports nothing counts as 0. The
/// offset makes a headphone play that much later than the reports say;
/// the smallest addition is 0.
pub fn added_delays(primary: u32, outs: &[(u32, i32)]) -> (u32, Vec<u32>) {
    let mut added = Vec::with_capacity(outs.len());
    (added_delays_into(primary, outs, &mut added), added)
}

/// [`added_delays`] with the further ones' into `added` (no allocation once
/// it has room); returns the stream's
pub(crate) fn added_delays_into(primary: u32, outs: &[(u32, i32)], added: &mut Vec<u32>) -> u32 {
    let latest = i64::from(outs.iter().map(|&(r, _)| r).chain([primary]).max().unwrap_or(0));
    let raw = |&(r, off): &(u32, i32)| latest - i64::from(r) + i64::from(off);
    let primary_raw = latest - i64::from(primary);
    let min = outs.iter().map(raw).chain([primary_raw]).min().unwrap_or(0);
    added.clear();
    added.extend(outs.iter().map(|o| (raw(o) - min) as u32));
    (primary_raw - min) as u32
}

/// A delay line of whole frames: holds `target` bytes, releases the rest.
/// A longer delay inserts silence where it changes (the output goes on), a
/// shorter one skips audio.
#[derive(Default)]
pub(crate) struct DelayLine {
    buf: VecDeque<u8>,
    target: usize,
}

impl DelayLine {
    /// Nothing held back, and nothing to hold back
    pub(crate) fn idle(&self) -> bool {
        self.target == 0 && self.buf.is_empty()
    }

    pub(crate) fn set_target(&mut self, bytes: usize) {
        if bytes > self.target {
            self.buf.extend(std::iter::repeat_n(0u8, bytes - self.target));
        } else if bytes < self.target {
            let skip = (self.target - bytes).min(self.buf.len());
            self.buf.drain(..skip);
        }
        self.target = bytes;
    }

    /// Appends `data`; returns what is due now (empty while the delay fills)
    pub(crate) fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) {
        out.clear();
        let due = (self.buf.len() + data.len()).saturating_sub(self.target);
        // What was held first, then what goes straight through
        let held = due.min(self.buf.len());
        let (a, b) = self.buf.as_slices();
        out.extend_from_slice(&a[..held.min(a.len())]);
        out.extend_from_slice(&b[..held.saturating_sub(a.len())]);
        self.buf.drain(..held);
        let (through, keep) = data.split_at(due - held);
        out.extend_from_slice(through);
        self.buf.extend(keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headphones_that_play_sooner_get_the_audio_later() {
        // The stream's 150 ms, a further one 50 ms: that one 100 ms later
        assert_eq!(added_delays(150_000, &[(50_000, 0)]), (0, vec![100_000]));
        // A further one later than the stream's: the stream's delayed
        assert_eq!(added_delays(40_000, &[(200_000, 0), (100_000, 0)]), (160_000, vec![0, 100_000]));
        // No reports: nothing added
        assert_eq!(added_delays(0, &[(0, 0)]), (0, vec![0]));
        // An offset plays that one later...
        assert_eq!(added_delays(100_000, &[(100_000, 30_000)]), (0, vec![30_000]));
        // ...or sooner, the others then later, to a tenth of a millisecond
        assert_eq!(added_delays(100_000, &[(100_000, -300)]), (300, vec![0]));
    }

    /// Blocks and targets of every size, against a plain queue of bytes
    #[test]
    fn a_delay_line_gives_what_a_queue_gives() {
        let mut l = DelayLine::default();
        let (mut queue, mut target) = (Vec::<u8>::new(), 0usize);
        let (mut out, mut seed) = (vec![1, 2, 3], 7u32);
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as usize % below
        };
        for round in 0..5_000 {
            if random(20) == 0 {
                let new = random(300) * random(2);
                if new > target {
                    queue.extend(vec![0; new - target]);
                } else {
                    queue.drain(..(target - new).min(queue.len()));
                }
                target = new;
                l.set_target(new);
            }
            let data: Vec<u8> = (0..random(200)).map(|_| random(256) as u8).collect();
            queue.extend(&data);
            let due: Vec<u8> = queue.drain(..queue.len().saturating_sub(target)).collect();
            l.feed(&data, &mut out);
            assert_eq!(out, due, "round {round}");
            assert_eq!(l.idle(), target == 0 && queue.is_empty());
        }
    }

    /// A block of 10 ms (stereo float at 48 kHz) through the line, the best
    /// of many: `cargo test -p multi-output --release -- --ignored --nocapture bench_`
    #[test]
    #[ignore = "benchmark"]
    fn bench_delay_line() {
        let data = [7u8; 3840];
        for ms in [0, 100] {
            let mut l = DelayLine::default();
            l.set_target(ms * 384);
            let mut out = Vec::new();
            let best = (0..50_000)
                .map(|_| {
                    let t = std::time::Instant::now();
                    l.feed(std::hint::black_box(&data), &mut out);
                    std::hint::black_box(&out);
                    t.elapsed().as_nanos()
                })
                .min();
            println!("{ms} ms held back: {} ns", best.unwrap_or(0));
        }
    }

    #[test]
    fn a_delay_line_holds_its_target_and_changes_with_silence_or_a_skip() {
        let mut l = DelayLine::default();
        let mut out = Vec::new();
        l.set_target(4);
        l.feed(&[1, 2], &mut out);
        assert_eq!(out, [0, 0]);
        l.feed(&[3, 4], &mut out);
        assert_eq!(out, [0, 0]);
        l.feed(&[5, 6], &mut out);
        assert_eq!(out, [1, 2]);
        // Longer: silence where it changes, the audio goes on after it
        l.set_target(6);
        l.feed(&[7, 8], &mut out);
        assert_eq!(out, [3, 4]);
        l.feed(&[9, 10], &mut out);
        assert_eq!(out, [5, 6]);
        l.feed(&[11, 12], &mut out);
        assert_eq!(out, [0, 0]);
        // Shorter: skips the oldest (7 to 10)
        l.set_target(2);
        l.feed(&[13, 14], &mut out);
        assert_eq!(out, [11, 12]);
    }
}
