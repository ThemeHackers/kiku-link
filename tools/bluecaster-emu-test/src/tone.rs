//! Finds the test tone in a decoded stream: 1 kHz on the left, 1.5 kHz on
//! the right, amplitude 0.5.

use std::f64::consts::PI;

use crate::wav::Sound;

/// A tone: frequency (Hz) and amplitude
pub type Tone = (f64, f64);
/// The tones of each channel
pub type Tones<'a> = [&'a [Tone]; 2];

/// The test tone (`--test-tone`): one per channel
pub const TEST_TONE: [Tone; 2] = [(1000.0, 0.5), (1500.0, 0.5)];

/// Blocks a stream is checked in: whole periods of 1 kHz and 1.5 kHz
const BLOCK_S: f64 = 0.1;
/// The start may lack the tone: BlueCaster sends silence until its buffer
/// holds enough, and a codec needs a few frames to settle
pub const MAX_START_GAP_S: f64 = 0.3;
/// How much louder or quieter than expected a tone may be
const AMPLITUDE_TOLERANCE: f64 = 0.05;
/// The share of the energy that must be in the tones
const MIN_SHARE: f64 = 0.95;

/// An equalizer point (peaking): frequency (Hz), gain (dB), Q
pub type EqPoint = (f64, f64, f64);

/// The response (dB) of peaking filters at a frequency, as BlueCaster's
/// equalizer builds them (RBJ cookbook)
fn peaking_db(points: &[EqPoint], freq: f64, rate: f64) -> f64 {
    let magnitude = |c: [f64; 3]| {
        let w = 2.0 * PI * freq / rate;
        let (re, im) = (c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos(), -c[1] * w.sin() - c[2] * (2.0 * w).sin());
        re.hypot(im)
    };
    points
        .iter()
        .map(|&(f0, gain, q)| {
            let w0 = 2.0 * PI * f0 / rate;
            let (alpha, a) = (w0.sin() / (2.0 * q), 10f64.powf(gain / 40.0));
            let above = magnitude([1.0 + alpha * a, -2.0 * w0.cos(), 1.0 - alpha * a]);
            let below = magnitude([1.0 + alpha / a, -2.0 * w0.cos(), 1.0 - alpha / a]);
            20.0 * (above / below).log10()
        })
        .sum()
}

/// The test tone behind the equalizer: each channel's tone shaped by the
/// points, and lowered by the preamp (the highest boost)
pub fn eq_tones(points: &[EqPoint], rate: f64) -> [Tone; 2] {
    let top = f64::min(20000.0, rate * 0.49);
    let grid = (0..192).map(|i| 20.0 * (top / 20.0).powf(f64::from(i) / 191.0));
    let preamp = grid.chain(points.iter().map(|p| p.0)).map(|f| peaking_db(points, f, rate)).fold(0.0, f64::max);
    TEST_TONE.map(|(f, a)| (f, a * 10f64.powf((peaking_db(points, f, rate) - preamp) / 20.0)))
}

/// Whether a block of samples holds the expected tones and little else, and
/// what was measured
pub fn block(samples: &[f64], rate: u32, tones: &[Tone]) -> (bool, String) {
    let count = samples.len() as f64;
    let mean_square = samples.iter().map(|x| x * x).sum::<f64>() / count;
    let (mut ok, mut energy, mut notes) = (true, 0.0, Vec::new());
    for (freq, expected) in tones {
        // Goertzel's algorithm: the amplitude at one frequency
        let k = 2.0 * (2.0 * PI * freq / f64::from(rate)).cos();
        let (mut s1, mut s2) = (0.0, 0.0);
        for x in samples {
            (s1, s2) = (x + k * s1 - s2, s1);
        }
        let amplitude = 2.0 * f64::max(s1 * s1 + s2 * s2 - k * s1 * s2, 0.0).sqrt() / count;
        ok &= (amplitude - expected).abs() < AMPLITUDE_TOLERANCE;
        energy += amplitude * amplitude / 2.0;
        notes.push(format!("{freq:.0} Hz amp {amplitude:.3}"));
    }
    let share = if mean_square > 0.0 { energy / mean_square } else { 0.0 };
    (ok && share > MIN_SHARE, format!("{} ({:.1}%)", notes.join(", "), 100.0 * share))
}

/// Every channel's tones in the same block
fn blocks(sound: &Sound, tones: &[&[Tone]], start: usize, count: usize) -> (bool, String) {
    let checked = sound.channels.iter().zip(tones);
    let results: Vec<_> = checked.map(|(xs, tones)| block(&xs[start..start + count], sound.rate, tones)).collect();
    let notes: Vec<_> = results.iter().map(|r| r.1.as_str()).collect();
    (results.iter().all(|r| r.0), notes.join(", "))
}

fn too_short(sound: &Sound, tones: &[&[Tone]]) -> bool {
    sound.channels.len() != tones.len() || sound.length() < sound.rate as usize
}

fn one_each(tones: &[Tone; 2]) -> Tones<'_> {
    tones.each_ref().map(std::slice::from_ref)
}

/// The tone in the middle half second of a stream
pub fn check_middle(sound: &Sound, tones: &[Tone; 2]) -> (bool, String) {
    let tones = one_each(tones);
    if too_short(sound, &tones) {
        return (false, format!("expected >= 1 s of stereo audio, got {} ch", sound.channels.len()));
    }
    let rate = sound.rate as usize;
    blocks(sound, &tones, sound.length() / 2 - rate / 4, rate / 2)
}

/// The tone in a whole stream, but for a short gap at its start and one of
/// at most `max_end_gap` seconds at its end. Any other block without the
/// tone fails: silence, a lost or a doubled packet
pub fn check_stream(sound: &Sound, tones: &[Tone; 2], max_end_gap: f64) -> (bool, String) {
    check_stream_of(sound, &one_each(tones), [MAX_START_GAP_S, max_end_gap])
}

/// The same with any number of channels and of tones in each, and gaps of at
/// most this many seconds at the start and the end
pub fn check_stream_of(sound: &Sound, tones: &[&[Tone]], [max_start_gap, max_end_gap]: [f64; 2]) -> (bool, String) {
    let n = (f64::from(sound.rate) * BLOCK_S) as usize;
    let seconds = |count: usize| count as f64 * BLOCK_S;
    if too_short(sound, tones) {
        let length = sound.length() as f64 / f64::from(sound.rate);
        let (expected, count) = (tones.len(), sound.channels.len());
        return (false, format!("expected >= 1 s of audio with {expected} ch, got {count} ch, {length:.2} s"));
    }
    let results: Vec<_> = (0..sound.length() / n).map(|b| blocks(sound, tones, b * n, n)).collect();
    let good = |r: &&(bool, String)| r.0;
    let (Some(first), Some(last)) = (results.iter().position(|r| r.0), results.iter().rposition(|r| r.0)) else {
        return (
            false,
            format!("no {:.0} ms block with the tone in {:.1} s", BLOCK_S * 1000.0, seconds(results.len())),
        );
    };
    let (start_gap, end_gap) = (seconds(first), seconds(results.len() - 1 - last));
    let mut said = Vec::new();
    if start_gap > max_start_gap + 1e-9 {
        said.push(format!("tone only from {start_gap:.1} s (at most {max_start_gap} s expected)"));
    }
    if end_gap > max_end_gap + 1e-9 {
        said.push(format!("no tone in the last {end_gap:.1} s (at most {max_end_gap} s expected)"));
    }
    let mut bad = (first..last).filter(|&b| !results[b].0).peekable();
    if let Some(&b) = bad.peek() {
        let count = bad.count();
        let notes = &results[b].1;
        said.push(format!("{count} block(s) without the tone after it started, first at {:.1} s: {notes}", seconds(b)));
    }
    let ok = said.is_empty();
    // A block of the middle stands for all
    let typical = results[results.len() / 2..].iter().find(good).unwrap_or(&results[first]);
    said.push(format!(
        "{}; {:.1} s checked, gaps {start_gap:.1} s at the start, {end_gap:.1} s at the end",
        typical.1,
        seconds(results.len())
    ));
    (ok, said.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    fn tone(freq: f64, amplitude: f64, seconds: f64) -> Vec<f64> {
        let step = 2.0 * PI * freq / f64::from(RATE);
        (0..(seconds * f64::from(RATE)) as usize).map(|i| amplitude * (step * i as f64).sin()).collect()
    }

    fn sound(left: Vec<f64>, right: Vec<f64>) -> Sound {
        Sound { rate: RATE, channels: vec![left, right] }
    }

    fn test_tone(seconds: f64) -> Sound {
        sound(tone(1000.0, 0.5, seconds), tone(1500.0, 0.5, seconds))
    }

    #[test]
    fn the_test_tone_passes() {
        let (ok, notes) = check_middle(&test_tone(2.0), &TEST_TONE);
        assert!(ok, "{notes}");
        assert_eq!(notes, "1000 Hz amp 0.500 (100.0%), 1500 Hz amp 0.500 (100.0%)");
        let (ok, notes) = check_stream(&test_tone(2.0), &TEST_TONE, 0.3);
        assert!(ok, "{notes}");
    }

    #[test]
    fn another_frequency_level_or_channel_order_fails() {
        let wrong = [
            sound(tone(1000.0, 0.5, 2.0), tone(1600.0, 0.5, 2.0)),
            sound(tone(1000.0, 0.44, 2.0), tone(1500.0, 0.5, 2.0)),
            sound(tone(1500.0, 0.5, 2.0), tone(1000.0, 0.5, 2.0)),
            sound(vec![0.0; 96000], vec![0.0; 96000]),
        ];
        for w in &wrong {
            assert!(!check_middle(w, &TEST_TONE).0);
            assert!(!check_stream(w, &TEST_TONE, 0.3).0);
        }
        assert!(!check_middle(&test_tone(0.9), &TEST_TONE).0, "too short");
        assert!(!check_middle(&Sound { rate: RATE, channels: vec![tone(1000.0, 0.5, 2.0)] }, &TEST_TONE).0);
    }

    #[test]
    fn a_noisy_tone_fails_by_its_share_of_the_energy() {
        let mut noisy = test_tone(2.0);
        for (x, other) in noisy.channels[0].iter_mut().zip(tone(3000.0, 0.15, 2.0)) {
            *x += other;
        }
        let (ok, notes) = check_middle(&noisy, &TEST_TONE);
        assert!(!ok && notes.contains("1000 Hz amp 0.500 (91.7%)"), "{notes}");
    }

    /// What a check of the middle alone would not see
    #[test]
    fn a_gap_anywhere_but_at_the_ends_fails() {
        let silent = |from: f64, to: f64| {
            let mut s = test_tone(3.0);
            for c in &mut s.channels {
                c[(from * 48000.0) as usize..(to * 48000.0) as usize].fill(0.0);
            }
            check_stream(&s, &TEST_TONE, 0.6)
        };
        assert!(silent(0.0, 0.3).0);
        assert!(silent(2.4, 3.0).0);
        let (ok, notes) = silent(0.0, 0.4);
        assert!(!ok && notes.starts_with("tone only from 0.4 s (at most 0.3 s expected)"), "{notes}");
        let (ok, notes) = silent(2.3, 3.0);
        assert!(!ok && notes.starts_with("no tone in the last 0.7 s (at most 0.6 s expected)"), "{notes}");
        let (ok, notes) = silent(0.55, 0.57);
        assert!(!ok && notes.starts_with("1 block(s) without the tone after it started, first at 0.5 s"), "{notes}");
    }

    #[test]
    fn the_equalizer_shapes_the_expected_tone() {
        let close = |got: [Tone; 2], left: f64, right: f64| {
            assert!((got[0].1 - left).abs() < 1e-6 && (got[1].1 - right).abs() < 1e-6, "{got:?}");
        };
        close(eq_tones(&[(1500.0, -6.0, 2.0)], 48000.0), 0.41493007, 0.25059362);
        close(eq_tones(&[(1000.0, 6.0, 4.0)], 44100.0), 0.5, 0.26606791);
    }
}
