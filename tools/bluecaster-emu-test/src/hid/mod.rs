//! BlueCaster's own support for keyboards and mice, classic and LE, against
//! an emulated one (`bluecaster-emu-peer`) that sends a fixed list of
//! reports.
//!
//! - this file: what a case is, and how it runs
//! - `judge.rs`: what must be true afterwards
//! - `captured.rs`: what BlueCaster's HCI capture shows

mod captured;
mod judge;

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::peer::cases::{NO_RECORD, entries, local, release_build, reports, start, write};
use crate::peer::client::Client;
use crate::process::{Exit, Running, wait_for};
use crate::stage::{Outcome, Stage};
use crate::{BLUECASTER_ADDRESS, read_text, regex};

const CLASSIC_ADDRESS: &str = "00:A2:D0:00:00:03";
const LE_ADDRESS: &str = "00:A2:D0:00:00:05";
/// Not the emulated device's
const OTHER_CLASSIC_ADDRESS: &str = "00:A2:D0:00:00:09";
const OTHER_LE_ADDRESS: &str = "00:A2:D0:00:00:0A";
/// Num Lock and Scroll Lock
const LIGHTS: &str = "5";
const LIGHTS_REPORT: &str = "01 05";
/// How long a new device has to send something (`--hid-confirm`)
const CONFIRM_SECONDS: u64 = 4;
const SCAN_SECONDS: u32 = 6;
const GAP_S: f64 = 0.1;

/// What the device sends: a key, Shift with a key, moves, a click, the wheel,
/// a media key, and a key that stays down
const SCRIPT: [&str; 12] = [
    "01 00 00 04 00 00 00 00 00",
    "01 00 00 00 00 00 00 00 00",
    "01 02 00 05 00 00 00 00 00",
    "01 00 00 00 00 00 00 00 00",
    "02 00 0a 00 fb ff 00",
    "02 00 fd ff 07 00 00",
    "02 01 00 00 00 00 00",
    "02 00 00 00 00 00 00",
    "02 00 00 00 00 00 01",
    "03 01",
    "03 00",
    "01 00 00 06 00 00 00 00 00",
];
/// What they are to BlueCaster: one event for each key or button that goes
/// down or up, each move and each turn of the wheel. A lost link lets go of
/// the last key, one more
const SCRIPT_EVENTS: u64 = 14;
/// A move, sent before BlueCaster asked for reports again
const EARLY_REPORT: &str = "02 00 01 00 01 00 00";

/// The settings that turn LE Audio off with keyboards and mice on: sharing an
/// adapter does, and is itself skipped beside them
const NO_LE_AUDIO: &str = r#"{"schema_version": 10, "debug_mode": true, "dev_features": {"peripherals": true},
    "shared_radio_enabled": true, "shared_radio_adapter": "8087:0033",
    "shared_radio_peers": [{"address": "00:A2:D0:00:00:30", "name": ""}]}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Classic,
    Le,
}

/// What a case is about, beyond its input arriving
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    None,
    /// The device is not one BlueCaster knows
    NotListed,
    /// Keyboards and mice are off
    Off,
    /// Two runs: the second knows the report descriptor from the first
    KeptDescriptor,
    /// BlueCaster shows a number, the device types it
    Passkey,
    /// Comes back with another private address
    Privacy,
    /// Sends a report as soon as a later link is encrypted
    EarlyReport,
    /// The device looks at BlueCaster's own GATT services
    NoLeAudio,
    /// Listed by the scan for keyboards, and not by the usual one
    Scan,
    /// A new device that types in time stays
    Confirmed,
    /// One that does not is removed
    Silent,
}

/// When the device ends the link, with its last key down
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drop {
    Never,
    /// Once, and comes back
    AndReturns,
    ForGood,
}

#[derive(Debug, Clone, Copy)]
pub struct HidCase {
    pub kind: Kind,
    /// BlueCaster connects to the device; otherwise a classic device connects
    /// itself, and an LE one is found by BlueCaster in the background
    pub by_bluecaster: bool,
    pub drop: Drop,
    /// A real input helper process, which records its input
    pub helper: bool,
    pub lights: bool,
    /// `--hid-inject`, which must have no effect on an emulated device
    pub inject: bool,
    pub special: Special,
}

impl HidCase {
    pub const CLASSIC: HidCase = HidCase {
        kind: Kind::Classic,
        by_bluecaster: false,
        drop: Drop::Never,
        helper: false,
        lights: false,
        inject: false,
        special: Special::None,
    };
    pub const LE: HidCase = HidCase { kind: Kind::Le, ..HidCase::CLASSIC };

    fn address(&self) -> &'static str {
        if self.kind == Kind::Le { LE_ADDRESS } else { CLASSIC_ADDRESS }
    }

    fn seconds(&self) -> u32 {
        match (self.special, self.kind) {
            (Special::Off, _) => SCAN_SECONDS,
            (_, Kind::Classic) => 14,
            (_, Kind::Le) => 16,
        }
    }

    /// BlueCaster's options. `address`: what the device is listed with
    fn core_args(&self, address: &str) -> Vec<String> {
        let seconds = self.seconds().to_string();
        if self.special == Special::Off {
            return vec!["--scan".into(), seconds];
        }
        let list = if self.kind == Kind::Le { "--hid-le-device" } else { "--hid-device" };
        let mut args = vec!["--hid-test", &seconds, list, address];
        if self.by_bluecaster {
            args.extend(["--hid-connect", address]);
        }
        let confirm = CONFIRM_SECONDS.to_string();
        if matches!(self.special, Special::Confirmed | Special::Silent) {
            args.extend(["--hid-confirm", &confirm]);
        }
        args.extend(self.helper.then_some("--hid-helper-record"));
        args.extend(self.inject.then_some("--hid-inject"));
        if self.lights {
            args.extend(["--hid-leds", LIGHTS]);
        }
        args.into_iter().map(String::from).collect()
    }

    /// How often the device sends its reports: once a link
    fn rounds(&self) -> usize {
        if self.drop == Drop::AndReturns { 2 } else { 1 }
    }
}

/// What the device did and saw
#[derive(Debug, Clone, Default)]
struct Told {
    /// Reports that went out, for each time it sent the list
    sent: Vec<usize>,
    /// Why it could not connect
    refused: Option<String>,
    dropped: usize,
    typed_passkey: bool,
    services: Option<Vec<String>>,
    /// Its log: input reports sent, and every event
    input: Vec<String>,
    events: Vec<Value>,
}

impl Told {
    fn count(&self, kind: &str) -> usize {
        self.events.iter().filter(|e| e["kind"] == kind).count()
    }

    fn texts(&self, kind: &str, field: &str) -> Vec<String> {
        let of_kind = self.events.iter().filter(|e| e["kind"] == kind);
        of_kind.filter_map(|e| Some(e[field].as_str()?.to_string())).collect()
    }
}

/// Everything a run leaves
struct Evidence {
    exit: Exit,
    log: String,
    capture: Vec<u8>,
    told: Told,
}

pub fn run(stage: &Stage, case: &HidCase) -> Result<Outcome, String> {
    match case.special {
        Special::KeptDescriptor => kept_descriptor(stage, case),
        Special::Scan => scan(stage, case),
        _ => {
            let evidence = play(stage, case, "", "config")?;
            if evidence.log.contains(NO_RECORD) {
                return Ok(release_build(stage, "--hid-helper-record"));
            }
            Ok(judge::judge(case, &evidence))
        }
    }
}

/// The device's reports may come before BlueCaster has read what they mean.
/// The first run may lose some; the second must not
fn kept_descriptor(stage: &Stage, case: &HidCase) -> Result<Outcome, String> {
    let first = judge::judge(case, &play(stage, case, "first/", "config")?);
    let lost = |f: &String| f.starts_with("undecoded=") || f.starts_with("events=");
    let mut failures: Vec<_> = first.failures.into_iter().filter(|f| !lost(f)).collect();
    if !has_descriptor(&stage.out.join("config")) {
        failures.push("no report descriptor was kept".into());
    }
    let evidence = play(stage, case, "second/", "config")?;
    let second = judge::judge(case, &evidence);
    let mut again = second.failures;
    if !evidence.log.contains("report descriptor known") {
        again.push("the kept descriptor was not in use when the channels opened".into());
    }
    let mut all: Vec<_> = failures.iter().map(|f| format!("first run: {f}")).collect();
    all.extend(again.iter().map(|f| format!("second run: {f}")));
    let detail = format!("first: {}; second: {}", first.detail, second.detail);
    Ok(Outcome { failures: all, detail, skipped: None })
}

/// Whether a folder has `hid_descriptors/*.bin` somewhere
fn has_descriptor(folder: &std::path::Path) -> bool {
    std::fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        let kept = path.extension().is_some_and(|e| e == "bin")
            && folder.file_name().is_some_and(|name| name == "hid_descriptors");
        kept || path.is_dir() && has_descriptor(&path)
    })
}

/// A device on adapters of its own; the port is that of BlueCaster's
fn device(stage: &Stage, case: &HidCase, run: &str) -> Result<(Vec<Running>, Client, u16), String> {
    let folder = stage.out.join(run);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let adapters = [format!("{BLUECASTER_ADDRESS} --le"), format!("{} --le", case.address())];
    let (controllers, ports) = stage.controllers(&adapters.each_ref().map(String::as_str))?;
    let pairing = match (case.special, case.kind) {
        (Special::Passkey, _) => "passkey",
        (_, Kind::Le) => "keyboard",
        (_, Kind::Classic) => "just-works",
    };
    let more = ["--pc", BLUECASTER_ADDRESS, "--pairing", pairing, "--name", "BlueCaster Test HID"];
    let mut more = [&more[..], &["--le-name", "BC LE Keyboard"]].concat();
    // The same device in both runs: it still knows BlueCaster in the second
    let keys = stage.out.join("hid_keys.json").to_string_lossy().into_owned();
    if case.special == Special::KeptDescriptor {
        more.extend(["--keys", &keys]);
    }
    let (peer, client) = start(stage, &format!("{run}hid"), &local(ports[1]), &more)?;
    Ok((vec![peer, controllers], client, ports[0]))
}

/// The arguments every run of the core has
fn core_args(stage: &Stage, run: &str, port: u16, more: Vec<String>) -> Vec<String> {
    let capture = stage.out.join(format!("{run}bluecaster.pklg")).to_string_lossy().into_owned();
    let mut args = ["--cli", "--hci-tcp", &local(port), "--hci-capture-keep", "audio", "--hci-capture", &capture]
        .map(String::from)
        .to_vec();
    args.extend(more);
    args
}

/// One run of BlueCaster and the device. `run`: a folder for its files, with
/// a / at the end, or nothing
fn play(stage: &Stage, case: &HidCase, run: &str, config: &str) -> Result<Evidence, String> {
    let config = stage.out.join(config);
    if case.special == Special::NoLeAudio {
        write(&config.join("settings.json"), NO_LE_AUDIO)?;
    }
    let (mut programs, client, port) = device(stage, case, run)?;
    // The first one is closed once BlueCaster has ended
    let state = client.run("state", json!({}))?;
    let control = regex(r"control=(\S+)")
        .captures(&read_text(&stage.out.join(format!("{run}hid.log"))))
        .map(|c| c[1].to_string());
    let after = Client::connect(&control.ok_or("no control port in hid.log")?)?;
    let mut listed = match (case.special, case.kind) {
        (Special::NotListed, Kind::Classic) => OTHER_CLASSIC_ADDRESS,
        (Special::NotListed, Kind::Le) => OTHER_LE_ADDRESS,
        _ => case.address(),
    }
    .to_string();
    if state["pc_address"] != BLUECASTER_ADDRESS {
        return Err("the device does not know the PC".into());
    }
    // BlueCaster connects a listed device as soon as it sees one, and shows a
    // number only once it was told to add it. This one is switched on then
    let later = case.special == Special::Passkey && case.kind == Kind::Le;
    if case.kind == Kind::Le && !later {
        let kind = if case.special == Special::Privacy { "private" } else { "public" };
        let address = client.run("start_role", json!({"role": "hogp", "le_address": kind}))?["address"].clone();
        if case.special == Special::Privacy {
            listed = format!("{}/random", address.as_str().unwrap_or_default());
        }
        if case.special == Special::EarlyReport {
            client.run("early_report", json!({"hex": EARLY_REPORT}))?;
        }
    } else if !later {
        client.run("start_role", json!({"role": "hid"}))?;
    }

    let args = core_args(stage, run, port, case.core_args(&listed));
    let mut core = stage.core(&format!("{run}bluecaster"), &config, &args, &[("BLUECASTER_LOG", "debug")])?;
    let log = stage.out.join(format!("{run}bluecaster.log"));
    let (exit, mut told) = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let exit = core.finish(Duration::from_secs(u64::from(case.seconds()) + 60));
            // Nothing more will happen: the device need not wait for it
            client.close();
            exit
        });
        let switched_on = || {
            if later {
                wait_for(PATIENCE, || read_text(&log).contains("hid: connecting").then_some(()))
                    .ok_or("BlueCaster did not try to add the device")?;
                client.run("start_role", json!({"role": "hogp"}))?;
            }
            Ok(())
        };
        let number =
            || wait_for(PATIENCE, || Some(regex(judge::PASSKEY_LINE).captures(&read_text(&log))?[1].to_string()));
        let mut told = Told::default();
        if let Err(end) = switched_on().and_then(|()| act(case, &client, number, &mut told)) {
            // Usually because BlueCaster has ended; what is missing shows
            // below
            let _ = std::fs::write(stage.out.join(format!("{run}device.log")), end);
        }
        (watcher.join(), told)
    });
    told.input = reports(&after, json!({"dir": "sent", "kind": "input_report"}))?;
    told.events = entries(&after.run("log", json!({}))?).to_vec();
    programs.iter_mut().for_each(Running::stop);
    Ok(Evidence {
        exit: exit.map_err(|_| "the wait for BlueCaster failed")?,
        log: read_text(&log),
        capture: std::fs::read(stage.out.join(format!("{run}bluecaster.pklg"))).unwrap_or_default(),
        told,
    })
}

/// Longer than any run: they end with BlueCaster
const PATIENCE: Duration = Duration::from_secs(120);

/// What the device does. An error is the end of the connection to it, or a
/// step that did not work
fn act(case: &HidCase, client: &Client, number: impl Fn() -> Option<String>, told: &mut Told) -> Result<(), String> {
    let pause = |seconds: f64| std::thread::sleep(Duration::from_secs_f64(seconds));
    let classic = case.kind == Kind::Classic;
    if classic && !case.by_bluecaster {
        // Pages until BlueCaster answers
        if let Err(e) = client.run("connect", json!({"connect_timeout": 30})) {
            told.refused = Some(e.clone());
            return Err(e);
        }
    }
    if case.special == Special::Passkey {
        client.wait("passkey_wanted", &json!({}), PATIENCE)?;
        let number = number().ok_or("BlueCaster showed no number")?;
        client.run("enter_passkey", json!({"passkey": number}))?;
        told.typed_passkey = true;
    }
    if case.special == Special::NoLeAudio {
        client.wait("encrypted", &json!({"on": true}), PATIENCE)?;
        let found = client.run("services", json!({"address": BLUECASTER_ADDRESS}))?;
        let uuids = found["services"].as_array().into_iter().flatten().filter_map(Value::as_str);
        told.services = Some(uuids.map(str::to_uppercase).collect());
    }
    for round in 0..case.rounds() {
        client.wait("ready", &json!({}), PATIENCE)?;
        if case.special == Special::Silent {
            return Ok(());
        }
        // BlueCaster reads what the reports of a classic device mean after it
        // connected; LE is ready once it listens
        pause(match (case.special, classic) {
            (Special::KeptDescriptor, _) => 0.0,
            (_, true) => 2.0,
            (_, false) => 1.0,
        });
        let result = client.run("reports", json!({"reports": SCRIPT, "gap": GAP_S}))?;
        told.sent.push(result["sent"].as_u64().unwrap_or_default() as usize);
        if case.drop != Drop::Never && round == 0 {
            pause(1.0);
            // Switched off, or ended by its user
            let reason = if classic { 0x15 } else { 0x13 };
            client.run("drop", json!({"reason": reason, "stay_away": case.drop == Drop::ForGood}))?;
            told.dropped += 1;
        }
    }
    Ok(())
}

/// The device is in the list of keyboards and mice, and not in the other one
fn scan(stage: &Stage, case: &HidCase) -> Result<Outcome, String> {
    let mut outcome = Outcome::default();
    let mut listed = |run: &str, args: &[&str]| -> Result<(Vec<String>, String), String> {
        let (mut programs, client, port) = device(stage, case, run)?;
        client.run("start_role", json!({"role": "hogp"}))?;
        let args = core_args(stage, run, port, args.iter().map(|a| a.to_string()).collect());
        let config = stage.out.join(format!("{run}config"));
        let mut core = stage.core(&format!("{run}bluecaster"), &config, &args, &[("BLUECASTER_LOG", "debug")])?;
        let exit = core.finish(Duration::from_secs(u64::from(SCAN_SECONDS) + 60));
        programs.iter_mut().for_each(Running::stop);
        if !exit.ok() {
            outcome.failures.push(format!("{} exited with {exit} (see {run}bluecaster.log)", args[args.len() - 2]));
        }
        let log = read_text(&stage.out.join(format!("{run}bluecaster.log")));
        Ok((log.lines().filter(|l| l.starts_with(LE_ADDRESS)).map(String::from).collect(), log))
    };
    let seconds = SCAN_SECONDS.to_string();
    let (on, _) = listed("on/", &["--hid-scan", &seconds])?;
    let (off, log) = listed("off/", &["--scan", &seconds, "--le-audio"])?;
    outcome.failures.extend(judge::scans(&on, &off, &log));
    outcome.detail = format!("on: {} entry, off: {} entries", on.len(), off.len());
    Ok(outcome)
}

/// The numbers of a line such as "hid final: reports=12 events=14"
fn counts(line: &str) -> BTreeMap<String, u64> {
    let found = regex(r"(\w+)=(\d+)");
    found.captures_iter(line).filter_map(|c| Some((c[1].to_string(), c[2].parse().ok()?))).collect()
}
