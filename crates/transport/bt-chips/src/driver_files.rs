//! Where vendors' Windows Bluetooth drivers keep their firmware on this PC,
//! for the loaders that read it from there (Realtek, MediaTek, Qualcomm).
//!
//! A driver package sits in the driver store
//! (System32\DriverStore\FileRepository\<inf>_<arch>_<hash>), and its install
//! may copy files into the Windows folder, System32 or System32\drivers,
//! sometimes under another name. The copies stay after the adapter moved to
//! WinUSB, and those outside the driver store may stay after the package
//! itself was removed (issue #86). Callers check the content themselves.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::inf::{self, Inf};

/// Log target: this module's path in bt-host, where it was before (the
/// core's diagnostics and verbose logging match on bt_host targets)
const LOG_TARGET: &str = "bt_host::driver_files";

/// Reads a driver's file; None: it is not to be used, as if it is too large
/// (`FileTooLarge`). Another error is no answer: the same file may be fine later.
type Read = fn(&Path) -> io::Result<Option<Vec<u8>>>;

static READ: OnceLock<Read> = OnceLock::new();

/// From now on `read` decides which files of the vendors' drivers are used,
/// by their content. For the service: it loads them as SYSTEM, and where
/// they are says little. Any user can make the vendors' folders in
/// %ProgramData% where the driver is not installed, and most packages of the
/// driver store belong to the Users group, who can therefore add files.
pub fn use_only(read: Read) {
    let _ = READ.set(read);
}

/// The content of a driver's file, if it is to be used ([`use_only`])
pub(crate) fn read(path: &Path) -> Option<Vec<u8>> {
    try_read(path).ok().flatten()
}

/// [`read`], for who keeps the answer: an error is not one to keep
pub(crate) fn try_read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    read_with(path, READ.get().copied())
}

/// Files that something was said about in the log: once each, as the screens
/// ask often
struct Told(Mutex<Vec<PathBuf>>);

impl Told {
    const fn new() -> Told {
        Told(Mutex::new(Vec::new()))
    }

    /// The first time for `path`: how many files it is about by now
    fn first(&self, path: &Path) -> Option<usize> {
        let mut told = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if told.iter().any(|p| p == path) {
            return None;
        }
        told.push(path.to_path_buf());
        Some(told.len())
    }

    /// `path` is fine now: said again when it is not
    fn over(&self, path: &Path) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p != path);
    }
}

fn read_with(path: &Path, read: Option<Read>) -> io::Result<Option<Vec<u8>>> {
    let Some(read) = read else { return std::fs::read(path).map(Some) };
    static FAILED: Told = Told::new();
    let data = match read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
            static TOO_LARGE: Told = Told::new();
            if let Some(so_far) = TOO_LARGE.first(path) {
                tracing::warn!(
                    target: LOG_TARGET,
                    "driver files: one not used, as it is too large for a driver's file ({so_far} so far)"
                );
            }
            return Ok(None);
        }
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound
                && let Some(so_far) = FAILED.first(path)
            {
                tracing::warn!(
                    target: LOG_TARGET,
                    "driver files: whether one is to be used cannot be checked now ({}, {:?}; {so_far} so far)",
                    e.kind(),
                    e.raw_os_error()
                );
            }
            return Err(e);
        }
    };
    FAILED.over(path);
    if data.is_none() && path.is_file() {
        static SKIPPED: Told = Told::new();
        if let Some(so_far) = SKIPPED.first(path) {
            tracing::warn!(
                target: LOG_TARGET,
                "driver files: one not used, as no signed driver package lists its content ({so_far} so far)"
            );
        }
    }
    Ok(data)
}

/// The file at `path` for a reader that takes a path only (BTstack's Realtek
/// download): itself, or with [`use_only`] a copy of the content that was
/// checked, in the firmware folder `dir`, where only administrators write. A
/// file in `dir` is the user's own choice, and stays. None: not to be used.
pub fn path_to_read(path: &Path, dir: &Path) -> Option<PathBuf> {
    path_with(path, dir, READ.get().copied())
}

fn path_with(path: &Path, dir: &Path, read: Option<Read>) -> Option<PathBuf> {
    if read.is_none() || path.starts_with(dir) {
        return Some(path.to_path_buf());
    }
    let data = read_with(path, read).ok()??;
    let copy = dir.join("driver-copy").join(path.file_name()?);
    let written = std::fs::create_dir_all(copy.parent()?).and_then(|()| std::fs::write(&copy, data));
    if let Err(e) = written {
        tracing::warn!(target: LOG_TARGET, "driver files: one not used, as it cannot be copied ({})", e.kind());
        return None;
    }
    Some(copy)
}

/// The file names to look for
pub(crate) enum Names<'a> {
    /// These names, whatever their case
    Exact(&'a [String]),
    /// Every file whose lower-case name passes this test
    Matching(&'a dyn Fn(&str) -> bool),
}

/// The driver's files on this PC, newest first: in the driver store's
/// packages whose lower-case folder name passes `package`, and in the
/// Windows folder, System32, System32\drivers and `extra`
pub(crate) fn find(windows: &Path, names: Names, package: &dyn Fn(&str) -> bool, extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let store = windows.join("System32").join("DriverStore").join("FileRepository");
    if let Ok(entries) = std::fs::read_dir(store) {
        for e in entries.flatten() {
            if package(&e.file_name().to_string_lossy().to_ascii_lowercase()) {
                found.extend(in_folder(&e.path(), &names));
            }
        }
    }
    let folders =
        [windows.to_path_buf(), windows.join("System32"), windows.join("System32").join("drivers")].into_iter();
    for folder in folders.chain(extra.iter().cloned()) {
        found.extend(in_folder(&folder, &names));
    }
    found.sort();
    found.dedup();
    let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    found.sort_by_key(|p| std::cmp::Reverse(modified(p)));
    found
}

fn in_folder(folder: &Path, names: &Names) -> Vec<PathBuf> {
    match names {
        Names::Exact(list) => list.iter().filter_map(|n| named(folder, n)).collect(),
        Names::Matching(test) => std::fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| test(&e.file_name().to_string_lossy().to_ascii_lowercase()))
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// The file `name` of `folder`, whatever the case of its name: file systems
/// elsewhere than on Windows may tell the two apart
fn named(folder: &Path, name: &str) -> Option<PathBuf> {
    let path = folder.join(name);
    if path.is_file() {
        return Some(path);
    }
    if cfg!(windows) {
        return None;
    }
    let mut entries = std::fs::read_dir(folder).ok()?.flatten();
    entries
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
        .filter(|p| p.is_file())
}

/// Any package of the driver store (OEM packages name their INF differently)
pub(crate) fn any_package(_: &str) -> bool {
    true
}

/// The file name of a path, for the log (a folder may hold the user's name)
pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The version of the driver store package a driver file sits in, from
/// the `DriverVer=` line of its INF's [Version] section ("26.40.3.69");
/// None for a copy outside the driver store or an INF without one
pub fn package_version(file: &Path) -> Option<String> {
    let package = file.parent()?;
    let store = package.parent()?;
    if !store.file_name().is_some_and(|n| n.eq_ignore_ascii_case("FileRepository")) {
        return None;
    }
    let mut infs: Vec<PathBuf> = std::fs::read_dir(package)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("inf")))
        .collect();
    infs.sort();
    infs.iter().find_map(|p| inf::read(p).ok().and_then(|data| Inf::parse(&inf::text(&data)).driver_ver()))
}

/// The INF file name of the driver store package a driver file sits in
/// ("ibtusb.inf"); None for a copy outside the driver store
pub fn package_inf(file: &Path) -> Option<String> {
    let package = file.parent()?;
    let store = package.parent()?;
    if !store.file_name().is_some_and(|n| n.eq_ignore_ascii_case("FileRepository")) {
        return None;
    }
    let mut infs: Vec<String> = std::fs::read_dir(package)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("inf")))
        .map(|p| file_name(&p))
        .collect();
    infs.sort();
    infs.into_iter().next()
}

/// A firmware file a loader did not take ([`LoadedFirmware::rejected`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    /// Its file name (never a path)
    pub file: String,
    /// It was in the firmware folder (else the vendor's Windows driver)
    pub folder: bool,
    /// Why ("a web page, not firmware")
    pub why: String,
}

impl Rejected {
    /// "x.dat (driver): cut short"
    pub fn line(&self) -> String {
        format!("{} ({}): {}", self.file, if self.folder { "firmware folder" } else { "driver" }, self.why)
    }
}

/// What the last firmware loader read ([`loaded_firmware`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedFirmware {
    /// The files it read from the vendor's Windows driver, in order
    /// ("BT_RAM_CODE_MT7925_1_1_hdr.bin")
    pub driver_files: Vec<String>,
    /// The version of the driver package the first of them came from
    /// ([`package_version`])
    pub driver_version: Option<String>,
    /// It read a file from the firmware folder
    pub folder: bool,
    /// The INF of the driver store package the first driver file came from
    /// ("mtkbtfilterx.inf")
    pub driver_package: Option<String>,
    /// That package's INF lists the adapter's own USB ID
    pub own_package: bool,
    /// The files it read from the firmware folder
    pub folder_files: Vec<String>,
    /// Files it found but did not take, and why
    pub rejected: Vec<Rejected>,
    /// The controller kept running its ROM code: nothing was loaded
    pub rom: bool,
}

impl LoadedFirmware {
    /// One line for reports: "driver BT_RAM_CODE_MT7925_1_1_hdr.bin
    /// (mtkbtfilterx.inf 26.40.3.69, the adapter's own package); skipped:
    /// x.bin (firmware folder): a web page, not firmware". None when the
    /// loader read and skipped nothing.
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.folder_files.is_empty() {
            parts.push(format!("firmware folder {}", self.folder_files.join(", ")));
        } else if self.folder {
            parts.push("firmware folder".to_owned());
        }
        if !self.driver_files.is_empty() {
            let from: Vec<String> = self.driver_package.iter().chain(self.driver_version.iter()).cloned().collect();
            let mut s = format!("driver {}", self.driver_files.join(", "));
            if !from.is_empty() || self.own_package {
                s.push_str(&format!(" ({}", from.join(" ")));
                if self.own_package {
                    s.push_str(if from.is_empty() {
                        "the adapter's own package"
                    } else {
                        ", the adapter's own package"
                    });
                }
                s.push(')');
            }
            parts.push(s);
        }
        if self.rom {
            parts.push("ROM code, nothing loaded".to_owned());
        }
        let mut line = parts.join("; ");
        if !self.rejected.is_empty() {
            let skipped: Vec<String> = self.rejected.iter().map(Rejected::line).collect();
            if !line.is_empty() {
                line.push_str("; ");
            }
            line.push_str(&format!("skipped: {}", skipped.join("; ")));
        }
        (!line.is_empty()).then_some(line)
    }
}

static LOADED: std::sync::Mutex<Option<LoadedFirmware>> = std::sync::Mutex::new(None);

fn update_loaded(f: impl FnOnce(&mut LoadedFirmware)) {
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    f(loaded.get_or_insert_with(LoadedFirmware::default));
}

/// What the firmware loader of the stack started last read, from the
/// vendor's Windows driver or the firmware folder
pub fn loaded_firmware() -> LoadedFirmware {
    LOADED.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Forgets what an earlier stack's loader read
pub fn reset_loaded() {
    *LOADED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// A loader read `name` from the vendor's Windows driver, at `path` (in a
/// container there, for MediaTek)
pub(crate) fn note_driver_file(name: &str, path: &Path) {
    note_driver_file_of(name, path, false);
}

/// [`note_driver_file`]; `own`: the package's INF lists the adapter's USB ID
pub(crate) fn note_driver_file_of(name: &str, path: &Path, own: bool) {
    let version = package_version(path);
    tracing::debug!(target: LOG_TARGET, "firmware: {name} from the driver, package version {version:?}");
    update_loaded(|l| {
        if !l.driver_files.iter().any(|f| f.eq_ignore_ascii_case(name)) {
            l.driver_files.push(name.to_owned());
        }
        if l.driver_version.is_none() && l.driver_package.is_none() {
            l.driver_version = version;
            l.driver_package = package_inf(path);
            l.own_package = own;
        }
    });
}

/// A loader read `name` from the firmware folder
pub(crate) fn note_folder_file_named(name: &str) {
    update_loaded(|l| {
        l.folder = true;
        if !l.folder_files.iter().any(|f| f.eq_ignore_ascii_case(name)) {
            l.folder_files.push(name.to_owned());
        }
    });
}

/// A loader did not take a file it found (once per file and reason)
pub(crate) fn note_rejected(rejected: Rejected) {
    update_loaded(|l| {
        if !l.rejected.contains(&rejected) {
            l.rejected.push(rejected);
        }
    });
}

/// The controller kept its ROM code
pub fn note_rom() {
    update_loaded(|l| l.rom = true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_the_windows_folders_and_extra_folders_are_searched() {
        let windows = std::env::temp_dir().join(format!("bc-driver-files-{}", std::process::id()));
        let package = windows.join("System32").join("DriverStore").join("FileRepository").join("vendor.inf_amd64_1");
        let other = windows.join("System32").join("DriverStore").join("FileRepository").join("other.inf_amd64_2");
        let drivers = windows.join("System32").join("drivers");
        let extra = windows.join("Extra");
        for d in [&package, &other, &drivers, &extra] {
            std::fs::create_dir_all(d).unwrap();
        }
        for p in [
            package.join("fw.dat"),
            other.join("fw.dat"),
            windows.join("fw"),
            drivers.join("fw.dat"),
            extra.join("FW.DAT"),
        ] {
            std::fs::write(p, b"x").unwrap();
        }
        let names = ["fw.dat".to_string(), "fw".to_string()];
        let only_vendor = |n: &str| n.starts_with("vendor.inf");
        let exact = find(&windows, Names::Exact(&names), &only_vendor, std::slice::from_ref(&extra));
        let matching =
            find(&windows, Names::Matching(&|n: &str| n.starts_with("fw")), &any_package, std::slice::from_ref(&extra));
        let _ = std::fs::remove_dir_all(&windows);
        // The other package is left out; the extra folder's file matches
        // whatever its case
        assert_eq!(exact.len(), 4, "{exact:?}");
        assert!(exact.iter().all(|p| !p.starts_with(&other)));
        assert_eq!(matching.len(), 5, "{matching:?}");
    }

    /// What the service's check refuses is not used, wherever it is
    #[test]
    fn a_file_is_used_by_its_content() {
        let base = std::env::temp_dir().join(format!("bc-driver-trust-{}", std::process::id()));
        let (store, dir) = (base.join("FileRepository"), base.join("firmware"));
        for d in [&store, &dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (good, bad, own) = (store.join("good.dat"), store.join("bad.dat"), dir.join("own.dat"));
        std::fs::write(&good, b"signed").unwrap();
        std::fs::write(&bad, b"planted").unwrap();
        std::fs::write(&own, b"the user's").unwrap();
        let only: Read = |p| std::fs::read(p).map(|d| Some(d).filter(|d| d == b"signed"));
        assert_eq!(read_with(&bad, None).unwrap().as_deref(), Some(&b"planted"[..]));
        assert_eq!(read_with(&good, Some(only)).unwrap().as_deref(), Some(&b"signed"[..]));
        assert_eq!(read_with(&bad, Some(only)).unwrap(), None);

        // A reader of paths gets the checked content, not the file
        assert_eq!(path_with(&bad, &dir, None).as_ref(), Some(&bad));
        assert_eq!(path_with(&bad, &dir, Some(only)), None);
        assert_eq!(path_with(&own, &dir, Some(only)).as_ref(), Some(&own));
        let copy = path_with(&good, &dir, Some(only)).unwrap();
        assert!(copy.starts_with(&dir));
        std::fs::write(&good, b"changed after the check").unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"signed");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The screens ask for every file every few seconds
    #[test]
    fn a_file_that_cannot_be_checked_is_said_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tracing::span;
        struct Count(Arc<AtomicUsize>);
        impl tracing::Subscriber for Count {
            fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
                *m.level() <= tracing::Level::WARN
            }
            fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
                span::Id::from_u64(1)
            }
            fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
            fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
            fn event(&self, _: &tracing::Event<'_>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
            fn enter(&self, _: &span::Id) {}
            fn exit(&self, _: &span::Id) {}
        }
        let said = Arc::new(AtomicUsize::new(0));
        static OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
        let check: Read = |p| match p.file_name().and_then(|n| n.to_str()) {
            Some("bad.dat") if OUT.load(Ordering::Relaxed) => Err(io::Error::other("no answer")),
            Some("large.dat") => Err(io::ErrorKind::FileTooLarge.into()),
            _ => Ok(Some(vec![1])),
        };
        let base = std::env::temp_dir().join(format!("bc-driver-said-{}", std::process::id()));
        tracing::subscriber::with_default(Count(said.clone()), || {
            for _ in 0..100 {
                // Another file that is fine does not start it again
                assert!(read_with(&base.join("bad.dat"), Some(check)).is_err());
                assert!(read_with(&base.join("good.dat"), Some(check)).is_ok());
            }
            assert_eq!(said.load(Ordering::Relaxed), 1);
            // Checked after all, then not any more: said again
            OUT.store(false, Ordering::Relaxed);
            assert!(read_with(&base.join("bad.dat"), Some(check)).is_ok());
            OUT.store(true, Ordering::Relaxed);
            for _ in 0..3 {
                assert!(read_with(&base.join("bad.dat"), Some(check)).is_err());
            }
            assert_eq!(said.load(Ordering::Relaxed), 2);
            // Too large is an answer, with its own reason
            for _ in 0..3 {
                assert_eq!(read_with(&base.join("large.dat"), Some(check)).unwrap(), None);
            }
            assert_eq!(said.load(Ordering::Relaxed), 3);
        });
    }

    #[test]
    fn driver_ver_is_read_from_the_version_section() {
        let inf = "; a comment\r\n[Version]\r\nSignature=\"$WINDOWS NT$\"\r\nClass = Bluetooth\r\n\
                   DriverVer = 08/21/2025, 26.40.3.69 ; build\r\n\r\n[Strings]\r\nDriverVer=01/01/2000,1.0\r\n";
        assert_eq!(Inf::parse(inf).driver_ver().as_deref(), Some("26.40.3.69"));
    }

    #[cfg(windows)]
    fn make_sparse(path: &Path) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut fsutil = std::process::Command::new("fsutil");
        let out = fsutil.args(["sparse", "setflag"]).arg(path).creation_flags(CREATE_NO_WINDOW).output();
        assert!(out.unwrap().status.success());
    }

    #[test]
    fn package_version_needs_the_driver_store() {
        let root = std::env::temp_dir().join(format!("bc-driver-ver-{}", std::process::id()));
        let package = root.join("FileRepository").join("vendor.inf_amd64_1");
        let other = root.join("drivers");
        for d in [&package, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let inf = "[Version]\r\nDriverVer=08/21/2025,3.1.0.2\r\n";
        std::fs::write(package.join("vendor.inf"), inf).unwrap();
        std::fs::write(package.join("fw.dat"), b"x").unwrap();
        std::fs::write(other.join("vendor.inf"), inf).unwrap();
        std::fs::write(other.join("fw.dat"), b"x").unwrap();
        let in_store = package_version(&package.join("fw.dat"));
        let outside = package_version(&other.join("fw.dat"));
        // One that anyone added, before the package's own by name: 8 GB,
        // which NTFS and others keep without writing them
        let huge = package.join("a.inf");
        let file = std::fs::File::create(&huge).unwrap();
        #[cfg(windows)]
        make_sparse(&huge);
        file.set_len(8 << 30).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(package_version(&package.join("fw.dat")).as_deref(), Some("3.1.0.2"));
        let index = crate::driver_package::Index::of_folders(std::slice::from_ref(&package));
        assert_eq!(index.unread.iter().map(|u| u.inf.as_str()).collect::<Vec<_>>(), ["a.inf"]);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
        file.set_len(inf::MAX_FILE).unwrap();
        assert_eq!(inf::read(&huge).unwrap().len() as u64, inf::MAX_FILE);
        file.set_len(inf::MAX_FILE + 1).unwrap();
        assert_eq!(inf::read(&huge).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        drop(file);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(in_store.as_deref(), Some("3.1.0.2"));
        assert_eq!(outside, None);
    }
}
