//! What must be true of a keyboard case. Counts BlueCaster prints, its log,
//! its HCI capture and what the device saw are compared with each other.

use std::collections::{BTreeMap, BTreeSet};

use super::captured::{self, CONTROL_PSM, Channel, End, INTERRUPT_PSM};
use super::{
    CONFIRM_SECONDS, Drop, EARLY_REPORT, Evidence, HidCase, Kind, LIGHTS_REPORT, SCRIPT, SCRIPT_EVENTS, Special, counts,
};
use crate::regex;
use crate::stage::Outcome;

/// Printed for a test over an emulated adapter only
pub const PASSKEY_LINE: &str = r"(?m)^hid passkey shown (\d{6})$";
/// Lines about keyboards and mice, in which no address may be
const HID_LINES: &str = r"(?i)\bhid\b|keyboards? (and|or) m";
/// PSM not supported
const UNKNOWN_PSM: u16 = 2;
/// The services of LE Audio in a PC's GATT server: volume, coordinated sets,
/// media and call control, broadcast scan, capabilities, streams and more
const LE_AUDIO_SERVICES: [&str; 16] = [
    "1843", "1844", "1845", "1846", "1848", "1849", "184B", "184C", "184D", "184E", "184F", "1850", "1853", "1855",
    "1856", "1858",
];

struct Judge<'a> {
    case: &'a HidCase,
    evidence: &'a Evidence,
    failures: Vec<String>,
}

pub fn judge(case: &HidCase, evidence: &Evidence) -> Outcome {
    let mut judge = Judge { case, evidence, failures: Vec::new() };
    if !evidence.exit.ok() {
        judge.fail(format!("BlueCaster exited with {} (see bluecaster.log)", evidence.exit));
    }
    let detail = if case.special == Special::Off { judge.off() } else { judge.on() };
    Outcome { failures: judge.failures, detail, skipped: None }
}

/// The lines of the device in the list of keyboards, and in the usual one
pub fn scans(on: &[String], off: &[String], off_log: &str) -> Vec<String> {
    let mut failures = Vec::new();
    if !on.iter().any(|l| l.contains("(LE keyboard or mouse, public)")) {
        failures.push(format!("--hid-scan did not list the device as an LE keyboard or mouse ({on:?})"));
    }
    if !off.is_empty() {
        failures.push(format!("listed with keyboards and mice off: {off:?}"));
    }
    if !off_log.contains("LE Audio: scanning beside the classic scan") {
        failures.push("the LE Audio scan did not run (no LE scan to leave the device out of)".into());
    }
    failures
}

impl Judge<'_> {
    fn fail(&mut self, failure: impl Into<String>) {
        self.failures.push(failure.into());
    }

    fn check(&mut self, right: bool, failure: impl Into<String>) {
        if !right {
            self.fail(failure);
        }
    }

    /// BlueCaster's log must have a text
    fn says(&mut self, text: &str) {
        self.check(self.evidence.log.contains(text), format!("bluecaster.log: \"{text}\" missing"));
    }

    /// With keyboards and mice off, BlueCaster has no such service
    fn off(&mut self) -> String {
        let channels = captured::channels(&self.evidence.capture);
        let control = channels.get(&CONTROL_PSM).copied();
        let expected = Channel { by_bluecaster: false, end: End::Result(UNKNOWN_PSM) };
        self.check(control == Some(expected), format!("the control channel: {control:?}, expected {expected:?}"));
        self.check(!channels.contains_key(&INTERRUPT_PSM), "an interrupt channel was asked for");
        self.device_was_refused();
        self.check(!regex("(?m)^hid").is_match(&self.evidence.log), "HID lines from a core without --hid-*");
        format!("control channel {control:?}")
    }

    fn device_was_refused(&mut self) {
        let refused = &self.evidence.told.refused;
        let right = refused.as_ref().is_some_and(|r| r.contains("the control channel"));
        self.check(right, format!("the device was not refused its control channel ({refused:?})"));
    }

    fn on(&mut self) -> String {
        let (case, evidence) = (self.case, self.evidence);
        let lines: Vec<_> = evidence.log.lines().filter(|l| l.starts_with("hid: t=")).map(counts).collect();
        let Some(last) = evidence.log.lines().find(|l| l.starts_with("hid final:")).map(counts) else {
            self.fail("no \"hid final:\" line (see bluecaster.log)");
            return "no counts".into();
        };
        let mut detail: Vec<_> = last.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut expected = BTreeMap::from([("injected", 0), ("blocked", 0), ("undecoded", 0)]);
        let peak = lines.iter().filter_map(|c| c.get("connected")).max().copied().unwrap_or(0);
        let nothing = matches!(case.special, Special::NotListed | Special::Silent);
        if nothing {
            expected.extend([("connected", 0), ("reports", 0), ("events", 0)]);
        } else {
            self.input(&lines, &mut expected);
        }
        if case.special == Special::NotListed {
            self.check(peak == 0, format!("connected={peak} at some point, expected 0 throughout"));
        } else {
            self.check(peak == 1, format!("connected={peak} at most, expected 1"));
        }
        match case.kind {
            Kind::Classic => self.classic(&last, &mut expected),
            Kind::Le => detail.push(self.le(&mut expected)),
        }
        match case.special {
            Special::Privacy => self.privacy(),
            Special::NoLeAudio => self.no_le_audio(),
            Special::Confirmed | Special::Silent => detail.insert(0, self.confirmation()),
            _ => {}
        }
        if case.special != Special::NotListed {
            self.lights(&last);
            self.helper(&last, &mut expected);
        }
        self.passkey();
        if case.inject {
            self.says("--hid-inject is not used with --hci-tcp");
        }
        for (key, value) in expected {
            let got = last.get(key);
            let shown = got.map_or("None".into(), u64::to_string);
            self.check(got == Some(&value), format!("{key}={shown}, expected {value}"));
        }
        self.no_address();
        detail.join(" ")
    }

    /// Every report arrived and was understood
    fn input(&mut self, lines: &[BTreeMap<String, u64>], expected: &mut BTreeMap<&str, u64>) {
        let (case, told) = (self.case, &self.evidence.told);
        let script = SCRIPT.len() as u64;
        let rounds = case.rounds() as u64;
        let early = u64::from(case.special == Special::EarlyReport);
        let dropped = u64::from(case.drop != Drop::Never);
        expected.extend([
            ("reports", script * rounds + early),
            ("events", SCRIPT_EVENTS * rounds + dropped + early),
            ("connected", u64::from(case.drop != Drop::ForGood)),
        ]);
        let all = vec![SCRIPT.len(); case.rounds()];
        self.check(told.sent == all, format!("the device sent {:?} reports, expected {all:?}", told.sent));
        // Its own log agrees, in the order they went out
        let mut want: Vec<&str> = SCRIPT.repeat(case.rounds());
        if early > 0 {
            want.insert(SCRIPT.len(), EARLY_REPORT);
        }
        self.check(told.input == want, format!("the device's log has other reports: {:?}", told.input));
        if dropped > 0 {
            self.check(told.dropped == 1, "the device did not drop the link");
            // The key still down goes up with the link, and not before
            let before = lines
                .iter()
                .filter(|c| c.get("reports") == Some(&script) && c.get("connected") == Some(&1))
                .any(|c| c.get("events") == Some(&SCRIPT_EVENTS));
            self.check(before, format!("never events={SCRIPT_EVENTS} while connected after the first reports"));
        }
    }

    fn classic(&mut self, last: &BTreeMap<String, u64>, expected: &mut BTreeMap<&str, u64>) {
        let channels = captured::channels(&self.evidence.capture);
        if self.case.special == Special::NotListed {
            let refused = last.get("refused").copied().unwrap_or(0);
            self.check(refused >= 1, format!("refused={refused}, expected >= 1"));
            let control = channels.get(&CONTROL_PSM);
            let right =
                control.is_some_and(|c| !c.by_bluecaster && !matches!(c.end, End::Unanswered | End::Result(0 | 1)));
            self.check(right, format!("the control channel was not refused or closed in the capture ({control:?})"));
            let accepted = channels.get(&INTERRUPT_PSM).is_some_and(|c| c.end == End::Result(0));
            self.check(!accepted, "an interrupt channel was accepted");
            self.device_was_refused();
            return;
        }
        expected.insert("refused", 0);
        let captured = captured::input_reports(&self.evidence.capture);
        let want = if self.case.special == Special::Silent { 0 } else { SCRIPT.len() };
        self.check(captured == want, format!("{captured} input reports in the capture, expected {want}"));
        let open = Channel { by_bluecaster: self.case.by_bluecaster, end: End::Result(0) };
        for psm in [CONTROL_PSM, INTERRUPT_PSM] {
            let got = channels.get(&psm);
            self.check(got == Some(&open), format!("PSM 0x{psm:04X}: {got:?}, expected {open:?}"));
        }
    }

    fn le(&mut self, expected: &mut BTreeMap<&str, u64>) -> String {
        expected.insert("refused", 0);
        let (case, told) = (self.case, &self.evidence.told);
        let found = captured::le(&self.evidence.capture);
        let links = if case.special == Special::NotListed { 0 } else { case.rounds() };
        // One pairing; a later link uses its key
        let pairings = links.min(1);
        let connected = told.count("connected");
        let want = captured::Le {
            connections: links,
            pairing_requests: pairings,
            encryptions: links,
            subscriptions: 3 * links,
        };
        self.check(found == want, format!("the capture has {found:?}, expected {want:?}"));
        self.check(connected == links, format!("{connected} links at the device, expected {links}"));
        let paired = told.count("paired");
        self.check(paired == pairings, format!("{paired} pairings at the device, expected {pairings}"));
        if matches!(case.special, Special::EarlyReport)
            || (case.special, case.drop) == (Special::None, Drop::AndReturns)
        {
            self.says("connected by itself");
        }
        if case.special == Special::EarlyReport {
            self.says("kept input report(s) are listened to");
        }
        let captured::Le { connections, pairing_requests, encryptions, subscriptions } = found;
        format!(
            "pairing_requests={pairing_requests} encryptions={encryptions} subscriptions={subscriptions} \
             connections={connections}"
        )
    }

    fn privacy(&mut self) {
        let addresses = self.evidence.told.texts("advertising", "address");
        let different: BTreeSet<_> = addresses.iter().collect();
        let right = addresses.len() >= 2 && different.len() == addresses.len();
        self.check(
            right,
            format!("the device did not come back with another private address ({} seen)", addresses.len()),
        );
        self.says("found by its private address connected");
        self.says("listed with its identity address from now on");
        let about = regex(r"(?i)\bhid\b|keyboards? (and|or) m|LE: ");
        let line = self.evidence.log.lines().find(|l| {
            let upper = l.to_uppercase();
            about.is_match(l) && addresses.iter().any(|a| upper.contains(a))
        });
        self.check(line.is_none(), format!("a private address in a line about keyboards: {}", line.unwrap_or("")));
    }

    fn no_le_audio(&mut self) {
        let off = regex(r"host config: .* LE false \(cli ").is_match(&self.evidence.log);
        self.check(off, "LE Audio not off at the start (see \"host config\" in bluecaster.log)");
        match &self.evidence.told.services {
            None => self.fail("the device did not read BlueCaster's GATT services"),
            Some(services) => {
                let has = |uuid: &str| services.iter().any(|s| s == uuid);
                let audio: Vec<_> = LE_AUDIO_SERVICES.into_iter().filter(|u| has(u)).collect();
                self.check(audio.is_empty(), format!("LE Audio services in BlueCaster's GATT server: {audio:?}"));
                self.check(has("1800"), format!("no GAP service in what the device read: {services:?}"));
            }
        }
        self.says("LE: modules HOGP");
        for text in ["LE Audio: initializing", "LE Audio: found", "LE Audio: ready"] {
            self.check(!self.evidence.log.contains(text), format!("bluecaster.log: \"{text}\" with LE Audio off"));
        }
    }

    /// The check of a new device, with a time limit
    fn confirmation(&mut self) -> String {
        let lines: Vec<&str> = self.evidence.log.lines().map(str::trim).collect();
        let steps: Vec<&str> = lines.iter().copied().filter(|l| l.starts_with("hid check ")).collect();
        self.check(steps.contains(&"hid check waiting"), "no \"hid check waiting\": the countdown never started");
        let end =
            if self.case.special == Special::Confirmed { "hid check confirmed" } else { "hid check removed no_input" };
        self.check(steps.last() == Some(&end), format!("expected \"{end}\" last, got {steps:?}"));
        let at = lines.iter().position(|l| *l == end).unwrap_or(lines.len());
        let (before, after) = lines.split_at(at);
        let state = |lines: &[&str]| -> Vec<_> {
            lines.iter().filter(|l| l.starts_with("hid: t=")).map(|l| counts(l)).collect()
        };
        if self.case.special == Special::Confirmed {
            let stayed = state(after).iter().all(|c| c.get("connected") == Some(&1));
            self.check(stayed, "a confirmed device was disconnected during the test");
        } else {
            let gone = self.evidence.told.count("disconnected") > 0;
            self.check(gone, "the device was not disconnected after the countdown");
            self.says("the new device is removed again (no_input)");
            let waited = state(before).iter().filter_map(|c| c.get("t")).max().copied().unwrap_or(0);
            let right = waited >= CONFIRM_SECONDS;
            self.check(right, format!("removed after {waited} s, before the {CONFIRM_SECONDS} s countdown"));
        }
        format!("{};", steps.join(" / "))
    }

    /// The keyboard lights arrive as an output report, and only if asked for
    fn lights(&mut self, last: &BTreeMap<String, u64>) {
        let outputs = self.evidence.told.texts("output_report", "hex");
        let sent = last.get("leds").copied().unwrap_or(0);
        if self.case.lights {
            let right = outputs.iter().any(|o| o == LIGHTS_REPORT) && sent >= 1;
            self.check(right, format!("the lights: {outputs:?}, leds={sent}, expected \"{LIGHTS_REPORT}\""));
        } else {
            let right = outputs.is_empty() && sent == 0;
            self.check(right, format!("keyboard lights sent without --hid-leds ({outputs:?}, leds={sent})"));
        }
    }

    /// One input helper got every event, and lost none
    fn helper(&mut self, last: &BTreeMap<String, u64>, expected: &mut BTreeMap<&str, u64>) {
        let line = self.evidence.log.lines().find(|l| l.starts_with("hid helper: "));
        if !self.case.helper {
            self.check(line.is_none(), format!("a helper without --hid-helper-record: {}", line.unwrap_or("")));
            return;
        }
        let events = last.get("events").copied().unwrap_or(0);
        expected.extend([("dropped", 0), ("injected", events)]);
        let Some(helper) = line.map(counts) else {
            self.fail("no \"hid helper:\" line (see bluecaster.log)");
            return;
        };
        // The last key is down until the link goes
        let held = u64::from(self.case.drop == Drop::Never);
        for (key, value) in [("started", 1), ("connected", 1), ("recorded", events), ("held", held)] {
            let got = helper.get(key).copied();
            self.check(got == Some(value), format!("the input helper: {key}={got:?}, expected {value}"));
        }
    }

    /// One number is shown, typed and cleared, and is in no other line. All
    /// other devices pair without
    fn passkey(&mut self) {
        let (log, told) = (&self.evidence.log, &self.evidence.told);
        let line = regex(PASSKEY_LINE);
        let shown: Vec<_> = line.captures_iter(log).map(|c| c[1].to_string()).collect();
        if self.case.special != Special::Passkey {
            let none = shown.is_empty() && told.count("passkey_wanted") == 0;
            self.check(none, "a number was shown or asked for, expected none");
            return;
        }
        self.check(shown.len() == 1, format!("{} \"hid passkey shown\" lines, expected 1", shown.len()));
        self.check(told.typed_passkey, "the device did not type the passkey");
        self.says("hid passkey cleared");
        let about = regex(r"(?i)passkey|number|\bpin\b");
        let elsewhere = log
            .lines()
            .any(|l| !line.is_match(l) && about.is_match(l) && shown.iter().any(|digits| l.contains(digits.as_str())));
        self.check(!elsewhere, "the passkey is in another line of bluecaster.log");
    }

    fn no_address(&mut self) {
        let about = regex(HID_LINES);
        let address = self.case.address();
        let line = self.evidence.log.lines().find(|l| about.is_match(l) && l.to_uppercase().contains(address));
        self.check(line.is_none(), format!("an address in a HID line: {}", line.unwrap_or("").trim()));
    }
}

/// Every check has to fail when what it looks at is wrong: a right run of
/// each kind, and one change at a time
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::captured::tests::{packet, record, signal};
    use super::super::{CLASSIC_ADDRESS, LE_ADDRESS, Told};
    use super::*;
    use crate::pklg::{COMMAND, EVENT};
    use crate::process::Exit;

    const FINAL: &str = "hid final: connected=1 reports=12 events=14 undecoded=0 blocked=0 injected=0 refused=0 leds=0";

    fn evidence(log: &[&str], capture: &[Vec<u8>], events: &[serde_json::Value]) -> Evidence {
        let told = Told {
            sent: vec![SCRIPT.len()],
            input: SCRIPT.map(String::from).to_vec(),
            events: events.to_vec(),
            ..Told::default()
        };
        Evidence { exit: Exit::Code(Some(0)), log: log.join("\n") + "\n", capture: capture.concat(), told }
    }

    fn classic() -> Evidence {
        let mut capture = vec![
            signal(false, 2, &[CONTROL_PSM, 0x50]),
            signal(true, 3, &[0x40, 0x50, 0, 0]),
            signal(false, 2, &[INTERRUPT_PSM, 0x51]),
            signal(true, 3, &[0x41, 0x51, 0, 0]),
        ];
        capture.extend(SCRIPT.map(|_| packet(false, 0x41, &[0xA1, 1])));
        evidence(&["hid: t=3 connected=1 reports=12 events=14", FINAL], &capture, &[])
    }

    fn le() -> Evidence {
        let mut capture =
            vec![record(EVENT, &[0x3E, 19, 1, 0]), packet(true, 6, &[1]), record(COMMAND, &[0x19, 0x20, 0])];
        capture.extend([9, 12, 15].map(|handle| packet(true, 4, &[0x12, handle, 0, 1, 0])));
        let events = [json!({"kind": "connected"}), json!({"kind": "paired"})];
        evidence(&["hid: t=3 connected=1 reports=12 events=14", FINAL], &capture, &events)
    }

    fn failures(case: &HidCase, evidence: &Evidence) -> Vec<String> {
        judge(case, evidence).failures
    }

    /// The failures after a change of the log
    fn with_log(case: &HidCase, mut evidence: Evidence, from: &str, to: &str) -> Vec<String> {
        assert!(evidence.log.contains(from), "{from}");
        evidence.log = evidence.log.replace(from, to);
        failures(case, &evidence)
    }

    #[track_caller]
    fn one(failures: Vec<String>, part: &str) {
        assert!(failures.len() == 1 && failures[0].contains(part), "{failures:?}");
    }

    #[test]
    fn right_runs_pass() {
        assert_eq!(failures(&HidCase::CLASSIC, &classic()), Vec::<String>::new());
        assert_eq!(failures(&HidCase::LE, &le()), Vec::<String>::new());
    }

    #[test]
    fn wrong_counts_fail() {
        for (from, to) in [
            ("reports=12 events=14 undecoded", "reports=11 events=14 undecoded"),
            ("events=14 undecoded", "events=13 undecoded"),
            ("undecoded=0", "undecoded=1"),
            ("blocked=0", "blocked=1"),
            ("injected=0", "injected=3"),
            ("refused=0", "refused=1"),
            ("final: connected=1", "final: connected=0"),
        ] {
            one(with_log(&HidCase::CLASSIC, classic(), from, to), "expected");
            one(with_log(&HidCase::LE, le(), from, to), "expected");
        }
        one(with_log(&HidCase::LE, le(), "t=3 connected=1", "t=3 connected=2"), "at most");
        one(with_log(&HidCase::LE, le(), "hid final:", "hid:"), "no \"hid final:\" line");
        let mut crashed = le();
        crashed.exit = Exit::Code(Some(3));
        one(failures(&HidCase::LE, &crashed), "exited with 3");
    }

    #[test]
    fn what_the_device_sent_is_compared() {
        let mut short = le();
        short.told.sent = vec![11];
        one(failures(&HidCase::LE, &short), "the device sent [11]");
        let mut other = le();
        other.told.input[3] = "03 01".into();
        one(failures(&HidCase::LE, &other), "other reports");
    }

    #[test]
    fn channels_and_reports_of_the_capture_count() {
        let by_bluecaster = HidCase { by_bluecaster: true, ..HidCase::CLASSIC };
        assert_eq!(failures(&by_bluecaster, &classic()).len(), 2);
        let mut more = classic();
        more.capture.extend(packet(false, 0x41, &[0xA1, 1]));
        one(failures(&HidCase::CLASSIC, &more), "13 input reports in the capture");
    }

    #[test]
    fn another_number_of_le_steps_fails() {
        for step in [
            record(EVENT, &[0x3E, 19, 1, 0]),
            packet(true, 6, &[1]),
            record(COMMAND, &[0x19, 0x20, 0]),
            packet(true, 4, &[0x12, 9, 0, 1, 0]),
        ] {
            let mut more = le();
            more.capture.extend(step);
            one(failures(&HidCase::LE, &more), "the capture has");
        }
        for kind in ["connected", "paired"] {
            let mut twice = le();
            twice.told.events.push(json!({"kind": kind}));
            one(failures(&HidCase::LE, &twice), "at the device");
        }
    }

    #[test]
    fn a_dropped_link_lets_go_of_the_last_key() {
        let case = HidCase { drop: Drop::ForGood, ..HidCase::LE };
        let mut right = le();
        right.told.dropped = 1;
        right.log =
            right.log.replace("final: connected=1 reports=12 events=14", "final: connected=0 reports=12 events=15");
        assert_eq!(failures(&case, &right), Vec::<String>::new());
        right.log = right.log.replace("events=14", "events=15");
        one(failures(&case, &right), "never events=14");
        right.log = right.log.replace("t=3 connected=1 reports=12 events=15", "t=3 connected=1 reports=12 events=14");
        right.told.dropped = 0;
        one(failures(&case, &right), "did not drop");
    }

    #[test]
    fn devices_that_are_refused_or_not_known() {
        let mut refused = classic();
        refused.log = "hid final: connected=0 reports=0 events=0 undecoded=0 blocked=0 injected=0 refused=1\n".into();
        refused.capture = [signal(false, 2, &[CONTROL_PSM, 0x50]), signal(true, 3, &[0, 0x50, 3, 0])].concat();
        refused.told = Told { refused: Some("connect: the control channel was refused".into()), ..Told::default() };
        let case = HidCase { special: Special::NotListed, ..HidCase::CLASSIC };
        assert_eq!(failures(&case, &refused), Vec::<String>::new());
        refused.told.refused = None;
        one(failures(&case, &refused), "was not refused");
        refused.told.refused = Some("the control channel".into());
        refused.capture = signal(false, 2, &[CONTROL_PSM, 0x50]);
        one(failures(&case, &refused), "not refused or closed in the capture");

        let off = HidCase { special: Special::Off, ..HidCase::CLASSIC };
        refused.log = "scan done\n".into();
        one(failures(&off, &refused), "the control channel: ");
        refused.capture = [signal(false, 2, &[CONTROL_PSM, 0x50]), signal(true, 3, &[0x50, 0, 2, 0])].concat();
        assert_eq!(failures(&off, &refused), Vec::<String>::new());
        refused.log = "hid: something\n".into();
        one(failures(&off, &refused), "HID lines");

        let case = HidCase { special: Special::NotListed, ..HidCase::LE };
        let mut unknown = le();
        unknown.log = FINAL.replace("connected=1 reports=12 events=14", "connected=0 reports=0 events=0");
        unknown.capture.clear();
        unknown.told = Told::default();
        assert_eq!(failures(&case, &unknown), Vec::<String>::new());
        unknown.capture = record(EVENT, &[0x3E, 19, 1, 0]);
        one(failures(&case, &unknown), "the capture has");
    }

    #[test]
    fn lights_and_the_helper() {
        let lights = HidCase { lights: true, ..HidCase::LE };
        let mut lit = le();
        lit.told.events.push(json!({"kind": "output_report", "hex": LIGHTS_REPORT}));
        lit.log = lit.log.replace("leds=0", "leds=1");
        assert_eq!(failures(&lights, &lit), Vec::<String>::new());
        one(failures(&HidCase::LE, &lit), "without --hid-leds");
        one(failures(&lights, &le()), "the lights: []");

        let helper = HidCase { helper: true, ..HidCase::LE };
        let mut right = le();
        right.log = right.log.replace("injected=0", "injected=14 dropped=0");
        one(failures(&helper, &right), "no \"hid helper:\" line");
        right.log += "hid helper: started=1 connected=1 recorded=14 held=1\n";
        assert_eq!(failures(&helper, &right), Vec::<String>::new());
        for (from, to) in [("recorded=14", "recorded=13"), ("held=1", "held=0"), ("started=1", "started=2")] {
            let log = right.log.replace(from, to);
            one(
                failures(&helper, &Evidence { log, told: right.told.clone(), capture: right.capture.clone(), ..right }),
                "helper",
            );
        }
        one(with_log(&helper, right, "dropped=0", "dropped=1"), "dropped=1");
    }

    #[test]
    fn a_passkey_is_shown_once_typed_and_cleared() {
        let case = HidCase { special: Special::Passkey, ..HidCase::LE };
        let right = || {
            let mut right = le();
            right.log += "hid passkey shown 012345\nhid passkey cleared\n";
            right.told.typed_passkey = true;
            right.told.events.push(json!({"kind": "passkey_wanted"}));
            right
        };
        assert_eq!(failures(&case, &right()), Vec::<String>::new());
        one(failures(&HidCase::LE, &right()), "expected none");
        one(with_log(&case, right(), "hid passkey cleared", "x"), "cleared");
        one(with_log(&case, right(), "hid passkey cleared", "hid passkey cleared\nthe number 012345"), "another line");
        let mut idle = right();
        idle.told.typed_passkey = false;
        one(failures(&case, &idle), "did not type");
    }

    #[test]
    fn a_new_device_stays_only_if_it_types() {
        let case = HidCase { special: Special::Confirmed, ..HidCase::LE };
        let mut right = le();
        right.log = format!("hid check waiting\nhid check confirmed\n{}", right.log);
        assert_eq!(failures(&case, &right), Vec::<String>::new());
        right.log += "hid: t=9 connected=0\n";
        one(failures(&case, &right), "was disconnected during");

        let case = HidCase { special: Special::Silent, ..HidCase::LE };
        let mut right = le();
        right.told.sent.clear();
        right.told.events.push(json!({"kind": "disconnected"}));
        right.log = "hid check waiting\nhid: t=5 connected=1\nhid check removed no_input\n\
                     the new device is removed again (no_input)\nhid final: connected=0 reports=0 events=0 undecoded=0 \
                     blocked=0 injected=0 refused=0\n"
            .into();
        assert_eq!(failures(&case, &right), Vec::<String>::new());
        right.log = right.log.replace("t=5", "t=3");
        one(failures(&case, &right), "removed after 3 s");
    }

    #[test]
    fn private_addresses_change_and_stay_out_of_the_log() {
        let case = HidCase { special: Special::Privacy, ..HidCase::LE };
        let right = |addresses: [&str; 2]| {
            let mut right = le();
            right.log += "found by its private address connected\nlisted with its identity address from now on\n";
            right.told.events.extend(addresses.map(|a| json!({"kind": "advertising", "address": a})));
            right
        };
        let (a, b) = ("4A:00:00:00:00:01", "4A:00:00:00:00:02");
        assert_eq!(failures(&case, &right([a, b])), Vec::<String>::new());
        one(failures(&case, &right([a, a])), "another private address");
        let mut told = right([a, b]);
        told.log += "LE: 4a:00:00:00:00:02 connected\n";
        one(failures(&case, &told), "a private address in a line");
        let mut told = classic();
        told.log += &format!("HID device {CLASSIC_ADDRESS} connected\n");
        one(failures(&HidCase::CLASSIC, &told), "an address in a HID line");
    }

    #[test]
    fn le_audio_stays_off() {
        let case = HidCase { special: Special::NoLeAudio, ..HidCase::LE };
        let mut right = le();
        right.log += "host config: x LE false (cli true)\nLE: modules HOGP\n";
        right.told.services = Some(vec!["1800".into(), "1801".into()]);
        assert_eq!(failures(&case, &right), Vec::<String>::new());
        right.told.services = Some(vec!["1800".into(), "184E".into()]);
        one(failures(&case, &right), "[\"184E\"]");
        right.told.services = None;
        one(failures(&case, &right), "did not read");
    }

    #[test]
    fn scans_list_the_device_or_not() {
        let line = format!("{LE_ADDRESS}  BC LE Keyboard  (LE keyboard or mouse, public)");
        let log = "LE Audio: scanning beside the classic scan";
        assert_eq!(scans(std::slice::from_ref(&line), &[], log), Vec::<String>::new());
        assert_eq!(scans(&[], &[line], "").len(), 3);
    }
}
