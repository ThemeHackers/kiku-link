//! What is kept of a keyboard or mouse in `devices\hid_descriptors`, so that
//! its input decodes from the first report of the next connection:
//!
//! - `<address>.bin`, `<address>-<n>.bin`: its report descriptors, as the
//!   device sent them
//! - `<address>.reports`: the report handles of an LE device
//!
//! Not secret, so not encrypted. Read back as untrusted input.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::saver::{self, Saver};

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
    // Dropped last, which waits for the disk
    let saver = Saver::running();
    // First those that wait for the disk: they are in the folder later
    let mut files = saver::not_written_yet();
    files.retain(|f| f.parent() == Some(dir));
    files.extend(std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()));
    files.sort();
    files.dedup();
    for file in files {
        let kept = file.file_name().is_some_and(|f| {
            let f = f.to_string_lossy();
            // Also what a killed process left of one
            kept_file_of(f.strip_suffix(".tmp").unwrap_or(&f), &name).is_some()
        });
        match &saver {
            Some(saver) if kept => saver::delete_later(saver, &file),
            None if kept => drop(saver::delete(&file)),
            _ => {}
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

/// [`move_kept_files`] on the thread of `saver`
pub fn move_kept_files_later(dir: &Path, from: &[u8; 6], to: &[u8; 6], saver: &Arc<Saver>) {
    let descriptors = (0..INSTANCES_MAX).map(|i| [from, to].map(|a| descriptor_file(dir, a, i)));
    for [old, new] in descriptors.chain([[from, to].map(|a| reports_file(dir, a))]) {
        if let Ok(data) = read(&old) {
            saver.rename(&old, &new, data, |path, data| log_kept(saver::replace(path, data)));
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

/// HID services of one device whose files are looked at
const INSTANCES_MAX: usize = 16;

/// At most this many kept reports are read (real devices have a few)
const KEPT_REPORTS_MAX: usize = 64;

fn parse_reports(text: &str) -> Vec<KeptReport> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_ascii_whitespace();
            let r = KeptReport {
                instance: f.next()?.parse().ok().filter(|i| *i < INSTANCES_MAX)?,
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
    read(file).ok()
}

/// The file's content if it is small enough
fn read(file: &Path) -> std::io::Result<Vec<u8>> {
    saver::read(file, |file| {
        if std::fs::metadata(file)?.len() > DESCRIPTOR_FILE_MAX {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        std::fs::read(file)
    })
}

fn log_kept(written: std::io::Result<()>) -> Result<(), ()> {
    written.map_err(
        |e| tracing::debug!(target: LOG_TARGET, "hid: a report descriptor or the report handles were not kept ({})", e.kind()),
    )
}

/// Keeps a device's report descriptor in `dir`, which is made if needed
pub fn write_descriptor(dir: &Path, addr: &[u8; 6], instance: usize, descriptor: &[u8]) -> std::io::Result<()> {
    saver::write(&descriptor_file(dir, addr, instance), descriptor, saver::replace)
}

/// [`write_descriptor`] on the thread of `saver` (None: here); a failure is
/// logged
pub fn save_descriptor(dir: &Path, addr: &[u8; 6], instance: usize, descriptor: &[u8], saver: Option<&Arc<Saver>>) {
    let file = descriptor_file(dir, addr, instance);
    saver::save(saver, &file, descriptor.to_vec(), |file, data| log_kept(saver::replace(file, data)));
}

/// The report handles kept of a device in `dir`; empty when none are
pub fn read_reports(dir: &Path, addr: &[u8; 6]) -> Vec<KeptReport> {
    let text = read(&reports_file(dir, addr)).ok().and_then(|bytes| String::from_utf8(bytes).ok());
    text.map(|t| parse_reports(&t)).unwrap_or_default()
}

/// Keeps a device's report handles in `dir`, which is made if needed
pub fn write_reports(dir: &Path, addr: &[u8; 6], reports: &[KeptReport]) -> std::io::Result<()> {
    saver::write(&reports_file(dir, addr), format_reports(reports).as_bytes(), saver::replace)
}

/// [`write_reports`] on the thread of `saver` (None: here); a failure is
/// logged
pub fn save_reports(dir: &Path, addr: &[u8; 6], reports: &[KeptReport], saver: Option<&Arc<Saver>>) {
    let data = format_reports(reports).into_bytes();
    saver::save(saver, &reports_file(dir, addr), data, |file, data| log_kept(saver::replace(file, data)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saver::busy_disk::BusyDisk;

    #[test]
    fn a_change_waits_for_no_disk_and_is_read_at_once() {
        let dir = std::env::temp_dir().join(format!("kikulink-hid-saver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (listed, identity) = ([1; 6], [2; 6]);
        let reports = [KeptReport { instance: 1, value_handle: 20, id: 1, kind: 1 }];
        let saver = Arc::new(Saver::start().unwrap());
        let kept = |addr| {
            let descriptor = |i| read_descriptor(&descriptor_file(&dir, addr, i));
            (descriptor(0), descriptor(1), read_reports(&dir, addr))
        };
        let (all, none) = ((Some(vec![5, 1]), Some(vec![6]), reports.to_vec()), (None, None, Vec::new()));
        let busy = BusyDisk::new(&saver);
        save_descriptor(&dir, &listed, 0, &[5, 1], Some(&saver));
        save_descriptor(&dir, &listed, 1, &[6], Some(&saver));
        save_reports(&dir, &listed, &reports, Some(&saver));
        assert_eq!((kept(&listed), kept(&identity)), (all.clone(), none.clone()));
        move_kept_files_later(&dir, &listed, &identity, &saver);
        assert_eq!((kept(&listed), kept(&identity)), (none.clone(), all.clone()));
        assert!(!dir.exists());
        drop(busy);
        saver::settle();
        assert_eq!((kept(&listed), kept(&identity)), (none.clone(), all.clone()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        // Back again, from the disk
        move_kept_files_later(&dir, &identity, &listed, &saver);
        saver::settle();
        assert_eq!((kept(&listed), kept(&identity)), (all, none.clone()));
        // Forgotten for good, whatever still waits
        save_descriptor(&dir, &listed, 0, &[7], Some(&saver));
        forget_descriptors(&dir, &listed);
        assert_eq!(kept(&listed), none);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    mod fuzz {
        use proptest::prelude::*;

        use super::*;

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// Any lines; what is taken is written so that it is read the same
            #[test]
            fn any_reports(text in prop_oneof![
                "([0-9]{1,2} [0-9]{1,5} [0-9]{1,3} [0-4]( 1)?\n){0,80}",
                "[ -~é\n]{0,120}",
            ]) {
                let reports = parse_reports(&text);
                prop_assert!(reports.len() <= KEPT_REPORTS_MAX);
                prop_assert_eq!(parse_reports(&format_reports(&reports)), reports);
            }
        }
    }
}
