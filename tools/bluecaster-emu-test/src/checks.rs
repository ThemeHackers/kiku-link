//! The checks of a case that has ended.

use std::path::Path;

use crate::case::{Check, Count, LogCheck, StreamCheck};
use crate::process::{Command, Exit};
use crate::report::Report;
use crate::stage::{Outcome, Stage};
use crate::tone::{self, TEST_TONE};
use crate::{pairing, read_text, regex, report, wav};

/// The end of what the second of two cores plays may lack the tone: the last
/// packets and the codec's tail
const CORE_TO_CORE_END_GAP_S: f64 = 0.6;

/// What the headphones say of a codec with RTP headers
const ALL_IN_ORDER: &str = "0 lost, 0 late, 0 back in time, 0 broken";

/// Why a log is not as expected, or None
pub fn log(out: &Path, check: &LogCheck) -> Option<String> {
    let LogCheck { file, text, count } = *check;
    let found = read_text(&out.join(file)).matches(text).count();
    match count {
        Count::Present if found == 0 => Some(format!("{file}: \"{text}\" missing")),
        Count::Absent if found > 0 => Some(format!("{file}: \"{text}\" found")),
        Count::Times(n) if found != n => Some(format!("{file}: \"{text}\" {found} times, not {n}")),
        _ => None,
    }
}

/// Judges a case by its files. `exit`: how the last core ended
pub fn run(stage: &Stage, checks: &[Check], exit: Exit, outcome: &mut Outcome) {
    let out = &stage.out;
    for check in checks {
        match check {
            Check::Log(check) => outcome.failures.extend(log(out, check)),
            Check::Refused(pattern) => {
                outcome.failures.extend(refused(&read_text(&out.join("bluecaster.log")), pattern));
                outcome.detail = format!("exit {exit}");
            }
            Check::LeKeys => outcome.failures.extend(pairing::check_le_keys(out)),
            Check::LeSide { saved, look } => outcome.failures.extend(pairing::check_le_side(out, *saved, *look)),
            Check::Stream(check) => stream(stage, check, outcome),
            Check::CoreToCore { codec } => core_to_core(out, codec, outcome),
        }
    }
}

fn refused(log: &str, pattern: &str) -> Vec<String> {
    let mut failures = Vec::new();
    if !regex(pattern).is_match(log) {
        failures.push(format!("no line matching \"{pattern}\" in bluecaster.log"));
    }
    if log.contains("[Streaming]") {
        failures.push("BlueCaster streamed although the codec should have stopped it".to_string());
    }
    failures
}

fn or_none(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "None".to_string(), |v| v.to_string())
}

/// Decodes one side's capture and judges it on its own
fn side(stage: &Stage, check: &StreamCheck, side: &str, capture: &str, failures: &mut Vec<String>) -> Option<Report> {
    let capture = stage.out.join(capture);
    if !capture.exists() {
        failures.push(format!("{side}: no capture"));
        return None;
    }
    let mut command = Command::new(&stage.options.decoder).args([&capture]).args(["-o"]).args([stage.out.join(side)]);
    if side == "received" {
        command = command.args(["--received"]);
    }
    let text = match stage.programs.output(&command) {
        Ok(text) => text,
        Err(e) => {
            failures.push(e);
            return None;
        }
    };
    if let Err(e) = std::fs::write(stage.out.join(format!("{side}_report.txt")), &text) {
        failures.push(format!("{side}_report.txt: {e}"));
    }
    let report = report::parse(&text);
    failures.extend(judge(&report, check).into_iter().map(|f| format!("{side}: {f}")));
    Some(report)
}

fn judge(report: &Report, check: &StreamCheck) -> Vec<String> {
    let mut failures = Vec::new();
    if report.streams != check.streams {
        failures.push(format!("{} streams (expected {})", report.streams, check.streams));
    }
    let config = report.config.as_deref().unwrap_or_default();
    // From its start
    if !regex(&format!("^(?:{})", check.config)).is_match(config) {
        failures.push(format!("configuration \"{}\"", or_none(report.config.as_ref())));
    }
    if !report.result_ok {
        match &report.problems[..] {
            [] => failures.push("bluecaster_decode reported problems".to_string()),
            problems => failures.extend_from_slice(problems),
        }
    }
    failures
}

/// What the headphones counted, without the decoder: every packet of each
/// stream in the capture, and none lost or out of order
fn counted(log: &str, captured: &[u64]) -> Vec<String> {
    let ends = regex(r"(?m)^stream: ended, (\d+) packets, \d+ bytes(?:, (.*))?$");
    let ends: Vec<_> = ends.captures_iter(log).collect();
    let mut failures = Vec::new();
    let packets: Vec<u64> = ends.iter().filter_map(|c| c[1].parse().ok()).collect();
    if packets != captured {
        failures.push(format!("the headphones counted {packets:?} packets, their capture has {captured:?}"));
    }
    let wrong = ends.iter().filter_map(|c| c.get(2)).map(|m| m.as_str());
    failures.extend(wrong.filter(|w| *w != ALL_IN_ORDER).map(|w| format!("the headphones counted {w}")));
    failures
}

/// Both sides' captures: the expected configuration, nothing lost between
/// them, enough audio, and the test tone in it
fn stream(stage: &Stage, check: &StreamCheck, outcome: &mut Outcome) {
    let failures = &mut outcome.failures;
    let sent = side(stage, check, "sent", "bluecaster.pklg", failures);
    let received = side(stage, check, "received", "sink.pklg", failures);
    let (Some(sent), Some(received)) = (sent, received) else { return };
    if (sent.packets, sent.frames) != (received.packets, received.frames) {
        failures.push(format!(
            "sent {} packets / {} frames, received {} / {}",
            or_none(sent.packets),
            or_none(sent.frames),
            or_none(received.packets),
            or_none(received.frames)
        ));
    }
    if check.counted {
        failures.extend(counted(&read_text(&stage.out.join("sink.log")), &received.each_packets));
    }
    let duration = stage.options.duration;
    if sent.audio_s.unwrap_or(0.0) < 0.9 * f64::from(duration) - check.may_lose_s {
        failures.push(format!("only {} s of audio for --duration {duration}", or_none(sent.audio_s)));
    }
    let detail = &mut outcome.detail;
    let (packets, frames, audio) = (or_none(sent.packets), or_none(sent.frames), or_none(sent.audio_s));
    *detail = format!("{packets} packets, {frames} frames, {audio} s");
    if !check.decoded {
        return;
    }
    let (Some(sent), Some(received)) = (sent.wav, received.wav) else {
        failures.push("no decoded WAV".to_string());
        return;
    };
    match (std::fs::read(&sent), std::fs::read(&received)) {
        (Ok(a), Ok(b)) if a == b => {}
        (Ok(_), Ok(_)) => failures.push("decoded audio differs between sent and received side".to_string()),
        (Err(e), _) | (_, Err(e)) => failures.push(format!("decoded WAV: {e}")),
    }
    let (ok, notes) = wav::read(&received).map_or_else(
        |e| (false, e),
        |sound| {
            let tones = if check.eq.is_empty() { TEST_TONE } else { tone::eq_tones(check.eq, f64::from(sound.rate)) };
            tone::check_middle(&sound, &tones)
        },
    );
    *detail += &format!(" | {notes}");
    if !ok {
        failures.push(format!("test tone not found: {notes}"));
    }
}

/// What the receiving core counted and played, against what the other sent
fn core_to_core(out: &Path, codec: &str, outcome: &mut Outcome) {
    let failures = &mut outcome.failures;
    let sender = read_text(&out.join("sender.log"));
    let receiver = read_text(&out.join("receiver.log"));
    if !sender.contains("[Streaming]") {
        failures.push("the sending BlueCaster never streamed".to_string());
    }
    let totals = regex(r"(?m)^sink: totals: codec (.*), (\d+) packets, (\d+) lost, (\d+) errors, (\d+) late$");
    let Some(totals) = totals.captures(&receiver) else {
        failures.push("no \"sink: totals\" line in receiver.log".to_string());
        return;
    };
    let number = |i: usize| totals[i].parse::<u64>().unwrap_or(u64::MAX);
    let (name, got, lost, errors, late) = (&totals[1], number(2), number(3), number(4), number(5));
    let sent = regex(r"Sent (\d+) media packets").captures(&sender).and_then(|c| c[1].parse::<u64>().ok());
    match sent {
        // Every one: nothing gets lost between virtual adapters, and the
        // receiver outlives the stream
        Some(sent) if got != sent => failures.push(format!("{got} packets decoded of {sent} sent")),
        Some(_) => {}
        None => failures.push("no \"Sent ... media packets\" line in sender.log".to_string()),
    }
    if !name.starts_with(codec) {
        failures.push(format!("codec \"{name}\", expected \"{codec}...\""));
    }
    if lost > 0 || errors > 0 {
        failures.push(format!("{lost} lost, {errors} decoder errors"));
    }
    outcome.detail = format!("{name}: {got} packets, {lost} lost, {errors} errors, {late} late");
    let played = out.join("sink-out.wav");
    if !played.exists() {
        failures.push("no WAV written".to_string());
        return;
    }
    let (ok, notes) =
        wav::read(&played).map_or_else(|e| (false, e), |s| tone::check_stream(&s, &TEST_TONE, CORE_TO_CORE_END_GAP_S));
    outcome.detail += &format!(" | {notes}");
    if !ok {
        failures.push(format!("tone: {notes}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_text_is_counted_as_it_is() {
        let out = std::env::temp_dir().join(format!("bc-emu-test-log-{}", std::process::id()));
        std::fs::create_dir_all(&out).expect("a folder");
        std::fs::write(out.join("a.log"), "one (1)\r\none (1) two\r\n").expect("a log");
        let failure = |text, count| log(&out, &LogCheck { file: "a.log", text, count });
        assert_eq!(failure("one (1)", Count::Times(2)), None);
        assert_eq!(failure("one (1)", Count::Present), None);
        assert_eq!(failure("o.e", Count::Absent), None);
        assert_eq!(failure("one", Count::Times(1)), Some("a.log: \"one\" 2 times, not 1".into()));
        assert_eq!(failure("two", Count::Absent), Some("a.log: \"two\" found".into()));
        assert_eq!(failure("three", Count::Present), Some("a.log: \"three\" missing".into()));
        std::fs::remove_dir_all(&out).expect("removed");
    }

    #[test]
    fn a_wrong_count_of_the_headphones_fails() {
        let right = format!("stream: ended, 7 packets, 70 bytes, {ALL_IN_ORDER}\nstream: ended, 3 packets, 30 bytes\n");
        assert_eq!(counted(&right, &[7, 3]), Vec::<String>::new());
        assert_eq!(counted(&right, &[10]).len(), 1);
        assert_eq!(counted(&right, &[7, 4]).len(), 1);
        assert_eq!(counted(&right.replace("0 lost", "1 lost"), &[7, 3]).len(), 1);
        assert_eq!(counted("", &[10]).len(), 1);
    }

    #[test]
    fn a_refusal_needs_its_line_and_no_stream() {
        assert!(refused("Codec stop: ldac InUse", "Codec stop: ldac InUse").is_empty());
        assert_eq!(refused("[Streaming]", "Codec stop: ldac InUse").len(), 2);
    }
}
