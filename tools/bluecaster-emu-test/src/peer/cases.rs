//! The cases driven by commands to a debug peer.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::client::Client;
use super::reports::{expected_record, merge_moves};
use super::scenario::Scenario;
use crate::process::{Command, Exit, Running};
use crate::stage::{Outcome, Stage};
use crate::{SINK_ADDRESS, read_text, regex};

pub const PEER_ADDRESS: &str = "00:A2:D0:00:00:20";
/// The peer's random static address in some of the scenarios
const STATIC_ADDRESS: &str = "F0:A2:D0:00:00:21";
/// Keyboard lights BlueCaster is told to show: Num Lock and Scroll Lock
const LIGHTS: &str = "5";
/// Longer than any scenario: the core is stopped once the scenario ended
const SHARE_SECONDS: &str = "180";
/// Audio packets that must go out beside the keyboard and mouse
const MIN_MEDIA: usize = 100;
/// The longest time without one of them
const MAX_AUDIO_GAP_MS: u64 = 1000;
/// ACL packets above this length carry audio
const MEDIA_LENGTH: u64 = 300;
/// What a release build says to the options for tests
const NO_RECORD: &str = "is a test switch of debug builds";
const NO_SHARE: &str = "--shared-radio-emu needs a debug build";
/// The reports that let go of everything: a lost link does the same
const RELEASED: [&str; 3] = ["010000000000000000", "02000000000000", "0300"];

#[derive(Debug, Clone, Copy)]
pub enum PeerCase {
    /// The peer's own unit tests
    Unit,
    /// Two peers, files from one to the other. Needs no core
    Push,
    /// The peer types, and BlueCaster counts or records its input
    Input {
        scenario: &'static str,
        seconds: u32,
        /// The option that names the peer to BlueCaster
        device: &'static str,
        /// BlueCaster's input helper records what it would pass to Windows
        /// (debug builds); otherwise BlueCaster sets the keyboard lights
        recorded: bool,
    },
    /// A core whose settings turn keyboards and mice on must only count the
    /// input of an emulated one
    DryRun,
    /// Share with Windows: device, BlueCaster's broker, stand-in for Windows
    Share {
        scenario: &'static str,
        /// Beside a stream to a headset
        audio: bool,
    },
}

pub fn run(stage: &Stage, case: PeerCase, port: u16) -> Result<Outcome, String> {
    let port = stage.free_port(port)?;
    match case {
        PeerCase::Unit => unit(stage),
        PeerCase::Push => push(stage, port),
        PeerCase::Input { scenario, seconds, device, recorded } => {
            input(stage, port, scenario, seconds, device, recorded)
        }
        PeerCase::DryRun => dry_run(stage, port),
        PeerCase::Share { scenario, audio } => share(stage, port, scenario, audio),
    }
}

/// Starts a debug peer and connects to it
fn start(stage: &Stage, name: &str, port: u16, more: &[&str]) -> Result<(Running, Client), String> {
    let files = stage.out.join(format!("{name}-files"));
    let mut args = vec!["--control-port".to_string(), "0".to_string()];
    args.extend(["--files".to_string(), files.to_string_lossy().into_owned()]);
    args.extend(more.iter().map(|a| a.to_string()));
    let (running, ready) = stage.python("debug_peer.py", name, port, &args)?;
    let control = regex(r"control=(\S+)").captures(&ready).ok_or(format!("no control port in \"{ready}\""))?;
    Ok((running, Client::connect(&control[1])?))
}

/// Runs a scenario of `tools/emu/peer/scenarios`; its steps go to
/// `scenario.log`
fn play(stage: &Stage, name: &str, clients: &BTreeMap<&str, &Client>) -> Result<(), String> {
    let folder = stage.options.python_folder.join("peer").join("scenarios");
    let scenario = Scenario::load(&folder.join(format!("{name}.json")))?;
    let mut log = std::fs::File::create(stage.out.join("scenario.log")).map_err(|e| format!("scenario.log: {e}"))?;
    scenario.run(clients, |line| {
        let _ = writeln!(log, "{line}");
    })
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    let folder = path.parent().unwrap_or(path);
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(path, content))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn entries(log: &Value) -> &[Value] {
    log["entries"].as_array().map_or(&[], Vec::as_slice)
}

/// The input reports in a peer's log, in hex
fn reports(client: &Client, filter: Value) -> Result<Vec<String>, String> {
    let log = client.run("log", filter)?;
    Ok(entries(&log).iter().filter_map(|e| Some(e["hex"].as_str()?.to_string())).collect())
}

/// Where two lists part, with a few entries of each; None if they are equal
fn difference<'a>(got: &'a [String], want: &'a [String]) -> Option<(usize, &'a [String], &'a [String])> {
    if got == want {
        return None;
    }
    let at = got.iter().zip(want).position(|(g, w)| g != w).unwrap_or(got.len().min(want.len()));
    Some((at + 1, &got[at..got.len().min(at + 3)], &want[at..want.len().min(at + 3)]))
}

fn unit(stage: &Stage) -> Result<Outcome, String> {
    let command = Command::new(&stage.options.python)
        .args(["-m", "unittest", "peer.unit_tests"])
        .folder(&stage.options.python_folder)
        .env("PYTHONUTF8", "1");
    let log = stage.out.join("unit.log");
    let exit = stage.programs.start(&command, &log)?.finish(Duration::from_secs(120));
    let text = read_text(&log);
    let count = regex(r"Ran (\d+) tests").captures(&text).map_or("no".to_string(), |c| c[1].to_string());
    let failures = if exit.ok() { Vec::new() } else { vec!["see unit.log".to_string()] };
    Ok(Outcome { failures, detail: format!("{count} tests"), skipped: None })
}

fn push(stage: &Stage, port: u16) -> Result<Outcome, String> {
    let (mut receiver, to_receiver) = start(stage, "receiver", port, &[])?;
    // The other end of the first one's link
    let link = format!("tcp-client:127.0.0.1:{port}");
    let (mut sender, to_sender) = start(stage, "sender", port, &["--transport", &link])?;
    let mut failures = Vec::new();
    let clients = BTreeMap::from([("receiver", &to_receiver), ("sender", &to_sender)]);
    failures.extend(play(stage, "push", &clients).err());
    let answer = to_receiver.run("files", json!({}))?;
    let files = answer["files"].as_array().cloned().unwrap_or_default();
    let mut told: Vec<_> = files.iter().filter_map(|f| f["name"].as_str()).collect();
    told.sort_unstable();
    let names = |folder: &Path| {
        let listed = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut names: Vec<_> = listed.map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        names.sort_unstable();
        names
    };
    let folder = stage.out.join("receiver-files");
    let left = names(&folder.join("received"));
    if left != told {
        failures.push(format!("the directory has {left:?}"));
    }
    if names(&folder) != ["received"] {
        failures.push("a file was written outside the directory".to_string());
    }
    receiver.stop();
    sender.stop();
    let bytes: u64 = files.iter().filter_map(|f| f["size"].as_u64()).sum();
    let detail = format!("{} files, {bytes} bytes received", files.len());
    Ok(Outcome { failures, detail, skipped: None })
}

fn dry_run(stage: &Stage, port: u16) -> Result<Outcome, String> {
    let config = stage.out.join("config");
    write(&config.join("settings.json"), r#"{"debug_mode": true, "hid_host": true}"#)?;
    write(&config.join("devices").join("hid_devices.txt"), &format!("{PEER_ADDRESS}|Debug peer\n"))?;
    let (mut peer, _) = start(stage, "peer", port, &[])?;
    let args = ["--cli", "--hci-tcp", &format!("127.0.0.1:{port}"), "--scan", "3"].map(String::from);
    let mut core = stage.core("bluecaster", &config, &args, &[("BLUECASTER_LOG", "debug")])?;
    let exit = core.finish(Duration::from_secs(60));
    peer.stop();
    let mut outcome = Outcome { detail: "no HID host".to_string(), ..Outcome::default() };
    if !exit.ok() {
        outcome.failures.push(exited(exit));
    }
    let text = read_text(&stage.out.join("bluecaster.log"));
    match regex(r"HID host is on .*their input (.*)").captures(&text) {
        None => outcome
            .failures
            .push("keyboards and mice were not turned on by the settings (see bluecaster.log)".to_string()),
        Some(found) => {
            let input = found[1].trim();
            outcome.detail = format!("input {input}");
            if input != "is only counted" {
                outcome.failures.push(format!("the emulated device's input {input}"));
            }
        }
    }
    Ok(outcome)
}

/// A release build lacks the option. That fails a case asked for by name, and
/// skips it when all run
fn release_build(stage: &Stage, option: &str) -> Outcome {
    let failure = format!("{option} needs a debug build of bluecaster-core (--bluecaster)");
    let skipped = (!stage.options.by_name).then_some("needs a debug build of bluecaster-core");
    Outcome { failures: vec![failure], detail: "release build".to_string(), skipped }
}

fn exited(exit: Exit) -> String {
    format!("BlueCaster exited with {exit} (see bluecaster.log)")
}

fn input(
    stage: &Stage,
    port: u16,
    scenario: &str,
    seconds: u32,
    device: &str,
    recorded: bool,
) -> Result<Outcome, String> {
    let record = stage.out.join("record.txt");
    let (mut peer, client) = start(stage, "peer", port, &[])?;
    let path = |path: &Path| path.to_string_lossy().into_owned();
    let mut args = ["--cli", "--hci-capture-keep", "audio", "--hid-test"].map(String::from).to_vec();
    args.extend([seconds.to_string(), "--hci-tcp".into(), format!("127.0.0.1:{port}")]);
    args.extend(["--hci-capture".into(), path(&stage.out.join("bluecaster.pklg"))]);
    args.extend([device.to_string(), PEER_ADDRESS.to_string()]);
    if recorded {
        args.extend(["--hid-helper-record".into(), "--hid-helper-record-file".into(), path(&record)]);
    } else {
        args.extend(["--hid-leds".to_string(), LIGHTS.to_string()]);
    }
    let mut core = stage.core("bluecaster", &stage.out.join("config"), &args, &[("BLUECASTER_LOG", "debug")])?;
    let (exit, sent) = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let exit = core.finish(Duration::from_secs(u64::from(seconds) + 60));
            if !exit.ok() {
                // Nothing more will come: the scenario need not wait for it
                client.close();
            }
            exit
        });
        let sent = play(stage, scenario, &BTreeMap::from([("peer", &client)]))
            .and_then(|()| reports(&client, json!({"dir": "sent", "kind": "input_report"})));
        (watcher.join(), sent)
    });
    let exit = exit.map_err(|_| "the wait for BlueCaster failed")?;
    client.close();
    peer.stop();
    let text = read_text(&stage.out.join("bluecaster.log"));
    if text.contains(NO_RECORD) {
        return Ok(release_build(stage, "--hid-helper-record"));
    }
    let count = sent.as_ref().map_or(0, Vec::len);
    let mut failures = Vec::new();
    let sent = sent.map_err(|e| failures.push(e)).unwrap_or_default();
    if !exit.ok() {
        failures.push(exited(exit));
    }
    if !failures.is_empty() {
        return Ok(Outcome { failures, detail: format!("{count} reports sent"), skipped: None });
    }
    let record = recorded.then(|| read_text(&record));
    judge_input(&text, sent, record.as_deref())
}

/// Compares what BlueCaster made of the reports with the reports
fn judge_input(log: &str, sent: Vec<String>, record: Option<&str>) -> Result<Outcome, String> {
    let Some(line) = log.lines().find(|l| l.starts_with("hid final:")) else {
        let failures = vec!["no \"hid final:\" line (see bluecaster.log)".to_string()];
        return Ok(Outcome { failures, detail: "no counts".to_string(), skipped: None });
    };
    let counts: BTreeMap<_, _> =
        regex(r"(\w+)=(\d+)").captures_iter(line).map(|c| (c[1].to_string(), c[2].to_string())).collect();
    let reports = sent.len();
    let mut all = sent;
    if record.is_some() {
        // Those scenarios end with a key held and the link dropped
        all.extend(RELEASED.map(String::from));
    }
    let expected = expected_record(&all)?;
    let mut failures = Vec::new();
    for (key, value) in [("reports", reports), ("events", expected.len()), ("undecoded", 0), ("blocked", 0)] {
        let got = counts.get(key).map_or("None", String::as_str);
        if got != value.to_string() {
            failures.push(format!("{key}={got}, expected {value}"));
        }
    }
    let mut detail = format!("{reports} reports, {} inputs", expected.len());
    if let Some(record) = record {
        detail += " recorded as sent";
        let recorded: Vec<_> = record.lines().filter(|l| !l.starts_with("exit")).map(String::from).collect();
        if let Some((at, got, want)) = difference(&merge_moves(&recorded), &merge_moves(&expected)) {
            failures.push(format!("the record differs from input {at} on: {got:?}, expected {want:?}"));
        }
    }
    Ok(Outcome { failures, detail, skipped: None })
}

fn share(stage: &Stage, port: u16, scenario: &str, audio: bool) -> Result<Outcome, String> {
    let config = stage.out.join("config");
    let trace = stage.out.join("broker.jsonl").to_string_lossy().into_owned();
    let tap = stage.free_port(port.saturating_add(40))?.to_string();
    let mut programs = Vec::new();
    let mut args = ["--cli", "--hci-tcp"].map(String::from).to_vec();
    args.extend([format!("127.0.0.1:{port}"), "--shared-radio-emu".into(), tap.clone()]);
    args.extend(["--shared-radio-trace".to_string(), trace.clone()]);
    let device = if audio {
        let beside = stage.free_port(port.saturating_add(60))?.to_string();
        let headset = ["--codecs", "sbc", "--dual-mode", "--le-link", "--second-port", &beside].map(String::from);
        programs.push(stage.python("emu_sink.py", "headset", port, &headset)?.0);
        args.extend(["-d", SINK_ADDRESS, "-c", "sbc", "--test-tone", "--duration", SHARE_SECONDS].map(String::from));
        let link = format!("tcp-client:127.0.0.1:{beside}");
        start(stage, "device", port, &["--transport", &link])?
    } else {
        args.extend(["--scan", SHARE_SECONDS].map(String::from));
        start(stage, "device", port, &[])?
    };
    let (running, device) = device;
    programs.push(running);
    let address = device.run("state", json!({}))?["address"].clone();
    let settings = json!({
        "debug_mode": true,
        "dev_features": {"peripherals": true},
        "shared_radio_enabled": true,
        "shared_radio_adapter": "1209:0001", // never opened
        "shared_radio_peers": [{"address": address, "name": ""}, {"address": STATIC_ADDRESS, "name": ""}],
    });
    write(&config.join("settings.json"), &settings.to_string())?;
    let mut core = stage.core("bluecaster", &config, &args, &[("BLUECASTER_LOG", "debug")])?;

    let mut outcome = Outcome { detail: "no reports".to_string(), ..Outcome::default() };
    let link = format!("usbip:127.0.0.1:{tap}");
    let windows = start(stage, "windows", port, &["--transport", &link, "--broker-trace", &trace]);
    let played = windows.and_then(|(running, windows)| {
        programs.push(running);
        share_input(stage, scenario, audio, &device, &windows, &mut outcome)
    });
    outcome.failures.extend(played.err());
    if let Some(exit) = core.ended() {
        outcome.failures.push(exited(exit));
    }
    device.close();
    // Not asked to end: that would log more states after the stream's
    core.kill();
    programs.iter_mut().for_each(Running::stop);
    let text = read_text(&stage.out.join("bluecaster.log"));
    if text.contains(NO_SHARE) {
        return Ok(release_build(stage, "--shared-radio-emu"));
    }
    if text.contains("panicked at") {
        outcome.failures.push("BlueCaster panicked (see bluecaster.log)".to_string());
    }
    if audio {
        outcome.failures.extend(stream_ran_through(&text));
    }
    Ok(outcome)
}

/// The stream to the headset started once and never ended
fn stream_ran_through(log: &str) -> Option<String> {
    let states: Vec<_> = regex(r"(?m)^\[(\w+)\]").captures_iter(log).map(|c| c[1].to_string()).collect();
    let starts = states.iter().filter(|s| *s == "Streaming").count();
    let right = starts == 1 && states.last().is_some_and(|s| s == "Streaming");
    (!right).then(|| format!("the stream did not run through: {states:?}"))
}

/// Enough audio packets in the broker's trace, and no long time without one:
/// what to report, and the failures
fn judge_audio(trace: &Value) -> (String, Vec<String>) {
    let is_media = |e: &&Value| e["kind"] == "acl" && e["length"].as_u64().is_some_and(|l| l > MEDIA_LENGTH);
    let times: Vec<_> = entries(trace).iter().filter(is_media).map(|e| e["ms"].as_u64().unwrap_or_default()).collect();
    let media = times.len();
    let gap = times.windows(2).map(|t| t[1].saturating_sub(t[0])).max().unwrap_or_default();
    let mut failures = Vec::new();
    if media < MIN_MEDIA {
        failures.push(format!("only {media} audio packets went out meanwhile"));
    }
    if gap > MAX_AUDIO_GAP_MS {
        failures.push(format!("no audio packet went out for {gap} ms"));
    }
    (format!("{media} audio packets meanwhile, at most {gap} ms apart"), failures)
}

/// Every report the device sends must arrive at the stand-in for Windows, as
/// it was sent
fn share_input(
    stage: &Stage,
    scenario: &str,
    audio: bool,
    device: &Client,
    windows: &Client,
    outcome: &mut Outcome,
) -> Result<(), String> {
    let count = |filter: Value| windows.run("broker", filter);
    let started = if audio { count(json!({"count_only": true}))?["last_seq"].clone() } else { Value::Null };
    play(stage, scenario, &BTreeMap::from([("device", device), ("windows", windows)]))?;
    let sent = reports(device, json!({"dir": "sent", "kind": "input_report"}))?;
    let got = reports(windows, json!({"kind": "input_report"}))?;
    let packets = &count(json!({"count_only": true}))?["packets"];
    outcome.detail = format!("{} reports, {} arrived, {packets} packets traced", sent.len(), got.len());
    if let Some((at, got, sent)) = difference(&got, &sent) {
        outcome.failures.push(format!("report {at} on: {got:?}, sent {sent:?}"));
    }
    if audio {
        let trace = count(json!({"since": started, "source": "bluecaster"}))?;
        let (detail, failures) = judge_audio(&trace);
        outcome.detail += &format!(", {detail}");
        outcome.failures.extend(failures);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "hid final: reports=2 events=3 undecoded=0 blocked=0\n";

    fn judged(log: &str, record: &str) -> Vec<String> {
        let sent = ["010000040000000000", "010000000000000000"].map(String::from).to_vec();
        judge_input(log, sent, Some(record)).expect("judged").failures
    }

    #[test]
    fn a_lost_or_changed_input_fails() {
        let right = LOG.replace("events=3", "events=2");
        assert_eq!(judged(&right, "key 0x1e down\nkey 0x1e up\nexit 0\n"), Vec::<String>::new());
        assert_eq!(judged(LOG, "key 0x1e down\nkey 0x1e up\n"), ["events=3, expected 2"]);
        assert_eq!(
            judged(&right, "key 0x1e down\n"),
            ["the record differs from input 2 on: [], expected [\"key 0x1e up\"]"]
        );
        assert_eq!(judged("", ""), ["no \"hid final:\" line (see bluecaster.log)"]);
    }

    #[test]
    fn a_stream_that_stops_or_starts_again_fails() {
        assert_eq!(stream_ran_through("[Connecting] x\n[Streaming] y\nno [Idle] state\n"), None);
        for log in ["", "[Streaming]\n[Idle]\n", "[Streaming]\n[Connecting]\n[Streaming]\n"] {
            assert!(stream_ran_through(log).is_some(), "{log}");
        }
    }

    #[test]
    fn audio_packets_that_are_few_or_far_apart_fail() {
        let judged = |count: u64, pause: u64| {
            let packet = |i| json!({"kind": "acl", "length": 600, "ms": i * 20 + if i > 50 { pause } else { 0 }});
            let mut packets: Vec<_> = (0..count).map(packet).collect();
            packets.insert(60, json!({"kind": "acl", "length": 20, "ms": 1200}));
            judge_audio(&json!({"entries": packets})).1
        };
        assert_eq!(judged(100, 980), Vec::<String>::new());
        assert_eq!(judged(99, 0), ["only 99 audio packets went out meanwhile"]);
        assert_eq!(judged(100, 981), ["no audio packet went out for 1001 ms"]);
    }
}
