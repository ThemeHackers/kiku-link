//! Runs one case: starts the devices and the cores, waits, stops them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bluecaster_emu_headset::description::Description;

use crate::args::Options;
use crate::case::{After, AgentKill, Case, Core, Counterpart, ExitCheck, Headset, Plan, Steps, Until};
use crate::pipewire::{SPEAKERS, Session};
use crate::process::{Command, Exit, Programs, Running, kill, wait_for};
use crate::{
    BLUECASTER_ADDRESS, auracast, checks, clients, hearing_aid, hid, le_audio, le_pairing, le_probe, multi, os, peer,
    read_text, receiver, regex, sink, suites, system, voice, window,
};

/// How long an emulated device may take to start
pub const DEVICE_START: Duration = Duration::from_secs(30);
/// How long the agent that is to be killed may take to start
pub const AGENT_START: Duration = Duration::from_secs(60);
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
}

impl<'a> Stage<'a> {
    /// With an empty output folder
    pub fn new(options: &'a Options, folder: &str) -> Result<Stage<'a>, String> {
        let out = options.out.join(folder);
        let _ = std::fs::remove_dir_all(&out);
        let failed = |e| format!("{}: {e}", out.display());
        std::fs::create_dir_all(&out).map_err(failed)?;
        // A file another program has open stays: the checks would take it for
        // one of this run
        if std::fs::read_dir(&out).map_err(failed)?.next().is_some() {
            return Err(format!("{}: cannot be emptied, a file in it may be open", out.display()));
        }
        Stage::over(options, out)
    }

    /// Over the output of a case that ran before
    pub fn over(options: &'a Options, out: PathBuf) -> Result<Stage<'a>, String> {
        Ok(Stage { options, out, programs: Programs::new()? })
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
        let each = addresses.iter().flat_map(|a| ["--controller", "0"].into_iter().chain(a.split_whitespace()));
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
        self.headset_with(name, link, control, what, &[])
    }

    fn headset_with(
        &self,
        name: &str,
        link: &str,
        control: &str,
        what: &Description,
        more: &[&Path],
    ) -> Result<Running, String> {
        let file = self.out.join(format!("{name}.json"));
        let text = serde_json::to_string_pretty(what).map_err(|e| e.to_string())?;
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        let command = Command::new(&self.options.headset)
            .args(["--transport", link, "--control", control, "--description"])
            .args([file])
            .args(["--capture"])
            .args([self.out.join(format!("{name}.pklg"))])
            .args(more);
        Ok(self.programs.start_ready(&command, &self.out.join(format!("{name}.log")), DEVICE_START)?.0)
    }

    /// Starts BlueCaster's adapter and headphones on another one, log
    /// `sink.log`. Returns the programs, the one to stop first at the front,
    /// and the adapters' ports
    pub fn headphones(&self, headset: &Headset) -> Result<(Vec<Running>, Vec<u16>), String> {
        self.headphones_with("sink", headset, &[])
    }

    /// The same headphones as before, on new adapters: they still know
    /// BlueCaster. `name` is that of their log and capture this time
    pub fn headphones_again(&self, name: &str, headset: &Headset) -> Result<(Vec<Running>, Vec<u16>), String> {
        self.headphones_with(name, headset, &[Path::new("--keys"), &self.out.join("headphones_keys.json")])
    }

    fn headphones_with(
        &self,
        name: &str,
        headset: &Headset,
        more: &[&Path],
    ) -> Result<(Vec<Running>, Vec<u16>), String> {
        // Bluetooth LE as in any adapter of today. LE keys and link keys are
        // made from each other with Secure Connections only, and BlueCaster
        // looks at an LE side only with an adapter for LE Audio
        let what = &headset.what;
        let secure = if what.le_keys.is_some() || what.le_pairing.is_some() { "--secure-connections" } else { "" };
        let adapters = [(BLUECASTER_ADDRESS, headset.adapter), (headset.address, headset.own_adapter)];
        let adapters = adapters.map(|(address, own)| format!("{address} {LE_AUDIO_ADAPTER} {secure} {own}"));
        let (controllers, ports, control) = self.controlled(&adapters.each_ref().map(String::as_str))?;
        let headset = self.headset_with(name, &format!("tcp:127.0.0.1:{}", ports[1]), &control, what, more)?;
        Ok((vec![headset, controllers], ports))
    }

    /// Starts a core. Its log is `<name>.log`
    pub fn core(&self, name: &str, config: &Path, args: &[String], env: &[(&str, &str)]) -> Result<Running, String> {
        self.programs.start(&self.core_command(config, args, env), &self.out.join(format!("{name}.log")))
    }

    pub(crate) fn core_command(&self, config: &Path, args: &[String], env: &[(&str, &str)]) -> Command {
        let command =
            Command::new(&self.options.bluecaster).args(args).env("BLUECASTER_CONFIG_DIR", config.as_os_str());
        env.iter().fold(command, |command, (name, value)| command.env(name, *value))
    }
}

/// Runs a case. An error is a failure of the test itself: a program that did
/// not start, for example
pub fn run(options: &Options, case: &Case) -> Outcome {
    let run = || -> Result<Outcome, String> {
        let stage = Stage::new(options, &case.folder)?;
        let result = match &case.steps {
            Steps::Plan(plan) => run_plan(&stage, plan),
            Steps::Peer(case) => peer::cases::run(&stage, *case),
            Steps::Hid(case) => hid::run(&stage, case),
            Steps::Multi(row) => multi::run(&stage, row),
            Steps::Sink(case) => sink::run(&stage, *case),
            Steps::Receiver(case) => receiver::run(&stage, *case),
            Steps::LeProbe(case) => le_probe::run(&stage, case),
            Steps::Voice(case) => voice::run(&stage, case),
            Steps::LePairing(case) => le_pairing::run(&stage, case),
            Steps::LeAudio(case) => le_audio::run(&stage, case),
            Steps::Auracast(case) => auracast::run(&stage, case),
            Steps::HearingAid(case) => hearing_aid::run(&stage, case),
            Steps::Window(case) => window::run(&stage, *case),
            Steps::System(case) => system::run(&stage, *case),
            Steps::Stack(row) => suites::stack::run(&stage, row),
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

/// Where the core has its socket, on systems without named pipes: a short
/// path, as the system needs
pub struct SocketFolder {
    folder: PathBuf,
    settings: PathBuf,
    /// The socket itself
    pub socket: PathBuf,
}

impl SocketFolder {
    /// For the core with this instance and settings folder
    pub fn new(instance: &str, settings: &Path) -> Result<SocketFolder, String> {
        // The temporary folder of macOS has a long path
        let base = if cfg!(target_os = "macos") { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let folder = base.join(format!("bc-{instance}"));
        let failed = |e| format!("{}: {e}", folder.display());
        if cfg!(unix) {
            std::fs::create_dir_all(&folder).map_err(failed)?;
        }
        // There the socket is in the settings folder, whose path may be long, too
        #[cfg(unix)]
        let settings =
            if cfg!(target_os = "macos") { &short_way(&folder, settings).map_err(failed)? } else { settings };
        let socket = os::socket(instance, &folder, settings);
        Ok(SocketFolder { settings: settings.to_owned(), socket, folder })
    }

    /// The core's XDG_RUNTIME_DIR
    pub fn runtime(&self) -> String {
        self.folder.to_string_lossy().into_owned()
    }

    /// The settings folder, by the path to start the core with
    pub fn settings(&self) -> &Path {
        &self.settings
    }
}

/// A link in `folder` to the settings folder, which is made when it is missing
#[cfg(unix)]
fn short_way(folder: &Path, settings: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(settings)?;
    let link = folder.join("config");
    // Of a run that was killed
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(std::path::absolute(settings)?, &link)?;
    Ok(link)
}

impl Drop for SocketFolder {
    fn drop(&mut self) {
        if cfg!(unix) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

struct Started<'p> {
    core: &'p Core,
    running: Running,
    exit: Option<Exit>,
}

fn run_plan(stage: &Stage, plan: &Plan) -> Result<Outcome, String> {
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
        Counterpart::Headset(headset) => stage.headphones(headset)?,
    };
    let session = plan.system_sound.then(|| Session::start(&stage.out)).transpose()?;
    // Plays for longer than any case takes
    let play = |s: &Session| s.play_test_tone(&stage.out, stage.options.duration + 60);
    let mut player = session.as_ref().map(play).transpose()?;
    let mut cores = Vec::new();
    for core in &plan.cores {
        let started = start(stage, plan, session.as_ref(), core, &ports, &mut cores, &mut outcome)?;
        cores.push(started);
    }
    let last = cores.last().and_then(|c| c.exit).ok_or("a case needs a core that ends")?;
    for started in &mut cores {
        settle(stage, started, &mut outcome);
    }
    devices.iter_mut().for_each(Running::stop);
    checks::run(stage, &plan.checks, last, &mut outcome);
    if let Some((session, player)) = session.as_ref().zip(player.as_mut()) {
        if let Some(exit) = player.ended() {
            outcome.failures.push(format!("the player ended early ({exit})"));
        }
        let default = session.default_device();
        if default.as_deref() != Some(SPEAKERS) {
            let name = default.unwrap_or("none".to_string());
            outcome.failures.push(format!("the default output device is {name} afterwards"));
        }
    }
    Ok(outcome)
}

/// Starts a core and waits for what it has to reach
fn start<'p>(
    stage: &Stage,
    plan: &Plan,
    session: Option<&Session>,
    core: &'p Core,
    ports: &[u16],
    before: &mut [Started],
    outcome: &mut Outcome,
) -> Result<Started<'p>, String> {
    let args = fill(&core.args, &stage.out, stage.options.duration, ports);
    // The same for cores with the same settings folder: an agent finds its core
    let instance =
        format!("emu-{}{}", ports.first().copied().unwrap_or_default(), core.config.trim_start_matches("config"));
    let mut env = Vec::new();
    if core.own_instance {
        env.push(("BLUECASTER_INSTANCE", instance.as_str()));
    }
    if core.debug_log {
        env.push(("BLUECASTER_LOG", "debug"));
    }
    let config = stage.out.join(core.config);
    let sockets = core.client.map(|_| SocketFolder::new(&instance, &config)).transpose()?;
    let runtime = sockets.as_ref().map(SocketFolder::runtime);
    env.extend(runtime.as_deref().map(|folder| ("XDG_RUNTIME_DIR", folder)));
    let config = sockets.as_ref().map_or(config.as_path(), SocketFolder::settings);
    let command = stage.core_command(config, &args, &env);
    let command = session.map_or(command.clone(), |s| s.command(command));
    let log = stage.out.join(format!("{}.log", core.name));
    let mut running = stage.programs.start(&command, &log)?;
    let over = AtomicBool::new(false);
    let exit = match core.until {
        Until::Says(text, limit) => {
            wait_for(limit, || (read_text(&log).contains(text) || running.ended().is_some()).then_some(()));
            None
        }
        Until::Ends(limit) => match plan.agent_kill {
            None => Some(std::thread::scope(|scope| {
                let client = core.client.zip(sockets.as_ref()).map(|(kind, sockets)| {
                    let core =
                        clients::Core { instance: &instance, socket: &sockets.socket, out: &stage.out, over: &over };
                    scope.spawn(move || clients::run(kind, &core))
                });
                let exit = running.finish(limit);
                over.store(true, Ordering::Relaxed);
                if let Some(client) = client {
                    let failures = client.join().unwrap_or_else(|_| vec!["the IPC client panicked".to_string()]);
                    outcome.failures.extend(failures);
                }
                exit
            })),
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

/// The process of the session agent that a core started, by its log
pub fn started_agent(log: &str) -> Option<u32> {
    let started = regex(r"session agent: started \(process (\d+)\)");
    started.captures_iter(log).last()?[1].parse().ok()
}

/// Kills the session agent some time after it started to capture; whether it
/// did
fn kill_agent(log: &Path, plan: AgentKill, by_hand: Option<u32>) -> bool {
    let agent = wait_for(AGENT_START, || {
        let text = read_text(log);
        match by_hand {
            Some(id) => text.contains("capture agent: capturing").then_some(id),
            None => started_agent(&text),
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
        let new = || Stage::new(&options, "case").map(|_| ());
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

    /// Removing the short way leaves the settings
    #[cfg(unix)]
    #[test]
    fn long_settings_folders_have_a_short_way() {
        let base = std::env::temp_dir().join(format!("bc-emu-test-short-{}", std::process::id()));
        let (folder, settings) = (base.join("s"), base.join("x".repeat(120)).join("config"));
        std::fs::create_dir_all(&folder).expect("made");
        for _ in 0..2 {
            let link = short_way(&folder, &settings).expect("linked");
            assert_eq!(link, folder.join("config"));
            std::fs::write(link.join("settings.json"), "{}").expect("written");
            assert!(settings.join("settings.json").exists());
        }
        std::fs::remove_dir_all(&folder).expect("removed");
        assert!(settings.join("settings.json").exists());
        std::fs::remove_dir_all(&base).expect("removed");
    }

    #[test]
    fn placeholders_are_filled_in() {
        let args = ["tcp:{port}", "{port2}", "{out}/x", "{duration}", "{other}"].map(String::from);
        assert_eq!(fill(&args, Path::new("o"), 5, &[1, 2]), ["tcp:1", "2", "o/x", "5", "{other}"]);
    }
}
