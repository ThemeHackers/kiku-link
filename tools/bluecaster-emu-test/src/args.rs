//! The command line of `bluecaster-emu-test`.

use std::path::{Path, PathBuf};

use crate::exe;

pub const USAGE: &str = "\
bluecaster-emu-test [OPTIONS] [CASE ...]

Runs BlueCaster against emulated Bluetooth devices and checks what was sent
and played. Without a CASE, all cases run. CASE is a case name; * matches
any text (\"huawei-*\"). SUITE/CASE selects from one suite only (\"b2b/*\").

  --list               list the cases by suite and exit
  --bluecaster FILE    the bluecaster-core to test (default: this program's folder, then target/release)
  --controllers FILE   bluecaster-emu, the virtual adapters (default: this program's folder, then target/release)
  --peer FILE          bluecaster-emu-peer, the debug peer (default: this program's folder, then target/release)
  --headset FILE       bluecaster-emu-headset, the emulated headphones (default: like the others)
  --hearing-aid FILE   bluecaster-emu-hearing-aid (default: like the others)
  --le-headset FILE    bluecaster-emu-le-headset, LE Audio headphones (default: like the others)
  --python-peer        the peer cases with the debug peer written in Python
  --python-headset     the cases with headphones use those written in Python
  --decoder FILE       bluecaster_decode (default: build/a2dp_decode, as CMake builds it)
  --python FILE        Python with Bumble, for the devices still written in Python
                       (default: tools/emu/.venv, or the environment in BLUECASTER_EMU_VENV)
  --duration SECONDS   how long each case streams (default: 5)
  --max-packet BYTES   passed to bluecaster-core
  --jobs N, -j N       cases to run at a time (default: 1). Above 1, a failed case is retried once on its own
  --out FOLDER         folder for the logs, captures and audio of each case (default: tools/emu/out)
  --base-port PORT     the first TCP port of the Python devices (default: 9101)

Exit codes: 0 if no case failed, 1 if any case failed, 2 if the run could not start.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub bluecaster: PathBuf,
    pub controllers: PathBuf,
    pub peer: PathBuf,
    /// `tools/emu/debug_peer.py` instead of `peer`
    pub python_peer: bool,
    pub headset: PathBuf,
    /// `tools/emu/emu_sink.py` instead of `headset`
    pub python_headset: bool,
    pub hearing_aid: PathBuf,
    pub le_headset: PathBuf,
    pub decoder: PathBuf,
    pub python: PathBuf,
    /// `tools/emu`
    pub python_folder: PathBuf,
    pub duration: u32,
    pub max_packet: Option<u32>,
    pub jobs: usize,
    pub out: PathBuf,
    pub base_port: u16,
    /// Cases were asked for by name, not only with `*`
    pub by_name: bool,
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

fn python(emu: &Path) -> PathBuf {
    let environment = std::env::var_os("BLUECASTER_EMU_VENV").filter(|v| !v.is_empty());
    // Absolute, as `path` below
    let environment = environment.map(|v| std::path::absolute(&v).unwrap_or(v.into()));
    let environment = environment.unwrap_or_else(|| emu.join(".venv"));
    if cfg!(windows) { environment.join("Scripts").join("python.exe") } else { environment.join("bin").join("python") }
}

impl Default for Options {
    fn default() -> Options {
        let repository = repository();
        let emu = repository.join("tools").join("emu");
        Options {
            bluecaster: workspace_program(&repository, "bluecaster-core"),
            controllers: workspace_program(&repository, "bluecaster-emu"),
            peer: workspace_program(&repository, "bluecaster-emu-peer"),
            python_peer: false,
            headset: workspace_program(&repository, "bluecaster-emu-headset"),
            python_headset: false,
            hearing_aid: workspace_program(&repository, "bluecaster-emu-hearing-aid"),
            le_headset: workspace_program(&repository, "bluecaster-emu-le-headset"),
            decoder: decoder(&repository),
            python: python(&emu),
            out: emu.join("out"),
            python_folder: emu,
            duration: 5,
            max_packet: None,
            jobs: 1,
            base_port: 9101,
            by_name: false,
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
            "--bluecaster" => options.bluecaster = path(&value()?)?,
            "--controllers" => options.controllers = path(&value()?)?,
            "--peer" => options.peer = path(&value()?)?,
            "--headset" => options.headset = path(&value()?)?,
            "--hearing-aid" => options.hearing_aid = path(&value()?)?,
            "--le-headset" => options.le_headset = path(&value()?)?,
            "--python-headset" => options.python_headset = true,
            "--python-peer" => options.python_peer = true,
            "--decoder" => options.decoder = path(&value()?)?,
            "--python" => options.python = path(&value()?)?,
            "--out" => options.out = path(&value()?)?,
            "--duration" => options.duration = number(&name, &value()?)?,
            "--max-packet" => options.max_packet = Some(number(&name, &value()?)?),
            "--jobs" | "-j" => options.jobs = number(&name, &value()?)?,
            "--base-port" => options.base_port = number(&name, &value()?)?,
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
        let Ok(Request::Run(options, names)) = parsed(&["sbc", "--jobs", "4", "--duration=7", "b2b/*"]) else {
            panic!("not a run");
        };
        assert_eq!((options.jobs, options.duration, options.base_port), (4, 7, 9101));
        assert_eq!(names, ["sbc", "b2b/*"]);
        assert_eq!(parsed(&["--list"]), Ok(Request::List));
        assert_eq!(parsed(&["--jobs"]), Err("--jobs: a value is missing".into()));
        assert_eq!(parsed(&["--jobs", "x"]), Err("--jobs: x is not a number it takes".into()));
        assert_eq!(parsed(&["--job", "1"]), Err("--job: no such option".into()));
    }
}
