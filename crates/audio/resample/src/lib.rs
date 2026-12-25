//! Rate conversion for an audio backend whose system does not convert: a
//! polyphase windowed-sinc resampler for interleaved float frames, used by
//! audio-capture and audio-render.
//!
//! The low-pass sits below the lower of the two Nyquist frequencies, so a
//! lower rate does not alias and a higher one gets no images. The level is
//! flat up to about 85 % of that Nyquist frequency.
//!
//! [`Resampler::process`] runs in an audio callback: it takes no lock, its
//! work grows with the packet only, and it does not allocate as long as a
//! packet fits the size given to [`Resampler::new`].

#![forbid(unsafe_code)]

use std::f64::consts::PI;

/// Zero crossings of the sinc on each side of its centre, at the cut-off
const ZERO_CROSSINGS: f64 = 32.0;
/// Cut-off as a fraction of the lower Nyquist frequency
const ROLLOFF: f64 = 0.93;
/// Kaiser window beta (about 80 dB stop band)
const KAISER_BETA: f64 = 8.6;
/// Most filter phases kept. The usual rates need at most 640; a ratio that
/// needs more uses the phase before its exact position.
const MAX_PHASES: usize = 1024;

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Modified Bessel function of the first kind, order 0
fn bessel_i0(x: f64) -> f64 {
    let q = x * x / 4.0;
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..64 {
        term *= q / f64::from(k * k);
        sum += term;
    }
    sum
}

#[derive(Debug)]
/// A streaming converter between two fixed rates
pub struct Resampler {
    channels: usize,
    /// One output frame moves the input by `step + step_rem / den` frames
    step: usize,
    step_rem: usize,
    den: usize,
    phases: usize,
    /// Half the filter's length, in input frames
    half: usize,
    /// `phases` rows of `2 * half` coefficients
    table: Vec<f32>,
    /// Input frames still needed, interleaved
    buf: Vec<f32>,
    /// The next output's position in `buf`: `pos + frac / den` frames
    pos: usize,
    frac: usize,
}

impl Resampler {
    /// From `from` Hz to `to` Hz (neither 0), for packets of up to
    /// `max_frames` frames
    pub fn new(from: u32, to: u32, channels: usize, max_frames: usize) -> Resampler {
        let g = gcd(from, to).max(1);
        let (num, den) = ((from / g) as usize, (to / g).max(1) as usize);
        let phases = den.min(MAX_PHASES);
        // In cycles per input frame
        let cutoff = 0.5 * (f64::from(to) / f64::from(from)).min(1.0) * ROLLOFF;
        let half = (ZERO_CROSSINGS / (2.0 * cutoff)).ceil() as usize;
        let taps = 2 * half;
        let mut table = Vec::with_capacity(phases * taps);
        for p in 0..phases {
            let offset = p as f64 / phases as f64;
            let row: Vec<f64> = (0..taps)
                .map(|k| {
                    // From input frame k of the window to the output's position
                    let u = offset + (half - 1) as f64 - k as f64;
                    let x = 2.0 * PI * cutoff * u;
                    let sinc = if x.abs() < 1e-12 { 1.0 } else { x.sin() / x };
                    let r = u / half as f64;
                    sinc * bessel_i0(KAISER_BETA * (1.0 - r * r).max(0.0).sqrt())
                })
                .collect();
            // Unity gain at DC for every phase
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|c| (c / sum) as f32));
        }
        let mut r = Resampler {
            channels,
            step: num / den,
            step_rem: num % den,
            den,
            phases,
            half,
            table,
            buf: Vec::with_capacity((max_frames + 2 * taps) * channels),
            pos: 0,
            frac: 0,
        };
        r.reset();
        r
    }

    /// The delay in input frames: how far past an output's position the
    /// filter reaches, and so how much input it keeps back
    pub fn latency(&self) -> usize {
        self.half
    }

    /// Forgets the audio so far: what follows does not continue it
    pub fn reset(&mut self) {
        // The first output lines up with the first input frame; the filter
        // reaches this far before it
        self.buf.clear();
        self.buf.resize((self.half - 1) * self.channels, 0.0);
        self.pos = self.half - 1;
        self.frac = 0;
    }

    /// Converts `input` and appends the frames that are complete to `out`.
    /// The last frames of `input` come out with the next packet.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        match self.channels {
            1 => self.convert(out, |row, window, out| out.extend_from_slice(&filter::<1>(row, window))),
            2 => self.convert(out, |row, window, out| out.extend_from_slice(&filter::<2>(row, window))),
            6 => self.convert(out, |row, window, out| out.extend_from_slice(&filter::<6>(row, window))),
            8 => self.convert(out, |row, window, out| out.extend_from_slice(&filter::<8>(row, window))),
            ch => self.convert(out, |row, window, out| {
                out.extend((0..ch).map(|c| filter_channel(row, window, c, ch)));
            }),
        }
    }

    /// Makes the frames `buf` is complete for. `filter` appends one frame
    /// from a row of the table and the input frames under it.
    #[inline(always)]
    fn convert(&mut self, out: &mut Vec<f32>, filter: impl Fn(&[f32], &[f32], &mut Vec<f32>)) {
        let (ch, taps) = (self.channels, 2 * self.half);
        let frames = self.buf.len() / ch;
        while self.pos + self.half < frames {
            let phase = self.frac * self.phases / self.den;
            let row = &self.table[phase * taps..(phase + 1) * taps];
            let start = (self.pos + 1 - self.half) * ch;
            let window = &self.buf[start..start + taps * ch];
            filter(row, window, out);
            self.pos += self.step;
            self.frac += self.step_rem;
            if self.frac >= self.den {
                self.frac -= self.den;
                self.pos += 1;
            }
        }
        // `pos` can lie past the input when the step is long
        let done = (self.pos + 1 - self.half).min(frames);
        self.buf.drain(..done * ch);
        self.pos -= done;
    }
}

/// One frame of `C` channels. The channels are summed side by side, which
/// the compiler can do in one vector; each channel still adds its products
/// in the order [`filter_channel`] does, so the result is the same bits.
#[inline(always)]
fn filter<const C: usize>(row: &[f32], window: &[f32]) -> [f32; C] {
    // -0.0 is what `Iterator::sum` starts from
    let mut sums = [-0.0f32; C];
    for (k, frame) in row.iter().zip(window.as_chunks::<C>().0) {
        for (sum, s) in sums.iter_mut().zip(frame) {
            *sum += k * s;
        }
    }
    sums
}

/// Channel `c` of a frame of `ch` channels
fn filter_channel(row: &[f32], window: &[f32], c: usize, ch: usize) -> f32 {
    row.iter().zip(window[c..].iter().step_by(ch)).map(|(k, s)| k * s).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_side_by_side_give_the_same_bits_as_one_by_one() {
        fn check<const C: usize>(from: u32, to: u32) {
            let r = Resampler::new(from, to, C, 1);
            let taps = 2 * r.half;
            // Loud, quiet, negative and zero samples, no pattern in them
            let mut x = 0x2545_F491u32;
            let window: Vec<f32> = (0..taps * C)
                .map(|i| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    let scale = [1.0, 1e-4, 0.0, 1e-20][i % 4];
                    (f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0) as f32 * scale
                })
                .collect();
            for window in [window, vec![0.0; taps * C], vec![-0.0; taps * C]] {
                for row in r.table.chunks_exact(taps) {
                    let together = filter::<C>(row, &window).map(f32::to_bits);
                    let single: [u32; C] = std::array::from_fn(|c| filter_channel(row, &window, c, C).to_bits());
                    assert_eq!(together, single, "{from} -> {to}, {C} channels");
                }
            }
        }
        for (from, to) in [(48_000, 44_100), (44_100, 48_000), (16_000, 48_000), (192_000, 44_100)] {
            check::<1>(from, to);
            check::<2>(from, to);
            check::<6>(from, to);
            check::<8>(from, to);
        }
    }

    #[test]
    fn more_channels_are_each_converted_on_their_own() {
        let mono = |c: usize| (0..960).map(|n| ((n * (c + 3)) as f32 * 0.01).sin()).collect::<Vec<f32>>();
        let one = |input: &[f32]| {
            let (mut r, mut out) = (Resampler::new(48_000, 44_100, 1, 960), Vec::new());
            r.process(input, &mut out);
            out
        };
        let channels: Vec<Vec<f32>> = (0..5).map(mono).collect();
        let input: Vec<f32> = (0..960).flat_map(|n| channels.iter().map(move |c| c[n])).collect();
        let (mut r, mut out) = (Resampler::new(48_000, 44_100, 5, 960), Vec::new());
        r.process(&input, &mut out);
        for (c, input) in channels.iter().enumerate() {
            let got: Vec<f32> = out.iter().skip(c).step_by(5).copied().collect();
            assert_eq!(got, one(input), "channel {c}");
        }
    }

    /// Stereo: the tone left, its negative at half the level right
    fn tone(rate: u32, hz: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|n| {
                let v = (2.0 * PI * hz * n as f64 / f64::from(rate)).sin() as f32;
                [v, -0.5 * v]
            })
            .collect()
    }

    fn convert(from: u32, to: u32, input: &[f32], packet: usize) -> Vec<f32> {
        let mut r = Resampler::new(from, to, 2, packet);
        let mut out = Vec::new();
        for p in input.chunks(packet * 2) {
            r.process(p, &mut out);
        }
        out
    }

    #[test]
    fn a_tone_keeps_its_pitch_level_place_and_channels() {
        for (from, to) in [(48_000, 44_100), (44_100, 48_000), (96_000, 48_000), (192_000, 44_100), (48_000, 16_000)] {
            let out = convert(from, to, &tone(from, 1000.0, from as usize / 20), 512);
            let want = tone(to, 1000.0, out.len() / 2);
            // The start holds the filter's run-in
            for (i, (a, b)) in out.iter().zip(&want).enumerate().skip(400) {
                assert!((a - b).abs() < 1e-3, "{from} -> {to}, sample {i}: {a} for {b}");
            }
        }
    }

    #[test]
    fn the_length_follows_the_rates() {
        for (from, to) in [(48_000u32, 44_100u32), (44_100, 48_000), (192_000, 44_100), (8_000, 192_000)] {
            let out = convert(from, to, &tone(from, 100.0, from as usize / 10), 441).len() / 2;
            // Short by the filter's reach at the end only
            let short = to as usize / 10 - out;
            assert!(short <= to as usize / 200 + 1, "{from} -> {to}: {short} frames short");
        }
    }

    #[test]
    fn what_the_lower_rate_cannot_hold_is_removed() {
        let out = convert(96_000, 44_100, &tone(96_000, 30_000.0, 9600), 512);
        let peak = out[1000..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak < 1e-3, "{peak}");
    }

    /// Level of the `hz` part of the left channel in dB, 0 dB being full
    /// scale: one bin of a DFT with a Hann window
    fn level_db(stereo: &[f32], rate: u32, hz: f64) -> f64 {
        let frames = stereo.len() / 2;
        let (mut re, mut im, mut weight) = (0.0, 0.0, 0.0);
        for (n, frame) in stereo.as_chunks::<2>().0.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * PI * n as f64 / frames as f64).cos();
            let a = 2.0 * PI * hz * n as f64 / f64::from(rate);
            re += w * f64::from(frame[0]) * a.cos();
            im += w * f64::from(frame[0]) * a.sin();
            weight += w;
        }
        20.0 * (2.0 * re.hypot(im) / weight).max(1e-12).log10()
    }

    #[test]
    fn a_tone_leaves_no_images_or_aliases() {
        // (from, to, tone, where a converter without a low-pass puts copies)
        let cases: [(u32, u32, f64, &[f64]); 5] = [
            (16_000, 48_000, 1000.0, &[15_000.0, 17_000.0]),
            (16_000, 48_000, 6500.0, &[9500.0, 22_500.0]),
            (48_000, 44_100, 1000.0, &[2900.0, 4900.0]),
            (48_000, 44_100, 18_000.0, &[14_100.0, 21_900.0]),
            (44_100, 48_000, 18_000.0, &[21_900.0]),
        ];
        for (from, to, hz, copies) in cases {
            let out = convert(from, to, &tone(from, hz, from as usize / 2), 480);
            // Past the filter's run-in
            let out = &out[to as usize / 10..];
            let level = level_db(out, to, hz);
            assert!(level.abs() < 0.1, "{from} -> {to}: {hz} Hz at {level:.2} dB");
            for &copy in copies {
                let level = level_db(out, to, copy);
                println!("{from} -> {to}: {hz} Hz leaves {level:.1} dB at {copy} Hz");
                assert!(level < -80.0, "{from} -> {to}: {hz} Hz leaves {level:.1} dB at {copy} Hz");
            }
        }
        // 23 kHz does not fit 44.1 kHz and would fold to 21.1 kHz
        let out = convert(48_000, 44_100, &tone(48_000, 23_000.0, 24_000), 480);
        let level = level_db(&out[4410..], 44_100, 21_100.0);
        println!("48000 -> 44100: 23 kHz folds to 21.1 kHz at {level:.1} dB");
        assert!(level < -80.0, "{level:.1} dB");
    }

    #[test]
    fn the_length_does_not_drift() {
        for (from, to) in [(16_000u32, 48_000u32), (48_000, 44_100), (44_100, 48_000)] {
            let mut r = Resampler::new(from, to, 1, 441);
            let (mut read, mut made) = (0u64, 0u64);
            let mut out = Vec::new();
            while read < u64::from(from) * 60 {
                out.clear();
                r.process(&[0.0; 441], &mut out);
                read += 441;
                made += out.len() as u64;
                // The input that is not converted yet stays the filter's
                // reach, give or take an output's step
                let converted = made as f64 * f64::from(from) / f64::from(to);
                let kept = read as f64 - converted;
                let reach = r.latency() as f64;
                assert!((reach - 2.0..=reach + 2.0).contains(&kept), "{from} -> {to}: {kept} after {read}");
            }
        }
    }

    #[test]
    fn the_delay_is_short() {
        let ms = |from: u32, to: u32| Resampler::new(from, to, 1, 1).latency() as f64 * 1000.0 / f64::from(from);
        assert!(ms(16_000, 48_000) < 2.2, "{}", ms(16_000, 48_000));
        assert!(ms(48_000, 44_100) < 0.8, "{}", ms(48_000, 44_100));
    }

    #[test]
    fn packet_sizes_do_not_matter() {
        for (from, to) in [(48_000, 44_100), (16_000, 48_000)] {
            let input = tone(from, 440.0, 1200);
            let whole = convert(from, to, &input, 1200);
            for packet in [1, 7, 128, 512] {
                assert_eq!(convert(from, to, &input, packet), whole, "{from} -> {to}, packets of {packet}");
            }
        }
    }

    #[test]
    fn a_reset_forgets_the_audio_before_it() {
        let mut r = Resampler::new(48_000, 44_100, 2, 480);
        let mut out = Vec::new();
        r.process(&tone(48_000, 1000.0, 480), &mut out);
        r.reset();
        out.clear();
        r.process(&[0.0; 960], &mut out);
        assert!(!out.is_empty() && out.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn packets_of_the_expected_size_do_not_allocate() {
        let mut r = Resampler::new(48_000, 44_100, 2, 512);
        let capacity = r.buf.capacity();
        let mut out = Vec::with_capacity(4096);
        for _ in 0..50 {
            out.clear();
            r.process(&[0.1; 1024], &mut out);
        }
        assert_eq!((r.buf.capacity(), out.capacity()), (capacity, 4096));
    }
}
