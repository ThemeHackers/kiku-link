//! What must be true of every broadcast, from the lines of its receivers, the
//! notes of BlueCaster's adapter and BlueCaster's log.

use std::collections::{BTreeMap, BTreeSet};

use super::{AuracastCase, Broadcast, NAME};
use crate::regex;
use crate::sink::devices::SECOND_ADDRESS;
use crate::stage::Outcome;
use crate::watch::Noted;

/// SDUs a stream has each second
const PER_SECOND: u32 = 100;
/// ... and those that a receiver must get: it needs a moment to find them
const LEAST_PER_SECOND: u32 = 80;
/// An assisted receiver is found, paired and told first. It plays this long
const ASSISTED_SECONDS: u32 = 5;
const SDU_INTERVAL_US: u64 = 10_000;
/// Of a Public Broadcast Announcement (PBP 1.0, 4.1.1)
const ENCRYPTED: u32 = 0x01;
const STANDARD_QUALITY: u32 = 0x02;
const HIGH_QUALITY: u32 = 0x04;

const PROCESS_ENDED: &str = r"Auracast assistant: the second adapter's process ended \(exit (?:code|status): 0\)";

/// What a case left behind
#[derive(Debug, Clone, Default)]
pub struct Left {
    /// The log of each broadcast's receiver
    pub sinks: Vec<String>,
    /// ... and of each assisted one
    pub receivers: Vec<String>,
    pub bluecaster: String,
    pub noted: Noted,
}

/// By number of the stream: the digest of the SDU that is compared
type Digests = BTreeMap<u32, String>;

fn number(text: &str) -> u32 {
    text.parse().unwrap_or(u32::MAX)
}

fn all<const N: usize>(pattern: &str, text: &str) -> Vec<[String; N]> {
    regex(pattern).captures_iter(text).map(|c| c.extract().1.map(String::from)).collect()
}

fn first<const N: usize>(pattern: &str, text: &str) -> Option<[String; N]> {
    all(pattern, text).into_iter().next()
}

fn digests(log: &str) -> Digests {
    all(r"BIS (\d+): SDU \d+: ([0-9a-f]+)", log).into_iter().map(|[stream, d]| (number(&stream), d)).collect()
}

/// What a receiver got of a stream
struct Got {
    stream: u32,
    count: u32,
    /// The lengths of its SDUs
    octets: String,
    /// Said only if there are any
    gaps: String,
}

fn counts(line: &str) -> Vec<Got> {
    let got = |[stream, count, octets, gaps]: [String; 4]| Got {
        stream: number(&stream),
        count: number(&count),
        octets,
        gaps,
    };
    // The last one always takes part, maybe empty
    all(r"BIS (\d+): (\d+) SDUs of ([\d/]*) octets((?: \(\d+ sequence gaps\))?)", line).into_iter().map(got).collect()
}

impl Got {
    fn failures(&self, octets: u32, least: u32) -> Vec<String> {
        let Got { stream, count, octets: got, gaps } = self;
        let mut failures = Vec::new();
        if *got != octets.to_string() || !gaps.is_empty() {
            failures.push(format!("BIS {stream}: SDUs of {got} octets{gaps}, expected {octets} without gaps"));
        }
        if *count < least {
            failures.push(format!("BIS {stream}: only {count} SDUs, expected {least}"));
        }
        failures
    }
}

/// What a broadcast told of itself, for a comparison with the others
#[derive(Default)]
struct Heard {
    id: Option<u32>,
    presentation_delay: Option<u32>,
    digests: Digests,
}

fn broadcast(case: &AuracastCase, b: &Broadcast, log: &str, seconds: u32, failures: &mut Vec<String>) -> Heard {
    let mut heard = Heard::default();
    let encrypted = case.code.is_some();
    let secret = if encrypted { "encrypted" } else { "open" };
    let mut wrong = |what: String| failures.push(what);

    let found = first(r#"broadcast from \S+ SID \d+: Broadcast ID 0x([0-9A-F]{6}), Broadcast Name "(.*)""#, log);
    let Some([id, name]) = found else {
        wrong("found no broadcast".into());
        return heard;
    };
    heard.id = u32::from_str_radix(&id, 16).ok();
    if name.strip_prefix(NAME) != Some(b.suffix) {
        wrong(format!("Broadcast Name \"{name}\", expected \"{NAME}{}\"", b.suffix));
    }
    let quality = if b.rate == 48000 { HIGH_QUALITY } else { STANDARD_QUALITY };
    let features = quality | if encrypted { ENCRYPTED } else { 0 };
    match first(r"Public Broadcast Announcement: features (\w+)", log) {
        Some([told]) if told == format!("0x{features:02X}") => {}
        told => wrong(format!("features of the Public Broadcast Announcement {told:?}, expected 0x{features:02X}")),
    }

    let Some([delay, count]) = first(r"BASE: presentation delay (\d+) us, (\d+) subgroup", log) else {
        wrong("no BASE".into());
        return heard;
    };
    heard.presentation_delay = delay.parse().ok();
    let sizes = b.subgroups();
    let subgroups: Vec<[String; 2]> = all(r"BASE subgroup \d+: .*?metadata (.*), (\d+) BIS", log);
    let configured: Vec<[String; 1]> = all(r"BASE subgroup \d+: (\S+, \d+ Hz, \d+ us, \d+ octets),", log);
    if number(&count) as usize != sizes.len() || subgroups.len() != sizes.len() || configured.len() != sizes.len() {
        wrong(format!("BASE with {count} subgroup(s), expected {}", sizes.len()));
    }
    let expected = format!("LC3, {} Hz, {SDU_INTERVAL_US} us, {} octets", b.rate, b.octets);
    let each = subgroups.iter().zip(&configured).zip(&sizes);
    for (i, (([metadata, streams], [configured]), size)) in each.enumerate() {
        if *configured != expected {
            wrong(format!("BASE subgroup {}: {configured}, expected {expected}", i + 1));
        }
        if number(streams) as usize != *size {
            wrong(format!("BASE subgroup {}: {streams} BIS, expected {size}", i + 1));
        }
        if let Some(label) = b.labels.get(i).filter(|label| !metadata.contains(*label)) {
            wrong(format!("BASE subgroup {}: metadata \"{metadata}\" without the label \"{label}\"", i + 1));
        }
    }
    let told: Vec<[String; 2]> = all(r"BASE BIS (\d+): allocation (\S+)", log);
    let allocation = |a: u32| if a == 0 { "none".to_string() } else { format!("0x{a:x}") };
    let expected: Vec<[String; 2]> =
        b.streams.iter().enumerate().map(|(i, (a, _))| [(i + 1).to_string(), allocation(*a)]).collect();
    if told != expected {
        wrong(format!("allocations {told:?}, expected {expected:?}"));
    }

    let expected = [b.streams.len().to_string(), b.octets.to_string(), secret.to_string()];
    match first(r"BIGInfo: (\d+) BIS, .*?max SDU (\d+), .*?, (encrypted|open)", log) {
        Some(told) if told == expected => {}
        told => wrong(format!("BIGInfo (BIS, max SDU, encryption) {told:?}, expected {expected:?}")),
    }
    if !log.contains("BIG sync established") {
        wrong("no BIG sync".into());
        return heard;
    }
    let Some([line]) = first(r"BIG sync lost \(reason 0x[0-9A-F]{2}\): (.*)", log) else {
        wrong("the BIG did not end (no \"BIG sync lost\")".into());
        return heard;
    };
    let got = counts(&line);
    if got.len() != b.streams.len() {
        wrong(format!("SDUs on {} BIS, expected {}", got.len(), b.streams.len()));
    }
    got.iter().flat_map(|g| g.failures(b.octets, LEAST_PER_SECOND * seconds)).for_each(&mut wrong);
    if got.iter().any(|g| g.count != got[0].count) {
        wrong(format!("its BIS did not get the same number of SDUs: {line}"));
    }
    heard.digests = digests(log);
    if heard.digests.len() != b.streams.len() {
        wrong(format!("digests of {} BIS, expected {}", heard.digests.len(), b.streams.len()));
    }
    heard
}

/// The same part of the tone is the same data, another one is not
fn compare_audio(heard: &[(&Broadcast, Heard)], failures: &mut Vec<String>) {
    // Per configuration and part, for only the same configuration compares
    let mut parts: BTreeMap<(u32, u32), BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
    for (b, heard) in heard {
        let of = parts.entry((b.rate, b.octets)).or_default();
        for (i, (_, part)) in b.streams.iter().enumerate() {
            of.entry(part).or_default().extend(heard.digests.get(&(i as u32 + 1)).map(String::as_str));
        }
    }
    for ((rate, _), parts) in &parts {
        for (part, seen) in parts {
            if seen.len() > 1 {
                failures.push(format!("{rate} Hz: the BIS with {part} carry different audio in the same SDU"));
            }
            // Of a subwoofer too: the crossover changes it, and so does the
            // mix of a centre
            let others = ["L", "R"].iter().filter(|other| *other != part && !(*part == "R" && **other == "L"));
            for other in others {
                if parts.get(other).is_some_and(|others| !others.is_disjoint(seen)) {
                    failures.push(format!("{rate} Hz: BIS with {part} and with {other} carry the same audio"));
                }
            }
        }
    }
}

/// A receiver that was told to play `stream`; `expected` is the digest that
/// the broadcast's own receiver has. Returns how many SDUs it got
fn assisted(stream: u8, octets: u32, expected: Option<&String>, log: &str, failures: &mut Vec<String>) -> u32 {
    let mut wrong = |what: String| failures.push(what);
    for (what, pattern) in [("connected to", r"assistant (\S+) connected"), ("told", r"(\S+) wrote ")] {
        let by: BTreeSet<String> = all(pattern, log).into_iter().map(|[address]| address).collect();
        if by != BTreeSet::from([SECOND_ADDRESS.to_string()]) {
            wrong(format!("{what} by {by:?}, expected {SECOND_ADDRESS}"));
        }
    }
    // Its stream alone, then nothing, then the source is taken away
    let told: Vec<String> =
        all(r"wrote (ADD_SOURCE.*|MODIFY_SOURCE.*|REMOVE_SOURCE.*)", log).into_iter().map(|[op]| op).collect();
    let want =
        [format!("ADD_SOURCE PA 2, BIS {stream}"), "MODIFY_SOURCE PA 0, BIS none".into(), "REMOVE_SOURCE".into()];
    if told != want {
        wrong(format!("told {told:?}, expected {want:?}"));
    }
    let synced: Vec<[String; 1]> = all(r"BIG sync established: (.*)", log);
    let alone = |[line]: &[String; 1]| all(r"BIS (\d+) ->", line) == [[stream.to_string()]];
    if synced.len() != 1 || !synced.iter().all(alone) {
        wrong(format!("BIG sync {synced:?}, expected one with BIS {stream} alone"));
    }
    let played = first(r"playing ended: (.*)", log).map(|[line]| counts(&line)).unwrap_or_default();
    match &played[..] {
        [got] => got.failures(octets, PER_SECOND * ASSISTED_SECONDS).into_iter().for_each(&mut wrong),
        _ => wrong("the assistant did not take it off its one stream".into()),
    }
    let got = digests(log);
    let same = |(&of, digest): (&u32, &String)| of == u32::from(stream) && Some(digest) == expected;
    if got.len() != 1 || !got.iter().all(same) {
        wrong(format!("digest {got:?}, the broadcast's receiver has {expected:?} of BIS {stream}"));
    }
    played.iter().map(|g| g.count).sum()
}

pub fn judge(case: &AuracastCase, seconds: u32, left: &Left) -> Outcome {
    let mut failures = Vec::new();
    // Says whose failures they are, with the problems the receiver saw
    let of = |who: String, log: &str, wrong: Vec<String>| {
        let problems = all(r"problem: (.*)", log).into_iter().map(|[problem]| problem);
        wrong.into_iter().chain(problems).map(|f| format!("{who}: {f}")).collect::<Vec<_>>()
    };
    let nothing = String::new();
    let mut heard = Vec::new();
    for (i, b) in case.broadcasts.iter().enumerate() {
        let log = left.sinks.get(i).unwrap_or(&nothing);
        let mut wrong = Vec::new();
        heard.push((b, broadcast(case, b, log, seconds, &mut wrong)));
        failures.extend(of(format!("receiver of \"{NAME}{}\"", b.suffix), log, wrong));
    }
    let ids: Vec<u32> = heard.iter().filter_map(|(_, h)| h.id).collect();
    if ids.windows(2).any(|pair| pair[1] != pair[0] + 1) {
        failures.push(format!("Broadcast_IDs {ids:06X?} do not count up"));
    }
    let delays: BTreeSet<u32> = heard.iter().filter_map(|(_, h)| h.presentation_delay).collect();
    if delays.len() > 1 {
        failures.push(format!("the broadcasts announce different presentation delays: {delays:?}"));
    }
    compare_audio(&heard, &mut failures);

    // By number: in the order of the broadcasts
    let mut groups = left.noted.groups.clone();
    groups.sort_by_key(|g| g.number);
    if groups.len() != case.broadcasts.len() {
        failures.push(format!("{} BIGs were created, expected {}", groups.len(), case.broadcasts.len()));
    }
    for (g, b) in groups.iter().zip(case.broadcasts) {
        let got = (g.streams, g.sdu_interval_us, g.max_sdu, g.retransmissions, g.encrypted);
        let streams = b.streams.len() as u64;
        let want = (streams, SDU_INTERVAL_US, b.octets.into(), case.retransmissions.into(), case.code.is_some());
        if got != want {
            let what = "(BIS, SDU interval, max SDU, RTN, encryption)";
            failures.push(format!("BIG {}: {what} {got:?}, expected {want:?}", g.number));
        }
    }
    failures.extend(left.noted.late.failures());

    for text in ["Auracast: stopped"].iter().chain(case.logs) {
        if !left.bluecaster.contains(text) {
            failures.push(format!("bluecaster.log: no \"{text}\""));
        }
    }
    let streams: usize = case.broadcasts.iter().map(|b| b.streams.len()).sum();
    let mut detail = format!("{} broadcast(s), {streams} BIS", case.broadcasts.len());
    let sending = r"LE Audio: stopped sending: (\d+) SDU sets .*?(\d+) silence, (\d+) underruns";
    match first(sending, &left.bluecaster) {
        Some([sets, silence, underruns]) => {
            detail += &format!(", {sets} SDU sets ({silence} silence, {underruns} underruns)");
        }
        None => failures.push("no \"LE Audio: stopped sending\" statistics in bluecaster.log".into()),
    }

    let mut played = Vec::new();
    for (i, &stream) in case.assisted.iter().enumerate() {
        let log = left.receivers.get(i).unwrap_or(&nothing);
        let (b, own) = &heard[0];
        let mut wrong = Vec::new();
        let count = assisted(stream, b.octets, own.digests.get(&stream.into()), log, &mut wrong);
        failures.extend(of(format!("assisted receiver {}", i + 1), log, wrong));
        played.push(format!("BIS {stream}: {count} SDUs"));
    }
    if !case.assisted.is_empty() {
        if !regex(PROCESS_ENDED).is_match(&left.bluecaster) {
            failures.push("the assistants' process did not end by itself with exit code 0".into());
        }
        detail += &format!(", receivers told on the second adapter: {}", played.join(", "));
    }
    Outcome { failures, detail, ..Outcome::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suites::auracast::CASES;
    use crate::watch::{Group, Late};

    fn case(name: &str) -> AuracastCase {
        CASES.iter().find(|(n, _)| n.strip_prefix("auracast-") == Some(name)).expect("a case").1
    }

    /// A digest for each part of the tone
    fn digest(part: &str) -> String {
        part.bytes().map(|b| format!("{b:x}")).collect()
    }

    /// The lines of a receiver of the broadcast
    fn heard(case: &AuracastCase, b: &Broadcast, id: u32) -> String {
        let features = if b.rate == 48000 { 4 } else { 2 } + u32::from(case.code.is_some());
        let (suffix, count, octets) = (b.suffix, b.streams.len(), b.octets);
        let mut log = format!(
            "broadcast from 00:A2:D0:00:00:01 SID 1: Broadcast ID 0x{id:06X}, Broadcast Name \"{NAME}{suffix}\"\n\
             Public Broadcast Announcement: features 0x{features:02X}, metadata none\n\
             BASE: presentation delay 40000 us, {} subgroup(s)\n",
            b.subgroups().len()
        );
        for (i, size) in b.subgroups().iter().enumerate() {
            let label = b.labels.get(i).map_or("none".into(), |label| format!("program info \"{label}\""));
            log += &format!(
                "BASE subgroup {}: LC3, {} Hz, 10000 us, {octets} octets, 1 block(s) per SDU, metadata {label}, {size} BIS\n",
                i + 1,
                b.rate
            );
        }
        for (i, (allocation, _)) in b.streams.iter().enumerate() {
            let allocation = if *allocation == 0 { "none".into() } else { format!("0x{allocation:x}") };
            log += &format!("BASE BIS {}: allocation {allocation}\n", i + 1);
        }
        let secret = if case.code.is_some() { "encrypted" } else { "open" };
        log += &format!("BIGInfo: {count} BIS, NSE 4, max SDU {octets}, PHY 2M, unframed, {secret}\n");
        log += "BIG sync established: BIS 1 -> 0x0010\n";
        for (i, (_, part)) in b.streams.iter().enumerate() {
            log += &format!("BIS {}: SDU 300: {}\n", i + 1, digest(part));
        }
        let got: Vec<_> = (1..=count).map(|i| format!("BIS {i}: 1200 SDUs of {octets} octets")).collect();
        log + &format!("BIG sync lost (reason 0x16): {}\n", got.join(", "))
    }

    fn told(case: &AuracastCase, stream: u8) -> String {
        let part = case.broadcasts[0].streams[usize::from(stream) - 1].1;
        format!(
            "assistant {SECOND_ADDRESS} connected\n{SECOND_ADDRESS} wrote ADD_SOURCE PA 2, BIS {stream}\n\
             BIG sync established: BIS {stream} -> 0x0010\nBIS {stream}: SDU 300: {}\n\
             {SECOND_ADDRESS} wrote MODIFY_SOURCE PA 0, BIS none\n\
             playing ended: BIS {stream}: 700 SDUs of 120 octets\n{SECOND_ADDRESS} wrote REMOVE_SOURCE\n",
            digest(part)
        )
    }

    /// What a good run leaves
    fn left(case: &AuracastCase) -> Left {
        let groups = case.broadcasts.iter().enumerate().map(|(i, b)| Group {
            number: i as u64 + 1,
            streams: b.streams.len() as u64,
            sdu_interval_us: 10_000,
            max_sdu: b.octets.into(),
            retransmissions: case.retransmissions.into(),
            encrypted: case.code.is_some(),
        });
        let mut bluecaster = "Auracast: stopped\n\
             LE Audio: stopped sending: 1200 SDU sets (12 s), 10 silence, 0 underruns\n\
             Auracast assistant: the second adapter's process ended (exit code: 0)\n"
            .to_string();
        case.logs.iter().for_each(|log| bluecaster += log);
        Left {
            sinks: case.broadcasts.iter().zip(0xABC..).map(|(b, id)| heard(case, b, id)).collect(),
            receivers: case.assisted.iter().map(|&stream| told(case, stream)).collect(),
            bluecaster,
            noted: Noted { late: Late::default(), groups: groups.collect() },
        }
    }

    #[test]
    fn every_case_can_pass() {
        for (name, case) in CASES {
            let outcome = judge(case, 12, &left(case));
            assert_eq!(outcome.failures, Vec::<String>::new(), "{name}");
        }
        let detail = judge(&case("assist-adapter2"), 12, &left(&case("assist-adapter2"))).detail;
        let expected = "1 broadcast(s), 4 BIS, 1200 SDU sets (10 silence, 0 underruns), \
                        receivers told on the second adapter: BIS 1: 700 SDUs, BIS 4: 700 SDUs";
        assert_eq!(detail, expected);
    }

    /// The failures if `from` was `to` in the log of the last receiver
    fn sink_with(name: &str, from: &str, to: &str) -> Vec<String> {
        let case = case(name);
        let mut left = left(&case);
        let log = left.sinks.last_mut().expect("a receiver");
        assert!(log.contains(from), "{from}");
        *log = log.replace(from, to);
        judge(&case, 12, &left).failures
    }

    #[test]
    fn a_wrong_broadcast_fails() {
        for (name, from, to, why) in [
            ("stereo", "broadcast from", "", "found no broadcast"),
            ("split", "test R", "test X", "Broadcast Name"),
            ("stereo", "features 0x04", "features 0x02", "features of the Public"),
            ("encrypted", "features 0x05", "features 0x04", "features of the Public"),
            ("stereo", "BASE: ", "", "no BASE"),
            ("stereo", "1 subgroup(s)", "2 subgroup(s)", "BASE with 2 subgroup(s)"),
            ("stereo", "48000 Hz", "44100 Hz", "expected LC3, 48000 Hz"),
            ("stereo", "LC3,", "codec 5,", "BASE with 1 subgroup(s)"),
            ("stereo", ", 2 BIS\n", ", 1 BIS\n", "BASE subgroup 1: 1 BIS"),
            ("matrix-rear-subgroups", "Rear left", "Rear", "without the label"),
            ("matrix-single-located", "0x20", "0x40", "allocations"),
            ("stereo", "BIGInfo: 2", "BIGInfo: 1", "BIGInfo"),
            ("encrypted", "unframed, encrypted", "unframed, open", "BIGInfo"),
            ("stereo", "BIG sync established", "BIG sync failed", "no BIG sync"),
            ("stereo", "BIG sync lost", "", "the BIG did not end"),
            ("stereo", "1200 SDUs of 120", "1200 SDUs of 60/120", "SDUs of 60/120 octets"),
            ("stereo", "BIS 2: 1200 SDUs of 120 octets", "BIS 2: 1200 SDUs of 120 octets (1 sequence gaps)", "gaps"),
            ("stereo", "1200 SDUs", "900 SDUs", "only 900 SDUs, expected 960"),
            ("stereo", "BIS 2: 1200", "BIS 2: 1199", "the same number of SDUs"),
            ("stereo", "BIS 2: SDU", "", "digests of 1 BIS"),
            ("stereo", "SDU 300: 52", "SDU 300: 4c", "BIS with L and with R carry the same audio"),
            ("matrix-single-2-1-mono", "SDU 300: 53", "SDU 300: 52", "BIS with S and with R carry the same audio"),
            ("matrix-single-3-1", "SDU 300: 43", "SDU 300: 4c", "BIS with C and with L carry the same audio"),
            ("matrix-pairs", "SDU 300: 4c", "SDU 300: 4d", "BIS with L carry different audio"),
            ("split", "0x000ABD", "0x000ABE", "do not count up"),
            ("split", "40000 us", "30000 us", "different presentation delays"),
            ("stereo", "BIGInfo", "problem: a bad BASE\nBIGInfo", "a bad BASE"),
        ] {
            let failures = sink_with(name, from, to);
            assert!(failures.iter().any(|f| f.contains(why)), "{name}, {to}: {failures:?}");
        }
    }

    #[test]
    fn a_wrong_group_or_log_fails() {
        let case = case("encrypted");
        let changed = |change: fn(&mut Left)| {
            let mut left = left(&case);
            change(&mut left);
            judge(&case, 12, &left).failures
        };
        assert_eq!(changed(|_| {}), Vec::<String>::new());
        for (change, why) in [
            ((|l| l.noted.groups[0].retransmissions = 2) as fn(&mut Left), "BIG 1: (BIS"),
            (|l| l.noted.groups[0].encrypted = false, "BIG 1: (BIS"),
            (|l| l.noted.groups[0].sdu_interval_us = 7500, "BIG 1: (BIS"),
            (|l| l.noted.groups.clear(), "0 BIGs were created"),
            (|l| l.noted.late.add(0x10, 0.001), "stream 0x10: 1 SDU(s)"),
            (|l| l.bluecaster = l.bluecaster.replace("Auracast: stopped", ""), "no \"Auracast: stopped\""),
            (|l| l.bluecaster = l.bluecaster.replace("stopped sending", ""), "statistics"),
            (|l| l.sinks.clear(), "found no broadcast"),
        ] {
            let failures = changed(change);
            assert!(failures.len() == 1 && failures[0].contains(why), "{why}: {failures:?}");
        }
    }

    #[test]
    fn a_receiver_told_something_else_fails() {
        let case = case("assist-adapter2");
        for (from, to, why) in [
            ("assistant 00:A2:D0:00:00:04", "assistant 00:A2:D0:00:00:01", "connected to by"),
            ("00:A2:D0:00:00:04 wrote", "00:A2:D0:00:00:01 wrote", "told by"),
            ("PA 2, BIS 4", "PA 2, BIS 3", "told ["),
            ("wrote REMOVE_SOURCE", "wrote", "told ["),
            ("BIS 4 -> 0x0010", "BIS 3 -> 0x0010, BIS 4 -> 0x0011", "BIG sync"),
            ("playing ended", "BIG sync lost", "did not take it off"),
            ("700 SDUs", "499 SDUs", "only 499 SDUs"),
            ("SDU 300: 52", "SDU 300: 4c", "digest"),
        ] {
            let mut left = left(&case);
            assert!(left.receivers[1].contains(from), "{from}");
            left.receivers[1] = left.receivers[1].replace(from, to);
            let failures = judge(&case, 12, &left).failures;
            assert!(failures.iter().any(|f| f.starts_with("assisted receiver 2: ") && f.contains(why)), "{failures:?}");
        }
        let mut left = left(&case);
        left.bluecaster = left.bluecaster.replace("exit code: 0", "exit code: 1");
        assert_eq!(
            judge(&case, 12, &left).failures,
            ["the assistants' process did not end by itself with exit code 0"]
        );
    }
}
