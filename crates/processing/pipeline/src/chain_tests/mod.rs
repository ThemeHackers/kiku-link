//! The processing chain in the encode threads against the chain as it was
//! ([`reference`]): every mode with a matrix mixer, on written-down and on
//! random settings that change while the audio runs. The settings of a
//! block take effect with exactly that block, or the comparison fails.
//!
//! - LE Audio (broadcasts of each layout, a set of earbuds): the lanes that
//!   [`LeEncoder`] hands its channels' encoders
//! - A2DP (a stereo stream, classic surround's two streams): the samples a
//!   running encode thread hands its encoder
//!
//! What may differ: a level, a mono group and a mute are gains of the
//! matrix in the reference, and gains after it in the chain. Two rounded
//! products instead of one, so where such a setting is in force the last
//! bits of a sample may differ ([`BOUND`]); without one, no bit does. What
//! was exactly 0 stays exactly 0.

mod bench;
mod reference;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codec::{CodecKind, Encoded, Encoder, EncoderError, Pcm, PcmFormat};
use dsp::EqBand;
use dsp::eq::{EqHandle, EqProcessor, EqSettings};
use le_stream::plan::{ChannelPlan, ChannelSource, CisPlan, StreamPlan};
use le_stream::presets::StreamPreset;
use le_stream::sdu_queue::SduSet;
use media_queue::LinkStats;

use crate::crossfeed::{CrossfeedHandle, CrossfeedProcessor, CrossfeedSettings};
use crate::gain::{GainHandle, GainRamp};
use crate::le::{LANES, LeEncoder, SduSink, downmix, speaker_matrix};
use crate::mix::{INPUTS, MixHandle, MixSettings, Outputs, StereoPart, StereoPost};
use crate::{BufferPreset, InputFormat, Pipeline, PipelineConfig, SampleType};
use reference::Reference;

/// How far a sample may be from the reference's where a level, a mono group
/// or a mute is in force: four roundings of a sample at full scale (-126
/// dBFS). A frame here sums up to eight channels of ±0.5, some of them
/// louder than they came, and each sum is rounded once more than in the
/// reference.
const BOUND: f32 = 4.0 * f32::EPSILON;

const RATE: u32 = 48_000;
/// Frames of a block, as captured
const BLOCK: usize = 480;

/// The same numbers on every run and machine
struct Random(u32);

impl Random {
    fn bits(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 >> 16
    }

    /// Within `lo` to `hi`
    fn within(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.bits() as f32 / 65_536.0
    }

    /// True once in `n`
    fn one_in(&mut self, n: u32) -> bool {
        self.bits().is_multiple_of(n)
    }

    /// A block of noise within ±0.5
    fn block(&mut self, channels: usize) -> Vec<f32> {
        (0..BLOCK * channels).map(|_| self.within(-0.5, 0.5)).collect()
    }
}

fn bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// Random settings; `levels`: with levels, mono groups, solo or mute of the
/// outputs
fn settings(r: &mut Random, levels: bool) -> MixSettings {
    let mut s = MixSettings {
        auto: r.one_in(2),
        normalize: r.one_in(3),
        center_db: r.within(-9.0, 3.0),
        surround_db: r.within(-6.0, 3.0),
        crossover_hz: r.within(60.0, 200.0),
        sub_crossover_hz: r.one_in(3).then_some(150.0),
        rear_crossover_hz: r.one_in(3).then_some(120.0),
        sub_limit_db: r.one_in(3).then_some(-20.0),
        mains_full_range: r.one_in(4),
        sub_lfe_only: r.one_in(5),
        ..MixSettings::default()
    };
    s.matrix.iter_mut().flatten().for_each(|g| *g = r.within(-1.0, 1.0));
    if r.one_in(2) {
        s.width = [r.within(0.0, 2.0), r.within(0.0, 2.0)];
        s.width_rear = r.one_in(2).then_some([0.5, 1.5]);
    }
    for l in 0..LANES {
        s.delay_ms[l] = if r.one_in(2) { r.within(0.0, 9.0) } else { 0.0 };
        s.invert[l] = r.one_in(3);
    }
    if r.one_in(3) {
        s.eq[0] = EqSettings::new(true, &[EqBand::peaking(r.within(100.0, 5000.0), r.within(-6.0, 6.0), 1.0)]);
    }
    for c in 0..INPUTS {
        s.mute_in[c] = r.one_in(12);
        s.solo_in[c] = r.one_in(20);
    }
    if levels {
        for l in 0..LANES {
            s.out_db[l] = if r.one_in(2) { r.within(-12.0, 6.0) } else { 0.0 };
            s.mute_out[l] = r.one_in(5);
            s.solo_out[l] = r.one_in(12);
        }
        (s.mono_front, s.mono_rear, s.mono_all) = (r.one_in(4), r.one_in(4), r.one_in(6));
    }
    s
}

/// Settings that change by one switch at a time while a sound plays, as a
/// listening test does; a level, a mono group or a mute in force: true
fn live_toggles() -> Vec<(MixSettings, bool)> {
    let on = MixSettings { delay_ms: [0.0, 1.28, 3.0, 0.01, 2.0, 0.5], ..MixSettings::default() };
    let mute = |l: usize| {
        let mut s = on;
        s.mute_out[l] = true;
        s
    };
    let solo = |l: usize| {
        let mut s = on;
        s.solo_out[l] = true;
        s
    };
    let level = |db: f32| MixSettings { out_db: [db; LANES], ..on };
    let changed = [
        mute(0),
        mute(5),
        solo(1),
        solo(4),
        level(-6.0),
        level(3.5),
        MixSettings { mono_front: true, ..on },
        MixSettings { mono_rear: true, ..level(-1.0) },
        MixSettings { mono_all: true, ..mute(2) },
    ];
    changed.into_iter().flat_map(|s| [(on, false), (s, true)]).chain([(on, false)]).collect()
}

/// The runs every mode goes through: the settings of each pair of blocks,
/// and whether a level, a mono group or a mute was in force in them
fn runs() -> Vec<Vec<(MixSettings, bool)>> {
    let mut r = Random(7);
    let mut runs = vec![live_toggles()];
    for i in 0..12 {
        let levels = i % 3 != 0;
        runs.push((0..6).map(|_| (settings(&mut r, levels), levels)).collect());
    }
    runs
}

/// Compares the samples of a run; `exact`: up to there no level, mono group
/// or mute was in force, so no bit differs. Returns the largest difference.
fn compare(what: &str, got: &[f32], want: &[f32], exact: usize) -> f32 {
    assert_eq!(got.len(), want.len(), "{what}");
    let mut most = 0.0f32;
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(i >= exact || g == w, "{what}, sample {i}: {g} is not {w} to the bit");
        assert!(*w != 0.0 || *g == 0.0, "{what}, sample {i}: {g} is not silent");
        most = most.max((g - w).abs());
    }
    assert!(most <= BOUND, "{what}: {most} from the reference");
    most
}

/// The samples before the first block with a level, mono group or mute
fn exact_until(run: &[(MixSettings, bool)], per_block: usize) -> usize {
    run.iter().position(|(_, levels)| *levels).unwrap_or(run.len()) * 2 * per_block
}

struct NoSink;

impl SduSink for NoSink {
    fn push(&self, _set: SduSet) {}
}

/// A stream with one channel per `sources`
pub(crate) fn plan(sources: &[ChannelSource]) -> StreamPlan {
    let cis = |(i, &source): (usize, &ChannelSource)| CisPlan {
        device_id: 1,
        ase_id: i as u8 + 1,
        cis_id: i as u8 + 1,
        acl: 0x40,
        cis_handle: 0x60 + i as u16,
        channels: vec![ChannelPlan { allocation: 0, source }],
        source_ase: None,
        preset: None,
    };
    StreamPlan {
        preset: StreamPreset {
            name: "test".into(),
            sampling_hz: RATE,
            frame_us: 10000,
            octets: 100,
            target_latency: 2,
            framing: 0,
            rtn: 2,
            max_transport_latency_ms: 10,
            presentation_delay_us: 40000,
            vendor: None,
        },
        cig_id: 1,
        phy: 2,
        requested_contexts: 4,
        contexts: 4,
        presentation_delay_us: 40000,
        cis: sources.iter().enumerate().map(cis).collect(),
        source: None,
        source_note: String::new(),
    }
}

/// The playback EQ and the crossfeed of a stream (each in force or not),
/// for the chain and apart for the reference
struct Playback {
    eq: EqHandle,
    xf: CrossfeedHandle,
}

impl Playback {
    fn new(on: bool) -> Playback {
        let p = Playback { eq: EqHandle::default(), xf: CrossfeedHandle::default() };
        if on {
            p.eq.set(EqSettings::new(true, &[EqBand::peaking(300.0, 4.0, 0.8)]));
            p.xf.set(Some(CrossfeedSettings::DEFAULT));
        }
        p
    }
}

/// One LE Audio stream of `sources` from `channels` (`mask`), through every
/// run; `playback`: with the playback EQ and the crossfeed on
fn le(what: &str, sources: &[ChannelSource], outputs: Outputs, (channels, mask): (usize, u32), playback: bool) {
    let mut most = 0.0f32;
    for (n, run) in runs().into_iter().enumerate() {
        let what = format!("{what}, run {n}");
        let input = InputFormat { sample_rate: RATE, channels: channels as u16, sample: SampleType::F32 };
        let handle = MixHandle::named("test");
        handle.set(run[0].0);
        let gain = GainHandle::default();
        gain.set(0.7);
        let own = Playback::new(playback);
        let mut encoder = LeEncoder::new(&plan(sources), input).unwrap();
        encoder.set_channel_mask(mask);
        encoder.set_mixer(handle.clone());
        encoder.set_eq(own.eq.clone());
        encoder.set_crossfeed(own.xf.clone());
        encoder.set_gain(gain.clone());

        let mut old = Reference::new(run[0].0, channels, mask, outputs, RATE);
        let lanes = if outputs == Outputs::Front { 2 } else { LANES };
        let mut old_eq = EqProcessor::new(own.eq.clone(), RATE, lanes);
        let mut old_xf = (lanes == 2).then(|| CrossfeedProcessor::new(own.xf.clone(), RATE));
        let mut old_gain = GainRamp::new(gain, RATE);

        let mut noise = Random(n as u32 + 1);
        let mut want = Vec::new();
        for (s, _) in &run {
            handle.set(*s);
            old.set(*s);
            for _ in 0..2 {
                let audio = noise.block(channels);
                encoder.push(&bytes(&audio), &NoSink);
                old_gain.refresh();
                let mut buf: Vec<f32> =
                    audio.chunks_exact(channels).flat_map(|ch| old.matrix(ch)[..lanes].to_vec()).collect();
                if let Some(xf) = old_xf.as_mut().filter(|_| playback) {
                    assert!(xf.active());
                    xf.process(&mut buf);
                }
                if playback {
                    assert!(old_eq.active());
                    old_eq.process(&mut buf);
                }
                old.eq(&mut buf, lanes, 0);
                for f in buf.chunks_exact(lanes) {
                    let mut all = [0.0; LANES];
                    all[..lanes].copy_from_slice(f);
                    old.post(&mut all);
                    old_gain.apply(&mut all);
                    old.limit(&mut all);
                    want.extend(&all[..lanes]);
                }
            }
        }
        // With two outputs the other lanes play nowhere
        let got: Vec<f32> = encoder.taken_lanes().iter().flat_map(|f| f[..lanes].to_vec()).collect();
        most = most.max(compare(&what, &got, &want, exact_until(&run, BLOCK * lanes)));
    }
    println!("{what}: {most:e} at most from the reference");
}

#[test]
fn broadcasts_of_every_layout_play_what_they_played() {
    use ChannelSource::*;
    le("4.0", &[Left, Right, RearLeft, RearRight], Outputs::Rear, (6, 0x3f), false);
    le("2.1 stereo", &[Left, Right, SubLeft, SubRight], Outputs::Sub, (6, 0x60f), false);
    le("2.1 mono", &[Left, Right, SubMono], Outputs::SubMono, (2, 0x3), false);
    le("3.1", &[Left, Right, Center, SubMono], Outputs::Center, (8, 0x63f), false);
    let surround = [Left, Right, RearLeft, RearRight, Center, SubMono];
    le("5.1", &surround, Outputs::Surround, (6, 0x3f), false);
    le("5.1 with EQ", &surround, Outputs::Surround, (7, 0x13f), true);
}

#[test]
fn earbuds_with_a_matrix_play_what_they_played() {
    let pair = [ChannelSource::Left, ChannelSource::Right];
    le("TWS", &pair, Outputs::Front, (2, 0x3), false);
    le("TWS from 5.1", &pair, Outputs::Front, (6, 0x60f), false);
    le("TWS with EQ and crossfeed", &pair, Outputs::Front, (2, 0x3), true);
}

/// LE Audio without a matrix: the fixed downmix, or the speakers one by one
/// when there are rear channels, with and without the playback EQ, and a
/// broadcast's own EQ and width after the downmix
#[test]
fn streams_without_a_matrix_play_what_they_played() {
    use ChannelSource::*;
    let changed = MixSettings { width: [0.4, 1.6], ..MixSettings::default() };
    for sources in [&[Left, Right][..], &[Left, Right, RearLeft, RearRight, Center, SubMono]] {
        for (channels, mask) in [(1, 0x4), (2, 0x3), (6, 0x60f), (8, 0x63f)] {
            for (playback, post) in [(false, false), (true, false), (false, true), (true, true)] {
                let input = InputFormat { sample_rate: RATE, channels: channels as u16, sample: SampleType::F32 };
                let own = Playback::new(playback);
                let lanes = if sources.len() == 2 { 2 } else { LANES };
                let handle = MixHandle::named("test");
                let mut encoder = LeEncoder::new(&plan(sources), input).unwrap();
                encoder.set_channel_mask(mask);
                let mut old_post = None;
                if post && lanes == 2 {
                    encoder.set_stereo_post(handle.clone());
                    old_post = Some(StereoPost::new(handle.clone(), RATE, true));
                }
                encoder.set_eq(own.eq.clone());
                encoder.set_crossfeed(own.xf.clone());
                let mut old_eq = EqProcessor::new(own.eq.clone(), RATE, lanes);
                let mut old_xf = CrossfeedProcessor::new(own.xf.clone(), RATE);
                let speakers = speaker_matrix(channels, mask).0;
                let mut noise = Random(3);
                let mut want = Vec::new();
                for b in 0..6 {
                    if b == 3 {
                        handle.set(changed);
                    }
                    let audio = noise.block(channels);
                    encoder.push(&bytes(&audio), &NoSink);
                    let mut buf: Vec<f32> = Vec::new();
                    for ch in audio.chunks_exact(channels) {
                        if lanes == 2 {
                            let (l, r) = downmix(ch);
                            buf.extend([l, r]);
                        } else {
                            buf.extend(speakers.iter().map(|g| ch.iter().zip(g).map(|(x, g)| x * g).sum::<f32>()));
                        }
                    }
                    if playback {
                        if lanes == 2 && old_xf.active() {
                            old_xf.process(&mut buf);
                        }
                        assert!(old_eq.active());
                        old_eq.process(&mut buf);
                    }
                    if let Some(p) = old_post.as_mut() {
                        p.refresh();
                        for f in buf.as_chunks_mut::<2>().0 {
                            let mut all = [f[0], f[1], 0.0, 0.0, 0.0, 0.0];
                            p.post(&mut all);
                            f.copy_from_slice(&all[..2]);
                        }
                    }
                    want.extend(buf);
                }
                let got: Vec<f32> = encoder.taken_lanes().iter().flat_map(|f| f[..lanes].to_vec()).collect();
                let what = format!("{lanes} lanes from {channels}, playback EQ {playback}, broadcast's EQ {post}");
                compare(&what, &got, &want, usize::MAX);
            }
        }
    }
}

/// Keeps every sample it is given
struct Recorder(Arc<Mutex<Vec<f32>>>);

/// The frames a [`Recorder`] takes at a time
const PER_ENCODE: usize = 96;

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
        self.0.lock().unwrap().extend(s.iter().map(|&v| (f64::from(v) / 2_147_483_647.0) as f32));
        out[0] = 0;
        Ok(Encoded { bytes: 1, frames: 1 })
    }
    fn bitrate_kbps(&self) -> u32 {
        0
    }
}

/// One A2DP stream that takes `part` of the mixer, as [`le`]
fn a2dp(what: &str, part: StereoPart, (channels, mask): (usize, u32), playback: bool) {
    let _nothing_said = crate::say::quiet();
    let mut most = 0.0f32;
    for (n, run) in runs().into_iter().enumerate() {
        let what = format!("{what}, run {n}");
        let handle = MixHandle::named("test").with_part(part);
        handle.set(run[0].0);
        let own = Playback::new(playback);
        let stats = Arc::new(LinkStats::default());
        let (sink, _packets, _streaming) = media_queue::media::detached_queue(stats.clone());
        let kept = Arc::new(Mutex::new(Vec::new()));
        let config = PipelineConfig {
            encoder: Box::new(Recorder(kept.clone())),
            input: InputFormat { sample_rate: RATE, channels: channels as u16, sample: SampleType::F32 },
            channels: 2,
            mtu: 600,
            abr: false,
            buffer: BufferPreset::Stable,
            hold: false,
            mute: None,
            media_eq: Some(own.eq.clone()),
            crossfeed: Some(own.xf.clone()),
            swap: None,
            map: None,
            mix: Some(handle.clone()),
            channel_mask: mask,
            balance: None,
            gain: None,
            volume_ramp: None,
        };
        let (pipeline, mut capture) = Pipeline::start(config, sink, stats);

        let first = part.first_lane();
        let mut old = Reference::new(run[0].0, channels, mask, part.outputs(), RATE);
        let mut old_eq = EqProcessor::new(own.eq.clone(), RATE, 2);
        let mut old_xf = CrossfeedProcessor::new(own.xf.clone(), RATE);
        let mut noise = Random(n as u32 + 1);
        let mut want: Vec<f32> = Vec::new();
        for (s, _) in &run {
            handle.set(*s);
            old.set(*s);
            for _ in 0..2 {
                let audio = noise.block(channels);
                let left_out = part == StereoPart::Front && old.transparent();
                let mut buf: Vec<f32> = if left_out {
                    audio.chunks_exact(channels).flat_map(|ch| [ch[0], ch[1.min(channels - 1)]]).collect()
                } else {
                    audio.chunks_exact(channels).flat_map(|ch| old.matrix(ch)[first..first + 2].to_vec()).collect()
                };
                if playback {
                    assert!(old_xf.active() && old_eq.active());
                    old_xf.process(&mut buf);
                    old_eq.process(&mut buf);
                }
                if !left_out {
                    old.eq(&mut buf, 2, first);
                    for f in buf.as_chunks_mut::<2>().0 {
                        let mut all = [0.0; LANES];
                        all[first..first + 2].copy_from_slice(f);
                        old.post(&mut all);
                        f.copy_from_slice(&all[first..first + 2]);
                    }
                }
                // Matches pipeline::convert's round-to-nearest-even F32 -> I32 conversion
                let clamped = |x: f32| {
                    ((f64::from(x.clamp(-1.0, 1.0)) * 2_147_483_647.0).round_ties_even() as i32, 2_147_483_647.0)
                };
                want.extend(buf.into_iter().map(clamped).map(|(v, full)| (f64::from(v) / full) as f32));
                // The whole block is with the encoder before the next
                // settings: they take effect from the next block on
                capture.push(&bytes(&audio));
                let until = Instant::now() + Duration::from_secs(10);
                while kept.lock().unwrap().len() < want.len() && Instant::now() < until {
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
        }
        assert!(pipeline.stop().is_some());
        most = most.max(compare(&what, &kept.lock().unwrap(), &want, exact_until(&run, BLOCK * 2)));
    }
    println!("{what}: {most:e} at most from the reference");
}

#[test]
fn a_stereo_stream_with_a_matrix_plays_what_it_played() {
    a2dp("A2DP", StereoPart::Front, (2, 0x3), false);
    a2dp("A2DP from mono", StereoPart::Front, (1, 0x4), false);
    a2dp("A2DP from 5.1", StereoPart::Front, (6, 0x3f), false);
    a2dp("A2DP with EQ and crossfeed", StereoPart::Front, (6, 0x60f), true);
}

#[test]
fn both_streams_of_classic_surround_play_what_they_played() {
    a2dp("classic 4.0, front", StereoPart::PairFront, (6, 0x3f), false);
    a2dp("classic 4.0, rear", StereoPart::PairRear, (6, 0x3f), false);
    a2dp("classic 4.0, rear with EQ", StereoPart::PairRear, (4, 0x33), true);
}

/// The delay of the modules at work is told when it changes, and gone when
/// they are left out
#[test]
fn an_encode_thread_tells_the_delay_of_its_modules() {
    let stats = LinkStats::default();
    let told = || stats.stages_delay_us.load(std::sync::atomic::Ordering::Relaxed);
    let mut delay = crate::StagesDelay::default();
    for us in [0, 5_000, 5_000, 2_500, 0] {
        delay.publish(us, &stats);
        assert_eq!(told(), us);
    }
}
