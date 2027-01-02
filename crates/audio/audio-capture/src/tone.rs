//! Test tone: a known signal instead of captured audio.
//!
//! 1 kHz on the left, 1.5 kHz on the right, amplitude 0.5, delivered like
//! WASAPI delivers captured audio: float32 stereo in 10 ms blocks, paced in
//! real time (v1 test_tone.cpp). Used by the CLI test-tone option, the
//! emulator tests and the receiver test, where a steady source keeps the
//! measurement independent of what the PC happens to play (loopback capture
//! delivers nothing while it is silent).
//!
//! Four channels instead ([`set_quad`], the CLI's --test-tone-quad, for
//! the Auracast matrix layouts): front left / right and back left / right
//! (mask [`QUAD_MASK`]), each its own tone ([`QUAD_HZ`]) in beeps: channel
//! n (1-4) beeps n times every [`QUAD_CYCLE_S`] s, so a listener tells by
//! ear which channel a speaker plays.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Format, SampleFormat, Shared, Sink};

pub const LEFT_HZ: f64 = 1000.0;
pub const RIGHT_HZ: f64 = 1500.0;
pub const AMPLITUDE: f64 = 0.5;
pub const BLOCK: Duration = Duration::from_millis(10);

/// The four-channel tone: the frequency of FL, FR, BL, BR
pub const QUAD_HZ: [f64; 4] = [500.0, 750.0, 1000.0, 1500.0];
/// Its speakers (WAVEFORMATEXTENSIBLE dwChannelMask): FL FR BL BR
pub const QUAD_MASK: u32 = 0x33;
/// Its cycle: channel n beeps n times, then silence until the next
pub const QUAD_CYCLE_S: u32 = 2;
/// A beep and the gap after it
const BEEP_MS: u32 = 150;
/// Fade in and out of a beep (no clicks)
const RAMP_MS: u32 = 5;

/// Explore tone ([`set_explore`]): the frequencies it steps through, spread
/// across the audible band so a listener can judge a codec by ear (dropouts,
/// bandwidth, left/right routing). Each segment picks one at random.
const EXPLORE_HZ: [f64; 10] = [220.0, 330.0, 440.0, 660.0, 880.0, 1200.0, 1800.0, 2600.0, 3600.0, 5000.0];
/// One tone segment, then the next frequency/channel
const EXPLORE_SEG_MS: u32 = 350;
/// Segments before the pseudo-random pattern repeats (keeps the frame index
/// small so the phase stays precise however long it runs)
const EXPLORE_CYCLE: u32 = 64;

static QUAD: AtomicBool = AtomicBool::new(false);
static EXPLORE: AtomicBool = AtomicBool::new(false);

/// The test tone in four channels from the next source opened
pub fn set_quad(on: bool) {
    QUAD.store(on, Ordering::Relaxed);
}

pub(crate) fn quad() -> bool {
    QUAD.load(Ordering::Relaxed)
}

/// Stereo "explore" tone from the next source opened: instead of the steady
/// 1/1.5 kHz pair, a sequence of tones that step in frequency and are placed
/// at random in the left channel, the right channel, or both. Used by the
/// codec tester to judge a forced codec by ear; the measurement tone and the
/// receiver/emulator tests keep the steady deterministic tone.
pub fn set_explore(on: bool) {
    EXPLORE.store(on, Ordering::Relaxed);
}

pub(crate) fn explore() -> bool {
    EXPLORE.load(Ordering::Relaxed)
}

/// Pseudo-random, stateless hash of a segment index (SplitMix64 finaliser),
/// so each segment's frequency and channel depend only on its number
fn mix(k: u64) -> u64 {
    let mut z = k.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub(crate) fn format(sample_rate: u32) -> Format {
    Format { sample_rate, channels: if quad() { 4 } else { 2 }, sample_format: SampleFormat::F32 }
}

/// The level (0..1) of quad channel `ch` (0-3) `ms` into its cycle
fn beep_level(ch: usize, ms: f64) -> f64 {
    let period = f64::from(2 * BEEP_MS);
    let k = (ms / period).floor();
    if k >= (ch + 1) as f64 {
        return 0.0;
    }
    let into = ms - k * period;
    let beep = f64::from(BEEP_MS);
    let ramp = f64::from(RAMP_MS);
    if into >= beep {
        0.0
    } else if into < ramp {
        into / ramp
    } else if into > beep - ramp {
        (beep - into) / ramp
    } else {
        1.0
    }
}

/// The tone's samples, block after block
#[derive(Debug)]
pub(crate) struct ToneGen {
    sample_rate: u32,
    /// The four-channel beeps ([`set_quad`])
    quad: bool,
    /// The stereo stepping/panning tone ([`set_explore`])
    explore: bool,
    /// Frame index within the current second. Both frequencies are whole
    /// numbers of Hz, so the signal repeats every second exactly; wrapping
    /// here keeps `t` small and the sine precise however long it runs. The
    /// explore tone wraps at its own cycle instead.
    n: u32,
}

impl ToneGen {
    pub fn new(sample_rate: u32) -> ToneGen {
        ToneGen { sample_rate, quad: false, explore: false, n: 0 }
    }

    /// The four-channel beeps (`out` of [`ToneGen::fill`] in 16-byte frames)
    pub fn new_quad(sample_rate: u32) -> ToneGen {
        ToneGen { sample_rate, quad: true, explore: false, n: 0 }
    }

    /// The stereo explore tone ([`set_explore`]): stereo f32, 8-byte frames
    pub fn new_explore(sample_rate: u32) -> ToneGen {
        ToneGen { sample_rate, quad: false, explore: true, n: 0 }
    }

    /// Frames per 10 ms block (v1: sample_rate / 100)
    pub fn block_frames(&self) -> usize {
        (self.sample_rate / 100) as usize
    }

    /// Fill `out` with interleaved stereo f32 samples (little-endian bytes,
    /// as WASAPI delivers them); `out.len()` must be a multiple of 8
    pub fn fill(&mut self, out: &mut [u8]) {
        const TWO_PI: f64 = std::f64::consts::TAU;
        let rate = self.sample_rate as f64;
        if self.quad {
            // Whole numbers of Hz and a cycle of whole seconds: wrapping at
            // the cycle keeps every tone's phase
            let cycle = self.sample_rate * QUAD_CYCLE_S;
            for frame in out.as_chunks_mut::<16>().0 {
                let t = self.n as f64 / rate;
                for (ch, hz) in QUAD_HZ.iter().enumerate() {
                    let v = (AMPLITUDE * beep_level(ch, t * 1000.0) * (TWO_PI * hz * t).sin()) as f32;
                    frame[ch * 4..ch * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                self.n += 1;
                if self.n >= cycle {
                    self.n = 0;
                }
            }
            return;
        }
        if self.explore {
            // Each segment: a frequency and a channel placement (0 left,
            // 1 right, 2 both) chosen from its number, so the pattern is
            // reproducible. The phase restarts at 0 every segment (sin(0) = 0,
            // no click at the start) and a short ramp fades each segment's
            // ends (no click at the join). Wraps at the cycle to stay precise.
            let seg = (self.sample_rate * EXPLORE_SEG_MS / 1000).max(1);
            let cycle = seg * EXPLORE_CYCLE;
            let ramp = (self.sample_rate * RAMP_MS / 1000).max(1);
            for frame in out.as_chunks_mut::<8>().0 {
                let k = u64::from(self.n / seg);
                let within = self.n % seg;
                let h = mix(k);
                let hz = EXPLORE_HZ[(h % EXPLORE_HZ.len() as u64) as usize];
                let chan = (h >> 8) % 3;
                let edge = within.min(seg - 1 - within).min(ramp);
                let gain = f64::from(edge) / f64::from(ramp);
                let ts = f64::from(within) / rate;
                let v = (AMPLITUDE * gain * (TWO_PI * hz * ts).sin()) as f32;
                let (l, r) = match chan {
                    0 => (v, 0.0),
                    1 => (0.0, v),
                    _ => (v, v),
                };
                frame[..4].copy_from_slice(&l.to_le_bytes());
                frame[4..].copy_from_slice(&r.to_le_bytes());
                self.n += 1;
                if self.n >= cycle {
                    self.n = 0;
                }
            }
            return;
        }
        for frame in out.as_chunks_mut::<8>().0 {
            let t = self.n as f64 / rate;
            let l = (AMPLITUDE * (TWO_PI * LEFT_HZ * t).sin()) as f32;
            let r = (AMPLITUDE * (TWO_PI * RIGHT_HZ * t).sin()) as f32;
            frame[..4].copy_from_slice(&l.to_le_bytes());
            frame[4..].copy_from_slice(&r.to_le_bytes());
            self.n += 1;
            if self.n >= self.sample_rate {
                self.n = 0;
            }
        }
    }
}

/// If the thread falls further behind than this (system sleep, debugger),
/// it restarts its clock instead of catching up with a burst of blocks
const MAX_LAG: Duration = Duration::from_millis(200);

/// What the tone thread plays: the test tone or a test signal
enum Gen {
    Tone(ToneGen),
    Signal(crate::signal::SignalGen),
}

impl Gen {
    fn fill(&mut self, out: &mut [u8]) {
        match self {
            Gen::Tone(t) => t.fill(out),
            Gen::Signal(s) => s.fill(out),
        }
    }
}

/// Body of the test tone thread; `signal`: a test signal in its place
/// (stereo). `asked`: when the thread was asked for
pub(crate) fn run(
    sample_rate: u32,
    signal: Option<crate::signal::Signal>,
    mut sink: Box<dyn Sink>,
    shared: Arc<Shared>,
    asked: Instant,
) {
    let running = asked.elapsed();
    // Multimedia priority like the WASAPI capture thread it stands in for:
    // at normal priority a busy PC can hold it back for tens of ms
    let _mmcss = crate::register_mmcss();
    let raised = asked.elapsed();
    let (fmt, mut tone) = match signal {
        Some(s) => (
            crate::Format { sample_rate, channels: 2, sample_format: SampleFormat::F32 },
            Gen::Signal(s.generator(sample_rate)),
        ),
        None => {
            let fmt = format(sample_rate);
            let t = if fmt.channels == 4 {
                ToneGen::new_quad(sample_rate)
            } else if explore() {
                ToneGen::new_explore(sample_rate)
            } else {
                ToneGen::new(sample_rate)
            };
            (fmt, Gen::Tone(t))
        }
    };
    let frames = ToneGen::new(sample_rate).block_frames();
    let mut buf = vec![0u8; frames * fmt.bytes_per_frame()];
    let mut next = Instant::now();
    tracing::debug!(
        "test tone: {sample_rate} Hz, {} channel(s), {frames} frames per {} ms block",
        fmt.channels,
        BLOCK.as_millis()
    );
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    tracing::debug!(
        "test tone: first block {:.1} ms after the start (running {:.1}, priority {:.1} ms)",
        ms(asked.elapsed()),
        ms(running),
        ms(raised - running)
    );
    shared.period_us.store(BLOCK.as_micros() as u64, Ordering::Relaxed);
    while !shared.stop.load(Ordering::Acquire) {
        tone.fill(&mut buf);
        sink.audio(&buf, frames, fmt);
        shared.frames.fetch_add(frames as u64, Ordering::Relaxed);
        next += BLOCK;
        let now = Instant::now();
        if now < next {
            // std's sleep uses a high-resolution waitable timer on Windows
            // 10 1803+, so v1's timeBeginPeriod(1) is not needed for
            // 10 ms pacing
            thread::sleep(next - now);
        } else if now - next > MAX_LAG {
            tracing::debug!("test tone: {} ms behind, restarting the clock", (now - next).as_millis());
            next = now;
        }
    }
    tracing::debug!("test tone: stopped after {} frames", shared.frames.load(Ordering::Relaxed));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(bytes: &[u8]) -> Vec<f32> {
        bytes.as_chunks::<4>().0.iter().map(|&c| f32::from_le_bytes(c)).collect()
    }

    #[test]
    fn first_samples_match_v1() {
        let mut g = ToneGen::new(48_000);
        assert_eq!(g.block_frames(), 480);
        let mut buf = vec![0u8; 480 * 8];
        g.fill(&mut buf);
        let s = samples(&buf);
        for (i, frame) in s.as_chunks::<2>().0.iter().enumerate() {
            let t = i as f64 / 48_000.0;
            let l = (0.5 * (std::f64::consts::TAU * 1000.0 * t).sin()) as f32;
            let r = (0.5 * (std::f64::consts::TAU * 1500.0 * t).sin()) as f32;
            assert_eq!(frame[0], l, "left {i}");
            assert_eq!(frame[1], r, "right {i}");
        }
    }

    #[test]
    fn amplitude_and_frequency() {
        let rate = 44_100;
        let mut g = ToneGen::new(rate);
        let mut buf = vec![0u8; rate as usize * 8]; // one second
        g.fill(&mut buf);
        let s = samples(&buf);
        let left: Vec<f32> = s.iter().step_by(2).copied().collect();
        let right: Vec<f32> = s.iter().skip(1).step_by(2).copied().collect();
        let peak = |v: &[f32]| v.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!((peak(&left) - 0.5).abs() < 1e-3);
        assert!((peak(&right) - 0.5).abs() < 1e-3);
        // Rising zero crossings in one second = frequency
        let crossings = |v: &[f32]| v.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as i64;
        assert!((crossings(&left) - 1000).abs() <= 1);
        assert!((crossings(&right) - 1500).abs() <= 1);
    }

    #[test]
    fn quad_channels_beep_their_number_of_times_at_their_own_tone() {
        let rate = 48_000;
        let mut g = ToneGen::new_quad(rate);
        let mut buf = vec![0u8; (rate * QUAD_CYCLE_S) as usize * 16];
        g.fill(&mut buf);
        let s = samples(&buf);
        for (ch, hz) in QUAD_HZ.iter().enumerate() {
            let v: Vec<f32> = s.iter().skip(ch).step_by(4).copied().collect();
            // Beeps: runs of sound split by silence longer than a period
            let ms = |i: usize| i as f64 * 1000.0 / f64::from(rate);
            let loud: Vec<usize> = (0..v.len()).filter(|&i| v[i].abs() > 0.05).collect();
            let beeps = 1 + loud.windows(2).filter(|w| ms(w[1] - w[0]) > 50.0).count();
            assert_eq!(beeps, ch + 1, "channel {ch}");
            assert!(ms(*loud.last().unwrap()) < f64::from((ch as u32 + 1) * 2 * BEEP_MS));
            // Its own tone: rising zero crossings within the first beep
            let first: Vec<f32> = v[..(rate as usize * 100 / 1000)].to_vec();
            let crossings = first.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64;
            assert!((crossings - hz / 10.0).abs() <= 2.0, "channel {ch}: {crossings}");
            let peak = v.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!((peak - 0.5).abs() < 1e-3);
        }
    }

    #[test]
    fn explore_tone_steps_frequency_and_pans_across_channels() {
        let rate = 48_000;
        let mut g = ToneGen::new_explore(rate);
        let seg = (rate * EXPLORE_SEG_MS / 1000) as usize;
        // A few seconds, enough to cover several segments
        let frames = seg * 20;
        let mut buf = vec![0u8; frames * 8];
        g.fill(&mut buf);
        let s = samples(&buf);
        assert_eq!(buf.len() % 8, 0);
        // Stereo, never over half amplitude (the ≤ 0.5 safety limit)
        let peak = s.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak <= 0.5 + 1e-3, "peak {peak}");
        // Classify each segment's channel placement by its energy
        let mid = seg / 2;
        let (mut left_only, mut right_only, mut both) = (0, 0, 0);
        let mut freqs = std::collections::BTreeSet::new();
        for k in 0..20usize {
            // Measure near the segment middle, away from the ramps
            let base = (k * seg + mid) * 2;
            let (mut lmax, mut rmax) = (0f32, 0f32);
            for i in 0..100 {
                lmax = lmax.max(s[base + i * 2].abs());
                rmax = rmax.max(s[base + i * 2 + 1].abs());
            }
            match (lmax > 0.05, rmax > 0.05) {
                (true, false) => left_only += 1,
                (false, true) => right_only += 1,
                (true, true) => both += 1,
                _ => {}
            }
            // Frequency from zero crossings over the whole segment (louder side)
            let side: Vec<f32> =
                (0..seg).map(|i| if lmax >= rmax { s[(k * seg + i) * 2] } else { s[(k * seg + i) * 2 + 1] }).collect();
            let cross = side.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            let hz = cross as f64 / (EXPLORE_SEG_MS as f64 / 1000.0);
            freqs.insert(hz.round() as i64 / 50); // bucket to tolerate rounding
        }
        // All three placements occur, and more than one frequency is used
        assert!(left_only > 0, "no left-only segment");
        assert!(right_only > 0, "no right-only segment");
        assert!(both > 0, "no both-channels segment");
        assert!(freqs.len() >= 3, "frequency barely changes: {freqs:?}");
    }

    #[test]
    fn phase_continues_across_blocks_and_seconds() {
        // Block by block over 2.5 s equals one long fill
        let rate = 48_000;
        let mut a = ToneGen::new(rate);
        let mut b = ToneGen::new(rate);
        let mut long = vec![0u8; 120_000 * 8];
        a.fill(&mut long);
        let mut pieces = Vec::new();
        let mut block = vec![0u8; 480 * 8];
        for _ in 0..250 {
            b.fill(&mut block);
            pieces.extend_from_slice(&block);
        }
        assert_eq!(long, pieces);
        // and the second second repeats the first exactly
        assert_eq!(long[..48_000 * 8], long[48_000 * 8..96_000 * 8]);
    }
}
