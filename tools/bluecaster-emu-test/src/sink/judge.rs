//! What must be true after the A2DP sink tool ran.

use std::path::Path;

use crate::process::Exit;
use crate::stage::Outcome;
use crate::tone::{self, TEST_TONE};
use crate::{pklg, read_text, regex, sound, wav};

/// The end of a stream may lack the tone: the last packets, and what the
/// codec holds back
pub const END_GAP_S: f64 = 0.6;

/// What the tool counted
pub struct Totals {
    pub codec: String,
    pub packets: u64,
    pub lost: u64,
    pub errors: u64,
    pub late: u64,
}

pub fn totals(log: &str) -> Option<Totals> {
    let line = regex(r"(?m)^sink: totals: codec (.*), (\d+) packets, (\d+) lost, (\d+) errors, (\d+) late\r?$");
    let found = line.captures(log)?;
    let number = |i: usize| found[i].parse().unwrap_or(u64::MAX);
    let (packets, lost, errors, late) = (number(2), number(3), number(4), number(5));
    Some(Totals { codec: found[1].to_string(), packets, lost, errors, late })
}

pub fn exited(exit: Exit, outcome: &mut Outcome) {
    if !exit.ok() {
        outcome.failures.push(format!("BlueCaster exited with {exit} (see bluecaster.log)"));
    }
}

/// Says of the failures from `first` on, and of the result, whom they are
/// about
pub fn prefix(outcome: &mut Outcome, who: &str, first: usize) {
    outcome.failures.iter_mut().skip(first).for_each(|f| *f = format!("{who}: {f}"));
    outcome.detail = format!("{who}: {}", outcome.detail);
}

/// Adds what came of another part of the case
pub fn add(outcome: &mut Outcome, who: &str, mut part: Outcome) {
    prefix(&mut part, who, 0);
    outcome.failures.append(&mut part.failures);
    let between = if outcome.detail.is_empty() { "" } else { " || " };
    outcome.detail += &format!("{between}{}", part.detail);
}

/// Every packet of the phone was decoded, as this codec
fn decoded(log: &str, phone: &str, codec: &str, packets: usize, outcome: &mut Outcome) -> bool {
    let failures = &mut outcome.failures;
    if !phone.contains("phone: done") {
        let last = phone.lines().rfind(|line| line.starts_with("phone:")).unwrap_or("it said nothing");
        failures.push(format!("the phone did not finish: {last}"));
    }
    let Some(totals) = totals(log) else {
        failures.push("no \"sink: totals\" line in bluecaster.log".into());
        return false;
    };
    let Totals { codec: name, packets: got, lost, errors, late } = totals;
    if !name.starts_with(codec) {
        failures.push(format!("codec \"{name}\", expected \"{codec}...\""));
    }
    if got != packets as u64 {
        failures.push(format!("{got} packets decoded, the phone sent {packets}"));
    }
    if lost > 0 || errors > 0 {
        failures.push(format!("{lost} lost, {errors} decoder errors"));
    }
    outcome.detail = format!("{name}: {got} packets, {lost} lost, {errors} errors, {late} late");
    true
}

/// The phone found BlueCaster and played all of its stream, and the tool
/// decoded it to the test tone (`sink-out.wav`)
pub fn tool(out: &Path, log: &str, phone: &str, codec: &str, packets: usize, outcome: &mut Outcome) {
    // Audio, rendering, a loudspeaker
    if !phone.contains("phone: found BlueCaster, class of device 0x240414") {
        outcome.failures.push("the phone did not find BlueCaster with the class of a loudspeaker".into());
    }
    if !decoded(log, phone, codec, packets, outcome) {
        return;
    }
    let sound = wav::read(&out.join("sink-out.wav"));
    let (ok, notes) = sound.map_or_else(|e| (false, e), |s| tone::check_stream(&s, &TEST_TONE, END_GAP_S));
    outcome.detail += &format!(" | {notes}");
    if !ok {
        outcome.failures.push(format!("tone: {notes}"));
    }
}

/// The tool decoded the phone's stream for the one BlueCaster sends, and did
/// not play it on this PC
pub fn relay(out: &Path, log: &str, phone: &str, codec: &str, packets: usize, outcome: &mut Outcome) {
    if !decoded(log, phone, codec, packets, outcome) {
        return;
    }
    let failures = &mut outcome.failures;
    if !log.contains("audio source: Bluetooth receive at") {
        failures.push("the stream did not take the sound from the tool".into());
    }
    match dry(log, "Bluetooth receive") {
        Some((dry, dropped)) => {
            outcome.detail += &format!(", relay {dry} underruns, {dropped} frames dropped");
            // Once when the phone stops
            if dry > 1 {
                failures.push(format!("the relay ran dry {dry} times (1 expected, when the phone stops)"));
            }
        }
        None => failures.push("no \"Bluetooth receive stopped\" line".into()),
    }
    // A header alone is no sound
    if std::fs::metadata(out.join("sink-out.wav")).is_ok_and(|file| file.len() > 1000) {
        failures.push("the tool wrote its output while relaying".into());
    }
}

/// How often a source of sound ran dry, and how many frames it dropped
pub fn dry(log: &str, source: &str) -> Option<(u64, u64)> {
    let line = regex(&format!(r"audio source: {source} stopped: (\d+) underruns, (\d+) frames dropped"));
    let found = line.captures(log)?;
    Some((found[1].parse().ok()?, found[2].parse().ok()?))
}

/// When the phone went on after a pause that empties the playout's queue
/// whatever that does: the phone's own fault, on a busy PC
fn phone_pauses(capture: &Path) -> usize {
    const PAUSE_S: f64 = 0.12;
    const MEDIA: usize = 200;
    let bytes = std::fs::read(capture).unwrap_or_default();
    let sent = pklg::records(&bytes).into_iter().filter(|r| r.kind == pklg::ACL_SENT && r.packet.len() > MEDIA);
    let times: Vec<f64> = sent.map(|r| r.time).collect();
    times.windows(2).filter(|t| t[1] - t[0] > PAUSE_S).count()
}

/// The playout follows a phone whose clock is off by `ppm`: near that, with
/// the tone at its new pitch, and without a click
pub fn clock(out: &Path, ppm: f64, packets: usize, outcome: &mut Outcome) {
    let (log, phone) = (read_text(&out.join("bluecaster.log")), read_text(&out.join("phone.log")));
    if !decoded(&log, &phone, "SBC, ", packets, outcome) {
        return;
    }
    let failures = &mut outcome.failures;
    let drifts = regex(r"(?m)^sink: stats: .* drift ([+-]\d+) ppm");
    let drifts: Vec<f64> = drifts.captures_iter(&log).filter_map(|c| c[1].parse().ok()).collect();
    // The last 30 s; the phone may have stopped before the last two
    let end = drifts.len().saturating_sub(2);
    let settled = &drifts[end.saturating_sub(30)..end];
    let mean = settled.iter().sum::<f64>() / settled.len().max(1) as f64;
    if !(0.5..=1.5).contains(&(mean / ppm)) {
        failures.push(format!("the correction did not settle near {ppm:+} ppm: mean {mean:+.0} over {settled:?}"));
    }
    let sound = match wav::read(&out.join("sink-out.wav")) {
        Ok(sound) => sound,
        Err(e) => return failures.push(e),
    };
    let (pauses, clicks) = (phone_pauses(&out.join("phone.pklg")), sound::clicks(&sound));
    let late = totals(&log).map_or(0, |t| t.late);
    if late > pauses as u64 + 1 {
        failures.push(format!("{late} underruns, the phone paused {pauses} time(s)"));
    }
    if clicks.count > 0 {
        let (count, worst, limit) = (clicks.count, clicks.worst, sound::CLICK);
        failures
            .push(format!("{count} click(s) away from underruns, the largest curvature {worst:.3} (above {limit})"));
    }
    if clicks.checked_s < 1.0 {
        failures.push("nothing was played".into());
    }
    let (middle, count) = (sound.length() / 2, sound.rate as usize / 10);
    let mut notes = Vec::new();
    for (samples, (hz, amplitude)) in sound.channels.iter().zip(TEST_TONE) {
        let Some(samples) = samples.get(middle..middle + count) else { continue };
        let (ok, said) = tone::block(samples, sound.rate, &[(hz * (1.0 + mean * 1e-6), amplitude)]);
        if !ok {
            failures.push(format!("tone in the middle: {said}"));
        }
        notes.push(said);
    }
    outcome.detail += &format!(
        " | drift {mean:+.0} ppm | {} clicks, {} at underruns, {pauses} pauses of the phone, curvature {:.3} over {:.0} s | {}",
        clicks.count,
        clicks.at_silences,
        clicks.worst,
        clicks.checked_s,
        notes.join(", ")
    );
}
