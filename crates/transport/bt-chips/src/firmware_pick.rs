//! Which firmware file a chip loader takes, checked before it is used
//!
//! Every loader asks for its files by name (crate::bringup::FileReader).
//! The order, the same for every vendor:
//!
//! 1. the firmware folder, then its vendor subfolder ("mediatek\"): the
//!    user's own file is the explicit choice
//! 2. the vendor's Windows driver: first the driver store packages whose INF
//!    lists the adapter's own USB ID (crate::driver_package: the right file
//!    and version for this ID), then the name search across the driver store
//!    and the Windows folders (crate::driver_files, newest first)
//!
//! 3. on Linux, the system's own firmware folder ([`SYSTEM_FOLDER`]), where
//!    distributions put the linux-firmware package: the same names, in the
//!    same vendor subfolders ([`Source::sub`]), some compressed
//!    (crate::compressed)
//!
//! Each candidate is checked with the loader's own check ([`Source::check`],
//! the structure its parser reads) and with [`plain_check`] (empty files,
//! saved web pages). A file that fails is skipped, logged by file name
//! with the reason and kept for the reports
//! (crate::driver_files::LoadedFirmware::rejected), and the next candidate
//! is tried: a broken file in the folder no longer hides the driver's good
//! one.
//!
//! [`preflight`] answers before the adapter starts whether firmware is
//! there and where from, for the Adapters screen; it never waits for the
//! driver store's read.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use crate::chips::ChipVendor;
use crate::compressed;
use crate::driver_files::{self, Rejected, file_name};
use crate::driver_package::Index;

/// Log target: this module's path in bt-host, where it was before (the
/// core's diagnostics and verbose logging match on bt_host targets)
const LOG_TARGET: &str = "bt_host::firmware_pick";

/// A loader's check of a file: Ok, or why it is not what its name says
pub type Check = fn(&str, &[u8]) -> Result<(), &'static str>;

/// What no firmware file of any vendor is: empty, or a web page saved in
/// its place (issue #66: kernel.org's page instead of the file). Each
/// loader's own check follows.
pub fn plain_check(data: &[u8]) -> Result<(), &'static str> {
    if data.is_empty() {
        return Err("an empty file");
    }
    // A UTF-8 or UTF-16 byte order mark, then blanks, then '<'
    let text: &[u8] = data
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .or_else(|| data.strip_prefix(&[0xFF, 0xFE]))
        .or_else(|| data.strip_prefix(&[0xFE, 0xFF]))
        .unwrap_or(data);
    let first = text.iter().copied().find(|b| !b.is_ascii_whitespace() && *b != 0);
    if first == Some(b'<') {
        return Err("a web page, not firmware");
    }
    Ok(())
}

/// [`plain_check`], then the loader's
pub fn full_check(check: Check, name: &str, data: &[u8]) -> Result<(), &'static str> {
    plain_check(data)?;
    check(name, data)
}

/// The firmware files a driver file holds: (name, data)
pub type Entries = Vec<(String, Vec<u8>)>;

/// Where a vendor's loader finds its files and how it checks them
#[derive(Clone, Copy)]
pub struct Source {
    /// The vendor, for log lines ("MediaTek")
    pub vendor: &'static str,
    /// The firmware folder's vendor subfolder, as linux-firmware names it
    pub sub: &'static str,
    pub check: Check,
    /// A driver file (its lower-case name) that may hold firmware
    pub holds: fn(&str) -> bool,
    /// The firmware files a driver file holds: (name, data). A container
    /// (MediaTek's mtkbt*.dat) holds several; a plain file itself, under the
    /// name the loader asks for
    pub entries: fn(&str, &[u8]) -> Entries,
    /// The driver store packages the name search looks in (lower-case
    /// folder name)
    pub packages: fn(&str) -> bool,
    /// Further folders the name search looks in
    pub extra: fn() -> Vec<PathBuf>,
}

/// A plain driver file is the firmware file of its own name
pub fn plain_entries(file: &str, data: &[u8]) -> Entries {
    vec![(file.to_owned(), data.to_vec())]
}

pub fn no_extra() -> Vec<PathBuf> {
    Vec::new()
}

/// Where Linux distributions keep firmware files
const SYSTEM_FOLDER: &str = "/lib/firmware";

/// The system's firmware folder; None: it has none
pub(crate) fn system_folder() -> Option<&'static Path> {
    cfg!(target_os = "linux").then_some(Path::new(SYSTEM_FOLDER))
}

/// Whether the vendors' Windows drivers can be there to take files from.
/// Without them, a missing file goes in the firmware folder.
pub fn has_windows_drivers() -> bool {
    cfg!(windows)
}

/// The chip `name` of Realtek's Windows driver (crate::realtek_btnic) where
/// that driver cannot be there, if crate::realtek_common serves it: that
/// loader runs then, and takes files under other names too. The start and
/// [`preflight`] both go by this.
pub fn realtek_without_driver(name: &str) -> Option<&'static crate::realtek_common::table::Chip> {
    if has_windows_drivers() { None } else { crate::realtek_common::table::named(name) }
}

/// The compression of a file of the system's folder, by its name ("zst")
fn compression(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?;
    compressed::EXTENSIONS.iter().copied().find(|x| extension == *x)
}

/// The content of a file of the system's folder, decompressed. None: there is
/// no such file. An error: what is wrong with it
fn read_system(path: &Path) -> Option<Result<Vec<u8>, &'static str>> {
    let Some(extension) = compression(path) else { return std::fs::read(path).ok().map(Ok) };
    // Not read as a whole when it is far too large
    let most = compressed::MAX_SIZE as u64 + 1;
    let mut data = Vec::new();
    std::fs::File::open(path).ok()?.take(most).read_to_end(&mut data).ok()?;
    Some(compressed::decompress(extension, &data))
}

/// The file `name` in the system's firmware folder, checked as every other.
/// The file as it is goes before a compressed one of the same folder.
fn pick_system(folder: &Path, src: &Source, name: &str) -> Picked {
    let mut rejected = Vec::new();
    if name.contains(['\\', '/']) {
        return Picked { data: None, rejected };
    }
    let mut names = vec![name.to_owned()];
    names.extend(compressed::EXTENSIONS.iter().map(|x| format!("{name}.{x}")));
    for folder in [folder.join(src.sub), folder.to_path_buf()] {
        for file in &names {
            let Some(read) = read_system(&folder.join(file)) else { continue };
            match read.and_then(|data| full_check(src.check, name, &data).map(|()| data)) {
                Ok(data) => return Picked { data: Some((data, Origin::System)), rejected },
                Err(why) => rejected.push(Rejected { file: file.clone(), folder: false, why: why.to_owned() }),
            }
        }
    }
    Picked { data: None, rejected }
}

/// Where a file was taken from
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Folder,
    /// The system's own firmware folder (Linux)
    System,
    /// The vendor's driver; `own`: its package lists the adapter's USB ID
    Driver {
        path: PathBuf,
        own: bool,
    },
}

/// A file taken, and the files skipped on the way
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub data: Option<(Vec<u8>, Origin)>,
    pub rejected: Vec<Rejected>,
}

/// The driver store package folders whose INF lists `adapter`, Bluetooth
/// ones first, newest first
fn own_package_folders(index: Option<&Index>, adapter: Option<(u16, u16)>) -> Vec<PathBuf> {
    let (Some(index), Some((vid, pid))) = (index, adapter) else { return Vec::new() };
    index.packages(vid, pid).iter().filter_map(|p| p.folder().map(Path::to_path_buf)).collect()
}

/// The driver files of `folders` that `holds` names
fn files_in(folders: &[PathBuf], holds: fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        let mut here: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| holds(&e.file_name().to_string_lossy().to_ascii_lowercase()))
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        here.sort();
        found.extend(here);
    }
    found
}

/// The driver files to look into: the adapter's own packages' first, then
/// the name search's (the count of the first)
fn driver_candidates(
    windows: Option<&Path>,
    index: Option<&Index>,
    adapter: Option<(u16, u16)>,
    src: &Source,
) -> (Vec<PathBuf>, usize) {
    let mut paths = files_in(&own_package_folders(index, adapter), src.holds);
    let own = paths.len();
    if let Some(windows) = windows {
        let holds = src.holds;
        let test = move |n: &str| holds(n);
        for p in driver_files::find(windows, driver_files::Names::Matching(&test), &src.packages, &(src.extra)()) {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }
    (paths, own)
}

/// The file `name` for a loader: the folder's, else the driver's, each
/// checked ([`Source`]). `windows`: %SystemRoot% (None: no driver search);
/// `index`: this PC's driver packages, for the adapter's own ones.
pub fn pick(
    dir: &Path,
    windows: Option<&Path>,
    index: Option<&Index>,
    adapter: Option<(u16, u16)>,
    src: &Source,
    name: &str,
) -> Picked {
    let mut rejected = Vec::new();
    if name.contains(['\\', '/']) {
        return Picked { data: None, rejected };
    }
    for path in [dir.join(name), dir.join(src.sub).join(name)] {
        let Ok(data) = std::fs::read(&path) else { continue };
        match full_check(src.check, name, &data) {
            Ok(()) => return Picked { data: Some((data, Origin::Folder)), rejected },
            Err(why) => rejected.push(Rejected { file: name.to_owned(), folder: true, why: why.to_owned() }),
        }
    }
    let (paths, own) = driver_candidates(windows, index, adapter, src);
    for (i, path) in paths.iter().enumerate() {
        let Some(raw) = driver_files::read(path) else { continue };
        let file = file_name(path);
        let entries = (src.entries)(&file.to_ascii_lowercase(), &raw);
        for (entry, data) in entries.into_iter().filter(|(e, _)| e.eq_ignore_ascii_case(name)) {
            match full_check(src.check, name, &data) {
                Ok(()) => {
                    return Picked {
                        data: Some((data, Origin::Driver { path: path.clone(), own: i < own })),
                        rejected,
                    };
                }
                Err(why) => {
                    // The container's name too when the file was in one
                    let shown =
                        if entry.eq_ignore_ascii_case(&file) { file.clone() } else { format!("{entry} in {file}") };
                    let r = Rejected { file: shown, folder: false, why: why.to_owned() };
                    if !rejected.contains(&r) {
                        rejected.push(r);
                    }
                }
            }
        }
    }
    Picked { data: None, rejected }
}

/// [`pick`], else the file in the `system`'s own firmware folder: all the
/// places a loader looks in
pub(crate) fn pick_anywhere(
    dir: &Path,
    windows: Option<&Path>,
    index: Option<&Index>,
    adapter: Option<(u16, u16)>,
    system: Option<&Path>,
    src: &Source,
    name: &str,
) -> Picked {
    let mut picked = pick(dir, windows, index, adapter, src, name);
    if let Some(folder) = system.filter(|_| picked.data.is_none()) {
        let system = pick_system(folder, src, name);
        picked.data = system.data;
        picked.rejected.extend(system.rejected);
    }
    picked
}

/// [`pick_anywhere`] as a loader's FileReader on this PC: logs what it took and
/// skipped (file names only) and records it (crate::driver_files)
pub fn reader(dir: PathBuf, adapter: Option<(u16, u16)>, src: Source) -> crate::bringup::FileReader {
    Box::new(move |name: &str| {
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
        // Read before the stack started (core waits for it); never waited
        // for here, on the stack's thread
        let index = crate::driver_package::this_pc_if_ready();
        let system = system_folder();
        let picked = pick_anywhere(&dir, windows.as_deref(), index.as_deref(), adapter, system, &src, name);
        for r in &picked.rejected {
            tracing::warn!(target: LOG_TARGET, "{} firmware: skipped {}", src.vendor, r.line());
            driver_files::note_rejected(r.clone());
        }
        let (data, origin) = picked.data?;
        match &origin {
            Origin::Folder => {
                tracing::info!(target: LOG_TARGET, "{} firmware: {name} from the firmware folder, {} bytes", src.vendor, data.len());
                driver_files::note_folder_file_named(name);
            }
            Origin::System => {
                tracing::info!(target: LOG_TARGET, "{} firmware: {name} from the system's firmware folder, {} bytes", src.vendor, data.len());
            }
            Origin::Driver { path, own } => {
                tracing::info!(target: LOG_TARGET,
                    "{} firmware: {name} from the {}Windows driver ({}{}), {} bytes",
                    src.vendor,
                    if *own { "adapter's own " } else { "vendor's " },
                    file_name(path),
                    driver_files::package_inf(path).map(|i| format!(", {i}")).unwrap_or_default(),
                    data.len()
                );
                driver_files::note_driver_file_of(name, path, *own);
            }
        }
        Some(data)
    })
}

// ---------------------------------------------------------------------------
// Before the start
// ---------------------------------------------------------------------------

/// Whether an adapter's firmware is there before it starts, and where from
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Preflight {
    /// A checked firmware file is there
    pub available: bool,
    /// From the firmware folder (else the vendor's driver)
    pub folder: bool,
    /// That folder is the system's own (Linux)
    pub system: bool,
    /// The firmware files found ("BT_RAM_CODE_MT7925_1_1_hdr.bin")
    pub files: Vec<String>,
    /// The driver store package they are in ("mtkbtfilterx.inf")
    pub package: Option<String>,
    /// Its version
    pub version: Option<String>,
    /// That package's INF lists the adapter's USB ID
    pub own_package: bool,
    /// Files found but not usable
    pub rejected: Vec<Rejected>,
    /// The chip works without it (Broadcom's patch)
    pub optional: bool,
}

impl Preflight {
    /// One line for reports: "driver BT_RAM_CODE_MT7925_1_1_hdr.bin
    /// (mtkbtfilterx.inf 26.40.3.69, the adapter's own package)" or "not
    /// found", then what was skipped
    pub fn summary(&self) -> String {
        let mut s = if !self.available {
            if self.optional { "none (optional)".to_owned() } else { "not found".to_owned() }
        } else if self.system {
            format!("the system's firmware folder {}", self.files.join(", "))
        } else if self.folder {
            format!("firmware folder {}", self.files.join(", "))
        } else {
            let mut from: Vec<String> = Vec::new();
            let package: Vec<String> = self.package.iter().chain(self.version.iter()).cloned().collect();
            if !package.is_empty() {
                from.push(package.join(" "));
            }
            if self.own_package {
                from.push("the adapter's own package".to_owned());
            }
            let mut s = format!("driver {}", self.files.join(", "));
            if !from.is_empty() {
                s.push_str(&format!(" ({})", from.join(", ")));
            }
            s
        };
        if !self.rejected.is_empty() {
            let skipped: Vec<String> = self.rejected.iter().map(Rejected::line).collect();
            s.push_str(&format!("; skipped: {}", skipped.join("; ")));
        }
        s
    }
}

/// The firmware of one loader family: the names it may have
pub struct Family {
    pub src: Source,
    /// The firmware file names (lower-case) of this adapter's chip
    pub wants: Box<dyn Fn(&str) -> bool + Send + Sync>,
    pub optional: bool,
}

/// Where a file is, and so how it is read
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The firmware file of its own name
    Folder,
    /// The same, or one compressed (the system's folder)
    System,
    /// A driver file, which may hold several
    Driver,
}

/// The folder files of `dir` and its subfolder that `wants`
fn folder_files(dir: &Path, sub: &str, wants: &dyn Fn(&str) -> bool, place: Place) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for d in [dir.to_path_buf(), dir.join(sub)] {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        let mut here: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| wants(&plain_name(p, place).to_ascii_lowercase()) && p.is_file())
            .collect();
        here.sort();
        found.extend(here);
    }
    found
}

/// The name a loader asks for a file by
fn plain_name(path: &Path, place: Place) -> String {
    let mut name = file_name(path);
    if let Some(extension) = compression(path).filter(|_| place == Place::System) {
        name.truncate(name.len() - extension.len() - 1);
    }
    name
}

/// Checks a file's content once per (path, size, time): the screen asks
/// every few seconds and drivers' containers are megabytes
type Stamp = (PathBuf, u64, Option<SystemTime>, usize);
/// A file's firmware entries with their check results
type Checked = Vec<(String, Result<(), &'static str>)>;
static CHECKED: Mutex<Option<HashMap<Stamp, Checked>>> = Mutex::new(None);

/// The firmware entries of a file with their check results: those in a driver
/// file, else the one of its own name
fn checked_entries(path: &Path, src: &Source, place: Place) -> Checked {
    checked_entries_with(path, src, place, driver_files::try_read)
}

/// [`checked_entries`], with what reads a driver's file
fn checked_entries_with(
    path: &Path,
    src: &Source,
    place: Place,
    read_driver: impl Fn(&Path) -> std::io::Result<Option<Vec<u8>>>,
) -> Checked {
    let meta = std::fs::metadata(path).ok();
    let key = (
        path.to_path_buf(),
        meta.as_ref().map_or(0, |m| m.len()),
        meta.and_then(|m| m.modified().ok()),
        src.check as usize ^ place as usize,
    );
    if let Some(found) = CHECKED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)) {
        return found.clone();
    }
    let file = plain_name(path, place);
    let read = match place {
        Place::System => read_system(path),
        Place::Folder => std::fs::read(path).ok().map(Ok),
        Place::Driver => match read_driver(path) {
            Ok(data) => data.map(Ok),
            // Not known: asked again the next time
            Err(_) => return Vec::new(),
        },
    };
    let found: Checked = match read {
        Some(Ok(data)) if place == Place::Driver => (src.entries)(&file.to_ascii_lowercase(), &data)
            .into_iter()
            .map(|(n, d)| {
                let r = full_check(src.check, &n, &d);
                (n, r)
            })
            .collect(),
        Some(read) => {
            let result = read.and_then(|data| full_check(src.check, &file, &data));
            vec![(file, result)]
        }
        None => Vec::new(),
    };
    let mut cache = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() > 256 {
        map.clear();
    }
    map.insert(key, found.clone());
    found
}

/// The firmware files of a folder: the user's, or the system's own
fn preflight_folder(family: &Family, dir: &Path, place: Place) -> Preflight {
    let mut out = Preflight { optional: family.optional, ..Preflight::default() };
    for path in folder_files(dir, family.src.sub, family.wants.as_ref(), place) {
        for (name, result) in checked_entries(&path, &family.src, place) {
            match result {
                Ok(()) => {
                    if !out.files.contains(&name) {
                        out.files.push(name);
                    }
                }
                Err(why) => out.rejected.push(Rejected { file: name, folder: true, why: why.to_owned() }),
            }
        }
    }
    if !out.files.is_empty() {
        out.available = true;
        out.folder = true;
    }
    out
}

/// [`preflight`] with this Windows folder and driver package index
pub fn preflight_in(
    family: &Family,
    dir: &Path,
    windows: Option<&Path>,
    index: Option<&Index>,
    adapter: (u16, u16),
) -> Preflight {
    let mut out = preflight_folder(family, dir, Place::Folder);
    if out.available {
        return out;
    }
    let wants = &family.wants;
    let (paths, own) = driver_candidates(windows, index, Some(adapter), &family.src);
    for (i, path) in paths.iter().enumerate() {
        let file = file_name(path);
        let mut good = Vec::new();
        for (name, result) in checked_entries(path, &family.src, Place::Driver) {
            if !wants(&name.to_ascii_lowercase()) {
                continue;
            }
            match result {
                Ok(()) => good.push(name),
                Err(why) => {
                    let shown =
                        if name.eq_ignore_ascii_case(&file) { file.clone() } else { format!("{name} in {file}") };
                    let r = Rejected { file: shown, folder: false, why: why.to_owned() };
                    if !out.rejected.contains(&r) {
                        out.rejected.push(r);
                    }
                }
            }
        }
        if !good.is_empty() {
            good.sort();
            good.dedup();
            out.available = true;
            out.files = good;
            out.package = driver_files::package_inf(path);
            out.version = driver_files::package_version(path);
            out.own_package = i < own;
            return out;
        }
    }
    out
}

/// The loader family of an adapter, None for a chip no loader of
/// BlueCaster loads firmware into here (Realtek chips of BTstack's table
/// have their own check, chips::firmware_check) and for one of
/// crate::realtek_common, which has its own [`preflight`]. `btstack_table`: the host
/// stack's own Realtek firmware table (crate::chips::resolve_realtek_pid)
pub fn family(vendor: ChipVendor, vid: u16, pid: u16, btstack_table: &[(u16, u16, &str)]) -> Option<Family> {
    match vendor {
        ChipVendor::MediaTek if crate::chips::chip_supported(vendor, vid, pid) => Some(crate::mediatek::family(pid)),
        ChipVendor::Qualcomm if crate::chips::QUALCOMM_AR30XX.contains(&(vid, pid)) => Some(crate::atheros::family()),
        ChipVendor::Qualcomm if crate::chips::chip_supported(vendor, vid, pid) => Some(crate::qualcomm::family()),
        ChipVendor::Intel => Some(crate::intel::family()),
        ChipVendor::Broadcom => crate::broadcom::family(vid, pid),
        ChipVendor::Realtek => {
            let (name, file) = crate::realtek_btnic::adapter_chip(vid, pid, btstack_table)?;
            realtek_without_driver(name).is_none().then(|| crate::realtek_btnic::family(file))
        }
        _ => None,
    }
}

/// `found`, else what the system's own firmware `folder` has
fn or_in_system(found: Preflight, family: &Family, folder: Option<&Path>) -> Preflight {
    let Some(folder) = folder.filter(|_| !found.available) else { return found };
    let system = preflight_folder(family, folder, Place::System);
    if system.available { Preflight { rejected: found.rejected, system: true, ..system } } else { found }
}

/// Results kept per adapter: the screen asks every few seconds
/// An adapter and its firmware folder
type KeptKey = (ChipVendor, u16, u16, PathBuf);
static KEPT: Mutex<Vec<(KeptKey, Instant, Preflight)>> = Mutex::new(Vec::new());
/// How long a result is kept
pub const KEEP: Duration = Duration::from_secs(10);

/// Whether firmware for this adapter is there, before it starts: None for
/// a chip without a loader here. Never waits for the driver store's read
/// (without it, only the name search runs). `btstack_table` as for
/// [`family`].
pub fn preflight(
    vendor: ChipVendor,
    vid: u16,
    pid: u16,
    dir: &Path,
    btstack_table: &[(u16, u16, &str)],
) -> Option<Preflight> {
    let key = (vendor, vid, pid, dir.to_path_buf());
    {
        let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, at, p)) = kept.iter().find(|(k, _, _)| *k == key)
            && at.elapsed() < KEEP
        {
            return Some(p.clone());
        }
    }
    let common = (vendor == ChipVendor::Realtek)
        .then(|| crate::realtek_btnic::adapter_chip(vid, pid, btstack_table))
        .flatten()
        .and_then(|(name, _)| realtek_without_driver(name));
    let found = if let Some(chip) = common {
        crate::realtek_common::preflight(Some(chip), &crate::realtek_common::Files::default(), dir, system_folder())
    } else {
        let family = family(vendor, vid, pid, btstack_table)?;
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
        let index = crate::driver_package::this_pc_if_ready();
        let found = preflight_in(&family, dir, windows.as_deref(), index.as_deref(), (vid, pid));
        or_in_system(found, &family, system_folder())
    };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(k, _, _)| *k != key);
    kept.push((key, Instant::now(), found.clone()));
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_magic(_: &str, data: &[u8]) -> Result<(), &'static str> {
        if data.starts_with(b"FW") { Ok(()) } else { Err("not a test firmware") }
    }

    const SRC: Source = Source {
        vendor: "Test",
        sub: "test",
        check: check_magic,
        holds: |f| f.ends_with(".fw"),
        entries: plain_entries,
        packages: |_| true,
        extra: no_extra,
    };

    #[test]
    fn web_pages_and_empty_files_are_no_firmware() {
        assert_eq!(plain_check(b""), Err("an empty file"));
        assert_eq!(plain_check(b"<!DOCTYPE html><html>"), Err("a web page, not firmware"));
        assert_eq!(plain_check(b"\xEF\xBB\xBF  \r\n<html>"), Err("a web page, not firmware"));
        let utf16: Vec<u8> =
            [0xFF, 0xFE].into_iter().chain("<html>".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(plain_check(&utf16), Err("a web page, not firmware"));
        // Intel HEX text (Broadcom) and binary files pass
        assert_eq!(plain_check(b":020000040000FA\n"), Ok(()));
        assert_eq!(plain_check(&[0x06, 0, 0, 0, 1]), Ok(()));
    }

    /// Whether a driver's file is to be used could not be checked: that is
    /// not kept as "it is not"
    #[test]
    fn a_failed_check_is_not_kept() {
        let root = temp("failed-check");
        let file = root.join("a.fw");
        std::fs::write(&file, b"FW 1").unwrap();
        let entries = |read: fn(&Path) -> std::io::Result<Option<Vec<u8>>>| {
            checked_entries_with(&file, &SRC, Place::Driver, read).len()
        };
        assert_eq!(entries(|_| Err(std::io::Error::other("no service"))), 0);
        assert_eq!(entries(|p| std::fs::read(p).map(Some)), 1);
        // An answer is kept
        assert_eq!(entries(|_| Err(std::io::Error::other("no service"))), 1);
        let other = root.join("b.fw");
        std::fs::write(&other, b"FW 1").unwrap();
        for _ in 0..2 {
            assert!(checked_entries_with(&other, &SRC, Place::Driver, |_| Ok(None)).is_empty());
        }
        assert!(checked_entries_with(&other, &SRC, Place::Driver, |_| panic!("asked again")).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_systems_folder_has_the_vendors_own_folders() {
        let root = temp("system");
        std::fs::create_dir_all(root.join("test")).unwrap();
        assert_eq!(pick_system(&root, &SRC, "x.fw"), Picked { data: None, rejected: vec![] });
        std::fs::write(root.join("x.fw"), b"FW 1").unwrap();
        assert_eq!(pick_system(&root, &SRC, "x.fw").data, Some((b"FW 1".to_vec(), Origin::System)));
        std::fs::write(root.join("test").join("x.fw"), b"broken").unwrap();
        let picked = pick_system(&root, &SRC, "x.fw");
        assert_eq!((picked.data.unwrap().0, picked.rejected.len()), (b"FW 1".to_vec(), 1));
        assert_eq!(pick_system(&root, &SRC, "../x.fw").data, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Linux distributions may compress each file. Only the system's folder is
    /// read this way
    #[cfg(target_os = "linux")]
    #[test]
    fn the_systems_files_may_be_compressed() {
        use crate::compressed::tests::compress;

        let root = temp("compressed");
        let (dir, system) = (root.join("firmware"), root.join("system"));
        for d in [&dir, &system.join("test")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let family = Family { src: SRC, wants: Box::new(|n| n == "x.fw"), optional: false };
        let look = || or_in_system(preflight_in(&family, &dir, None, None, (0, 0)), &family, Some(&system));
        let rejected = |file: &str, why: &str| Rejected { file: file.into(), folder: false, why: why.into() };
        for extension in compressed::EXTENSIONS {
            let name = format!("x.fw.{extension}");
            let file = system.join("test").join(&name);

            std::fs::write(&file, compress(extension, b"FW packed")).unwrap();
            assert_eq!(
                pick_system(&system, &SRC, "x.fw"),
                Picked { data: Some((b"FW packed".to_vec(), Origin::System)), rejected: vec![] }
            );
            let p = look();
            assert_eq!((p.available, p.system, p.files), (true, true, vec!["x.fw".to_string()]));

            // The content is checked, not the file as it is
            std::fs::write(&file, compress(extension, b"<html>")).unwrap();
            let p = pick_system(&system, &SRC, "x.fw");
            assert_eq!(p, Picked { data: None, rejected: vec![rejected(&name, "a web page, not firmware")] });
            assert!(!look().available);

            // A damaged one does not hide the file beside it
            std::fs::write(&file, b"FW not compressed").unwrap();
            let p = pick_system(&system, &SRC, "x.fw");
            assert_eq!(p, Picked { data: None, rejected: vec![rejected(&name, "a damaged compressed file")] });
            std::fs::write(system.join("x.fw"), b"FW plain").unwrap();
            let p = pick_system(&system, &SRC, "x.fw");
            assert_eq!((p.data.unwrap().0, p.rejected.len()), (b"FW plain".to_vec(), 1));
            std::fs::remove_file(system.join("x.fw")).unwrap();

            std::fs::rename(&file, dir.join(&name)).unwrap();
            assert!(!look().available);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preflight_tells_the_systems_folder_from_the_users() {
        let root = temp("pre-system");
        let (dir, system) = (root.join("firmware"), root.join("system"));
        for d in [&dir, &system.join("test")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let family = Family { src: SRC, wants: Box::new(|n| n == "x.fw"), optional: false };
        let look = || or_in_system(preflight_in(&family, &dir, None, None, (0, 0)), &family, Some(&system));
        assert!(!look().available);
        std::fs::write(system.join("test").join("x.fw"), b"FW").unwrap();
        std::fs::write(dir.join("x.fw"), b"<html>").unwrap();
        let p = look();
        assert_eq!((p.available, p.system, p.rejected.len()), (true, true, 1));
        assert!(p.summary().starts_with("the system's firmware folder x.fw; skipped: "), "{}", p.summary());
        std::fs::write(dir.join("x.fw"), b"FW").unwrap();
        let p = look();
        assert_eq!((p.available, p.folder, p.system), (true, true, false));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A Windows folder with a driver store: `own.inf` lists 1234:ABCD and
    /// holds `fw` under the name x.fw, `other.inf` holds a newer x.fw
    fn store(root: &Path, own: &[u8], other: &[u8]) -> PathBuf {
        let windows = root.join("Windows");
        let repo = windows.join("System32").join("DriverStore").join("FileRepository");
        let own_dir = repo.join("own.inf_amd64_1");
        let other_dir = repo.join("other.inf_amd64_2");
        for d in [&own_dir, &other_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(
            own_dir.join("own.inf"),
            "[Version]\r\nClass=Bluetooth\r\nDriverVer=01/01/2025,1.2.3.4\r\n[Manufacturer]\r\nM=S\r\n[S]\r\nA=I,USB\\VID_1234&PID_ABCD\r\n",
        )
        .unwrap();
        std::fs::write(own_dir.join("x.fw"), own).unwrap();
        std::fs::write(
            other_dir.join("other.inf"),
            "[Version]\r\nClass=Bluetooth\r\nDriverVer=01/01/2026,9.0.0.0\r\n[Manufacturer]\r\nM=S\r\n[S]\r\nA=I,USB\\VID_5555&PID_0001\r\n",
        )
        .unwrap();
        std::fs::write(other_dir.join("x.fw"), other).unwrap();
        windows
    }

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bc-fwpick-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_folder_first_then_the_adapters_own_package_then_the_search() {
        let root = temp("order");
        let windows = store(&root, b"FW own", b"FW other");
        let dir = root.join("firmware");
        std::fs::create_dir_all(dir.join("test")).unwrap();
        let index = Index::scan(&windows);
        let at = |adapter| pick(&dir, Some(&windows), Some(&index), adapter, &SRC, "x.fw");

        // No folder file: the adapter's own package, else the search
        let own = at(Some((0x1234, 0xABCD)));
        assert_eq!(own.data.as_ref().map(|(d, _)| d.as_slice()), Some(&b"FW own"[..]));
        assert!(matches!(own.data, Some((_, Origin::Driver { own: true, .. }))));
        let found = at(Some((0x9999, 0x0001))).data.unwrap();
        assert!(matches!(found.1, Origin::Driver { own: false, .. }));
        // The search without an index still finds a copy
        assert!(pick(&dir, Some(&windows), None, None, &SRC, "x.fw").data.is_some());

        // The vendor subfolder's file is the user's choice
        std::fs::write(dir.join("test").join("x.fw"), b"FW mine").unwrap();
        assert_eq!(at(Some((0x1234, 0xABCD))).data, Some((b"FW mine".to_vec(), Origin::Folder)));

        // A web page in the folder is skipped, said, and the driver's taken
        std::fs::write(dir.join("x.fw"), b"<!DOCTYPE html>").unwrap();
        std::fs::write(dir.join("test").join("x.fw"), b"").unwrap();
        let p = at(Some((0x1234, 0xABCD)));
        assert_eq!(p.data.map(|(d, _)| d), Some(b"FW own".to_vec()));
        assert_eq!(
            p.rejected,
            vec![
                Rejected { file: "x.fw".into(), folder: true, why: "a web page, not firmware".into() },
                Rejected { file: "x.fw".into(), folder: true, why: "an empty file".into() },
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bad_copy_in_the_driver_is_skipped_for_a_good_one() {
        let root = temp("bad");
        let windows = store(&root, b"MZ broken", b"FW other");
        let dir = root.join("firmware");
        let index = Index::scan(&windows);
        let p = pick(&dir, Some(&windows), Some(&index), Some((0x1234, 0xABCD)), &SRC, "x.fw");
        assert_eq!(p.data.map(|(d, _)| d), Some(b"FW other".to_vec()));
        assert_eq!(
            p.rejected,
            vec![Rejected { file: "x.fw".into(), folder: false, why: "not a test firmware".into() }]
        );
        // Nothing usable: None, every file named
        let windows = store(&root, b"bad", b"<html>");
        let p = pick(&dir, Some(&windows), Some(&Index::scan(&windows)), Some((0x1234, 0xABCD)), &SRC, "x.fw");
        assert!(p.data.is_none());
        assert_eq!(p.rejected.len(), 2);
        // A path is never a name
        assert!(pick(&dir, Some(&windows), None, None, &SRC, "..\\x.fw").data.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preflight_tells_the_source_the_package_and_its_version() {
        let root = temp("pre");
        let windows = store(&root, b"FW own", b"FW other");
        let dir = root.join("firmware");
        std::fs::create_dir_all(&dir).unwrap();
        let index = Index::scan(&windows);
        let family = Family { src: SRC, wants: Box::new(|n| n.ends_with(".fw")), optional: false };
        let p = preflight_in(&family, &dir, Some(&windows), Some(&index), (0x1234, 0xABCD));
        assert_eq!(
            (p.available, p.folder, p.files.clone(), p.package.as_deref(), p.version.as_deref(), p.own_package),
            (true, false, vec!["x.fw".to_string()], Some("own.inf"), Some("1.2.3.4"), true)
        );
        assert_eq!(p.summary(), "driver x.fw (own.inf 1.2.3.4, the adapter's own package)");
        // Another adapter: the search's copy, no claim of its own package
        let p = preflight_in(&family, &dir, Some(&windows), Some(&index), (0x9999, 0x0001));
        assert!(p.available && !p.own_package);
        // A folder file wins; a broken one is named and does not
        std::fs::write(dir.join("y.fw"), b"<html>").unwrap();
        let p = preflight_in(&family, &dir, Some(&windows), Some(&index), (0x1234, 0xABCD));
        assert!(p.available && !p.folder);
        assert_eq!(p.rejected.len(), 1);
        assert!(p.summary().ends_with("skipped: y.fw (firmware folder): a web page, not firmware"), "{}", p.summary());
        std::fs::write(dir.join("y.fw"), b"FW mine").unwrap();
        let p = preflight_in(&family, &dir, Some(&windows), Some(&index), (0x1234, 0xABCD));
        assert_eq!((p.available, p.folder, p.summary()), (true, true, "firmware folder y.fw".to_string()));
        // None anywhere
        let none = Family { src: SRC, wants: Box::new(|n| n == "z.fw"), optional: false };
        let p = preflight_in(&none, &dir, Some(&windows), Some(&index), (0x1234, 0xABCD));
        assert_eq!((p.available, p.summary()), (false, "not found".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
