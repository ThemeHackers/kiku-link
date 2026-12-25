//! What windows/system.rs has, for the other systems. What only Windows has
//! is not there: a read finds nothing, and an action fails.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::service::Outcome;
use crate::shell::Accent;

/// The program that opens a page or a folder as a double-click does
const OPENER: &str = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };

/// The older versions ran on Windows only
pub(crate) fn old_app_runs() -> bool {
    false
}

/// Asked before an update is installed, which happens on Windows only
pub(crate) fn core_runs() -> bool {
    false
}

/// No crash reports here
pub(crate) fn install_crash_reports(_dir: &Path, _prefix: &str, _about: &str) {}

/// No crash reports here
pub(crate) fn write_crash_report(_reason: &str, _details: &str) -> Option<PathBuf> {
    None
}

/// No panic is caught here
pub(crate) fn catches_panic() -> bool {
    false
}

/// Opens a web page or a folder
pub(crate) fn open(target: &OsStr) -> io::Result<()> {
    run(Command::new(OPENER).arg(target))
}

/// Shows a file selected in the Finder; other systems open its folder
pub(crate) fn reveal(path: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        return run(Command::new(OPENER).arg("-R").arg(path));
    }
    open(path.parent().unwrap_or(path).as_os_str())
}

fn run(command: &mut Command) -> io::Result<()> {
    let status = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("{OPENER}: {status}"))) }
}

const NO_FILE_DIALOG: &str = "Browsing for files is not available on this system yet.";

/// No file dialog here yet
pub(crate) fn save_file(_owner: isize, _name: &str, _extension: &str) -> Result<Option<PathBuf>, String> {
    Err(NO_FILE_DIALOG.into())
}

/// No file dialog here yet
pub(crate) fn open_file(_owner: isize, _extension: &str) -> Result<Option<PathBuf>, String> {
    Err(NO_FILE_DIALOG.into())
}

/// Not read here: the window keeps its own accent colour
pub(crate) fn accent_colors() -> Option<Accent> {
    None
}

/// Only the set-up of the Windows service asks for this
pub(crate) fn run_elevated(_program: &Path, _args: &[&str]) -> Outcome {
    Outcome::NotStarted { detail: "The service is only available on Windows.".into() }
}

/// Updates are installers for Windows
pub(crate) fn start_installer(_path: &Path, _args: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
