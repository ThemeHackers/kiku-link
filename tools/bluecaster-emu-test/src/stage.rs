//! Runs one case: starts the devices and the cores, waits, stops them.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bluecaster_emu_headset::description::Description;

use crate::args::Options;
use crate::case::{After, AgentKill, Case, Core, Counterpart, ExitCheck, Plan, Steps, Until};
use crate::process::{Command, Exit, Programs, Running, kill, wait_for};
use crate::runner::Console;
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, checks, hearing_aid, hid, le_audio, le_pairing, peer, read_text, regex};

/// How long an emulated device may take to start. A cold start of the Python
/// ones takes seconds
pub const DEVICE_START: Duration = Duration::from_secs(30);
/// How long the agent that is to be killed may take to start
const AGENT_START: Duration = Duration::from_secs(60);
/// How long an agent that stays may take to go back to waiting
const AGENT_WAITS: Duration = Duration::from_secs(5);

/// The options of an adapter that BlueCaster takes for one with LE Audio
pub const LE_AUDIO_ADAPTER: &str = "--le --le-iso-buffers 960 24";

/// The result of a case: it passed if nothing failed
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub failures: Vec<String>,
    /// The key numbers, for the result line
    pub detail: String,
    /// Why it turned out that it cannot run with these programs
    pub skipped: Option<&'static str>,
}

/// A case while it runs
pub struct Stage<'a> {
    pub options: &'a Options,
    pub out: PathBuf,
    pub programs: Programs,
    ports: RefCell<Vec<u16>>,
    console: &'a Console,
}

impl<'a> Stage<'a> {
    /// With an empty output folder
    pub fn new(options: &'a Options, folder: &str, console: &'a Console) -> Result<Stage<'a>, String> {
        let out = options.out.join(folder);
        let _ = std::fs::remove_dir_all(&out);
        let failed = |e| format!("{}: {e}", out.display());
        std::fs::create_dir_all(&out).map_err(failed)?;
        // A file another program has open stays: the checks would take it for
        // one of this run
        if std::fs::read_dir(&out).map_err(failed)?.next().is_some() {
            return Err(format!("{}: cannot be emptied, a file in it may be open", out.display()));
        }
        Stage::over(options, out, console)
    }

    /// Over the output of a case that ran before
    pub fn over(options: &'a Options, out: PathBuf, console: &'a Console) -> Result<Stage<'a>, String> {
        Ok(Stage { options, out, programs: Programs::new()?, ports: RefCell::default(), console })
    }

    /// `port`, or the next free one: another program may have it
    pub fn free_port(&self, port: u16) -> Result<u16, String> {
        let free = crate::runner::take_port(port)
            .ok_or_else(|| format!("no free TCP port from {port} to {}", port + crate::runner::PORTS_TRIED - 1))?;
        self.ports.borrow_mut().push(free);
        if free != port {
            self.console.say(&format!("    port {port} is in use, the sink takes {free}"));
        }
        Ok(free)
    }

    /// Starts an emulated device in Python. It serves BlueCaster's adapter on
    /// `port`
    pub fn python(&self, script: &str, name: &str, port: u16, args: &[String]) -> Result<(Running, String), String> {
        let command = Command::new(&self.options.python)
            .args(["-u".into(), self.options.python_folder.join(script)])
            .args(["--port".to_string(), port.to_string(), "--capture".to_string()])
            .args([self.out.join(format!("{name}.pklg"))])
            .args(args)
            // UTF-8 whatever the system's own encoding is
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1");
        self.programs.start_ready(&command, &self.out.join(format!("{name}.log")), DEVICE_START)
    }

    /// Starts the debug peer on one of the virtual adapters
    pub fn peer(&self, name: &str, link: &str, args: &[String]) -> Result<(Running, String), String> {
        let command = Command::new(&self.options.peer)
            .args(["--transport", link, "--capture"])
            .args([self.out.join(format!("{name}.pklg"))])
            .args(args);
        self.programs.start_ready(&command, &self.out.join(format!("{name}.log")), DEVICE_START)
    }

    /// Starts virtual adapters, each an address and its options; returns their
    /// ports
    pub fn controllers(&self, addresses: &[&str]) -> Result<(Running, Vec<u16>), String> {
        self.start_controllers(addresses, &[]).map(|(running, ports, _)| (running, ports))
    }

    /// The same with a control channel; returns its address, too
    pub fn controlled(&self, addresses: &[&str]) -> Result<(Running, Vec<u16>, String), String> {
        self.start_controllers(addresses, &["--control", "0"])
    }

    fn start_controllers(&self, addresses: &[&str], more: &[&str]) -> Result<(Running, Vec<u16>, String), String> {
        let each = addresses.iter().flat_map(|a| ["--controller", "0"].into_iter().chain(a.split(' ')));
        let command = Command::new(&self.options.controllers).args(each).args(more);
        let (running, ready) = self.programs.start_ready(&command, &self.out.join("controllers.log"), DEVICE_START)?;
        let (controls, ports): (Vec<&str>, Vec<&str>) =
            ready.split(' ').skip(1).partition(|word| word.starts_with("control="));
        let control = controls.first().and_then(|c| c.strip_prefix("control=")).unwrap_or_default().to_string();
        let ports: Vec<u16> = ports.iter().filter_map(|a| a.rsplit(':').next()?.parse().ok()).collect();
        if ports.len() != addresses.len() {
            return Err(format!("the virtual adapters said \"{ready}\", expected {} ports", addresses.len()));
        }
        Ok((running, ports, control))
    }

    /// Starts emulated headphones on one of the virtual adapters
    pub fn headset(&self, name: &str, link: &str, control: &str, what: &Description) -> Result<Running, String> {
        let file = self.out.join(format!("{name}.json"));
        let text = serde_json::to_string_pretty(what).map_err(|e| e.to_string())?;
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        let command = Command::new(&self.options.headset)
            .args(["--transport", link, "--control", control, "--description"])
            .args([file])
            .args(["--capture"])
            .args([self.out.join(format!("{name}.pklg"))]);
        Ok(self.programs.start_ready(&command, &self.out.join(format!("{name}.log")), DEVICE_START)?.0)
    }

    /// Starts BlueCaster's adapter and headphones on another one, log
    /// `sink.log`. Returns the programs, the one to stop first at the front,
    /// and the adapters' ports
    pub fn headphones(&self, what: &Description) -> Result<(Vec<Running>, Vec<u16>), String> {
        // Bluetooth LE as in any adapter of today. LE keys and link keys are
        // made from each other with Secure Connections only, and BlueCaster
        // looks at an LE side only with an adapter for LE Audio
        let secure = what.le_keys.is_some() || what.le_pairing.is_some();
        let options = if secure { format!("{LE_AUDIO_ADAPTER} --secure-connections") } else { LE_AUDIO_ADAPTER.into() };
        let adapters = [BLUECASTER_ADDRESS, SINK_ADDRESS].map(|address| format!("{address} {options}"));
        let (controllers, ports, control) = self.controlled(&adapters.each_ref().map(String::as_str))?;
        let headset = self.headset("sink", &format!("tcp:127.0.0.1:{}", ports[1]), &control, what)?;
        Ok((vec![headset, controllers], ports))
    }

    /// Starts a core. Its log is `<name>.log`
    pub fn core(&self, name: &str, config: &Path, args: &[String], env: &[(&str, &str)]) -> Result<Running, String> {
        let mut command =
            Command::new(&self.options.bluecaster).args(args).env("BLUECASTER_CONFIG_DIR", config.as_os_str());
        for (name, value) in env {
            command = command.env(name, value);
        }
        self.programs.start(&command, &self.out.join(format!("{name}.log")))
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        crate::runner::give_back_ports(&self.ports.borrow());
    }
}

/// Runs a case. An error is a failure of the test itself: a program that did
/// not start, for example
pub fn run(options: &Options, case: &Case, console: &Console) -> Outcome {
    let run = || -> Result<Outcome, String> {
        let stage = Stage::new(options, &case.folder, console)?;
        let port = options.base_port.saturating_add(case.port);
        let result = match &case.steps {
            Steps::Plan(plan) => run_plan(&stage, port, plan),
            Steps::Peer(case) => peer::cases::run(&stage, *case, port),
            Steps::Hid(case) => hid::run(&stage, case),
            Steps::LePairing(case) => le_pairing::run(&stage, case),
            Steps::LeAudio(case) => le_audio::run(&stage, case),
            Steps::HearingAid(case) => hearing_aid::run(&stage, case),
        };
        // Also after an error: nothing of the case may go on
        let left = stage.programs.end();
        let mut outcome = result?;
        outcome.failures.extend(left.iter().map(|l| format!("still running after the case: {l}")));
        Ok(outcome)
    };
    run().unwrap_or_else(|e| Outcome { failures: vec![e], ..Outcome::default() })
}

/// The arguments with what the placeholders stand for
fn fill(args: &[String], out: &Path, duration: u32, ports: &[u16]) -> Vec<String> {
    let port = |i: usize| ports.get(i).map_or_else(String::new, u16::to_string);
    args.iter()
        .map(|a| {
            a.replace("{out}", &out.to_string_lossy())
                .replace("{duration}", &duration.to_string())
                .replace("{port}", &port(0))
                .replace("{port2}", &port(1))
        })
        .collect()
}

struct Started<'p> {
    core: &'p Core,
    running: Running,
    exit: Option<Exit>,
}

fn run_plan(stage: &Stage, port: u16, plan: &Plan) -> Result<Outcome, String> {
    let mut outcome = Outcome::default();
    for (path, content) in &plan.files {
        let path = stage.out.join(path);
        let folder = path.parent().unwrap_or(&stage.out);
        std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&path, content))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let (mut devices, ports) = match &plan.counterpart {
        Counterpart::Controllers(addresses) => {
            let (controllers, ports) = stage.controllers(addresses)?;
            (vec![controllers], ports)
        }
        Counterpart::Headset(what) => stage.headphones(what)?,
        Counterpart::PythonSink(args) => {
            let port = stage.free_port(port)?;
            (vec![stage.python("emu_sink.py", "sink", port, args)?.0], vec![port])
        }
    };
    let mut cores = Vec::new();
    for core in &plan.cores {
        let started = start(stage, plan, core, &ports, &mut cores, &mut outcome)?;
        cores.push(started);
    }
    let last = cores.last().and_then(|c| c.exit).ok_or("a case needs a core that ends")?;
    for started in &mut cores {
        settle(stage, started, &mut outcome);
    }
    devices.iter_mut().for_each(Running::stop);
    checks::run(stage, &plan.checks, last, &mut outcome);
    Ok(outcome)
}

/// Starts a core and waits for what it has to reach
fn start<'p>(
    stage: &Stage,
    plan: &Plan,
    core: &'p Core,
    ports: &[u16],
    before: &mut [Started],
    outcome: &mut Outcome,
) -> Result<Started<'p>, String> {
    let args = fill(&core.args, &stage.out, stage.options.duration, ports);
    // The same for cores with the same settings folder: an agent finds its core
    let instance =
        format!("emu-{}{}", ports.first().copied().unwrap_or_default(), core.config.trim_start_matches("config"));
    let env: &[(&str, &str)] = if core.own_instance { &[("BLUECASTER_INSTANCE", &instance)] } else { &[] };
    let mut running = stage.core(core.name, &stage.out.join(core.config), &args, env)?;
    let log = stage.out.join(format!("{}.log", core.name));
    let exit = match core.until {
        Until::Says(text, limit) => {
            wait_for(limit, || (read_text(&log).contains(text) || running.ended().is_some()).then_some(()));
            None
        }
        Until::Ends(limit) => match plan.agent_kill {
            None => Some(running.finish(limit)),
            Some(kill) => Some(std::thread::scope(|scope| {
                let by_hand = kill.core.and_then(|name| before.iter().find(|s| s.core.name == name));
                let by_hand = by_hand.map(|s| s.running.id());
                let log = &log;
                let killer = scope.spawn(move || kill_agent(log, kill, by_hand));
                let exit = running.finish(limit);
                if !killer.join().unwrap_or(false) {
                    outcome.failures.push(format!("the capture agent was not killed (not found in {}.log)", core.name));
                }
                exit
            })),
        },
    };
    if let Some(exit) = exit {
        match core.exit {
            ExitCheck::Success if !exit.ok() => {
                outcome.failures.insert(0, format!("{} exited with {exit} (see {}.log)", core.title, core.name));
            }
            ExitCheck::Failure if exit.ok() || exit == Exit::Timeout => {
                outcome.failures.push(format!("{} exited with {exit}, expected an error exit", core.title));
            }
            _ => {}
        }
    }
    Ok(Started { core, running, exit })
}

/// Kills the session agent some time after it started to capture; whether it
/// did
fn kill_agent(log: &Path, plan: AgentKill, by_hand: Option<u32>) -> bool {
    let started = regex(r"session agent: started \(process (\d+)\)");
    let agent = wait_for(AGENT_START, || {
        let text = read_text(log);
        match by_hand {
            Some(id) => text.contains("capture agent: capturing").then_some(id),
            None => started.captures(&text)?[1].parse().ok(),
        }
    });
    let Some(agent) = agent else { return false };
    std::thread::sleep(plan.after);
    kill(agent).is_ok()
}

/// Ends a core that ran beside the last one
fn settle(stage: &Stage, started: &mut Started, outcome: &mut Outcome) {
    let Started { core, running, exit } = started;
    if exit.is_some() {
        return;
    }
    match core.after {
        After::Stopped => running.stop(),
        After::Ends(limit) => {
            running.finish(limit);
        }
        After::Stays => {
            // It says that it waits, a second time
            let log = stage.out.join(format!("{}.log", core.name));
            let back = || {
                let waits = read_text(&log).matches("session agent: waiting for a core").count();
                (waits > 1 || running.ended().is_some()).then_some(())
            };
            wait_for(AGENT_WAITS, back);
            if let Some(exit) = running.ended() {
                outcome.failures.push(format!("{} exited with the core ({exit})", core.title));
            }
            running.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows does not remove a file that is open without shared deletion
    #[cfg(windows)]
    #[test]
    fn files_of_an_earlier_run_are_not_judged() {
        use std::os::windows::fs::OpenOptionsExt;

        let out = std::env::temp_dir().join(format!("bc-emu-test-stale-{}", std::process::id()));
        let options = Options { out: out.clone(), ..Options::default() };
        let new = || Stage::new(&options, "case", &Console::buffered()).map(|_| ());
        assert_eq!(new(), Ok(()));
        let file = out.join("case").join("sink-out.wav");
        std::fs::write(&file, "old").expect("written");
        let open = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).expect("open");
        assert!(new().is_err_and(|e| e.contains("cannot be emptied")));
        drop(open);
        assert_eq!(new(), Ok(()));
        assert!(!file.exists());
        std::fs::remove_dir_all(&out).expect("removed");
    }

    #[test]
    fn placeholders_are_filled_in() {
        let args = ["tcp:{port}", "{port2}", "{out}/x", "{duration}", "{other}"].map(String::from);
        assert_eq!(fill(&args, Path::new("o"), 5, &[1, 2]), ["tcp:1", "2", "o/x", "5", "{other}"]);
    }
}
