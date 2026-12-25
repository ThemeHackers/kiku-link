//! Noise gate, voice compressor, look-ahead peak limiter, and
//! stereo/multi-channel linked true-peak limiter.

use std::f64::consts::PI;

#[inline]
fn coef(ms: f32, sample_rate: f32) -> f32 {
    (-1.0 / (0.001 * ms * sample_rate)).exp()
}

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
pub fn lin_to_db(lin: f32) -> f32 {
    20.0 * lin.max(1e-9).log10()
}

/// Lowest threshold; the gate is bypassed at this value.
pub const GATE_OFF_DB: f32 = -80.0;

/// Noise gate with hysteresis and hold, so it does not chatter on word endings
/// the way the v1.x gate (a steep expander) did.
pub struct NoiseGate {
    env: f32,
    gain: f32,
    hold_left: u32,
    open: bool,
    env_attack: f32,
    env_release: f32,
    gain_open: f32,
    gain_close: f32,
    hold_samples: u32,
}

impl NoiseGate {
    const HYSTERESIS_DB: f32 = 4.0;
    const FLOOR: f32 = 0.0;

    pub fn new(sample_rate: f32) -> Self {
        NoiseGate {
            env: 0.0,
            gain: 1.0,
            hold_left: 0,
            open: true,
            env_attack: coef(0.5, sample_rate),
            env_release: coef(40.0, sample_rate),
            gain_open: coef(1.5, sample_rate),
            gain_close: coef(120.0, sample_rate),
            hold_samples: (0.120 * sample_rate) as u32,
        }
    }

    /// Returns whether the gate was open at the end of the block.
    pub fn process(&mut self, buf: &mut [f32], threshold_db: f32) -> bool {
        if threshold_db <= GATE_OFF_DB {
            self.open = true;
            self.gain = 1.0;
            return true;
        }
        let open_at = db_to_lin(threshold_db);
        let close_at = db_to_lin(threshold_db - Self::HYSTERESIS_DB);
        for s in buf.iter_mut() {
            let a = s.abs();
            let c = if a > self.env { self.env_attack } else { self.env_release };
            self.env = c * self.env + (1.0 - c) * a;

            if self.env >= open_at {
                self.open = true;
                self.hold_left = self.hold_samples;
            } else if self.env < close_at {
                if self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.open = false;
                }
            }

            let (target, c) = if self.open { (1.0, self.gain_open) } else { (Self::FLOOR, self.gain_close) };
            self.gain = c * self.gain + (1.0 - c) * target;
            *s *= self.gain;
        }
        self.open
    }

    /// Detector level in dBFS, for the UI meter.
    pub fn level_db(&self) -> f32 {
        lin_to_db(self.env)
    }
}

/// Voice compressor driven by a single amount (0..1): more amount means a
/// lower threshold, a higher ratio and more make-up gain, so quiet words come
/// up to the level of loud ones. Soft knee; the limiter after it catches the
/// attack overshoot.
pub struct Compressor {
    /// Smoothed gain reduction in dB (≥ 0).
    reduction_db: f32,
    makeup_db: f32,
    attack: f32,
    release: f32,
    makeup_coef: f32,
}

impl Compressor {
    const KNEE_DB: f32 = 6.0;

    pub fn new(sample_rate: f32) -> Self {
        Compressor {
            reduction_db: 0.0,
            makeup_db: 0.0,
            attack: coef(5.0, sample_rate),
            release: coef(150.0, sample_rate),
            makeup_coef: coef(30.0, sample_rate),
        }
    }

    /// Forgets the gain it had: the next block starts at unity
    pub fn reset(&mut self) {
        self.reduction_db = 0.0;
        self.makeup_db = 0.0;
    }

    /// (threshold dB, 1 − 1/ratio, make-up dB) for an amount.
    fn curve(amount: f32) -> (f32, f32, f32) {
        let a = amount.clamp(0.0, 1.0);
        let threshold = -12.0 - 18.0 * a;
        let ratio = 1.5 + 6.5 * a;
        let slope = 1.0 - 1.0 / ratio;
        // All of what a full-scale signal loses: the loudest speech stays
        // where it was and everything quieter comes up towards it. With only
        // half of it, speech kept its loudness and the effect was hard to hear.
        (threshold, slope, -threshold * slope)
    }

    /// `amount` is `None` while the compressor is off. Returns the deepest
    /// gain reduction in the block, in dB.
    pub fn process(&mut self, buf: &mut [f32], amount: Option<f32>) -> f32 {
        let (threshold, slope, makeup) = match amount {
            Some(a) => Self::curve(a),
            None => {
                // Fade out of the last gain instead of jumping to unity.
                if self.reduction_db < 0.01 && self.makeup_db < 0.01 {
                    self.reset();
                    return 0.0;
                }
                (0.0, 0.0, 0.0)
            }
        };
        let half_knee = Self::KNEE_DB / 2.0;
        let mut deepest: f32 = 0.0;
        for s in buf.iter_mut() {
            let over = lin_to_db(s.abs()) - threshold;
            let target = if over <= -half_knee {
                0.0
            } else if over >= half_knee {
                slope * over
            } else {
                slope * (over + half_knee).powi(2) / (2.0 * Self::KNEE_DB)
            };
            let c = if target > self.reduction_db { self.attack } else { self.release };
            self.reduction_db = c * self.reduction_db + (1.0 - c) * target;
            self.makeup_db = self.makeup_coef * self.makeup_db + (1.0 - self.makeup_coef) * makeup;
            deepest = deepest.max(self.reduction_db);
            *s *= db_to_lin(self.makeup_db - self.reduction_db);
        }
        deepest
    }
}

/// The smallest of the last `window` values, for values up to 1.0 (as if only
/// 1.0 came before the first). It keeps those that can still become the
/// smallest, oldest first and each larger than the one before, so a value
/// costs a few comparisons however long the window is.
struct MinHold {
    /// A ring of (when it came, the value)
    kept: Box<[(usize, f32)]>,
    first: usize,
    len: usize,
}

impl MinHold {
    fn new(window: usize) -> MinHold {
        MinHold { kept: vec![(0, 1.0); window.max(1)].into_boxed_slice(), first: 0, len: 0 }
    }

    /// Value number `at` (one more with every call); returns the smallest
    #[inline]
    fn push(&mut self, at: usize, value: f32) -> f32 {
        let window = self.kept.len();
        let slot = |i: usize| if i >= window { i - window } else { i };
        // One leaves the window at most, as one comes per call
        if self.len > 0 && at.wrapping_sub(self.kept[self.first].0) >= window {
            self.first = slot(self.first + 1);
            self.len -= 1;
        }
        while self.len > 0 && self.kept[slot(self.first + self.len - 1)].1 >= value {
            self.len -= 1;
        }
        self.kept[slot(self.first + self.len)] = (at, value);
        self.len += 1;
        self.kept[self.first].1
    }
}

/// Look-ahead brick-wall limiter: min-hold of the required gain over the
/// look-ahead window, then a box filter of the same length. The box average at
/// the time a peak leaves the delay line only contains values at or below that
/// peak's required gain, so the output never exceeds the ceiling, without the
/// hard clipping v1.x relied on.
pub struct Limiter {
    delay: Vec<f32>,
    /// The gain each sample of the window needs (look-ahead + 1 samples)
    needed: MinHold,
    smooth: Vec<f32>,
    /// Where `delay` and `smooth` are written next
    at: usize,
    /// Samples so far
    pos: usize,
    sum: f64,
    release_gain: f32,
    release: f32,
}

impl Limiter {
    pub fn new(sample_rate: f32) -> Self {
        let lookahead = ((0.0015 * sample_rate) as usize).max(1);
        Limiter {
            delay: vec![0.0; lookahead],
            needed: MinHold::new(lookahead + 1),
            smooth: vec![1.0; lookahead],
            at: 0,
            pos: 0,
            sum: lookahead as f64,
            release_gain: 1.0,
            release: coef(80.0, sample_rate),
        }
    }

    #[cfg(test)]
    pub fn latency(&self) -> usize {
        self.delay.len()
    }

    /// Returns the deepest gain applied in the block (1.0 = no limiting).
    pub fn process(&mut self, buf: &mut [f32], ceiling_db: f32) -> f32 {
        let ceiling = db_to_lin(ceiling_db.min(0.0));
        let n = self.delay.len();
        let mut min_gain: f32 = 1.0;
        for s in buf.iter_mut() {
            let x = *s;
            let a = x.abs();
            let target = if a > ceiling { ceiling / a } else { 1.0 };

            // Min-hold over the window (n + 1 samples)
            let held = self.needed.push(self.pos, target);

            // Instant attack, smooth release.
            self.release_gain =
                if held < self.release_gain { held } else { held + (self.release_gain - held) * self.release };

            // Box filter over n samples.
            let spos = self.at;
            self.at = if spos + 1 == n { 0 } else { spos + 1 };
            self.sum += self.release_gain as f64 - self.smooth[spos] as f64;
            self.smooth[spos] = self.release_gain;
            let g = (self.sum / n as f64) as f32;

            let delayed = self.delay[spos];
            self.delay[spos] = x;
            self.pos = self.pos.wrapping_add(1);

            min_gain = min_gain.min(g);
            *s = (delayed * g).clamp(-ceiling, ceiling);
        }
        // Keep the running sum from drifting over hours of audio.
        if self.pos % (1 << 16) < buf.len() {
            self.sum = self.smooth.iter().map(|&v| v as f64).sum();
        }
        min_gain
    }
}

/// 4x polyphase windowed-sinc inter-sample true-peak detector (12 taps/phase,
/// Blackman window, unity DC gain per phase). Detects inter-sample peaks that
/// exceed discrete sample peaks by up to +3 dB (e.g. Fs/4 tones, brick-walled
/// masters) so downstream lossy Bluetooth codecs and headphone DACs do not clip.
const TP_HALF: usize = 6;
const TP_TAPS: usize = TP_HALF * 2;
/// Center tap index in `hist` (phase 0 = exact input sample delayed by `TP_HALF`).
const TP_CENTER: usize = TP_HALF - 1;

fn true_peak_phases() -> [[f32; TP_TAPS]; 3] {
    let mut phases = [[0.0f32; TP_TAPS]; 3];
    for (p_idx, row) in phases.iter_mut().enumerate() {
        let frac = (p_idx + 1) as f64 / 4.0;
        let center = TP_CENTER as f64 + frac;
        let mut raw = [0.0f64; TP_TAPS];
        let mut sum = 0.0;
        for (k, v) in raw.iter_mut().enumerate() {
            let u = center - k as f64;
            let sinc = if u.abs() < 1e-9 { 1.0 } else { (PI * u).sin() / (PI * u) };
            let t = (u / TP_HALF as f64 + 1.0) / 2.0;
            let w = if (0.0..=1.0).contains(&t) {
                0.42 - 0.5 * (2.0 * PI * t).cos() + 0.08 * (4.0 * PI * t).cos()
            } else {
                0.0
            };
            *v = sinc * w;
            sum += *v;
        }
        for (dst, &v) in row.iter_mut().zip(&raw) {
            *dst = (v / sum) as f32;
        }
    }
    phases
}

/// Per-channel state for 4x inter-sample true-peak detection.
#[derive(Clone)]
pub struct TruePeakDetector {
    phases: [[f32; TP_TAPS]; 3],
    hist: [f32; TP_TAPS],
}

impl Default for TruePeakDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeakDetector {
    pub fn new() -> Self {
        TruePeakDetector { phases: true_peak_phases(), hist: [0.0; TP_TAPS] }
    }

    pub fn reset(&mut self) {
        self.hist.fill(0.0);
    }

    /// Feeds one sample and returns `(aligned_sample, true_peak)` where
    /// `aligned_sample` is the exact input delayed by [`TP_HALF`] samples and
    /// `true_peak` bounds `|aligned_sample|` and the three 4x sub-samples
    /// immediately following it.
    #[inline]
    pub fn push(&mut self, x: f32) -> (f32, f32) {
        self.hist.copy_within(1.., 0);
        self.hist[TP_TAPS - 1] = x;
        let center = self.hist[TP_CENTER];
        let mut peak = center.abs();
        for coeffs in &self.phases {
            let mut acc = 0.0f32;
            for (c, s) in coeffs.iter().zip(&self.hist) {
                acc += c * s;
            }
            peak = peak.max(acc.abs());
        }
        (center, peak)
    }

    /// Measures the maximum 4x true peak across a slice (for tests/analysis).
    pub fn measure_peak(samples: &[f32]) -> f32 {
        let mut d = Self::new();
        let mut peak = 0.0f32;
        for &s in samples {
            let (_, tp) = d.push(s);
            peak = peak.max(tp);
        }
        for _ in 0..TP_HALF {
            let (_, tp) = d.push(0.0);
            peak = peak.max(tp);
        }
        peak
    }
}

/// Stereo / multi-channel linked look-ahead true-peak brick-wall limiter.
///
/// Computes one shared gain envelope from the maximum 4x inter-sample true peak
/// across all active channels so stereo image / channel balance never shifts
/// during limiting, and neither discrete samples nor reconstructed analog peaks
/// exceed `ceiling_db`. Allocation-free after [`LinkedLimiter::new`].
pub struct LinkedLimiter {
    channels: usize,
    tp: Vec<TruePeakDetector>,
    delays: Vec<Vec<f32>>,
    targets: Vec<f32>,
    smooth: Vec<f32>,
    pos: usize,
    sum: f64,
    release_gain: f32,
    release: f32,
}

impl LinkedLimiter {
    pub fn new(sample_rate: f32, channels: usize) -> Self {
        let channels = channels.max(1);
        let lookahead = ((0.0015 * sample_rate) as usize).max(1);
        LinkedLimiter {
            channels,
            tp: vec![TruePeakDetector::new(); channels],
            delays: vec![vec![0.0; lookahead]; channels],
            targets: vec![1.0; lookahead + 1],
            smooth: vec![1.0; lookahead],
            pos: 0,
            sum: lookahead as f64,
            release_gain: 1.0,
            release: coef(80.0, sample_rate),
        }
    }

    /// Total delay in samples (true-peak filter alignment + look-ahead).
    pub fn latency(&self) -> usize {
        TP_HALF + self.delays[0].len()
    }

    pub fn reset(&mut self) {
        for tp in &mut self.tp {
            tp.reset();
        }
        for d in &mut self.delays {
            d.fill(0.0);
        }
        self.targets.fill(1.0);
        self.smooth.fill(1.0);
        self.pos = 0;
        self.sum = self.smooth.len() as f64;
        self.release_gain = 1.0;
    }

    /// Processes `n` frames stored in planar channel slices `lanes[0..channels]`,
    /// where each slice has at least `n` samples. Applies the exact same gain
    /// to every channel per frame. Returns the deepest gain applied (1.0 = none).
    pub fn process_planar<const N: usize>(&mut self, lanes: &mut [[f32; N]], n: usize, ceiling_db: f32) -> f32 {
        let ch = self.channels.min(lanes.len());
        let ceiling = db_to_lin(ceiling_db.min(0.0));
        let look = self.smooth.len();
        let tlen = self.targets.len();
        let mut min_gain: f32 = 1.0;
        for i in 0..n {
            let mut linked_peak = 0.0f32;
            let spos = self.pos % look;
            for c in 0..ch {
                let (aligned, tp) = self.tp[c].push(lanes[c][i]);
                linked_peak = linked_peak.max(tp);
                // Store aligned sample into look-ahead delay line; retrieve delayed
                let delayed = self.delays[c][spos];
                self.delays[c][spos] = aligned;
                lanes[c][i] = delayed;
            }

            let target = if linked_peak > ceiling { ceiling / linked_peak } else { 1.0 };
            let tpos = self.pos % tlen;
            self.targets[tpos] = target;
            let held = self.targets.iter().copied().fold(1.0f32, f32::min);

            self.release_gain =
                if held < self.release_gain { held } else { held + (self.release_gain - held) * self.release };

            self.sum += self.release_gain as f64 - self.smooth[spos] as f64;
            self.smooth[spos] = self.release_gain;
            let g = (self.sum / look as f64) as f32;
            self.pos = self.pos.wrapping_add(1);

            min_gain = min_gain.min(g);
            for lane in lanes.iter_mut().take(ch) {
                lane[i] = (lane[i] * g).clamp(-ceiling, ceiling);
            }
        }
        if self.pos % (1 << 16) < n {
            self.sum = self.smooth.iter().map(|&v| v as f64).sum();
        }
        min_gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_never_exceeds_ceiling() {
        let mut l = Limiter::new(48_000.0);
        let mut buf: Vec<f32> =
            (0..48_000).map(|n| (n as f32 * 0.05).sin() * if n % 4800 < 300 { 8.0 } else { 0.3 }).collect();
        l.process(&mut buf, -1.0);
        let ceiling = db_to_lin(-1.0);
        let peak = buf.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
        assert!(peak <= ceiling + 1e-6, "{peak}");
    }

    /// The limiter as it was: the smallest gain looked for in the whole
    /// window for every sample
    struct Scanning {
        delay: Vec<f32>,
        targets: Vec<f32>,
        smooth: Vec<f32>,
        pos: usize,
        sum: f64,
        release_gain: f32,
        release: f32,
    }

    impl Scanning {
        fn new(rate: f32) -> Scanning {
            let n = ((0.0015 * rate) as usize).max(1);
            Scanning {
                delay: vec![0.0; n],
                targets: vec![1.0; n + 1],
                smooth: vec![1.0; n],
                pos: 0,
                sum: n as f64,
                release_gain: 1.0,
                release: coef(80.0, rate),
            }
        }

        fn process(&mut self, buf: &mut [f32], ceiling_db: f32) -> f32 {
            let ceiling = db_to_lin(ceiling_db.min(0.0));
            let n = self.delay.len();
            let mut min_gain: f32 = 1.0;
            for s in buf.iter_mut() {
                let (x, a) = (*s, s.abs());
                let len = self.targets.len();
                self.targets[self.pos % len] = if a > ceiling { ceiling / a } else { 1.0 };
                let held = self.targets.iter().copied().fold(1.0f32, f32::min);
                self.release_gain =
                    if held < self.release_gain { held } else { held + (self.release_gain - held) * self.release };
                let spos = self.pos % n;
                self.sum += self.release_gain as f64 - self.smooth[spos] as f64;
                self.smooth[spos] = self.release_gain;
                let g = (self.sum / n as f64) as f32;
                let delayed = std::mem::replace(&mut self.delay[spos], x);
                self.pos = self.pos.wrapping_add(1);
                min_gain = min_gain.min(g);
                *s = (delayed * g).clamp(-ceiling, ceiling);
            }
            if self.pos % (1 << 16) < buf.len() {
                self.sum = self.smooth.iter().map(|&v| v as f64).sum();
            }
            min_gain
        }
    }

    #[test]
    fn limiter_keeps_every_bit_of_the_one_that_scanned_its_window() {
        let mut seed = 5u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 32_768.0 - 1.0
        };
        // (400 Hz: a window of two samples)
        for rate in [400.0, 8_000.0, 44_100.0, 48_000.0, 96_000.0] {
            let (mut now, mut before) = (Limiter::new(rate), Scanning::new(rate));
            // Past the point where the sum is taken anew; quiet, loud, rising
            // and falling stretches, and values a capture should never give
            let mut at = 0;
            while at < 150_000 {
                let len = 1 + (noise().abs() * 600.0) as usize;
                let level = [0.0, 0.3, 1.2, 8.0][(at / 3_000) % 4];
                let mut a: Vec<f32> = (0..len)
                    .map(|i| match (at + i) % 40_000 {
                        39_000 => f32::NAN,
                        39_500 => f32::INFINITY,
                        k if k % 7_000 < 500 => 4.0 - (k % 7_000) as f32 / 125.0,
                        _ => noise() * level,
                    })
                    .collect();
                let mut b = a.clone();
                let (g, h) = (now.process(&mut a, -0.3), before.process(&mut b, -0.3));
                assert_eq!(g.to_bits(), h.to_bits(), "{rate} Hz, from {at}");
                assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()), "{rate} Hz, from {at}");
                at += len;
            }
        }
    }

    #[test]
    fn limiter_is_transparent_below_ceiling() {
        let mut l = Limiter::new(48_000.0);
        let input: Vec<f32> = (0..4800).map(|n| (n as f32 * 0.01).sin() * 0.5).collect();
        let mut buf = input.clone();
        l.process(&mut buf, -1.0);
        let lat = l.latency();
        for i in lat..input.len() {
            assert!((buf[i] - input[i - lat]).abs() < 1e-5);
        }
    }

    #[test]
    fn gate_closes_on_silence_and_opens_on_voice() {
        let mut g = NoiseGate::new(48_000.0);
        let mut quiet = vec![0.001f32; 48_000];
        assert!(!g.process(&mut quiet, -40.0));
        assert!(quiet[47_999].abs() < 1e-4);
        let mut loud: Vec<f32> = (0..4800).map(|n| (n as f32 * 0.1).sin() * 0.5).collect();
        assert!(g.process(&mut loud, -40.0));
    }

    /// Steady-state output level in dB of a sine at `amp`.
    fn compressed_db(amp: f32, amount: f32) -> f32 {
        let mut c = Compressor::new(48_000.0);
        let mut buf: Vec<f32> = (0..48_000).map(|n| (n as f32 * 0.1).sin() * amp).collect();
        c.process(&mut buf, Some(amount));
        lin_to_db(buf[40_000..].iter().fold(0.0f32, |m, &v| m.max(v.abs())))
    }

    #[test]
    fn compressor_narrows_the_level_range() {
        // 30 dB apart going in.
        let (quiet, loud) = (db_to_lin(-36.0), db_to_lin(-6.0));
        let range = compressed_db(loud, 0.5) - compressed_db(quiet, 0.5);
        assert!(range < 20.0, "{range}");
        // Quiet speech comes up clearly; full scale stays where it was.
        assert!(compressed_db(quiet, 0.5) > -36.0 + 12.0);
        for amount in [0.0, 0.5, 1.0] {
            let full = compressed_db(1.0, amount);
            // The detector follows the waveform, so a sine reads a little low.
            assert!(full.abs() < 1.5, "{amount}: {full}");
        }
        // More amount, narrower range.
        let range_max = compressed_db(loud, 1.0) - compressed_db(quiet, 1.0);
        assert!(range_max < range, "{range_max} vs {range}");
    }

    #[test]
    fn compressor_off_is_passthrough() {
        let mut c = Compressor::new(48_000.0);
        let input: Vec<f32> = (0..4800).map(|n| (n as f32 * 0.1).sin() * 0.9).collect();
        let mut buf = input.clone();
        assert_eq!(c.process(&mut buf, None), 0.0);
        assert_eq!(buf, input);
    }

    #[test]
    fn compressor_fades_out_when_switched_off() {
        let mut c = Compressor::new(48_000.0);
        let tone = |n: usize| -> Vec<f32> { (0..n).map(|n| (n as f32 * 0.1).sin() * 0.5).collect() };
        let mut buf = tone(48_000);
        c.process(&mut buf, Some(1.0));
        // No jump on the first sample after switching off…
        let mut buf = tone(48_000);
        let before = c.makeup_db - c.reduction_db;
        c.process(&mut buf[..1], None);
        assert!((c.makeup_db - c.reduction_db - before).abs() < 0.1);
        // …and unity gain once it has settled.
        c.process(&mut buf[1..], None);
        c.process(&mut tone(48_000), None);
        let mut buf = tone(480);
        let input = buf.clone();
        c.process(&mut buf, None);
        assert!(buf == input);
    }

    #[test]
    fn gate_off_is_passthrough() {
        let mut g = NoiseGate::new(48_000.0);
        let mut buf = vec![0.0001f32; 480];
        g.process(&mut buf, GATE_OFF_DB);
        assert!(buf.iter().all(|&v| v == 0.0001));
    }

    #[test]
    fn linked_limiter_preserves_stereo_ratio_under_limiting() {
        let mut lim = LinkedLimiter::new(48_000.0, 2);
        let lat = lim.latency();
        let total = 4800;
        let mut l_out = Vec::with_capacity(total);
        let mut r_out = Vec::with_capacity(total);
        let mut buf = [[0.0f32; 256]; 2];
        for start in (0..total).step_by(256) {
            let n = (total - start).min(256);
            for i in 0..n {
                let t = (start + i) as f32 * 0.05;
                let s = t.sin();
                // Left is 4x louder than Right and exceeds ceiling heavily
                buf[0][i] = s * 2.0;
                buf[1][i] = s * 0.5;
            }
            lim.process_planar(&mut buf, n, -1.0);
            l_out.extend_from_slice(&buf[0][..n]);
            r_out.extend_from_slice(&buf[1][..n]);
        }
        let ceiling = db_to_lin(-1.0);
        assert!(l_out.iter().all(|&v| v.abs() <= ceiling + 1e-6));
        for i in (lat + 200)..total {
            if r_out[i].abs() > 0.05 {
                let ratio = l_out[i] / r_out[i];
                assert!((ratio - 4.0).abs() < 1e-3, "stereo shifted at {i}: ratio={ratio}");
            }
        }
    }

    #[test]
    fn linked_limiter_catches_intersample_peaks() {
        // Fs/4 sine at phase pi/4: every discrete sample is ±1/sqrt(2)*sqrt(2) = ±1.0,
        // so its true peak between samples reaches sqrt(2) ≈ +3.01 dBTP!
        let mut lim = LinkedLimiter::new(48_000.0, 1);
        let total = 4800;
        let mut out = Vec::with_capacity(total);
        let mut buf = [[0.0f32; 256]; 1];
        for start in (0..total).step_by(256) {
            let n = (total - start).min(256);
            for (i, sample) in buf[0][..n].iter_mut().enumerate() {
                let k = start + i;
                // Pattern +1, +1, -1, -1: discrete peak = 0.85 (< ceiling -1.0 dB = 0.891),
                // but reconstructed inter-sample true peak = 0.85 * sqrt(2) ≈ 1.20 (+1.6 dBTP)!
                *sample = if (k / 2) % 2 == 0 { 0.85 } else { -0.85 };
            }
            lim.process_planar(&mut buf, n, -1.0);
            out.extend_from_slice(&buf[0][..n]);
        }
        let steady_tp = TruePeakDetector::measure_peak(&out[1000..total - 200]);
        let ceiling = db_to_lin(-1.0);
        assert!(steady_tp <= ceiling + 0.02, "true peak {steady_tp:.4} exceeded ceiling {ceiling:.4}");
    }
}
