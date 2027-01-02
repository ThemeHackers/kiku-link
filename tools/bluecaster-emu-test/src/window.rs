//! BlueCaster's window as a program, on a system with a screen: beside a core
//! that streams to the emulated headphones, without a core, and as a picture.
//! On macOS also its menus, its Dock icon and its item in the menu bar.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bluecaster_emu_headset::description::Description;
use serde_json::json;

use crate::case::Headset;
use crate::process::{Command, Exit, Running, wait_for};
use crate::sink::words;
use crate::stage::{Outcome, Stage};
use crate::{SINK_ADDRESS, exe, read_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCase {
    /// `bluecaster-core --cli --ipc` streams, and the window connects to it
    BesideCore,
    /// The window starts the core beside it, which goes on without it, and
    /// `--quit` ends both
    StartsCore,
    /// The Home screen with a made-up state
    Picture,
}

/// How long the window may take to connect
const CONNECTS: Duration = Duration::from_secs(40);
/// How long the core streams, in seconds
const STREAMS: &str = "60";
const ENDS: Duration = Duration::from_secs(20);
/// The window's name on Windows. The same in every run, because Windows may
/// remember it
const WINDOW_NAME: &str = "io.github.seiyafunaokajp.bluecaster.test";
/// Exit codes of `--quit`
const CORE_ENDED: Exit = Exit::Code(Some(0));
const NO_CORE: Exit = Exit::Code(Some(2));

/// What the window writes to its log
const SHOWN: &str = "[main] shown";
const CLOSED: &str = "[main] closed";
const CONNECTED: &str = "core connected (";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MENU_BAR_ITEM: &str = "menu bar item shown";

pub fn run(stage: &Stage, case: WindowCase) -> Result<Outcome, String> {
    let Some(window) = &stage.options.window else { return Err("no --window given".into()) };
    let desktop = Desktop::new(stage, window)?;
    match case {
        WindowCase::BesideCore => desktop.beside_core(),
        WindowCase::StartsCore => desktop.starts_core(),
        WindowCase::Picture => desktop.picture(),
    }
}

struct Desktop<'a> {
    stage: &'a Stage<'a>,
    window: &'a Path,
    folder: PathBuf,
    config: PathBuf,
    /// The programs' BLUECASTER_INSTANCE: not the user's own BlueCaster
    instance: String,
}

fn failed(what: &str) -> Outcome {
    Outcome { failures: vec![what.to_string()], ..Outcome::default() }
}

impl<'a> Desktop<'a> {
    fn new(stage: &'a Stage<'a>, window: &'a Path) -> Result<Desktop<'a>, String> {
        let name = format!("bc-ui-{}", std::process::id());
        // The core's socket is in this folder, and its path must be short.
        // Windows has named pipes instead
        let folder = if cfg!(windows) { std::env::temp_dir() } else { PathBuf::from("/tmp") }.join(&name);
        let config = folder.join("config");
        std::fs::create_dir_all(config.join("logs")).map_err(|e| format!("{}: {e}", folder.display()))?;
        Ok(Desktop { stage, window, folder, config, instance: name })
    }

    fn command(&self, program: impl Into<PathBuf>, args: &[&str]) -> Command {
        let command = Command::new(program)
            .args(words(args))
            .env("BLUECASTER_CONFIG_DIR", &self.config)
            .env("BLUECASTER_INSTANCE", &self.instance);
        // On Windows, the user's own window would answer to its usual name
        if cfg!(windows) { command.env("BLUECASTER_UI_IDENTIFIER", WINDOW_NAME) } else { command }
    }

    fn start(&self, program: &Path, args: &[&str], name: &str) -> Result<Running, String> {
        self.stage.programs.start(&self.command(program, args), &self.stage.out.join(format!("{name}.log")))
    }

    /// The window's log
    fn log(&self) -> String {
        let folders = std::fs::read_dir(self.config.join("logs")).into_iter().flatten().flatten();
        folders.map(|folder| read_text(&folder.path().join("ui.log"))).collect()
    }

    /// Whether the window logs this so many times
    fn logs(&self, text: &str, times: usize, window: &mut Running, limit: Duration) -> bool {
        let logged = || self.log().matches(text).count() >= times;
        wait_for(limit, || logged().then_some(true).or_else(|| window.ended().map(|_| logged()))).unwrap_or(false)
    }

    fn beside_core(&self) -> Result<Outcome, String> {
        let (mut devices, ports) = self.stage.headphones(&Headset::new(Description::default()))?;
        // No bluecaster-core may be beside this window: it would start that
        // one before this core has its socket
        let hci = format!("127.0.0.1:{}", ports[0]);
        let args = ["--cli", "--hci-tcp", &hci, "-d", SINK_ADDRESS, "-c", "sbc", "--test-tone", "--duration", STREAMS];
        let mut core = self.start(&self.stage.options.bluecaster, &[&args[..], &["--ipc"]].concat(), "core")?;
        let mut window = self.start(self.window, &[], "window")?;
        let mut outcome = Outcome::default();
        for wanted in [SHOWN, CONNECTED] {
            if !self.logs(wanted, 1, &mut window, CONNECTS) {
                outcome.failures.push(format!("the window never logged \"{wanted}\""));
            }
        }
        // It also draws the state it got
        std::thread::sleep(Duration::from_secs(3));
        for (what, program) in [("window", &mut window), ("core", &mut core)] {
            if let Some(exit) = program.ended() {
                outcome.failures.push(format!("the {what} ended with {exit}"));
            }
            program.stop();
        }
        devices.iter_mut().for_each(Running::stop);
        if outcome.failures.is_empty() {
            outcome.detail = "the window opened and reached the core".into();
        }
        Ok(outcome)
    }

    fn starts_core(&self) -> Result<Outcome, String> {
        // Both programs in one folder, as they are installed
        let copy = |from: &Path, name: &str| {
            let to = self.folder.join(exe(name));
            std::fs::copy(from, &to).map(|_| to).map_err(|e| format!("{}: {e}", from.display()))
        };
        let core = copy(&self.stage.options.bluecaster, "bluecaster-core")?;
        let program = copy(self.window, "bluecaster")?;
        let quit = || Ok::<_, String>(self.start(&core, &["--quit"], "quit")?.finish(Duration::from_secs(30)));
        let outcome = self.starts(&program, &quit);
        // Whatever happened, no core stays
        quit()?;
        outcome
    }

    fn starts(&self, program: &Path, quit: &dyn Fn() -> Result<Exit, String>) -> Result<Outcome, String> {
        let mut first = self.start(program, &[], "window-1")?;
        if !self.logs(CONNECTED, 1, &mut first, CONNECTS) {
            return Ok(failed("the window that started the core did not connect"));
        }
        // Its core goes on
        first.stop();
        let mut second = self.start(program, &[], "window-2")?;
        if !self.logs(CONNECTED, 2, &mut second, CONNECTS) {
            return Ok(failed("the window that found the core running did not connect"));
        }
        let exit = quit()?;
        if exit != CORE_ENDED {
            return Ok(failed(&format!("no core to end after the first window ended (--quit: {exit})")));
        }
        if second.wait(ENDS).is_none() {
            return Ok(failed("the window did not end with the core"));
        }
        let mut outcome =
            Outcome { detail: "the window started a core, and ended with it".into(), ..Outcome::default() };
        if !cfg!(target_os = "macos") {
            return Ok(outcome);
        }
        let mut window = self.start(program, &[], "window-3")?;
        if !self.logs(CONNECTED, 3, &mut window, CONNECTS) {
            return Ok(failed("the window to quit did not connect"));
        }
        self.menus(&mut window, &mut outcome)?;
        self.menu_bar_item(&mut window, &mut outcome)?;
        // Quit as the Dock's menu does it
        let id = window.id();
        let quit_it = format!(
            "ObjC.import(\"AppKit\"); $.NSRunningApplication.runningApplicationWithProcessIdentifier({id}).terminate"
        );
        self.script("quit-application", &["-l", "JavaScript", "-e", &quit_it])?;
        if window.wait(ENDS).is_none() {
            outcome.failures.push("the application did not quit".into());
            return Ok(outcome);
        }
        // The core was asked and needs a moment; --quit would end one that
        // was not
        std::thread::sleep(Duration::from_secs(8));
        let exit = quit()?;
        if exit != NO_CORE {
            outcome.failures.push(format!("the core went on after the application quit (--quit: {exit})"));
        }
        Ok(outcome)
    }

    /// What a script says, kept in `<name>.txt`; None when it failed
    fn script(&self, name: &str, args: &[&str]) -> Result<Option<String>, String> {
        let file = self.stage.out.join(format!("{name}.txt"));
        let mut script = self.stage.programs.start(&Command::new("osascript").args(words(args)), &file)?;
        let ok = script.finish(Duration::from_secs(30)).ok();
        Ok(ok.then(|| read_text(&file).trim().to_string()))
    }

    /// Tells the window's process something, through macOS' accessibility
    fn tell(&self, name: &str, window: &Running, what: &str) -> Result<Option<String>, String> {
        let id = window.id();
        let process = "tell application \"System Events\" to tell (first process whose unix id is";
        self.script(name, &["-e", &format!("{process} {id}) to {what}")])
    }

    /// Closes the window from its menu
    fn closes(&self, name: &str, window: &mut Running) -> Result<bool, String> {
        const CLOSE: &str = "click menu item \"Close Window\" of menu 1 of menu bar item \"Window\" of menu bar 1";
        let closed = self.log().matches(CLOSED).count();
        Ok(self.tell(name, window, CLOSE)?.is_some() && self.logs(CLOSED, closed + 1, window, ENDS))
    }

    /// The menus of the application, and its window closed there and opened
    /// again from the Dock. Only where this process may control the screen:
    /// what cannot be asked is said and not counted
    fn menus(&self, window: &mut Running, outcome: &mut Outcome) -> Result<(), String> {
        let Some(names) = self.tell("menus", window, "get name of menu bar items of menu bar 1")? else {
            outcome.detail += "; the menus were not checked: this process may not control the screen";
            return Ok(());
        };
        outcome.detail += &format!("; menus: {names}");
        missing(&names, &["Edit", "Window"], "no menu", outcome);
        if !self.closes("close", window)? {
            outcome.failures.push("the menu did not close the window".into());
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2));
        if let Some(exit) = window.ended() {
            outcome.failures.push(format!("the application ended with its window ({exit})"));
            return Ok(());
        }
        let shown = self.log().matches(SHOWN).count();
        let click = "tell application \"System Events\" to tell process \"Dock\" to click UI element \"bluecaster\" of \
                     list 1";
        if self.script("dock", &["-e", click])?.is_none() {
            outcome.failures.push("the Dock has no icon to click".into());
        } else if !self.logs(SHOWN, shown + 1, window, ENDS) {
            outcome.failures.push("a click on the Dock icon did not open the window".into());
        }
        Ok(())
    }

    /// The item in the menu bar, and the window opened from its menu
    fn menu_bar_item(&self, window: &mut Running, outcome: &mut Outcome) -> Result<(), String> {
        // Menu bar 1 is the application's own; its items beside the clock are 2
        const ITEM: &str = "menu bar item 1 of menu bar 2";
        if !self.log().contains(MENU_BAR_ITEM) {
            outcome.failures.push("the window never logged its menu bar item".into());
            return Ok(());
        }
        if self.tell("menu-bars", window, "get count of menu bars")?.is_none() {
            outcome.detail += "; the menu bar item was not checked: this process may not control the screen";
            return Ok(());
        }
        let ask = format!("get name of menu items of menu 1 of {ITEM}");
        let Some(names) = self.tell("item-menu", window, &ask)? else {
            outcome.failures.push("no item with a menu in the menu bar".into());
            return Ok(());
        };
        outcome.detail += &format!("; menu bar item: {names}");
        missing(&names, &["Open BlueCaster", "Quit BlueCaster"], "the menu bar item's menu has no", outcome);
        self.item_picture(window, ITEM)?;
        if !self.closes("item-close", window)? {
            outcome.failures.push("the window did not close before the menu bar item was to open it".into());
            return Ok(());
        }
        let shown = self.log().matches(SHOWN).count();
        let choose = format!("click menu item \"Open BlueCaster\" of menu 1 of {ITEM}");
        if self.tell("item-open", window, &choose)?.is_none() {
            outcome.failures.push("the menu bar item took no click".into());
        } else if !self.logs(SHOWN, shown + 1, window, ENDS) {
            outcome.failures.push("the menu bar item did not open the window".into());
        }
        Ok(())
    }

    /// A picture of the open menu. The click returns when the menu closes, or
    /// after some seconds
    fn item_picture(&self, window: &Running, item: &str) -> Result<(), String> {
        let click = format!(
            "tell application \"System Events\" to tell (first process whose unix id is {}) to click {item}",
            window.id()
        );
        let click = Command::new("osascript").args(words(&["-e", &click]));
        let mut click = self.stage.programs.start(&click, &self.stage.out.join("item-click.txt"))?;
        std::thread::sleep(Duration::from_secs(2));
        let picture = Command::new("screencapture").args(["-x"]).args([self.stage.out.join("status-menu.png")]);
        self.stage.programs.start(&picture, &self.stage.out.join("screencapture.txt"))?.finish(Duration::from_secs(30));
        self.script("escape", &["-e", "tell application \"System Events\" to key code 53"])?;
        click.finish(ENDS);
        Ok(())
    }

    fn picture(&self) -> Result<Outcome, String> {
        let state = self.stage.out.join("state.json");
        std::fs::write(&state, demo_state().to_string()).map_err(|e| format!("{}: {e}", state.display()))?;
        let command = self
            .command(self.window, &[])
            .env("BLUECASTER_UI_DEMO", state)
            .env("BLUECASTER_UI_SHOT", self.stage.out.join("home"));
        let mut window = self.stage.programs.start(&command, &self.stage.out.join("window.log"))?;
        let exit = window.finish(Duration::from_secs(60));
        let drawn = self.stage.out.join("home.png").exists();
        if exit.ok() && drawn {
            return Ok(Outcome { detail: "home.png".into(), ..Outcome::default() });
        }
        Ok(failed(&format!("no picture (exit {exit}): is the window built with the feature ui-shot?")))
    }
}

impl Drop for Desktop<'_> {
    fn drop(&mut self) {
        // The core's and the window's own logs, beside what they printed
        for folder in std::fs::read_dir(self.config.join("logs")).into_iter().flatten().flatten() {
            for file in std::fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                let name = [folder.file_name(), file.file_name()].map(|n| n.to_string_lossy().into_owned()).join("-");
                let _ = std::fs::copy(file.path(), self.stage.out.join(name));
            }
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn missing(names: &str, wanted: &[&str], failure: &str, outcome: &mut Outcome) {
    let there: Vec<&str> = names.split(", ").collect();
    let missing = wanted.iter().filter(|name| !there.contains(name));
    outcome.failures.extend(missing.map(|name| format!("{failure} \"{name}\"")));
}

/// The smallest state the window takes, with one device
fn demo_state() -> serde_json::Value {
    json!({
        "adapter": {"status": "ready", "adapters": []},
        "devices": [{"address": SINK_ADDRESS, "name": "Test Headphones", "saved": true, "audio": true}],
        "scanning": false,
        "stream": {"state": "idle", "message": {"key": "status.idle", "args": []}},
        "profiles": [],
        "active_profile": "",
        "settings": {
            "language": "en", "theme": "light", "start_with_windows": false, "start_minimized": false,
            "minimize_to_tray": true, "check_updates_on_startup": false, "include_prereleases": false,
            "media_keys": false, "developer_mode": false, "bt_chip_pid": 0, "bt_chip_fw_stem": "",
            "afh": "auto", "remote_sink": "auto",
        },
        "update": {"checking": false, "current_version": "3.0.4"},
        "config_dir": "",
    })
}
