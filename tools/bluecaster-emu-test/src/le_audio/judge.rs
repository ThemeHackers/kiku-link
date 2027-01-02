//! What must be true of every LE Audio stream: the decoder finds the same
//! audio on both sides, and BlueCaster kept its pace.

use std::path::{Path, PathBuf};

use super::devices::Device;
use super::{LeAudioCase, Left, Special};
use crate::process::{Command, Exit};
use crate::report::{self, Report};
use crate::stage::{Outcome, Stage};
use crate::{regex, tone, wav};

/// Silence at the end of a stream: the tone stops first
const END_GAP_S: f64 = 0.3;
/// SDUs a stream may lose with its link
const LOST_WITH_LINK: u64 = 8;
/// SDUs of a stream that BlueCaster may give up as too late
const GIVEN_UP: u32 = 2;

/// A report of `bluecaster_decode --le-audio`, summed over its streams
#[derive(Debug, Default, PartialEq)]
pub struct Decoded {
    pub text: String,
    pub config: String,
    pub packets: u64,
    pub frames: u64,
    pub audio_s: f64,
    /// One for each stream
    pub wavs: Vec<PathBuf>,
}

fn read(text: &str) -> (Report, Decoded) {
    let all = |pattern: &str| regex(pattern).captures_iter(text).map(|c| c[1].to_string()).collect::<Vec<_>>();
    let sum = |pattern: &str| all(pattern).iter().filter_map(|n| n.parse::<f64>().ok()).sum::<f64>();
    let report = report::parse(text);
    let decoded = Decoded {
        text: text.to_string(),
        config: report.config.clone().unwrap_or_default(),
        packets: report.each_packets.iter().sum(),
        frames: sum(r"Frames\s+: (\d+)") as u64,
        audio_s: sum(r"Audio\s+: ([\d.]+) s"),
        wavs: all(r"(?m)WAV\s+: (.*)$").into_iter().map(PathBuf::from).collect(),
    };
    (report, decoded)
}

/// Decodes the captures of one side, and judges it on its own
pub fn decode(
    stage: &Stage,
    case: &LeAudioCase,
    side: &str,
    captures: &[PathBuf],
    failures: &mut Vec<String>,
) -> Option<Decoded> {
    if let Some(missing) = captures.iter().find(|c| !c.exists()) {
        failures.push(format!("{side}: no capture {}", missing.display()));
        return None;
    }
    let mut command = Command::new(&stage.options.decoder)
        .args(["--le-audio"])
        .args(captures)
        .args(["-o"])
        .args([stage.out.join(side)]);
    if side == "received" {
        command = command.args(["--received"]);
    }
    let text = stage.programs.output(&command).map_err(|e| failures.push(e)).ok()?;
    if let Err(e) = std::fs::write(stage.out.join(format!("{side}_report.txt")), &text) {
        failures.push(format!("{side}_report.txt: {e}"));
    }
    let (report, decoded) = read(&text);
    failures.extend(judge_side(case, &report).into_iter().map(|f| format!("{side}: {f}")));
    Some(decoded)
}

fn judge_side(case: &LeAudioCase, report: &Report) -> Vec<String> {
    let mut failures = Vec::new();
    if report.streams != case.streams {
        failures.push(format!("{} streams (expected {})", report.streams, case.streams));
    }
    let config = report.config.as_deref().unwrap_or_default();
    // From its start
    if !regex(&format!("^(?:{})", case.config)).is_match(config) {
        failures.push(format!("configuration \"{config}\""));
    }
    if !report.result_ok {
        match &report.problems[..] {
            [] => failures.push("bluecaster_decode reported problems".into()),
            problems => failures.extend_from_slice(problems),
        }
    }
    failures
}

/// A case in which BlueCaster must not stream
pub fn refused(exit: Exit, error: &str, log: &str) -> Vec<String> {
    let mut failures = Vec::new();
    if !matches!(exit, Exit::Code(Some(code)) if code != 0) {
        failures.push(format!("BlueCaster exited with {exit}, expected an error exit"));
    }
    if !regex(error).is_match(log) {
        failures.push(format!("no error matching \"{error}\" in bluecaster.log"));
    }
    if log.contains("Streaming LE Audio:") {
        failures.push("BlueCaster streamed although it should have refused".into());
    }
    failures
}

/// What BlueCaster says of a stream when it ends, in sets of SDUs: one for
/// each isochronous stream
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Stopped {
    sets: u32,
    silence: u32,
    underruns: u32,
    /// Of these, those as the tone stopped
    at_end: u32,
}

fn stopped(log: &str, frame_s: f64) -> Vec<Stopped> {
    let dry = regex(r"LE Audio: no audio for SDU set (\d+)");
    let stop = regex(r"LE Audio: stopped sending: (\d+) SDU sets .*?(\d+) silence, (\d+) underruns");
    let number = |text: &str| text.parse::<u32>().unwrap_or(u32::MAX);
    let (mut streams, mut warned, mut last) = (Vec::new(), Vec::new(), Vec::new());
    for line in log.lines() {
        if let Some(c) = dry.captures(line) {
            warned.push(number(&c[1]));
        }
        if let Some(c) = stop.captures(line) {
            let [sets, silence, underruns] = c.extract().1.map(number);
            streams.push(Stopped { sets, silence, underruns, at_end: 0 });
            last = std::mem::take(&mut warned);
        }
    }
    if let Some(stream) = streams.last_mut() {
        let end = f64::from(stream.sets) - END_GAP_S / frame_s;
        stream.at_end = last.iter().filter(|&&set| f64::from(set) >= end).count() as u32;
    }
    streams
}

fn same(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// The two sides, and what BlueCaster and the virtual adapter say
pub fn judge(
    case: &LeAudioCase,
    seconds: u32,
    left: &Left,
    sent: Option<&Decoded>,
    received: Option<&Decoded>,
) -> Outcome {
    let mut outcome = Outcome::default();
    let failures = &mut outcome.failures;
    let mut detail = Vec::new();
    if let (Some(sent), Some(received)) = (sent, received) {
        let lost = sent.packets.checked_sub(received.packets);
        let matching = if case.lossy {
            lost.is_some_and(|n| n <= LOST_WITH_LINK * case.streams as u64)
        } else {
            (sent.packets, sent.frames) == (received.packets, received.frames)
        };
        if !matching {
            let Decoded { packets, frames, .. } = received;
            failures
                .push(format!("sent {} SDUs / {} frames, received {packets} / {frames}", sent.packets, sent.frames));
        }
        let Decoded { config, packets, frames, audio_s, .. } = sent;
        detail.push(format!("{config}: {packets} SDUs, {frames} LC3 frames, {audio_s:.3} s"));
        if sent.wavs.len() != received.wavs.len() || received.wavs.is_empty() {
            failures.push(format!("decoded WAVs: {} sent, {} received", sent.wavs.len(), received.wavs.len()));
        } else {
            if !case.lossy && !sent.wavs.iter().zip(&received.wavs).all(|(a, b)| same(a, b)) {
                failures.push("decoded audio differs between sent and received side".into());
            }
            detail.extend(judge_tones(case, &received.wavs, failures));
        }
    }
    failures.extend(left.late.failures());
    let config = sent.map(|s| s.config.as_str()).unwrap_or_default();
    detail.extend(judge_pace(case, seconds, &left.bluecaster, config, failures));
    judge_log(case, &left.bluecaster, failures);
    outcome.detail = detail.join(" | ");
    outcome
}

/// The tone in every stream, those set up again after a lost link too
fn judge_tones(case: &LeAudioCase, wavs: &[PathBuf], failures: &mut Vec<String>) -> Vec<String> {
    let Some(tones) = &case.tones else { return Vec::new() };
    let mut details = Vec::new();
    for (i, path) in wavs.iter().enumerate() {
        let label = if wavs.len() > 1 { format!("stream {}: ", i + 1) } else { String::new() };
        let end_gap = if i + 1 < wavs.len() { END_GAP_S + case.plays_on } else { END_GAP_S };
        let (ok, notes) = wav::read(path)
            .map_or_else(|e| (false, e), |s| tone::check_stream_of(&s, tones, [case.start_gap, end_gap]));
        if !ok {
            failures.push(format!("{label}test tone: {notes}"));
        }
        details.push(format!("{label}{notes}"));
    }
    details
}

/// BlueCaster never ran out of audio, and sent enough of it
fn judge_pace(case: &LeAudioCase, seconds: u32, log: &str, config: &str, failures: &mut Vec<String>) -> Option<String> {
    let duration = regex(r" ([\d.]+) ms ").captures(config).and_then(|c| c[1].parse::<f64>().ok());
    let frame_s = duration.unwrap_or(10.0) / 1000.0;
    let streams = stopped(log, frame_s);
    if streams.is_empty() {
        failures.push("no \"LE Audio: stopped sending\" statistics in bluecaster.log".into());
        return None;
    }
    let sum = |of: fn(&Stopped) -> u32| streams.iter().map(of).sum::<u32>();
    let [sets, silence, underruns, at_end] =
        [sum(|s| s.sets), sum(|s| s.silence), sum(|s| s.underruns), sum(|s| s.at_end)];
    if underruns > at_end {
        failures.push(format!("{} underrun(s) (BlueCaster sent silence while streaming)", underruns - at_end));
    }
    let audio_s = f64::from(sets.saturating_sub(silence)) * frame_s;
    let least = case.least_audio.unwrap_or(if case.lossy { 0.6 } else { 0.9 });
    if audio_s < least * f64::from(seconds) {
        failures.push(format!("only {audio_s:.2} s of audio (without silence) for --duration {seconds}"));
    }
    Some(format!("{silence} silence sets, {underruns} underruns ({at_end} as the tone stopped)"))
}

/// The steps of every stream that ended in order
fn judge_log(case: &LeAudioCase, log: &str, failures: &mut Vec<String>) {
    // Its service for calls is there for every device
    let calls = "LE Audio: CCP: GTBS handles";
    // The app's session has other lines than the command line's flow, and
    // no statistics
    let app = case.args.contains(&"--le-app");
    let streaming = if app { "LE Audio streaming:" } else { "Streaming LE Audio:" };
    for step in [streaming, "unicast: Disable", "unicast: Release", "CIG 1 removed", calls] {
        if !log.contains(step) {
            failures.push(format!("bluecaster.log: no \"{step}\""));
        }
    }
    if !app && !regex(r"LE Audio: \d+ SDU sets sent .*?\d+ underruns").is_match(log) {
        failures.push("no LE Audio statistics line".into());
    }
    if case.lossy {
        if !log.contains("LE Audio stream restored") {
            failures.push("the stream was not set up again after the link loss".into());
        }
        return;
    }
    for timeout in ["Disable timed out", "Release timed out", "CIG removal timed out"] {
        if log.contains(timeout) {
            failures.push(format!("teardown: {timeout}"));
        }
    }
    let counters = sent_by_stream(log);
    if counters.is_empty() {
        failures.push("no per-CIS counters (\"LE Audio: CIS 0x...: N SDUs sent\") in bluecaster.log".into());
    }
    // One whose buffers never come back gives up nearly all of them
    let stalls = case.special.contains(&Special::Stalled);
    for (handle, _, late) in counters.iter().filter(|(_, _, late)| *late > GIVEN_UP && !stalls) {
        failures.push(format!("CIS 0x{handle}: {late} SDUs dropped as late"));
    }
}

/// BlueCaster's counters of each isochronous stream: its handle, the SDUs
/// sent, and those it gave up as too late
pub fn sent_by_stream(log: &str) -> Vec<(String, u32, u32)> {
    let line = regex(r"LE Audio: CIS 0x([0-9A-F]+): (\d+) SDUs sent, \d+ completed, (\d+) late");
    let number = |text: &str| text.parse().unwrap_or(u32::MAX);
    line.captures_iter(log).map(|c| (c[1].to_string(), number(&c[2]), number(&c[3]))).collect()
}

/// Each stream carries the channels that its device said it plays
pub fn locations(received: &Decoded, devices: &[Device]) -> Vec<String> {
    let line =
        regex(r"(?m)^  CIS 0x([0-9A-F]+) +: ASE (\d+) on ACL 0x[0-9A-F]+, location\(s\) (\S+), .*, capture (\d+)$");
    let mut failures = Vec::new();
    let mut found = false;
    for c in line.captures_iter(&received.text) {
        found = true;
        let [handle, endpoint, given, capture] = c.extract().1;
        let hex = |text: &str| u32::from_str_radix(text.trim_start_matches("0x"), 16).unwrap_or(u32::MAX);
        let allocation = if given == "mono" { 0 } else { given.split(',').map(hex).fold(0, |all, one| all | one) };
        let device = capture.parse::<usize>().ok().and_then(|n| devices.get(n.checked_sub(1)?));
        let Some(Device { address, locations, .. }) = device else {
            failures.push(format!("CIS 0x{handle}: capture {capture} of no device"));
            continue;
        };
        let fits = if *locations == 0 { allocation == 0 } else { allocation != 0 && allocation & !locations == 0 };
        if !fits {
            failures.push(format!(
                "{address}, with the locations 0x{locations:x}: ASE {endpoint} got 0x{allocation:x} (CIS 0x{handle})"
            ));
        }
    }
    if !found {
        failures.push("no CIS lines (with their capture) in the received report".into());
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::super::{Late, Layout, STEREO};
    use super::*;

    const CASE: LeAudioCase = LeAudioCase {
        layout: Layout::Stereo,
        config: "LC3 48000 Hz 10 ms",
        tones: Some(STEREO),
        sink: &[],
        args: &[],
        start_gap: tone::MAX_START_GAP_S,
        streams: 1,
        lossy: false,
        seconds: None,
        least_audio: None,
        error: None,
        bond_first: false,
        first_only: false,
        plays_on: 0.0,
        microphone: None,
        special: &[],
        client: None,
    };
    const LOG: &str = "\
LE Audio: CCP: GTBS handles 0x1-0x9
Streaming LE Audio: x
LE Audio: no audio for SDU set 480
unicast: Disable
LE Audio: stopped sending: 500 SDU sets (5 s), 10 silence, 1 underruns
LE Audio: CIS 0x60: 500 SDUs sent, 500 completed, 0 late
LE Audio: 500 SDU sets sent (5 s), 1 underruns
unicast: Release
CIG 1 removed
";

    fn left(log: &str) -> Left {
        Left { bluecaster: log.into(), sinks: Vec::new(), addresses: Vec::new(), late: Late::default() }
    }

    fn judged(case: &LeAudioCase, log: &str) -> Vec<String> {
        judge(case, 5, &left(log), None, None).failures
    }

    #[test]
    fn a_log_with_something_wrong_fails() {
        assert_eq!(judged(&CASE, LOG), Vec::<String>::new());
        for (from, to, why) in [
            ("set 480", "set 400", "1 underrun(s)"),
            ("10 silence", "60 silence", "only 4.40 s of audio"),
            ("0 late", "3 late", "CIS 0x60: 3 SDUs dropped as late"),
            ("unicast: Release", "Release timed out", "bluecaster.log: no \"unicast: Release\""),
            ("CIG 1", "CIG 2", "bluecaster.log: no \"CIG 1 removed\""),
            ("GTBS", "", "bluecaster.log: no \"LE Audio: CCP: GTBS handles\""),
            ("stopped sending", "went on", "no \"LE Audio: stopped sending\""),
            ("sets sent", "sets", "no LE Audio statistics line"),
            ("CIS 0x60", "", "no per-CIS counters"),
        ] {
            let failures = judged(&CASE, &LOG.replace(from, to));
            assert!(failures.first().is_some_and(|f| f.starts_with(why)), "{to}: {failures:?}");
        }
        let lossy = LeAudioCase { lossy: true, ..CASE };
        assert_eq!(judged(&lossy, LOG), ["the stream was not set up again after the link loss"]);
    }

    #[test]
    fn late_sdus_fail_on_their_own() {
        let mut late = Late::default();
        late.add(0x60, 0.0051);
        let failures = judge(&CASE, 5, &Left { late, ..left(LOG) }, None, None).failures;
        assert!(failures.len() == 1 && failures[0].starts_with("stream 0x60: 1 SDU(s)"), "{failures:?}");
    }

    #[test]
    fn the_sides_have_to_match() {
        let sent = Decoded { packets: 500, frames: 1000, ..Decoded::default() };
        let compare = |case: &LeAudioCase, packets| {
            let received = Decoded { packets, frames: 1000, ..Decoded::default() };
            judge(case, 5, &left(LOG), Some(&sent), Some(&received)).failures
        };
        // There is no audio here
        let none = "decoded WAVs: 0 sent, 0 received";
        assert_eq!(compare(&CASE, 500), [none]);
        assert_eq!(compare(&CASE, 499), ["sent 500 SDUs / 1000 frames, received 499 / 1000", none]);
        let lossy = LeAudioCase { lossy: true, ..CASE };
        for (packets, count) in [(492, 2), (491, 3), (501, 3)] {
            assert_eq!(compare(&lossy, packets).len(), count, "{packets}");
        }
    }

    #[test]
    fn streams_carry_the_channels_of_their_device() {
        let devices = |locations: u32| [Device { address: "00:A2:D0:00:00:12", locations, args: Vec::new() }];
        let text = "  CIS 0x0060      : ASE 1 on ACL 0x0040, location(s) 0x1,0x2, 155 octets, capture 1\n";
        let received = |text: &str| Decoded { text: text.into(), ..Decoded::default() };
        assert_eq!(locations(&received(text), &devices(3)), Vec::<String>::new());
        assert_eq!(locations(&received(text), &devices(1)).len(), 1);
        assert_eq!(locations(&received(text), &devices(0)).len(), 1);
        assert_eq!(locations(&received(&text.replace("0x1,0x2", "mono")), &devices(0)), Vec::<String>::new());
        assert_eq!(locations(&received(&text.replace("0x1,0x2", "mono")), &devices(1)).len(), 1);
        assert_eq!(locations(&received(&text.replace("capture 1", "capture 2")), &devices(3)).len(), 1);
        assert_eq!(locations(&received(""), &devices(3)).len(), 1);
    }

    #[test]
    fn a_refusal_needs_its_error_and_no_stream() {
        assert_eq!(refused(Exit::Code(Some(1)), "no ISO", "it has no ISO"), Vec::<String>::new());
        assert_eq!(refused(Exit::Code(Some(0)), "no ISO", "Streaming LE Audio: x").len(), 3);
    }
}
