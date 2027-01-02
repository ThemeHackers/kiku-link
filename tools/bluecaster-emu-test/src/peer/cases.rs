//! The cases driven by commands to a debug peer.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use bluecaster_emu_host::control::Control;
use serde_json::{Value, json};

use super::client::Client;
use super::reports::{expected_record, merge_moves};
use super::scenario::Scenario;
use crate::headphones::describe;
use crate::process::{Exit, Running, wait_for};
use crate::stage::{Outcome, Stage};
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, read_text, regex};

pub const PEER_ADDRESS: &str = "00:A2:D0:00:00:20";
/// The peer's random static address in some of the scenarios
const STATIC_ADDRESS: &str = "F0:A2:D0:00:00:21";
/// A hands-free headset for the stand-in
const HANDS_FREE_ADDRESS: &str = "00:A2:D0:00:00:03";
/// The options of an adapter with voice: its buffers, in bytes and packets
const VOICE_ADAPTER: &str = "--sco-buffers 60 8";
/// Keyboard lights BlueCaster is told to show: Num Lock and Scroll Lock
const LIGHTS: &str = "5";
/// How long BlueCaster may take until the stand-in can come
const CORE_START: Duration = Duration::from_secs(60);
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
    /// Two peers, files from one to the other. Needs no core
    Push,
    /// Two peers, a gamepad and one in the PC's place. Needs no core
    Gamepad,
    /// The gamepad as BlueCaster shows it to Windows over USB; a recorder
    /// stands in for Windows
    AsUsb {
        scenario: &'static str,
        device: &'static str,
    },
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
    /// More options of the headset (`headphones.rs`) and of BlueCaster,
    /// which streams to it meanwhile. None: there is no headset
    audio: Option<[&'static [&'static str]; 2]>,
    /// The adapters and the way to the stand-in carry voice, and there is a
    /// hands-free headset for the stand-in
    voice: bool,
    /// The stand-in's voice goes over USB/IP, as with Windows
    over_usb: bool,
    /// BlueCaster wants voice, too, from time to time, and its music pauses
    /// then
    conflict: bool,
    /// Windows lets the virtual controller go after the scenario. It is
    /// offered again, and a new stand-in with the keys of the first one plays
    /// this scenario
    again: Option<&'static str>,
    /// BlueCaster's adapter leaves this command unanswered once
    unanswered: Option<u16>,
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
        ShareCase {
            scenario,
            what,
            listed: Listed::Device,
            pairs: false,
            audio: None,
            voice: false,
            over_usb: false,
            conflict: false,
            again: None,
            unanswered: None,
        }
    }

    pub const fn listed(self, listed: Listed) -> ShareCase {
        ShareCase { listed, ..self }
    }

    /// The classic device pairs with the stand-in: BlueCaster has to remember
    /// that it is Windows'
    pub const fn pairs(self) -> ShareCase {
        ShareCase { pairs: true, ..self }
    }

    pub const fn unanswered(self, opcode: u16) -> ShareCase {
        ShareCase { unanswered: Some(opcode), ..self }
    }

    /// The case plays this scenario
    pub fn plays(&self, scenario: &str) -> bool {
        self.scenario == scenario || self.again == Some(scenario)
    }

    pub const fn then_attached_again(self, scenario: &'static str) -> ShareCase {
        ShareCase { again: Some(scenario), ..self }
    }

    /// Beside a stream to a headset
    pub const fn beside_audio(self) -> ShareCase {
        ShareCase { audio: Some([&[], &[]]), ..self }
    }

    pub const fn voice(self) -> ShareCase {
        ShareCase { voice: true, ..self }
    }

    /// The same over the isochronous interface of the virtual controller
    pub const fn voice_over_usb(self) -> ShareCase {
        ShareCase { over_usb: true, ..self.voice() }
    }

    /// Beside a stream to a headset whose microphone BlueCaster turns on and
    /// off, too
    pub const fn both_want_voice(self) -> ShareCase {
        const TURNS: &[&str] = &["--headset-mic-toggle", "3,15,25,29,40,60", "--mic-output", "{out}/mic.wav"];
        ShareCase { audio: Some([&["--hfp"], TURNS]), conflict: true, ..self.voice() }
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
            Listed::Device => vec![state["address"].clone(), STATIC_ADDRESS.into(), HANDS_FREE_ADDRESS.into()],
            Listed::PrivateAddress => vec![state["private_address"].clone()],
            Listed::Another => vec![STATIC_ADDRESS.into()],
            Listed::All => Vec::new(),
        }
    }
}

/// A debug peer that runs, and the TCP port of BlueCaster's adapter
pub(crate) struct Device {
    /// The adapters, if they are programs of their own, last
    pub(crate) programs: Vec<Running>,
    pub(crate) client: Client,
    pub(crate) port: u16,
    /// The control channel of the adapters
    pub(crate) control: String,
}

pub fn run(stage: &Stage, case: PeerCase) -> Result<Outcome, String> {
    match case {
        PeerCase::Push => push(stage),
        PeerCase::Gamepad => gamepad(stage),
        PeerCase::AsUsb { scenario, device } => as_usb(stage, scenario, device),
        PeerCase::Input { scenario, seconds, device, recorded } => input(stage, scenario, seconds, device, recorded),
        PeerCase::DryRun => dry_run(stage),
        PeerCase::Share(case) => share(stage, &case),
    }
}

/// Starts a debug peer and connects to it. `link`: the TCP address of its
/// adapter, `usbip:...`, `packets:...` or `usb:...`
pub(crate) fn start(stage: &Stage, name: &str, link: &str, more: &[&str]) -> Result<(Running, Client), String> {
    let files = stage.out.join(format!("{name}-files"));
    let mut args = vec!["--control-port".to_string(), "0".to_string()];
    args.extend(["--files".to_string(), files.to_string_lossy().into_owned()]);
    args.extend(more.iter().map(|a| a.to_string()));
    let link = if ["usb", "packets:"].iter().any(|kind| link.starts_with(kind)) {
        link.to_string()
    } else {
        format!("tcp:{link}")
    };
    let (running, ready) = stage.peer(name, &link, &args)?;
    let control = regex(r"control=(\S+)").captures(&ready).ok_or(format!("no control port in \"{ready}\""))?;
    Ok((running, Client::connect(&control[1])?))
}

pub(crate) fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// A debug peer with an adapter in reach of BlueCaster's
fn device_beside(stage: &Stage, name: &str) -> Result<Device, String> {
    let adapters = [format!("{BLUECASTER_ADDRESS} --le"), format!("{PEER_ADDRESS} --le")];
    let (controllers, ports, control) = stage.controlled(&adapters.each_ref().map(String::as_str))?;
    let (running, client) = start(stage, name, &local(ports[1]), &["--pc", BLUECASTER_ADDRESS])?;
    Ok(Device { programs: vec![running, controllers], client, port: ports[0], control })
}

/// The same beside emulated headphones with these options
pub(crate) fn device_and_headset(stage: &Stage, name: &str, options: &[&str]) -> Result<Device, String> {
    let options: Vec<String> = ["--codecs", "sbc"].iter().chain(options).map(|o| o.to_string()).collect();
    let adapters = [format!("{BLUECASTER_ADDRESS} --le"), format!("{PEER_ADDRESS} --le"), SINK_ADDRESS.to_string()];
    let (controllers, ports, control) = stage.controlled(&adapters.each_ref().map(String::as_str))?;
    let headset = stage.headset("headset", &format!("tcp:{}", local(ports[2])), &control, &describe(&options)?)?;
    let (running, client) = start(stage, name, &local(ports[1]), &[])?;
    Ok(Device { programs: vec![running, headset, controllers], client, port: ports[0], control })
}

/// The device of a case with voice, beside a hands-free headset for the
/// stand-in, and BlueCaster's headset if it has one
fn devices_with_voice(stage: &Stage, case: &ShareCase) -> Result<Device, String> {
    let le = [BLUECASTER_ADDRESS, PEER_ADDRESS].map(|a| format!("{a} --le {VOICE_ADAPTER}"));
    let headsets = [HANDS_FREE_ADDRESS, SINK_ADDRESS].map(|a| format!("{a} {VOICE_ADAPTER}"));
    let adapters = le.iter().chain(&headsets).map(String::as_str).collect::<Vec<_>>();
    let (controllers, ports, control) = stage.controlled(&adapters)?;
    let mut programs = Vec::new();
    let mut headset = |name, port, options: &[&str]| {
        let options: Vec<String> = ["--codecs", "sbc"].iter().chain(options).map(|o| o.to_string()).collect();
        let link = format!("tcp:{}", local(port));
        programs.push(stage.headset(name, &link, &control, &describe(&options)?)?);
        Ok::<(), String>(())
    };
    headset("hands-free", ports[2], &["--hfp"])?;
    if let Some([options, _]) = case.audio {
        headset("headset", ports[3], options)?;
    }
    let (running, client) = start(stage, "device", &local(ports[1]), &[])?;
    programs.insert(0, running);
    programs.push(controllers);
    Ok(Device { programs, client, port: ports[0], control })
}

/// Runs a scenario of `tools/emu/peer/scenarios`; its steps go to
/// `scenario.log`
fn play(stage: &Stage, name: &str, clients: &BTreeMap<&str, &Client>) -> Result<(), String> {
    play_to("scenario.log", stage, name, clients)
}

fn play_to(log: &str, stage: &Stage, name: &str, clients: &BTreeMap<&str, &Client>) -> Result<(), String> {
    let folder = &stage.options.scenarios;
    let scenario = Scenario::load(&folder.join(format!("{name}.json")))?;
    let mut log = std::fs::File::create(stage.out.join(log)).map_err(|e| format!("{log}: {e}"))?;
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

fn push(stage: &Stage) -> Result<Outcome, String> {
    push_over(stage, &[], |port| Ok(local(port)))
}

/// `more`: options of the sender. `way`: called with the port of the sender's
/// adapter, the sender's way to it
pub(crate) fn push_over(
    stage: &Stage,
    more: &[&str],
    way: impl FnOnce(u16) -> Result<String, String>,
) -> Result<Outcome, String> {
    // The sender has BlueCaster's place
    let Device { mut programs, client: to_receiver, port, .. } = device_beside(stage, "receiver")?;
    let (sender, to_sender) = start(stage, "sender", &way(port)?, more)?;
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
    // The way a peer gives its adapter back
    to_sender.run("quit", json!({}))?;
    let exit = programs[0].finish(Duration::from_secs(10));
    if !exit.ok() {
        failures.push(format!("the sender ended with {exit}"));
    }
    programs.iter_mut().for_each(Running::stop);
    let bytes: u64 = files.iter().filter_map(|f| f["size"].as_u64()).sum();
    let detail = format!("{} files, {bytes} bytes received", files.len());
    Ok(Outcome { failures, detail, skipped: None })
}

/// Every report of the gamepad arrives as it was sent
fn gamepad(stage: &Stage) -> Result<Outcome, String> {
    let Device { mut programs, client: gamepad, port, .. } = device_beside(stage, "gamepad")?;
    let (running, pc) = start(stage, "pc", &local(port), &[])?;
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

/// BlueCaster shows the gamepad as it is, passes on every report, and its
/// feature and output reports the other way
fn as_usb(stage: &Stage, scenario: &str, device: &str) -> Result<Outcome, String> {
    const SECONDS: u32 = 12;
    let record = stage.out.join("record.txt");
    let Device { mut programs, client, port, .. } = device_beside(stage, "peer")?;
    let mut args = ["--cli", device, PEER_ADDRESS, "--hid-test"].map(String::from).to_vec();
    args.extend([SECONDS.to_string(), "--hci-tcp".into(), local(port), "--hci-capture-keep".into(), "audio".into()]);
    args.extend(["--hci-capture".into(), stage.out.join("bluecaster.pklg").to_string_lossy().into_owned()]);
    args.extend(["--hid-usb-record".into(), record.to_string_lossy().into_owned()]);
    let mut core = stage.core("bluecaster", &stage.out.join("config"), &args, &[("BLUECASTER_LOG", "debug")])?;
    let played = play(stage, scenario, &BTreeMap::from([("peer", &client)]));
    let exit = core.finish(Duration::from_secs(u64::from(SECONDS) + 30));
    let sent = reports(&client, json!({"dir": "sent", "kind": "input_report"}));
    client.close();
    programs.iter_mut().for_each(Running::stop);
    if read_text(&stage.out.join("bluecaster.log")).contains("--hid-usb-record needs a debug build") {
        return Ok(release_build(stage, "--hid-usb-record"));
    }
    let mut failures: Vec<String> = played.err().into_iter().collect();
    if !exit.ok() {
        failures.push(exited(exit));
    }
    let sent = sent?;
    let mut expected = vec!["hid 1209:0001".to_string(), "feature 05 0a 0b 0c 0d".into()];
    expected.extend(sent.iter().map(|r| format!("input {r}")));
    expected.push("unplugged".into());
    let mut got: Vec<_> = read_text(&record).lines().map(String::from).collect();
    // The feature report may come before or after an input report
    got.sort();
    expected.sort();
    if got != expected || sent.is_empty() {
        failures.push(format!("recorded {got:?}, expected {expected:?}"));
    }
    Ok(Outcome { failures, detail: format!("{} reports shown to the recorder", sent.len()), skipped: None })
}

fn dry_run(stage: &Stage) -> Result<Outcome, String> {
    let config = stage.out.join("config");
    write(&config.join("settings.json"), r#"{"debug_mode": true, "hid_host": true}"#)?;
    write(&config.join("devices").join("hid_devices.txt"), &format!("{PEER_ADDRESS}|Debug peer\n"))?;
    let Device { mut programs, client: _client, port, .. } = device_beside(stage, "peer")?;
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

fn input(stage: &Stage, scenario: &str, seconds: u32, device: &str, recorded: bool) -> Result<Outcome, String> {
    let record = stage.out.join("record.txt");
    let Device { mut programs, client, port, .. } = device_beside(stage, "peer")?;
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

/// The port on which BlueCaster waits for the stand-in, by its log
fn stand_in_port(log: &str) -> Option<u16> {
    regex(r"the stand-in's port: (\d+)\s").captures(log)?[1].parse().ok()
}

fn share(stage: &Stage, case: &ShareCase) -> Result<Outcome, String> {
    let config = stage.out.join("config");
    let trace = stage.out.join("broker.jsonl").to_string_lossy().into_owned();
    let device = match case.audio {
        _ if case.voice => devices_with_voice(stage, case)?,
        Some([headset, _]) => device_and_headset(stage, "device", headset)?,
        None => device_beside(stage, "device")?,
    };
    let Device { mut programs, client: device, port, control } = device;
    if let Some(opcode) = case.unanswered {
        let fault = json!({"cmd": "install", "controller": 0, "kind": "no_answer", "opcode": opcode, "times": 1});
        Control::connect(&control, |_| ())?.ask(&fault)?;
    }
    let mut args = ["--cli", "--hci-tcp"].map(String::from).to_vec();
    let packets = case.voice && !case.over_usb;
    // BlueCaster picks the port itself. One picked here would be free until
    // then, and the system could give it to another program of the case.
    let any_port = if packets { "packets:0" } else { "0" };
    args.extend([local(port), "--shared-radio-emu".into(), any_port.into()]);
    args.extend(["--shared-radio-trace".to_string(), trace.clone()]);
    if let Some([_, options]) = case.audio {
        args.extend(["-d", SINK_ADDRESS, "-c", "sbc", "--test-tone", "--duration", SHARE_SECONDS].map(String::from));
        args.extend(options.iter().map(|o| o.replace("{out}", &stage.out.to_string_lossy())));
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
        "shared_radio_voice": case.over_usb,
    });
    write(&config.join("settings.json"), &settings.to_string())?;
    // The broker tells BlueCaster's headset from other devices by this list
    write(&config.join("devices").join("devices.txt"), &format!("{SINK_ADDRESS}|Headset\n"))?;
    let mut core = stage.core("bluecaster", &config, &args, &[("BLUECASTER_LOG", "debug")])?;

    let mut outcome = Outcome { detail: "no reports".to_string(), ..Outcome::default() };
    let log = stage.out.join("bluecaster.log");
    let mut tap = None;
    wait_for(CORE_START, || {
        let ended = core.ended().is_some();
        tap = stand_in_port(&read_text(&log));
        (ended || tap.is_some()).then_some(())
    });
    let windows = tap.ok_or("BlueCaster did not share its adapter (see bluecaster.log)".to_string()).map(|tap| {
        let link = format!("{}:127.0.0.1:{tap}", if packets { "packets" } else { "usbip" });
        let keys = stage.out.join("windows-keys.json").to_string_lossy().into_owned();
        move |name: &str| start(stage, name, &link, &["--broker-trace", &trace, "--keys", &keys])
    });
    let played = windows.and_then(|attach| {
        let mut attach = |name: &str| {
            let (running, windows) = attach(name)?;
            programs.insert(0, running);
            Ok(windows)
        };
        share_input(stage, case, &device, &mut attach, &mut outcome)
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
    let text = read_text(&log);
    if text.contains(NO_SHARE) {
        return Ok(release_build(stage, "--shared-radio-emu"));
    }
    if text.contains("panicked at") {
        outcome.failures.push("BlueCaster panicked (see bluecaster.log)".to_string());
    }
    if case.conflict {
        outcome.failures.extend(stream_outlived_a_refusal(&text));
    } else if case.audio.is_some() {
        outcome.failures.extend(stream_ran_through(&text));
    }
    if case.voice {
        let (detail, failures) = judge_voice(&read_text(&stage.out.join("scenario.log")));
        outcome.detail += &format!(", {detail}");
        outcome.failures.extend(failures);
        let own = if case.conflict { "headset" } else { "" };
        for name in ["hands-free", own].iter().filter(|n| !n.is_empty()) {
            let (detail, failure) = judge_headset(name, &read_text(&stage.out.join(format!("{name}.log"))));
            outcome.detail += &detail;
            outcome.failures.extend(failure);
        }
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

/// What came in over voice links, from the steps of a scenario that listened:
/// what to report, and the failures. The steps themselves check the tone.
fn judge_voice(steps: &str) -> (String, Vec<String>) {
    let (mut heard, mut failures) = (Vec::new(), Vec::new());
    for line in steps.lines().filter(|l| l.contains("(voice_listen): ")) {
        let result =
            line.split_once("): ").and_then(|(_, r)| serde_json::from_str::<Value>(r).ok()).unwrap_or_default();
        let number = |name: &str| result[name].as_u64().unwrap_or_default();
        let (good, blocks) = (number("good_blocks"), number("blocks"));
        heard.push(format!("{good}/{blocks}"));
        if number("bad") > 0 {
            failures.push(format!("{} voice packets came in damaged", result["bad"]));
        }
        if number("sent") == 0 {
            failures.push("no voice went out meanwhile".to_string());
        }
    }
    (format!("voice blocks with the tone: {}", heard.join(" ")), failures)
}

/// What a headset heard last, if it had a voice link: the PC's tone. What to
/// report, and the failure
fn judge_headset(name: &str, log: &str) -> (String, Option<String>) {
    let Some(last) = log.lines().rfind(|l| l.contains("HFP rx:")) else { return (String::new(), None) };
    let failure = (!last.contains(" tone ok ")).then(|| format!("{name}: no tone from the PC: {last}"));
    (format!(", {name}: {last}"), failure)
}

/// The stream to the headset never ended, and went on after the one time the
/// headset's microphone was refused
fn stream_outlived_a_refusal(log: &str) -> Option<String> {
    const REFUSED: &str = "voice: the audio connection failed (0x0d), back to A2DP";
    let states: Vec<_> = regex(r"(?m)^\[(\w+)\]").captures_iter(log).map(|c| c[1].to_string()).collect();
    let started = states.iter().skip_while(|s| *s != "Streaming").collect::<Vec<_>>();
    let refusals = log.matches(REFUSED).count();
    let right = !started.is_empty() && started.iter().all(|s| *s == "Streaming") && refusals == 1;
    (!right).then(|| format!("{refusals} refusals of the microphone, expected 1, and the states {states:?}"))
}

/// The part of the trace from the stand-in's voice link to BlueCaster's next
/// one: its music plays all that time
fn between_voice_links(trace: &[Value]) -> &[Value] {
    let has = |e: &Value, to: &str, name: &str, value: &str| {
        entries(&json!({"entries": e["out"]})).iter().any(|o| o["to"] == to && o[name] == value)
    };
    let start = trace.iter().position(|e| has(e, "windows", "event", "0x2c")).unwrap_or(trace.len());
    let own = |e: &Value| e["from"] == "bluecaster" && has(e, "controller", "opcode", "0x0428");
    let length = trace[start..].iter().position(own).unwrap_or(0);
    &trace[start..start + length]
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
/// it was sent. `attach` starts one, with this name
fn share_input(
    stage: &Stage,
    case: &ShareCase,
    device: &Client,
    attach: &mut dyn FnMut(&str) -> Result<Client, String>,
    outcome: &mut Outcome,
) -> Result<(), String> {
    let mut windows = attach("windows")?;
    let audio = case.audio.is_some();
    let started =
        if audio { windows.run("broker", json!({"count_only": true}))?["last_seq"].clone() } else { Value::Null };
    play(stage, case.scenario, &BTreeMap::from([("device", device), ("windows", &windows)]))?;
    let mut got = reports(&windows, json!({"kind": "input_report"}))?;
    if let Some(scenario) = case.again {
        windows.run("quit", json!({}))?;
        windows = attach("windows-again")?;
        let clients = BTreeMap::from([("device", device), ("windows", &windows)]);
        play_to("scenario-again.log", stage, scenario, &clients)?;
        got.extend(reports(&windows, json!({"kind": "input_report"}))?);
    }
    let count = |filter: Value| windows.run("broker", filter);
    let sent = reports(device, json!({"dir": "sent", "kind": "input_report"}))?;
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
        let mut trace = count(json!({"since": started}))?;
        if case.conflict {
            trace = json!({"entries": between_voice_links(entries(&trace))});
        }
        let own = entries(&trace).iter().filter(|e| e["from"] == "bluecaster").collect::<Vec<_>>();
        let trace = json!({"entries": own});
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
    fn a_refused_microphone_must_not_end_the_stream() {
        let refused = "x voice: the audio connection failed (0x0d), back to A2DP\n";
        let log = |states: &str| format!("[Connecting] a\n[Streaming] b\n{refused}{states}");
        assert_eq!(stream_outlived_a_refusal(&log("[Streaming] c\n")), None);
        for wrong in [log("[Idle]\n"), log(refused), "[Streaming]\n".into(), refused.into()] {
            assert!(stream_outlived_a_refusal(&wrong).is_some(), "{wrong}");
        }
    }

    #[test]
    fn the_music_between_two_voice_links_is_found() {
        let out =
            |from: &str, to: &str, name: &str, value: &str| json!({"from": from, "out": [{"to": to, name: value}]});
        let own = |to: &str| out("bluecaster", to, "opcode", "0x0428");
        let media = json!({"from": "bluecaster", "kind": "acl", "out": []});
        let up = out("controller", "windows", "event", "0x2c");
        // The refused try is in between
        let trace = [own("controller"), up.clone(), own("bluecaster"), media, own("controller")];
        assert_eq!(between_voice_links(&trace), &trace[1..4]);
        assert_eq!(between_voice_links(&trace[..1]), &[] as &[Value]);
        assert_eq!(between_voice_links(&[up]), &[] as &[Value]);
    }

    #[test]
    fn a_headset_must_hear_the_tone() {
        assert_eq!(judge_headset("a", "READY\n"), (String::new(), None));
        assert_eq!(judge_headset("a", "HFP rx: tone FAIL x\nHFP rx: 9 tone ok y\n").1, None);
        assert!(judge_headset("a", "HFP rx: tone ok y\nHFP rx: tone pending x\n").1.is_some());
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
    fn voice_must_go_both_ways_undamaged() {
        let step = |bad: u64, sent: u64| {
            let result = json!({"good_blocks": 149, "blocks": 150, "bad": bad, "sent": sent});
            judge_voice(&format!("step 1 (voice_open): {{}}\nstep 2 (voice_listen): {result}\n"))
        };
        assert_eq!(step(0, 800), ("voice blocks with the tone: 149/150".into(), vec![]));
        assert_eq!(step(2, 800).1, ["2 voice packets came in damaged"]);
        assert_eq!(step(0, 0).1, ["no voice went out meanwhile"]);
    }

    #[test]
    fn the_port_is_read_once_its_line_is_whole() {
        let line = "INFO shared_radio: the stand-in's port: 33045";
        assert_eq!(stand_in_port(&format!("starting\n{line}\nUSB/IP\n")), Some(33045));
        // The rest of the number may still come
        assert_eq!(stand_in_port(line), None);
        assert_eq!(stand_in_port("USB/IP server: Address already in use (os error 98)\n"), None);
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
