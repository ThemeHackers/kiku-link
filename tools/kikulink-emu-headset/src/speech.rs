//! Somebody who speaks in a room with a steady noise, for the microphone of
//! the hands-free unit: noise suppression must let the voice through and take
//! the noise away. A tone cannot show that, for it is taken for noise.
//!
//! Nobody was recorded. A pulse for each period of the vocal cords goes
//! through three resonances, as in a mouth that forms vowels, and each
//! syllable has another pitch and another vowel. After [`SPOKEN`] follows a
//! pause with the noise alone.

use std::f64::consts::{PI, TAU};

/// The samples of CVSD
pub const RATE: usize = 8000;
/// Speech and the pause after it, over and over
pub const CYCLE: usize = 3 * RATE;
/// The part of a cycle with speech
pub const SPOKEN: usize = 2 * RATE;
/// The loudest sample of the speech, of 32768
const PEAK: f64 = 12000.0;
/// The steady noise, as an RMS
pub const NOISE: f64 = 200.0;

const SYLLABLE: usize = RATE / 4;
/// Resonances of five vowels (Hz)
const VOWELS: [[f64; 3]; 5] = [
    [730.0, 1090.0, 2440.0],
    [270.0, 2290.0, 3010.0],
    [530.0, 1840.0, 2480.0],
    [570.0, 840.0, 2410.0],
    [300.0, 870.0, 2240.0],
];
const BANDWIDTHS: [f64; 3] = [80.0, 100.0, 150.0];

/// One cycle of the speech without the noise
pub fn cycle() -> Vec<f64> {
    let mut out = vec![0.0; CYCLE];
    let mut phase = 0.0;
    for (n, syllable) in out[..SPOKEN].chunks_mut(SYLLABLE).enumerate() {
        let mut memory = [[0.0; 2]; 3];
        // A short stop between two syllables
        let voiced = SYLLABLE * 4 / 5;
        for (i, sample) in syllable[..voiced].iter_mut().enumerate() {
            let along = i as f64 / voiced as f64;
            // The pitch falls in every syllable
            let pitch = 150.0 - 30.0 * along + 8.0 * (n % 3) as f64;
            phase += pitch / RATE as f64;
            let pulse = if phase >= 1.0 { 1.0 } else { 0.0 };
            phase %= 1.0;
            let mut x = pulse;
            for ((hz, width), y) in VOWELS[n % VOWELS.len()].iter().zip(BANDWIDTHS).zip(&mut memory) {
                let r = (-PI * width / RATE as f64).exp();
                let resonance = 2.0 * r * (TAU * hz / RATE as f64).cos();
                x += resonance * y[0] - r * r * y[1];
                *y = [x, y[0]];
            }
            *sample = x * (PI * along).sin().sqrt();
        }
    }
    let peak = out.iter().fold(0.0, |peak: f64, x| peak.max(x.abs()));
    out.iter_mut().for_each(|x| *x *= PEAK / peak);
    out
}

/// The speech and the noise, sample by sample
#[derive(Debug)]
pub struct Speech {
    cycle: Vec<f64>,
    position: usize,
    random: u32,
}

impl Default for Speech {
    fn default() -> Speech {
        Speech { cycle: cycle(), position: 0, random: 0x2545_F491 }
    }
}

impl Iterator for Speech {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        // Xorshift: the same noise in every run
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        let even = f64::from(self.random) / f64::from(u32::MAX) * 2.0 - 1.0;
        let speech = self.cycle[self.position % CYCLE];
        self.position += 1;
        Some((speech + even * NOISE * 3f64.sqrt()) as i16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: impl ExactSizeIterator<Item = f64>) -> f64 {
        let count = samples.len() as f64;
        (samples.map(|x| x * x).sum::<f64>() / count).sqrt()
    }

    #[test]
    fn speech_is_far_above_the_noise_and_stops() {
        let sound: Vec<f64> = Speech::default().take(2 * CYCLE).map(f64::from).collect();
        let (spoken, pause) = sound[CYCLE..].split_at(SPOKEN);
        let (spoken, pause) = (rms(spoken.iter().copied()), rms(pause.iter().copied()));
        assert!((pause - NOISE).abs() < NOISE / 20.0, "{pause}");
        assert!(spoken > 6.0 * pause, "{spoken}");
    }
}
