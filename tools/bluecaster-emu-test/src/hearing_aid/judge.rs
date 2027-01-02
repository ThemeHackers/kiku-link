//! What must be true after a case with hearing aids.

mod again;
mod pair;

use super::{BESIDE_SECONDS, Behavior, Change, Ear, HearingAidCase, Left, USUAL_VOLUME, VOLUME};
use crate::pklg::{self, COMMAND};
use crate::stage::Outcome;
use crate::{g722, regex};

/// The connection parameters of ASHA: 20 ms in 1.25 ms, latency, and 1 s in
/// 10 ms
const LINK: [u16; 4] = [16, 16, 10, 100];
/// The connection event length it is asked for with, in 0.625 ms
const EVENT_LENGTH: u16 = 12;
const PHY_2M: u8 = 2;
const RATE: f64 = 16000.0;
/// One SDU every 20 ms
const PER_SECOND: u32 = 50;
/// Bytes of G.722 in a second
const SECOND: usize = 8000;
/// No sample of silence is above this: G.722 is never quite silent
const SILENT: u16 = 100;
/// [`VOLUME`] is at 97 of 127 on the scale of the slider; this is at 48
const HALF_VOLUME: i8 = -80;
/// SBC packets in a second, at least
const SBC_PER_SECOND: u32 = 80;

mod opcode {
    pub const LE_CREATE_CONNECTION: u16 = 0x200D;
    pub const LE_CONNECTION_UPDATE: u16 = 0x2013;
    pub const LE_SET_PHY: u16 = 0x2032;
    pub const LE_EXTENDED_CREATE_CONNECTION: u16 = 0x2043;
}

/// The share of the power of `samples` that a tone has
fn share(samples: &[i16], hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / RATE;
    let at = |n: usize, s: i16, f: fn(f64) -> f64| f64::from(s) * f(w * n as f64);
    let sum = |f| samples.iter().enumerate().map(|(n, &s)| at(n, s, f)).sum::<f64>();
    let power: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
    if power == 0.0 {
        return 0.0;
    }
    2.0 * (sum(f64::cos).powi(2) + sum(f64::sin).powi(2)) / samples.len() as f64 / power
}

/// What BlueCaster asked its adapter for about LE links
#[derive(Debug, Default, PartialEq, Eq)]
struct Asked {
    /// Shortest and longest interval, latency and timeout of each connection
    connections: Vec<[u16; 4]>,
    /// Updates to the parameters of ASHA with the right event length
    updates: usize,
    /// Links that are to use the 2M PHY both ways
    fast: usize,
}

fn asked(capture: &[u8]) -> Asked {
    let mut asked = Asked::default();
    for record in pklg::records(capture).iter().filter(|r| r.kind == COMMAND) {
        let Some((head, parameters)) = record.packet.split_at_checked(3) else { continue };
        let numbers = |at: usize| -> Option<[u16; 4]> {
            let bytes = parameters.get(at..at + 8)?;
            Some(std::array::from_fn(|i| u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])))
        };
        match u16::from_le_bytes([head[0], head[1]]) {
            opcode::LE_CREATE_CONNECTION => asked.connections.extend(numbers(13)),
            // Those of the first PHY; there is one more set for each other
            opcode::LE_EXTENDED_CREATE_CONNECTION => asked.connections.extend(numbers(14)),
            opcode::LE_CONNECTION_UPDATE => {
                let length = parameters.get(10..14);
                let expected = [EVENT_LENGTH.to_le_bytes(), EVENT_LENGTH.to_le_bytes()].concat();
                asked.updates += usize::from(numbers(2) == Some(LINK) && length == Some(&expected[..]));
            }
            opcode::LE_SET_PHY => asked.fast += usize::from(parameters.get(3..5) == Some(&[PHY_2M, PHY_2M])),
            _ => {}
        }
    }
    asked
}

pub fn judge(case: &HearingAidCase, left: &Left) -> Outcome {
    if case.behavior.returns() {
        return pair::judge(case, left);
    }
    let mut outcome = Outcome::default();
    let mut details = Vec::new();
    for (index, (ear, audio)) in case.ears().iter().zip(&left.audio).enumerate() {
        match judge_ear(case, left, ear, index, audio, &mut outcome.failures) {
            Ok(detail) => details.push(detail),
            Err(why) => outcome.failures.push(why),
        }
    }
    judge_links(case, left, &mut outcome.failures);
    judge_counts(&left.bluecaster, &mut outcome.failures);
    if case.again && case.ears().len() == 2 {
        details.push(again::judge(case, left, &mut outcome.failures));
    }
    if case.beside() {
        details.extend(judge_headphones(&left.bluecaster, &mut outcome.failures));
    }
    outcome.detail = if details.is_empty() { "nothing received".into() } else { details.join(", ") };
    outcome
}

/// BlueCaster's own counts, as it printed them last
fn judge_counts(text: &str, failures: &mut Vec<String>) {
    let line = regex(r"(?m)ASHA: (?:left|right) \d+ sent, .*$");
    match line.find_iter(text).last().map(|l| l.as_str()) {
        None => failures.push("no \"ASHA: ... sent\" line (see bluecaster.log)".into()),
        Some(line) if regex(r"\d+ sent, [1-9]\d* dropped").is_match(line) => {
            failures.push(format!("BlueCaster dropped SDUs: {line}"));
        }
        Some(_) => {}
    }
}

/// Err: there is nothing more to look at
fn judge_ear(
    case: &HearingAidCase,
    left: &Left,
    ear: &Ear,
    index: usize,
    audio: &[u8],
    failures: &mut Vec<String>,
) -> Result<String, String> {
    let side = ear.side;
    let log = &left.aids;
    // The volume of hearing aids alone is set once they stream, as the slider
    // does; one beside headphones starts with its own
    let volume = if case.beside() && case.volume { VOLUME } else { USUAL_VOLUME };
    // The side that starts second is told that the other one streams
    let expected = format!("codec=1 type=0 volume={volume} other={}", usize::from(index > 0));
    let started = regex(&format!(r"(?m)^asha: {side} start (codec=.*)$"));
    let starts: Vec<_> = started.captures_iter(log).map(|c| c.extract::<1>()).collect();
    let (first, [got]) = *starts.first().ok_or(format!("the {side} hearing aid was not started"))?;
    let at = log.find(first).unwrap_or_default();
    if got != expected {
        failures.push(format!("{side}: started with {got}, expected {expected}"));
    }
    if case.volume && !case.beside() && !log.contains(&format!("asha: {side} volume {VOLUME}\n")) {
        failures.push(format!("{side}: the volume {VOLUME} was not set"));
    }
    // Beside headphones: half as far up as VOLUME
    let slid = if case.beside() { HALF_VOLUME } else { 0 };
    if case.change == Change::Volume && !log.contains(&format!("asha: {side} volume {slid}\n")) {
        failures.push(format!("{side}: the volume slider did not reach it"));
    }
    if case.change == Change::App {
        if !left.bluecaster.contains("capturing app") {
            failures.push("BlueCaster did not capture the application".into());
        }
        let end = audio.len() / SECOND;
        if g722::decode(audio.get((end - 1) * SECOND..end * SECOND).unwrap_or_default())
            .iter()
            .any(|s| s.unsigned_abs() > SILENT)
        {
            failures.push(format!("{side}: not the silent application at the end"));
        }
    }
    if case.again && case.beside() {
        // At once, or as soon as the headphones say where they are
        let then = starts.get(1).and_then(|(line, _)| log.rfind(*line)).map_or("", |at| &log[at..]);
        let halves = [format!(" volume={HALF_VOLUME} "), format!("asha: {side} volume {HALF_VOLUME}\n")];
        if !halves.iter().any(|half| then.contains(half)) {
            failures.push(format!("{side}: the second run did not follow the headphones to {HALF_VOLUME}"));
        }
    } else if case.again
        && case.volume
        && !starts.get(1).is_some_and(|(_, [got])| got.contains(&format!(" volume={VOLUME} ")))
    {
        failures.push(format!("{side}: the second run did not start at {VOLUME}"));
    }
    // Only the one that started first can learn that the other one came
    let told = log.contains(&format!("asha: {side} status 1\n"));
    if case.ears().len() == 2 && told != (index == 0) {
        let not = if told { "" } else { "not " };
        failures.push(format!("{side}: {not}told that the other side is connected"));
    }
    if log.find(&format!("asha: {side} status 2 {}\n", LINK[0])).is_none_or(|told| told > at) {
        failures.push(format!("{side}: not told about the 20 ms connection interval before its start"));
    }
    let stop = regex(&format!(r"(?m)^asha: {side} stop frames=(\d+) lost=(\d+) bad=(\d+)$"));
    let counts = stop.captures(log).ok_or(format!("the {side} hearing aid was not stopped"))?;
    let [frames, lost, bad] = counts.extract().1.map(|n| n.parse::<u32>().unwrap_or(u32::MAX));
    // Beside headphones it joins once they stream: it is found and paired
    // first. BlueCaster takes a moment to stop
    let seconds = case.seconds();
    let (least, most) =
        (PER_SECOND * (seconds - if case.beside() { 6 } else { 1 }), PER_SECOND * seconds + PER_SECOND / 2);
    if !(least..=most).contains(&frames) {
        failures.push(format!("{side}: {frames} SDUs, expected {least} to {most}"));
    }
    if lost != 0 || bad != 0 {
        failures.push(format!("{side}: {lost} SDUs lost, {bad} of another size"));
    }
    // A second of it, after the first, or the last one when another source
    // was chosen by then
    let second = |n: usize| g722::decode(audio.get(n * SECOND..(n + 1) * SECOND).unwrap_or_default());
    let last = (audio.len() / SECOND).saturating_sub(1);
    let samples = second(if case.change == Change::Source { last } else { 1 });
    if case.change == Change::Source && second(1).iter().any(|s| s.unsigned_abs() > SILENT) {
        failures.push(format!("{side}: not silent before the test tone was chosen"));
    }
    let of = |tones: &[f64]| tones.iter().map(|&hz| (hz, share(&samples, hz))).collect::<Vec<_>>();
    let (heard, silent) = (of(ear.heard), of(ear.silent));
    let least = 0.9 / heard.len() as f64 - 0.1;
    let total: f64 = heard.iter().map(|(_, share)| share).sum();
    if (total - 1.0).abs() > 0.1 || heard.iter().any(|(_, share)| *share < least) {
        failures.push(format!("{side}: not the tone of its side (shares {heard:.2?})"));
    }
    if silent.iter().any(|(_, share)| *share > 0.02) {
        failures.push(format!("{side}: hears the other side, too (shares {silent:.2?})"));
    }
    let tones: Vec<_> = heard.iter().map(|(hz, share)| format!("{hz} Hz {share:.2}")).collect();
    Ok(format!("{side} {frames} SDUs {}", tones.join("+")))
}

fn judge_links(case: &HearingAidCase, left: &Left, failures: &mut Vec<String>) {
    let Left { aids, bluecaster: text, capture, address, .. } = left;
    let dropped: Vec<&str> = aids.lines().filter(|l| l.contains(" link dropped ")).collect();
    let expected = usize::from(case.behavior.drops_first());
    if dropped.len() != expected || dropped.iter().any(|l| !l.ends_with(&format!(" interval={}", LINK[0]))) {
        failures.push(format!("links dropped by the hearing aids: {dropped:?}, expected {expected}"));
    }
    let mut says = |wanted: bool, line: &str, what: &str| {
        if wanted && !text.contains(line) {
            failures.push(format!("BlueCaster did not {what}"));
        }
    };
    let again = "the link failed to be established (try 1), looking for the hearing aid again";
    says(case.behavior.drops_first(), again, "look for the hearing aid again after the dropped link");
    // One that keeps its address is found by that
    let moves = case.behavior.private() && case.behavior != Behavior::Private;
    says(moves, "found by its HiSyncId", "find the hearing aid by its HiSyncId");
    says(case.behavior.private(), "paired and bonded (identity key received", "say that it got the identity key");
    let gone = "no answer where it was seen (try 1), looking for the hearing aid again";
    says(case.behavior == Behavior::LateNewAddress, gone, "look for the hearing aid again after no answer");
    if matches!(case.behavior, Behavior::NewAddress | Behavior::LateNewAddress) {
        let new = regex(r"(?m)^asha: left new address (\S+)$").captures(aids).map(|c| c[1].to_string());
        if new.is_none_or(|new| new == *address) {
            failures.push("the hearing aid did not take a new address after the scan".into());
        }
    }
    let Asked { connections, updates, fast } = asked(capture);
    if connections.is_empty() || connections.iter().any(|c| *c != LINK) {
        failures.push(format!("LE connections not started at 20 ms, latency 10, 1 s: {connections:?}"));
    }
    let links = case.ears().len();
    if updates < links {
        failures.push(format!("{updates} request(s) for the 20 ms connection interval, expected {links}"));
    }
    if fast < links {
        failures.push("the 2M PHY was not asked for on every link".into());
    }
}

/// The stream to the headphones beside the hearing aid
fn judge_headphones(text: &str, failures: &mut Vec<String>) -> Option<String> {
    if !text.contains("plays beside this stream, 40 ms later") {
        failures.push("the delay was not taken".into());
    }
    // The status line tells what the hearing aid does
    for status in ["Connected. Connecting to the hearing aid...", "Connected. The hearing aid is playing too."] {
        if !text.contains(&format!("[Streaming] {status}")) {
            failures.push(format!("the status never said \"{status}\""));
        }
    }
    let Some(sent) = regex(r"Sent (\d+) media packets .* (\d+) dropped").captures(text) else {
        failures.push("no A2DP summary line".into());
        return None;
    };
    let [packets, dropped] = sent.extract().1.map(|n| n.parse::<u32>().unwrap_or_default());
    let least = SBC_PER_SECOND * BESIDE_SECONDS;
    if packets < least || dropped != 0 {
        failures.push(format!("A2DP: {packets} packets sent, {dropped} dropped, expected {least} or more and 0"));
    }
    Some(format!("A2DP {packets} packets"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hearing_aid::LEFT_ALONE;

    const CASE: HearingAidCase = LEFT_ALONE;
    const AIDS: &str = "asha: left status 2 16\nasha: left start codec=1 type=0 volume=-20 other=0\n\
                        asha: left stop frames=300 lost=0 bad=0\n";

    fn command(opcode: u16, parameters: &[u8]) -> Vec<u8> {
        let packet = [&opcode.to_le_bytes()[..], &[parameters.len() as u8], parameters].concat();
        [&(packet.len() as u32 + 9).to_be_bytes()[..], &[0; 8], &[COMMAND], &packet].concat()
    }

    fn numbers(numbers: &[u16]) -> Vec<u8> {
        numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    pub fn capture(interval: u16) -> Vec<u8> {
        let connect = [&[0; 13][..], &numbers(&[interval, interval, 10, 100, 0, 0])].concat();
        let update = numbers(&[1, 16, 16, 10, 100, 12, 12]);
        let commands = [(0x200D, &connect[..]), (0x2013, &update), (0x2032, &[1, 0, 0, 2, 2, 0, 0])];
        commands.iter().flat_map(|(opcode, parameters)| command(*opcode, parameters)).collect()
    }

    fn left(aids: &str, bluecaster: &str, capture: Vec<u8>) -> Left {
        let (aids, bluecaster) = (aids.to_string(), bluecaster.to_string());
        Left { aids, bluecaster, second: String::new(), capture, audio: vec![Vec::new()], address: String::new() }
    }

    const SENT: &str = "ASHA: left 300 sent, 0 dropped\n";
    /// No audio is there in any of these
    const NO_TONE: &str = "left: not the tone of its side (shares [(1000.00, 0.00), (1500.00, 0.00)])";

    #[test]
    fn each_thing_that_is_wrong_is_told() {
        let judged = |left: Left| judge(&CASE, &left).failures;
        assert_eq!(judged(left(AIDS, SENT, capture(16))), [NO_TONE]);
        for (from, to, why) in [
            ("volume=-20", "volume=-19", "left: started with codec=1 type=0 volume=-19 other=0"),
            ("codec=1", "codec=2", "left: started with codec=2"),
            ("status 2 16", "status 2 17", "left: not told about the 20 ms"),
            ("frames=300", "frames=200", "left: 200 SDUs, expected 250 to 325"),
            ("lost=0", "lost=1", "left: 1 SDUs lost"),
            ("bad=0", "bad=3", "left: 0 SDUs lost, 3 of another size"),
        ] {
            let failures = judged(left(&AIDS.replace(from, to), SENT, capture(16)));
            assert!(failures.len() == 2 && failures[0].starts_with(why), "{from}: {failures:?}");
        }
        let slider = HearingAidCase { change: Change::Volume, ..CASE };
        let slid = |aids: &str| judge(&slider, &left(aids, SENT, capture(16))).failures;
        assert_eq!(slid(AIDS), ["left: the volume slider did not reach it", NO_TONE]);
        assert_eq!(slid(&format!("{AIDS}asha: left volume 0\n")), [NO_TONE]);
        let dropped = format!("{AIDS}asha: left link dropped interval=16\n");
        assert!(judged(left(&dropped, SENT, capture(16)))[1].starts_with("links dropped"));
        assert!(judged(left(AIDS, SENT, capture(24)))[1].starts_with("LE connections not started at 20 ms"));
        assert_eq!(judged(left(AIDS, SENT, Vec::new())).len(), 4);
        let sent = SENT.replace("0 dropped", "2 dropped");
        assert!(judged(left(AIDS, &sent, capture(16)))[1].starts_with("BlueCaster dropped SDUs"));
        assert_eq!(judged(left("", SENT, capture(16))), ["the left hearing aid was not started"]);
    }

    #[test]
    fn shares_tell_tones_apart() {
        let tone = |hz: f64| move |n: usize| 8000.0 * (2.0 * std::f64::consts::PI * hz * n as f64 / RATE).sin();
        let one: Vec<i16> = (0..16000).map(|n| tone(1000.0)(n) as i16).collect();
        assert!(share(&one, 1000.0) > 0.99 && share(&one, 1500.0) < 0.01);
        let both: Vec<i16> = (0..16000).map(|n| (tone(1000.0)(n) + tone(1500.0)(n)) as i16).collect();
        assert!((share(&both, 1000.0) - 0.5).abs() < 0.01 && (share(&both, 1500.0) - 0.5).abs() < 0.01);
    }
}
