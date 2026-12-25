//! A module that needs time makes its output play later. The fan-out counts
//! that delay in, so that the outputs stay in step: here with a module of an
//! output's slot that holds the audio back, in front of the encoder.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chain_api::{ChannelLayout, OutputModule, Stage, StageInfo};
use codec::{CodecKind, Encoded, Encoder, EncoderError, Pcm, PcmFormat};
use media_queue::LinkStats;
use multi_output::{FanOut, Output};
use pipeline::{BufferPreset, CaptureInput, InputFormat, Pipeline, PipelineConfig, SampleType};

const RATE: u32 = 48_000;
const FORMAT: InputFormat = InputFormat { sample_rate: RATE, channels: 2, sample: SampleType::F32 };
/// The frames the module needs, and an encoder takes at a time
const NEEDS: usize = 240;
const PER_ENCODE: usize = 96;

/// Holds the audio back by [`NEEDS`] frames, as a filter that looks ahead
struct LooksAhead {
    held: Vec<f32>,
    at: usize,
}

impl LooksAhead {
    fn new() -> LooksAhead {
        LooksAhead { held: vec![0.0; NEEDS * 2], at: 0 }
    }
}

impl Stage for LooksAhead {
    type Params = ();

    fn info(&self) -> StageInfo {
        StageInfo::in_place(ChannelLayout::STEREO).with_delay_us((NEEDS as u64 * 1_000_000 / u64::from(RATE)) as u32)
    }

    fn set(&mut self, (): &()) {}

    fn reset(&mut self) {
        self.held.fill(0.0);
    }
}

impl OutputModule for LooksAhead {
    fn process(&mut self, audio: &mut [f32]) {
        for x in audio {
            std::mem::swap(x, &mut self.held[self.at]);
            self.at = (self.at + 1) % self.held.len();
        }
    }
}

/// Keeps what its encoder would send, after the module of the output's slot
struct Recorder {
    module: Option<LooksAhead>,
    kept: Arc<Mutex<Vec<f32>>>,
}

impl Encoder for Recorder {
    fn kind(&self) -> CodecKind {
        CodecKind::Sbc
    }
    fn pcm_format(&self) -> PcmFormat {
        PcmFormat::I16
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
        let Pcm::I16(s) = pcm else { panic!("16-bit asked for") };
        let mut audio: Vec<f32> = s.iter().map(|&v| f32::from(v)).collect();
        if let Some(m) = self.module.as_mut() {
            m.process(&mut audio);
        }
        self.kept.lock().unwrap().extend(audio);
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
    kept: Arc<Mutex<Vec<f32>>>,
}

/// An output that reports no delay, with or without the module
fn start(module: Option<LooksAhead>) -> (Played, CaptureInput) {
    let stats = Arc::new(LinkStats::default());
    let (sink, _packets, _streaming) = media_queue::media::detached_queue(stats.clone());
    let kept = Arc::new(Mutex::new(Vec::new()));
    let delay_us = module.as_ref().map_or(0, |m| m.info().delay_us);
    let config = PipelineConfig {
        encoder: Box::new(Recorder { module, kept: kept.clone() }),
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
        balance: None,
        gain: None,
        volume_ramp: None,
    };
    let (thread, input) = Pipeline::start(config, sink, stats.clone());
    // As the encode thread does for the modules it runs itself
    stats.stages_delay_us.store(delay_us, Ordering::Relaxed);
    (Played { thread, stats, kept }, input)
}

/// The frame at which the click comes out of the stream's own output and of
/// the one added, whichever has the module
fn clicks(module_on_own: bool) -> [usize; 2] {
    let module = |on: bool| on.then(LooksAhead::new);
    let (own, mut own_input) = start(module(module_on_own));
    let (added, added_input) = start(module(!module_on_own));
    let mut fan = FanOut::new(own.stats.clone());
    fan.add(Output::new(0, added_input, RATE, RATE, 2, added.stats.clone(), Arc::new(AtomicI32::new(0))));
    assert_eq!(fan.added_ms(0), if module_on_own { 5 } else { 0 });

    let mut block = vec![0.0f32; 480 * 2];
    for b in 0..10 {
        // One click, in the third block
        block[200] = if b == 2 { 0.5 } else { 0.0 };
        let bytes: Vec<u8> = block.iter().flat_map(|x| x.to_le_bytes()).collect();
        if !fan.primary(&mut own_input, &bytes, 0, FORMAT) {
            own_input.push(&bytes);
        }
        fan.feed(&bytes, 0, FORMAT);
    }
    [own, added].map(|o| {
        let until = Instant::now() + Duration::from_secs(10);
        while o.kept.lock().unwrap().len() < 5 * 480 * 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(o.thread.stop().is_some());
        let kept = o.kept.lock().unwrap();
        kept.iter().position(|&x| x != 0.0).expect("the click") / 2
    })
}

#[test]
fn an_output_whose_module_needs_time_stays_in_step() {
    // Both 240 frames after the capture's: the one with the module by the
    // module, the other held back for it
    assert_eq!(clicks(false), [2 * 480 + 100 + NEEDS; 2]);
    assert_eq!(clicks(true), [2 * 480 + 100 + NEEDS; 2]);
}
