//! The checks of a case that has ended.

use std::path::Path;

use crate::case::{Check, Count, Heard, LogCheck, PatternCheck, ScanCheck, StreamCheck};
use crate::process::{Command, Exit};
use crate::report::Report;
use crate::sink::judge::END_GAP_S;
use crate::stage::{Outcome, Stage};
use crate::tone::{self, TEST_TONE};
use crate::{SINK_ADDRESS, pairing, read_text, regex, report, sound, wav};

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

/// The same for a pattern
pub fn pattern(out: &Path, check: &PatternCheck) -> Option<String> {
    let PatternCheck { file, pattern, present } = *check;
    let regex = regex(&format!("(?s){pattern}"));
    let marked = regex.capture_names().flatten().any(|name| name == "this");
    let found = regex.captures_iter(&read_text(&out.join(file))).any(|m| !marked || m.name("this").is_some());
    let what = if present { "missing" } else { "found" };
    (found != present).then(|| format!("{file}: \"{pattern}\" {what}"))
}

/// The time of a log line, in seconds from the start of its day
fn time_of(line: &str) -> Option<f64> {
    let time = regex(r"\d{4}-\d\d-\d\d (\d\d):(\d\d):(\d\d\.\d{3})").captures(line)?;
    let number = |i: usize| time[i].parse::<f64>().ok();
    Some(number(1)? * 3600.0 + number(2)? * 60.0 + number(3)?)
}

/// What `--scan` printed, and when the log has what it found. The first
/// answer to an inquiry comes after a second; an inquiry takes 10.24 s
fn scan(log: &str, check: &ScanCheck, outcome: &mut Outcome) {
    const NAME: &str = "BlueCaster Test Sink";
    const SOON_S: f64 = 3.0;
    const ASKED_FOR_S: f64 = 15.0;
    const DAY_S: f64 = 86400.0;
    let failures = &mut outcome.failures;
    let listed = log.lines().filter(|line| line.starts_with(SINK_ADDRESS));
    let (le, classic): (Vec<&str>, Vec<&str>) = listed.partition(|line| line.contains("(LE Audio)"));
    match &le[..] {
        [] if !check.le_audio => {}
        [one] if check.le_audio && one.contains(NAME) => {}
        lines if check.le_audio => {
            failures.push(format!("the LE Audio entry listed {} times, or without its name: {lines:?}", lines.len()))
        }
        lines => failures.push(format!("an LE Audio entry with LE Audio off: {lines:?}")),
    }
    match &classic[..] {
        [one] if !one.contains(NAME) => failures.push(format!("listed without its name: {one}")),
        [one] if !regex(r"RSSI -\d+").is_match(one) || !one.contains("(audio)") => {
            failures.push(format!("no RSSI or not an audio device: {one}"));
        }
        [_] => {}
        lines => failures.push(format!("the headphones listed {} times (expected once)", lines.len())),
    }
    let first = |pattern: &str| {
        let pattern = regex(pattern);
        log.lines().filter(|line| pattern.is_match(line)).find_map(time_of)
    };
    let start = first("starting inquiry");
    let mut judge = |what: &str, pattern: String, most: f64| {
        let after = start.zip(first(&pattern)).map(|(start, at)| {
            // Past midnight, or before the inquiry: the LE scan starts first
            let after = (at - start).rem_euclid(DAY_S);
            if after > DAY_S / 2.0 { 0.0 } else { after }
        });
        let text = after.map_or("never".to_string(), |s| format!("{s:.2} s after the inquiry started"));
        if after.is_none_or(|s| s > most) {
            failures.push(format!("{what} {text} (at most {most} s)"));
        }
        after.map_or("-".to_string(), |s| format!("{s:.2} s"))
    };
    let listed = judge("listed", r"scan: \d+ device\(s\) listed".into(), SOON_S);
    let named = if check.name_asked_for {
        let pattern = format!("remote name of {SINK_ADDRESS}: status 0x00 name=“{NAME}”");
        judge("named", pattern, ASKED_FOR_S)
    } else {
        judge("named", format!("inquiry result: {SINK_ADDRESS} .*name=“{NAME}”"), SOON_S)
    };
    let mut detail = format!("listed after {listed}, named after {named}");
    if check.le_audio {
        let found = judge("LE Audio found", format!(r"LE Audio: found {NAME} \({SINK_ADDRESS}"), SOON_S);
        detail += &format!(", LE Audio found after {found}");
    }
    outcome.detail = detail;
}

/// Judges a case by its files. `exit`: how the last core ended
pub fn run(stage: &Stage, checks: &[Check], exit: Exit, outcome: &mut Outcome) {
    let out = &stage.out;
    for check in checks {
        match check {
            Check::Log(check) => outcome.failures.extend(log(out, check)),
            Check::Pattern(check) => outcome.failures.extend(pattern(out, check)),
            Check::Scan(check) => scan(&read_text(&out.join("bluecaster.log")), check, outcome),
            Check::Refused(pattern) => {
                outcome.failures.extend(refused(&read_text(&out.join("bluecaster.log")), pattern));
                outcome.detail = format!("exit {exit}");
            }
            Check::LeKeys => outcome.failures.extend(pairing::check_le_keys(out)),
            Check::LeSide { saved, look } => outcome.failures.extend(pairing::check_le_side(out, *saved, *look)),
            Check::Stream(check) => stream(stage, check, outcome),
            Check::CoreToCore { codec } => core_to_core(out, codec, outcome),
            Check::LeCoreToCore => le_core_to_core(out, outcome),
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
fn side(
    stage: &Stage,
    check: &StreamCheck,
    side: &str,
    capture: &str,
    received: bool,
    failures: &mut Vec<String>,
) -> Option<Report> {
    let capture = stage.out.join(capture);
    if !capture.exists() {
        failures.push(format!("{side}: no capture"));
        return None;
    }
    let mut command = Command::new(&stage.options.decoder).args([&capture]).args(["-o"]).args([stage.out.join(side)]);
    if received {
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
pub fn stream(stage: &Stage, check: &StreamCheck, outcome: &mut Outcome) {
    let failures = &mut outcome.failures;
    let of_core = StreamCheck { streams: check.streams + check.configured_by_others, ..check.clone() };
    let sent = side(stage, &of_core, "sent", "bluecaster.pklg", false, failures);
    let received = side(stage, check, "received", "sink.pklg", true, failures);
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
    failures.extend(counted(&read_text(&stage.out.join("sink.log")), &received.each_packets));
    let duration = check.seconds.unwrap_or(stage.options.duration);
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
    tone_heard(check, &received, outcome);
}

/// The decoded sound of a stream has the test tone where it must be
fn tone_heard(check: &StreamCheck, decoded: &Path, outcome: &mut Outcome) {
    let sound = match wav::read(decoded) {
        Ok(sound) => sound,
        Err(e) => return outcome.failures.push(e),
    };
    let tones = if check.eq.is_empty() { TEST_TONE } else { tone::eq_tones(check.eq, f64::from(sound.rate)) };
    let (wrong, notes) = match check.heard {
        Heard::InTheMiddle => {
            let (ok, notes) = tone::check_middle(&sound, &tones);
            ((!ok).then(|| format!("test tone not found: {notes}")).into_iter().collect(), notes)
        }
        Heard::Throughout => {
            let (ok, notes) = tone::check_stream(&sound, &tones, END_GAP_S);
            ((!ok).then(|| format!("tone over the whole stream: {notes}")).into_iter().collect(), notes)
        }
        Heard::While(seconds) => sound::while_sent(&sound, seconds),
        Heard::Unchecked => return,
    };
    outcome.failures.extend(wrong);
    outcome.detail += &format!(" | {notes}");
}

/// The capture of headphones on its own: `name` is that of the decoder's
/// files
pub fn received(
    stage: &Stage,
    check: &StreamCheck,
    name: &str,
    capture: &str,
    outcome: &mut Outcome,
) -> Option<Report> {
    let mut failures = Vec::new();
    let report = side(stage, check, name, capture, true, &mut failures);
    // Whom they are about is for the caller to say
    let own = format!("{name}: ");
    outcome.failures.extend(failures.iter().map(|f| f.strip_prefix(&own).unwrap_or(f).to_string()));
    let report = report?;
    let config = or_none(report.config.as_ref());
    outcome.detail = format!("{config}, {} packets, {} s", or_none(report.packets), or_none(report.audio_s));
    match &report.wav {
        Some(wav) => tone_heard(check, wav, outcome),
        None => outcome.failures.push("no decoded WAV".into()),
    }
    Some(report)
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
    received_tone(out, outcome);
}

/// A core streamed to another over LE Audio (`Check::LeCoreToCore`)
fn le_core_to_core(out: &Path, outcome: &mut Outcome) {
    let receiver = read_text(&out.join("receiver.log"));
    let totals = regex(
        r"(?m)^le sink: totals: (LC3 \d+ Hz), (\d+) packets, \d+ bytes, (\d+) dropped, (\d+) frames, (\d+) concealed, (\d+) errors",
    );
    let Some(totals) = totals.captures(&receiver) else {
        outcome.failures.push("no \"le sink: totals\" line in receiver.log".to_string());
        return;
    };
    let number = |i: usize| totals[i].parse::<u64>().unwrap_or(u64::MAX);
    let (got, dropped, frames, concealed, errors) = (number(2), number(3), number(4), number(5), number(6));
    if got == 0 || frames == 0 || dropped > 0 || errors > 0 {
        outcome.failures.push(format!("{got} packets, {dropped} dropped, {frames} frames, {errors} decoder errors"));
    }
    outcome.detail = format!("{}: {got} packets, {concealed} frames concealed, {errors} errors", &totals[1]);
    received_tone(out, outcome);
}

/// The test tone in what the receiving core played (`sink-out.wav`)
fn received_tone(out: &Path, outcome: &mut Outcome) {
    let failures = &mut outcome.failures;
    let played = out.join("sink-out.wav");
    if !played.exists() {
        failures.push("no WAV written".to_string());
        return;
    }
    let (ok, notes) = wav::read(&played).map_or_else(|e| (false, e), |s| tone::check_stream(&s, &TEST_TONE, END_GAP_S));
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

    /// A line as BlueCaster's log has it
    fn at(second: f64, text: &str) -> String {
        format!("2026-01-01 23:59:{second:06.3}  INFO {text}\n")
    }

    fn scanned(log: &str, name_asked_for: bool, le_audio: bool) -> Vec<String> {
        let mut outcome = Outcome::default();
        scan(log, &ScanCheck { name_asked_for, le_audio }, &mut outcome);
        outcome.failures
    }

    #[test]
    fn a_scan_that_finds_nothing_late_or_twice_fails() {
        let row = "00:A2:D0:00:00:02  BlueCaster Test Sink  CoD 0x240404  RSSI -55  (audio)\n";
        let log = |listed, named| {
            at(1.0, "starting inquiry")
                + &at(listed, "scan: 1 device(s) listed")
                + &at(named, "inquiry result: 00:A2:D0:00:00:02 RSSI -55 name=“BlueCaster Test Sink”")
        };
        let good = log(2.0, 2.0) + row;
        assert_eq!(scanned(&good, false, false), Vec::<String>::new());
        let named = at(12.0, "remote name of 00:A2:D0:00:00:02: status 0x00 name=“BlueCaster Test Sink”");
        assert_eq!(scanned(&(good.clone() + &named), true, false), Vec::<String>::new());
        assert_eq!(scanned(&good, true, false), ["named never (at most 15 s)"]);
        let late = scanned(&(log(5.0, 2.0) + row), false, false);
        assert_eq!(late, ["listed 4.00 s after the inquiry started (at most 3 s)"]);
        let count = "the headphones listed 0 times (expected once)";
        assert_eq!(scanned(&log(2.0, 2.0), false, false), [count]);
        assert_eq!(scanned(&(good.clone() + row), false, false), [count.replace('0', "2")]);
        assert_eq!(scanned(&good.replace("RSSI -55  (", "("), false, false).len(), 1);
        assert_eq!(scanned(&good.replace("Sink  CoD", "Si  CoD"), false, false).len(), 1);
        let le = row.replace("(audio)", "(LE Audio)");
        // The LE scan started first and found them before the inquiry began
        let early = at(0.99, "LE Audio: found BlueCaster Test Sink (00:A2:D0:00:00:02)") + &good + &le;
        assert_eq!(scanned(&early, false, true), Vec::<String>::new());
        assert_eq!(scanned(&(good.clone() + &le), false, false).len(), 1, "with LE Audio off");
        let missing = scanned(&good, false, true);
        assert_eq!(missing.len(), 2, "{missing:?}");
    }

    #[test]
    fn patterns_are_found_over_lines_or_not() {
        let out = std::env::temp_dir().join(format!("bc-emu-pattern-{}", std::process::id()));
        std::fs::create_dir_all(&out).expect("a folder");
        std::fs::write(out.join("a.log"), "one\ntwo\n[agent] key\nkey 1 key 2\n").expect("written");
        let said = |pattern, present| super::pattern(&out, &PatternCheck { file: "a.log", pattern, present });
        assert_eq!(said("one.*two", true), None);
        assert_eq!(said("two.*one", true), Some("a.log: \"two.*one\" missing".into()));
        assert_eq!(said("two.*one", false), None);
        assert_eq!(said("one.*two", false), Some("a.log: \"one.*two\" found".into()));
        assert_eq!(said(r"\[agent\] key|(?<this>key)", true), None);
        assert_eq!(said(r"\[agent\] key|(?<this>key \n)", false), None);
        assert_eq!(said("two.*?key (?<this>2)?", false), None, "the first one is key 1");
        std::fs::remove_dir_all(&out).expect("removed");
    }
}
