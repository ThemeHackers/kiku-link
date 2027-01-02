//! Standalone Windows integration test and benchmark. Uses the real loader
//! and both pipeline entry points without building the Bluetooth stack.
#![allow(dead_code)]

#[path = "../../../platform/win-sys/src/blood_pcm.rs"]
mod blood_pcm;
#[path = "../src/convert.rs"]
mod hybrid;
#[path = "../src/convert.rs"]
mod rust;

use std::hint::black_box;
use std::time::Instant;

fn bytes(src: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding, and these bytes share the read-only borrow.
    unsafe { std::slice::from_raw_parts(src.as_ptr().cast(), size_of_val(src)) }
}

fn check(src: &[f32]) {
    let want: Vec<_> = src.iter().map(|&x| (x.clamp(-1.0, 1.0) as f64 * 2147483647.0) as i32).collect();
    let mut dst = vec![0; src.len()];
    assert!(blood_pcm::samples(src, &mut dst));
    if let Some(i) = dst.iter().zip(&want).position(|(a, b)| a != b) {
        panic!("sample {i}, bits {:08x}: got {}, expected {}", src[i].to_bits(), dst[i], want[i]);
    }
    let mut out = Vec::with_capacity(src.len() + 1);
    out.push(42);
    hybrid::append_f32_as_i32(src, &mut out);
    assert_eq!(out[0], 42);
    assert_eq!(&out[1..], want);
    out.truncate(1);
    hybrid::append_i32(bytes(src), hybrid::SampleType::F32, 2, 2, &mut out);
    assert_eq!(out[0], 42);
    assert_eq!(&out[1..], &want[..src.len() / 2 * 2]);
}

fn verify() {
    let mut seed = 37u32;
    let mut data = Vec::new();
    for _ in 0..1_000_000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        data.push(f32::from_bits(seed));
    }
    // Both sides of exact integer boundaries after scaling, plus tails.
    for i in [1, 2, 3, 5, 127, 65535, 8388607, 8388608, 16777216, i32::MAX] {
        let bits = (i as f32 / 2147483648.0).to_bits();
        for b in bits - 1..=bits + 1 {
            data.extend([f32::from_bits(b), -f32::from_bits(b)]);
        }
    }
    data.extend([0.0, -0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 1.0, 0.1]);
    check(&data);
    for n in 1..=160 {
        check(&data[data.len() - n..]);
    }
    std::thread::scope(|s| {
        for part in data.chunks(260_000) {
            s.spawn(move || check(part));
        }
    });
    let misaligned = &bytes(&data)[1..1 + 1024];
    assert!(!blood_pcm::bytes(misaligned, &mut [0; 256]));
    let mut got = Vec::with_capacity(256);
    let mut want = Vec::with_capacity(256);
    hybrid::append_i32(misaligned, hybrid::SampleType::F32, 2, 2, &mut got);
    rust::append_i32(misaligned, rust::SampleType::F32, 2, 2, &mut want);
    assert_eq!(got, want);
    println!("Passed {} samples, tails, concurrent calls and unaligned fallback", data.len());
}

fn bench(n: usize, processed: bool) {
    let src: Vec<_> = (0..n).map(|i| (i as f32 * 0.17).sin()).collect();
    let raw = bytes(&src);
    let mut out = Vec::with_capacity(n);
    let mut times = [[0u128; 11]; 2];
    let rounds = 2_000_000 / n;
    for trial in 0..11 {
        for which in [trial % 2, 1 - trial % 2] {
            let start = Instant::now();
            for _ in 0..rounds {
                out.clear();
                match (which, processed) {
                    (0, false) => rust::append_i32(black_box(raw), rust::SampleType::F32, 2, 2, &mut out),
                    (0, true) => rust::append_f32_as_i32(black_box(&src), &mut out),
                    (_, false) => hybrid::append_i32(black_box(raw), hybrid::SampleType::F32, 2, 2, &mut out),
                    (_, true) => hybrid::append_f32_as_i32(black_box(&src), &mut out),
                }
                black_box(&out);
            }
            times[which][trial] = start.elapsed().as_nanos() / rounds as u128;
        }
    }
    for series in &mut times {
        series.sort_unstable();
    }
    let path = if processed { "after DSP" } else { "direct" };
    println!("{path:9} {n:4} samples, median ns/block: Rust {}, hybrid {}", times[0][5], times[1][5]);
}

fn main() {
    if std::env::args().any(|a| a == "--missing") {
        assert!(blood_pcm::install().is_err());
        assert!(!blood_pcm::samples(&[1.0], &mut [0]));
        // A refused call may already have written some samples.
        hybrid::set_float_converter(blood_pcm::bytes, |_, dst| {
            dst[0] = 123;
            false
        });
        let mut out = Vec::with_capacity(257);
        out.push(42);
        hybrid::append_f32_as_i32(&[0.5; 256], &mut out);
        assert_eq!(out[0], 42);
        assert_eq!(&out[1..], &[1073741823; 256]);
        println!("Missing DLL and partial write fallback passed");
        return;
    }
    blood_pcm::install().expect("load Blood PCM and pass its startup test");
    hybrid::set_float_converter(blood_pcm::bytes, blood_pcm::samples);
    verify();
    for n in [128, 256, 480, 960, 1920] {
        bench(n, false);
        bench(n, true);
    }
    assert!(blood_pcm::samples(&[0.0], &mut [0]));
}
