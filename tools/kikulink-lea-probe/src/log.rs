//! The log: on screen, and with the date in a file.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::OnceLock;

static FILE: OnceLock<File> = OnceLock::new();

pub fn to_file(path: &Path) -> Result<(), String> {
    let file = File::options().append(true).create(true).open(path);
    let file = file.map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = FILE.set(file);
    Ok(())
}

pub fn log(line: &str) {
    write("INFO", line);
}

pub fn warn(line: &str) {
    write("WARNING", line);
}

fn write(level: &str, line: &str) {
    let now = jiff::ZonedDateTime::now();
    // Nobody may read it, or the disk may be full: that ends no recording
    let mark = if level == "INFO" { "" } else { "warning: " };
    let _ = writeln!(io::stdout().lock(), "{} {mark}{line}", now.strftime("%H:%M:%S%.3f"));
    if let Some(mut file) = FILE.get() {
        let _ = file.write_all(format!("{} {level} {line}\n", now.strftime("%Y-%m-%d %H:%M:%S,%3f")).as_bytes());
    }
}

/// Bytes as the log has them
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}
