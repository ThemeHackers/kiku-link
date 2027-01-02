//! An adapter shared with the system (docs/shared-radio-dev.md): the system's
//! own Bluetooth stack gets a virtual controller and uses it, while BlueCaster
//! streams through the same adapter.
//!
//! The Bluetooth service finds the debug peer's keyboard and mouse, and
//! `bluetoothctl` pairs and connects them. What the kernel's input devices
//! report then has to be what the peer sent.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::ground::{Ground, NOBODY};
use super::usb::{ID, Kind, UsbAdapter};
use super::{CONTROLLERS, Helper, ShareCase, controllers, give_access, input};
use crate::case::StreamCheck;
use crate::os::{interrupt, terminal};
use crate::peer::cases::{Device, device_and_headset, entries, reports};
use crate::process::{Command, Running, wait_for};
use crate::sink::words;
use crate::stage::{Outcome, Stage};
use crate::suites::codecs::config;
use crate::{SINK_ADDRESS, checks, read_text, regex};

const NODE: &str = "/dev/vhci";
/// At most: a case stops the core when it is done
const SECONDS: &str = "150";
const SERVICES: [&str; 2] = ["/usr/libexec/bluetooth/bluetoothd", "/usr/lib/bluetooth/bluetoothd"];
const VIRTUAL: &str = "/sys/devices/virtual/bluetooth/";
const BUS: &str = "/run/dbus";

// What the user is told
const NO_NODE: &str = "Virtual Bluetooth controllers are not available";
const NO_PERMISSION: &str = "BlueCaster is not allowed to share the adapter yet";
const NO_HELPER: &str = "Sharing needs BlueCaster's helper program";
const NO_SERVICE: &str = "Linux is not using the shared adapter";

/// The controllers in the system that no hardware has
fn virtual_controllers() -> BTreeSet<String> {
    let is_virtual =
        |name: &String| Path::new(CONTROLLERS).join(name).canonicalize().is_ok_and(|path| path.starts_with(VIRTUAL));
    controllers().into_iter().filter(is_virtual).collect()
}

/// `bluetoothctl`, as a user would type into it
struct Tool {
    running: Running,
    typing: File,
    text: Arc<Mutex<String>>,
}

impl Tool {
    fn start(stage: &Stage) -> Result<Tool, String> {
        let failed = |e: std::io::Error| format!("a terminal: {e}");
        let (user, program) = terminal().map_err(failed)?;
        let command = Command::new("bluetoothctl").args(["--agent", "NoInputNoOutput"]).env("TERM", "dumb");
        let running = stage.programs.start_on(&command, program)?;
        let mut screen = user.try_clone().map_err(failed)?;
        let path = stage.out.join("bluetoothctl.log");
        let mut log = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = Arc::new(Mutex::new(String::new()));
        let copy = text.clone();
        std::thread::spawn(move || {
            let colors = regex(r"\x1b\[[0-9;?]*[A-Za-z]|[\r\x01\x02]");
            let mut bytes = [0; 4096];
            // Fails once the program ended
            while let Ok(count @ 1..) = screen.read(&mut bytes) {
                let _ = log.write_all(&bytes[..count]);
                let said = String::from_utf8_lossy(&bytes[..count]);
                copy.lock().unwrap_or_else(|e| e.into_inner()).push_str(&colors.replace_all(&said, ""));
            }
        });
        Ok(Tool { running, typing: user, text })
    }

    /// Types a command; whether the answer (a pattern) comes, and not the
    /// failure
    fn ask(&mut self, command: &str, answer: &str, limit: u64, failure: Option<&str>) -> bool {
        let screen = || self.text.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let start = screen().len();
        if writeln!(self.typing, "{command}").is_err() {
            return false;
        }
        let (answer, failure) = (regex(answer), failure.map(regex));
        let came = wait_for(Duration::from_secs(limit), || {
            let new = screen().split_off(start);
            let failed = || failure.as_ref().is_some_and(|f| f.is_match(&new)).then_some(false);
            answer.is_match(&new).then_some(true).or_else(failed)
        });
        came == Some(true)
    }
}

/// The system's Bluetooth service
fn start_service(stage: &Stage) -> Result<Running, String> {
    let program = SERVICES.iter().find(|p| Path::new(p).exists()).ok_or("there is no bluetoothd (package bluez)")?;
    stage.programs.start(&Command::new(*program).args(["-n", "-d"]), &stage.out.join("bluetoothd.log"))
}

struct Bench<'a> {
    ground: Ground<'a>,
    device: Device,
    /// The address of the keyboard
    address: String,
    core: Option<Running>,
    adapter: Option<UsbAdapter>,
}

pub fn run(stage: &Stage, case: ShareCase, helper: Helper) -> Result<Outcome, String> {
    std::fs::create_dir_all(BUS).map_err(|e| format!("{BUS}: {e}"))?;
    let bus = Command::new("dbus-daemon").args(["--system", "--nofork", "--nopidfile"]);
    let mut bus = stage.programs.start(&bus, &stage.out.join("dbus.log"))?;
    let device = device_and_headset(stage, "device", &[])?;
    let address = device.client.run("state", json!({}))?["address"].as_str().unwrap_or_default().to_string();
    let mut bench = Bench { ground: Ground::new(stage, helper)?, device, address, core: None, adapter: None };
    let alone =
        matches!(case, ShareCase::NoService | ShareCase::NoNode | ShareCase::NoPermission | ShareCase::NoHelper);
    let mut service = if alone { None } else { Some(start_service(stage)?) };
    let done = bench.run(case);
    if let Some(core) = &mut bench.core
        && core.ended().is_none()
    {
        core.kill();
    }
    if let Some(service) = &mut service {
        service.stop();
    }
    bench.device.client.close();
    drop(bench.adapter.take());
    bench.device.programs.iter_mut().for_each(Running::stop);
    bus.stop();
    done?;
    if bench.ground.log().contains("panicked at") {
        bench.ground.outcome.failures.push("BlueCaster panicked".into());
    }
    if !matches!(case, ShareCase::Killed) && !alone {
        bench.commands();
        bench.audio();
    }
    Ok(std::mem::take(&mut bench.ground.outcome))
}

impl Bench<'_> {
    fn run(&mut self, case: ShareCase) -> Result<(), String> {
        match case {
            ShareCase::Typing => {
                self.start(None)?;
                self.pairs_and_types("hogp", false)?;
                self.stop()
            }
            ShareCase::Classic => {
                self.start(None)?;
                self.pairs_and_types("hid", false)?;
                self.stop()
            }
            ShareCase::Reconnect => {
                self.start(None)?;
                self.pairs_and_types("hogp", true)?;
                self.stop()
            }
            ShareCase::System => self.plugged_in("system"),
            ShareCase::Direct => self.plugged_in("direct"),
            ShareCase::Killed => {
                self.start(None)?;
                if self.controller().is_some() && self.streaming() {
                    self.core().kill();
                    self.gone("killed");
                }
                Ok(())
            }
            ShareCase::NoService => self.no_service(),
            ShareCase::NoNode => {
                let away = format!("{NODE}.away");
                let moved = |from: &str, to: &str| std::fs::rename(from, to).map_err(|e| format!("{from}: {e}"));
                moved(NODE, &away)?;
                let started = self.start(None).map(|()| self.says(NO_NODE));
                moved(&away, NODE)?;
                started.map(drop)
            }
            ShareCase::NoPermission => self.refused(NO_PERMISSION),
            ShareCase::NoHelper => self.refused(NO_HELPER),
        }
    }

    fn core(&mut self) -> &mut Running {
        self.core.as_mut().expect("every case starts the core first")
    }

    /// The core, streaming and sharing. `way`: how to reach the system's
    /// adapter; None: it has the virtual one
    fn start(&mut self, way: Option<&str>) -> Result<(), String> {
        let settings = json!({
            "debug_mode": true,
            "dev_features": {"peripherals": true},
            "shared_radio_enabled": true,
            "shared_radio_adapter": ID,
            "shared_radio_peers": [{"address": self.address, "name": ""}],
        });
        let folder = self.ground.user.join("config");
        let failed = |e: std::io::Error| format!("{}: {e}", folder.display());
        let file = folder.join("settings.json");
        std::fs::create_dir_all(&folder).map_err(failed)?;
        std::fs::write(&file, settings.to_string()).map_err(failed)?;
        for path in [&folder, &file] {
            std::os::unix::fs::chown(path, Some(NOBODY), Some(NOBODY)).map_err(failed)?;
        }
        let mut args = words(&["--cli", "-d", SINK_ADDRESS, "-c", "sbc", "--test-tone", "--duration", SECONDS]);
        if let Some(way) = way {
            args.extend(words(&["--adapter-way", way]));
        } else {
            let trace = self.ground.user.join("broker.jsonl").to_string_lossy().into_owned();
            let hci = format!("127.0.0.1:{}", self.device.port);
            args.extend(words(&["--hci-tcp", &hci, "--shared-radio-emu", "system", "--shared-radio-trace", &trace]));
        }
        let command = self.ground.command(&args).env("BLUECASTER_LOG", "debug");
        self.core = Some(self.ground.start("bluecaster", &command)?);
        Ok(())
    }

    fn until(&mut self, limit: u64, what: &str, true_now: impl FnMut(&Ground) -> bool) -> bool {
        let core = self.core.as_mut().expect("every case starts the core first");
        self.ground.until(core, limit, what, true_now)
    }

    fn says(&mut self, text: &str) -> bool {
        self.until(60, &format!("the message \"{text}\""), |g| g.log().contains(text))
    }

    fn streaming(&mut self) -> bool {
        self.until(60, "the stream", |g| g.log().contains("[Streaming]"))
    }

    /// The virtual controller's name, once the system has it. With a USB
    /// adapter that was opened directly, that is the name the adapter had
    fn controller(&mut self) -> Option<String> {
        self.until(60, "the virtual controller", |_| !virtual_controllers().is_empty());
        virtual_controllers().pop_first()
    }

    fn gone(&mut self, how: &str) {
        let began = Instant::now();
        let gone = wait_for(Duration::from_secs(10), || virtual_controllers().is_empty().then_some(())).is_some();
        self.ground.check(gone, || format!("{how}: the virtual controller is still there"));
        self.ground.note(&format!("{how}: the controller is gone after {:.1} s", began.elapsed().as_secs_f32()));
    }

    /// Ctrl+C; the controller goes with the core
    fn stop(&mut self) -> Result<(), String> {
        let core = self.core();
        if core.ended().is_none() {
            interrupt(core.id()).map_err(|e| format!("Ctrl+C: {e}"))?;
        }
        let exit = core.finish(Duration::from_secs(30));
        self.ground.check(exit != crate::process::Exit::Timeout, || "the core did not stop".into());
        self.ground.note(&format!("the core stopped with {exit}"));
        self.gone("stopped");
        Ok(())
    }

    /// The system finds, pairs and connects the keyboard, which then types.
    /// `off_and_on`: after it was switched off and on again
    fn pairs_and_types(&mut self, role: &str, off_and_on: bool) -> Result<(), String> {
        if self.controller().is_none() || !self.streaming() {
            return Ok(());
        }
        let mut tool = Tool::start(self.ground.stage)?;
        if let Some(devices) = self.pair(&mut tool, role)? {
            if !off_and_on || self.comes_back()? {
                self.types(&devices)?;
            }
            let running = self.core().ended().is_none();
            self.ground.check(running, || "the stream ended".into());
        }
        tool.running.kill();
        Ok(())
    }

    /// The input devices there were before
    fn pair(&mut self, tool: &mut Tool, role: &str) -> Result<Option<BTreeSet<String>>, String> {
        let (before, address) = (input::devices(), self.address.clone());
        self.device.client.run("start_role", json!({"role": role}))?;
        // The service has taken the controller, and turned it on
        if !self.until(30, "a powered controller in bluetoothctl", |_| tool.ask("show", "Powered: yes", 2, None)) {
            return Ok(None);
        }
        // An earlier case's pairing, which this peer knows nothing of
        tool.ask(&format!("remove {address}"), "has been removed|not available", 10, None);
        let steps = [
            ("scan on".to_string(), format!("Device {address}"), 40, None),
            (format!("pair {address}"), "Pairing successful".into(), 40, Some("Failed to pair")),
            (format!("trust {address}"), "trust succeeded".into(), 10, None),
            (format!("connect {address}"), "Connection successful".into(), 40, Some("Failed to connect")),
            ("scan off".into(), "Discovery stopped".into(), 10, Some("Failed to stop")),
        ];
        for (command, answer, limit, failure) in steps {
            let ok = tool.ask(&command, &answer, limit, failure);
            if !self.ground.check(ok, || format!("bluetoothctl: {command} failed")) {
                return Ok(None);
            }
        }
        self.device.client.wait("ready", &json!({}), Duration::from_secs(30))?;
        // Keyboard with the volume keys, and mouse
        let new = || input::devices().difference(&before).filter(|n| n.contains("event")).count();
        let there = self.until(20, "the input devices", |_| new() >= 2);
        std::thread::sleep(Duration::from_secs(1));
        Ok(there.then_some(before))
    }

    /// The LE keyboard is switched off and on again: BlueZ connects to it by
    /// itself
    fn comes_back(&mut self) -> Result<bool, String> {
        let ready = |client: &crate::peer::client::Client| {
            client.run("log", json!({"kind": "ready"})).map_or(0, |log| entries(&log).len())
        };
        let seen = ready(&self.device.client);
        self.device.client.run("drop", json!({}))?;
        let came = wait_for(Duration::from_secs(40), || (ready(&self.device.client) > seen).then_some(())).is_some();
        self.ground.check(came, || "the keyboard did not come back within 40 s".into());
        std::thread::sleep(Duration::from_secs(3));
        Ok(came)
    }

    /// What the peer sends is what the kernel's input devices report
    fn types(&mut self, before: &BTreeSet<String>) -> Result<(), String> {
        let reader = input::Reader::new(input::devices().difference(before).cloned())?;
        let client = &self.device.client;
        let sent = || reports(client, json!({"dir": "sent", "kind": "input_report"}));
        // Only the reports of this
        let done = sent()?.len();
        for (command, arguments) in [
            ("type", json!({"text": "Hello, shared radio! 123\n"})),
            ("type", json!({"keys": ["ctrl+shift+a", "f5", "left"]})),
            ("mouse_move", json!({"dx": 120, "dy": -45, "steps": 10})),
            ("mouse_button", json!({"button": "left"})),
            ("mouse_button", json!({"button": "right"})),
            ("mouse_wheel", json!({"delta": -2})),
            ("consumer", json!({"key": "volume_up"})),
        ] {
            client.run(command, arguments)?;
        }
        std::thread::sleep(Duration::from_secs(2));
        let names = reader.names.join(", ");
        let heard = reader.finish();
        let sent: Vec<String> = sent()?.split_off(done);
        let sent: Vec<String> = sent.iter().map(|hex| hex.replace(' ', "").to_lowercase()).collect();
        let ground = &mut self.ground;
        let (raw, count) = (heard.raw.len(), sent.len());
        ground.check(count > 60, || format!("the peer sent only {count} reports"));
        ground.check(heard.raw == sent, || format!("raw reports differ: {raw} arrived, {count} sent"));
        for (id, wanted) in input::expected(&sent)? {
            let got = heard.groups.get(&id).cloned().unwrap_or_default();
            let at = got.iter().zip(&wanted).position(|(g, w)| g != w).unwrap_or(got.len().min(wanted.len()));
            ground.check(got == wanted, || {
                let numbers = format!("{} groups of events, expected {}", got.len(), wanted.len());
                format!("report {id}: {numbers}; from {at} on {:?}, expected {:?}", got.get(at), wanted.get(at))
            });
        }
        let groups: usize = heard.groups.values().map(Vec::len).sum();
        ground.note(&format!("{count} reports sent, {raw} raw reports and {groups} groups of events arrived"));
        ground.note(&format!("input devices: {names}"));
        Ok(())
    }

    /// The headset got the test tone, all the time
    fn audio(&mut self) {
        let mut outcome = Outcome::default();
        let check = StreamCheck::of(config("sbc"));
        let _ = checks::received(self.ground.stage, &check, "heard", "headset.pklg", &mut outcome);
        self.ground.outcome.failures.extend(outcome.failures.iter().map(|f| format!("headset: {f}")));
        self.ground.note(&format!("headset: {}", outcome.detail));
    }

    /// What the system asked of the virtual controller, and what that does not
    /// know. Only the virtual adapter leaves a trace
    fn commands(&mut self) {
        let trace = read_text(&self.ground.user.join("broker.jsonl"));
        let (mut open, mut asked, mut unknown) = (BTreeMap::<String, i64>::new(), BTreeSet::new(), BTreeSet::new());
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        for entry in trace.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
            if entry["from"] == "windows" && entry["kind"] == "command" {
                *open.entry(text(&entry["opcode"])).or_default() += 1;
                asked.insert(text(&entry["opcode"]));
            }
            for out in entry["out"].as_array().into_iter().flatten().filter(|o| o["to"] == "windows") {
                if out["event"] == "0x0e" || out["event"] == "0x0f" {
                    *open.entry(text(&out["opcode"])).or_default() -= 1;
                    if out["status"] == "0x01" {
                        unknown.insert(text(&out["opcode"]));
                    }
                }
            }
        }
        if asked.is_empty() {
            return;
        }
        let unanswered: Vec<_> = open.into_iter().filter(|(_, count)| *count > 0).collect();
        self.ground.check(unanswered.is_empty(), || format!("commands without an answer: {unanswered:?}"));
        let count = asked.len();
        self.ground.note(&format!("{count} different commands, unknown to the virtual controller: {unknown:?}"));
    }

    fn no_service(&mut self) -> Result<(), String> {
        self.start(None)?;
        if self.controller().is_some() && self.streaming() && self.says(NO_SERVICE) {
            self.commands();
            let mut service = start_service(self.ground.stage)?;
            let taken = |g: &Ground| g.log().contains("Linux uses the virtual controller now");
            self.until(20, "the service took it", taken);
            service.stop();
            let running = self.core().ended().is_none();
            self.ground.check(running, || "the stream ended".into());
        }
        Ok(())
    }

    /// Without the right to share, the audio goes on
    fn refused(&mut self, text: &str) -> Result<(), String> {
        self.start(None)?;
        if self.says(text) && self.streaming() {
            self.ground.check(virtual_controllers().is_empty(), || "a controller came".into());
        }
        Ok(())
    }

    /// The adapter is one the system runs: it goes to BlueCaster, and the
    /// virtual one comes
    fn plugged_in(&mut self, way: &str) -> Result<(), String> {
        let adapter = UsbAdapter::plug_in(self.device.port, Kind::default())?;
        std::thread::sleep(Duration::from_secs(3));
        let name = adapter.name.clone();
        self.adapter = Some(adapter);
        self.ground.note(&format!("the adapter is {name}"));
        if way == "direct" {
            give_access(&name)?;
        }
        self.start(Some(way))?;
        self.pairs_and_types("hogp", false)?;
        let through = self.ground.log().contains(&format!("through the system's driver, as {name}"));
        self.ground.check(through == (way == "system"), || format!("through the driver: {through}"));
        self.stop()
    }
}
