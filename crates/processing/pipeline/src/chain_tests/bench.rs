//! What the stages of the encode threads take per 10 ms round (480 frames
//! at 48 kHz), the best of many rounds, so that other load on the machine
//! counts little:
//!
//! `cargo test -p pipeline --release -- --ignored --nocapture --test-threads 1 bench_`

use std::hint::black_box;
use std::time::Instant;

use dsp::EqBand;
use dsp::eq::{EqHandle, EqProcessor, EqSettings};

use super::reference::Reference;
use super::{BLOCK, RATE, Random, bytes};
use crate::SampleType;
use crate::convert;
use crate::le::{LANES, input_sample};
use crate::mix::{MixHandle, MixSettings, Mixer, Outputs};
use crate::spatial::SpatialSlot;

fn best(what: &str, mut round: impl FnMut()) {
    let ns = (0..20_000)
        .map(|_| {
            let t = Instant::now();
            round();
            t.elapsed().as_nanos()
        })
        .min();
    println!("{what}: {:.2} us", ns.unwrap_or(0) as f64 / 1000.0);
}

#[test]
#[ignore = "benchmark"]
fn bench_conversion() {
    let float = bytes(&Random(1).block(2));
    let ints: Vec<u8> = float.chunks(4).flat_map(|b| [b[0], b[1]]).collect();
    let (mut p16, mut p32) = (Vec::with_capacity(2 * BLOCK), Vec::with_capacity(2 * BLOCK));
    for (raw, t) in [(&float, SampleType::F32), (&ints, SampleType::I16), (&float, SampleType::I32)] {
        best(&format!("{t:?} to 16-bit"), || {
            p16.clear();
            convert::append_i16(black_box(raw), t, 2, 2, &mut p16);
            black_box(&p16);
        });
        best(&format!("{t:?} to 32-bit"), || {
            p32.clear();
            convert::append_i32(black_box(raw), t, 2, 2, &mut p32);
            black_box(&p32);
        });
        let mut f = vec![0.0; 2 * BLOCK];
        best(&format!("{t:?} to float"), || {
            convert::to_f32(black_box(raw), t, 2, 2, &mut f);
            black_box(&f);
        });
    }
}

#[test]
#[ignore = "benchmark"]
fn bench_mixer() {
    for (channels, mask, outputs) in
        [(2, 0x3, Outputs::Front), (6, 0x3f, Outputs::Front), (8, 0x63f, Outputs::Surround)]
    {
        let what = format!("{channels} ch to {outputs:?}");
        let raw = bytes(&Random(1).block(channels));
        // A call per frame, as before the slot
        let old = Reference::new(MixSettings::default(), channels, mask, outputs, RATE);
        let mut direct = vec![[0.0f32; LANES]; BLOCK];
        best(&format!("{what}, matrix a frame at a time"), || {
            for (f, out) in direct.iter_mut().enumerate() {
                let mut ch = [0.0f32; 8];
                for (c, v) in ch[..channels].iter_mut().enumerate() {
                    *v = input_sample(black_box(&raw), f * channels + c, SampleType::F32);
                }
                *out = old.matrix(&ch[..channels]);
            }
            black_box(&direct);
        });
        let mut m = Mixer::new(MixHandle::named("bench"), channels, mask, outputs, RATE);
        let mut slot = SpatialSlot::new(channels, BLOCK);
        best(&format!("{what}, slot"), || {
            black_box(slot.run(m.spatial(), black_box(&raw), SampleType::F32, 0, BLOCK));
        });
        best(&format!("{what}, outputs"), || {
            for s in direct.iter_mut() {
                m.map_outputs(s);
                m.post(s, true);
                m.limit(s);
            }
            black_box(&direct);
        });
    }
}

#[test]
#[ignore = "benchmark"]
fn bench_equalizer() {
    let bands: Vec<EqBand> = (0..10).map(|i| EqBand::peaking(31.0 * 2f32.powi(i), 3.0, 1.41)).collect();
    let h = EqHandle::default();
    h.set(EqSettings::new(true, &bands));
    for (what, level) in [("quiet", 0.1f32), ("limited", 4.0)] {
        let audio: Vec<f32> = Random(1).block(2).iter().map(|x| x * level).collect();
        let mut eq = EqProcessor::new(h.clone(), RATE, 2);
        assert!(eq.active());
        let mut buf = audio.clone();
        best(&format!("equalizer, 10 points, {what}"), || {
            buf.copy_from_slice(&audio);
            eq.process(black_box(&mut buf));
        });
    }
}

#[test]
#[ignore = "benchmark"]
fn bench_asha_low_pass() {
    use crate::asha::{AshaChannel, AshaEncoder};
    struct Out;
    impl media_queue::AshaOut for Out {
        fn push(&self, sdu: Vec<u8>) {
            black_box(sdu);
        }
    }
    let input = crate::InputFormat { sample_rate: RATE, channels: 2, sample: SampleType::F32 };
    let mut e = AshaEncoder::new(input, vec![(AshaChannel::Left, Box::new(Out))], 0).unwrap();
    let raw = bytes(&Random(1).block(2));
    // A round completes a 20 ms frame every second time: the best is one
    // without G.722
    best("ASHA, without G.722", || e.push(black_box(&raw)));
}
