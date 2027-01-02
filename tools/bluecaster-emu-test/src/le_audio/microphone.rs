//! The microphone of the headphones: a tone of 1 kHz that has to arrive in
//! the WAV file BlueCaster writes.

use std::path::Path;

use super::Left;
use super::judge::Decoded;
use crate::{regex, tone, wav};

/// What the emulated headphones send
const TONE: &[tone::Tone] = &[(1000.0, 0.5)];
/// Silence at either end of the recording
const GAPS_S: [f64; 2] = [0.3; 2];
/// Its frames are 10 ms long
const FRAMES_PER_SECOND: u32 = 100;
/// SDUs on their way as the stream ends, which BlueCaster never sees
const ON_THE_WAY: i64 = 3;
/// Frames BlueCaster holds back so that late ones do not leave a gap
const HELD_BACK: i64 = 2;
/// Frames BlueCaster may make up
const MADE_UP: i64 = 2;

/// BlueCaster's plan for the other direction
const FOLLOWS: &str = "LE Audio plan: sinks follow the microphone: ";
/// ... which must not be given up
const GIVEN_UP: &str = "trying without it";
/// The microphone goes through the session agent
const BY_AGENT: &str = "voice render:";

/// The microphone of a case. It is always on one stream
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Microphone {
    /// The preset BlueCaster chooses
    pub preset: &'static str,
    pub rate: u32,
    /// The headphones play with the same one
    pub follows: bool,
    /// Lines of BlueCaster's log
    pub lines: &'static [&'static str],
    /// A session agent writes the recording
    pub agent: bool,
}

/// The microphone's streams in a report: the SDUs of each. None: the decoder
/// found something wrong with one
fn streams(report: &Decoded) -> Option<Vec<i64>> {
    let good = regex(r"(?m)^  Mic result    : (.*)$").captures_iter(&report.text).all(|c| c[1].starts_with("OK"));
    let count = regex(r"(?m)^  Mic SDUs      : (\d+)");
    good.then(|| count.captures_iter(&report.text).filter_map(|c| c[1].parse().ok()).collect())
}

impl Microphone {
    pub(super) fn check(
        &self,
        left: &Left,
        [sent, received]: [Option<&Decoded>; 2],
        recording: &Path,
    ) -> (Vec<String>, Option<String>) {
        let mut failures = self.check_log(&left.bluecaster);
        let mut captured = |report: Option<&Decoded>, side: &str| {
            let streams = report.and_then(streams);
            if streams.is_none() {
                failures.push(format!("{side}: problems in the microphone's stream (see the report)"));
            }
            let streams = streams.unwrap_or_default();
            if streams.len() != 1 {
                failures.push(format!("{side}: {} streams of a microphone (expected 1)", streams.len()));
            }
            streams.iter().sum::<i64>()
        };
        // Here, BlueCaster is the one that receives
        let (arrived, left_device) = (captured(sent, "sent"), captured(received, "received"));
        let told = regex(r"microphone: sent (\d+) SDUs");
        let told: i64 =
            left.sinks.iter().flat_map(|log| told.captures_iter(log)).filter_map(|c| c[1].parse::<i64>().ok()).sum();
        if told == 0 {
            failures.push("the headphones sent nothing from their microphone".into());
        }
        if left_device != told {
            failures
                .push(format!("the headphones say they sent {told} microphone SDUs, their capture has {left_device}"));
        }
        if !(0..=ON_THE_WAY).contains(&(told - arrived)) {
            failures.push(format!("the headphones sent {told} microphone SDUs, {arrived} reached BlueCaster"));
        }
        let frames = decoded_frames(&left.bluecaster, arrived, &mut failures);
        let detail = match wav::read(recording) {
            Err(e) => {
                failures.push(e);
                None
            }
            Ok(sound) => {
                // What waited for the agent may be more than its queue holds
                let waited = if self.agent { waited_for_agent(&left.bluecaster) } else { 0 };
                let per_frame = (self.rate / FRAMES_PER_SECOND) as usize;
                let recorded = (sound.length() / per_frame) as i64;
                let whole = sound.length().is_multiple_of(per_frame);
                let fits = frames.is_none_or(|n| whole && (n - waited..=n).contains(&recorded));
                if sound.rate != self.rate || !fits {
                    failures.push(format!(
                        "mic.wav: {} samples at {} Hz, expected {} Hz and the {frames:?} frames BlueCaster decoded, \
                         without at most {waited}",
                        sound.length(),
                        sound.rate,
                        self.rate
                    ));
                }
                let (ok, notes) = tone::check_stream_of(&sound, &[TONE], GAPS_S);
                if !ok {
                    failures.push(format!("mic.wav: {notes}"));
                }
                Some(format!("microphone: {arrived} SDUs, {notes}"))
            }
        };
        (failures, detail)
    }

    fn check_log(&self, log: &str) -> Vec<String> {
        let mut failures = Vec::new();
        let plan = regex(
            r"LE Audio: microphone: LC3 (\d+) kHz 10 ms \d+ octets \(\d+ kbps\), \d+ ch over (\d+) CIS, ([^\s,]+)",
        );
        // A stream that is set up again is planned again
        let planned = plan.captures_iter(log).last().map(|c| c.extract::<3>().1);
        let rate = (self.rate / 1000).to_string();
        if planned != Some([rate.as_str(), "1", self.preset]) {
            failures.push(format!("microphone planned as {planned:?}, expected {} on one CIS", self.preset));
        }
        let mut look = |line: &str, wanted: bool| {
            if log.contains(line) != wanted {
                failures.push(format!("bluecaster.log: {} \"{line}\"", if wanted { "no" } else { "there is" }));
            }
        };
        for step in ["Receiver Start Ready ASE", "Receiver Stop Ready ASE"].iter().chain(self.lines) {
            look(step, true);
        }
        look(FOLLOWS, self.follows);
        look(GIVEN_UP, false);
        look(BY_AGENT, self.agent);
        if self.agent {
            let opened = format!("voice render: the microphone output runs in the session agent ({} Hz)", self.rate);
            for line in [&opened, "[agent] render: channel opened (1 open)", "[agent] render: channel closed"] {
                look(line, true);
            }
        }
        failures
    }
}

/// How many frames the headphones sent before the session agent was there: it
/// starts with BlueCaster, and may take longer than the stream
fn waited_for_agent(log: &str) -> i64 {
    let at = |line: &str| {
        let time = regex(r"\d{4}-\d\d-\d\d (\d\d):(\d\d):(\d\d)\.(\d{3})");
        let found = log.lines().find(|l| l.contains(line)).and_then(|l| time.captures(l))?;
        let [hours, minutes, seconds, ms] = found.extract::<4>().1.map(|n| n.parse::<i64>().unwrap_or(0));
        Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + ms)
    };
    let waited = at("Receiver Start Ready ASE").zip(at(BY_AGENT)).map_or(0, |(from, to)| to - from);
    // Midnight may be between them
    (waited.rem_euclid(24 * 3600 * 1000) * i64::from(FRAMES_PER_SECOND) + 999) / 1000
}

/// What BlueCaster says it decoded, of the SDUs that arrived
fn decoded_frames(log: &str, arrived: i64, failures: &mut Vec<String>) -> Option<i64> {
    let line = regex(
        r"LE Audio: microphone: (\d+) frames out \(\d+ decoded, (\d+) concealed\), (\d+) SDUs, (\d+) late, (\d+) resyncs, (\d+) errors",
    );
    let Some(found) = line.captures(log) else {
        failures.push("no \"LE Audio: microphone: N frames out\" statistics in bluecaster.log".into());
        return None;
    };
    let [frames, made_up, sdus, late, resyncs, errors] =
        found.extract::<6>().1.map(|n| n.parse::<i64>().unwrap_or(i64::MAX));
    // The capture has more: what came as the stream was being stopped
    if !(0..=ON_THE_WAY + HELD_BACK).contains(&(arrived - sdus)) {
        failures.push(format!("the decoder got {sdus} microphone SDUs of {arrived} that arrived"));
    }
    if !(0..=HELD_BACK).contains(&(sdus - frames)) {
        failures.push(format!("BlueCaster decoded {frames} microphone frames of {sdus} SDUs"));
    }
    if made_up > MADE_UP || [late, resyncs, errors] != [0; 3] {
        failures.push(format!("microphone: {made_up} concealed, {late} late, {resyncs} resyncs, {errors} errors"));
    }
    Some(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Late;

    const LOG: &str = "\
LE Audio plan: sinks follow the microphone: 32_2_2
LE Audio: microphone: LC3 32 kHz 10 ms 80 octets (64 kbps), 1 ch over 1 CIS, 32_2_2
Receiver Start Ready ASE 3
Receiver Stop Ready ASE 3
LE Audio: microphone: 198 frames out (198 decoded, 0 concealed), 200 SDUs, 0 late, 0 resyncs, 0 errors
";
    const SINK: &str = "BlueCaster LE: microphone: sent 202 SDUs\n";
    const MICROPHONE: Microphone =
        Microphone { preset: "32_2_2", rate: 32000, follows: true, lines: &[], agent: false };

    fn report(sdus: u32) -> Decoded {
        let text = format!("  Mic SDUs      : {sdus} (x)\n  Mic result    : OK\n");
        Decoded { text, ..Decoded::default() }
    }

    /// `frames` of the tone, with a hole of so many
    fn recording(name: &str, frames: usize, hole: usize) -> std::path::PathBuf {
        let w = 2.0 * std::f64::consts::PI * 1000.0 / 32000.0;
        let mut samples: Vec<f64> = (0..frames * 320).map(|i| 0.5 * (w * i as f64).sin()).collect();
        samples[320 * 100..320 * (100 + hole)].fill(0.0);
        let path = std::env::temp_dir().join(format!("bluecaster-emu-mic-{name}-{}.wav", std::process::id()));
        std::fs::write(&path, wav::write_16(32000, &[samples])).unwrap();
        path
    }

    fn failures(log: &str, sink: &str, reports: [&Decoded; 2], recording: &Path) -> Vec<String> {
        let sinks = vec![sink.to_string()];
        let left = Left { bluecaster: log.into(), sinks, addresses: Vec::new(), late: Late::default() };
        MICROPHONE.check(&left, reports.map(Some), recording).0
    }

    #[test]
    fn a_microphone_with_something_wrong_fails() {
        let (good, hole, short) = (recording("good", 198, 0), recording("hole", 198, 10), recording("short", 197, 0));
        let usual = [&report(201), &report(202)];
        assert_eq!(failures(LOG, SINK, usual, &good), Vec::<String>::new());
        for (from, to, why) in [
            ("CIS, 32_2_2", "CIS, 32_2_1", "microphone planned as"),
            ("over 1 CIS", "over 2 CIS", "microphone planned as"),
            ("Receiver Stop", "Receiver", "bluecaster.log: no \"Receiver Stop"),
            ("sinks follow", "sinks", "bluecaster.log: no \"LE Audio plan"),
            ("Receiver Start", "trying without it\nReceiver Start", "bluecaster.log: there is \"trying"),
            ("Receiver Start", "voice render: x\nReceiver Start", "bluecaster.log: there is \"voice"),
            ("0 concealed", "3 concealed", "microphone: 3 concealed"),
            ("0 late", "1 late", "microphone: 0 concealed, 1 late"),
            ("200 SDUs", "201 SDUs", "BlueCaster decoded 198"),
        ] {
            let failures = failures(&LOG.replace(from, to), SINK, usual, &good);
            assert!(failures.len() == 1 && failures[0].starts_with(why), "{to}: {failures:?}");
        }
        for (told, reports, count) in [
            ("sent 203", usual, 1),
            ("nothing", usual, 3),
            ("sent 202", [&report(198), &report(202)], 2),
            ("sent 202", [&report(203), &report(202)], 1),
            ("sent 202", [&Decoded { text: report(201).text.replace("OK", "1 kind"), ..report(0) }, &report(202)], 4),
        ] {
            let failures = failures(LOG, &SINK.replace("sent 202", told), reports, &good);
            assert_eq!(failures.len(), count, "{told}: {failures:?}");
        }
        for (file, why) in [(&hole, "mic.wav: 1 block(s) without"), (&short, "mic.wav: 63040 samples")] {
            let failures = failures(LOG, SINK, usual, file);
            assert!(failures.len() == 1 && failures[0].starts_with(why), "{failures:?}");
        }
        let log =
            "[2m2026-12-26 23:59:59.900[0m x Receiver Start Ready ASE [3]\n2026-12-27 00:00:00.105 voice render: x";
        assert_eq!((waited_for_agent(log), waited_for_agent(LOG)), (21, 0));
        for file in [good, hole, short] {
            std::fs::remove_file(file).unwrap();
        }
    }
}
