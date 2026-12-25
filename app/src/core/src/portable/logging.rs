//! Logging on other systems than Windows: a panic is in the log and on the
//! console, but no crash report is written yet. There is no session agent,
//! so nothing is forwarded.

use std::path::{Path, PathBuf};

pub use tracing_subscriber::layer::Identity as ForwardLayer;

/// Nothing is forwarded: the console shows every line
pub fn forwarding() -> bool {
    false
}

pub fn forward_layer() -> ForwardLayer {
    ForwardLayer::new()
}

pub fn install_crash_reports(_dir: &Path) {}

pub fn write_crash_report(_reason: &str, _backtrace: &str) -> Option<PathBuf> {
    None
}

/// The system, for the log's first line
pub fn system_text() -> String {
    std::env::consts::OS.into()
}

/// The running program, for the log's first line: without its folder, which
/// is often in the user's home
pub fn program_text(exe: &Path) -> String {
    exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
