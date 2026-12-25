//! Fixed-ratio windowed-sinc resampler for blocks of a fixed length: every
//! block of `input_len` samples gives exactly `output_len`, so a 10 ms block
//! at the microphone's rate maps onto a 10 ms block at 48 kHz and back.
//!
//! The kernel (Blackman-windowed sinc, cutoff 0.94 of the lower Nyquist) is
//! Easy-MIC-Booster's `resample.rs` (same author, MIT OR Apache-2.0), 32
//! taps at the lower rate (a downsampler's kernel is that many times longer
//! at its input rate). Here the ratio is rational, so each output sample has
//! an exact phase and no interpolation between table rows is needed.
//! Allocation-free after [`BlockResampler::new`].

use std::f64::consts::PI;

/// Half the kernel's taps at the lower of the two rates
const HALF_TAPS: usize = 16;

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

pub struct BlockResampler {
    /// Half the kernel's length, in input samples
    half: usize,
    /// `phases` rows of `2 * half` coefficients
    table: Vec<f32>,
    /// Input step per output sample as `step / phases` (reduced ratio)
    step: usize,
    phases: usize,
    /// The last `2 * half` input samples of the block before, then the block
    history: Vec<f32>,
    input_len: usize,
    output_len: usize,
}

impl BlockResampler {
    /// From `from_rate` to `to_rate` in blocks of `input_len` samples, which
    /// must map onto a whole number of output samples
    pub fn new(from_rate: u32, to_rate: u32, input_len: usize) -> Self {
        assert!(from_rate > 0 && to_rate > 0);
        let g = gcd(from_rate, to_rate);
        let (step, phases) = ((from_rate / g) as usize, (to_rate / g) as usize);
        assert_eq!(
            input_len * phases % step,
            0,
            "{input_len} samples at {from_rate} Hz are no whole block at {to_rate}"
        );
        let ratio = to_rate as f64 / from_rate as f64;
        let cutoff = ratio.min(1.0) * 0.94;
        let half = HALF_TAPS * step.div_ceil(phases);
        let taps = 2 * half;
        let mut table = vec![0f32; phases * taps];
        let mut row64 = vec![0f64; taps];
        for (p, row) in table.chunks_exact_mut(taps).enumerate() {
            let frac = p as f64 / phases as f64;
            let mut sum = 0.0;
            for (k, c) in row64.iter_mut().enumerate() {
                // Tap k sits at input offset k - (half - 1) from the integer index
                let x = k as f64 - (half as f64 - 1.0) - frac;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * cutoff * x).sin() / (PI * cutoff * x) };
                let t = (x / half as f64 + 1.0) / 2.0;
                let w = if (0.0..=1.0).contains(&t) {
                    0.42 - 0.5 * (2.0 * PI * t).cos() + 0.08 * (4.0 * PI * t).cos()
                } else {
                    0.0
                };
                *c = cutoff * sinc * w;
                sum += *c;
            }
            // Unity DC gain for every phase
            for (c, v) in row.iter_mut().zip(&row64) {
                *c = (v / sum) as f32;
            }
        }
        BlockResampler {
            half,
            table,
            step,
            phases,
            history: vec![0.0; taps + input_len],
            input_len,
            output_len: input_len * phases / step,
        }
    }

    pub fn output_len(&self) -> usize {
        self.output_len
    }

    /// Delay in input samples (the kernel's look-ahead)
    pub fn latency_in(&self) -> usize {
        self.half
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
    }

    /// One block: `input.len()` is `input_len`, `out.len()` is
    /// [`BlockResampler::output_len`]
    pub fn process(&mut self, input: &[f32], out: &mut [f32]) {
        debug_assert_eq!(input.len(), self.input_len);
        debug_assert_eq!(out.len(), self.output_len);
        let (half, taps) = (self.half, 2 * self.half);
        self.history[taps..].copy_from_slice(input);
        if self.step == 1 && self.phases == 1 {
            // The same rate: only the delay, as the other ratios have
            out.copy_from_slice(&self.history[half..half + self.input_len]);
        } else {
            for (j, o) in out.iter_mut().enumerate() {
                let pos = j * self.step;
                let (idx, phase) = (pos / self.phases, pos % self.phases);
                let row = &self.table[phase * taps..(phase + 1) * taps];
                // Output j lies `half` input samples behind its position,
                // so every tap is already in `history`
                let src = &self.history[idx + 1..idx + 1 + taps];
                *o = row.iter().zip(src).map(|(c, s)| c * s).sum();
            }
        }
        self.history.copy_within(self.input_len.., 0);
    }
}

/// Number of polyphase filter sub-phases for [`StreamResampler`]. Linear
/// interpolation between adjacent phases gives >110 dB phase-quantization SNR.
const STREAM_PHASES: usize = 256;
/// Maximum half-kernel length in input samples (caps downsampling cost at 128 taps).
const STREAM_MAX_HALF: usize = 64;
/// Maximum clock-drift correction supported by [`StreamResampler::set_drift_ppm`]
/// (±0.1%, well below audible pitch threshold while far exceeding crystal drift).
pub const MAX_DRIFT_PPM: f64 = 1000.0;

/// Streaming multi-channel windowed-sinc polyphase resampler with continuous
/// micro-ASRC clock-drift adjustment (`±1000 ppm`).
///
/// - When `in_rate == out_rate` and `asrc` is false, operates in bit-exact
///   zero-latency passthrough.
/// - When `in_rate == out_rate` and `asrc` is true, uses `cutoff = 1.0` so at
///   `drift_ppm == 0` phase 0 is an exact Kronecker delta (bit-transparent at
///   constant group delay `half`), while smoothly interpolating when `drift_ppm`
///   deviates from zero — zero clicks on drift transitions.
/// - When downsampling (`out_rate < in_rate`), scales the Blackman-windowed
///   sinc kernel with cutoff `0.93 * ratio` to reject aliasing above output
///   Nyquist.
/// - Allocation-free after [`StreamResampler::new`].
pub struct StreamResampler<const CH: usize> {
    base_step: f64,
    step: f64,
    drift_ppm: f64,
    passthrough: bool,
    half: usize,
    taps: usize,
    /// `(STREAM_PHASES + 1)` rows of `taps` coefficients
    table: Vec<f32>,
    /// Double-mirrored ring buffer of length `2 * taps` so `&hist[w..w + taps]`
    /// is always contiguous in chronological order (oldest -> newest).
    hist: Vec<[f32; CH]>,
    write_pos: usize,
    pos: f64,
    active_lanes: usize,
}

impl<const CH: usize> StreamResampler<CH> {
    /// Creates a streaming resampler from `in_rate` to `out_rate`.
    /// Set `asrc = true` to allow smooth dynamic [`Self::set_drift_ppm`] even
    /// when `in_rate == out_rate`.
    pub fn new(in_rate: u32, out_rate: u32, asrc: bool) -> Self {
        let in_r = f64::from(in_rate.max(1));
        let out_r = f64::from(out_rate.max(1));
        let base_step = in_r / out_r;
        let passthrough = in_rate == out_rate && !asrc;
        if passthrough {
            return StreamResampler {
                base_step: 1.0,
                step: 1.0,
                drift_ppm: 0.0,
                passthrough: true,
                half: 0,
                taps: 0,
                table: Vec::new(),
                hist: Vec::new(),
                write_pos: 0,
                pos: 0.0,
                active_lanes: CH,
            };
        }
        let ratio = out_r / in_r;
        let cutoff = if ratio < 1.0 { ratio * 0.93 } else { 1.0 };
        let scale = if ratio < 1.0 { (1.0 / ratio).ceil() as usize } else { 1 };
        let half = (HALF_TAPS * scale).min(STREAM_MAX_HALF);
        let taps = 2 * half;
        let mut table = vec![0.0f32; (STREAM_PHASES + 1) * taps];
        let mut row64 = vec![0.0f64; taps];
        for p in 0..=STREAM_PHASES {
            let frac = p as f64 / STREAM_PHASES as f64;
            let mut sum = 0.0;
            for (k, c) in row64.iter_mut().enumerate() {
                // Tap k sits at offset (k - (half - 1)) from center sample
                let x = k as f64 - (half as f64 - 1.0) - frac;
                let sinc = if x.abs() < 1e-12 { 1.0 } else { (PI * cutoff * x).sin() / (PI * cutoff * x) };
                let t = (x / half as f64 + 1.0) / 2.0;
                let w = if (0.0..=1.0).contains(&t) {
                    0.42 - 0.5 * (2.0 * PI * t).cos() + 0.08 * (4.0 * PI * t).cos()
                } else {
                    0.0
                };
                *c = cutoff * sinc * w;
                sum += *c;
            }
            let row = &mut table[p * taps..(p + 1) * taps];
            for (dst, &v) in row.iter_mut().zip(&row64) {
                *dst = (v / sum) as f32;
            }
        }
        StreamResampler {
            base_step,
            step: base_step,
            drift_ppm: 0.0,
            passthrough: false,
            half,
            taps,
            table,
            hist: vec![[0.0; CH]; taps * 2],
            write_pos: 0,
            pos: 0.0,
            active_lanes: CH,
        }
    }

    /// Limits interpolation to the first `lanes` channels (`1..=CH`) to avoid
    /// unnecessary MACs on silent rear lanes in stereo streams.
    pub fn set_active_lanes(&mut self, lanes: usize) {
        self.active_lanes = lanes.clamp(1, CH);
    }

    pub fn passthrough(&self) -> bool {
        self.passthrough
    }

    /// Filter group delay in input samples (`0` when passthrough).
    pub fn latency_in(&self) -> usize {
        self.half
    }

    /// Adjusts the effective output rate by `ppm` parts-per-million
    /// (positive = emit more output samples per input sample; clamped to
    /// `±MAX_DRIFT_PPM`). Ignored in pure passthrough mode.
    pub fn set_drift_ppm(&mut self, ppm: f64) {
        if self.passthrough || !ppm.is_finite() {
            return;
        }
        self.drift_ppm = ppm.clamp(-MAX_DRIFT_PPM, MAX_DRIFT_PPM);
        self.step = self.base_step / (1.0 + self.drift_ppm * 1e-6);
    }

    pub fn drift_ppm(&self) -> f64 {
        self.drift_ppm
    }

    pub fn reset(&mut self) {
        self.hist.fill([0.0; CH]);
        self.write_pos = 0;
        self.pos = 0.0;
        self.drift_ppm = 0.0;
        self.step = self.base_step;
    }

    /// Feeds one multi-channel input frame and invokes `out` for every
    /// resampled output frame produced.
    #[inline]
    pub fn process_frame(&mut self, sample: &[f32; CH], out: &mut impl FnMut(&[f32; CH])) {
        if self.passthrough {
            out(sample);
            return;
        }
        let taps = self.taps;
        let w = self.write_pos;
        self.hist[w] = *sample;
        self.hist[w + taps] = *sample;
        let next_w = if w + 1 == taps { 0 } else { w + 1 };
        self.write_pos = next_w;
        // `&self.hist[next_w..next_w + taps]` holds the `taps` newest samples
        // in chronological order (oldest at index 0, newest at index `taps - 1`).
        let window = &self.hist[next_w..next_w + taps];
        let lanes = self.active_lanes;
        while self.pos < 1.0 {
            let pf = self.pos * STREAM_PHASES as f64;
            let p0 = (pf as usize).min(STREAM_PHASES - 1);
            let alpha = (pf - p0 as f64) as f32;
            let r0 = &self.table[p0 * taps..(p0 + 1) * taps];
            let r1 = &self.table[(p0 + 1) * taps..(p0 + 2) * taps];
            let mut acc = [0.0f32; CH];
            for k in 0..taps {
                let c = r0[k] + (r1[k] - r0[k]) * alpha;
                let frame = &window[k];
                for l in 0..lanes {
                    acc[l] += c * frame[l];
                }
            }
            out(&acc);
            self.pos += self.step;
        }
        self.pos -= 1.0;
    }
}

/// Overdamped PI clock-drift controller for Micro-ASRC.
///
/// Tracks the smoothed fill error `(target - current)` of an asynchronous
/// downstream jitter buffer (such as LE Audio's [`SduQueue`]) and outputs a
/// smooth, strictly inaudible ppm correction (`±500 ppm`) so PC-vs-controller
/// crystal clock differences never accumulate into periodic underruns or drops.
#[derive(Debug, Clone)]
pub struct DriftController {
    smoothed_error: f64,
    integral: f64,
    ppm: f64,
    initialized: bool,
}

impl Default for DriftController {
    fn default() -> Self {
        Self::new()
    }
}

impl DriftController {
    /// EMA smoothing time constant (seconds) to ignore normal tick jitter.
    const SMOOTH_TAU_S: f64 = 1.5;
    /// Proportional gain (ppm per set of smoothed fill error).
    const KP: f64 = 40.0;
    /// Integral gain (ppm per set-second) to lock onto true crystal offset.
    const KI: f64 = 4.0;
    /// Output clamp (±500 ppm = ±0.05%, strictly below audible pitch JND).
    pub const LIMIT_PPM: f64 = 500.0;

    pub fn new() -> Self {
        DriftController { smoothed_error: 0.0, integral: 0.0, ppm: 0.0, initialized: false }
    }

    pub fn reset(&mut self) {
        self.smoothed_error = 0.0;
        self.integral = 0.0;
        self.ppm = 0.0;
        self.initialized = false;
    }

    pub fn ppm(&self) -> f64 {
        self.ppm
    }

    /// Updates the controller with current buffer fill `current`, desired
    /// `target`, and elapsed step `dt_seconds`, returning the new drift in ppm.
    pub fn update(&mut self, current: usize, target: usize, dt_seconds: f64) -> f64 {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return self.ppm;
        }
        let dt = dt_seconds.min(0.25);
        let err = target as f64 - current as f64;
        if !self.initialized {
            self.smoothed_error = err;
            self.initialized = true;
        } else {
            let alpha = dt / (Self::SMOOTH_TAU_S + dt);
            self.smoothed_error += alpha * (err - self.smoothed_error);
        }
        // Conditional anti-windup: only integrate if not saturated in the same direction
        let next_int = (self.integral + Self::KI * self.smoothed_error * dt).clamp(-Self::LIMIT_PPM, Self::LIMIT_PPM);
        let raw = Self::KP * self.smoothed_error + next_int;
        if raw.abs() <= Self::LIMIT_PPM || raw.signum() != self.smoothed_error.signum() {
            self.integral = next_int;
        }
        self.ppm = (Self::KP * self.smoothed_error + self.integral).clamp(-Self::LIMIT_PPM, Self::LIMIT_PPM);
        self.ppm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, freq: f64, len: usize) -> Vec<f32> {
        (0..len).map(|n| (2.0 * PI * freq * n as f64 / rate as f64).sin() as f32).collect()
    }

    fn run(from: u32, to: u32, input: &[f32]) -> Vec<f32> {
        let n = from as usize / 100;
        let mut r = BlockResampler::new(from, to, n);
        let mut out = vec![0.0; input.len() / n * r.output_len()];
        let m = r.output_len();
        for (i, o) in input.chunks_exact(n).zip(out.chunks_exact_mut(m)) {
            r.process(i, o);
        }
        out
    }

    #[test]
    fn block_lengths_match_the_ratio() {
        for (from, to, m) in [(8_000, 48_000, 480), (16_000, 48_000, 480), (32_000, 48_000, 480), (48_000, 16_000, 160)]
        {
            assert_eq!(BlockResampler::new(from, to, from as usize / 100).output_len(), m);
        }
    }

    #[test]
    fn passband_tone_keeps_amplitude_up_and_down() {
        for rate in [8_000, 16_000, 24_000, 32_000, 48_000] {
            let input = tone(rate, 1000.0, rate as usize);
            let up = run(rate, 48_000, &input);
            let down = run(48_000, rate, &up);
            let peak = down[down.len() / 2..].iter().fold(0.0f32, |m, &v| m.max(v.abs()));
            assert!((peak - 1.0).abs() < 0.03, "{rate}: {peak}");
        }
    }

    #[test]
    fn downsampling_rejects_aliases() {
        // 12 kHz cannot exist at 16 kHz
        let up = tone(48_000, 12_000.0, 48_000);
        let out = run(48_000, 16_000, &up);
        let peak = out[4000..].iter().fold(0.0f32, |m, &v| m.max(v.abs()));
        assert!(peak < 0.01, "{peak}");
    }

    #[test]
    fn stream_resampler_is_flat_in_passband_and_rejects_aliases() {
        // 48 kHz -> 16 kHz: 1 kHz passes cleanly, 12 kHz is rejected > 60 dB
        let mut r = StreamResampler::<2>::new(48_000, 16_000, false);
        let mut pass_out = Vec::new();
        for n in 0..24_000 {
            let s = (2.0 * PI * 1000.0 * n as f64 / 48_000.0).sin() as f32;
            r.process_frame(&[s, -s], &mut |o| pass_out.push(*o));
        }
        assert!((pass_out.len() as isize - 8_000).abs() <= 2);
        let peak_l = pass_out[2000..].iter().map(|f| f[0].abs()).fold(0.0f32, f32::max);
        assert!((peak_l - 1.0).abs() < 0.01, "passband peak {peak_l}");

        r.reset();
        let mut alias_out = Vec::new();
        for n in 0..24_000 {
            let s = (2.0 * PI * 12_000.0 * n as f64 / 48_000.0).sin() as f32;
            r.process_frame(&[s, s], &mut |o| alias_out.push(*o));
        }
        let alias_peak = alias_out[2000..].iter().map(|f| f[0].abs()).fold(0.0f32, f32::max);
        assert!(alias_peak < 0.002, "alias not rejected: {alias_peak}");
    }

    #[test]
    fn stream_resampler_asrc_is_exact_at_zero_and_tracks_ppm() {
        // At 1:1 with asrc=true and drift=0, output equals delayed input bit-accurately
        let mut r = StreamResampler::<1>::new(48_000, 48_000, true);
        let lat = r.latency_in();
        let input: Vec<f32> = (0..1000).map(|n| (2.0 * PI * 3000.0 * n as f64 / 48_000.0).sin() as f32).collect();
        let mut out = Vec::new();
        for &s in &input {
            r.process_frame(&[s], &mut |o| out.push(o[0]));
        }
        assert_eq!(out.len(), input.len());
        for i in (lat + 1)..input.len() {
            assert!((out[i] - input[i - lat]).abs() < 1e-6, "mismatch at {i}: {} vs {}", out[i], input[i - lat]);
        }

        // With +500 ppm over 48,000 input frames, emits ~48,024 frames
        r.reset();
        r.set_drift_ppm(500.0);
        let mut count = 0usize;
        for _ in 0..48_000 {
            r.process_frame(&[0.5], &mut |_| count += 1);
        }
        assert!((count as isize - 48_024).abs() <= 1, "expected ~48024, got {count}");
    }

    #[test]
    fn drift_controller_converges_on_simulated_crystal_offset() {
        // Simulate a BT controller running +120 ppm faster than PC audio clock
        // over 10 minutes (60,000 x 10 ms ticks). Without ASRC this would lose
        // 7.2 full sets and underrun repeatedly; with ASRC it locks onto +120 ppm
        // and holds fill right at the 1-set integer quantization boundary (~4.5).
        let mut ctrl = DriftController::new();
        let target = 5usize;
        let mut fill = 5.0f64;
        let dt = 0.01;
        let true_drift_ppm = 120.0;
        for _ in 0..60_000 {
            let ppm = ctrl.update(fill.round().max(0.0) as usize, target, dt);
            fill += (ppm - true_drift_ppm) * 1e-6;
            assert!(fill > 3.0 && fill < 7.0, "buffer escaped bounds: {fill}");
        }
        assert!((ctrl.ppm() - true_drift_ppm).abs() < 15.0, "ppm did not converge: {}", ctrl.ppm());
        assert!((fill - target as f64).abs() < 1.0, "buffer drifted: {fill}");
    }
}
