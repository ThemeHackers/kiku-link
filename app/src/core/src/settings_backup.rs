//! Settings > Backup: a backup of the settings folder in one .zip, its
//! restore (Discussion #834).
//!
//! What a backup holds (paths as in kikulink_core::paths):
//!
//! - [`MANIFEST`]: the format, the version that made it, when
//! - the top-level settings files ([`TOP_FILES`])
//! - `devices/`: the saved devices, without the keyboards and mice (their
//!   list needs a confirmation of its own when it changes)
//! - `firmware/`: the adapters' firmware files
//! - `pairing/`, only when asked for: the pairing keys as they are on disk,
//!   still encrypted for this Windows user (win_sys::dpapi), so the backup
//!   restores them for that user only. A key file that is not encrypted
//!   stays out. The helpers' files (Windows' own keys, the keys for the
//!   driver helper) and caches stay out too.
//!
//! Never: logs, captures, adapter driver records, the window's own state,
//! or plain-text API keys (`lm_studio_api_key` is cleared on export).
//!
//! Restoring changes files the running core holds, so it
//! run after it stopped: [`schedule`] keeps the change, the core quits
//! (streaming stops, the adapter is released), resident.rs applies it
//! ([`apply`]) and starts the core again ([`start_again`]); the window
//! reconnects by itself. A restore keeps the pairings it has none of and
//! the firmware files it does not replace.
//!
//! The log names counts only: no paths (they hold the user name), no
//! addresses, never a key.

use std::path::Path;
use std::sync::Mutex;

use ipc::{BackupInfo, ErrorInfo, Msg};
use kikulink_core::settings::{SCHEMA_VERSION, Settings};
use serde::{Deserialize, Serialize};

use crate::zip::ZipWriter;

/// The backup's own description, first in the archive
pub const MANIFEST: &str = "kikulink-backup.json";
/// The layout this version writes and reads
pub const FORMAT: u32 = 1;

/// The core started by [`start_again`] waits for the one before it to exit
pub const RESTARTED_ARG: &str = "--restarted";

/// The settings files at the top of the folder
pub const TOP_FILES: &[&str] = &[
    "settings.json",
    "profiles.json",
    "eq_presets.json",
    "auracast_mix.json",
    "auracast_last.json",
    "auracast_volumes.json",
    "tws_mix.json",
    "measure_signal.txt",
];

/// The folders whose files go in (not their sub folders)
const DEVICES: &str = "devices";
const FIRMWARE: &str = "firmware";
const PAIRING: &str = "pairing";

/// Files of the pairing folder that are not the user's pairings: the
/// helpers' inputs, what is there only for a moment, caches
const PAIRING_LEFT_OUT: &[&str] = &[
    "keys_for_windows.json",
    "replaced_windows_keys.json",
    "repair_backup.txt",
    "link_keys_refused.txt",
    "le_gatt_cache.txt",
];

/// The largest file that goes in, and the most a backup may unpack to
const MAX_FILE: u64 = 64 << 20;
const MAX_TOTAL: u64 = 512 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Manifest {
    format: u32,
    app_version: String,
    schema_version: u32,
    created: String,
    pairings: bool,
}

/// A file name the backup may hold: letters, digits, `.`, `_`, `-`, not
/// starting or ending with a dot, and not a Windows reserved device name.
fn plain_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 128
        || name.starts_with('.')
        || name.ends_with('.')
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("");
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    !reserved
}

/// A keyboard's or mouse's file in devices/
fn is_hid(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("hid_")
}

/// A pairing file that holds keys: encrypted on disk, or left out
fn is_secret(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("link_keys")
        || n.starts_with("le_audio_bonds")
        || ["le_audio_csip.txt", "windows_le_keys.txt", "auracast_code.bin", "pc_link_keys.txt"].contains(&n.as_str())
}

/// A file of the pairing folder that a backup carries
fn pairing_kept(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !PAIRING_LEFT_OUT.contains(&n.as_str()) && !n.ends_with(".undecryptable") && !n.ends_with(".tmp")
}

/// Where an entry of the archive goes, or None for one a backup never
/// holds
fn place(entry: &str) -> Option<(&'static str, &str)> {
    match entry.split_once('/') {
        None => TOP_FILES.contains(&entry).then_some(("", entry)),
        Some((dir, name)) if plain_name(name) => match dir {
            DEVICES if !is_hid(name) => Some((DEVICES, name)),
            FIRMWARE => Some((FIRMWARE, name)),
            PAIRING if pairing_kept(name) => Some((PAIRING, name)),
            _ => None,
        },
        Some(_) => None,
    }
}

fn local_now() -> time::OffsetDateTime {
    time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc())
}

/// The plain files directly in `dir`, by name
fn files_in(dir: &Path) -> Vec<(String, std::path::PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(String, std::path::PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().to_str().map(|n| (n.to_owned(), e.path())))
        .collect();
    files.sort();
    files
}

fn err(code: &str, key: &str, detail: Option<String>) -> ErrorInfo {
    ErrorInfo { code: code.into(), message: Msg { key: key.into(), args: detail.into_iter().collect() } }
}

fn failed(e: impl std::fmt::Display) -> ErrorInfo {
    err("settings.backup_failed", "error.backup_failed", Some(e.to_string()))
}

fn invalid() -> ErrorInfo {
    err("settings.backup_invalid", "error.backup_invalid", None)
}

/// Writes a backup of the folder `config` to `dest`
pub fn create(config: &Path, dest: &Path, pairings: bool) -> Result<BackupInfo, ErrorInfo> {
    let t = local_now();
    let manifest = Manifest {
        format: FORMAT,
        app_version: kikulink_core::update::current_version().into(),
        schema_version: SCHEMA_VERSION,
        created: format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute()),
        pairings,
    };
    let mut zip = ZipWriter::new((t.year() as u16, u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second()));
    zip.add(MANIFEST, &serde_json::to_vec_pretty(&manifest).map_err(failed)?);
    // A running stack may still hold a new pairing back from the disk
    bt_store::saver::settle();
    let mut sources: Vec<(String, std::path::PathBuf)> = Vec::new();
    for name in TOP_FILES {
        let p = config.join(name);
        if p.is_file() {
            sources.push(((*name).to_owned(), p));
        }
    }
    let mut dirs = vec![DEVICES, FIRMWARE];
    if pairings {
        dirs.push(PAIRING);
    }
    for dir in dirs {
        for (name, p) in files_in(&config.join(dir)) {
            let entry = format!("{dir}/{name}");
            if place(&entry).is_some() {
                sources.push((entry, p));
            }
        }
    }
    let (mut firmware, mut saved_pairings, mut left_out) = (0u32, 0u32, 0u32);
    for (entry, p) in sources {
        if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > MAX_FILE {
            left_out += 1;
            continue;
        }
        let mut data = std::fs::read(&p).map_err(failed)?;
        // Never export KikuLink's Local AI API key in plain text inside a
        // shareable backup archive; clearing to "" keeps restore valid.
        if entry == "settings.json"
            && let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&data)
            && let Some(obj) = value.as_object_mut()
            && obj.get("lm_studio_api_key").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty())
        {
            obj.insert("lm_studio_api_key".into(), serde_json::Value::String(String::new()));
            data = serde_json::to_vec_pretty(&value).map_err(failed)?;
        }
        if let Some(name) = entry.strip_prefix("pairing/")
            && is_secret(name)
            && !data.is_empty()
            && !crate::system::dpapi::is_encrypted(&data)
        {
            // An older plain-text file: reading it encrypts it on disk. A
            // running stack may write a newer one, which must stay.
            data = bt_store::saver::alone(&p, || {
                let _ = crate::system::dpapi::read_secret(&p);
                std::fs::read(&p).unwrap_or_default()
            });
            if !crate::system::dpapi::is_encrypted(&data) {
                left_out += 1;
                continue;
            }
        }
        if entry.starts_with("firmware/") {
            firmware += 1;
        } else if entry.starts_with("pairing/") {
            saved_pairings += 1;
        }
        zip.add(&entry, &data);
    }
    let files = (zip.len() - 1) as u32;
    let pairings = pairings && saved_pairings > 0;
    let bytes = zip.finish();
    std::fs::write(dest, &bytes).map_err(failed)?;
    tracing::info!(
        "settings backup written: {files} files ({firmware} firmware), pairings {pairings}, {left_out} left out, {} bytes",
        bytes.len()
    );
    Ok(BackupInfo { app_version: manifest.app_version, created: manifest.created, files, firmware, pairings })
}

/// A backup read and checked, ready to be applied
#[derive(Debug, Clone)]
pub struct Restore {
    pub info: BackupInfo,
    /// (folder or "", name, contents)
    files: Vec<(&'static str, String, Vec<u8>)>,
    /// Start with Windows, as the restored settings have it
    pub start_with_windows: bool,
    pub start_minimized: bool,
}

/// Reads the backup at `path` and checks it
pub fn inspect(path: &Path) -> Result<Restore, ErrorInfo> {
    if win_sys::service_files::is_reparse_point(path).unwrap_or(true) {
        return Err(invalid());
    }
    let meta = std::fs::metadata(path).map_err(|_| invalid())?;
    if meta.len() > MAX_TOTAL {
        return Err(invalid());
    }
    let data = std::fs::read(path).map_err(|_| invalid())?;
    read(&data)
}

/// [`inspect`] of an archive in memory
pub fn read(data: &[u8]) -> Result<Restore, ErrorInfo> {
    let entries = crate::zip::read_within(data, MAX_TOTAL).ok_or_else(invalid)?;
    let manifest = entries
        .iter()
        .find(|(n, _)| n == MANIFEST)
        .and_then(|(_, d)| serde_json::from_slice::<serde_json::Value>(d).ok())
        .ok_or_else(invalid)?;
    // A newer layout or newer settings: this version cannot know them
    let newer = || err("settings.backup_newer", "error.backup_newer", None);
    let format = manifest.get("format").and_then(serde_json::Value::as_u64).ok_or_else(invalid)?;
    if format > u64::from(FORMAT) {
        return Err(newer());
    }
    let manifest: Manifest = serde_json::from_value(manifest).map_err(|_| invalid())?;
    if format != u64::from(FORMAT) {
        return Err(invalid());
    }
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(newer());
    }
    let mut files = Vec::new();
    let mut settings: Option<Settings> = None;
    let mut ignored = 0;
    for (name, mut content) in entries {
        if name == MANIFEST {
            continue;
        }
        if content.len() as u64 > MAX_FILE {
            return Err(invalid());
        }
        let Some((dir, file)) = place(&name) else {
            ignored += 1;
            continue;
        };
        // A backup whose manifest says it has no pairings must carry none:
        // refusing it keeps a crafted archive from overwriting pairing keys
        if dir == PAIRING && !manifest.pairings {
            return Err(invalid());
        }
        if dir == PAIRING && is_secret(file) && !crate::system::dpapi::is_encrypted(&content) {
            return Err(invalid());
        }
        if dir.is_empty() && file.ends_with(".json") {
            let mut value: serde_json::Value = serde_json::from_slice(&content).map_err(|_| invalid())?;
            if file == "settings.json" {
                let s: Settings = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
                if s.schema_version > SCHEMA_VERSION {
                    return Err(newer());
                }
                // The session that ran when the backup was made is not
                // connected again after the restore
                if let Some(o) = value.as_object_mut() {
                    o.insert("resume_session".into(), serde_json::Value::Bool(false));
                }
                content = serde_json::to_vec_pretty(&value).map_err(|_| invalid())?;
                settings = Some(s);
            }
        }
        let file = file.to_owned();
        files.push((dir, file, content));
    }
    let Some(settings) = settings else { return Err(invalid()) };
    if ignored > 0 {
        tracing::info!("settings backup: {ignored} unknown files ignored");
    }
    let pairings = manifest.pairings && files.iter().any(|(d, _, _)| *d == PAIRING);
    let info = BackupInfo {
        app_version: manifest.app_version,
        created: manifest.created,
        files: files.len() as u32,
        firmware: files.iter().filter(|(d, _, _)| *d == FIRMWARE).count() as u32,
        pairings,
    };
    Ok(Restore {
        info,
        files,
        start_with_windows: settings.start_with_windows,
        start_minimized: settings.start_minimized,
    })
}

/// What runs once the core has stopped
#[derive(Debug, Clone)]
pub enum Change {
    Restore(Box<Restore>),
}

static PENDING: Mutex<Option<Change>> = Mutex::new(None);

/// Keeps `change` for the core's exit (the last one asked for wins)
pub fn schedule(change: Change) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(change);
}

/// The change kept for the exit, once
pub fn take() -> Option<Change> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Removes a file; a missing one counts as removed
fn remove(p: &Path, failures: &mut u32) {
    match std::fs::remove_file(p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => *failures += 1,
    }
}

/// Applies `change` to the folder `config` (the core has stopped) ->
/// files written and files that failed
pub fn apply(config: &Path, change: &Change) -> (u32, u32) {
    // A stack that stopped waits only so long for a busy disk. What it could
    // not save by then must not be written over the files made here.
    bt_store::saver::settle();
    let mut failures = 0;
    let mut written = 0;
    for name in TOP_FILES {
        remove(&config.join(name), &mut failures);
    }
    let Change::Restore(r) = change;
    for (name, p) in files_in(&config.join(DEVICES)) {
        if !is_hid(&name) {
            remove(&p, &mut failures);
        }
    }
    // Pairings that are not in the backup stay as they are
    if r.info.pairings {
        for (name, p) in files_in(&config.join(PAIRING)) {
            if pairing_kept(&name) {
                remove(&p, &mut failures);
            }
        }
    }
    for (dir, name, content) in &r.files {
        let folder = if dir.is_empty() { config.to_path_buf() } else { config.join(dir) };
        let ok = std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(folder.join(name), content));
        if ok.is_ok() {
            written += 1;
        } else {
            failures += 1;
        }
    }
    tracing::info!(
        "settings restored: {written} files ({} firmware), pairings {}, {failures} failed",
        r.info.firmware,
        r.info.pairings
    );
    (written, failures)
}

/// Starts the core again (`--background`: the window is open already, and
/// reconnects); the new core waits for this one to exit
pub fn start_again() {
    let started = std::env::current_exe().and_then(|exe| {
        let mut cmd = std::process::Command::new(exe);
        crate::system::detach(&mut cmd);
        cmd.args(["--background", RESTARTED_ARG]);
        #[cfg(not(windows))]
        cmd.args(crate::start::adapter_args(std::env::args()));
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    });
    match started {
        Ok(_) => tracing::info!("starting again after the settings changed"),
        Err(e) => tracing::error!("cannot start again after the settings changed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use kikulink_core::paths;

    use super::*;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(name: &str) -> TempDir {
            let d = std::env::temp_dir().join(format!("kikulink-backup-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            TempDir(d)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn w(p: std::path::PathBuf, data: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    fn encrypted(text: &str) -> Vec<u8> {
        [&crate::system::dpapi::MAGIC[..], text.as_bytes()].concat()
    }

    /// A folder as a user's looks
    fn folder(c: &Path) {
        w(paths::settings_file(c), br#"{"schema_version": 10, "language": "de", "resume_session": true}"#);
        w(paths::profiles_file(c), b"[]");
        w(paths::tws_mix_file(c), b"{}");
        w(paths::devices_file(c), b"00:A2:D0:00:00:02|WH\n");
        w(paths::device_codecs_file(c), b"{}");
        w(paths::devices_dir(c).join("hid_devices.txt"), b"keyboard");
        w(paths::link_keys_file(c), &encrypted("keys"));
        w(paths::le_bonds_file(c), &encrypted("bonds"));
        w(paths::pairing_dir(c).join("link_keys_00A2D0000001.txt"), &encrypted("adapter keys"));
        w(paths::replaced_windows_keys_file(c), b"windows' own");
        w(paths::keys_for_windows_file(c), b"plain");
        w(paths::firmware_dir(c).join("rtl8761bu_fw.bin"), b"fw");
        w(paths::firmware_dir(c).join("rtl8761bu_config.bin"), b"cfg");
        w(paths::driver_record_file(c, "USB\\VID_0BDA&PID_A729\\1"), b"{}");
        w(paths::core_log_file(c, "2026-12-12"), b"log");
        w(c.join("ui-state.json"), b"{}");
    }

    fn names(zip: &[u8]) -> Vec<String> {
        let mut n: Vec<String> = crate::zip::read_all(zip).unwrap().into_iter().map(|(n, _)| n).collect();
        n.sort();
        n
    }

    #[test]
    fn the_top_files_are_the_layouts() {
        let c = Path::new(r"C:\cfg");
        for p in [
            paths::settings_file(c),
            paths::profiles_file(c),
            paths::eq_presets_file(c),
            paths::auracast_mix_file(c),
            paths::auracast_last_file(c),
            paths::tws_mix_file(c),
            paths::measure_signal_file(c),
        ] {
            let name = p.file_name().unwrap().to_str().unwrap();
            assert!(TOP_FILES.contains(&name), "{name}");
        }
    }

    #[test]
    fn a_backup_holds_the_settings_devices_and_firmware_and_pairings_only_when_asked() {
        let t = TempDir::new("create");
        let c = t.0.join("cfg");
        folder(&c);
        let dest = t.0.join("backup.zip");
        let info = create(&c, &dest, false).unwrap();
        assert_eq!((info.files, info.firmware, info.pairings), (7, 2, false));
        assert_eq!(
            names(&std::fs::read(&dest).unwrap()),
            [
                "devices/device_codecs.json",
                "devices/devices.txt",
                "firmware/rtl8761bu_config.bin",
                "firmware/rtl8761bu_fw.bin",
                MANIFEST,
                "profiles.json",
                "settings.json",
                "tws_mix.json"
            ]
        );
        let info = create(&c, &dest, true).unwrap();
        assert_eq!((info.files, info.pairings), (10, true));
        let n = names(&std::fs::read(&dest).unwrap());
        assert!(n.contains(&"pairing/link_keys.txt".to_owned()));
        assert!(n.contains(&"pairing/le_audio_bonds.tlv".to_owned()));
        assert!(n.contains(&"pairing/link_keys_00A2D0000001.txt".to_owned()));
        // Never the helpers' files, keyboards, logs, driver records or the
        // window's state
        assert!(!n.iter().any(|n| n.contains("windows") || n.contains("hid") || n.contains("log")));
        assert!(!n.iter().any(|n| n.starts_with("adapters/") || n == "ui-state.json"));
    }

    #[test]
    fn a_backup_round_trips_through_restore() {
        crate::os::install();
        let t = TempDir::new("round");
        let c = t.0.join("cfg");
        folder(&c);
        let dest = t.0.join("backup.zip");
        create(&c, &dest, true).unwrap();
        // Changed after the backup
        w(paths::settings_file(&c), br#"{"schema_version": 10, "language": "fr", "start_with_windows": true}"#);
        w(paths::devices_file(&c), b"other\n");
        w(paths::le_devices_file(&c), b"added later\n");
        w(paths::link_keys_file(&c), &encrypted("new keys"));
        w(paths::firmware_dir(&c).join("rtl8761bu_fw.bin"), b"newer fw");
        w(paths::firmware_dir(&c).join("other_fw.bin"), b"other");
        let r = inspect(&dest).unwrap();
        assert_eq!((r.info.files, r.info.firmware, r.info.pairings), (10, 2, true));
        assert_eq!(r.info.app_version, kikulink_core::update::current_version());
        assert!(!r.start_with_windows);
        let (written, failed) = apply(&c, &Change::Restore(Box::new(r)));
        assert_eq!((written, failed), (10, 0));
        let s: serde_json::Value = serde_json::from_slice(&std::fs::read(paths::settings_file(&c)).unwrap()).unwrap();
        assert_eq!(s["language"], "de");
        // The session of then is not connected again
        assert_eq!(s["resume_session"], false);
        assert_eq!(std::fs::read(paths::devices_file(&c)).unwrap(), b"00:A2:D0:00:00:02|WH\n");
        assert!(!paths::le_devices_file(&c).exists());
        assert_eq!(std::fs::read(paths::link_keys_file(&c)).unwrap(), encrypted("keys"));
        assert_eq!(std::fs::read(paths::firmware_dir(&c).join("rtl8761bu_fw.bin")).unwrap(), b"fw");
        // What the backup does not replace stays
        assert!(paths::firmware_dir(&c).join("other_fw.bin").is_file());
        assert!(paths::devices_dir(&c).join("hid_devices.txt").is_file());
        assert!(paths::replaced_windows_keys_file(&c).is_file());
        assert!(paths::core_log_file(&c, "2026-12-12").is_file());
    }

    #[test]
    fn a_restore_without_pairings_keeps_the_ones_there() {
        crate::os::install();
        let t = TempDir::new("nopair");
        let c = t.0.join("cfg");
        folder(&c);
        let dest = t.0.join("backup.zip");
        create(&c, &dest, false).unwrap();
        w(paths::link_keys_file(&c), &encrypted("new keys"));
        let r = inspect(&dest).unwrap();
        assert!(!r.info.pairings);
        apply(&c, &Change::Restore(Box::new(r)));
        assert_eq!(std::fs::read(paths::link_keys_file(&c)).unwrap(), encrypted("new keys"));
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = ZipWriter::new((2026, 12, 12, 10, 0, 0));
        for (n, d) in files {
            z.add(n, d);
        }
        z.finish()
    }

    fn manifest(format: u32, schema: u32) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "format": format, "app_version": "9.9.9", "schema_version": schema,
            "created": "2026-12-12 10:00", "pairings": false
        }))
        .unwrap()
    }

    #[test]
    fn a_broken_or_foreign_archive_is_refused() {
        crate::os::install();
        let code = |d: &[u8]| read(d).unwrap_err().code;
        assert_eq!(code(b"not a zip"), "settings.backup_invalid");
        // A diagnostic bundle, or any other zip: no manifest
        assert_eq!(code(&archive(&[("settings.json", b"{}")])), "settings.backup_invalid");
        // No settings
        assert_eq!(code(&archive(&[(MANIFEST, &manifest(1, 10))])), "settings.backup_invalid");
        // Settings that are not JSON
        assert_eq!(code(&archive(&[(MANIFEST, &manifest(1, 10)), ("settings.json", b"{")])), "settings.backup_invalid");
        // A key file that is not encrypted
        assert_eq!(
            code(&archive(&[
                (MANIFEST, &manifest(1, 10)),
                ("settings.json", b"{}"),
                ("pairing/link_keys.txt", b"plain")
            ])),
            "settings.backup_invalid"
        );
        assert_eq!(
            code(&archive(&[
                (MANIFEST, &manifest(1, 10)),
                ("settings.json", b"{}"),
                ("pairing/pc_link_keys.txt", b"plain")
            ])),
            "settings.backup_invalid"
        );
        // A damaged archive: one byte of a file changed (CRC)
        let mut z = archive(&[(MANIFEST, &manifest(1, 10)), ("settings.json", b"{}")]);
        let at = z.windows(2).position(|w| w == b"{}").unwrap();
        z[at] = b'[';
        assert_eq!(code(&z), "settings.backup_invalid");
    }

    #[test]
    fn a_backup_of_a_newer_version_is_refused() {
        crate::os::install();
        let code = |d: &[u8]| read(d).unwrap_err().code;
        assert_eq!(code(&archive(&[(MANIFEST, &manifest(2, 10)), ("settings.json", b"{}")])), "settings.backup_newer");
        let newer = SCHEMA_VERSION + 1;
        assert_eq!(
            code(&archive(&[(MANIFEST, &manifest(1, newer)), ("settings.json", b"{}")])),
            "settings.backup_newer"
        );
        // An older one is fine: the core migrates it at its start
        let r = read(&archive(&[(MANIFEST, &manifest(1, 3)), ("settings.json", br#"{"schema_version": 3}"#)])).unwrap();
        assert_eq!(r.info.files, 1);
    }

    #[test]
    fn entries_outside_the_layout_are_never_written() {
        crate::os::install();
        let r = read(&archive(&[
            (MANIFEST, &manifest(1, 10)),
            ("settings.json", b"{}"),
            ("../evil.txt", b"x"),
            ("devices/../../evil.txt", b"x"),
            ("firmware/sub/fw.bin", b"x"),
            ("devices/hid_devices.txt", b"keyboard"),
            ("pairing/replaced_windows_keys.json", b"x"),
            ("adapters/adapter_caps.json", b"{}"),
            ("C:/evil.txt", b"x"),
            ("firmware/ok_fw.bin", b"fw"),
        ]))
        .unwrap();
        let mut kept: Vec<String> = r.files.iter().map(|(d, n, _)| format!("{d}/{n}")).collect();
        kept.sort();
        assert_eq!(kept, ["/settings.json", "firmware/ok_fw.bin"]);
    }

    #[test]
    fn a_backup_without_pairings_cannot_write_pairing_files() {
        let manifest_with = |pairings: bool| {
            serde_json::to_vec(&serde_json::json!({
                "format": 1, "app_version": "9.9.9", "schema_version": 10,
                "created": "2026-12-12 10:00", "pairings": pairings
            }))
            .unwrap()
        };
        let zipped = |m: &[u8]| {
            archive(&[
                (MANIFEST, m),
                ("settings.json", br#"{"schema_version": 10}"#),
                ("pairing/link_keys.txt", &encrypted("keys")),
            ])
        };
        // The manifest says no pairings, but the archive carries one: refused
        assert_eq!(read(&zipped(&manifest_with(false))).unwrap_err().code, "settings.backup_invalid");
        // The same archive whose manifest allows pairings is accepted
        let r = read(&zipped(&manifest_with(true))).unwrap();
        assert!(r.info.pairings);
        assert_eq!(r.files.len(), 2);
    }

    #[test]
    fn a_change_is_taken_once() {
        schedule(Change::Restore(Box::new(Restore {
            info: BackupInfo {
                app_version: "test".into(),
                created: "now".into(),
                files: 0,
                firmware: 0,
                pairings: false,
            },
            files: Vec::new(),
            start_with_windows: false,
            start_minimized: false,
        })));
        assert!(matches!(take(), Some(Change::Restore(_))));
        assert!(take().is_none());
    }

    #[test]
    fn lm_studio_api_key_is_stripped_from_backups() {
        let t = TempDir::new("apikey");
        let c = t.0.join("cfg");
        folder(&c);
        w(
            paths::settings_file(&c),
            br#"{"schema_version": 10, "language": "th", "lm_studio_api_key": "sk-secret-token"}"#,
        );
        let dest = t.0.join("backup.zip");
        create(&c, &dest, false).unwrap();
        let r = inspect(&dest).unwrap();
        let (_, _, data) = r.files.iter().find(|(d, n, _)| d.is_empty() && n == "settings.json").unwrap();
        let exported: serde_json::Value = serde_json::from_slice(data).unwrap();
        assert_eq!(exported["language"], "th");
        assert_eq!(exported["lm_studio_api_key"], "");
    }
}
