//! From an audio callback to the [`Sink`], for a system that calls the
//! capture with each packet instead of letting it wait for one.
//!
//! [`Packets`] does for such a backend what the capture loop does on
//! Windows: it converts the rate, tells silence from audio, finds gaps,
//! fills silence and counts in [`Shared`]. It holds no device and reads no
//! clock, so it is tested on every system.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use resample::Resampler;

use crate::silence::{SilenceFill, silence_threshold};
use crate::{CaptureOptions, Format, SampleFormat, Shared, Sink};

/// A gap this soon after the start is the device getting going, not a loss
const DISCONTINUITY_GRACE: Duration = Duration::from_millis(500);
/// The longest packet Core Audio hands over at the usual rates. A longer one
/// works too, but the buffers grow for it once.
const USUAL_MAX_FRAMES: usize = 4096;

/// What a stream of packets looks like
#[derive(Clone, Copy, Debug)]
pub(crate) struct StreamShape {
    /// The rate the packets come at
    pub device_rate: u32,
    /// What the sink gets: 32-bit float with the packets' channels
    pub format: Format,
    /// Frames of a packet, as the device tells them before the first one
    pub packet_frames: usize,
}

impl StreamShape {
    /// The audio one packet holds
    pub fn period(&self) -> Duration {
        frames_time(self.packet_frames, self.device_rate)
    }
}

/// The device's time at the start of the last packet, and its length
#[derive(Clone, Copy, Debug)]
struct Previous {
    at: Duration,
    length: Duration,
}

pub(crate) struct Packets {
    shape: StreamShape,
    sink: Box<dyn Sink>,
    shared: Arc<Shared>,
    resampler: Option<Resampler>,
    fill: Option<SilenceFill>,
    /// A longer pause between packets is a quiet device, not a gap
    quiet_after: Duration,
    previous: Option<Previous>,
    /// When the last packet came (None at the start and after a fill)
    last_packet: Option<Duration>,
    converted: Vec<f32>,
    bytes: Vec<u8>,
}

impl Packets {
    /// The stream starts at time zero of the `now` the functions below take
    pub fn new(shape: StreamShape, options: &CaptureOptions, sink: Box<dyn Sink>, shared: Arc<Shared>) -> Packets {
        debug_assert_eq!(shape.format.sample_format, SampleFormat::F32);
        let period = shape.period();
        let (rate, channels) = (shape.format.sample_rate, usize::from(shape.format.channels));
        let max_frames = shape.packet_frames.max(USUAL_MAX_FRAMES);
        let resampler =
            (rate != shape.device_rate).then(|| Resampler::new(shape.device_rate, rate, channels, max_frames));
        // One frame more: the position within the input rounds either way
        let out_frames = (max_frames as u64 * u64::from(rate)).div_ceil(u64::from(shape.device_rate)) as usize + 1;
        let behind = if options.silence_behind { period / 2 } else { Duration::ZERO };
        Packets {
            shape,
            sink,
            shared,
            fill: options.fill_silence.then(|| SilenceFill::new(rate, period, Duration::ZERO).stay_behind(behind)),
            quiet_after: silence_threshold(period),
            previous: None,
            last_packet: None,
            converted: Vec::with_capacity(if resampler.is_some() { out_frames * channels } else { 0 }),
            bytes: Vec::with_capacity(out_frames * shape.format.bytes_per_frame()),
            resampler,
        }
    }

    /// A packet of interleaved samples. `at`: the device's time of its first
    /// frame. `now`: when it came. `overload`: the system reported lost audio
    /// since the packet before. Runs in the audio callback: no log, no wait.
    pub fn packet(&mut self, samples: &[f32], at: Duration, now: Duration, overload: bool) {
        let format = self.shape.format;
        let frames = samples.len() / usize::from(format.channels);
        if frames == 0 {
            return;
        }
        if let Some(last) = self.last_packet.replace(now) {
            let gap = now.saturating_sub(last).as_micros() as u64;
            self.shared.packet_gap_us.fetch_max(gap, Ordering::Relaxed);
        }
        let lost = self.lost_before(at, frames_time(frames, self.shape.device_rate));
        if (overload || lost.is_some()) && now >= DISCONTINUITY_GRACE {
            self.shared.discontinuities.fetch_add(1, Ordering::Relaxed);
            self.shared.lost_frames.fetch_add(lost.unwrap_or(0), Ordering::Relaxed);
            self.sink.discontinuity(lost);
        }
        if let Some(fill) = &mut self.fill {
            fill.on_audio(now);
        }
        let samples = match &mut self.resampler {
            Some(r) => {
                self.converted.clear();
                r.process(samples, &mut self.converted);
                &self.converted[..]
            }
            None => samples,
        };
        let frames = samples.len() / usize::from(format.channels);
        if frames == 0 {
            return;
        }
        // Nothing marks a packet as silent here, so digital silence is taken
        // for what it sounds like. Without the fill it goes out as audio, as
        // on Windows.
        if self.fill.is_some() && samples.iter().all(|&s| s == 0.0) {
            self.sink.silence(frames, format);
            self.shared.silence_frames.fetch_add(frames as u64, Ordering::Relaxed);
            return;
        }
        self.bytes.clear();
        self.bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        self.sink.audio(&self.bytes, frames, format);
        self.shared.frames.fetch_add(frames as u64, Ordering::Relaxed);
    }

    /// Fills the silence that is due at `now`, if no packet has come for a
    /// while. For the capture's own thread, a few times per 50 ms.
    pub fn fill(&mut self, now: Duration) {
        let Some(fill) = &mut self.fill else { return };
        let frames = fill.poll(now);
        if frames == 0 {
            return;
        }
        self.sink.silence(frames, self.shape.format);
        self.shared.silence_frames.fetch_add(frames as u64, Ordering::Relaxed);
        self.shared.filled_frames.fetch_add(frames as u64, Ordering::Relaxed);
        // The next packet follows on nothing
        self.previous = None;
        self.last_packet = None;
        if let Some(r) = &mut self.resampler {
            r.reset();
        }
    }

    /// The frames (at the delivered rate) missing between the packet before
    /// and this one of `length` at `at`, by the device's clock. None: nothing
    /// is missing, or the device was quiet in between.
    fn lost_before(&mut self, at: Duration, length: Duration) -> Option<u64> {
        let previous = self.previous.replace(Previous { at, length })?;
        let missing = at.checked_sub(previous.at + previous.length)?;
        // Whole packets get lost; less than half of one is clock noise
        if missing < previous.length / 2 || missing >= self.quiet_after {
            return None;
        }
        Some((missing.as_secs_f64() * f64::from(self.shape.format.sample_rate)).round() as u64)
    }
}

fn frames_time(frames: usize, rate: u32) -> Duration {
    Duration::from_nanos(frames as u64 * 1_000_000_000 / u64::from(rate.max(1)))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, PartialEq)]
    enum Event {
        Audio(Vec<f32>),
        Silence(usize),
        Gap(Option<u64>),
    }

    struct Recorder(Arc<Mutex<Vec<Event>>>, Format);

    impl Sink for Recorder {
        fn audio(&mut self, data: &[u8], frames: usize, format: Format) {
            assert_eq!(format, self.1);
            assert_eq!(data.len(), frames * format.bytes_per_frame());
            let samples = data.as_chunks::<4>().0.iter().map(|&c| f32::from_le_bytes(c)).collect();
            self.0.lock().unwrap().push(Event::Audio(samples));
        }
        fn silence(&mut self, frames: usize, format: Format) {
            assert_eq!(format, self.1);
            self.0.lock().unwrap().push(Event::Silence(frames));
        }
        fn discontinuity(&mut self, lost_frames: Option<u64>) {
            self.0.lock().unwrap().push(Event::Gap(lost_frames));
        }
    }

    const MS: Duration = Duration::from_millis(1);
    /// Past the start grace
    const LATER: Duration = Duration::from_secs(1);

    struct Rig {
        packets: Packets,
        events: Arc<Mutex<Vec<Event>>>,
        shared: Arc<Shared>,
    }

    impl Rig {
        /// Stereo, 10 ms packets
        fn new(device_rate: u32, rate: u32, fill_silence: bool) -> Rig {
            let format = Format { sample_rate: rate, channels: 2, sample_format: SampleFormat::F32 };
            let shape = StreamShape { device_rate, format, packet_frames: device_rate as usize / 100 };
            let options = CaptureOptions { fill_silence, ..CaptureOptions::default() };
            let events = Arc::new(Mutex::new(Vec::new()));
            let shared = Arc::new(Shared::default());
            let packets = Packets::new(shape, &options, Box::new(Recorder(events.clone(), format)), shared.clone());
            Rig { packets, events, shared }
        }

        /// A packet that comes as it starts by the device's clock
        fn packet(&mut self, samples: &[f32], at: Duration) {
            self.packets.packet(samples, at, at, false);
        }

        fn take(&self) -> Vec<Event> {
            std::mem::take(&mut self.events.lock().unwrap())
        }
    }

    fn load(counter: &std::sync::atomic::AtomicU64) -> u64 {
        counter.load(Ordering::Relaxed)
    }

    #[test]
    fn samples_go_through_unchanged_at_the_devices_rate() {
        let mut rig = Rig::new(48_000, 48_000, true);
        let samples: Vec<f32> = (0..960).map(|i| i as f32 / 960.0 - 0.5).collect();
        rig.packet(&samples, LATER);
        assert_eq!(rig.take(), [Event::Audio(samples)]);
        assert_eq!(load(&rig.shared.frames), 480);
        assert_eq!(load(&rig.shared.silence_frames), 0);
    }

    #[test]
    fn another_rate_is_converted() {
        let mut rig = Rig::new(48_000, 44_100, true);
        for i in 0..100 {
            rig.packet(&[0.25; 960], LATER + 10 * MS * i);
        }
        // One second, short by the filter's reach
        let frames = load(&rig.shared.frames);
        assert!((44_000..=44_100).contains(&frames), "{frames}");
        assert_eq!(load(&rig.shared.discontinuities), 0);
        let events = rig.take();
        let Some(Event::Audio(last)) = events.last() else { panic!("audio last") };
        assert!(last.iter().all(|v| (v - 0.25).abs() < 1e-4));
    }

    #[test]
    fn digital_silence_is_silence_only_with_the_fill() {
        let mut rig = Rig::new(48_000, 48_000, true);
        rig.packet(&[0.0; 960], LATER);
        rig.packet(&[-0.0; 960], LATER + 10 * MS);
        assert_eq!(rig.take(), [Event::Silence(480), Event::Silence(480)]);
        // The device delivered it, the fill did not
        assert_eq!((load(&rig.shared.silence_frames), load(&rig.shared.filled_frames)), (960, 0));
        // One sample that is not zero makes it audio
        let mut faint = [0.0; 960];
        faint[959] = 1e-7;
        rig.packet(&faint, LATER + 20 * MS);
        assert_eq!(rig.take(), [Event::Audio(faint.to_vec())]);

        let mut rig = Rig::new(48_000, 48_000, false);
        rig.packet(&[0.0; 960], LATER);
        assert_eq!(rig.take(), [Event::Audio(vec![0.0; 960])]);
    }

    #[test]
    fn a_quiet_device_is_filled_in_real_time() {
        let mut rig = Rig::new(48_000, 44_100, true);
        for i in 1..=100 {
            rig.packets.fill(10 * MS * i);
        }
        assert_eq!(load(&rig.shared.silence_frames), 44_100);
        assert_eq!(load(&rig.shared.filled_frames), 44_100);
        // The packet after it is neither a gap nor a long wait
        rig.take();
        rig.packet(&[0.5; 960], LATER + 10 * MS);
        assert!(matches!(rig.take()[..], [Event::Audio(_)]));
        assert_eq!(load(&rig.shared.packet_gap_us), 0);
        // No fill while packets come
        rig.packets.fill(LATER + 20 * MS);
        assert!(rig.take().is_empty());

        let mut rig = Rig::new(48_000, 48_000, false);
        rig.packets.fill(LATER);
        assert!(rig.take().is_empty());
    }

    #[test]
    fn a_missing_packet_is_a_gap() {
        let mut rig = Rig::new(96_000, 48_000, true);
        rig.packet(&[0.5; 1920], LATER);
        // The next one at 10 ms is missing
        rig.packet(&[0.5; 1920], LATER + 20 * MS);
        let events = rig.take();
        assert!(matches!(events[..], [Event::Audio(_), Event::Gap(Some(480)), Event::Audio(_)]), "{events:?}");
        assert_eq!((load(&rig.shared.discontinuities), load(&rig.shared.lost_frames)), (1, 480));
        assert_eq!(load(&rig.shared.packet_gap_us), 20_000);
    }

    #[test]
    fn clock_noise_a_quiet_stretch_and_the_start_are_no_gaps() {
        let mut rig = Rig::new(48_000, 48_000, false);
        rig.packet(&[0.5; 960], Duration::ZERO);
        rig.packet(&[0.5; 960], 30 * MS);
        // 2 ms late, then early
        rig.packet(&[0.5; 960], LATER);
        rig.packet(&[0.5; 960], LATER + 12 * MS);
        rig.packet(&[0.5; 960], LATER + 20 * MS);
        // Nothing played for two seconds
        rig.packet(&[0.5; 960], 3 * LATER);
        assert_eq!(load(&rig.shared.discontinuities), 0);
        assert_eq!(load(&rig.shared.frames), 6 * 480);
    }

    #[test]
    fn a_reported_overload_counts_without_a_length() {
        let mut rig = Rig::new(48_000, 48_000, true);
        rig.packets.packet(&[0.5; 960], 100 * MS, 100 * MS, true);
        assert!(matches!(rig.take()[..], [Event::Audio(_)]), "within the grace");
        rig.packets.packet(&[0.5; 960], LATER, LATER, true);
        assert!(matches!(rig.take()[..], [Event::Gap(None), Event::Audio(_)]));
        assert_eq!((load(&rig.shared.discontinuities), load(&rig.shared.lost_frames)), (1, 0));
    }

    #[test]
    fn packets_of_the_usual_sizes_do_not_allocate() {
        for rate in [44_100, 48_000, 96_000] {
            let mut rig = Rig::new(48_000, rate, true);
            let before = (rig.packets.converted.capacity(), rig.packets.bytes.capacity());
            for (i, frames) in [480, USUAL_MAX_FRAMES, 15, USUAL_MAX_FRAMES].into_iter().enumerate() {
                rig.packet(&vec![0.5; frames * 2], LATER * i as u32);
            }
            assert_eq!((rig.packets.converted.capacity(), rig.packets.bytes.capacity()), before, "{rate} Hz");
        }
    }
}
