//! Logging on other systems than Windows: a panic leaves a crash
//! report, a crash in native code does not. There is no session agent, so
//! nothing is forwarded.

use std::path::{Path, PathBuf};

use bluecaster_core::crash_report;
pub use tracing_subscriber::layer::Identity as ForwardLayer;

/// Nothing is forwarded: the console shows every line
pub fn forwarding() -> bool {
    false
}

pub fn forward_layer() -> ForwardLayer {
    ForwardLayer::new()
}

/// Crash reports of panics go to `dir` from now on
pub fn install_crash_reports(dir: &Path) {
    let about = format!("bluecaster-core {}", env!("CARGO_PKG_VERSION"));
    crash_report::install(dir, "bluecaster-core", &about, &system_text());
}

/// A panic's report; None: not written
pub fn write_crash_report(reason: &str, backtrace: &str) -> Option<PathBuf> {
    crash_report::write(reason, backtrace)
}

/// The system, for the log's first line
pub fn system_text() -> String {
    bluecaster_core::environment::os_text()
}

/// The running program, for the log's first line: without its folder, which
/// is often in the user's home
pub fn program_text(exe: &Path) -> String {
    exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
