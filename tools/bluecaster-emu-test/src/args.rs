//! The command line of `bluecaster-emu-test`.

use std::path::{Path, PathBuf};

use crate::exe;

pub const USAGE: &str = "\
bluecaster-emu-test [OPTIONS] [CASE ...]

Runs BlueCaster against emulated Bluetooth devices and checks what was sent
and played. Without a CASE, all cases run. CASE is a case name; * matches
any text (\"huawei-*\"). SUITE/CASE selects from one suite only (\"b2b/*\").

  --list               list the cases by suite and exit
  --except CASE        leave out a case (\"le-audio/mcp-*\"). Can be given more than once
  --bluecaster FILE    the bluecaster-core to test (default: this program's folder, then target/release)
  --controllers FILE   bluecaster-emu, the virtual adapters (default: this program's folder, then target/release)
  --peer FILE          bluecaster-emu-peer, the debug peer (default: this program's folder, then target/release)
  --headset FILE       bluecaster-emu-headset, the emulated headphones (default: like the others)
  --phone FILE         bluecaster-emu-phone, the emulated phone (default: like the others)
  --hearing-aid FILE   bluecaster-emu-hearing-aid (default: like the others)
  --le-headset FILE    bluecaster-emu-le-headset, LE Audio headphones (default: like the others)
  --le-probe FILE      bluecaster-lea-probe, which records LE Audio (default: like the others)
  --broadcast-sink FILE  bluecaster-emu-broadcast-sink, Auracast receivers (default: like the others)
  --receiver FILE      bluecaster-sink, the measuring receiver (default: like the others)
  --stack-example FILE the example host_smoke of bt-stack-host (default: examples in those folders)
  --hci-open FILE      bluecaster-hci-open, BlueCaster's helper on Linux (default: like the others)
  --decoder FILE       bluecaster_decode (default: build/a2dp_decode, as CMake builds it)
  --window FILE        bluecaster, for the suite window: opens it on this desktop. The case window-picture
                       needs one built with the feature ui-shot
  --system             also run the cases that take over this system's own Bluetooth. They need Linux and
                       root, best in a virtual machine (hci_socket_test.sh and share_linux_test.sh in
                       tools/emu)
  --duration SECONDS   how long each case streams (default: 5)
  --max-packet BYTES   passed to bluecaster-core
  --jobs N, -j N       cases to run at a time (default: 1). Above 1, a failed case is retried once on its own
  --out FOLDER         folder for the logs, captures and audio of each case (default: tools/emu/out)

Exit codes: 0 if no case failed, 1 if any case failed, 2 if the run could not start.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub bluecaster: PathBuf,
    pub controllers: PathBuf,
    pub peer: PathBuf,
    pub headset: PathBuf,
    pub phone: PathBuf,
    pub hearing_aid: PathBuf,
    pub le_headset: PathBuf,
    pub le_probe: PathBuf,
    pub broadcast_sink: PathBuf,
    pub receiver: PathBuf,
    /// `host_smoke` of `bt-stack-host`
    pub stack_example: PathBuf,
    pub hci_open: PathBuf,
    /// BlueCaster's window
    pub window: Option<PathBuf>,
    /// The cases that take over this system's Bluetooth may run
    pub system: bool,
    pub decoder: PathBuf,
    /// The scenarios of the debug peer
    pub scenarios: PathBuf,
    pub duration: u32,
    pub max_packet: Option<u32>,
    pub jobs: usize,
    pub out: PathBuf,
    /// Cases were asked for by name, not only with `*`
    pub by_name: bool,
    /// Cases to leave out, named like those to run
    pub except: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Help,
    List,
    /// The names as given; none: every case
    Run(Box<Options>, Vec<String>),
}

fn repository() -> PathBuf {
    // tools/bluecaster-emu-test
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.ancestors().nth(2).unwrap_or(here).to_path_buf()
}

/// A program of the workspace: beside this one (the same build), or the
/// release build
fn workspace_program(repository: &Path, name: &str) -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|own| Some(own.parent()?.join(exe(name))));
    beside.filter(|p| p.exists()).unwrap_or_else(|| repository.join("target").join("release").join(exe(name)))
}

fn decoder(repository: &Path) -> PathBuf {
    let folder = repository.join("build").join("a2dp_decode");
    // Visual Studio builds have a folder per configuration
    let folder = if cfg!(windows) { folder.join("Release") } else { folder };
    folder.join(exe("bluecaster_decode"))
}

impl Default for Options {
    fn default() -> Options {
        let repository = repository();
        let emu = repository.join("tools").join("emu");
        Options {
            bluecaster: workspace_program(&repository, "bluecaster-core"),
            controllers: workspace_program(&repository, "bluecaster-emu"),
            peer: workspace_program(&repository, "bluecaster-emu-peer"),
            headset: workspace_program(&repository, "bluecaster-emu-headset"),
            phone: workspace_program(&repository, "bluecaster-emu-phone"),
            hearing_aid: workspace_program(&repository, "bluecaster-emu-hearing-aid"),
            le_headset: workspace_program(&repository, "bluecaster-emu-le-headset"),
            le_probe: workspace_program(&repository, "bluecaster-lea-probe"),
            broadcast_sink: workspace_program(&repository, "bluecaster-emu-broadcast-sink"),
            receiver: workspace_program(&repository, "bluecaster-sink"),
            stack_example: workspace_program(&repository, "examples/host_smoke"),
            hci_open: workspace_program(&repository, "bluecaster-hci-open"),
            window: None,
            system: false,
            decoder: decoder(&repository),
            out: emu.join("out"),
            scenarios: emu.join("peer").join("scenarios"),
            duration: 5,
            max_packet: None,
            jobs: 1,
            by_name: false,
            except: Vec::new(),
        }
    }
}

pub fn parse(args: impl Iterator<Item = String>) -> Result<Request, String> {
    let mut args = args;
    let mut options = Options::default();
    let mut names = Vec::new();
    while let Some(arg) = args.next() {
        // --name VALUE or --name=VALUE
        let (name, mut given) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name.to_string(), Some(value.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = || given.take().or_else(|| args.next()).ok_or_else(|| format!("{name}: a value is missing"));
        match name.as_str() {
            "--help" | "-h" => return Ok(Request::Help),
            "--list" => return Ok(Request::List),
            "--except" => options.except.push(value()?),
            "--bluecaster" => options.bluecaster = path(&value()?)?,
            "--controllers" => options.controllers = path(&value()?)?,
            "--peer" => options.peer = path(&value()?)?,
            "--headset" => options.headset = path(&value()?)?,
            "--phone" => options.phone = path(&value()?)?,
            "--hearing-aid" => options.hearing_aid = path(&value()?)?,
            "--le-headset" => options.le_headset = path(&value()?)?,
            "--le-probe" => options.le_probe = path(&value()?)?,
            "--broadcast-sink" => options.broadcast_sink = path(&value()?)?,
            "--receiver" => options.receiver = path(&value()?)?,
            "--stack-example" => options.stack_example = path(&value()?)?,
            "--hci-open" => options.hci_open = path(&value()?)?,
            "--window" => options.window = Some(path(&value()?)?),
            "--system" => options.system = true,
            "--decoder" => options.decoder = path(&value()?)?,
            "--out" => options.out = path(&value()?)?,
            "--duration" => options.duration = number(&name, &value()?)?,
            "--max-packet" => options.max_packet = Some(number(&name, &value()?)?),
            "--jobs" | "-j" => options.jobs = number(&name, &value()?)?,
            _ if name.starts_with('-') => return Err(format!("{name}: no such option")),
            _ => names.push(arg),
        }
    }
    options.by_name = names.iter().any(|n| !n.contains('*'));
    Ok(Request::Run(Box::new(options), names))
}

fn number<T: std::str::FromStr>(name: &str, value: &str) -> Result<T, String> {
    value.parse().map_err(|_| format!("{name}: {value} is not a number it takes"))
}

/// Absolute: some programs run in another folder
fn path(value: &str) -> Result<PathBuf, String> {
    std::path::absolute(value).map_err(|e| format!("{value}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Request, String> {
        parse(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn options_and_names_are_told_apart() {
        let Ok(Request::Run(options, names)) =
            parsed(&["sbc", "--jobs", "4", "--duration=7", "b2b/*", "--except", "b2b-ldac"])
        else {
            panic!("not a run");
        };
        assert_eq!((options.jobs, options.duration), (4, 7));
        assert_eq!(names, ["sbc", "b2b/*"]);
        assert_eq!(options.except, ["b2b-ldac"]);
        assert_eq!(parsed(&["--list"]), Ok(Request::List));
        assert_eq!(parsed(&["--jobs"]), Err("--jobs: a value is missing".into()));
        assert_eq!(parsed(&["--jobs", "x"]), Err("--jobs: x is not a number it takes".into()));
        assert_eq!(parsed(&["--job", "1"]), Err("--job: no such option".into()));
    }
}
