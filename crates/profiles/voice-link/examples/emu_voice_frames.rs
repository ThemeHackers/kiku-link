//! Prints the frames that the emulated headphones send as their microphone
//! with mSBC and LC3-SWB (tools/bluecaster-emu-headset/src/voice_frames.rs): a
//! 1.5 kHz tone encoded by the codecs BlueCaster uses. Without the H2 header,
//! which the sender adds with its sequence number; mSBC also without the last
//! byte, which is always 0.
//!
//! cargo run -p voice-link --example emu_voice_frames
//!
//! Four frames make whole periods of the tone at both rates (4 x 120 samples
//! at 16 kHz and 4 x 240 at 32 kHz are 45 periods), so they repeat without a
//! seam. They are taken after eight frames, once the encoders settled.

use lc3_sys::Lc3Encoder;
use sbc_voice_sys::voice::{MSBC_SAMPLES, MsbcEncoder};

const TONE_HZ: f64 = 1500.0;
const AMPLITUDE: f64 = 8000.0;
const LOOP: usize = 4;
const SETTLE: usize = 8;

fn tone(rate: u32, start: usize, n: usize) -> Vec<i16> {
    (start..start + n)
        .map(|i| (AMPLITUDE * (std::f64::consts::TAU * TONE_HZ * i as f64 / f64::from(rate)).sin()).round() as i16)
        .collect()
}

fn msbc() -> Vec<Vec<u8>> {
    let mut enc = MsbcEncoder::new();
    (0..SETTLE + LOOP)
        .map(|f| {
            let pcm: [i16; MSBC_SAMPLES] = tone(16_000, f * MSBC_SAMPLES, MSBC_SAMPLES).try_into().unwrap();
            enc.encode(&pcm).to_vec()
        })
        .skip(SETTLE)
        .collect()
}

fn lc3_swb() -> Vec<Vec<u8>> {
    const SAMPLES: usize = 240;
    let mut enc = Lc3Encoder::new(7500, 32_000).expect("LC3-SWB parameters");
    (0..SETTLE + LOOP)
        .map(|f| {
            let mut out = vec![0u8; 58];
            enc.encode(&tone(32_000, f * SAMPLES, SAMPLES), 1, &mut out).expect("LC3 encoding");
            out
        })
        .skip(SETTLE)
        .collect()
}

fn print_list(name: &str, frames: &[Vec<u8>]) {
    println!("pub const {name}: [&str; {}] = [", frames.len());
    for f in frames {
        let hex: String = f.iter().map(|b| format!("{b:02x}")).collect();
        println!("    \"{hex}\",");
    }
    println!("];");
}

fn main() {
    print_list("MSBC", &msbc());
    println!();
    print_list("LC3_SWB", &lc3_swb());
}
