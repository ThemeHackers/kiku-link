//! The mixer's samples stay what they are: fixed inputs through it, block
//! by block as the encode threads do, against values written down before
//! the mixer moved out of the crate pipeline.

use chain_api::SpatialModule;
use dsp::EqBand;
use dsp::eq::EqSettings;
use spatial_matrix::{INPUTS, MixHandle, MixSettings, Mixer, Outputs, StereoPost};
use speaker_layout::LANES;

/// Frames of a block, and blocks of a run (the settings change half way)
const BLOCK: usize = 480;
const BLOCKS: usize = 20;
/// The frames written down
const LOOKED_AT: [usize; 4] = [7, 700, 4803, 9599];

/// The same noise on every run and machine, within ±0.5
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((self.0 >> 16) as i32 - 32_768) as f32 / 65_536.0
    }
}

/// FNV-1a over the samples' bits
fn hash(frames: &[[f32; LANES]]) -> u64 {
    frames
        .iter()
        .flatten()
        .flat_map(|v| v.to_bits().to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// A source of `channels` (`mask`) through a mixer with `first`, from half
/// way with `then`
fn run(channels: usize, mask: u32, outputs: Outputs, first: MixSettings, then: MixSettings) -> Vec<[f32; LANES]> {
    let handle = MixHandle::named("test");
    handle.set(first);
    let mut mixer = Mixer::new(handle.clone(), channels, mask, outputs, 48_000);
    let mut noise = Noise(1);
    let mut sound = vec![0.0f32; BLOCK * channels];
    let mut buf = vec![0.0f32; BLOCK * LANES];
    let mut all = Vec::new();
    for b in 0..BLOCKS {
        if b == BLOCKS / 2 {
            handle.set(then);
        }
        mixer.refresh();
        let eq = mixer.eq_active();
        sound.iter_mut().for_each(|v| *v = noise.next());
        mixer.spatial().process(&sound, &mut buf);
        for out in buf.as_chunks_mut::<LANES>().0 {
            mixer.map_outputs(out);
        }
        if eq {
            mixer.eq_block(&mut buf, LANES);
        }
        for out in buf.as_chunks_mut::<LANES>().0 {
            mixer.post(out, true);
            mixer.limit(out);
            all.push(*out);
        }
    }
    all
}

fn show(name: &str, got: &[[f32; LANES]]) {
    println!("{name}: {:#018x}", hash(got));
    for f in LOOKED_AT {
        println!("    {:?},", got[f]);
    }
}

/// Close enough for another C library's sin and exp
fn check(name: &str, got: &[[f32; LANES]], want: [[f32; LANES]; LOOKED_AT.len()]) {
    show(name, got);
    for (f, want) in LOOKED_AT.into_iter().zip(want) {
        for (g, w) in got[f].iter().zip(want) {
            assert!((g - w).abs() < 1e-5, "{name}, frame {f}: {:?}, not {want:?}", got[f]);
        }
    }
}

/// Delays, polarity and a matrix by hand: nothing in it depends on the C
/// library, so every bit is the same
#[test]
fn a_matrix_with_delays_and_polarity_keeps_every_bit() {
    let mut matrix = [[0.0f32; INPUTS]; LANES];
    (matrix[0][0], matrix[0][4], matrix[1][1], matrix[2][4], matrix[3][5]) = (1.0, 0.25, -0.75, 1.0, 1.5);
    let first = MixSettings {
        auto: false,
        matrix,
        delay_ms: [0.0, 1.28, 3.0, 0.01, 0.0, 0.0],
        invert: [false, true, false, true, false, false],
        ..MixSettings::default()
    };
    let then = MixSettings {
        delay_ms: [2.0, 0.0, 1.111, 0.01, 0.0, 0.0],
        invert: [true, false, false, true, false, false],
        ..first
    };
    let got = run(4, 0x33, Outputs::Rear, first, then);
    show("matrix", &got);
    assert_eq!(hash(&got), 0xc94c_cd57_0ca4_1c67);
}

#[test]
fn surround_with_every_stage_keeps_its_samples() {
    let bands = [EqBand::peaking(1000.0, 6.0, 1.0), EqBand::peaking(80.0, -3.0, 0.7)];
    let mut first = MixSettings {
        delay_ms: [0.3, 0.0, 5.25, 5.0, 1.0, 12.0],
        invert: [false, false, true, false, false, true],
        width: [0.5, 1.5],
        width_rear: Some([1.2, 0.0]),
        sub_limit_db: Some(-18.0),
        out_db: [0.0, -1.5, 0.0, 2.0, 0.0, 0.0],
        rear_crossover_hz: Some(120.0),
        ..MixSettings::default()
    };
    first.eq[0] = EqSettings::new(true, &bands);
    let then = MixSettings {
        delay_ms: [0.0, 0.7, 2.0, 5.0, 0.0, 3.3],
        invert: [true, false, false, false, false, true],
        crossover_hz: 100.0,
        mute_in: [false, false, true, false, false, false, false, false],
        ..first
    };
    // Reflects KikuLink's EqProcessor 4x true-peak LinkedLimiter (TP_HALF = 6, -1.0 dBTP)
    check(
        "surround",
        &run(6, 0x3f, Outputs::Surround, first, then),
        [
            [0.0, 0.0, -0.0, 0.0, 0.0, -0.0],
            [-0.23591438, 0.17531085, 0.01922503, -0.1192735, -0.015814438, -0.0025798215],
            [0.03401957, 0.013183157, -0.10763454, -0.039699264, 0.17682518, -0.0003081346],
            [0.03960476, -0.023617534, 0.004803644, -0.10657483, -9.9406454e-21, -0.04527692],
        ],
    );
}

#[test]
fn a_stereo_subwoofer_and_a_fold_keep_their_samples() {
    let first = MixSettings { normalize: true, delay_ms: [1.0, 1.0, 0.0, 0.0, 0.0, 0.0], ..MixSettings::default() };
    let then = MixSettings { sub_crossover_hz: Some(150.0), mono_front: true, ..first };
    check(
        "subwoofer",
        &run(6, 0x60f, Outputs::Sub, first, then),
        [
            [0.0, 0.0, 5.1441756e-8, 9.217151e-8, 0.0, 0.0],
            [0.12179581, 0.16513573, -0.015900144, -0.008415337, 0.0, 0.0],
            [-0.004922029, 0.22745095, -0.010197718, 0.0023919416, 0.0, 0.0],
            [-0.01219478, -0.01219478, 0.003832248, 0.008087829, 0.0, 0.0],
        ],
    );
    let then = MixSettings { width: [0.0, 1.0], invert: [false, true, false, false, false, false], ..first };
    check(
        "fold",
        &run(8, 0, Outputs::Front, first, then),
        [
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [0.06748584, -0.03517955, 0.0, 0.0, 0.0, 0.0],
            [0.09733428, 0.1331768, 0.0, 0.0, 0.0, 0.0],
            [0.21063347, 0.051740985, 0.0, 0.0, 0.0, 0.0],
        ],
    );
}

/// A broadcast without a matrix: the EQ and the width alone
#[test]
fn the_stereo_stage_keeps_its_samples() {
    let handle = MixHandle::named("test");
    let mut s = MixSettings { width: [0.25, 1.75], ..MixSettings::default() };
    s.eq[0] = EqSettings::new(true, &[EqBand::peaking(500.0, 4.0, 1.0)]);
    handle.set(s);
    let mut post = StereoPost::new(handle, 48_000, true);
    let mut noise = Noise(2);
    let mut got = Vec::new();
    for _ in 0..BLOCKS {
        post.refresh();
        assert!(post.eq_active());
        let mut buf: Vec<f32> = (0..2 * BLOCK).map(|_| noise.next()).collect();
        post.eq_block(&mut buf);
        for s in buf.as_chunks::<2>().0 {
            let mut all = [s[0], s[1], 0.0, 0.0, 0.0, 0.0];
            post.post(&mut all);
            got.push(all);
        }
    }
    // Reflects KikuLink's EqProcessor 4x true-peak LinkedLimiter (TP_HALF = 6, -1.0 dBTP)
    check(
        "stereo",
        &got,
        [
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [-0.007963988, 0.10843607, 0.0, 0.0, 0.0, 0.0],
            [0.061844274, 0.27742982, 0.0, 0.0, 0.0, 0.0],
            [0.2864554, 0.019609734, 0.0, 0.0, 0.0, 0.0],
        ],
    );
}
