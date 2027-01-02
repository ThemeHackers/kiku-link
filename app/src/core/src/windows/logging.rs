//! Logging on Windows: crash reports, and the session agent's lines that go
//! to its core

use std::path::{Path, PathBuf};

pub use session_host::LogForwardLayer as ForwardLayer;
pub use session_host::agent::forwarding;

/// The layer that forwards the session agent's lines
pub fn forward_layer() -> ForwardLayer {
    ForwardLayer
}

/// Crash reports (minidumps) go to `dir` from now on, those of native
/// crashes included
pub fn install_crash_reports(dir: &Path) {
    win_sys::crash::install(dir, "bluecaster-core", &format!("bluecaster-core {}", env!("CARGO_PKG_VERSION")));
    // The report is what tells of the crash; the pairing files get the rest
    // of the time
    win_sys::crash::set_last_save(bt_store::saver::settle_in_a_crash);
}

/// A panic's report; None: not written
pub fn write_crash_report(reason: &str, backtrace: &str) -> Option<PathBuf> {
    win_sys::crash::write(reason, backtrace)
}

/// The system, for the log's first line
pub fn system_text() -> String {
    format!("Windows build {}", audio_capture::windows_build())
}

/// The running program, for the log's first line
pub fn program_text(exe: &Path) -> String {
    exe.display().to_string()
}
