//! The sound a receiver got: `bluecaster_decode --broadcast` decodes its
//! capture, and every stream must have its part of the test tone.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{AuracastCase, NAME};
use crate::process::Command;
use crate::stage::{Outcome, Stage};
use crate::tone::{self, Tone};
use crate::{regex, wav};

/// The tone may be there from the first SDU on (the receiver came later), or
/// after the silence BlueCaster starts with
const START_GAP_S: f64 = tone::MAX_START_GAP_S;
/// It stops before the broadcast
const END_GAP_S: f64 = 0.3;

/// The most a subwoofer may have of the test tone (its RMS): the crossover is
/// far below 1000 Hz
const MAX_SUBWOOFER: f64 = 0.005;

/// The tones in a part of the test tone ([`super::Stream`]), none for a
/// subwoofer
fn tones(part: &str) -> &'static [Tone] {
    match part {
        "L" => &[(1000.0, 0.5)],
        "R" => &[(1500.0, 0.5)],
        "M" | "C" => &[(1000.0, 0.25), (1500.0, 0.25)],
        _ => &[],
    }
}

/// What the decoder says of a capture
#[derive(Debug, Default, PartialEq)]
struct Decoded {
    /// By number of the stream
    wavs: BTreeMap<u32, PathBuf>,
    problems: Vec<String>,
}

fn read(report: &str) -> Decoded {
    let (wav, problem) = (regex(r"(?m)^  BIS (\d+)\s+WAV\s+: (.*?)\r?$"), regex(r"(?m)^    - (.*?)\r?$"));
    let wavs = wav.captures_iter(report).filter_map(|c| Some((c[1].parse().ok()?, PathBuf::from(&c[2])))).collect();
    let mut problems: Vec<String> = problem.captures_iter(report).map(|c| c[1].to_string()).collect();
    if problems.is_empty() && !regex(r"(?m)^RESULT: OK").is_match(report) {
        problems.push("bluecaster_decode gave no result".into());
    }
    Decoded { wavs, problems }
}

fn decode(stage: &Stage, file: &str) -> Result<Decoded, String> {
    let command = Command::new(&stage.options.decoder)
        .args(["--broadcast", "--received"])
        .args([stage.out.join(format!("{file}.pklg"))])
        .args(["-o"])
        .args([stage.out.join(file)]);
    let report = stage.programs.output(&command)?;
    let path = stage.out.join(format!("{file}_report.txt"));
    std::fs::write(&path, &report).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(read(&report))
}

/// Whether a stream has its part, and what was measured
fn check(sound: &wav::Sound, part: &str) -> (bool, String) {
    let tones = tones(part);
    if !tones.is_empty() {
        return tone::check_stream_of(sound, &[tones], [START_GAP_S, END_GAP_S]);
    }
    let [samples] = &sound.channels[..] else { return (false, format!("{} channels", sound.channels.len())) };
    let seconds = samples.len() as f64 / f64::from(sound.rate);
    let rms = (samples.iter().map(|x| x * x).sum::<f64>() / samples.len().max(1) as f64).sqrt();
    (seconds >= 1.0 && rms <= MAX_SUBWOOFER, format!("{rms:.5} left of the tone; {seconds:.1} s checked"))
}

/// The streams `expected` (number and part) of one receiver; returns what was
/// measured
fn listen(stage: &Stage, file: &str, expected: &[(u32, &str)], failures: &mut Vec<String>) -> Vec<String> {
    let decoded = match decode(stage, file) {
        Ok(decoded) => decoded,
        Err(e) => {
            failures.push(e);
            return Vec::new();
        }
    };
    failures.extend(decoded.problems);
    if decoded.wavs.keys().ne(expected.iter().map(|(stream, _)| stream)) {
        failures.push(format!("the sound of BIS {:?}, expected {expected:?}", decoded.wavs.keys()));
    }
    let mut notes = Vec::new();
    for (stream, part) in expected {
        let Some(path) = decoded.wavs.get(stream) else { continue };
        let (ok, said) = wav::read(path).map_or_else(|e| (false, e), |sound| check(&sound, part));
        if !ok {
            failures.push(format!("BIS {stream} ({part}): test tone: {said}"));
        }
        notes.push(format!("BIS {stream} {part}: {said}"));
    }
    notes
}

/// The sound of every receiver of a case
pub fn judge(stage: &Stage, case: &AuracastCase, outcome: &mut Outcome) {
    let parts = |b: &super::Broadcast| (1..).zip(b.streams.iter().map(|(_, part)| *part)).collect::<Vec<_>>();
    let mut receivers: Vec<_> = (1..)
        .zip(case.broadcasts)
        .map(|(n, b)| (format!("sink{n}"), format!("receiver of \"{NAME}{}\"", b.suffix), parts(b)))
        .collect();
    receivers.extend((1..).zip(case.assisted).map(|(n, &stream)| {
        let part = case.broadcasts[0].streams[usize::from(stream) - 1].1;
        (format!("receiver{n}"), format!("assisted receiver {n}"), vec![(u32::from(stream), part)])
    }));
    for (file, who, expected) in receivers {
        let mut failures = Vec::new();
        let notes = listen(stage, &file, &expected, &mut failures);
        outcome.failures.extend(failures.into_iter().map(|f| format!("{who}: {f}")));
        outcome.detail += &notes.iter().map(|n| format!(" | {n}")).collect::<String>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_is_read() {
        let report = "  BIS 1  WAV    : C:\\out\\a b.bis1.lc3.wav\r\n  BIS 2  WAV    : x.wav\r\nRESULT: OK\r\n";
        let wavs = BTreeMap::from([(1, PathBuf::from("C:\\out\\a b.bis1.lc3.wav")), (2, PathBuf::from("x.wav"))]);
        assert_eq!(read(report), Decoded { wavs, problems: Vec::new() });
        assert_eq!(read("    - no BASE\nRESULT: 1 problem\n").problems, ["no BASE"]);
        assert_eq!(read("").problems.len(), 1);
    }

    #[test]
    fn each_part_has_its_own_tones() {
        let sound = |tones: &[Tone]| {
            let at = |i: usize| {
                tones.iter().map(|(hz, a)| a * (std::f64::consts::TAU * hz * i as f64 / 48000.0).sin()).sum()
            };
            wav::Sound { rate: 48000, channels: vec![(0..96000).map(at).collect()] }
        };
        for part in ["L", "R", "M", "C", "S", "SL", "SR"] {
            let (ok, said) = check(&sound(tones(part)), part);
            assert!(ok, "{part}: {said}");
        }
        for (has, part) in [("R", "L"), ("L", "R"), ("L", "M"), ("M", "L"), ("L", "SL"), ("S", "L")] {
            assert!(!check(&sound(tones(has)), part).0, "{has} for {part}");
        }
    }
}
