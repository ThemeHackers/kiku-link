//! `bluecaster-lea-probe`, the headphones that record what a source sets up
//! and sends: its records must be what BlueCaster sent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{Command, Running, wait_for};
use crate::sink::words;
use crate::stage::{LE_AUDIO_ADAPTER, Outcome, Stage};
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, pklg, read_text};

const START: Duration = Duration::from_secs(20);
/// Of the captures
const ISO_SENT: u8 = 0x0C;
const ISO_RECEIVED: u8 = 0x0D;
/// SDUs that may still be on their way when a stream ends
const LATE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Nothing,
    /// BlueCaster sends the recorded SDUs instead of its own (`--le-replay`)
    Replay,
    /// Both start again. They are still paired, but the headphones have no
    /// microphone any more
    WithoutMicrophone,
}

/// BlueCaster streams to the probe
#[derive(Debug, Clone, Copy)]
pub struct LeProbeCase {
    pub probe: &'static [&'static str],
    pub bluecaster: &'static [&'static str],
    /// What the probe's log must have
    pub said: &'static [&'static str],
    /// The bytes of each SDU
    pub length: usize,
    /// Those of a microphone SDU that BlueCaster gets
    pub microphone: Option<usize>,
    pub then: Then,
}

pub fn run(stage: &Stage, case: &LeProbeCase) -> Result<Outcome, String> {
    let mut outcome = Outcome::default();
    let mut rounds = vec![("", Vec::new(), words(case.bluecaster))];
    if case.then == Then::WithoutMicrophone {
        rounds.push(("-again", words(&["--no-mic"]), words(case.bluecaster)));
    }
    for (round, probe, bluecaster) in &rounds {
        one(stage, case, round, probe, bluecaster, &mut outcome)?;
    }
    if case.then == Then::Replay {
        let mut args = Vec::new();
        for file in files(&stage.out.join("probe"))? {
            args.extend(["--le-replay".to_string(), file.to_string_lossy().into_owned()]);
        }
        one(stage, case, "-replayed", &[], &args, &mut outcome)?;
        let [recorded, replayed] = ["probe", "probe-replayed"].map(|folder| recorded(&stage.out.join(folder)));
        for (side, (recorded, replayed)) in recorded?.iter().zip(&replayed?).enumerate() {
            // The replay begins again once it is over
            let same = replayed.iter().zip(recorded.iter().cycle()).take_while(|(a, b)| a == b).count();
            if same < replayed.len().min(recorded.len() - LATE) {
                outcome.failures.push(format!("stream {side}: only {same} SDUs are as recorded"));
            }
        }
    }
    if case.then == Then::WithoutMicrophone {
        let log = read_text(&stage.out.join("probe-again/probe.log"));
        if log.contains("paired (bonded)") {
            outcome.failures.push("the second connection needed a new pairing".into());
        }
        if !log.contains("|mic -> ") || !log.contains(&format!("Service Changed to {BLUECASTER_ADDRESS}/P")) {
            outcome.failures.push("BlueCaster was not told that the services are others".into());
        }
    }
    Ok(outcome)
}

fn one(
    stage: &Stage,
    case: &LeProbeCase,
    round: &str,
    probe: &[String],
    bluecaster: &[String],
    outcome: &mut Outcome,
) -> Result<(), String> {
    let adapters = [BLUECASTER_ADDRESS, SINK_ADDRESS].map(|address| format!("{address} {LE_AUDIO_ADAPTER}"));
    let (mut controllers, ports) = stage.controllers(&adapters.each_ref().map(String::as_str))?;
    let adapter = format!("tcp:127.0.0.1:{}", ports[1]);
    stream(stage, case, round, &adapter, probe, ports[0], bluecaster, outcome)?;
    controllers.stop();
    Ok(())
}

fn start(stage: &Stage, case: &LeProbeCase, round: &str, adapter: &str, more: &[String]) -> Result<Running, String> {
    let file = |name: &str| stage.out.join(name).to_string_lossy().into_owned();
    let mut args = words(&["--transport", adapter, "--save-sdus", "100000", "--stats-every", "1"]);
    args.extend(words(&["--out", &file(&format!("probe{round}")), "--keys", &file("probe_keys.json")]));
    args.extend(words(case.probe));
    args.extend_from_slice(more);
    let log = stage.out.join(format!("probe{round}.log"));
    let mut running = stage.programs.start(&Command::new(&stage.options.le_probe).args(args), &log)?;
    let ready = || {
        let ready = read_text(&log).contains("waiting for a source").then_some(true);
        ready.or_else(|| running.ended().map(|_| false))
    };
    if wait_for(START, ready) == Some(true) {
        return Ok(running);
    }
    running.kill();
    Err(format!("the probe did not start, see {}", log.display()))
}

/// BlueCaster on the virtual adapter at `port` streams to the probe on
/// `adapter`
#[allow(clippy::too_many_arguments)]
pub(crate) fn stream(
    stage: &Stage,
    case: &LeProbeCase,
    round: &str,
    adapter: &str,
    probe: &[String],
    port: u16,
    bluecaster: &[String],
    outcome: &mut Outcome,
) -> Result<(), String> {
    let mut running = start(stage, case, round, adapter, probe)?;
    let name = format!("bluecaster{round}");
    let capture = stage.out.join(format!("{name}.pklg"));
    let seconds = stage.options.duration.to_string();
    let mut args = words(&["--cli", "--hci-tcp", &format!("127.0.0.1:{port}"), "--le-audio", "-d", SINK_ADDRESS]);
    args.extend(words(&["--test-tone", "--duration", &seconds, "--hci-capture-keep", "audio"]));
    args.extend(words(&["--hci-capture", &capture.to_string_lossy()]));
    args.extend_from_slice(bluecaster);
    if case.microphone.is_some() {
        let recording = stage.out.join("mic.wav");
        args.extend(words(&["--headset-mic", "--mic-output", &recording.to_string_lossy()]));
    }
    let limit = Duration::from_secs(u64::from(stage.options.duration) + 60);
    let exit = stage.core(&name, &stage.out.join("config"), &args, &[])?.finish(limit);
    let folder = stage.out.join(format!("probe{round}"));
    let over = || read_text(&folder.join("probe.log")).contains("LE disconnection").then_some(());
    wait_for(Duration::from_secs(10), over);
    if running.ended().is_some() {
        outcome.failures.push("the probe ended early".into());
    }
    running.stop();
    if !exit.ok() {
        outcome.failures.push(format!("BlueCaster exited with {exit} (see {name}.log)"));
    }
    let log = read_text(&folder.join("probe.log"));
    for said in case.said.iter().filter(|said| !log.contains(**said)) {
        outcome.failures.push(format!("the probe{round} did not say \"{said}\""));
    }
    for bad in log.lines().filter(|l| l.contains(" WARNING ") && !l.contains("the controller is gone")) {
        outcome.failures.push(format!("the probe{round} said: {bad}"));
    }
    if log.matches(" 0 lost; sizes ").count() < 2 {
        outcome.failures.push("the probe has no figures without lost SDUs".into());
    }
    let sent = std::fs::read(&capture).unwrap_or_default();
    let arrived = std::fs::read(folder.join("hci.pklg")).unwrap_or_default();
    let recorded = recorded(&folder)?;
    judge(case, &streams(&sent, ISO_SENT), &streams(&arrived, ISO_RECEIVED), &recorded, &mut outcome.failures);
    if let Some(length) = case.microphone.filter(|_| probe.is_empty()) {
        let got = streams(&sent, ISO_RECEIVED).concat();
        let good = got.iter().filter(|sdu| sdu.len() == length && sdu.iter().all(|b| *b == 0)).count();
        // Those before the probe sends come as lost
        if good < 50 || got.iter().any(|sdu| !sdu.is_empty() && sdu.len() != length) {
            outcome.failures.push(format!("BlueCaster got {good} good microphone SDUs of {}", got.len()));
        }
    }
    let counts: Vec<_> = recorded.iter().map(Vec::len).collect();
    outcome.detail += &format!("{}{counts:?} SDUs", if outcome.detail.is_empty() { "" } else { ", " });
    Ok(())
}

/// The SDUs of each stream
type Streams = Vec<Vec<Vec<u8>>>;

/// What was sent must have come, in the probe's capture and in its files. The
/// streams have the same order everywhere: left first
fn judge(case: &LeProbeCase, sent: &Streams, arrived: &Streams, recorded: &Streams, failures: &mut Vec<String>) {
    if [sent.len(), arrived.len(), recorded.len()] != [2; 3] {
        let counts = [sent, arrived, recorded].map(Vec::len);
        return failures.push(format!("streams sent, captured, recorded: {counts:?}, expected 2 each"));
    }
    for (side, ((sent, arrived), recorded)) in sent.iter().zip(arrived).zip(recorded).enumerate() {
        if arrived != recorded {
            failures.push(format!("stream {side}: the probe's capture and file differ"));
        }
        if recorded.len() < 100 || recorded.len() + LATE < sent.len() || !sent.starts_with(recorded) {
            let same = sent.iter().zip(recorded).take_while(|(a, b)| a == b).count();
            failures.push(format!(
                "stream {side}: {} SDUs sent, {} recorded, the first {same} are the same",
                sent.len(),
                recorded.len()
            ));
        }
        if recorded.iter().any(|sdu| sdu.len() != case.length) {
            failures.push(format!("stream {side}: not all SDUs have {} bytes", case.length));
        }
    }
}

/// The SDUs in a capture, by the handles of their streams
fn streams(capture: &[u8], kind: u8) -> Streams {
    let mut streams: BTreeMap<u16, Vec<Vec<u8>>> = BTreeMap::new();
    for record in pklg::records(capture).iter().filter(|r| r.kind == kind) {
        let [low, high, _, _, ref load @ ..] = *record.packet else { continue };
        let head = u16::from_le_bytes([low, high]);
        // A time stamp may come first; then number and length
        let start = if head >> 14 & 1 == 1 { 8 } else { 4 };
        // Whole SDUs only: these controllers take them in one packet
        assert_eq!(head >> 12 & 3, 2, "a part of an SDU");
        streams.entry(head & 0x0FFF).or_default().push(load.get(start..).unwrap_or_default().to_vec());
    }
    streams.into_values().collect()
}

/// The files of a folder with SDUs, in the order of their streams
fn files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    files.retain(|file| file.extension().is_some_and(|kind| kind == "bin"));
    files.sort();
    Ok(files)
}

/// The SDUs in the files of a folder
fn recorded(folder: &Path) -> Result<Streams, String> {
    files(folder)?.iter().map(|file| sdus(&std::fs::read(file).unwrap_or_default())).collect()
}

fn sdus(mut file: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut sdus = Vec::new();
    while let [low, high, _, _, _, _, rest @ ..] = file {
        let length = usize::from(u16::from_le_bytes([*low, *high]));
        let (sdu, after) = rest.split_at_checked(length).ok_or("a file with SDUs is cut short")?;
        sdus.push(sdu.to_vec());
        file = after;
    }
    if file.is_empty() { Ok(sdus) } else { Err("a file with SDUs is cut short".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASE: LeProbeCase =
        LeProbeCase { probe: &[], bluecaster: &[], said: &[], length: 2, microphone: None, then: Then::Nothing };

    #[test]
    fn sdus_are_read() {
        assert_eq!(sdus(&[2, 0, 9, 9, 9, 9, 7, 8, 0, 0, 1, 1, 1, 1]), Ok(vec![vec![7, 8], vec![]]));
        assert!(sdus(&[2, 0, 9, 9, 9, 9, 7]).is_err() && sdus(&[2]).is_err());
        let packets = [&[0x61, 0x60, 10, 0, 1, 1, 1, 1, 5, 0, 2, 0, 7, 8][..], &[0x60, 0x20, 5, 0, 5, 0, 1, 0, 9]];
        let capture: Vec<u8> = packets
            .iter()
            .flat_map(|p| [&(p.len() as u32 + 9).to_be_bytes()[..], &[0; 8], &[ISO_SENT], p].concat())
            .collect();
        assert_eq!(streams(&capture, ISO_SENT), [vec![vec![9]], vec![vec![7, 8]]]);
        assert_eq!(streams(&capture, ISO_RECEIVED), Streams::new());
    }

    #[test]
    fn the_records_must_be_what_was_sent() {
        let sent: Vec<Vec<u8>> = (0..200).map(|i| vec![i, 0]).collect();
        let failures = |recorded: &[Vec<u8>], arrived: &[Vec<u8>]| {
            let mut failures = Vec::new();
            let both = |one: &[Vec<u8>]| vec![one.to_vec(), one.to_vec()];
            judge(&CASE, &both(&sent), &both(arrived), &both(recorded), &mut failures);
            failures.len()
        };
        assert_eq!(failures(&sent, &sent), 0);
        assert_eq!(failures(&sent[..195], &sent[..195]), 0);
        assert_eq!(failures(&sent[..150], &sent[..150]), 2);
        assert_eq!(failures(&sent[1..], &sent[1..]), 2);
        assert_eq!(failures(&sent, &sent[1..]), 2);
    }
}
