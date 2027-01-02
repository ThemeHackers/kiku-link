//! An adapter used through the system's driver: by `--cli --hci-socket`, and
//! by the core that keeps running, which finds the adapter and the way to it
//! by itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bluecaster_emu_headset::description::Description;
use serde_json::{Value, json};

use super::ground::{Ground, NOBODY};
use super::usb::{Kind, UsbAdapter};
use super::{CONTROLLERS, HciCase, Helper, give_access};
use crate::case::{Headset, StreamCheck};
use crate::ipc::Client;
use crate::os::{ActingAs, TURN_OFF, TURN_ON, switch, take_channel};
use crate::process::{Exit, Running, kill, wait_for};
use crate::sink::words;
use crate::stage::{Outcome, Stage};
use crate::suites::codecs::config;
use crate::{SINK_ADDRESS, checks, read_text};

const HELPER: &str = "bluecaster-hci-open";
const INSTALLED_IN: [&str; 2] = ["/usr/libexec/bluecaster", "/usr/local/libexec/bluecaster"];
const INSTANCE: &str = "hci-test";
const THROUGH_DRIVER: &str = "through the system's driver";
/// The driver sets a new controller up
const SET_UP: Duration = Duration::from_secs(3);

// What the user is told
const PERMISSION: &str = "BlueCaster needs permission to use the Bluetooth adapter.";
const BUSY: &str = "The Bluetooth adapter is in use. Turn off Bluetooth in your system settings";
const BLOCKED: &str = "Bluetooth is turned off. Turn off airplane mode or turn on Bluetooth";
const NO_HELPER: &str = "BlueCaster's helper program is missing or out of date.";
const NO_ADAPTER: &str = "No Bluetooth adapter found.";

const EALREADY: i32 = 114;

fn number(controller: &str) -> u16 {
    controller.trim_start_matches("hci").parse().unwrap_or(u16::MAX)
}

/// An adapter with headphones of its own in reach
struct Place {
    adapter: UsbAdapter,
    devices: Vec<Running>,
}

impl Place {
    /// The headphones' files are `<files>.log` and `<files>.pklg`
    fn new(stage: &Stage, files: &str, port: u8) -> Result<Place, String> {
        let (devices, ports) = stage.headphones_again(files, &Headset::new(Description::default()))?;
        let adapter = UsbAdapter::plug_in(ports[0], Kind { port, ..Kind::default() })?;
        std::thread::sleep(SET_UP);
        Ok(Place { adapter, devices })
    }

    fn close(&mut self) {
        self.adapter.unplug();
        self.devices.iter_mut().for_each(Running::stop);
    }
}

struct Bench<'a> {
    ground: Ground<'a>,
    place: Place,
    duration: Duration,
}

pub fn run(stage: &Stage, case: HciCase, helper: Helper) -> Result<Outcome, String> {
    let installed = INSTALLED_IN.iter().any(|folder| Path::new(folder).join(HELPER).exists());
    let skipped = match (helper, installed) {
        (Helper::With(_), _) => None,
        _ if case == HciCase::Installed => (!installed).then_some("no helper is installed"),
        _ => installed.then_some("a helper is installed"),
    };
    if skipped.is_some() {
        return Ok(Outcome { skipped, ..Outcome::default() });
    }
    let duration = Duration::from_secs(stage.options.duration.into());
    let mut bench = Bench { ground: Ground::new(stage, helper)?, place: Place::new(stage, "sink", 0)?, duration };
    let done = bench.run(case);
    bench.place.close();
    // The virtual port is free again
    std::thread::sleep(Duration::from_secs(1));
    done?;
    Ok(std::mem::take(&mut bench.ground.outcome))
}

impl Bench<'_> {
    fn run(&mut self, case: HciCase) -> Result<(), String> {
        match case {
            HciCase::Stream | HciCase::Installed => {
                self.streams("bluecaster")?;
                self.comes_back();
                self.compare()
            }
            HciCase::PoweredOn => self.powered_on(),
            HciCase::Busy => {
                let _ = switch(number(self.name()), TURN_OFF); // has to be off to be taken
                let _taken = take_channel(number(self.name())).map_err(|e| format!("the user channel: {e}"))?;
                self.refused(BUSY, None)
            }
            HciCase::Blocked => self.blocked(),
            HciCase::Missing => self.refused(NO_ADAPTER, Some("hci99")),
            HciCase::Unplug => self.unplug(),
            HciCase::Replug => self.replug(),
            HciCase::Killed => self.killed(),
            HciCase::Resident => self.resident_replug(),
            HciCase::ResidentLate => self.late(),
            HciCase::ResidentTaken => self.taken(),
            HciCase::ResidentRenumbered => self.renumbered(),
            HciCase::ResidentDirect => self.direct(),
            HciCase::ResidentChosenWay => self.chosen_way(),
            HciCase::NoCapability => self.refused(PERMISSION, None),
            HciCase::NoHelper => self.refused(NO_HELPER, None),
            HciCase::ResidentNoCapability => self.no_way("error.adapter_permission"),
            HciCase::ResidentNoHelper => self.no_way("error.adapter_no_access"),
        }
    }

    fn name(&self) -> &str {
        &self.place.adapter.name
    }

    fn plug_in(&mut self, files: &str) -> Result<(), String> {
        self.place.close();
        self.place = Place::new(self.ground.stage, files, 0)?;
        Ok(())
    }

    // --- The core that streams and ends

    fn start(&mut self, files: &str, controller: Option<&str>, seconds: u64) -> Result<Running, String> {
        let controller = controller.unwrap_or(self.name()).to_string();
        let capture = self.ground.user.join(format!("{files}.pklg")).to_string_lossy().into_owned();
        let mut args = words(&["--cli", "--hci-socket", &controller, "-d", SINK_ADDRESS, "-c", "sbc", "--test-tone"]);
        args.extend(words(&["--duration", &seconds.to_string(), "--hci-capture-keep", "audio"]));
        args.extend(words(&["--hci-capture", &capture]));
        let command = self.ground.command(&args);
        self.ground.start(files, &command)
    }

    /// Waits until the core streams, and two seconds more
    fn streaming(&mut self, core: &mut Running) -> bool {
        let streams = self.ground.until(core, 40, "the stream", |g| g.log().contains("[Streaming]"));
        if streams {
            std::thread::sleep(Duration::from_secs(2));
        }
        streams
    }

    /// A core that must stream to its end
    fn streams(&mut self, files: &str) -> Result<(), String> {
        let mut core = self.start(files, None, self.duration.as_secs())?;
        let exit = core.finish(self.duration + Duration::from_secs(60));
        let log = self.ground.log();
        self.ground.check(exit.ok(), || format!("BlueCaster exited with {exit} (see {files}.log)"));
        self.ground.check(log.contains(THROUGH_DRIVER), || "not opened through the driver".into());
        Ok(())
    }

    /// A core that must end by itself with this message
    fn refused(&mut self, text: &str, controller: Option<&str>) -> Result<(), String> {
        let began = Instant::now();
        let exit = self.start("bluecaster", controller, self.duration.as_secs())?.finish(Duration::from_secs(60));
        self.ground.check(!exit.ok() && exit != Exit::Timeout, || format!("exit {exit}, expected an error"));
        let log = self.ground.log();
        self.ground.check(log.contains(text), || format!("the message \"{text}\" is missing"));
        self.ground.check(!log.contains("[Streaming]"), || "streamed".into());
        let shown = log.lines().find(|line| line.contains(text)).unwrap_or("nothing").trim();
        self.ground.note(&format!("exit {exit} after {:.1} s: {shown}", began.elapsed().as_secs_f32()));
        Ok(())
    }

    /// The system has the controller again: listed, and it can be turned on
    fn comes_back(&mut self) {
        let name = self.name().to_string();
        self.ground.check(Path::new(CONTROLLERS).join(&name).exists(), || format!("{name} is gone"));
        // Off and on: "on already" would be no proof
        let mut last = None;
        wait_for(Duration::from_secs(5), || {
            last = switch(number(&name), TURN_OFF).and_then(|()| switch(number(&name), TURN_ON)).err();
            last.is_none().then_some(())
        });
        let said = last.map_or("yes".to_string(), |e| e.to_string());
        self.ground.check(said == "yes", || format!("the system cannot turn the controller on: {said}"));
        self.ground.note(&format!("afterwards the system turns {name} on: {said}"));
    }

    /// Both captures, as in the case "sbc"
    fn compare(&mut self) -> Result<(), String> {
        self.place.close();
        self.ground.keep_files();
        self.judge(checks::stream);
        Ok(())
    }

    /// What the headphones got is the test tone
    fn heard(&mut self, files: &str) {
        self.place.close();
        let capture = format!("{files}.pklg");
        self.judge(|stage, check, outcome| {
            let _ = checks::received(stage, check, files, &capture, outcome);
        });
    }

    fn judge(&mut self, judge: impl FnOnce(&Stage, &StreamCheck, &mut Outcome)) {
        let mut outcome = Outcome::default();
        judge(self.ground.stage, &StreamCheck::of(config("sbc")), &mut outcome);
        self.ground.outcome.failures.extend(outcome.failures);
        self.ground.note(&outcome.detail);
    }

    // --- Its cases

    fn powered_on(&mut self) -> Result<(), String> {
        let controller = number(self.name());
        let first = switch(controller, TURN_ON).err();
        let on = first.as_ref().is_none_or(|e| e.raw_os_error() == Some(EALREADY));
        self.ground.check(on, || format!("the controller does not turn on: {first:?}"));
        let over = AtomicBool::new(false);
        let results = std::thread::scope(|scope| {
            let again = scope.spawn(|| {
                let mut results = BTreeMap::<String, u32>::new();
                while !over.load(Ordering::Relaxed) {
                    let said = switch(controller, TURN_ON).map_or_else(|e| e.to_string(), |()| "turned on".into());
                    *results.entry(said).or_default() += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                results
            });
            let done = self.streams("bluecaster");
            over.store(true, Ordering::Relaxed);
            done.map(|()| again.join().unwrap_or_default())
        })?;
        self.ground.note(&format!("turned on meanwhile: {results:?}"));
        self.ground.check(results.keys().any(|r| r != "turned on"), || "nothing was refused".into());
        self.compare()
    }

    fn blocked(&mut self) -> Result<(), String> {
        let switches = std::fs::read_dir("/sys/class/rfkill").into_iter().flatten().flatten().map(|e| e.path());
        let own = switches.into_iter().find(|s| read_text(&s.join("name")).trim() == self.name());
        let Some(own) = own else {
            self.ground.outcome.skipped = Some("the kernel has no wireless switch for the controller");
            return Ok(());
        };
        std::fs::write(own.join("soft"), "1").map_err(|e| format!("the wireless switch: {e}"))?;
        self.refused(BLOCKED, None)
    }

    fn unplug(&mut self) -> Result<(), String> {
        let mut core = self.start("bluecaster", None, 300)?;
        if self.streaming(&mut core) {
            self.place.adapter.unplug();
            let began = Instant::now();
            let exit = core.finish(Duration::from_secs(120));
            let seconds = began.elapsed().as_secs_f32();
            self.ground.note(&format!("exit {exit}, {seconds:.1} s after the unplug"));
            let log = self.ground.log();
            let shown: Vec<&str> = log.lines().filter(|l| l.starts_with('[')).collect();
            for line in &shown[shown.len().saturating_sub(3)..] {
                self.ground.note(&format!("shown: {line}"));
            }
            self.ground.check(exit != Exit::Timeout, || "did not give up".into());
            let noticed = log.contains("the Bluetooth adapter stopped working");
            self.ground.check(noticed, || "the unplug was not noticed".into());
            self.ground.check(!log.contains("panicked"), || "a panic".into());
        }
        core.kill();
        Ok(())
    }

    fn replug(&mut self) -> Result<(), String> {
        const BACK: &str = "reconnected on attempt";
        let mut core = self.start("bluecaster", None, 60)?;
        if self.streaming(&mut core) {
            self.place.adapter.unplug();
            std::thread::sleep(Duration::from_secs(6));
            self.plug_in("sink-again")?;
            let name = self.name().to_string();
            self.ground.until(&mut core, 40, &format!("back as {name}"), |g| g.log().contains(BACK));
            let log = self.ground.log();
            let line = log.lines().find(|l| l.contains(BACK)).unwrap_or("nothing");
            self.ground
                .note(&format!("plugged in again as {name}: {}", line.rsplit("INFO").next().unwrap_or(line).trim()));
        }
        core.kill();
        Ok(())
    }

    fn killed(&mut self) -> Result<(), String> {
        let mut core = self.start("killed", None, 60)?;
        if self.streaming(&mut core) {
            core.kill();
            std::thread::sleep(Duration::from_secs(3));
            let down = read_text(&self.ground.stage.out.join("sink.log")).contains("link down");
            let down = if down { "yes" } else { "no" };
            self.ground.note(&format!("3 s after the kill the headphones have lost the link: {down}"));
            self.comes_back();
            self.streams("bluecaster")?;
        }
        core.kill();
        Ok(())
    }

    // --- The core that keeps running

    fn resident(&mut self, options: &[&str]) -> Result<Resident, String> {
        self.ground.no_update_check()?;
        let args = [&["--background"], options].concat();
        let command = self.ground.command(&words(&args)).env("BLUECASTER_INSTANCE", INSTANCE);
        let mut core = self.ground.start("background", &command)?;
        // The core lets only its own user's programs in
        let client = {
            let _user = ActingAs::user(NOBODY).map_err(|e| format!("as another user: {e}"))?;
            Client::connect(INSTANCE, &self.ground.socket(INSTANCE), "emu-resident/1", || false)
        };
        match client {
            Ok(client) => Ok(Resident { core, client: Some(client) }),
            Err(e) => {
                core.kill();
                Err(e)
            }
        }
    }

    /// The adapter list has the adapter once, with this way
    fn listed(&mut self, core: &mut Resident, way: Option<&str>, problem: Option<&str>) -> Result<(), String> {
        let answer = core.client().request("adapter.list", Value::Null)?.map_err(|e| format!("adapter.list: {e}"))?;
        let adapters = answer.as_array().cloned().unwrap_or_default();
        let got = json!(adapters.iter().map(|a| json!([a["way"], a["health"]["message"]["key"]])).collect::<Vec<_>>());
        self.ground.note(&format!("adapters (way, problem): {got}"));
        let wanted = json!([[way, problem]]);
        self.ground.check(got == wanted, || format!("adapters {got}, expected {wanted}"));
        Ok(())
    }

    fn plays(&mut self, core: &mut Resident, what: &str) -> Result<bool, String> {
        let began = Instant::now();
        let streaming = |s: &Value| s["state"] == "streaming";
        let ok = core.client().event("stream", Duration::from_secs(60), streaming)?.is_some();
        self.ground.check(ok, || format!("{what}: no stream"));
        let said = if ok { "streams" } else { "no stream" };
        self.ground.note(&format!("{what}: {said} after {:.1} s", began.elapsed().as_secs_f32()));
        Ok(ok)
    }

    /// Starts the tone; whether it plays
    fn play(&mut self, core: &mut Resident) -> Result<bool, String> {
        let refusal = core.start_tone()?;
        self.ground.check(refusal.is_none(), || format!("stream.start_custom: {}", refusal.unwrap_or_default()));
        self.plays(core, "start")
    }

    /// The adapter is gone: the stream has ended, and stays so. Leaves no
    /// older event behind
    fn stopped(&mut self, core: &mut Resident) -> Result<(), String> {
        std::thread::sleep(Duration::from_secs(6));
        let events = core.client().take_events(Duration::from_millis(500))?;
        let last = events.iter().rfind(|e| e["kind"] == "stream").map(|e| &e["value"]);
        let state = last.map(|s| format!("{}, {}", s["state"], s["message"]["key"]));
        let state = state.unwrap_or("nothing told".into());
        let ended = last.is_some_and(|s| s["state"] != "streaming");
        self.ground.check(ended, || format!("without the adapter: {state}"));
        self.ground.note(&format!("without the adapter: {state}"));
        Ok(())
    }

    /// Ends the core that keeps running, which gives the adapter back
    fn quit(&mut self, mut resident: Resident, by_signal: bool) -> Result<(), String> {
        resident.client = None;
        let began = Instant::now();
        if by_signal {
            kill(resident.core.id()).map_err(|e| format!("SIGTERM: {e}"))?;
        } else {
            let command = self.ground.command(&words(&["--quit"])).env("BLUECASTER_INSTANCE", INSTANCE);
            let exit = self.ground.start("quit", &command)?.finish(Duration::from_secs(60));
            self.ground.check(exit.ok(), || format!("--quit: exit {exit}"));
        }
        let exit = resident.core.finish(Duration::from_secs(30));
        self.ground.check(exit.ok(), || format!("the core exited with {exit}"));
        let how = if by_signal { "SIGTERM" } else { "--quit" };
        self.ground.note(&format!("{how}: exit {exit} after {:.1} s", began.elapsed().as_secs_f32()));
        // Its log files as one
        let mut files = files_below(&self.ground.user.join("config").join("logs"));
        files.sort();
        let log: String = files.iter().map(|f| read_text(f)).collect();
        self.ground.check(!log.contains("panicked"), || "a panic".into());
        self.ground.set_log("resident", &log)
    }

    /// The core opened the adapter through the driver, under this name
    fn went_through_driver(&mut self, name: &str) {
        let text = format!("{THROUGH_DRIVER}, as {name}");
        let found = self.ground.log().contains(&text);
        self.ground.check(found, || format!("not opened {text}"));
    }

    fn resident_replug(&mut self) -> Result<(), String> {
        let mut core = self.resident(&[])?;
        self.listed(&mut core, Some("system"), None)?;
        if self.play(&mut core)? {
            std::thread::sleep(Duration::from_secs(2));
            self.place.adapter.unplug();
            self.stopped(&mut core)?;
            self.plug_in("sink-again")?;
            let what = format!("plugged in again as {}", self.name());
            self.plays(&mut core, &what)?;
            std::thread::sleep(self.duration);
        }
        self.quit(core, false)?;
        self.went_through_driver("hci");
        self.comes_back();
        self.heard("sink-again");
        Ok(())
    }

    fn late(&mut self) -> Result<(), String> {
        self.place.adapter.unplug();
        std::thread::sleep(Duration::from_secs(1));
        let mut core = self.resident(&[])?;
        let found = core.client().request("adapter.list", Value::Null)?;
        self.ground.check(found == Ok(json!([])), || format!("adapters {found:?}"));
        self.plug_in("sink-again")?;
        self.listed(&mut core, Some("system"), None)?;
        if self.play(&mut core)? {
            std::thread::sleep(self.duration);
        }
        self.quit(core, false)?;
        self.comes_back();
        self.heard("sink-again");
        Ok(())
    }

    fn taken(&mut self) -> Result<(), String> {
        const IN_USE: &str = "error.adapter_system_busy";
        let _ = switch(number(self.name()), TURN_OFF);
        let taken = take_channel(number(self.name())).map_err(|e| format!("the user channel: {e}"))?;
        let mut core = self.resident(&[])?;
        core.start_tone()?;
        let in_use = |s: &Value| s["message"]["key"] == IN_USE;
        let state = core.client().event("stream", Duration::from_secs(60), in_use)?;
        drop(taken);
        let told = state.map(|s| s["state"].to_string());
        self.ground.check(told.is_some(), || "the stream did not say that the adapter is in use".into());
        self.ground.note(&format!("while taken: {}", told.clone().unwrap_or("nothing told".into())));
        let _ = core.client().request("stream.stop", Value::Null)?;
        std::thread::sleep(Duration::from_secs(1));
        core.client().take_events(Duration::from_millis(500))?;
        if self.play(&mut core)? {
            std::thread::sleep(self.duration);
        }
        self.quit(core, false)?;
        self.comes_back();
        self.heard("sink");
        Ok(())
    }

    fn renumbered(&mut self) -> Result<(), String> {
        let before = self.name().to_string();
        let mut core = self.resident(&["-u", &before])?;
        let mut other = None;
        if self.play(&mut core)? {
            std::thread::sleep(Duration::from_secs(2));
            self.place.adapter.unplug();
            let place = Place::new(self.ground.stage, "other", 1)?;
            let name = place.adapter.name.clone();
            other = Some(place);
            self.ground.check(name == before, || format!("the other adapter is {name}, not {before}"));
            self.stopped(&mut core)?;
            self.plug_in("sink-again")?;
            let now = self.name().to_string();
            self.ground.check(now != before, || format!("still {before}"));
            self.plays(&mut core, &format!("{before} plugged in again as {now}"))?;
            std::thread::sleep(self.duration);
        }
        self.quit(core, false)?;
        let now = self.name().to_string();
        self.went_through_driver(&now);
        self.comes_back();
        self.heard("sink-again");
        if let Some(other) = &mut other {
            other.close();
        }
        Ok(())
    }

    fn direct(&mut self) -> Result<(), String> {
        let folder = PathBuf::from(CONTROLLERS).join(self.name());
        give_access(self.name())?;
        let mut core = self.resident(&[])?;
        self.listed(&mut core, Some("direct"), None)?;
        if self.play(&mut core)? {
            let name = self.name().to_string();
            self.ground.check(!folder.exists(), || format!("the system's driver still has {name}"));
            std::thread::sleep(self.duration);
        }
        self.quit(core, true)?;
        let through = self.ground.log().contains(THROUGH_DRIVER);
        self.ground.check(!through, || "opened through the driver".into());
        wait_for(Duration::from_secs(10), || folder.exists().then_some(()));
        self.comes_back();
        self.heard("sink");
        Ok(())
    }

    fn chosen_way(&mut self) -> Result<(), String> {
        give_access(self.name())?;
        let core = self.resident(&["--adapter-way", "direct"])?;
        self.quit(core, false)?;
        let mut core = self.resident(&[])?;
        self.listed(&mut core, Some("direct"), None)?;
        let mut settings = core.client().snapshot["state"]["settings"].clone();
        settings["adapter_way"] = "system".into();
        let answer = core.client().request("settings.set", json!({"settings": settings}))?;
        self.ground.check(answer.is_ok(), || format!("settings.set: {answer:?}"));
        self.listed(&mut core, Some("system"), None)?;
        if self.play(&mut core)? {
            std::thread::sleep(self.duration);
        }
        self.quit(core, false)?;
        self.went_through_driver("hci");
        self.comes_back();
        self.heard("sink");
        Ok(())
    }

    /// The adapter is listed with the reason, and a stream ends with it
    fn no_way(&mut self, reason: &str) -> Result<(), String> {
        let mut core = self.resident(&[])?;
        self.listed(&mut core, None, Some(reason))?;
        core.start_tone()?;
        let ended = |s: &Value| s["state"] == "error" && s["message"]["key"] == reason;
        let ended = core.client().event("stream", Duration::from_secs(60), ended)?.is_some();
        self.ground.check(ended, || format!("the stream did not end with {reason}"));
        self.quit(core, false)
    }
}

/// The core that keeps running, and a client of it. It is killed if a case
/// ends early
struct Resident {
    core: Running,
    client: Option<Client>,
}

impl Resident {
    fn client(&mut self) -> &mut Client {
        self.client.as_mut().expect("the client stays until the core quits")
    }

    /// Why the core refused, or None
    fn start_tone(&mut self) -> Result<Option<String>, String> {
        let tone = json!({"device": SINK_ADDRESS, "codec": "sbc", "quality": "hq", "source": "tone"});
        Ok(self.client().request("stream.start_custom", tone)?.err().map(|e| e.to_string()))
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        if self.core.ended().is_none() {
            self.core.kill();
        }
    }
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    entries.flat_map(|path| if path.is_dir() { files_below(&path) } else { vec![path] }).collect()
}
