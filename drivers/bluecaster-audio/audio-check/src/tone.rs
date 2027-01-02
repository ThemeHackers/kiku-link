//! Records a tone that BlueCaster puts on the microphone (the example
//! `cable_microphone` of audio-render). BlueCaster converts the headset's
//! rate, so there is no pattern to compare. A click, a gap, a frame too many
//! or too few still breaks the tone's curve.

use crate::compare::get;
use crate::wasapi::{self, Capture, Format, Options, now};
use crate::{Outcome, at};

/// As the example plays it
const HZ: f64 = 440.0;
/// How far a frame may be off the curve, of 32768: rounding and the
/// resampler's noise. One frame missing makes hundreds.
const ALLOWED: f64 = 20.0;

pub fn record(options: &Options, seconds: u64) -> Outcome {
    let stream = at("opening the recording", Capture::open(&wasapi::microphone()?, options))?;
    at("start of the recording", stream.start())?;
    let format = options.format;
    let full = 2f64.powi(i32::from(format.valid) - 16);
    let mut recorded = Vec::new();
    let (begin, mut breaks) = (now(), 0);
    while now() < begin + seconds * 10_000_000 {
        if !stream.wait() {
            return Err("no event for the recording for a second".into());
        }
        let read = stream.read(|audio, lost, _| {
            breaks += usize::from(lost && !recorded.is_empty());
            let frames = audio.chunks_exact(format.block());
            recorded.extend(frames.map(|f| f64::from(get(f, format.container, format.valid)[0]) / full));
        });
        at("reading the recording", read)?;
    }
    println!("{format}; breaks Windows reported: {breaks}");
    let (tone, off) = curve(&recorded, &format).ok_or("the tone was not recorded")?;
    let most = off.iter().copied().fold(0.0, f64::max);
    let broken = off.iter().filter(|o| **o > ALLOWED).count();
    println!("{tone:.1} s of the tone; {broken} frames off its curve, at most {most:.1} of 32768");
    if broken > 0 || breaks > 0 {
        return Err("the tone broke".into());
    }
    println!("PASS");
    Ok(())
}

/// How many seconds of the tone there are, and how far each frame is off the
/// curve through the two around it
fn curve(recorded: &[f64], format: &Format) -> Option<(f64, Vec<f64>)> {
    let rate = f64::from(format.rate);
    let loud = |s: &f64| s.abs() > 100.0;
    // Without the start, where the resampler fills, and the end
    let edge = format.rate as usize / 10;
    let first = recorded.iter().position(loud)? + edge;
    let last = recorded.iter().rposition(loud)?.checked_sub(edge)?;
    let tone = recorded.get(first..last)?;
    let turn = 2.0 * (std::f64::consts::TAU * HZ / rate).cos();
    let off = tone.windows(3).map(|w| (w[0] + w[2] - turn * w[1]).abs()).collect();
    Some((tone.len() as f64 / rate, off))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_repeated_frame_breaks_the_curve() {
        for rate in [44_100u32, 48_000, 96_000] {
            let format = Format { rate, container: 16, valid: 16, float: false };
            let tone = |n: u32| ((std::f64::consts::TAU * HZ * f64::from(n) / f64::from(rate)).sin() * 8_000.0).round();
            let mut recorded = vec![0.0; 500];
            recorded.extend((0..rate * 2).map(tone));
            recorded.extend([0.0; 500]);
            let broken = |recorded: &[f64]| {
                let (seconds, off) = curve(recorded, &format).unwrap();
                assert!((seconds - 1.8).abs() < 0.01);
                off.iter().filter(|o| **o > ALLOWED).count()
            };
            assert_eq!(broken(&recorded), 0);
            // At a zero crossing, where one frame changes the most
            let place = 500 + rate as usize;
            let mut missing = recorded.clone();
            missing.remove(place);
            assert!(broken(&missing) > 0, "{rate}");
            let mut repeated = recorded.clone();
            repeated.insert(place, recorded[place]);
            assert!(broken(&repeated) > 0, "{rate}");
        }
        let silence = [0.0; 1000];
        assert!(curve(&silence, &Format { rate: 48_000, container: 16, valid: 16, float: false }).is_none());
    }
}
