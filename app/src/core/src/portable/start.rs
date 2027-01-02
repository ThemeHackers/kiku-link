//! The program's modes on other systems than Windows. Without an option (or
//! with `--headless`): the core that keeps running (portable/headless.rs).
//! `--cli` is the command line, `--quit` and
//! `--resync` ask the running core as on Windows. The service, the session
//! agent and the input helper are Windows' own.

use std::io::Write as _;

use bluecaster_core::adapter_way;
use hci_transport::UsbSelector;

use crate::{cli, headless, logging, quit, resync, settings_backup};

/// The modes and options of windows/start.rs that only Windows has
const WINDOWS_MODES: &[&str] = &[
    "--agent",
    "--service",
    "--service-data",
    "--install-service",
    "--uninstall-service",
    "--service-setup",
    "--request",
    "--input-helper",
    "--hid-guard",
];

/// What the core that keeps running takes. `--background` and `--minimized`
/// ask Windows' core not to open the window.
const RUN_OPTIONS: &[&str] = &[
    "--headless",
    "--background",
    "--minimized",
    #[cfg(target_os = "linux")]
    TRAY,
    settings_backup::RESTARTED_ARG,
];

/// Linux: only the icon in the tray shows, or the window if the desktop has no
/// tray. "Start in the tray" starts the core with it (state.rs).
pub(crate) const TRAY: &str = "--tray";

/// Those of them with a value after it: the adapter and the way to it, as
/// the command line's
const ADAPTER: &str = "-u";
const ADAPTER_WAY: &str = "--adapter-way";

/// What the program does with its arguments
#[derive(Debug, PartialEq, Eq)]
enum Mode<'a> {
    Cli,
    Quit,
    Resync,
    Help,
    Version,
    /// A mode this system lacks, by its option
    Unavailable(&'a str),
    /// An option that means nothing without `--cli`
    Unknown(&'a str),
    /// No other mode asked for: the core keeps running
    Resident,
}

fn mode(args: &[String]) -> Mode<'_> {
    let has = |names: &[&str]| args.iter().any(|a| names.contains(&a.as_str()));
    if has(&["--cli"]) {
        return Mode::Cli;
    }
    if let Some(option) = args.iter().find(|a| WINDOWS_MODES.contains(&a.as_str())) {
        return Mode::Unavailable(option);
    }
    if has(&["-h", "--help"]) {
        Mode::Help
    } else if has(&["-V", "--version"]) {
        Mode::Version
    } else if has(&["--quit"]) {
        Mode::Quit
    } else if has(&["--resync"]) {
        Mode::Resync
    } else if let Some(option) = unknown(args) {
        Mode::Unknown(option)
    } else {
        Mode::Resident
    }
}

/// The first option the core that keeps running does not take
fn unknown(args: &[String]) -> Option<&str> {
    let mut args = args.iter().map(String::as_str);
    while let Some(a) = args.next() {
        if [ADAPTER, ADAPTER_WAY].contains(&a) {
            args.next();
        } else if !RUN_OPTIONS.contains(&a) {
            return Some(a);
        }
    }
    None
}

/// The value after `option`
fn value<'a>(args: &'a [String], option: &str) -> Result<Option<&'a str>, String> {
    let Some(at) = args.iter().position(|a| a == option) else { return Ok(None) };
    args.get(at + 1).map(|v| Some(v.as_str())).ok_or_else(|| format!("{option} needs a value"))
}

/// The adapter options among `args`, for a core that starts in place of this
/// one
pub fn adapter_args(args: impl Iterator<Item = String>) -> Vec<String> {
    let mut kept = Vec::new();
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        if [ADAPTER, ADAPTER_WAY].contains(&a.as_str()) {
            kept.extend([Some(a), args.next()].into_iter().flatten());
        }
    }
    kept
}

/// Which adapter the core that keeps running uses, and which way, in place
/// of the settings
fn adapter(args: &[String]) -> Result<(UsbSelector, Option<adapter_way::WaySetting>), String> {
    let usb = value(args, ADAPTER)?.map(cli::adapter_arg).transpose()?.unwrap_or_default();
    Ok((usb, value(args, ADAPTER_WAY)?.map(cli::way_arg).transpose()?))
}

/// Runs what `args` ask for; the exit code
pub fn run(args: &[String]) -> i32 {
    match mode(args) {
        Mode::Cli => run_cli(args),
        // Neither logs nor the settings: only the running core's
        Mode::Quit => {
            let code = quit::run();
            if code == 2 {
                let _ = writeln!(std::io::stderr(), "BlueCaster is not running.");
            }
            code
        }
        Mode::Resync => resync::run(),
        Mode::Help => cli::run(&["--help".to_string()]),
        Mode::Version => {
            let _ = writeln!(std::io::stdout(), "bluecaster-core {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Mode::Unavailable(option) => refuse(&format!("{option} is not available on this system.")),
        Mode::Unknown(option) => {
            refuse(&format!("{option} does not work without --cli. Use --help to see the options."))
        }
        Mode::Resident => run_resident(args),
    }
}

fn refuse(why: &str) -> i32 {
    let _ = writeln!(std::io::stderr(), "{why}");
    2
}

/// Logs to daily files in the settings folder, as on Windows
fn run_resident(args: &[String]) -> i32 {
    let (usb, way) = match adapter(args) {
        Ok(a) => a,
        Err(e) => return refuse(&e),
    };
    if let Some(way) = way {
        adapter_way::force(way);
    }
    let config = bluecaster_core::paths::config_dir();
    // Dropped on return, before main's process::exit skips destructors: the
    // log is flushed
    let _log = logging::init(&logging::LogOptions {
        dir: Some(bluecaster_core::paths::log_dir(&config)),
        crash_dir: Some(bluecaster_core::paths::crash_dir(&config)),
        // Developer mode's logging from the first line
        dev: bluecaster_core::settings::Settings::load(&config).log(),
        ..Default::default()
    });
    headless::run(args, usb)
}

fn run_cli(args: &[String]) -> i32 {
    let config = bluecaster_core::paths::config_dir();
    // Dropped on return, before main's process::exit skips destructors
    let _log = logging::init(&logging::LogOptions {
        console: true,
        crash_dir: Some(bluecaster_core::paths::crash_dir(&config)),
        ..Default::default()
    });
    cli::run(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn each_option_has_its_mode() {
        assert_eq!(mode(&args("--cli --hci-tcp 127.0.0.1:9510 --test-tone")), Mode::Cli);
        assert_eq!(mode(&args("--cli --help")), Mode::Cli);
        assert_eq!(mode(&args("--help")), Mode::Help);
        assert_eq!(mode(&args("--version")), Mode::Version);
        assert_eq!(mode(&args("--quit")), Mode::Quit);
        assert_eq!(mode(&args("--resync")), Mode::Resync);
        assert_eq!(mode(&[]), Mode::Resident);
        assert_eq!(mode(&args("--headless")), Mode::Resident);
        assert_eq!(mode(&args("--background --restarted")), Mode::Resident);
        let tray = if cfg!(target_os = "linux") { Mode::Resident } else { Mode::Unknown(TRAY) };
        assert_eq!(mode(&args("--tray")), tray);
    }

    #[test]
    fn the_core_that_keeps_running_takes_an_adapter() {
        assert_eq!(mode(&args("--background -u 0bda:8771")), Mode::Resident);
        assert_eq!(mode(&args("-u 0bda:8771 --adapter-way auto -d x")), Mode::Unknown("-d"));
        assert_eq!(adapter(&args("-u 0bda:8771")).unwrap().0.vid_pid, Some((0x0BDA, 0x8771)));
        assert!(matches!(adapter(&[]), Ok((usb, None)) if usb.instance_id.is_none() && usb.vid_pid.is_none()));
        for bad in ["-u", "-u hci", "--adapter-way", "--adapter-way usb"] {
            assert!(adapter(&args(bad)).is_err(), "{bad}");
        }
        let kept = adapter_args(args("--background -u 0bda:8771 --restarted --adapter-way auto").into_iter());
        assert_eq!(kept, args("-u 0bda:8771 --adapter-way auto"));
        let system = adapter(&args("-u hci1 --adapter-way system"));
        assert_eq!(system.is_ok(), cfg!(target_os = "linux"));
    }

    /// Neither starts a core that would keep running
    #[test]
    fn other_options_are_refused() {
        assert_eq!(mode(&args("--headless --service-data x")), Mode::Unavailable("--service-data"));
        assert_eq!(mode(&args("--agent")), Mode::Unavailable("--agent"));
        assert_eq!(mode(&args("-d 00:A2:D0:00:00:02")), Mode::Unknown("-d"));
        assert_eq!((run(&args("--agent")), run(&args("--test-tone"))), (2, 2));
    }
}
