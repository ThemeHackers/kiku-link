//! The cases driven by commands to a debug peer.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::client::Client;
use super::reports::{expected_record, merge_moves};
use super::scenario::Scenario;
use crate::headphones::describe;
use crate::process::{Command, Exit, Running};
use crate::stage::{Outcome, Stage};
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, read_text, regex};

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
/// Data packets of Windows that may be in the emulated adapter at a time, of
/// its 8 buffers (broker/credits.rs)
const WINDOWS_SHARE: u64 = 2;
/// A slow classic link, and what connecting may add
const PUSH_BYTES_PER_SECOND: f64 = 30_000.0;
const PUSH_START_S: f64 = 5.0;
/// Of LE devices that are not listed, the stand-in gets 50 reports a second,
/// and once as many more at the start (broker/nearby.rs)
const REPORTS_PER_SECOND: usize = 100;
/// Fewer than this means that the stand-in finds hardly any
const MIN_REPORTS_PER_SECOND: usize = 10;
/// What a release build says to the options for tests
pub(crate) const NO_RECORD: &str = "is a test switch of debug builds";
const NO_SHARE: &str = "--shared-radio-emu needs a debug build";
/// The reports that let go of everything: a lost link does the same
const RELEASED: [&str; 3] = ["010000000000000000", "02000000000000", "0300"];

#[derive(Debug, Clone, Copy)]
pub enum PeerCase {
    /// The unit tests of the peer written in Python
    Unit,
    /// Two peers, files from one to the other. Needs no core
    Push,
    /// Two peers, a gamepad and one in the PC's place. Needs no core
    Gamepad,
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
    Share(ShareCase),
}

/// Share with Windows: device, BlueCaster's broker, stand-in for Windows
#[derive(Debug, Clone, Copy)]
pub struct ShareCase {
    pub scenario: &'static str,
    what: Shared,
    listed: Listed,
    pairs: bool,
    /// More options of the headset (those of `emu_sink.py`) and of BlueCaster,
    /// which streams to it meanwhile. None: there is no headset
    audio: Option<[&'static [&'static str]; 2]>,
}

/// What a scenario of the shared adapter is about
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shared {
    /// Input reports, and a file before them in some
    Keyboard,
    /// Files from the stand-in
    Files,
    /// Files from the device to the stand-in
    FilesToWindows,
    /// Neither: the device sends no input
    Nothing,
}

/// The LE devices BlueCaster lets Windows see
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listed {
    /// The device, by its public and its static address
    Device,
    /// The device, by the private address it takes next
    PrivateAddress,
    /// Another one
    Another,
    /// None is listed, and Windows may see all of them
    All,
}

impl ShareCase {
    pub const fn new(scenario: &'static str, what: Shared) -> ShareCase {
        ShareCase { scenario, what, listed: Listed::Device, pairs: false, audio: None }
    }

    pub const fn listed(self, listed: Listed) -> ShareCase {
        ShareCase { listed, ..self }
    }

    /// The classic device pairs with the stand-in: BlueCaster has to remember
    /// that it is Windows'
    pub const fn pairs(self) -> ShareCase {
        ShareCase { pairs: true, ..self }
    }

    /// Beside a stream to a headset
    pub const fn beside_audio(self) -> ShareCase {
        ShareCase { audio: Some([&[], &[]]), ..self }
    }

    /// The same, but the headset connects by itself after 12 s
    pub const fn headset_connects(self) -> ShareCase {
        ShareCase { audio: Some([&["--pages-first", "12"], &["--listen-idle"]]), ..self }
    }
}

impl Listed {
    /// `state`: that of the device
    fn addresses(self, state: &Value) -> Vec<Value> {
        match self {
            Listed::Device => vec![state["address"].clone(), STATIC_ADDRESS.into()],
            Listed::PrivateAddress => vec![state["private_address"].clone()],
            Listed::Another => vec![STATIC_ADDRESS.into()],
            Listed::All => Vec::new(),
        }
    }
}

/// A debug peer that runs, and the TCP port of BlueCaster's adapter
struct Device {
    /// The adapters, if they are programs of their own, last
    programs: Vec<Running>,
    client: Client,
    port: u16,
}

pub fn run(stage: &Stage, case: PeerCase, port: u16) -> Result<Outcome, String> {
    match case {
        PeerCase::Unit => unit(stage),
        PeerCase::Push => push(stage, port),
        PeerCase::Gamepad => gamepad(stage, port),
        PeerCase::Input { scenario, seconds, device, recorded } => {
            input(stage, port, scenario, seconds, device, recorded)
        }
        PeerCase::DryRun => dry_run(stage, port),
        PeerCase::Share(case) => share(stage, port, &case),
    }
}

/// Starts a debug peer on an adapter and connects to it. `link`: the TCP
/// address of the adapter, or `usbip:...`; None: the Python peer brings its
/// own, and serves BlueCaster's on `port`
pub(crate) fn start(
    stage: &Stage,
    name: &str,
    port: u16,
    link: Option<&str>,
    more: &[&str],
) -> Result<(Running, Client), String> {
    let files = stage.out.join(format!("{name}-files"));
    let mut args = vec!["--control-port".to_string(), "0".to_string()];
    args.extend(["--files".to_string(), files.to_string_lossy().into_owned()]);
    args.extend(more.iter().map(|a| a.to_string()));
    let (running, ready) = if stage.options.python_peer {
        args.extend(link.into_iter().flat_map(|l| {
            let link = if l.starts_with("usbip:") { l.to_string() } else { format!("tcp-client:{l}") };
            ["--transport".to_string(), link]
        }));
        stage.python("debug_peer.py", name, port, &args)?
    } else {
        let link = link.ok_or("the debug peer needs an adapter")?;
        let link = if link.starts_with("usbip:") { link.to_string() } else { format!("tcp:{link}") };
        stage.peer(name, &link, &args)?
    };
    let control = regex(r"control=(\S+)").captures(&ready).ok_or(format!("no control port in \"{ready}\""))?;
    Ok((running, Client::connect(&control[1])?))
}

pub(crate) fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// A debug peer with an adapter in reach of BlueCaster's
fn device_beside(stage: &Stage, name: &str, port: u16) -> Result<Device, String> {
    if stage.options.python_peer {
        let port = stage.free_port(port)?;
        let (running, client) = start(stage, name, port, None, &[])?;
        return Ok(Device { programs: vec![running], client, port });
    }
    let adapters = [format!("{BLUECASTER_ADDRESS} --le"), format!("{PEER_ADDRESS} --le")];
    let (controllers, ports) = stage.controllers(&adapters.each_ref().map(String::as_str))?;
    let (running, client) = start(stage, name, port, Some(&local(ports[1])), &["--pc", BLUECASTER_ADDRESS])?;
    Ok(Device { programs: vec![running, controllers], client, port: ports[0] })
}

/// The same beside emulated headphones with these options
fn device_and_headset(stage: &Stage, name: &str, port: u16, options: &[&str]) -> Result<Device, String> {
    let options: Vec<String> = ["--codecs", "sbc"].iter().chain(options).map(|o| o.to_string()).collect();
    let headset = |port, more: &[String]| {
        let headset = stage.python("emu_sink.py", "headset", port, &[&options[..], more].concat())?;
        Ok::<_, String>(headset.0)
    };
    if stage.options.python_peer {
        let (port, beside) = (stage.free_port(port)?, stage.free_port(port.saturating_add(60))?);
        let more = ["--dual-mode", "--le-link", "--second-port", &beside.to_string()].map(String::from);
        let headset = headset(port, &more)?;
        let (running, client) = start(stage, name, port, Some(&local(beside)), &[])?;
        return Ok(Device { programs: vec![running, headset], client, port });
    }
    let adapters = [format!("{BLUECASTER_ADDRESS} --le"), format!("{PEER_ADDRESS} --le"), SINK_ADDRESS.to_string()];
    let (controllers, ports, control) = stage.controlled(&adapters.each_ref().map(String::as_str))?;
    let headset = if stage.options.python_headset {
        headset(ports[0], &["--rust-controller".to_string(), ports[2].to_string()])?
    } else {
        stage.headset("headset", &format!("tcp:{}", local(ports[2])), &control, &describe(&options)?)?
    };
    let (running, client) = start(stage, name, port, Some(&local(ports[1])), &[])?;
    Ok(Device { programs: vec![running, headset, controllers], client, port: ports[0] })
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

pub(crate) fn write(path: &Path, content: &str) -> Result<(), String> {
    let folder = path.parent().unwrap_or(path);
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(path, content))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn entries(log: &Value) -> &[Value] {
    log["entries"].as_array().map_or(&[], Vec::as_slice)
}

/// The input reports in a peer's log, in hex
pub(crate) fn reports(client: &Client, filter: Value) -> Result<Vec<String>, String> {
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
    // The sender has BlueCaster's place
    let Device { mut programs, client: to_receiver, port } = device_beside(stage, "receiver", port)?;
    let (sender, to_sender) = start(stage, "sender", port, Some(&local(port)), &[])?;
    programs.insert(0, sender);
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
    programs.iter_mut().for_each(Running::stop);
    let bytes: u64 = files.iter().filter_map(|f| f["size"].as_u64()).sum();
    let detail = format!("{} files, {bytes} bytes received", files.len());
    Ok(Outcome { failures, detail, skipped: None })
}

/// Every report of the gamepad arrives as it was sent
fn gamepad(stage: &Stage, port: u16) -> Result<Outcome, String> {
    let Device { mut programs, client: gamepad, port } = device_beside(stage, "gamepad", port)?;
    let (running, pc) = start(stage, "pc", port, Some(&local(port)), &[])?;
    programs.insert(0, running);
    let mut failures = Vec::new();
    failures.extend(play(stage, "gamepad", &BTreeMap::from([("gamepad", &gamepad), ("pc", &pc)])).err());
    let sent = reports(&gamepad, json!({"dir": "sent", "kind": "input_report"}))?;
    let got = reports(&pc, json!({"kind": "input_report"}))?;
    if got != sent || sent.is_empty() {
        failures.push(format!("{got:?} arrived, sent {sent:?}"));
    }
    programs.iter_mut().for_each(Running::stop);
    Ok(Outcome { failures, detail: format!("{} reports, {} arrived", sent.len(), got.len()), skipped: None })
}

fn dry_run(stage: &Stage, port: u16) -> Result<Outcome, String> {
    let config = stage.out.join("config");
    write(&config.join("settings.json"), r#"{"debug_mode": true, "hid_host": true}"#)?;
    write(&config.join("devices").join("hid_devices.txt"), &format!("{PEER_ADDRESS}|Debug peer\n"))?;
    let Device { mut programs, client: _client, port } = device_beside(stage, "peer", port)?;
    let args = ["--cli", "--hci-tcp", &format!("127.0.0.1:{port}"), "--scan", "3"].map(String::from);
    let mut core = stage.core("bluecaster", &config, &args, &[("BLUECASTER_LOG", "debug")])?;
    let exit = core.finish(Duration::from_secs(60));
    programs.iter_mut().for_each(Running::stop);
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
pub(crate) fn release_build(stage: &Stage, option: &str) -> Outcome {
    let failure = format!("{option} needs a debug build of bluecaster-core (--bluecaster)");
    let skipped = (!stage.options.by_name).then_some("needs a debug build of bluecaster-core");
    Outcome { failures: vec![failure], detail: "release build".to_string(), skipped }
}

pub(crate) fn exited(exit: Exit) -> String {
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
    let Device { mut programs, client, port } = device_beside(stage, "peer", port)?;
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
    programs.iter_mut().for_each(Running::stop);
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

fn share(stage: &Stage, port: u16, case: &ShareCase) -> Result<Outcome, String> {
    let config = stage.out.join("config");
    let trace = stage.out.join("broker.jsonl").to_string_lossy().into_owned();
    let tap = stage.free_port(port.saturating_add(40))?.to_string();
    let device = match case.audio {
        Some([headset, _]) => device_and_headset(stage, "device", port, headset)?,
        None => device_beside(stage, "device", port)?,
    };
    let Device { mut programs, client: device, port } = device;
    let mut args = ["--cli", "--hci-tcp"].map(String::from).to_vec();
    args.extend([local(port), "--shared-radio-emu".into(), tap.clone()]);
    args.extend(["--shared-radio-trace".to_string(), trace.clone()]);
    if let Some([_, options]) = case.audio {
        args.extend(["-d", SINK_ADDRESS, "-c", "sbc", "--test-tone", "--duration", SHARE_SECONDS].map(String::from));
        args.extend(options.iter().map(|o| o.to_string()));
    } else {
        args.extend(["--scan", SHARE_SECONDS].map(String::from));
    }
    let state = device.run("state", json!({}))?;
    let listed: Vec<_> = case.listed.addresses(&state).iter().map(|a| json!({"address": a, "name": ""})).collect();
    let settings = json!({
        "debug_mode": true,
        "dev_features": {"peripherals": true},
        "shared_radio_enabled": true,
        "shared_radio_adapter": "1209:0001", // never opened
        "shared_radio_all": case.listed == Listed::All,
        "shared_radio_peers": listed,
    });
    write(&config.join("settings.json"), &settings.to_string())?;
    // The broker tells BlueCaster's headset from other devices by this list
    write(&config.join("devices").join("devices.txt"), &format!("{SINK_ADDRESS}|Headset\n"))?;
    let mut core = stage.core("bluecaster", &config, &args, &[("BLUECASTER_LOG", "debug")])?;

    let mut outcome = Outcome { detail: "no reports".to_string(), ..Outcome::default() };
    let link = format!("usbip:127.0.0.1:{tap}");
    let windows = start(stage, "windows", port, Some(&link), &["--broker-trace", &trace]);
    let played = windows.and_then(|(running, windows)| {
        programs.insert(0, running);
        share_input(stage, case, &device, &windows, &mut outcome)
    });
    if played.is_ok() && case.pairs {
        let remembered = read_text(&config.join("devices").join("shared_radio_paired.txt"));
        outcome.failures.extend(only_paired(&remembered, state["address"].as_str().unwrap_or_default()));
    }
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
    if case.audio.is_some() {
        outcome.failures.extend(stream_ran_through(&text));
    }
    Ok(outcome)
}

/// BlueCaster remembers this device, and no other, as paired with Windows
fn only_paired(remembered: &str, device: &str) -> Option<String> {
    let remembered: Vec<_> = remembered.split_whitespace().collect();
    (remembered != [device]).then(|| format!("remembered as paired with Windows: {remembered:?}"))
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

/// The files the stand-in sent were not slower than over a slow link
fn slow_pushes(files: &[Value]) -> Vec<String> {
    let number = |f: &Value, name: &str| f[name].as_f64().unwrap_or(f64::MAX);
    let slow = files.iter().filter(|f| number(f, "seconds") > PUSH_START_S + number(f, "size") / PUSH_BYTES_PER_SECOND);
    slow.map(|f| format!("{} bytes took {} s", f["size"], f["seconds"])).collect()
}

/// The most data packets of Windows that were in the adapter at a time
fn most_at_adapter(trace: &[Value]) -> u64 {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let (mut at_adapter, mut most) = (BTreeMap::<u64, u64>::new(), 0);
    for entry in trace {
        for completed in list(&entry["completed"]) {
            if let (Some(handle), Some(count)) = (completed[0].as_u64(), completed[1].as_u64())
                && let Some(packets) = at_adapter.get_mut(&handle)
            {
                *packets = packets.saturating_sub(count);
            }
        }
        // Disconnection Complete
        if entry["event"] == "0x05"
            && let Some(handle) = entry["handle"].as_u64()
        {
            at_adapter.remove(&handle);
        }
        if entry["from"] == "bluecaster" {
            continue;
        }
        for out in list(&entry["out"]).iter().filter(|o| o["to"] == "controller" && o["kind"] == "acl") {
            *at_adapter.entry(out["handle"].as_u64().unwrap_or_default()).or_default() += 1;
            most = most.max(at_adapter.values().sum());
        }
    }
    most
}

/// The files of a scenario: how long they took, and the failures
fn judge_files(files: &[Value], trace: &[Value]) -> (String, Vec<String>) {
    let most = most_at_adapter(trace);
    let mut failures = slow_pushes(files);
    if !(1..=WINDOWS_SHARE).contains(&most) {
        failures.push(format!("{most} data packets of Windows in the adapter, its share is {WINDOWS_SHARE}"));
    }
    let seconds: Vec<_> = files.iter().map(|f| f["seconds"].to_string()).collect();
    (format!("files in {} s, {most} packets at a time", seconds.join(" + ")), failures)
}

/// The most of these times (in ms, in order) that are within a second
fn busiest_second(times: &[u64]) -> usize {
    let within = |(i, start): (usize, &u64)| times[i..].iter().take_while(|t| **t - start < 1000).count();
    times.iter().enumerate().map(within).max().unwrap_or_default()
}

/// The stand-in gets some of the advertisements of a crowd, but not all: what
/// to report, and the failure
fn judge_crowd(trace: &[Value]) -> (String, Option<String>) {
    let time = |e: &Value| e["ms"].as_u64().unwrap_or_default();
    let is_report = |e: &&Value| e["from"] == "controller" && (e["subevent"] == "0x02" || e["subevent"] == "0x0d");
    let heard: Vec<_> = trace.iter().filter(is_report).map(time).collect();
    let passed_on =
        |e: &Value| e["out"].as_array().map_or(0, |o| o.iter().filter(|o| o["to"] == "windows scan").count());
    let told: Vec<_> = trace.iter().flat_map(|e| std::iter::repeat_n(time(e), passed_on(e))).collect();
    let (heard, told) = (busiest_second(&heard), busiest_second(&told));
    let right = heard >= 2 * REPORTS_PER_SECOND && (MIN_REPORTS_PER_SECOND..=REPORTS_PER_SECOND).contains(&told);
    let failure = (!right).then(|| format!("{told} of {heard} advertisements a second went to the stand-in"));
    (format!("up to {heard} advertisements a second, {told} for the stand-in"), failure)
}

/// Every report the device sends must arrive at the stand-in for Windows, as
/// it was sent
fn share_input(
    stage: &Stage,
    case: &ShareCase,
    device: &Client,
    windows: &Client,
    outcome: &mut Outcome,
) -> Result<(), String> {
    let count = |filter: Value| windows.run("broker", filter);
    let audio = case.audio.is_some();
    let started = if audio { count(json!({"count_only": true}))?["last_seq"].clone() } else { Value::Null };
    play(stage, case.scenario, &BTreeMap::from([("device", device), ("windows", windows)]))?;
    let sent = reports(device, json!({"dir": "sent", "kind": "input_report"}))?;
    let got = reports(windows, json!({"kind": "input_report"}))?;
    let packets = &count(json!({"count_only": true}))?["packets"];
    outcome.detail = format!("{} reports, {} arrived, {packets} packets traced", sent.len(), got.len());
    if let Some((at, got, sent)) = difference(&got, &sent) {
        outcome.failures.push(format!("report {at} on: {got:?}, sent {sent:?}"));
    }
    if !entries(&device.run("log", json!({"kind": "crowd_done"}))?).is_empty() {
        let (detail, failure) = judge_crowd(entries(&count(json!({}))?));
        outcome.detail += &format!(", {detail}");
        outcome.failures.extend(failure);
    }
    let sent_files = json!({"kind": "file_sent"});
    let log = windows.run("log", sent_files.clone())?;
    let files = entries(&log);
    if !files.is_empty() {
        let (detail, failures) = judge_files(files, entries(&count(json!({}))?));
        outcome.detail += &format!(", {detail}");
        outcome.failures.extend(failures);
    }
    // Two empty lists are equal, too
    let nothing = match case.what {
        Shared::Keyboard => sent.is_empty(),
        Shared::Files => files.is_empty(),
        Shared::FilesToWindows => entries(&device.run("log", sent_files)?).is_empty(),
        Shared::Nothing => false,
    };
    if nothing {
        outcome.failures.push("the scenario sent nothing".to_string());
    }
    if case.what == Shared::Nothing && !sent.is_empty() {
        outcome.failures.push(format!("the device sent {} reports", sent.len()));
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
    fn a_slow_file_or_too_many_packets_fail() {
        let to_adapter = json!({"to": "controller", "kind": "acl", "handle": 1});
        let packet = json!({"from": "windows", "out": [to_adapter]});
        let done = json!({"from": "controller", "out": [], "completed": [[1, 1]]});
        let own = json!({"from": "bluecaster", "out": [to_adapter, to_adapter, to_adapter]});
        let file = |seconds: f64| json!({"size": 30_000, "seconds": seconds});
        let judged = |seconds, trace: &[&Value]| {
            judge_files(&[file(seconds)], &trace.iter().map(|e| (*e).clone()).collect::<Vec<_>>()).1
        };
        assert_eq!(judged(6.0, &[&packet, &own, &packet, &done, &packet]), Vec::<String>::new());
        assert_eq!(judged(6.1, &[&packet]), ["30000 bytes took 6.1 s"]);
        let gone = json!({"from": "controller", "out": [], "event": "0x05", "handle": 1});
        assert_eq!(judged(1.0, &[&packet, &packet, &gone, &packet]), Vec::<String>::new());
        assert_eq!(
            judged(1.0, &[&packet, &packet, &packet]),
            ["3 data packets of Windows in the adapter, its share is 2"]
        );
        assert_eq!(judged(1.0, &[&own]), ["0 data packets of Windows in the adapter, its share is 2"]);
    }

    #[test]
    fn a_crowd_must_be_large_and_thinned_out() {
        let judged = |heard: u64, told: u64| {
            let report = |i: u64| {
                let out = if i < told { json!([{"to": "windows scan"}]) } else { json!([]) };
                // The last one is in the next second
                json!({"from": "controller", "subevent": "0x0d", "ms": 5000 + i * 1000 / heard, "out": out})
            };
            judge_crowd(&(0..=heard).map(report).collect::<Vec<_>>())
        };
        assert_eq!(judged(200, 100), ("up to 200 advertisements a second, 100 for the stand-in".into(), None));
        for (heard, told) in [(199, 50), (300, 9), (300, 101)] {
            let failure = format!("{told} of {heard} advertisements a second went to the stand-in");
            assert_eq!(judged(heard, told).1, Some(failure));
        }
        assert!(judge_crowd(&[]).1.is_some());
    }

    #[test]
    fn only_the_paired_device_is_remembered() {
        assert_eq!(only_paired("00:A2:D0:00:00:20\n", PEER_ADDRESS), None);
        for wrong in ["", "00:A2:D0:00:00:02", "00:A2:D0:00:00:20\n00:A2:D0:00:00:02\n"] {
            assert!(only_paired(wrong, PEER_ADDRESS).is_some(), "{wrong}");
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
