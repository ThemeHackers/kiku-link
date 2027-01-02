//! Classic surround: each speaker's delay heard by a microphone at the
//! listener, again and again, to see how it moves.
//!
//! Every [`PERIOD_US`] the four speakers click in turn ([`pipeline::clicks`]:
//! FL, FR on this core's streams, RL, RR on the second adapter's core, each
//! [`SPACING_US`] after the one before). A recording device of Windows
//! records the room; for each click the recording is searched for it in the
//! [`WINDOW_FROM_US`]..[`WINDOW_TO_US`] after it was captured, and the delay
//! from its capture to its sound is kept: the speaker's delay, the same
//! path for all four (the capture, the core, Bluetooth, the speaker, the
//! room and the microphone). What matters is their difference and how it
//! moves; each cycle goes to a CSV file in the logs for a closer look.

use std::collections::VecDeque;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use audio_capture::Source;
use pipeline::clicks::{self, Schedule};

/// The speakers in the order they click
pub const SPEAKERS: [&str; 4] = ["FL", "FR", "RL", "RR"];
/// One cycle of four clicks
pub const PERIOD_US: u64 = 2_000_000;
/// Between two speakers' clicks
pub const SPACING_US: u64 = 500_000;
/// Where a click is looked for after its capture (a speaker's delay is
/// between: Bluetooth's 100-400 ms and the rest)
const WINDOW_FROM_US: u64 = 20_000;
const WINDOW_TO_US: u64 = 520_000;
/// The first cycle: this long after the start (both cores have it by then)
const LEAD_US: u64 = 1_500_000;
/// A click is heard when its match stands this far above the rest
const MIN_QUALITY: f32 = 6.0;
/// How much recording is kept
const KEEP_US: u64 = 8_000_000;
/// The results kept per speaker (10 minutes)
const KEEP_RESULTS: usize = 300;

/// The schedule of one core's clicks: `left`, `right` the speakers' places
/// in [`SPEAKERS`]
pub fn schedule(epoch_us: u64, left: usize, right: usize) -> Schedule {
    Schedule {
        epoch_us,
        period_us: PERIOD_US,
        left_us: Some(left as u64 * SPACING_US),
        right_us: Some(right as u64 * SPACING_US),
    }
}

/// A speaker's delays heard so far
#[derive(Debug, Clone, Default)]
pub struct Speaker {
    /// (cycle's start µs, delay ms) of the clicks heard
    pub heard: VecDeque<(u64, f32)>,
    /// (cycle's start µs, level dB at the microphone) of the clicks heard
    pub levels: VecDeque<(u64, f32)>,
    /// Clicks not heard
    pub missed: u32,
    /// The last cycle's delay (none: not heard)
    pub last: Option<f32>,
}

impl Speaker {
    fn push(&mut self, at: u64, heard: Option<(f32, f32)>) {
        self.last = heard.map(|h| h.0);
        match heard {
            Some((ms, db)) => {
                self.heard.push_back((at, ms));
                self.levels.push_back((at, db));
                if self.heard.len() > KEEP_RESULTS {
                    self.heard.pop_front();
                    self.levels.pop_front();
                }
            }
            None => self.missed += 1,
        }
    }

    /// The median delay and level of the cycles from `since` (µs); none
    /// below `min` heard
    pub fn median_since(&self, since: u64, min: usize) -> Option<(f32, f32)> {
        let median = |v: &VecDeque<(u64, f32)>| {
            let mut x: Vec<f32> = v.iter().filter(|(t, _)| *t >= since).map(|&(_, v)| v).collect();
            if x.len() < min.max(1) {
                return None;
            }
            x.sort_by(f32::total_cmp);
            Some(x[x.len() / 2])
        };
        Some((median(&self.heard)?, median(&self.levels)?))
    }

    /// The mean, lowest and highest delay, and how fast it moves (ms per
    /// minute, a line through them; none below 5 heard)
    pub fn summary(&self) -> Option<(f32, f32, f32, Option<f32>)> {
        if self.heard.is_empty() {
            return None;
        }
        let n = self.heard.len() as f64;
        let mean = self.heard.iter().map(|&(_, v)| f64::from(v)).sum::<f64>() / n;
        let min = self.heard.iter().map(|&(_, v)| v).fold(f32::MAX, f32::min);
        let max = self.heard.iter().map(|&(_, v)| v).fold(f32::MIN, f32::max);
        let drift = (self.heard.len() >= 5).then(|| {
            let t0 = self.heard[0].0;
            let xs: Vec<f64> = self.heard.iter().map(|&(t, _)| (t - t0) as f64 / 60e6).collect();
            let mx = xs.iter().sum::<f64>() / n;
            let (mut sxy, mut sxx) = (0.0, 0.0);
            for (x, &(_, y)) in xs.iter().zip(&self.heard) {
                sxy += (x - mx) * (f64::from(y) - mean);
                sxx += (x - mx) * (x - mx);
            }
            if sxx > 0.0 { (sxy / sxx) as f32 } else { 0.0 }
        });
        Some((mean as f32, min, max, drift))
    }
}

/// The recording: mono samples (the first channel) and when the newest came
struct Recording {
    rate: u32,
    samples: VecDeque<f32>,
    /// Frames recorded so far, and when the last came (µs)
    total: u64,
    newest_us: u64,
}

impl Recording {
    /// When the frame `index` (of all recorded) was recorded
    fn time_of(&self, index: u64) -> f64 {
        self.newest_us as f64 - (self.total.saturating_sub(index + 1)) as f64 * 1e6 / f64::from(self.rate.max(1))
    }

    /// The frames recorded between `from_us` and `to_us`: the first one's
    /// index and the samples; none while not all are in
    fn between(&self, from_us: u64, to_us: u64) -> Option<(u64, Vec<f32>)> {
        if self.rate == 0 || (self.newest_us as f64) < to_us as f64 {
            return None;
        }
        let per = 1e6 / f64::from(self.rate);
        let oldest = self.total - self.samples.len() as u64;
        let first = self.total as f64 - 1.0 - (self.newest_us as f64 - from_us as f64) / per;
        let last = self.total as f64 - 1.0 - (self.newest_us as f64 - to_us as f64) / per;
        if first < oldest as f64 {
            return None;
        }
        let (first, last) = (first.ceil() as u64, last.floor() as u64);
        let from = (first - oldest) as usize;
        let to = ((last - oldest) as usize + 1).min(self.samples.len());
        Some((first, self.samples.range(from..to).copied().collect()))
    }
}

struct Sink {
    rec: Arc<Mutex<Recording>>,
}

impl audio_capture::Sink for Sink {
    fn audio(&mut self, data: &[u8], frames: usize, format: audio_capture::Format) {
        let ch = usize::from(format.channels.max(1));
        let bps = format.sample_format.bytes_per_sample();
        let sample = |b: &[u8]| match format.sample_format {
            audio_capture::SampleFormat::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            audio_capture::SampleFormat::I16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
            audio_capture::SampleFormat::I32 => {
                (f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) / 2_147_483_648.0) as f32
            }
        };
        let mut r = self.rec.lock().unwrap_or_else(|e| e.into_inner());
        r.rate = format.sample_rate;
        for f in data.chunks_exact(ch * bps).take(frames) {
            r.samples.push_back(sample(&f[..bps]));
        }
        r.total += frames as u64;
        r.newest_us = clicks::now_us();
        let keep = (KEEP_US * u64::from(r.rate) / 1_000_000) as usize;
        while r.samples.len() > keep {
            r.samples.pop_front();
        }
    }

    fn silence(&mut self, frames: usize, format: audio_capture::Format) {
        let mut r = self.rec.lock().unwrap_or_else(|e| e.into_inner());
        r.rate = format.sample_rate;
        r.samples.extend(std::iter::repeat_n(0.0, frames));
        r.total += frames as u64;
        r.newest_us = clicks::now_us();
        let keep = (KEEP_US * u64::from(r.rate) / 1_000_000) as usize;
        while r.samples.len() > keep {
            r.samples.pop_front();
        }
    }
}

/// Where `click` is in `x`: the sample it starts at (fractional), how far
/// its match stands above the rest and its level against the click sent
/// (dB); none when it does not stand out
pub fn find_click(x: &[f32], click: &[f32]) -> Option<(f64, f32, f32)> {
    if x.len() <= click.len() || click.is_empty() {
        return None;
    }
    let n = x.len() - click.len() + 1;
    let corr: Vec<f32> = (0..n).map(|j| click.iter().zip(&x[j..]).map(|(a, b)| a * b).sum::<f32>().abs()).collect();
    let (best, &peak) = corr.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let rms = (corr.iter().map(|v| v * v).sum::<f32>() / n as f32).sqrt();
    if rms <= 0.0 {
        return None;
    }
    let quality = peak / rms;
    if quality < MIN_QUALITY {
        return None;
    }
    // Between samples: a parabola through the peak and its neighbours
    let frac = if best > 0 && best + 1 < n {
        let (a, b, c) = (corr[best - 1], corr[best], corr[best + 1]);
        let d = a - 2.0 * b + c;
        if d.abs() > f32::EPSILON { f64::from(0.5 * (a - c) / d) } else { 0.0 }
    } else {
        0.0
    };
    let energy: f32 = click.iter().map(|v| v * v).sum();
    let db = 20.0 * (peak / energy.max(f32::MIN_POSITIVE)).max(1e-9).log10();
    Some((best as f64 + frac, quality, db))
}

/// A measurement running: the recording, the cycles looked at
pub struct Measurement {
    running: Option<audio_capture::Running>,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

/// What it found
#[derive(Debug, Clone, Default)]
pub struct State {
    pub epoch_us: u64,
    pub speakers: [Speaker; 4],
    pub cycles: u32,
    pub csv: Option<PathBuf>,
    pub error: Option<String>,
    pub mic_rate: u32,
}

impl Measurement {
    /// Records from `mic` (empty: the default recording device) and looks
    /// for the clicks of the cycles from `epoch_us`; each cycle to `csv`
    pub fn start(mic: &str, epoch_us: u64, csv: Option<PathBuf>) -> Result<Measurement, String> {
        let source = if mic.trim().is_empty() {
            Source::CaptureDevice { id: String::new() }
        } else {
            Source::CaptureDevice { id: mic.to_string() }
        };
        let options = audio_capture::CaptureOptions {
            preferred_rate: None,
            fill_silence: false,
            raw: true,
            silence_behind: false,
            low_latency: false,
        };
        let capture = audio_capture::Capture::open(&source, &options).map_err(|e| match e {
            audio_capture::CaptureError::DeviceNotFound(_) => "recording device not found".to_string(),
            other => other.to_string(),
        })?;
        let f = capture.format();
        tracing::info!(
            "classic surround: measuring with a microphone at {} Hz, {} channel(s)",
            f.sample_rate,
            f.channels
        );
        let rec =
            Arc::new(Mutex::new(Recording { rate: f.sample_rate, samples: VecDeque::new(), total: 0, newest_us: 0 }));
        let running = capture.start(Box::new(Sink { rec: rec.clone() })).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let state =
            Arc::new(Mutex::new(State { epoch_us, csv: csv.clone(), mic_rate: f.sample_rate, ..State::default() }));
        let mut file = csv.as_ref().and_then(|p| {
            let mut f = std::fs::File::create(p).ok()?;
            let _ = writeln!(f, "cycle_unix_us,FL_ms,FR_ms,RL_ms,RR_ms,FL_q,FR_q,RL_q,RR_q,FL_db,FR_db,RL_db,RR_db");
            Some(f)
        });
        {
            let (stop, state) = (stop.clone(), state.clone());
            std::thread::Builder::new()
                .name("classic-measure".into())
                .spawn(move || {
                    let mut cycle = 0u64;
                    let mut click = Vec::new();
                    while !stop.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(200));
                        let start = epoch_us + cycle * PERIOD_US;
                        let end = start + 3 * SPACING_US + WINDOW_TO_US;
                        let r = rec.lock().unwrap_or_else(|e| e.into_inner());
                        if r.rate == 0 || (r.newest_us as f64) < end as f64 {
                            continue;
                        }
                        if click.len() != (f64::from(r.rate) * clicks::CLICK_MS / 1000.0).round() as usize {
                            click = clicks::click(r.rate);
                        }
                        let mut row = [None; 4];
                        for (i, slot) in row.iter_mut().enumerate() {
                            let at = start + i as u64 * SPACING_US;
                            let Some((first, x)) = r.between(at + WINDOW_FROM_US, at + WINDOW_TO_US) else { continue };
                            *slot = find_click(&x, &click).map(|(pos, q, db)| {
                                let heard = r.time_of(first) + pos * 1e6 / f64::from(r.rate);
                                (((heard - at as f64) / 1000.0) as f32, q, db)
                            });
                        }
                        drop(r);
                        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                        for (sp, v) in s.speakers.iter_mut().zip(row) {
                            sp.push(start, v.map(|(ms, _, db)| (ms, db)));
                        }
                        s.cycles += 1;
                        drop(s);
                        let cell = |v: Option<(f32, f32, f32)>, q: bool| {
                            v.map_or(
                                String::new(),
                                |(ms, qu, _)| if q { format!("{qu:.1}") } else { format!("{ms:.2}") },
                            )
                        };
                        let level =
                            |v: Option<(f32, f32, f32)>| v.map_or(String::new(), |(_, _, db)| format!("{db:.1}"));
                        tracing::info!(
                            "classic surround: measured delays FL {} FR {} RL {} RR {} ms",
                            cell(row[0], false),
                            cell(row[1], false),
                            cell(row[2], false),
                            cell(row[3], false)
                        );
                        if let Some(f) = file.as_mut() {
                            let _ = writeln!(
                                f,
                                "{start},{},{},{},{},{},{},{},{},{},{},{},{}",
                                cell(row[0], false),
                                cell(row[1], false),
                                cell(row[2], false),
                                cell(row[3], false),
                                cell(row[0], true),
                                cell(row[1], true),
                                cell(row[2], true),
                                cell(row[3], true),
                                level(row[0]),
                                level(row[1]),
                                level(row[2]),
                                level(row[3])
                            );
                        }
                        cycle += 1;
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Measurement { running: Some(running), stop, state })
    }

    /// The cycles' epoch for a start now
    pub fn epoch_now() -> u64 {
        clicks::now_us() + LEAD_US
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

impl Drop for Measurement {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

/// What a calibration sets: each pair's shift (us, positive: its left one
/// later), the four outputs' delays (ms) and levels (dB)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration {
    pub front_shift_us: i32,
    pub rear_shift_us: i32,
    pub delay_ms: [f32; 4],
    pub out_db: [f32; 4],
}

/// The longest pair shift (us) and mixer delay (ms)
const MAX_SHIFT_US: i32 = 100_000;
const MAX_DELAY_MS: f32 = 500.0;
/// The quietest an output is set to match the others (dB)
const MIN_OUT_DB: f32 = -40.0;

/// The settings that make the four speakers heard at once and alike from
/// what was `measured` (per speaker: delay ms, level dB) with `shifts` (us)
/// in force. A pair's shift holds back its earlier speaker (positive: the
/// left one), its clicks too; the mixer delays each output, not the clicks
/// (added after it): `_delay_ms` is not in them.
/// The pairs come together within themselves by their shifts, each at its
/// later speaker, the fronts and the rear by the delays of the earlier
/// pair; each speaker's level comes down to the quietest's (the clicks are
/// sent past the levels).
pub fn calibrate(measured: [(f32, f32); 4], shifts: [i32; 2], _delay_ms: [f32; 4]) -> Calibration {
    // Each speaker as it would be heard without shift: the left one held
    // back by a positive shift, the right one by a negative one (the clicks
    // pass the mixer's delays by)
    let base: [f32; 4] = std::array::from_fn(|i| {
        let shift = if i % 2 == 0 { shifts[i / 2] } else { -shifts[i / 2] };
        measured[i].0 - shift.max(0) as f32 / 1000.0
    });
    let shift = |l: usize| (((base[l + 1] - base[l]) * 1000.0).round() as i32).clamp(-MAX_SHIFT_US, MAX_SHIFT_US);
    // Where the shift brings each pair together
    let (front, rear) = (base[0].max(base[1]), base[2].max(base[3]));
    let (df, dr) =
        if rear > front { ((rear - front).min(MAX_DELAY_MS), 0.0) } else { (0.0, (front - rear).min(MAX_DELAY_MS)) };
    let quietest = measured.iter().map(|m| m.1).fold(f32::MAX, f32::min);
    Calibration {
        front_shift_us: shift(0),
        rear_shift_us: shift(2),
        delay_ms: [df, df, dr, dr],
        out_db: std::array::from_fn(|i| (quietest - measured[i].1).clamp(MIN_OUT_DB, 0.0)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn calibration_brings_the_four_together() {
        // FR 6 ms after FL, the rear 40 ms after the fronts, RR 5 ms after
        // RL; RL 3 dB louder. Nothing set yet.
        let measured = [(230.0, -30.0), (236.0, -30.0), (270.0, -27.0), (275.0, -30.0)];
        let c = super::calibrate(measured, [0, 0], [0.0; 4]);
        assert_eq!((c.front_shift_us, c.rear_shift_us), (6_000, 5_000));
        // The fronts are together at 236 ms, the rear at 275
        assert_eq!(c.delay_ms, [39.0, 39.0, 0.0, 0.0]);
        assert_eq!(c.out_db, [0.0, 0.0, -3.0, 0.0]);
        // Measured again with those in force (the shifts move the clicks,
        // the mixer's delays do not): the same settings
        let after = [(236.0, -30.0), (236.0, -30.0), (275.0, -27.0), (275.0, -30.0)];
        let again = super::calibrate(after, [6_000, 5_000], c.delay_ms);
        assert_eq!((again.front_shift_us, again.rear_shift_us, again.delay_ms), (6_000, 5_000, c.delay_ms));
        // The right one of the fronts earlier: it is the one held back
        let measured = [(236.0, -30.0), (230.0, -30.0), (270.0, -30.0), (270.0, -30.0)];
        let c = super::calibrate(measured, [0, 0], [0.0; 4]);
        assert_eq!((c.front_shift_us, c.rear_shift_us, c.delay_ms), (-6_000, 0, [34.0, 34.0, 0.0, 0.0]));
        let after = [(236.0, -30.0), (236.0, -30.0), (270.0, -30.0), (270.0, -30.0)];
        assert_eq!(super::calibrate(after, [-6_000, 0], c.delay_ms), c);
    }

    use super::*;

    #[test]
    fn a_click_is_found_where_it_is_in_noise() {
        let click = clicks::click(48_000);
        let mut x: Vec<f32> = (0..24_000).map(|i| ((i * 7919 % 101) as f32 / 101.0 - 0.5) * 0.02).collect();
        for (i, v) in click.iter().enumerate() {
            x[10_000 + i] += v * 0.5;
        }
        let (pos, q, db) = find_click(&x, &click).unwrap();
        assert!((pos - 10_000.0).abs() < 1.0, "{pos}");
        assert!(q > MIN_QUALITY);
        // Heard at half the click's level
        assert!((db + 6.0).abs() < 0.5, "{db}");
        // Noise alone: nothing
        let noise: Vec<f32> = x.iter().take(9_000).copied().collect();
        assert!(find_click(&noise, &click).is_none());
    }

    #[test]
    fn a_recording_knows_when_each_frame_came() {
        let mut r = Recording {
            rate: 1_000,
            samples: (0..1000).map(|i| i as f32).collect(),
            total: 1000,
            newest_us: 10_000_000,
        };
        // Frame 999 at 10 s, frame 0 at 9.001 s
        assert!((r.time_of(999) - 10_000_000.0).abs() < 1.0);
        let (first, x) = r.between(9_500_000, 9_600_000).unwrap();
        assert_eq!(first, 499);
        assert_eq!(x.len(), 101);
        assert!(r.between(9_500_000, 10_500_000).is_none());
        r.samples.drain(..600);
        assert!(r.between(9_100_000, 9_200_000).is_none());
    }

    #[test]
    fn drift_is_a_line_through_the_delays() {
        let mut s = Speaker::default();
        for i in 0..10u64 {
            s.push(i * 60_000_000, Some((200.0 + i as f32, -20.0)));
        }
        let (mean, min, max, drift) = s.summary().unwrap();
        assert!((mean - 204.5).abs() < 0.01 && min == 200.0 && max == 209.0);
        assert!((drift.unwrap() - 1.0).abs() < 0.01);
    }
}
