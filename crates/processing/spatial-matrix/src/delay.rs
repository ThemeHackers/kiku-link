//! The outputs' delays that the user sets. They belong to the output
//! mapping, as in the processing chain a spatial module holds no audio back
//! for the outputs. They are still a part of their own here, between the
//! stereo width and the crossover, where the mixer has always applied them.
//!
//! What differs from the mapping's delay (`chain_api::OutputMap`): each lane
//! has its own, also the two lanes of one output, and it is a fraction of a
//! sample, interpolated.

use speaker_layout::LANES;

use crate::{MAX_DELAY_MS, MixSettings, Outputs};

pub(crate) struct Delays {
    rate: f32,
    /// Per lane: delay in samples
    delay: [f32; LANES],
    /// Per lane, the delay line (capacity `cap`), written at `pos`; empty
    /// for a lane that is not sent
    lines: [Vec<f32>; LANES],
    pos: usize,
    cap: usize,
}

impl Delays {
    /// At `rate` (Hz), nothing delayed. Allocates.
    ///
    /// Every lane that is sent keeps its last [`MAX_DELAY_MS`] also while it
    /// is not delayed, since a delay that is set takes effect with the audio
    /// from before. That is 94 KiB a lane at 48 kHz, written all the time,
    /// so the four lanes that two outputs never send have none.
    pub(crate) fn new(rate: u32, outputs: Outputs) -> Delays {
        let cap = (f64::from(MAX_DELAY_MS) / 1000.0 * f64::from(rate.max(1))).ceil() as usize + 2;
        Delays {
            rate: rate.max(1) as f32,
            delay: [0.0; LANES],
            lines: std::array::from_fn(|lane| vec![0.0; if lane < outputs.lanes_sent() { cap } else { 0 }]),
            pos: 0,
            cap,
        }
    }

    pub(crate) fn set(&mut self, s: &MixSettings) {
        for (d, ms) in self.delay.iter_mut().zip(s.delay_ms) {
            *d = (ms / 1000.0 * self.rate).min((self.cap - 2) as f32);
        }
    }

    /// The first two lanes are not delayed
    pub(crate) fn keeps_the_fronts(&self) -> bool {
        self.delay[..2] == [0.0; 2]
    }

    /// The delays over one frame of lanes, in place
    #[inline]
    pub(crate) fn apply(&mut self, s: &mut [f32; LANES]) {
        let (pos, cap) = (self.pos, self.cap);
        for ((x, line), d) in s.iter_mut().zip(&mut self.lines).zip(self.delay) {
            let Some(newest) = line.get_mut(pos) else { continue };
            *newest = *x;
            if d > 0.0 {
                // At most `cap - 2` (`set`), so both are within the line
                let di = d as usize;
                let fr = d - di as f32;
                let before = |n: usize| if pos >= n { pos - n } else { pos + cap - n };
                let a = line[before(di)];
                let b = line[before(di + 1)];
                *x = a + (b - a) * fr;
            }
        }
        self.pos = if pos + 1 == cap { 0 } else { pos + 1 };
    }

    /// Drops the delayed audio
    pub(crate) fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.pos = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shortest and longest delays and those between, against a list of
    /// all samples so far, past the line's end and with a delay that changes
    #[test]
    fn a_delay_plays_the_sample_that_long_ago() {
        for rate in [8_000u32, 44_100] {
            let mut delays = Delays::new(rate, Outputs::Surround);
            let cap = delays.cap;
            let mut all = vec![vec![0.0f32; cap]; LANES];
            for ms in [[0.0, 0.01, 1.0, 9.3, 499.99, MAX_DELAY_MS], [MAX_DELAY_MS, 499.99, 0.0, 0.5, 250.0, 0.0]] {
                delays.set(&MixSettings { delay_ms: ms, ..MixSettings::default() });
                for i in 0..cap + 50 {
                    let mut s: [f32; LANES] = std::array::from_fn(|l| ((i * 37 + l * 11) % 101) as f32 / 101.0 - 0.5);
                    for (a, x) in all.iter_mut().zip(s) {
                        a.push(x);
                    }
                    delays.apply(&mut s);
                    for ((a, got), ms) in all.iter().zip(s).zip(ms) {
                        let d = (ms / 1000.0 * rate as f32).min((cap - 2) as f32);
                        let newest = a.len() - 1;
                        let (x, y) = (a[newest - d as usize], a[newest - d as usize - 1]);
                        let want = if d > 0.0 { x + (y - x) * (d - d.floor()) } else { x };
                        assert_eq!(got.to_bits(), want.to_bits(), "{rate} Hz, {ms} ms, sample {i}");
                    }
                }
            }
        }
    }

    #[test]
    fn two_outputs_keep_only_their_own_lanes() {
        let held = |outputs| Delays::new(48_000, outputs).lines.iter().map(|l| l.len() * 4).sum::<usize>();
        assert_eq!(held(Outputs::Front), 2 * 24_002 * 4);
        assert_eq!(held(Outputs::Rear), 6 * 24_002 * 4);
    }
}
