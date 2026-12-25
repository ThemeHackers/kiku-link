//! What the two outputs of a pair play, to the bit: the capture through the
//! fan-out and the outputs' encode threads, against the channels, the mean
//! and the delay worked out here. Swapped, both mono and shifted, and
//! switched while the sound plays: a block is played as set when it came.

use std::sync::atomic::AtomicI32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codec::{CodecKind, Encoded, Encoder, EncoderError, Pcm, PcmFormat};
use media_queue::LinkStats;
use multi_output::{FanOut, Output, Pair};
use pipeline::channels::MapHandle;
use pipeline::{BufferPreset, CaptureInput, InputFormat, Pipeline, PipelineConfig, SampleType};

const RATE: u32 = 48_000;
/// Frames of a block, as captured, and those an encoder takes at a time
const BLOCK: usize = 480;
const PER_ENCODE: usize = 96;
const FORMAT: InputFormat = InputFormat { sample_rate: RATE, channels: 2, sample: SampleType::F32 };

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
        PER_ENCODE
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

/// One output: its encode thread, and what that gave its encoder
struct Played {
    thread: Pipeline,
    stats: Arc<LinkStats>,
    map: MapHandle,
    kept: Arc<Mutex<Vec<i32>>>,
}

impl Played {
    fn start(delay_ms: u16) -> (Played, CaptureInput) {
        let stats = Arc::new(LinkStats::default());
        stats.set_sink_delay(Some(delay_ms * 10));
        let (sink, _packets, _streaming) = media_queue::media::detached_queue(stats.clone());
        let (kept, map) = (Arc::new(Mutex::new(Vec::new())), MapHandle::default());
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
            map: Some(map.clone()),
            mix: None,
            channel_mask: 0,
            balance: None,
            gain: None,
            volume_ramp: None,
        };
        let (thread, input) = Pipeline::start(config, sink, stats.clone());
        (Played { thread, stats, map, kept }, input)
    }

    /// Waits until the encoder has `samples`
    fn wait_for(&self, samples: usize) {
        let until = Instant::now() + Duration::from_secs(10);
        while self.kept.lock().unwrap().len() < samples && Instant::now() < until {
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    fn samples(self) -> Vec<i32> {
        assert!(self.thread.stop().is_some());
        let kept = self.kept.lock().unwrap();
        kept.clone()
    }
}

/// Noise within ±0.5, the same on every run
fn sound(blocks: usize) -> Vec<f32> {
    let mut x = 1u32;
    (0..blocks * BLOCK * 2)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((x >> 16) as i32 - 32_768) as f32 / 65_536.0
        })
        .collect()
}

/// A block of the sound as an output of the pair plays it: the left
/// channel, the right one or their mean on both its sides
fn plays(block: &[f32], left: bool, mono: bool) -> Vec<i32> {
    // Matches pipeline::convert's round-to-nearest-even F32 -> I32 conversion
    let int = |x: f32| (f64::from(x.clamp(-1.0, 1.0)) * 2_147_483_647.0).round_ties_even() as i32;
    let one = |f: &[f32; 2]| match (mono, left) {
        (true, _) => ((f64::from(int(f[0])) + f64::from(int(f[1]))) / 2.0).round() as i32,
        (false, true) => int(f[0]),
        (false, false) => int(f[1]),
    };
    block.as_chunks::<2>().0.iter().flat_map(|f| [one(f); 2]).collect()
}

/// The capture through a pair whose outputs report `delays` (ms), two
/// blocks with each of `pairs` (their shift is the first one's)
fn check(what: &str, delays: [u16; 2], pairs: &[Pair]) {
    let (own, mut own_input) = Played::start(delays[0]);
    let (added, added_input) = Played::start(delays[1]);
    let offset_us = pairs[0].offset_us();
    let mut fan = FanOut::new(own.stats.clone());
    fan.add(Output::new(0, added_input, RATE, RATE, 2, added.stats.clone(), Arc::new(AtomicI32::new(offset_us))));

    // How much later than the capture each one gets it, in frames
    let late = i64::from(delays[0]) * 1000 - i64::from(delays[1]) * 1000 + i64::from(offset_us);
    let frames = |us: i64| (us.max(0) * i64::from(RATE) / 1_000_000) as usize;
    let mut want = [frames(-late), frames(late)].map(|n| vec![0i32; n * 2]);

    let sound = sound(pairs.len() * 2);
    for (blocks, pair) in sound.as_chunks::<{ 2 * 2 * BLOCK }>().0.iter().zip(pairs) {
        let [own_map, added_map] = pair.outputs();
        own.map.set(own_map);
        added.map.set(added_map);
        for block in blocks.as_chunks::<{ 2 * BLOCK }>().0 {
            let bytes: Vec<u8> = block.iter().flat_map(|x| x.to_le_bytes()).collect();
            if !fan.primary(&mut own_input, &bytes, 0, FORMAT) {
                own_input.push(&bytes);
            }
            fan.feed(&bytes, 0, FORMAT);
            want[0].extend(plays(block, !pair.swap, pair.mono));
            want[1].extend(plays(block, pair.swap, pair.mono));
            // Only what is due so far has come out of the delay
            let due = |w: &Vec<i32>, late: i64| (w.len() - frames(late) * 2) / (2 * PER_ENCODE) * 2 * PER_ENCODE;
            own.wait_for(due(&want[0], -late));
            added.wait_for(due(&want[1], late));
        }
    }
    for (name, got, want) in [("own", own.samples(), &want[0]), ("added", added.samples(), &want[1])] {
        assert!(got.len() > want.len() / 2, "{what}, {name}: {} samples", got.len());
        let differs = got.iter().zip(want).position(|(g, w)| g != w);
        assert_eq!(differs, None, "{what}, {name}: the first sample that differs");
    }
}

#[test]
fn a_pair_plays_its_channels_and_its_shift_to_the_bit() {
    let one = Pair::default();
    let settings =
        [one, Pair { swap: true, ..one }, Pair { mono: true, ..one }, Pair { swap: true, mono: true, ..one }];
    for pair in settings {
        for shift_us in [0, 2_500, -7_020] {
            let pair = Pair { shift_us, ..pair };
            check(&format!("{pair:?}"), [0, 0], &[pair; 6]);
            check(&format!("{pair:?}, delays reported"), [30, 18], &[pair; 6]);
        }
    }
}

#[test]
fn a_pair_switched_while_it_plays_follows_with_the_block() {
    let one = Pair::default();
    let (swap, mono) = (Pair { swap: true, ..one }, Pair { mono: true, ..one });
    check("switched", [0, 0], &[one, swap, one, mono, swap, mono, one]);
}
