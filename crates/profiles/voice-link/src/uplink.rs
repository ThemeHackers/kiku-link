//! The uplink: a capture reduced to mono 16-bit PCM at the voice rate, from
//! the capture thread ([`UplinkSink`]) to whoever encodes it for the
//! headphones ([`UplinkConsumer`], on the BTstack thread).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use audio_capture::{Format, SampleFormat, Sink};
use audio_driver_proto::rate::Control;

use crate::resample::Resampler;
use audio_render::{PcmProducer, RenderCounters, VoiceFeed, pcm_channel};

/// Queued before the first samples go out, and again after an underrun:
/// a 10 ms capture packet, a 7.5 ms SCO pull and scheduling jitter
pub const PREFILL_MS: u32 = 30;
/// How far the queue may stray from the prefill while the source follows the
/// headphones' clock itself
pub(crate) const TOLERANCE_MS: u32 = 10;

/// Counters of an uplink
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UplinkStats {
    /// Samples delivered by the capture (after conversion)
    pub captured: u64,
    /// Samples the queue had no room for
    pub overflow: u64,
    /// Samples read from the queue for the encoder
    pub popped: u64,
    /// Zero samples in their place because the queue was short (start and underruns)
    pub zeros: u64,
    /// Times the queue ran dry, after it had been filled
    pub underruns: u64,
    /// Samples left out because they came too late: more than the prefill
    /// came before the first sound, or the headphones took none for a while
    pub dropped: u64,
    /// How much faster than they come the samples are read (ppm), to follow
    /// the headphones' clock
    pub speed_ppm: i32,
}

/// Converts captured audio to mono i16 at the voice rate. Implements
/// [`audio_capture::Sink`]: open the capture with `preferred_rate` = the
/// voice rate so Windows resamples; the sink then only converts the sample
/// type and downmixes (the average of all channels). A capture at another
/// rate goes through a windowed-sinc resampler.
pub struct UplinkSink {
    rate: u32,
    producer: PcmProducer,
    captured: Arc<AtomicU64>,
    mono: Vec<f32>,
    resampled: Vec<f32>,
    pcm: Vec<i16>,
    /// For the capture rate it was made for
    resampler: Option<(u32, Resampler)>,
}

/// The encoder's side of an uplink
pub struct UplinkConsumer {
    rate: u32,
    prefill_ms: u32,
    feed: VoiceFeed,
    counters: RenderCounters,
    captured: Arc<AtomicU64>,
    /// The microphone test: its recording plays in place of the capture
    tap: Option<crate::MicTap>,
    /// Changes what goes to the encoder in place (the playback EQ)
    process: Option<Process>,
    /// Sees what goes to the encoder (the rate and the samples)
    watch: Option<Watch>,
    pace: Option<Pace>,
}

/// Makes the source run this many ppm faster than the PC's clock, and tells
/// whether it does ([`audio_capture::ClockRate::follow`])
pub type SourceClock = Box<dyn Fn(i32) -> bool + Send>;

/// The source runs as fast as the headphones take the samples, so they are
/// played as they come, neither faster nor slower
struct Pace {
    source: SourceClock,
    /// Where [`VoiceFeed`] likes the queue, too: it looks at the level just
    /// before a capture packet comes, this at the average
    target_us: u32,
    control: Control,
    start: Instant,
}

impl Pace {
    fn new(source: SourceClock, prefill_ms: u32) -> Pace {
        let target_us = (prefill_ms + TOLERANCE_MS) * 1000;
        Pace { source, target_us, control: Control::new(target_us), start: Instant::now() }
    }

    /// `queued_us`: how much audio waits, `now_us` after the start. With a new
    /// correction: whether the source follows.
    fn observe(&mut self, now_us: u64, queued_us: u32) -> Option<bool> {
        let ppb = self.control.observe(now_us, queued_us)?;
        let follows = (self.source)(ppb / 1000);
        if !follows {
            // The speed does it, and leaves the queue where it likes
            self.control = Control::new(self.target_us);
        }
        Some(follows)
    }
}

/// A watcher of the samples popped: on the encoder's thread, so it must not
/// block or allocate as a rule
pub type Watch = Box<dyn FnMut(u32, &[i16]) + Send>;

/// A change to the samples popped, in place, before they are watched: on
/// the encoder's thread, so it must not block or allocate as a rule
pub type Process = Box<dyn FnMut(&mut [i16]) + Send>;

impl UplinkSink {
    /// An uplink at `rate` Hz whose queue holds `capacity_ms` (at least
    /// 60 ms, so the prefill and a capture packet fit)
    pub fn new(rate: u32, capacity_ms: u32) -> (UplinkSink, UplinkConsumer) {
        UplinkSink::with_prefill(rate, capacity_ms, PREFILL_MS)
    }

    /// Like [`UplinkSink::new`], with another wait than [`PREFILL_MS`] before
    /// the first samples go out
    pub fn with_prefill(rate: u32, capacity_ms: u32, prefill_ms: u32) -> (UplinkSink, UplinkConsumer) {
        assert!(rate > 0);
        let capacity = (rate as usize * capacity_ms.max(60) as usize / 1000).max(1);
        let (producer, consumer) = pcm_channel(capacity);
        let captured = Arc::new(AtomicU64::new(0));
        let prefill = (rate * prefill_ms / 1000) as usize;
        let sink = UplinkSink {
            rate,
            producer,
            captured: captured.clone(),
            mono: Vec::with_capacity(rate as usize / 10),
            resampled: Vec::with_capacity(rate as usize / 10),
            pcm: Vec::with_capacity(rate as usize / 10),
            resampler: None,
        };
        let consumer = UplinkConsumer {
            rate,
            prefill_ms,
            counters: consumer.counters(),
            // The headphones' clock against the PC's
            feed: VoiceFeed::new(consumer, rate, prefill, rate),
            captured,
            tap: None,
            process: None,
            watch: None,
            pace: None,
        };
        (sink, consumer)
    }

    fn push(&mut self, input_rate: u32) {
        let samples = if input_rate == self.rate {
            self.resampler = None;
            &self.mono
        } else {
            if self.resampler.as_ref().is_none_or(|(r, _)| *r != input_rate) {
                tracing::debug!("voice link: uplink resamples {input_rate} Hz to {} Hz", self.rate);
                self.resampler = Some((input_rate, Resampler::new(input_rate, self.rate)));
            }
            self.resampled.clear();
            let (_, r) = self.resampler.as_mut().expect("set above");
            r.process(&self.mono, &mut self.resampled);
            &self.resampled
        };
        self.captured.fetch_add(samples.len() as u64, Ordering::Relaxed);
        self.pcm.clear();
        self.pcm.extend(samples.iter().map(|&s| to_i16(s)));
        self.producer.push(&self.pcm);
    }
}

/// f32 (nominally -1..1) to i16, rounded and clamped
pub(crate) fn to_i16(s: f32) -> i16 {
    (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16
}

/// Averages the channels of `frames` interleaved frames of `format` into `out`
fn downmix(data: &[u8], frames: usize, format: Format, out: &mut Vec<f32>) {
    out.clear();
    let ch = usize::from(format.channels.max(1));
    let bps = format.sample_format.bytes_per_sample();
    let frames = frames.min(data.len() / (ch * bps));
    let scale = 1.0 / ch as f32;
    for frame in data[..frames * ch * bps].chunks_exact(ch * bps) {
        let sum: f32 = frame
            .chunks_exact(bps)
            .map(|b| match format.sample_format {
                SampleFormat::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                SampleFormat::I16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
                SampleFormat::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
            })
            .sum();
        out.push(sum * scale);
    }
}

impl Sink for UplinkSink {
    fn audio(&mut self, data: &[u8], frames: usize, format: Format) {
        downmix(data, frames, format, &mut self.mono);
        self.push(format.sample_rate);
    }

    fn silence(&mut self, frames: usize, format: Format) {
        self.mono.clear();
        self.mono.resize(frames, 0.0);
        self.push(format.sample_rate);
    }
}

impl UplinkConsumer {
    /// The voice rate
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Fills `out` with mono samples, or with zeros where the queue is short.
    /// Never blocks.
    ///
    /// Zeros also come until the queue holds the prefill, at the start
    /// and after an underrun. The capture runs on another clock than the
    /// Bluetooth link, so the samples are played a little faster or slower to
    /// keep the queue near the prefill ([`VoiceFeed`]).
    pub fn pop(&mut self, out: &mut [i16]) {
        let now_us = self.pace.as_ref().map_or(0, |p| p.start.elapsed().as_micros() as u64);
        self.pop_at(now_us, out);
    }

    /// `now_us`: since the pace was set
    fn pop_at(&mut self, now_us: u64, out: &mut [i16]) {
        let queued = self.feed.queued();
        self.feed.fill_pcm(out);
        // Not while the queue fills up at the start or after an underrun
        if let Some(pace) = self.pace.as_mut()
            && self.feed.playing()
            && let Some(follows) = pace.observe(now_us, (queued as u64 * 1_000_000 / u64::from(self.rate)) as u32)
        {
            // Only one of the two corrects the clocks
            self.feed.set_slack(if follows { (self.rate * TOLERANCE_MS / 1000) as usize } else { 0 });
        }
        // The capture keeps flowing (its queue stays primed) while the
        // microphone test's recording replaces it
        if let Some(tap) = &self.tap {
            tap.play_into(self.rate, out);
        }
        if let Some(process) = self.process.as_mut() {
            process(out);
        }
        if let Some(watch) = self.watch.as_mut() {
            watch(self.rate, out);
        }
    }

    /// `process` changes every pop's samples before they go to the encoder
    pub fn set_process(&mut self, process: Process) {
        self.process = Some(process);
    }

    /// The source's clock follows the headphones' as far as `source` can
    pub fn set_source_clock(&mut self, source: SourceClock) {
        self.pace = Some(Pace::new(source, self.prefill_ms));
    }

    /// `watch` sees every pop's samples as they go to the encoder
    pub fn set_watch(&mut self, watch: Watch) {
        self.watch = Some(watch);
    }

    /// While `tap` plays its recording, it goes to the headphones instead of
    /// the capture
    pub fn set_tap(&mut self, tap: crate::MicTap) {
        self.tap = Some(tap);
    }

    /// How much waits before it plays
    pub fn prefill_ms(&self) -> u32 {
        self.prefill_ms
    }

    /// Samples waiting in the queue
    pub fn queued(&self) -> usize {
        self.feed.queued()
    }

    pub fn stats(&self) -> UplinkStats {
        let s = self.counters.stats();
        UplinkStats {
            captured: self.captured.load(Ordering::Relaxed),
            overflow: s.overflow,
            popped: s.frames_written,
            zeros: s.silence_frames,
            underruns: s.underruns,
            dropped: s.dropped,
            speed_ppm: s.ratio_ppm,
        }
    }

    /// The samples as they came: for tests that compare them
    #[cfg(test)]
    pub(crate) fn hold_speed(&mut self) {
        self.feed.set_slack(usize::MAX);
    }
}

impl std::fmt::Debug for UplinkSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UplinkSink").field("rate", &self.rate).finish()
    }
}

impl std::fmt::Debug for UplinkConsumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UplinkConsumer").field("rate", &self.rate).field("stats", &self.stats()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_stereo(frames: &[(f32, f32)]) -> Vec<u8> {
        frames.iter().flat_map(|&(l, r)| l.to_le_bytes().into_iter().chain(r.to_le_bytes())).collect()
    }

    fn mono(rate: u32) -> Format {
        Format { sample_rate: rate, channels: 1, sample_format: SampleFormat::I16 }
    }

    fn bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn converts_and_downmixes() {
        let mut out = Vec::new();
        let format = |channels, sample_format| Format { sample_rate: 16_000, channels, sample_format };
        downmix(&f32_stereo(&[(0.5, 0.25); 480]), 480, format(2, SampleFormat::F32), &mut out);
        assert_eq!(out, [0.375; 480]);
        let data: Vec<i16> = (0..400).map(|i| i * 10).collect();
        downmix(&bytes(&data), 400, format(1, SampleFormat::I16), &mut out);
        assert_eq!((out.len(), to_i16(out[7])), (400, 70));
        let data: Vec<u8> = (0..320 * 3).flat_map(|_| (1i32 << 30).to_le_bytes()).collect();
        downmix(&data, 320, format(3, SampleFormat::I32), &mut out);
        assert_eq!((out.len(), to_i16(out[0])), (320, 16_384));

        // And through the queue
        let (mut sink, mut cons) = UplinkSink::new(16_000, 100);
        sink.audio(&f32_stereo(&[(0.5, 0.25); 1600]), 1600, format(2, SampleFormat::F32));
        let mut out = [0i16; 480];
        cons.pop(&mut out);
        assert!(out[200..].iter().all(|s| (s - 12_288).abs() <= 1), "{:?}", &out[200..]);
    }

    #[test]
    fn the_process_changes_what_goes_to_the_encoder_before_it_is_watched() {
        let (mut sink, mut cons) = UplinkSink::new(16_000, 100);
        cons.set_process(Box::new(|s: &mut [i16]| s.iter_mut().for_each(|x| *x /= 2)));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = seen.clone();
        cons.set_watch(Box::new(move |_, s| s2.lock().unwrap().extend_from_slice(s)));
        let fmt = Format { sample_rate: 16_000, channels: 1, sample_format: SampleFormat::I16 };
        sink.audio(&bytes(&[1000; 1600]), 1600, fmt);
        let mut out = [0i16; 480];
        cons.pop(&mut out);
        assert!(out[200..].iter().all(|s| (s - 500).abs() <= 1), "{:?}", &out[200..]);
        assert_eq!(seen.lock().unwrap()[..], out);
    }

    /// Half an hour of 10 ms packets from a source whose clock is `off` ppm
    /// from the headphones', which take 7.5 ms at a time. After the first two
    /// minutes: how far the speed went from the samples' own, and the
    /// source's correction and the speed on average.
    fn half_an_hour(off: i32, follows: bool) -> (i32, i32, i32) {
        let (mut sink, mut cons) = UplinkSink::new(16_000, 200);
        let ppm = Arc::new(std::sync::atomic::AtomicI32::new(0));
        let asked = ppm.clone();
        cons.set_source_clock(Box::new(move |p| {
            asked.store(p, Ordering::Relaxed);
            follows
        }));
        let fmt = Format { sample_rate: 16_000, channels: 1, sample_format: SampleFormat::I16 };
        let packet = [0u8; 320];
        let mut out = [0i16; 120];
        // ns until the source's next packet
        let mut next = 0.0;
        let (mut most, mut speeds) = (0, 0i64);
        // One pop more or less before a packet moves the correction
        let mut sum = 0i64;
        for pop in 0..240_000u64 {
            let now = pop as f64 * 7_500_000.0;
            while next <= now {
                sink.audio(&packet, 160, fmt);
                let faster = f64::from(off) + if follows { f64::from(ppm.load(Ordering::Relaxed)) } else { 0.0 };
                next += 10_000_000.0 / (1.0 + faster / 1e6);
            }
            cons.pop_at(pop * 7500, &mut out);
            let s = cons.stats();
            assert_eq!(s.underruns, 0);
            if pop >= 16_000 {
                most = most.max(s.speed_ppm.abs());
                speeds += i64::from(s.speed_ppm);
                sum += i64::from(ppm.load(Ordering::Relaxed));
            }
        }
        (most, (sum / 224_000) as i32, (speeds / 224_000) as i32)
    }

    #[test]
    fn a_source_that_follows_is_played_as_it_comes() {
        for off in [0, 80, -150] {
            let (most, ppm, _) = half_an_hour(off, true);
            assert_eq!(most, 0, "{off} ppm");
            assert!((ppm + off).abs() <= 5, "{ppm} for {off}");
        }
        // One that does not: the speed does it
        let (_, _, speed) = half_an_hour(80, false);
        assert!((speed - 80).abs() <= 20, "{speed}");
    }

    #[test]
    fn prefill_then_underrun_counts_and_zero_fill() {
        let (mut sink, mut cons) = UplinkSink::new(16_000, 100);
        // 10 ms: less than the prefill, zeros come
        sink.audio(&bytes(&[1000; 160]), 160, mono(16_000));
        let mut out = [7i16; 120];
        cons.pop(&mut out);
        assert_eq!(out, [0; 120]);
        assert_eq!((cons.stats().underruns, cons.stats().popped), (0, 0));
        sink.audio(&bytes(&[1000; 480]), 480, mono(16_000));
        // 40 ms and what the filter still holds, then zeros again
        let heard: Vec<i16> = (0..8)
            .flat_map(|_| {
                cons.pop(&mut out);
                out
            })
            .collect();
        assert!(heard[200..500].iter().all(|s| (s - 1000).abs() <= 1), "{heard:?}");
        assert!(heard[720..].iter().all(|&s| s == 0), "{heard:?}");
        let s = cons.stats();
        assert_eq!((s.underruns, s.popped + s.dropped, s.captured, cons.queued()), (1, 640, 640, 0));
    }

    #[test]
    fn silence_is_queued_as_zeros() {
        let (mut sink, mut cons) = UplinkSink::new(16_000, 100);
        let fmt = Format { sample_rate: 16_000, channels: 2, sample_format: SampleFormat::F32 };
        sink.silence(800, fmt);
        assert_eq!(cons.queued(), 800);
        let mut out = [1i16; 240];
        cons.pop(&mut out);
        assert!(out.iter().all(|&s| s == 0));
        assert_eq!(cons.stats().underruns, 0);
    }

    #[test]
    fn full_queue_counts_overflow() {
        let (mut sink, cons) = UplinkSink::new(16_000, 60);
        let fmt = Format { sample_rate: 16_000, channels: 1, sample_format: SampleFormat::I16 };
        let data = vec![0u8; 2000 * 2];
        sink.audio(&data, 2000, fmt);
        assert_eq!(cons.queued(), 960);
        assert_eq!(cons.stats().overflow, 2000 - 960);
    }

    #[test]
    fn other_capture_rate_is_resampled() {
        let (mut sink, mut cons) = UplinkSink::new(16_000, 500);
        let fmt = Format { sample_rate: 48_000, channels: 2, sample_format: SampleFormat::F32 };
        let tone: Vec<(f32, f32)> = (0..4800)
            .map(|i| {
                let s = (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin()) as f32;
                (s, s)
            })
            .collect();
        // The headphones take none until all of it is there
        for block in tone.chunks(480) {
            sink.audio(&f32_stereo(block), block.len(), fmt);
        }
        // 100 ms in at 48 kHz, about 100 ms out at 16 kHz (less the filter delay)
        let q = cons.queued();
        assert!((1500..=1600).contains(&q), "{q}");
        // The newest 30 ms of it are played
        let mut out = vec![0i16; 480];
        out.chunks_mut(80).for_each(|o| cons.pop(o));
        let peak = out[200..400].iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((15_500..=17_000).contains(&peak), "peak {peak}");
    }

    /// A minute of a 500 Hz tone in 10 ms packets from a capture whose clock
    /// is `ppm` fast, and what the headphones hear, `pop` samples at a time.
    /// Every `late`th packet comes 10 ms later, with the next one. Also the
    /// samples waiting before each pop, on average and at least, of the last
    /// two thirds, in ms.
    fn call(rate: u32, ppm: f64, pop: usize, late: usize) -> (Vec<i16>, UplinkStats, [f64; 2]) {
        let (mut sink, mut cons) = UplinkSink::new(rate, 200);
        let packet = rate as usize / 100;
        let (mut heard, mut waits, mut sent, mut held) = (Vec::new(), Vec::new(), 0usize, Vec::new());
        let step = std::f64::consts::TAU * 500.0 / f64::from(rate);
        let mut out = vec![0i16; pop];
        while heard.len() < 60 * rate as usize {
            let now = heard.len() as f64 * (1.0 + ppm * 1e-6);
            while (sent * packet) as f64 <= now {
                held.extend((sent * packet..(sent + 1) * packet).map(|n| ((step * n as f64).sin() * 8192.0) as i16));
                sent += 1;
                if !sent.is_multiple_of(late) {
                    sink.audio(&bytes(&held), held.len(), mono(rate));
                    held.clear();
                }
            }
            waits.push(cons.queued() as f64 * 1000.0 / f64::from(rate));
            cons.pop(&mut out);
            heard.extend_from_slice(&out);
        }
        let waits = &waits[waits.len() / 3..];
        let mean = waits.iter().sum::<f64>() / waits.len() as f64;
        (heard, cons.stats(), [mean, waits.iter().copied().fold(f64::MAX, f64::min)])
    }

    #[test]
    fn another_clock_is_followed_without_a_click() {
        // The three codecs' rates, and what their encoders take at once
        for (rate, pop) in [(8000, 30), (16_000, 120), (32_000, 240)] {
            // More than the tone bends, from sample to sample
            let most = 8192.0 * (std::f64::consts::TAU * 500.0 / f64::from(rate)).powi(2) * 1.1 + 4.0;
            for ppm in [0.0, 300.0, -300.0, 2000.0, -2000.0] {
                // As it should be, and a loaded PC
                for late in [usize::MAX, 25] {
                    let (heard, s, [mean, least]) = call(rate, ppm, pop, late);
                    println!("{rate} Hz {ppm:+} ppm, late {}: waits {mean:.1} ms, at least {least:.1}", late == 25);
                    let what = format!("{rate} Hz, {ppm} ppm, {late}: {s:?}");
                    assert_eq!((s.underruns, s.overflow), (0, 0), "{what}");
                    let first = heard.iter().position(|s| s.abs() > 1000).unwrap() + rate as usize / 50;
                    let bend = |w: &[i16]| (f64::from(w[0]) - 2.0 * f64::from(w[1]) + f64::from(w[2])).abs();
                    let clicks = heard[first..].windows(3).filter(|w| bend(w) > most).count();
                    assert_eq!(clicks, 0, "{what}");
                }
            }
        }
    }

    /// The prefill of a call, and the one of the shorter call buffer: capture
    /// packets of 10 ms, each up to `late` ms late, and the headphones' 7.5 ms,
    /// taken up to 5 ms late. The shorter one may be too short until the
    /// queue has found its level. In a minute, clocks 300 ppm apart are 18 ms
    /// apart, more than is to spare.
    #[test]
    fn packets_that_come_late_leave_no_gap() {
        const RATE: usize = 16_000;
        for prefill_ms in [25, PREFILL_MS] {
            for ppm in [0.0, 300.0, -300.0, 2000.0, -2000.0] {
                for late in [0.0, 15.0] {
                    let (mut sink, mut cons) = UplinkSink::with_prefill(RATE as u32, 200, prefill_ms);
                    let mut seed = 0x0123_4567u32;
                    let mut random = || {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        f64::from(seed) / 4_294_967_296.0
                    };
                    let packet = bytes(&[1000; RATE / 100]);
                    let (mut sent, mut next, mut at_first) = (0, 0.0f64, 0);
                    let mut out = [0i16; 120];
                    for pop in 0..60 * 1000 * 2 / 15 {
                        let now = f64::from(pop) * 7.5 * (1.0 - ppm * 1e-6) + random() * 5.0;
                        while next <= now {
                            sink.audio(&packet, RATE / 100, mono(RATE as u32));
                            sent += 1;
                            next = next.max(f64::from(sent) * 10.0 + random() * late);
                        }
                        cons.pop(&mut out);
                        if now < 2000.0 {
                            at_first = cons.stats().underruns;
                        }
                    }
                    let s = cons.stats();
                    let what = format!("{prefill_ms} ms, {ppm:+} ppm, {late} ms late: {at_first} at first");
                    assert_eq!((s.underruns, s.overflow), (at_first, 0), "{what}");
                    let most = if prefill_ms < PREFILL_MS && late > 10.0 { 2 } else { 0 };
                    assert!(at_first <= most, "{what}");
                }
            }
        }
    }
}
