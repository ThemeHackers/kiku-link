//! Classic surround's measurement clicks through the fan-out: an output held
//! back plays its clicks later by as much as its audio. A calibration reads
//! the clicks, so one run again would otherwise add the shift in force a
//! second time.

use std::sync::atomic::AtomicI32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codec::{CodecKind, Encoded, Encoder, EncoderError, Pcm, PcmFormat};
use media_queue::LinkStats;
use multi_output::{FanOut, Output, Pair};
use pipeline::clicks::{self, Schedule};
use pipeline::{BufferPreset, CaptureInput, InputFormat, Pipeline, PipelineConfig, SampleType};

const RATE: u32 = 48_000;
const FORMAT: InputFormat = InputFormat { sample_rate: RATE, channels: 2, sample: SampleType::F32 };
const PERIOD_US: u64 = 100_000;
/// Above everything but the clicks (a tenth of full scale)
const LOUD: i32 = i32::MAX / 10;

/// Keeps every sample it is given
struct Recorder(Arc<Mutex<Vec<i32>>>);

impl Encoder for Recorder {
    fn kind(&self) -> CodecKind {
        CodecKind::Sbc
    }
    fn pcm_format(&self) -> PcmFormat {
        PcmFormat::I32
    }
    fn pcm_frames_per_encode(&self) -> usize {
        96
    }
    fn max_output_bytes(&self) -> usize {
        16
    }
    fn packet_rules(&self) -> Box<dyn codec::PacketRules> {
        Box::new(codec::sbc::SbcPacketRules)
    }
    fn encode(&mut self, pcm: Pcm<'_>, out: &mut [u8]) -> Result<Encoded, EncoderError> {
        let Pcm::I32(s) = pcm else { panic!("32-bit asked for") };
        self.0.lock().unwrap().extend(s);
        out[0] = 0;
        Ok(Encoded { bytes: 1, frames: 1 })
    }
    fn bitrate_kbps(&self) -> u32 {
        0
    }
}

struct Played {
    thread: Pipeline,
    stats: Arc<LinkStats>,
    kept: Arc<Mutex<Vec<i32>>>,
}

impl Played {
    fn start(delay_ms: u16) -> (Played, CaptureInput) {
        let stats = Arc::new(LinkStats::default());
        stats.set_sink_delay(Some(delay_ms * 10));
        let (sink, _packets, _streaming) = media_queue::media::detached_queue(stats.clone());
        let kept = Arc::new(Mutex::new(Vec::new()));
        let config = PipelineConfig {
            encoder: Box::new(Recorder(kept.clone())),
            input: FORMAT,
            channels: 2,
            mtu: 600,
            abr: false,
            buffer: BufferPreset::Stable,
            hold: false,
            mute: None,
            media_eq: None,
            crossfeed: None,
            swap: None,
            map: None,
            mix: None,
            channel_mask: 0,
        };
        let (thread, input) = Pipeline::start(config, sink, stats.clone());
        (Played { thread, stats, kept }, input)
    }

    /// The frames its clicks start at, on the left channel
    fn clicks(self) -> Vec<usize> {
        // The rest of the ring
        std::thread::sleep(Duration::from_millis(50));
        assert!(self.thread.stop().is_some());
        let kept = self.kept.lock().unwrap();
        let mut starts = Vec::new();
        let mut last = None;
        for (i, f) in kept.as_chunks::<2>().0.iter().enumerate() {
            if f[0].abs() > LOUD {
                if last.is_none_or(|l| i - l > RATE as usize / 50) {
                    starts.push(i);
                }
                last = Some(i);
            }
        }
        starts
    }
}

/// How much later (us) the stream's own output plays the clicks than the
/// one added, with the `delays` (ms) they report and the pair's shift
fn own_later_us(delays: [u16; 2], shift_us: i32) -> i64 {
    let (own, mut own_input) = Played::start(delays[0]);
    let (added, added_input) = Played::start(delays[1]);
    let offset_us = Pair { shift_us, ..Pair::default() }.offset_us();
    let mut fan = FanOut::new(own.stats.clone());
    fan.add(Output::new(0, added_input, RATE, RATE, 2, added.stats.clone(), Arc::new(AtomicI32::new(offset_us))));

    // Silence as fast as the clock runs, so that the capture times have no gaps
    let (start, mut frames) = (Instant::now(), 0usize);
    while start.elapsed() < Duration::from_millis(1_000) {
        std::thread::sleep(Duration::from_millis(5));
        let due = (start.elapsed().as_micros() as u64 * u64::from(RATE) / 1_000_000) as usize - frames;
        let data = vec![0u8; due * FORMAT.frame_bytes()];
        if !fan.primary(&mut own_input, &data, 0, FORMAT) {
            own_input.push(&data);
        }
        fan.feed(&data, 0, FORMAT);
        frames += due;
    }
    let (own, added) = (own.clicks(), added.clicks());
    // Each click against the nearest one: they are far further apart than
    // the outputs. The median: the test's thread may be held up between the two
    let mut later: Vec<i64> = own
        .iter()
        .filter_map(|&o| added.iter().map(|&a| o as i64 - a as i64).min_by_key(|d| d.abs()))
        .map(|d| d * 1_000_000 / i64::from(RATE))
        .collect();
    assert!(later.len() >= 5, "{} clicks", later.len());
    later.sort_unstable();
    later[later.len() / 2]
}

#[test]
fn clicks_are_held_back_as_the_audio_is() {
    clicks::set(Some(Schedule {
        epoch_us: clicks::now_us() + 50_000,
        period_us: PERIOD_US,
        left_us: Some(0),
        right_us: None,
    }));
    for (delays, shift_us, want) in [
        ([0, 0], 0, 0),
        // The stream's own held back, then the one added
        ([0, 0], 6_000, 6_000),
        ([0, 0], -7_000, -7_000),
        // By the delays they report
        ([18, 30], 0, 12_000),
        ([30, 18], 5_000, -7_000),
    ] {
        let later = own_later_us(delays, shift_us);
        assert!((later - want).abs() <= 1_000, "{delays:?}, shift {shift_us}: {later} us, not {want}");
    }
    clicks::set(None);
}
