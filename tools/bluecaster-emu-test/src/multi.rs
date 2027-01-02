//! Several headphones at once: BlueCaster streams to one, and beside it to a
//! second one (`--also`). Each pair's capture is decoded on its own.

use std::time::Duration;

use bluecaster_emu_headset::codecs::Codec;
use bluecaster_emu_headset::description::Description;

use crate::case::{Heard, StreamCheck};
use crate::report::Report;
use crate::sink::devices::{Around, Devices, Phone, Recorded, SECOND_HEADSET_ADDRESS, record};
use crate::sink::{PHONE_DELAY_S, judge, start_core, words};
use crate::stage::{Outcome, Stage};
use crate::suites::multi_table::{CONFIGS, DURATION, Row, SWITCHES_FROM};
use crate::tone::{self, TEST_TONE};
use crate::{SINK_ADDRESS, checks, read_text, regex, replay, sound, wav};

/// The gap between the two streams that the delays ask for, and how far the
/// measured one may be off: a packet has 10 to 20 ms
const ALIGNED_S: f64 = 0.1;
const ALIGN_TOLERANCE_S: f64 = 0.04;
/// `--also-for` of the case
const JOINED_S: f64 = 4.0;
/// `--also-at` of the case whose first stream pauses
const JOINS_AT_S: f64 = 2.0;

pub fn config(name: &str) -> &'static str {
    let found = CONFIGS.iter().find(|(n, _)| *n == name);
    found.unwrap_or_else(|| panic!("{name}: no such configuration in the table")).1
}

/// The two pairs of headphones
fn headphones(row: &Row) -> [Description; 2] {
    let named = |name: &&str| Codec::ALL.into_iter().find(|c| c.name() == *name);
    let codecs = row.second_codecs.iter().map(|n| named(n).unwrap_or_else(|| panic!("{n}: no such codec")));
    let first = Description { delay_report: row.first_delay, ..Description::default() };
    let second = Description {
        name: "BlueCaster Test Sink 2".into(),
        codecs: Some(codecs.collect()),
        delay_report: row.second_delay,
        ..Description::default()
    };
    [first, second]
}

pub fn run(stage: &Stage, row: &Row) -> Result<Outcome, String> {
    let stream = match row.name {
        "multi-sink-tool" => Some(record(stage, "aac", stage.options.duration)?),
        "multi-relay" => Some(record(stage, "sbc", stage.options.duration)?),
        _ => None,
    };
    let relay = row.name == "multi-relay";
    let delay_s = if relay { PHONE_DELAY_S } else { 3.0 };
    let phone = stream.clone().map(|s| Phone { delay_s, ..Phone::plays(&[s]) });
    let [first, second] = headphones(row);
    let around = Around { headset: Some(first), second_headset: Some(second), phone, ..Around::default() };
    let mut devices = Devices::start(stage, &around)?;
    let duration = match &stream {
        Some(stream) if relay => (PHONE_DELAY_S + stream.seconds + 3.0) as u32,
        Some(_) => DURATION + 4,
        None => DURATION,
    };
    let mut args = words(&["--cli", "--hci-tcp", &devices.port(), "-d", SINK_ADDRESS]);
    args.extend(words(&["--also", SECOND_HEADSET_ADDRESS, "--test-tone", "--duration", &duration.to_string()]));
    args.extend(words(&["--hci-capture-keep", "audio", "--hci-capture", "{out}/bluecaster.pklg"]));
    args.extend(words(row.core));
    if stream.is_some() {
        args.extend(words(&["--a2dp-sink", "--sink-output", "{out}/sink-out.wav"]));
    }
    if relay {
        args.extend(words(&["-m", "bluetooth"]));
    }
    if row.name == "multi-own" {
        // The headphones of the stream itself: refused
        args.extend(words(&["--also", SINK_ADDRESS]));
    }
    let mut outcome = Outcome::default();
    let mut core = start_core(stage, "bluecaster", "config", &args, &[])?;
    judge::exited(core.finish(Duration::from_secs(u64::from(duration) + 90)), &mut outcome);
    devices.stop();
    judge_all(stage, row, duration, stream.as_ref(), &mut outcome);
    Ok(outcome)
}

fn judge_all(stage: &Stage, row: &Row, duration: u32, stream: Option<&Recorded>, outcome: &mut Outcome) {
    let log = read_text(&stage.out.join("bluecaster.log"));
    let (second, whole) = (SECOND_HEADSET_ADDRESS, f64::from(duration));
    if !log.contains(&format!("More headphones: {second} playing")) {
        outcome.failures.push("the second headphones never played".into());
    }
    let relayed = stream.filter(|_| row.name == "multi-relay").map(|s| s.seconds);
    let heard = relayed.map_or(Heard::Throughout, Heard::While);
    let one = |name: &str, capture: &str, check: StreamCheck, least: f64, outcome: &mut Outcome| {
        let mut own = Outcome::default();
        let report = checks::received(stage, &check, name, capture, &mut own);
        let audio = report.as_ref().and_then(|r| r.audio_s).unwrap_or_default();
        if report.is_some() && audio < least {
            own.failures.push(format!("only {audio} s of audio (at least {least:.1} expected)"));
        }
        judge::add(outcome, name, own);
        report
    };
    // `least` says how much there must be
    let check = |config_name| StreamCheck { heard, ..StreamCheck::of(config(config_name)) };
    let pauses = row.name == "multi-align-first";
    // Its tone is checked before and after the pause
    let first_heard = if pauses { Heard::Unchecked } else { heard };
    let first_check = StreamCheck { heard: first_heard, ..check(row.first) };
    let first = one("first", "sink.pklg", first_check, 0.9 * whole, outcome);
    let other = if row.name == "multi-switch" {
        // Auto's stream, then one of the codec chosen after it
        let both = StreamCheck { streams: 2, heard: Heard::Unchecked, ..check(SWITCHES_FROM) };
        let report = one("second", "sink2.pklg", both, 0.0, outcome);
        let text = read_text(&stage.out.join("second_report.txt"));
        let line = regex(r"(?m)Configuration : (.*)$");
        let last = line.captures_iter(&text).last().map(|c| c[1].to_string()).unwrap_or_default();
        if !regex(&format!("^(?:{})", config(row.second))).is_match(&last) {
            outcome.failures.push(format!("second: the last configuration is \"{last}\""));
        }
        report
    } else {
        let joined = match row.name {
            "multi-join-leave" => JOINED_S,
            _ if pauses => whole - JOINS_AT_S - 1.5,
            _ => whole - 1.5,
        };
        one("second", "sink2.pklg", check(row.second), 0.85 * joined, outcome)
    };
    judge_log(row, &log, &mut outcome.failures);
    match row.name {
        "multi-join-leave" => {
            if !read_text(&stage.out.join("sink2.log")).contains("link down") {
                outcome.failures.push("the second headphones' link did not go down after the removal".into());
            }
            let audio = other.as_ref().and_then(|r| r.audio_s).unwrap_or_default();
            if audio > JOINED_S + 1.5 {
                outcome.failures.push(format!("second: {audio} s of audio, removed {JOINED_S} s after joining"));
            }
        }
        "multi-align" => second_is_later(stage, other.as_ref(), outcome),
        "multi-align-first" => first_pauses(first.as_ref(), outcome),
        _ => {}
    }
    if let Some(stream) = stream {
        let phone = read_text(&stage.out.join("phone.log"));
        let mut tool = Outcome::default();
        let (judge, codec): (fn(&_, &_, &_, &_, _, &mut _), _) =
            if relayed.is_some() { (judge::relay, "SBC, ") } else { (judge::tool, "AAC, ") };
        judge(&stage.out, &log, &phone, codec, stream.packets, &mut tool);
        judge::add(outcome, "phone", tool);
    }
}

/// What BlueCaster has to say, and what it must not
fn judge_log(row: &Row, log: &str, failures: &mut Vec<String>) {
    failures.extend(row.logs.iter().filter(|l| !log.contains(**l)).map(|l| format!("no \"{l}\" in bluecaster.log")));
    // Auto never takes a codec with a high bit rate for them
    let never = ["more headphones: aptX HD (Auto", "more headphones: LDAC (Auto", "more headphones: SBC XQ (Auto"];
    let found = never.iter().chain(row.never).filter(|l| log.contains(**l));
    failures.extend(found.map(|l| format!("\"{l}\" in bluecaster.log")));
}

fn sound_of(report: Option<&Report>) -> Result<wav::Sound, String> {
    wav::read(report.and_then(|r| r.wav.as_deref()).ok_or("no decoded WAV")?)
}

/// The second stream starts with 100 ms of silence, sent in real time and not
/// in a burst
fn second_is_later(stage: &Stage, report: Option<&Report>, outcome: &mut Outcome) {
    let sound = match sound_of(report) {
        Ok(sound) => sound,
        Err(e) => return outcome.failures.push(format!("second: {e}")),
    };
    let Some(onset) = sound::onset(&sound) else { return outcome.failures.push("second: no tone".into()) };
    let silence = onset as f64 / f64::from(sound.rate);
    let arrival =
        std::fs::read(stage.out.join("sink2.pklg")).ok().and_then(|c| arrival_of(&replay::extract(&c)?, onset));
    let off = |s: f64| (s - ALIGNED_S).abs() > ALIGN_TOLERANCE_S;
    if off(silence) {
        outcome.failures.push(format!("second: the tone starts after {silence:.3} s of silence, not {ALIGNED_S} s"));
    }
    if arrival.is_none_or(off) {
        let arrival = arrival.map_or("never".into(), |s| format!("{s:.3} s into the stream"));
        outcome.failures.push(format!("second: the tone arrived {arrival}, not {ALIGNED_S} s"));
    }
    let arrival = arrival.unwrap_or_default();
    outcome.detail +=
        &format!(" | second: tone after {silence:.3} s of silence, arriving {arrival:.3} s into its stream");
}

/// When the SBC packet with this sample arrived, from the first one on
fn arrival_of(stream: &replay::Replay, sample: usize) -> Option<f64> {
    const RTP_HEADER: usize = 12;
    /// 16 blocks of 8 subbands
    const FRAME: usize = 128;
    let mut samples = 0;
    let found = stream.packets.iter().find(|(_, packet)| {
        samples += packet.get(RTP_HEADER).map_or(0, |head| usize::from(head & 0x0F)) * FRAME;
        samples > sample
    });
    found.map(|(time, _)| *time)
}

/// The first stream pauses once for 100 ms when the second one joins, and has
/// the tone before and after it
fn first_pauses(report: Option<&Report>, outcome: &mut Outcome) {
    match sound_of(report) {
        Ok(sound) => judge_pause(&sound, outcome),
        Err(e) => outcome.failures.push(format!("first: {e}")),
    }
}

fn judge_pause(sound: &wav::Sound, outcome: &mut Outcome) {
    /// The block that the pause cuts off
    const EDGE_S: f64 = 0.1;
    let pause = sound::longest_pause(sound);
    let seconds = |samples: usize| samples as f64 / f64::from(sound.rate);
    let (start, length) = (seconds(pause.start), seconds(pause.len()));
    outcome.detail += &format!(" | first: a pause of {length:.3} s after {start:.1} s");
    if (length - ALIGNED_S).abs() > ALIGN_TOLERANCE_S {
        return outcome.failures.push(format!("first: longest pause {length:.3} s, expected {ALIGNED_S} s"));
    }
    if start < JOINS_AT_S - 0.5 {
        outcome.failures.push(format!("first: paused after {start:.1} s, before the second one joined"));
    }
    let tones = TEST_TONE.each_ref().map(std::slice::from_ref);
    let parts = [
        ("before", 0..pause.start, [tone::MAX_START_GAP_S, EDGE_S]),
        ("after", pause.end..sound.length(), [EDGE_S, judge::END_GAP_S]),
    ];
    for (when, part, gaps) in parts {
        let channels = sound.channels.iter().map(|c| c[part.clone()].to_vec()).collect();
        let (ok, notes) = tone::check_stream_of(&wav::Sound { rate: sound.rate, channels }, &tones, gaps);
        if !ok {
            outcome.failures.push(format!("first: {when} the pause: {notes}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suites::multi_table::ROWS;

    #[test]
    fn every_row_names_known_codecs_and_configurations() {
        for row in ROWS {
            let [first, second] = headphones(row);
            assert_eq!(first.codecs, None);
            assert_eq!(second.codecs.map(|c| c.len()), Some(row.second_codecs.len()), "{}", row.name);
            assert!(!config(row.first).is_empty() && !config(row.second).is_empty());
        }
    }

    #[test]
    fn the_first_stream_pauses_once() {
        const RATE: u32 = 48000;
        // The tone goes on where it stopped, after each pause
        let judged = |parts: &[(f64, bool)]| {
            let mut played = 0;
            let mut channels = vec![Vec::new(), Vec::new()];
            for &(seconds, loud) in parts {
                let count = (seconds * f64::from(RATE)) as usize;
                for (channel, freq) in channels.iter_mut().zip([1000.0, 1500.0]) {
                    let at = |i: usize| (std::f64::consts::TAU * freq * i as f64 / f64::from(RATE)).sin() * 0.5;
                    channel.extend((played..played + count).map(|i| if loud { at(i) } else { 0.0 }));
                }
                played += if loud { count } else { 0 };
            }
            let mut outcome = Outcome::default();
            judge_pause(&wav::Sound { rate: RATE, channels }, &mut outcome);
            outcome.failures
        };
        assert_eq!(judged(&[(2.03, true), (0.1, false), (5.9, true)]), Vec::<String>::new());
        // None, too long, too early, and a second one
        for wrong in [
            &[(8.0, true)][..],
            &[(0.1, false), (8.0, true)],
            &[(2.0, true), (0.3, false), (5.7, true)],
            &[(1.1, true), (0.1, false), (6.8, true)],
            &[(2.0, true), (0.1, false), (2.0, true), (0.09, false), (3.8, true)],
        ] {
            assert_eq!(judged(wrong).len(), 1, "{wrong:?}");
        }
    }

    #[test]
    fn a_sample_is_found_in_its_packet() {
        let packet = |frames: u8| [&[0x80; 12][..], &[frames]].concat();
        let stream = replay::Replay { codec: vec![], packets: vec![(0.0, packet(2)), (0.05, packet(2))] };
        assert_eq!(arrival_of(&stream, 255), Some(0.0));
        assert_eq!(arrival_of(&stream, 256), Some(0.05));
        assert_eq!(arrival_of(&stream, 512), None);
    }

    #[test]
    fn what_auto_must_not_take_is_noticed() {
        let row = ROWS.iter().find(|r| r.name == "multi-codecs").expect("the case");
        let judge = |log: &str| {
            let mut failures = Vec::new();
            judge_log(row, log, &mut failures);
            failures
        };
        let good = "more headphones: AAC (Auto, Modest budget)";
        assert_eq!(judge(good), Vec::<String>::new());
        assert_eq!(judge("").len(), 1);
        assert_eq!(judge(&format!("{good}\nmore headphones: LDAC (Auto, x)")).len(), 1);
    }
}
