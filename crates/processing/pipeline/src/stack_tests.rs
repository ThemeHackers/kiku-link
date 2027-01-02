//! The start of each kind of audio path on a thread with
//! [`START_BUDGET`](crate::path_thread::START_BUDGET) of stack. One that needs
//! more overflows it, which ends the test program: nextest reports that as
//! this test's failure.
//!
//! CI runs the tests unoptimised, where frames are at their largest: a start
//! that fits here fits in a release build. A failure here does not say that a
//! release build overflows, only that a path's state is on the stack again.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codec::{CodecKind, EncoderConfig, PcmFormat, PeerParams, Quality};
use dsp::EqBand;
use dsp::eq::{EqHandle, EqSettings};
use le_stream::plan::ChannelSource::{self, *};
use le_stream::sdu_queue::SduQueue;
use media_queue::LinkStats;

use crate::asha::{AshaChannel, AshaEncoder, AshaOut, AshaPipeline, AshaPipelineConfig};
use crate::chain_tests::plan;
use crate::channels::{ChannelsHandle, MapHandle};
use crate::crossfeed::{CrossfeedHandle, CrossfeedSettings};
use crate::gain::GainHandle;
use crate::le::{LeEncoder, LePipeline, LePipelineConfig, silence_set};
use crate::le_rx::{MicConfig, MicDecoder, MicStats};
use crate::mix::{MixHandle, MixSettings};
use crate::path_thread::START_BUDGET;
use crate::{BufferPreset, Control, InputFormat, Pipeline, PipelineConfig, SampleType, encode_thread};

/// Runs `f` with the budget and no more
fn within_budget(f: impl FnOnce() + Send) {
    std::thread::scope(|s| {
        std::thread::Builder::new().stack_size(START_BUDGET).spawn_scoped(s, f).unwrap().join().unwrap();
    });
}

/// Every stage at work: an equalizer on each output, delays, the width and
/// the subwoofer's limiter
fn full_mixer() -> MixHandle {
    let on = EqSettings::new(true, &[EqBand::peaking(300.0, 4.0, 0.8)]);
    let h = MixHandle::named("test");
    h.set(MixSettings {
        eq: [on; 4],
        delay_ms: [3.0; 6],
        width: [0.5, 1.5],
        sub_limit_db: Some(-10.0),
        ..MixSettings::default()
    });
    h
}

fn equalizer() -> EqHandle {
    let h = EqHandle::default();
    h.set(EqSettings::new(true, &[EqBand::peaking(300.0, 4.0, 0.8)]));
    h
}

fn crossfeed() -> CrossfeedHandle {
    let h = CrossfeedHandle::default();
    h.set(Some(CrossfeedSettings::DEFAULT));
    h
}

/// An LE Audio stream of `sources`: started as a session does, then its
/// encoder's rounds (the encode thread's work)
fn le(sources: &'static [ChannelSource], channels: u16, mask: u32, set: fn(&mut LePipelineConfig)) {
    let input = InputFormat { sample_rate: 44_100, channels, sample: SampleType::F32 };
    let config = move || {
        let mut c = LePipelineConfig {
            plan: plan(sources),
            input,
            channel_mask: mask,
            mix: None,
            stereo_post: None,
            buffer: BufferPreset::Standard,
            media_eq: Some(equalizer()),
            crossfeed: None,
            gain: None,
            channels: None,
            balance: None,
            volume_ramp: None,
        };
        set(&mut c);
        c
    };
    let audio = vec![0x3Eu8; 882 * usize::from(channels) * 4];
    let queue = || {
        let q = Arc::new(Mutex::new(SduQueue::new()));
        q.lock().unwrap().configure(2, silence_set(&plan(sources)));
        q
    };
    within_budget(|| {
        let q = queue();
        let (pipeline, mut capture) = LePipeline::start(config(), q.clone(), Arc::new(LinkStats::default())).unwrap();
        capture.push(&audio);
        let until = Instant::now() + Duration::from_secs(10);
        while q.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        pipeline.stop();
        assert!(!q.lock().unwrap().is_empty(), "no audio came through");
    });
    within_budget(|| {
        let (q, c) = (queue(), config());
        let mut encoder = LeEncoder::new(&c.plan, input).unwrap();
        encoder.set_channel_mask(mask);
        if let Some(h) = c.mix {
            encoder.set_mixer(h);
        }
        encoder.set_eq(equalizer());
        encoder.push(&audio, &q);
        assert!(encoder.sets_encoded() > 0);
    });
}

#[test]
fn a_stereo_broadcast_starts_within_the_budget() {
    le(&[Left, Right], 2, 0x3, |c| {
        c.stereo_post = Some(full_mixer());
        c.gain = Some(GainHandle::default());
    });
}

#[test]
fn a_surround_broadcast_starts_within_the_budget() {
    le(&[Left, Right, RearLeft, RearRight, Center, SubMono], 6, 0x3f, |c| {
        c.mix = Some(full_mixer());
        c.gain = Some(GainHandle::default());
    });
}

/// The half that the second adapter's process sends
#[test]
fn the_rear_of_two_adapters_starts_within_the_budget() {
    le(&[SubMono, RearLeft, RearRight], 2, 0x3, |c| {
        let mix = full_mixer();
        mix.set_half(true);
        c.mix = Some(mix);
        c.gain = Some(GainHandle::default());
    });
}

#[test]
fn a_stream_to_earbuds_starts_within_the_budget() {
    le(&[Left, Right], 6, 0x3f, |c| {
        c.mix = Some(full_mixer());
        c.crossfeed = Some(crossfeed());
        c.channels = Some(ChannelsHandle::default());
    });
}

/// An A2DP stream with every stage at work, with each codec of this build:
/// the start with the encoder's creation, then the encode thread's own work,
/// which builds the mixer and the equalizers
#[test]
fn a2dp_streams_start_within_the_budget() {
    let input = InputFormat { sample_rate: 48_000, channels: 6, sample: SampleType::F32 };
    let mut tried = Vec::new();
    for kind in CodecKind::ALL.into_iter().filter(|k| k.available()) {
        let config = move || {
            let mut encoder = None;
            for bits in [16, 24, 32] {
                let c = EncoderConfig {
                    sample_rate: 48_000,
                    channels: 2,
                    quality: Quality::High,
                    mtu: 1011,
                    bits_per_sample: bits,
                    abr: true,
                    peer: PeerParams::default(),
                };
                encoder = encoder.or_else(|| codec::create(kind, &c).ok());
            }
            Some(PipelineConfig {
                encoder: encoder?,
                input,
                channels: 2,
                mtu: 1011,
                abr: true,
                buffer: BufferPreset::Standard,
                hold: false,
                mute: None,
                media_eq: Some(equalizer()),
                crossfeed: Some(crossfeed()),
                swap: None,
                map: Some(MapHandle::default()),
                mix: Some(full_mixer()),
                channel_mask: 0x3f,
                balance: None,
                gain: None,
                volume_ramp: None,
            })
        };
        let made = Mutex::new(false);
        within_budget(|| {
            let Some(c) = config() else { return };
            assert!(matches!(c.encoder.pcm_format(), PcmFormat::I16 | PcmFormat::I32));
            let stats = Arc::new(LinkStats::default());
            let (sink, _packets, _) = media_queue::media::detached_queue(stats.clone());
            let (pipeline, _capture) = Pipeline::start(c, sink, stats);
            assert!(pipeline.stop().is_some());
            *made.lock().unwrap() = true;
        });
        if !made.into_inner().unwrap() {
            continue;
        }
        tried.push(kind);
        let stats = Arc::new(LinkStats::default());
        let control = Control::new();
        std::thread::scope(|s| {
            let ended = control.clone();
            let encoded = stats.clone();
            s.spawn(move || {
                let until = Instant::now() + Duration::from_secs(10);
                while encoded.encode.totals().calls == 0 && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(2));
                }
                ended.stop.store(true, std::sync::atomic::Ordering::Release);
            });
            within_budget(|| {
                let (sink, _packets, streaming) = media_queue::media::detached_queue(stats.clone());
                streaming.store(true, std::sync::atomic::Ordering::Release);
                let (mut feed, ring) = rtrb::RingBuffer::new(BufferPreset::Stable.ring_bytes(&input));
                while feed.push(0x3E).is_ok() {}
                encode_thread(config().unwrap(), ring, sink, &control, None, crate::path_thread::StartTimes::asked());
            });
        });
        assert!(stats.encode.totals().calls > 0, "{kind}: nothing encoded");
    }
    assert!(tried.contains(&CodecKind::Sbc), "{tried:?}");
}

struct Aid;

impl AshaOut for Aid {
    fn push(&self, _sdu: Vec<u8>) {}
}

#[test]
fn hearing_aids_start_within_the_budget() {
    let input = InputFormat { sample_rate: 48_000, channels: 2, sample: SampleType::F32 };
    let aids = || -> Vec<(AshaChannel, Box<dyn AshaOut>)> {
        vec![(AshaChannel::Left, Box::new(Aid)), (AshaChannel::Right, Box::new(Aid))]
    };
    within_budget(|| {
        let config = AshaPipelineConfig { input, delay_ms: 40, sequence: Arc::default() };
        let (pipeline, _capture) = AshaPipeline::start(config, aids(), Arc::new(LinkStats::default())).unwrap();
        pipeline.stop();
        AshaEncoder::new(input, aids(), 40).unwrap().push(&vec![0x3E; 4800 * 8]);
    });
}

#[test]
fn a_microphones_decoder_starts_within_the_budget() {
    let config = MicConfig { sample_rate: 32_000, frame_us: 10_000, streams: vec![(1, 80), (2, 80)], vendor: false };
    within_budget(|| {
        MicDecoder::new(&config, 2, Arc::new(MicStats::default())).unwrap();
    });
}
