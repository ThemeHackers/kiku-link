//! What is kept of a keyboard or mouse in `devices\hid_descriptors`, so that
//! its input decodes from the first report of the next connection:
//!
//! - `<address>.bin`, `<address>-<n>.bin`: its report descriptors, as the
//!   device sent them
//! - `<address>.reports`: the report handles of an LE device
//!
//! Not secret, so not encrypted. Read back as untrusted input.

use std::path::{Path, PathBuf};

/// The target of this module's log lines: its path from when it was in
/// bt-host, which the diagnostics match on
const LOG_TARGET: &str = "bt_host::hid";

/// A report descriptor file larger than this is not read (the largest
/// descriptors of real devices are a few hundred bytes)
const DESCRIPTOR_FILE_MAX: u64 = 16 * 1024;

/// The file of a device's report descriptor in `dir`: "<address>.bin", and
/// "<address>-<n>.bin" for the further HID services of an LE device that has
/// several. Not secret, but read back as untrusted input (the parser bounds
/// everything).
pub fn descriptor_file(dir: &Path, addr: &[u8; 6], instance: usize) -> PathBuf {
    let name: String = addr.iter().map(|b| format!("{b:02X}")).collect();
    if instance == 0 { dir.join(format!("{name}.bin")) } else { dir.join(format!("{name}-{instance}.bin")) }
}

/// Removes every report descriptor kept of a device (and its kept report
/// handles, [`reports_file`])
pub fn forget_descriptors(dir: &Path, addr: &[u8; 6]) {
    let name: String = addr.iter().map(|b| format!("{b:02X}")).collect();
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let file = e.file_name().to_string_lossy().into_owned();
        if kept_file_of(&file, &name).is_some() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The part after the address of a file kept of the device `name` (upper
/// case hex): ".bin", "-<n>.bin" or ".reports"; None for other files
fn kept_file_of<'a>(file: &'a str, name: &str) -> Option<&'a str> {
    let rest = file.strip_prefix(name)?;
    let ok = rest == ".bin" || rest == ".reports" || (rest.starts_with('-') && rest.ends_with(".bin"));
    ok.then_some(rest)
}

/// Moves the files kept of `from` to `to` (a device listed with its
/// private address that told its identity)
pub fn move_kept_files(dir: &Path, from: &[u8; 6], to: &[u8; 6]) {
    let from: String = from.iter().map(|b| format!("{b:02X}")).collect();
    let to: String = to.iter().map(|b| format!("{b:02X}")).collect();
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let file = e.file_name().to_string_lossy().into_owned();
        if let Some(rest) = kept_file_of(&file, &from)
            && let Err(err) = std::fs::rename(e.path(), dir.join(format!("{to}{rest}")))
        {
            tracing::debug!(target: LOG_TARGET, "hid: a kept file was not moved ({})", err.kind());
        }
    }
}

/// The report handles kept of an LE device in `dir`: "<address>.reports",
/// beside its report descriptors. One line per Report characteristic:
/// "<HID service> <value handle> <report ID> <report type>", decimal. Read
/// back as untrusted input (bounded, bad lines dropped).
pub fn reports_file(dir: &Path, addr: &[u8; 6]) -> PathBuf {
    let name: String = addr.iter().map(|b| format!("{b:02X}")).collect();
    dir.join(format!("{name}.reports"))
}

/// A Report characteristic of an LE device, kept for its next connection
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptReport {
    /// Which HID service (0 the first)
    pub instance: usize,
    pub value_handle: u16,
    pub id: u8,
    /// Report Reference: 1 input, 2 output, 3 feature
    pub kind: u8,
}

/// At most this many kept reports are read (real devices have a few)
const KEPT_REPORTS_MAX: usize = 64;

fn parse_reports(text: &str) -> Vec<KeptReport> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_ascii_whitespace();
            let r = KeptReport {
                instance: f.next()?.parse().ok().filter(|i| *i < 16)?,
                value_handle: f.next()?.parse().ok().filter(|h| *h != 0)?,
                id: f.next()?.parse().ok()?,
                kind: f.next()?.parse().ok().filter(|k| (1..=3).contains(k))?,
            };
            f.next().is_none().then_some(r)
        })
        .take(KEPT_REPORTS_MAX)
        .collect()
}

fn format_reports(reports: &[KeptReport]) -> String {
    reports.iter().map(|r| format!("{} {} {} {}\n", r.instance, r.value_handle, r.id, r.kind)).collect()
}

fn read_bounded(file: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let f = std::fs::File::open(file).ok()?;
    if f.metadata().ok()?.len() > DESCRIPTOR_FILE_MAX {
        return None;
    }
    let mut buf = Vec::new();
    f.take(DESCRIPTOR_FILE_MAX + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= DESCRIPTOR_FILE_MAX).then_some(buf)
}

/// The report descriptor in `file`; None when there is none, or a file too
/// large for one
pub fn read_descriptor(file: &Path) -> Option<Vec<u8>> {
    read_bounded(file)
}

/// Keeps a device's report descriptor in `dir`, which is made if needed
pub fn write_descriptor(dir: &Path, addr: &[u8; 6], instance: usize, descriptor: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir).and_then(|_| std::fs::write(descriptor_file(dir, addr, instance), descriptor))
}

/// The report handles kept of a device in `dir`; empty when none are
pub fn read_reports(dir: &Path, addr: &[u8; 6]) -> Vec<KeptReport> {
    let file = reports_file(dir, addr);
    read_bounded(&file).and_then(|b| String::from_utf8(b).ok()).map(|t| parse_reports(&t)).unwrap_or_default()
}

/// Keeps a device's report handles in `dir`, which is made if needed
pub fn write_reports(dir: &Path, addr: &[u8; 6], reports: &[KeptReport]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir).and_then(|_| std::fs::write(reports_file(dir, addr), format_reports(reports)))
}
