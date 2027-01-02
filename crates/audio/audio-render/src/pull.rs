//! Fills the buffers of a device that asks for audio (Core Audio and
//! PipeWire call back for each one) from a source that is read in blocks at the stream's own
//! rate. Nothing here blocks or allocates once made: it runs on the device's
//! real-time thread.

use resample::Resampler;

use crate::render::VoiceFeed;

/// Reads `C`-channel i16 frames at one rate and writes f32 frames at the
/// device's. At equal rates the samples pass unchanged. Otherwise a
/// band-limited converter makes them, which delays the audio by its filter's
/// reach: 2.2 ms from 16 kHz to 48 kHz, 0.8 ms from 48 kHz to 44.1 kHz. A
/// converted peak can pass full scale a little, as it does between the
/// samples of the source; it is left to the system, which mixes in float.
pub(crate) struct Puller<const C: usize> {
    /// None at equal rates
    resampler: Option<Resampler>,
    /// Where the source writes a block
    block: Vec<[i16; C]>,
    /// The same block in float, interleaved, for the resampler
    input: Vec<f32>,
    /// The block at the device's rate, interleaved, and the next sample to
    /// play from it
    ready: Vec<f32>,
    at: usize,
}

impl<const C: usize> Puller<C> {
    /// From a source at `rate` to a device at `device_rate`. The source is
    /// read 5 ms at a time.
    pub fn new(rate: u32, device_rate: u32) -> Puller<C> {
        let (rate, device_rate) = (rate.max(1), device_rate.max(1));
        let block = (rate as usize / 200).max(1);
        // One frame more: the position within the block rounds either way
        let most = (block as u64 * u64::from(device_rate)).div_ceil(u64::from(rate)) as usize + 1;
        Puller {
            resampler: (rate != device_rate).then(|| Resampler::new(rate, device_rate, C, block)),
            block: vec![[0; C]; block],
            input: Vec::with_capacity(block * C),
            ready: Vec::with_capacity(most * C),
            at: 0,
        }
    }

    /// Fills `data`, interleaved frames of `channels`. `source` fills all of
    /// the block it is given.
    pub fn fill(&mut self, data: &mut [f32], channels: usize, mut source: impl FnMut(&mut [[i16; C]])) {
        for frame in data.chunks_exact_mut(channels.max(1)) {
            // The first block can be shorter than the filter's reach and
            // give nothing yet
            while self.at == self.ready.len() {
                source(&mut self.block);
                self.convert();
            }
            let samples = &self.ready[self.at..self.at + C];
            place([samples[0], samples[C - 1]], frame);
            self.at += C;
        }
    }

    /// The source's block to `ready`
    fn convert(&mut self) {
        let samples = self.block.as_flattened().iter().map(|&s| f32::from(s) / 32768.0);
        self.ready.clear();
        self.at = 0;
        match &mut self.resampler {
            None => self.ready.extend(samples),
            Some(r) => {
                self.input.clear();
                self.input.extend(samples);
                r.process(&self.input, &mut self.ready);
            }
        }
    }
}

/// Fills `data`, interleaved frames of `channels`, with the microphone
pub(crate) fn fill_voice(feed: &mut VoiceFeed, data: &mut [f32], channels: usize) {
    let channels = channels.max(1);
    feed.request(data.len() / channels);
    for frame in data.chunks_exact_mut(channels) {
        place([feed.next_sample(); 2], frame);
    }
}

/// One device frame from left and right: they go to the first two channels,
/// a single channel gets their mean, the rest stay silent
pub(crate) fn place([l, r]: [f32; 2], frame: &mut [f32]) {
    match frame {
        [] => {}
        [mono] => *mono = (l + r) * 0.5,
        [left, right, rest @ ..] => {
            *left = l;
            *right = r;
            rest.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;
    use crate::render::pcm_channel;

    #[test]
    fn equal_rates_pass_the_samples_unchanged_to_the_front_pair() {
        let mut p = Puller::<2>::new(48_000, 48_000);
        let mut n = 0i16;
        let mut data = vec![1.0f32; 700 * 4];
        p.fill(&mut data, 4, |block| {
            for f in block {
                n += 1;
                *f = [n, -n];
            }
        });
        for (i, f) in data.as_chunks::<4>().0.iter().enumerate() {
            let v = (i + 1) as f32 / 32768.0;
            assert_eq!(*f, [v, -v, 0.0, 0.0], "frame {i}");
        }
    }

    #[test]
    fn one_channel_gets_the_mean() {
        let mut frame = [9.0];
        place([0.5, -0.25], &mut frame);
        assert_eq!(frame, [0.125]);
        place([0.5, -0.25], &mut []);
    }

    /// A tone of half the full scale through callbacks of `callback` frames:
    /// the left channel of a second at the device's rate, and the source
    /// frames read for it
    fn play<const C: usize>(rate: u32, device_rate: u32, hz: f64, callback: usize) -> (Vec<f32>, usize) {
        let mut p = Puller::<C>::new(rate, device_rate);
        let capacity = (p.input.capacity(), p.ready.capacity());
        let mut read = 0;
        let mut data = vec![0.0f32; device_rate as usize * 2];
        for part in data.chunks_mut(2 * callback) {
            p.fill(part, 2, |block| {
                for f in block {
                    let v = 0.5 * (TAU * hz * read as f64 / f64::from(rate)).sin();
                    *f = [(v * 32768.0).round() as i16; C];
                    read += 1;
                }
            });
        }
        assert_eq!((p.input.capacity(), p.ready.capacity()), capacity, "allocated while playing");
        assert!(data.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
        (data.into_iter().step_by(2).collect(), read)
    }

    /// Level of the `hz` part in dB, 0 dB being the tone of [`play`]: one bin
    /// of a DFT with a Hann window
    fn level_db(x: &[f32], rate: u32, hz: f64) -> f64 {
        let (mut re, mut im, mut weight) = (0.0, 0.0, 0.0);
        for (n, &v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (TAU * n as f64 / x.len() as f64).cos();
            let a = TAU * hz * n as f64 / f64::from(rate);
            re += w * f64::from(v) * a.cos();
            im += w * f64::from(v) * a.sin();
            weight += w;
        }
        20.0 * (2.0 * re.hypot(im) / weight / 0.5).max(1e-12).log10()
    }

    #[test]
    fn another_rate_keeps_the_place_and_the_level() {
        for (rate, device_rate) in [(16_000, 48_000), (48_000, 44_100)] {
            let (out, _) = play::<1>(rate, device_rate, 440.0, 471);
            // The start holds the filter's run-in
            for (i, &v) in out.iter().enumerate().skip(200) {
                let want = 0.5 * (TAU * 440.0 * i as f64 / f64::from(device_rate)).sin();
                assert!((f64::from(v) - want).abs() < 2e-4, "{rate} to {device_rate}, frame {i}: {v} {want}");
            }
        }
    }

    #[test]
    fn another_rate_leaves_no_images_or_aliases() {
        // (from, to, tone, where a converter without a low-pass puts copies)
        let cases: [(u32, u32, f64, &[f64]); 3] = [
            (16_000, 48_000, 6000.0, &[10_000.0, 22_000.0]),
            (48_000, 44_100, 1000.0, &[2900.0, 4900.0]),
            (48_000, 44_100, 17_000.0, &[13_100.0, 20_900.0]),
        ];
        for (rate, device_rate, hz, copies) in cases {
            let (out, _) = play::<2>(rate, device_rate, hz, 480);
            let out = &out[device_rate as usize / 10..];
            let level = level_db(out, device_rate, hz);
            assert!(level.abs() < 0.1, "{rate} to {device_rate}: {hz} Hz at {level:.2} dB");
            for &copy in copies {
                let level = level_db(out, device_rate, copy);
                println!("{rate} to {device_rate}: {hz} Hz leaves {level:.1} dB at {copy} Hz");
                assert!(level < -80.0, "{rate} to {device_rate}: {hz} Hz leaves {level:.1} dB at {copy} Hz");
            }
        }
        // 23 kHz does not fit 44.1 kHz and would fold to 21.1 kHz
        let (out, _) = play::<2>(48_000, 44_100, 23_000.0, 480);
        let level = level_db(&out[4410..], 44_100, 21_100.0);
        println!("48000 to 44100: 23 kHz folds to 21.1 kHz at {level:.1} dB");
        assert!(level < -80.0, "{level:.1} dB");
    }

    #[test]
    fn callback_sizes_do_not_matter() {
        for (rate, device_rate) in [(16_000, 48_000), (48_000, 44_100), (48_000, 48_000)] {
            let whole = play::<2>(rate, device_rate, 440.0, device_rate as usize);
            // A second needs a second of the source, the filter's reach, and
            // what is left of the last block
            let reach = whole.1 - rate as usize;
            assert!(reach <= rate as usize / 100, "{rate} to {device_rate}: {reach} frames more");
            for callback in [1, 15, 471, 512, 4096] {
                assert!(play::<2>(rate, device_rate, 440.0, callback) == whole, "{rate} to {device_rate}: {callback}");
            }
        }
    }

    #[test]
    fn the_microphone_plays_through_callbacks_at_the_device_rate() {
        // 16 kHz in 7.5 ms packets, prefill 40 ms; 48 kHz callbacks of 10 ms
        let (mut producer, queue) = pcm_channel(4000);
        let counters = queue.counters();
        let mut feed = VoiceFeed::for_device(queue, 16_000, 640, 48_000);
        let mut data = vec![0.0f32; 480 * 2];
        let mut credit = 0;
        for i in 0..1000 {
            credit += 160;
            while credit >= 120 {
                credit -= 120;
                assert_eq!(producer.push(&[8192; 120]), 120);
            }
            fill_voice(&mut feed, &mut data, 2);
            assert!(i < 8 || data.iter().all(|&s| (s - 0.25).abs() < 1e-4), "callback {i}");
        }
        let s = counters.stats();
        assert_eq!((s.underruns, s.overflow), (0, 0), "{s:?}");
    }
}
