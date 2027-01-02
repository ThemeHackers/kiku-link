//! Looks at the course of a decoded stream: when the test tone starts, where
//! it is missing, whether it clicks.

use std::ops::Range;

use crate::tone::{TEST_TONE, block};
use crate::wav::Sound;

const BLOCK_S: f64 = 0.1;
/// Quieter is silence
const SILENT: f64 = 0.05;

/// The blocks of 100 ms: whether the test tone is on both channels
fn blocks(sound: &Sound) -> Vec<bool> {
    let n = (f64::from(sound.rate) * BLOCK_S) as usize;
    let has_tone = |b: usize| {
        let mut channels = sound.channels.iter().zip(TEST_TONE);
        channels.all(|(xs, tone)| block(&xs[b * n..(b + 1) * n], sound.rate, &[tone]).0)
    };
    (0..sound.length() / n.max(1)).map(has_tone).collect()
}

/// The tone in every block from the first one with it to the last one, over
/// at least the time it was sent less a second: the start waits for a buffer,
/// and the end may lose the last packets. What is wrong, and what was heard
pub fn while_sent(sound: &Sound, seconds: f64) -> (Vec<String>, String) {
    if sound.channels.len() != 2 {
        return (vec!["not a stereo WAV".into()], String::new());
    }
    let (rate, blocks) = (sound.rate, blocks(sound));
    let (Some(first), Some(last)) = (blocks.iter().position(|b| *b), blocks.iter().rposition(|b| *b)) else {
        let length = blocks.len() as f64 * BLOCK_S;
        return (vec!["no 100 ms block with the tone".into()], format!("{rate} Hz, {length:.1} s"));
    };
    let span = (last - first + 1) as f64 * BLOCK_S;
    let missing = blocks[first..last].iter().filter(|b| !**b).count();
    let start = first as f64 * BLOCK_S;
    let notes = format!("{rate} Hz, tone from {start:.1} s for {span:.1} s, {missing} block(s) without it in between");
    let mut failures = Vec::new();
    if missing > 0 {
        failures.push(format!("{missing} 100 ms block(s) without the tone while it was sent"));
    }
    if span < seconds - 1.0 {
        failures.push(format!("the tone for {span:.1} s, sent for {seconds:.1} s"));
    }
    (failures, notes)
}

/// The stretches with the tone: start and length, in seconds
pub fn stretches(sound: &Sound) -> Vec<(f64, f64)> {
    let (mut found, mut at) = (Vec::new(), 0);
    for run in blocks(sound).chunk_by(|a, b| a == b) {
        if run[0] {
            found.push((at as f64 * BLOCK_S, run.len() as f64 * BLOCK_S));
        }
        at += run.len();
    }
    found
}

/// The number of silent samples before the tone starts, on the left
pub fn onset(sound: &Sound) -> Option<usize> {
    sound.channels.first()?.iter().position(|x| x.abs() > SILENT)
}

/// The longest silence between the start of the tone and its end, in samples
pub fn longest_pause(sound: &Sound) -> Range<usize> {
    let Some(left) = sound.channels.first() else { return 0..0 };
    let loud = |x: &f64| x.abs() > SILENT;
    let (Some(first), Some(last)) = (left.iter().position(loud), left.iter().rposition(loud)) else { return 0..0 };
    let mut at = first;
    let runs = left[first..last].chunk_by(|a, b| loud(a) == loud(b)).map(|run| {
        at += run.len();
        (at - run.len()..at, loud(&run[0]))
    });
    runs.filter(|(_, loud)| !loud).map(|(run, _)| run).max_by_key(Range::len).unwrap_or(0..0)
}

/// Jumps in what was played
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Clicks {
    pub count: usize,
    /// Those beside a silence: where the playout ran dry, and not of its
    /// correction
    pub at_silences: usize,
    /// The largest curvature away from silences
    pub worst: f64,
    pub checked_s: f64,
}

/// |x[n+1] - 2 x[n] + x[n-1]| above which a sample is a click: that of the
/// 1.5 kHz tone is 0.019, that of a dropped or repeated sample about 0.1
pub const CLICK: f64 = 0.05;

/// Over the part that sounds, but for 0.3 s at its start and end
pub fn clicks(sound: &Sound) -> Clicks {
    const EDGE_S: f64 = 0.3;
    /// Clicks this close to a silence belong to it
    const MARGIN_S: f64 = 0.5;
    let samples = |s: f64| (s * f64::from(sound.rate)) as usize;
    let sounds = |x: &f64| x.abs() > 0.01;
    let Some(left) = sound.channels.first() else { return Clicks::default() };
    let (Some(first), Some(last)) = (left.iter().position(sounds), left.iter().rposition(sounds)) else {
        return Clicks::default();
    };
    let (first, last) = (first + samples(EDGE_S), last.saturating_sub(samples(EDGE_S)));
    if first + 2 >= last {
        return Clicks::default();
    }
    let (mut silences, mut at) = (Vec::new(), first);
    for run in left[first..last].chunk_by(|a, b| (*a == 0.0) == (*b == 0.0)) {
        if run[0] == 0.0 && run.len() > samples(0.001) {
            silences.push(at.saturating_sub(samples(MARGIN_S))..at + run.len() + samples(MARGIN_S));
        }
        at += run.len();
    }
    let mut found = Clicks { checked_s: (last - first) as f64 / f64::from(sound.rate), ..Clicks::default() };
    for channel in &sound.channels {
        for (i, near) in channel[first..last].windows(3).enumerate() {
            let curve = (near[2] - 2.0 * near[1] + near[0]).abs();
            let at_silence = silences.iter().any(|s| s.contains(&(first + i + 1)));
            if !at_silence {
                found.worst = found.worst.max(curve);
            }
            if curve > CLICK {
                *(if at_silence { &mut found.at_silences } else { &mut found.count }) += 1;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;

    const RATE: u32 = 48000;

    /// The test tone where `on` says so, by seconds
    fn sound(seconds: f64, on: impl Fn(f64) -> bool) -> Sound {
        let sample = |hz: f64, i: usize| {
            let t = i as f64 / f64::from(RATE);
            if on(t) { 0.5 * (2.0 * PI * hz * t).sin() } else { 0.0 }
        };
        let count = (seconds * f64::from(RATE)) as usize;
        let channel = |hz| (0..count).map(|i| sample(hz, i)).collect();
        Sound { rate: RATE, channels: vec![channel(1000.0), channel(1500.0)] }
    }

    #[test]
    fn a_tone_with_a_hole_or_too_short_fails() {
        let whole = sound(5.0, |t| (1.0..4.5).contains(&t));
        assert_eq!(while_sent(&whole, 4.4).0, Vec::<String>::new());
        assert_eq!(while_sent(&whole, 4.6).0, ["the tone for 3.5 s, sent for 4.6 s"]);
        let hole = sound(5.0, |t| (1.0..4.5).contains(&t) && !(2.0..2.2).contains(&t));
        assert_eq!(while_sent(&hole, 4.0).0, ["2 100 ms block(s) without the tone while it was sent"]);
        assert_eq!(while_sent(&sound(2.0, |_| false), 1.0).0, ["no 100 ms block with the tone"]);
        let found = stretches(&hole);
        let near = |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 1e-9 && (b - d).abs() < 1e-9;
        assert!(found.len() == 2 && near(found[0], (1.0, 1.0)) && near(found[1], (2.2, 2.3)), "{found:?}");
    }

    #[test]
    fn silence_is_measured() {
        let late = sound(2.0, |t| t >= 0.1 && !(1.0..1.1).contains(&t));
        let onset = onset(&late).expect("a tone") as f64 / f64::from(RATE);
        assert!((onset - 0.1).abs() < 0.001, "{onset}");
        assert!(longest_pause(&late).len().abs_diff(RATE as usize / 10) < RATE as usize / 1000);
        assert!(longest_pause(&sound(1.0, |_| true)).len() < RATE as usize / 1000);
        assert_eq!(longest_pause(&sound(1.0, |_| false)), 0..0);
    }

    #[test]
    fn a_dropped_sample_clicks() {
        let good = sound(3.0, |_| true);
        let found = clicks(&good);
        assert_eq!((found.count, found.at_silences), (0, 0));
        assert!(found.worst < 0.02 && (found.checked_s - 2.4).abs() < 0.01, "{found:?}");
        let mut bad = good.clone();
        for channel in &mut bad.channels {
            // Near a zero crossing, where a missing sample shows
            channel.remove(48000 + 48);
        }
        assert!(clicks(&bad).count > 0);
        let dry = sound(3.0, |t| !(1.5012..1.7).contains(&t));
        let found = clicks(&dry);
        assert!(found.count == 0 && found.at_silences > 0, "{found:?}");
    }
}
