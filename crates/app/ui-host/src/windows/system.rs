//! What the window's process needs of Windows (win-sys)

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use crate::service::{Outcome, outcome_of};
use crate::shell::Accent;

/// A 2.0.x core or v1 runs (not when a core of this version runs already:
/// it holds their mutexes itself, and has dealt with their folder)
pub(crate) fn old_app_runs() -> bool {
    use win_sys::single_instance::{V1_MUTEX_NAME, is_held};
    !is_held(&ipc::core_mutex_name()) && (is_held(&ipc::old_core_mutex_name()) || is_held(V1_MUTEX_NAME))
}

/// The user's core runs: it holds its mutex until it has exited
pub(crate) fn core_runs() -> bool {
    win_sys::single_instance::is_held(&ipc::core_mutex_name())
}

/// Crash reports go to `dir` from now on
pub(crate) fn install_crash_reports(dir: &Path, prefix: &str, about: &str) {
    win_sys::crash::install(dir, prefix, about);
}

/// Writes a crash report -> its file
pub(crate) fn write_crash_report(reason: &str, details: &str) -> Option<PathBuf> {
    win_sys::crash::write(reason, details)
}

/// The panic under way is in a UI Automation request, which catches it
pub(crate) fn catches_panic() -> bool {
    accesskit_windows::is_catching_panic()
}

/// Opens a web page or a folder
pub(crate) fn open(target: &OsStr) -> io::Result<()> {
    win_sys::shell::open(target)
}

/// Shows a file selected in Explorer
pub(crate) fn reveal(path: &Path) -> io::Result<()> {
    win_sys::shell::reveal(path)
}

/// Windows' Save As dialog over the window `owner` (0: none)
pub(crate) fn save_file(owner: isize, name: &str, extension: &str) -> Result<Option<PathBuf>, String> {
    win_sys::file_dialog::save_file(owner, name, extension).map_err(|e| e.to_string())
}

/// Windows' Open dialog over the window `owner` (0: none)
pub(crate) fn open_file(owner: isize, extension: &str) -> Result<Option<PathBuf>, String> {
    win_sys::file_dialog::open_file(owner, extension).map_err(|e| e.to_string())
}

/// Windows' accent colours
pub(crate) fn accent_colors() -> Option<Accent> {
    win_sys::accent::accent_colors().map(|a| Accent { light: a.light, dark: a.dark })
}

/// Runs `program` as administrator (Windows asks the user) and waits for it
pub(crate) fn run_elevated(program: &Path, args: &[&str]) -> Outcome {
    match win_sys::elevation::run_elevated(program, args) {
        Ok(code) => outcome_of(code),
        Err(win_sys::elevation::ElevationError::Cancelled) => Outcome::Declined,
        Err(e) => Outcome::NotStarted { detail: e.to_string() },
    }
}

/// Starts the update's installer
pub(crate) fn start_installer(path: &Path, args: &str) -> io::Result<()> {
    win_sys::shell::run(path, args)
}
