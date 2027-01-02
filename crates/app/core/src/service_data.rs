//! The service's data folder (service mode, crate::paths::set_service_data):
//! what lives there, and the one-time move of the signed-in user's data
//! into it.
//!
//! # Where each file lives
//!
//! In service mode the core keeps everything it reads or writes in the
//! service's folder, one for the PC ([`CLASSIFICATION`]): what is needed
//! before anyone signs in, and what is security-relevant (pairing keys, the
//! keyboard and mouse list, adapter and chip settings, firmware, the
//! settings that start the stack and the keyboard and mouse feature, the
//! core's logs and crash reports). The window (kikulink-ui) never runs in
//! service mode: its log and crash reports stay in the user's folder.
//! Profiles go to the service's folder too: the core reads them before
//! anyone signs in (the tray's list, reconnecting) and they name only
//! devices and codecs. A PC with several users would need per-user
//! profiles and window preferences (settings.json's language, theme and
//! tray options) keyed by the user, which the prototype leaves out.
//!
//! # The move
//!
//! [`migrate`] runs once, when the service's folder has no record of it
//! ([`MARKER`]), as soon as the first agent connects (a service starts
//! before anyone signs in; what it wrote by then is replaced, see
//! [`note_pending`]): the session agent reads the files of a fixed list
//! (session_host::migration) in the user's folder and decrypts the keys;
//! the core treats each file as untrusted (a user-level process could send
//! anything), checks its size and format, rebuilds what it can, encrypts
//! the secrets for its own account (os_api::secrets, the service scope) and
//! writes only files the service's folder does not have yet. The user's
//! files are left as they are. Each adapter's LE bonds file
//! (`le_audio_bonds_<address>.tlv`) comes the same way, in a second answer:
//! the agent names only the adapter's address, the core builds the path.
//!
//! Never moved by it: the keyboard and mouse list and their descriptors,
//! and the feature's on state (a forged list would let a user-level
//! process add a keyboard that types into the sign-in screen); they need
//! the elevated confirmation instead. Neither are the inputs of the
//! elevated helpers (driver records, Windows' replaced keys) nor firmware
//! (code the adapter runs). Pairing keys are moved, but never those of a
//! device on the service's keyboard and mouse list ([`keeping_listed`]): a
//! service added again over its old data may have one, and with a forged key
//! another device could connect as that keyboard. Any other forged key can
//! at worst let a device connect as headphones.
//!
//! settings.json and profiles.json move without what the service would ask
//! an administrator for or refuse ([`SETTINGS`], [`profiles`]).

use std::path::{Path, PathBuf};

use codec::dev::DevOverrides;
use dsp::EqBand;
use ipc::{AppRule, ChannelBalance, CrossfeedSetting, DevFeatures, GaiaSettings, MicProcessing, VolumeRamp};
use serde_json::{Map, Value};
use session_host::migration::{AdapterLeBonds, Entry, Found, Item, MAX_ADAPTER_LE_BONDS, adapter_address, from_hex};

use crate::media_eq::MediaEq;
use crate::profiles::{CodecValues, Profile};
use crate::settings::{DeviceModes, Settings};

/// The record that the move ran, in the service's folder
pub const MARKER: &str = "migration.json";

/// Whose folder a file belongs to in service mode
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The service's folder, for the whole PC
    Machine,
    /// The signed-in user's folder (the window's own files)
    User,
}

/// What the one-time move does with a file
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// Taken from the user's folder (checked, secrets encrypted again)
    Yes,
    /// Only through the elevated confirmation, never by the move
    NeedsConsent,
    /// Not taken: rebuilt, downloaded again or kept with the user
    No,
}

/// One file or folder of the layout, `/`-separated below the root; a
/// trailing `/` is a folder and everything in it
#[derive(Clone, Copy, Debug)]
pub struct DataFile {
    pub path: &'static str,
    pub place: Place,
    pub moved: Moved,
}

const fn f(path: &'static str, place: Place, moved: Moved) -> DataFile {
    DataFile { path, place, moved }
}

/// The adapters' LE bonds files: this, the adapter's address, `.tlv`
/// (bt_store::le_bond_file::adapter_file)
pub const ADAPTER_LE_BONDS: &str = "pairing/le_audio_bonds_";

/// The adapters' link key files: this, the adapter's address, `.txt`
/// (bt_store::link_keys::adapter_file). Not moved: the shared file, which
/// has the latest key of each device, is, and the service's stack makes
/// each adapter's file from it.
pub const ADAPTER_LINK_KEYS: &str = "pairing/link_keys_";

/// Every file of crate::paths' layout, and where it lives in service mode
pub const CLASSIFICATION: &[DataFile] = &[
    // Starts the stack and the keyboard and mouse feature; also holds the
    // window's preferences (one file for now). Moved with the feature off.
    f("settings.json", Place::Machine, Moved::Yes),
    f("profiles.json", Place::Machine, Moved::Yes),
    f("eq_presets.json", Place::Machine, Moved::Yes),
    // Developer mode's tools: their last choices
    f("auracast_mix.json", Place::Machine, Moved::No),
    f("auracast_last.json", Place::Machine, Moved::No),
    f("auracast_volumes.json", Place::Machine, Moved::No),
    f("game_codec.json", Place::Machine, Moved::No),
    f("tws_mix.json", Place::Machine, Moved::No),
    f("measure_signal.txt", Place::Machine, Moved::No),
    f("measure_mic.json", Place::Machine, Moved::No),
    f("devices/devices.txt", Place::Machine, Moved::Yes),
    f("devices/le_audio_devices.txt", Place::Machine, Moved::Yes),
    f("devices/le_audio_sets.txt", Place::Machine, Moved::Yes),
    f("devices/device_codecs.json", Place::Machine, Moved::Yes),
    f("devices/device_services.json", Place::Machine, Moved::Yes),
    // Learned again: at the next stream, by the codec tester, by playing
    f("devices/device_le_presets.json", Place::Machine, Moved::No),
    f("devices/codec_test.json", Place::Machine, Moved::No),
    f("devices/play_record.json", Place::Machine, Moved::No),
    // Whose a classic device is that connects by itself: written again when
    // Windows pairs with it
    f("devices/shared_radio_paired.txt", Place::Machine, Moved::No),
    f("devices/hid_devices.txt", Place::Machine, Moved::NeedsConsent),
    f("devices/hid_unconfirmed.txt", Place::Machine, Moved::NeedsConsent),
    f("devices/hid_descriptors/", Place::Machine, Moved::NeedsConsent),
    f("pairing/link_keys.txt", Place::Machine, Moved::Yes),
    f("pairing/le_audio_bonds.tlv", Place::Machine, Moved::Yes),
    // Each adapter's own bonds (le_audio_bonds_<address>.tlv): taken as
    // le_audio_bonds.tlv is, which gets no new bonds once an adapter has
    // its own file (session_host::migration::AdapterLeBonds)
    f(ADAPTER_LE_BONDS, Place::Machine, Moved::Yes),
    // The devices that turned down a key their LE pairing derived: learned
    // again from one failed connection (before ADAPTER_LINK_KEYS, which
    // would otherwise match it)
    f("pairing/link_keys_refused.txt", Place::Machine, Moved::No),
    f(ADAPTER_LINK_KEYS, Place::Machine, Moved::No),
    f("pairing/le_audio_csip.txt", Place::Machine, Moved::Yes),
    f("pairing/windows_le_keys.txt", Place::Machine, Moved::Yes),
    // Hearing aids: learned again when they connect
    f("pairing/hearing_aids.txt", Place::Machine, Moved::No),
    f("pairing/hearing_aid_volumes.txt", Place::Machine, Moved::No),
    f("pairing/hearing_aid_pairs.txt", Place::Machine, Moved::No),
    // There only between a re-pair and the device's next connection
    f("pairing/repair_backup.txt", Place::Machine, Moved::No),
    // A cache, read again at the next connection
    f("pairing/le_gatt_cache.txt", Place::Machine, Moved::No),
    // There only while the elevated helper runs
    f("pairing/keys_for_windows.json", Place::Machine, Moved::No),
    // PC audio link (developer mode): its PCs are paired again (the paired
    // list in settings.json loses the PCs without a key)
    f("pairing/pc_link_keys.txt", Place::Machine, Moved::No),
    // The last broadcast's code (its other parameters stay behind too)
    f("pairing/auracast_code.bin", Place::Machine, Moved::No),
    // Written back to Windows by the elevated helper: its input
    f("pairing/replaced_windows_keys.json", Place::Machine, Moved::No),
    // A cache of what the adapters can do
    f("adapters/adapter_caps.json", Place::Machine, Moved::No),
    // A cache of Windows' driver packages
    f("adapters/driver_packages.json", Place::Machine, Moved::No),
    // The driver helper's and the uninstaller's records: the installer's job
    f("adapters/driver/", Place::Machine, Moved::No),
    // Code the adapter runs: downloaded again
    f("firmware/", Place::Machine, Moved::No),
    // Downloads kept for the next time (outside the service: in %TEMP%)
    f("cache/", Place::Machine, Moved::No),
    // The window's log and crash reports (before the core's, which they
    // would otherwise match)
    f("logs/<day>/ui.log", Place::User, Moved::No),
    f("logs/crash/kikulink-ui-", Place::User, Moved::No),
    // The core's logs, captures, reports: history stays with the user
    f("logs/", Place::Machine, Moved::No),
    f("hci_", Place::Machine, Moved::No),
    f("backup/", Place::Machine, Moved::No),
    f(MARKER, Place::Machine, Moved::No),
    f(SET_ASIDE, Place::Machine, Moved::No),
    f(PENDING, Place::Machine, Moved::No),
];

/// The entry of `path` (`/`-separated below the root; a day folder's name
/// as `<day>`)
pub fn classify(path: &str) -> Option<&'static DataFile> {
    let path = normalize_day(path);
    CLASSIFICATION.iter().find(|e| {
        if e.path.ends_with('/') || e.path.ends_with('-') || e.path.ends_with('_') {
            path.starts_with(e.path)
        } else {
            path == e.path
        }
    })
}

/// "logs/2026-10-27/ui.log" -> "logs/<day>/ui.log"
fn normalize_day(path: &str) -> String {
    path.split('/').map(|p| if crate::paths::is_day_name(p) { "<day>" } else { p }).collect::<Vec<_>>().join("/")
}

/// The folders that data others could change was moved to
/// ([`note_set_aside`])
pub const SET_ASIDE: &str = "data_set_aside.json";

/// Data of `root` was moved to the folders `to`: kept until the user has
/// seen it ([`set_aside_seen`]), also across restarts
pub fn note_set_aside(root: &Path, to: &[PathBuf]) -> std::io::Result<()> {
    let mut all = set_aside(root);
    all.extend(to.iter().map(|p| p.display().to_string()));
    write(&root.join(SET_ASIDE), false, serde_json::json!(all).to_string().as_bytes())
}

/// Where data of `root` was moved to and still is, not seen yet
pub fn set_aside(root: &Path) -> Vec<String> {
    let text = std::fs::read(root.join(SET_ASIDE)).unwrap_or_default();
    let all: Vec<String> = serde_json::from_slice(&text).unwrap_or_default();
    all.into_iter().filter(|p| Path::new(p).is_dir()).collect()
}

pub fn set_aside_seen(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(root.join(SET_ASIDE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// What one run of [`migrate`] did (counts only: for the log)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// It ran before: nothing asked, nothing written
    pub already_done: bool,
    /// Files written into the service's folder
    pub taken: usize,
    /// The service's folder had the file already: kept
    pub kept: usize,
    /// The user had none (or the agent could not read it)
    pub missing: usize,
    /// Too large, malformed, or sent more than once
    pub refused: usize,
    /// Of `taken`: files the service had written itself before the move
    /// (its defaults, before anyone signed in), replaced by the user's
    pub replaced: usize,
}

/// The record, until the move ran, of the files the service's folder had
/// before the core first ran in it ([`note_pending`])
pub const PENDING: &str = "migration_pending.json";

/// Service mode, before the core writes anything: the first time the core
/// runs in `root` with the move still to do, it records which of the
/// move's files the folder has already (left there by an administrator, or
/// an earlier build). Every other file of the list that exists when the
/// move runs was written by the service itself in the meantime (its
/// defaults, while nobody was signed in: the move now runs when the first
/// agent connects, not at the start), and the user's file replaces it.
/// Nothing is recorded once the move ran, or when the record exists.
pub fn note_pending(root: &Path) -> std::io::Result<()> {
    if root.join(MARKER).exists() || root.join(PENDING).exists() {
        return Ok(());
    }
    let mut there: Vec<String> =
        Item::ALL.iter().filter(|i| item_path(root, **i).exists()).map(|i| i.name().to_string()).collect();
    there.extend(
        bt_store::le_bond_file::adapter_files(&item_path(root, Item::LeBonds)).iter().filter_map(|f| adapter_name(f)),
    );
    let record = serde_json::json!({ "version": 1, "existing": there });
    write(&root.join(PENDING), false, record.to_string().as_bytes())
}

/// An adapter's LE bonds in [`note_pending`]'s record: "le_bonds_" and its
/// address as in the file's name
fn adapter_name(file: &Path) -> Option<String> {
    let stem = file.file_stem()?.to_str()?;
    let adapter = stem.get(stem.len().checked_sub(12)?..)?;
    Some(format!("le_bonds_{}", adapter.to_ascii_uppercase()))
}

/// A service added again over the data an earlier one left (removed
/// without its data): the move runs again with the next agent, and the
/// user's files replace the old ones, because the user has worked in their
/// own folder since. Files the user has no copy of stay, and so do the
/// keyboard and mouse list with those devices' keys and the elevated
/// helpers' inputs, which the move never takes. Nothing to do while the move has not run.
pub fn move_again(root: &Path) -> std::io::Result<bool> {
    if !root.join(MARKER).exists() {
        return Ok(false);
    }
    let record = serde_json::json!({ "version": 1, "existing": [] });
    write(&root.join(PENDING), false, record.to_string().as_bytes())?;
    std::fs::remove_file(root.join(MARKER))?;
    Ok(true)
}

/// What the agent sent: the files of its list, then each adapter's LE bonds
#[derive(Default)]
pub struct Collected {
    pub entries: Vec<Entry>,
    pub adapter_le_bonds: Vec<AdapterLeBonds>,
}

impl From<Vec<Entry>> for Collected {
    fn from(entries: Vec<Entry>) -> Collected {
        Collected { entries, adapter_le_bonds: Vec::new() }
    }
}

/// An answer's content
enum Content {
    Data(Vec<u8>),
    /// Too large or not hex
    Refused,
    Missing,
}

fn content(found: Found, max_bytes: usize) -> Content {
    match found {
        Found::Data { hex } if hex.len() <= max_bytes * 2 => from_hex(&hex).map_or(Content::Refused, Content::Data),
        Found::Data { .. } | Found::TooLarge => Content::Refused,
        Found::Missing | Found::Unreadable => Content::Missing,
    }
}

/// The files [`note_pending`] found; None without its record (a folder
/// from before stage 4: every file there is kept)
fn existing_before(root: &Path) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(PENDING)).ok()?).ok()?;
    Some(v.get("existing")?.as_array()?.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
}

/// The move into `root` (the service's folder), once: `collect` asks the
/// agent for the user's files (session_host::migration::collect, and
/// collect_adapter_le_bonds for [`Collected::adapter_le_bonds`]). Err: no
/// answer, or a file could not be written; the move is not recorded then
/// and runs again with the next agent (files written already are kept). A
/// file the service wrote itself before the move ([`note_pending`]) is
/// replaced by the user's.
pub fn migrate<C: Into<Collected>>(
    root: &Path,
    collect: impl FnOnce() -> Result<C, String>,
) -> Result<Outcome, String> {
    if root.join(MARKER).exists() {
        return Ok(Outcome { already_done: true, ..Outcome::default() });
    }
    let before = existing_before(root);
    let replaceable = |name: &str| before.as_ref().is_some_and(|b| !b.iter().any(|n| n == name));
    // Before anything is taken: whose keys the move must leave alone
    let listed = crate::hid::listed_addresses(root)
        .map_err(|e| format!("cannot read the keyboard and mouse list: {}", e.kind()))?;
    let Collected { entries, adapter_le_bonds } = collect()?.into();
    let listed = with_identities(root, listed, &entries, &adapter_le_bonds);
    let mut out = Outcome::default();
    let mut seen = Vec::new();
    for e in entries {
        // One answer per item: a second one is not trusted either
        if seen.contains(&e.item) {
            out.refused += 1;
            continue;
        }
        seen.push(e.item);
        let data = match content(e.found, e.item.max_bytes()) {
            Content::Data(d) => d,
            Content::Refused => {
                out.refused += 1;
                continue;
            }
            Content::Missing => {
                out.missing += 1;
                continue;
            }
        };
        let path = item_path(root, e.item);
        let replacing = path.exists();
        if replacing && !replaceable(e.item.name()) {
            out.kept += 1;
            continue;
        }
        let Some(checked) = check(e.item, &data) else {
            tracing::warn!("migration: the {} file was refused (not in its format)", e.item.name());
            out.refused += 1;
            continue;
        };
        let checked = keeping_listed(e.item, checked, &path, &listed);
        write(&path, e.item.secret(), &checked)
            .map_err(|err| format!("cannot write the {} file: {}", e.item.name(), err.kind()))?;
        out.taken += 1;
        out.replaced += usize::from(replacing);
    }
    out.missing += Item::ALL.iter().filter(|i| !seen.contains(i)).count();
    // Each adapter's LE bonds: the file's name from the address alone, the
    // content checked as le_audio_bonds.tlv's
    let shared = item_path(root, Item::LeBonds);
    let mut adapters: Vec<[u8; 6]> = Vec::new();
    for b in adapter_le_bonds {
        // An address, once, and no more files than the agent may send
        let Some(adapter) = adapter_address(&b.adapter).filter(|a| !adapters.contains(a)) else {
            out.refused += 1;
            continue;
        };
        if adapters.len() == MAX_ADAPTER_LE_BONDS {
            out.refused += 1;
            continue;
        }
        adapters.push(adapter);
        let data = match content(b.found, Item::LeBonds.max_bytes()) {
            Content::Data(d) => d,
            Content::Refused => {
                out.refused += 1;
                continue;
            }
            Content::Missing => {
                out.missing += 1;
                continue;
            }
        };
        let path = bt_store::le_bond_file::adapter_file(&shared, &adapter);
        let replacing = path.exists();
        if replacing && !adapter_name(&path).is_some_and(|name| replaceable(&name)) {
            out.kept += 1;
            continue;
        }
        let Some(checked) = check(Item::LeBonds, &data) else {
            tracing::warn!("migration: an adapter's LE bonds file was refused (not in its format)");
            out.refused += 1;
            continue;
        };
        let checked = keeping_listed(Item::LeBonds, checked, &path, &listed);
        write(&path, true, &checked)
            .map_err(|err| format!("cannot write an adapter's LE bonds file: {}", err.kind()))?;
        out.taken += 1;
        out.replaced += usize::from(replacing);
    }
    let record = serde_json::json!({
        "version": 1,
        "taken": out.taken,
        "kept": out.kept,
        "refused": out.refused,
    });
    write(&root.join(MARKER), false, record.to_string().as_bytes())
        .map_err(|err| format!("cannot record the move: {}", err.kind()))?;
    let _ = std::fs::remove_file(root.join(PENDING));
    Ok(out)
}

/// `listed`, and the other addresses of the same devices: one that was
/// listed with a private address, which changes, has its keys saved under
/// its identity address. The keys tell which one, in the service's files and
/// in the user's.
fn with_identities(
    root: &Path,
    mut listed: Vec<[u8; 6]>,
    entries: &[Entry],
    adapters: &[AdapterLeBonds],
) -> Vec<[u8; 6]> {
    // Resolvable private addresses only
    let private: Vec<[u8; 6]> = listed.iter().copied().filter(|a| a[0] >> 6 == 0b01).collect();
    if private.is_empty() {
        return listed;
    }
    let is_listed = |irk: &[u8; 16]| private.iter().any(|a| bt_stack_host::resolves(irk, *a));
    let bonds = |data: &[u8]| -> Vec<[u8; 6]> {
        bt_store::le_bond_file::parse(data).iter().filter(|b| is_listed(&b.irk)).map(|b| b.addr).collect()
    };
    // A line has the device's addresses and its keys among its fields
    let lines = |data: &[u8]| -> Vec<[u8; 6]> {
        let key = |f: &str| from_hex(f).and_then(|k| <[u8; 16]>::try_from(k).ok()).is_some_and(|k| is_listed(&k));
        let text = String::from_utf8_lossy(data);
        let theirs = text.lines().filter(|l| l.split_whitespace().any(key));
        theirs.flat_map(|l| l.split_whitespace().filter_map(bt_api::parse_addr)).collect()
    };
    let sent = |found: &Found, max: usize| match found {
        Found::Data { hex } if hex.len() <= max * 2 => from_hex(hex).unwrap_or_default(),
        _ => Vec::new(),
    };
    let own = |path: &Path| crate::os_hooks::os().read_secret(path).unwrap_or_default();
    let shared = item_path(root, Item::LeBonds);
    let mut found = bonds(&own(&shared));
    for file in bt_store::le_bond_file::adapter_files(&shared) {
        found.extend(bonds(&own(&file)));
    }
    found.extend(lines(&own(&item_path(root, Item::WindowsLeKeys))));
    for e in entries {
        match e.item {
            Item::LeBonds => found.extend(bonds(&sent(&e.found, e.item.max_bytes()))),
            Item::WindowsLeKeys => found.extend(lines(&sent(&e.found, e.item.max_bytes()))),
            _ => {}
        }
    }
    for b in adapters {
        found.extend(bonds(&sent(&b.found, Item::LeBonds.max_bytes())));
    }
    listed.extend(found);
    listed
}

/// `checked`, the user's file for `path`, with the keys of the keyboards
/// and mice `listed` as the service's own file has them, or none
fn keeping_listed(item: Item, checked: Vec<u8>, path: &Path, listed: &[[u8; 6]]) -> Vec<u8> {
    if listed.is_empty() {
        return checked;
    }
    let own = || crate::os_hooks::os().read_secret(path).unwrap_or_default();
    match item {
        Item::LeBonds => bt_store::le_bond_file::keeping_bonds_of(&checked, &own(), listed),
        // A line names its devices by their addresses, among its fields
        Item::LinkKeys | Item::WindowsLeKeys => {
            let own = own();
            let (new, own) = (String::from_utf8_lossy(&checked), String::from_utf8_lossy(&own));
            let theirs =
                |line: &&str| line.split_whitespace().filter_map(bt_api::parse_addr).any(|a| listed.contains(&a));
            let lines = new.lines().filter(|l| !theirs(l)).chain(own.lines().filter(theirs));
            lines.flat_map(|l| [l, "\n"]).collect::<String>().into_bytes()
        }
        Item::Settings
        | Item::Profiles
        | Item::EqPresets
        | Item::Devices
        | Item::LeDevices
        | Item::LeSets
        | Item::DeviceCodecs
        | Item::DeviceServices
        | Item::LeCsip => checked,
    }
}

/// The item's file below `root`
pub fn item_path(root: &Path, item: Item) -> PathBuf {
    item.relative_path().split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

fn write(path: &Path, secret: bool, data: &[u8]) -> std::io::Result<()> {
    if secret {
        return crate::os_hooks::os().write_secret(path, data);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The file to write for an item's content from the agent, or None when
/// it is not in the item's format
pub fn check(item: Item, data: &[u8]) -> Option<Vec<u8>> {
    if data.len() > item.max_bytes() {
        return None;
    }
    match item {
        Item::Settings => settings(data),
        Item::Profiles => profiles(data),
        Item::EqPresets => crate::eq_presets::valid(data).then(|| data.to_vec()),
        Item::DeviceCodecs | Item::DeviceServices => {
            let v: serde_json::Value = serde_json::from_slice(data).ok()?;
            v.is_object().then(|| data.to_vec())
        }
        Item::Devices | Item::LeDevices | Item::LeSets | Item::LeCsip | Item::WindowsLeKeys => {
            text(data).map(|t| t.as_bytes().to_vec())
        }
        Item::LinkKeys => link_keys(data),
        Item::LeBonds => tlv(data).then(|| data.to_vec()),
    }
}

/// Plain text: UTF-8, lines of a sane length, no control characters
fn text(data: &[u8]) -> Option<&str> {
    const MAX_LINES: usize = 2000;
    const MAX_LINE: usize = 1024;
    let t = std::str::from_utf8(data).ok()?;
    let ok = t.lines().count() <= MAX_LINES
        && t.lines().all(|l| l.len() <= MAX_LINE)
        && t.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    ok.then_some(t)
}

/// What the move does with one setting
#[derive(Clone, Copy)]
enum Crosses {
    /// Taken as the user has it. A value with fields of its own is not: it
    /// needs a table
    Yes,
    /// Taken only when the value passes, else as [`Crosses::No`]
    If(fn(&Value) -> bool),
    /// Not taken: the service starts with the default
    No,
    /// An object, field by field
    Each(&'static [(&'static str, Crosses)]),
    /// A list or a map of such objects
    EachIn(&'static [(&'static str, Crosses)]),
    /// A map of plain values, those whose key passes
    Values(fn(&str) -> bool),
    /// Not a key of its own: the codec options beside the others
    /// ([`crate::profiles::untyped_options`])
    CodecOptions,
}

/// A table with what happens to each field of a settings struct, by its
/// name in settings.json (`as` where that is another one). The struct is
/// taken apart without `..`, so a field without a row does not compile.
/// `+`: a key that is no field any more but is still read.
macro_rules! crossing {
    (@key $field:ident) => { stringify!($field) };
    (@key $field:ident $key:literal) => { $key };
    ($(#[$doc:meta])* $table:ident for $ty:ident { $($field:ident $(as $key:literal)? => $crosses:expr,)* $(+ $old:literal => $old_crosses:expr,)* }) => {
        $(#[$doc])*
        const $table: &[(&str, Crosses)] = &[$((crossing!(@key $field $($key)?), $crosses),)* $(($old, $old_crosses),)*];
        const _: fn(&$ty) = |s| {
            let $ty { $($field: _),* } = s;
        };
    };
}

crossing! {
    /// What the move does with each setting.
    ///
    /// The user's file is not trusted, and the service runs as SYSTEM for
    /// every user of the PC. So a setting does not cross when it opens the
    /// service to the network or to other devices, weakens pairing or what the
    /// logs keep private, or needs a secret that is not moved. Neither does
    /// what `settings.set` asks an administrator for in the service (the core
    /// program's `admin_settings_change`). The user turns it on again there.
    ///
    /// Developer mode does not cross either: the service lets any client use
    /// its tools once an administrator turned it on. What the user chose
    /// inside it and that harms nobody crosses, without effect until then.
    ///
    /// The adapter's chip and firmware choices do not cross, because the
    /// firmware files they name do not: the adapter would start without its
    /// firmware. Automatic finds the chip and its driver's firmware.
    SETTINGS for Settings {
        schema_version => Crosses::Yes,
        language => Crosses::Yes,
        theme => Crosses::Yes,
        start_with_windows => Crosses::Yes,
        start_minimized => Crosses::Yes,
        audio_protection => Crosses::Yes,
        minimize_to_tray => Crosses::Yes,
        tray_click_opens_window => Crosses::Yes,
        flyout_with_quick_settings => Crosses::Yes,
        device_order => Crosses::Yes,
        notify_connected => Crosses::Yes,
        ask_device_report => Crosses::Yes,
        battery_low_percent => Crosses::Yes,
        resync_hotkey => Crosses::Yes,
        hotkeys => Crosses::Values(is_hotkey),
        setup_done => Crosses::Yes,
        check_updates_on_startup => Crosses::Yes,
        last_update_check => Crosses::Yes,
        include_prereleases => Crosses::Yes,
        include_alphas => Crosses::Yes,
        media_keys => Crosses::Yes,
        auto_reconnect => Crosses::Yes,
        away_reconnect_mode => Crosses::Yes,
        away_reconnect_minutes => Crosses::Yes,
        away_reconnect_count => Crosses::Yes,
        connect_at_startup => Crosses::Yes,
        awaiting_vb_cable => Crosses::Yes,
        awaiting_hifi_cable => Crosses::Yes,
        vb_cable_note_hidden => Crosses::Yes,
        hifi_cable_note_hidden => Crosses::Yes,
        cables_dialog_shown => Crosses::Yes,
        unlisted_options_warned => Crosses::Yes,
        saved_volumes => Crosses::Values(any_key),
        // Of an older version, no longer used
        device_options => Crosses::No,
        volume_sync => Crosses::Yes,
        volume_indicator => Crosses::Yes,
        volume_limit => Crosses::Yes,
        switch_calls_output => Crosses::Yes,
        mute_output as "output_mute" => Crosses::Yes,
        volume_mixer => Crosses::Yes,
        all_audio_devices => Crosses::Yes,
        legacy_crossfeed as "crossfeed" => Crosses::Yes,
        // Types into the sign-in screen: only its own confirmation turns it on
        hid_host => Crosses::No,
        // Binds a kernel driver: only its own confirmation turns it on
        own_driver => Crosses::No,
        // In the service an administrator turns it on
        debug_mode => Crosses::No,
        // Hands Windows an adapter, and other devices the PC
        shared_radio_enabled => Crosses::No,
        shared_radio_adapter => Crosses::No,
        shared_radio_peers => Crosses::No,
        shared_radio_all => Crosses::No,
        shared_radio_voice => Crosses::No,
        dev_overrides => Crosses::Each(OVERRIDES),
        // A maker's own commands sent to headphones that did not ask for them
        dev_vendors => Crosses::No,
        // Verbose logs, and captures with addresses, keys and typed input
        dev_log => Crosses::No,
        // Raw adapter commands and register writes, the LE keys handed to
        // the elevated helper
        dev_debug => Crosses::No,
        dev_features => Crosses::Each(FEATURES),
        // Listens on the network or sends audio there, and its keys are not
        // moved: the PCs are paired again
        pc_link => Crosses::No,
        // Names pc_link's output only
        stable_device_ids => Crosses::No,
        gaia => Crosses::Each(GAIA),
        bt_chip_pid => Crosses::No,
        bt_chip_fw_stem => Crosses::No,
        realtek_custom_firmware => Crosses::No,
        adapter_id => Crosses::Yes,
        adapter_way => Crosses::Yes,
        auracast_adapter_id => Crosses::Yes,
        auracast_assist_adapter_id => Crosses::Yes,
        adapter_filter => Crosses::Yes,
        afh => Crosses::No,
        // Audio sent to a host on the network
        remote_sink => Crosses::No,
        last_profile => Crosses::Yes,
        resume_session => Crosses::Yes,
        le_audio_experimental => Crosses::Yes,
        le_mode => Crosses::Yes,
        device_modes => Crosses::EachIn(DEVICE_MODES),
        adapter_labels => Crosses::Values(any_key),
        hearing_aids => Crosses::Yes,
        le_audio_low_latency => Crosses::Yes,
        le_fast_realign => Crosses::Yes,
        le_relink_via_classic => Crosses::Yes,
        codec_test_stability_secs => Crosses::Yes,
        auto_codec => Crosses::Yes,
        max_media_payload => Crosses::Yes,
        // KikuLink UI style, glass, and Island preferences (window-side, non-privileged)
        ui_style => Crosses::Yes,
        glass_backdrop => Crosses::Yes,
        glass_tone => Crosses::Yes,
        glass_opacity => Crosses::Yes,
        island_enabled => Crosses::Yes,
        island_peek => Crosses::Yes,
        island_metrics => Crosses::Yes,
        island_display => Crosses::Yes,
        island_x => Crosses::Yes,
        island_y => Crosses::Yes,
        island_hotkey => Crosses::Yes,
        island_menu => Crosses::Yes,
        island_always_on_top => Crosses::Yes,
        island_exclude_capture => Crosses::Yes,
        island_media => Crosses::Yes,
        island_media_layout => Crosses::Yes,
        island_media_artwork_tint => Crosses::Yes,
        island_media_auto_expand => Crosses::Yes,
        island_click_through => Crosses::Yes,
        island_accent_sync => Crosses::Yes,
        notifications_enabled => Crosses::Yes,
        battery_critical_percent => Crosses::Yes,
        notify_stream_error => Crosses::Yes,
        notify_mic_failed => Crosses::Yes,
        notify_disconnected => Crosses::Yes,
        notify_crash => Crosses::Yes,
        connect_hotkey => Crosses::Yes,
        low_latency_hotkey => Crosses::Yes,
        eq_cycle_hotkey => Crosses::Yes,
        mic_mute_hotkey => Crosses::Yes,
        auto_connect_paired => Crosses::Yes,
        fallback_output_id => Crosses::Yes,
        fallback_output_name => Crosses::Yes,
        signal_alert_enabled => Crosses::Yes,
        signal_alert_threshold => Crosses::Yes,
        eq_enabled => Crosses::Yes,
        eq_preset => Crosses::Yes,
        match_source => Crosses::Yes,
        idle_disconnect_minutes => Crosses::Yes,
        mic_ducking_enabled => Crosses::Yes,
        mic_ducking_percent => Crosses::Yes,
        app_rules => Crosses::EachIn(APP_RULE),
        ui_priority => Crosses::Yes,
        background_eco_qos => Crosses::Yes,
        ui_idle_exit_minutes => Crosses::Yes,
        // Admin-gated, network, telemetry, or secret settings never cross from user data
        lm_studio_url => Crosses::No,
        lm_studio_model => Crosses::No,
        lm_studio_api_key => Crosses::No,
        auto_restore_driver => Crosses::No,
        process_priority => Crosses::No,
        disable_power_throttling => Crosses::No,
        dynamic_streaming_boost => Crosses::No,
        battery_eco_mode => Crosses::No,
        share_compat_data => Crosses::No,
        // Not a key of its own: the keys this version does not know, which
        // have no row. A later version could give one a meaning.
        other as "" => Crosses::No,
    }
}

crossing! {
    /// Developer mode's overrides of the codec and the stream: they change
    /// only what KikuLink plays, and the service takes them from anyone
    OVERRIDES for DevOverrides {
        rtp_marker => Crosses::Yes,
        // Audio in the log
        packet_dump => Crosses::No,
        aac_config_bitrate0 => Crosses::Yes,
        aac_bitrate_kbps => Crosses::Yes,
        aac_no_peak => Crosses::Yes,
        aac_no_afterburner => Crosses::Yes,
        aac_latm_v0 => Crosses::Yes,
        auto_codec_settings => Crosses::Yes,
        match_source => Crosses::Yes,
        ignore_sink_max => Crosses::Yes,
        queue_max_wait_ms => Crosses::Yes,
        encode_at_send => Crosses::Yes,
        keep_bitrate_on_slow_link => Crosses::Yes,
        auto_mic_tick_poll => Crosses::Yes,
        abr_extended => Crosses::Yes,
        controller_media_max => Crosses::Yes,
        silence_behind => Crosses::Yes,
        idle_suspend_secs => Crosses::Yes,
        lhdcv5_bitrate_kbps => Crosses::Yes,
        opus_bitrate_kbps => Crosses::Yes,
        opus05_bitrate_kbps => Crosses::Yes,
        media_flush_off => Crosses::Yes,
        low_latency_capture => Crosses::Yes,
        leave_bad_channels => Crosses::Yes,
        short_call_buffer => Crosses::Yes,
    }
}

crossing! {
    /// Developer mode's features: the ones that only show a screen or shape
    /// the sound cross
    FEATURES for DevFeatures {
        crossfeed => Crosses::Yes,
        // Shows the page the service was added on, once developer mode is on
        // again. What that page turns on is reset.
        peripherals => Crosses::Yes,
        afh_blend => Crosses::No,
        developer_codecs => Crosses::Yes,
        pairing_keys => Crosses::No,
        chip_tools => Crosses::No,
        receiver_test => Crosses::No,
        auracast => Crosses::No,
        tws => Crosses::Yes,
        measure => Crosses::Yes,
        services => Crosses::Yes,
        // The PC as a speaker that other devices connect to
        a2dp_sink => Crosses::No,
        le_audio_sink => Crosses::No,
        multi_output => Crosses::No,
        tray_battery => Crosses::Yes,
        realtek_package_patch => Crosses::No,
        pc_link => Crosses::No,
        gaia => Crosses::No,
        rate_test => Crosses::No,
        virtual_keyboard => Crosses::No,
        hid_as_usb => Crosses::No,
        hid_xbox360 => Crosses::No,
        own_cable => Crosses::No,
        media_keys => Crosses::No,
        codec_test => Crosses::No,
    }
}

crossing! {
    /// A device's modes
    DEVICE_MODES for DeviceModes {
        default => Crosses::Yes,
        classic_off => Crosses::Yes,
        le_off => Crosses::Yes,
        codecs_off => Crosses::Yes,
        eq_off => Crosses::Yes,
        no_auto_connect => Crosses::Yes,
    }
}

crossing! {
    GAIA for GaiaSettings {
        eq_source => Crosses::Yes,
        anc_source => Crosses::Yes,
    }
}

crossing! {
    /// What the move does with each value of a device's profile
    PROFILE for Profile {
        name => Crosses::Yes,
        device_address => Crosses::Yes,
        device_name => Crosses::Yes,
        codec => Crosses::Yes,
        quality => Crosses::Yes,
        abr => Crosses::Yes,
        lhdcv5_low_latency => Crosses::Yes,
        earbuds_low_latency => Crosses::Yes,
        aptxad_source_timed => Crosses::Yes,
        codec_fallback => Crosses::Yes,
        codec_forced => Crosses::Yes,
        unlisted_options => Crosses::Yes,
        sample_rate => Crosses::Yes,
        bit_depth => Crosses::Yes,
        capture_mode => Crosses::Yes,
        audio_device_id => Crosses::Yes,
        audio_device_name => Crosses::Yes,
        auto_switch_device => Crosses::Yes,
        app_exe => Crosses::Yes,
        app_name => Crosses::Yes,
        volume_sync => Crosses::Yes,
        volume_device_id => Crosses::Yes,
        volume_device_name => Crosses::Yes,
        max_media_payload => Crosses::Yes,
        sbc_bitpool => Crosses::Yes,
        sbcxq_bitpool => Crosses::Yes,
        sbc_min_bitpool => Crosses::Yes,
        sbcxq_min_bitpool => Crosses::Yes,
        sbc_blocks => Crosses::Yes,
        sbc_subbands => Crosses::Yes,
        sbc_allocation => Crosses::Yes,
        sbc_channel_mode => Crosses::Yes,
        le_audio => Crosses::Yes,
        hearing_aid => Crosses::Yes,
        hearing_aid_beside => Crosses::Yes,
        hearing_aid_delay_ms => Crosses::Yes,
        hearing_aid_volume => Crosses::Yes,
        le_low_latency => Crosses::Yes,
        le_game => Crosses::Yes,
        mic_gain_db => Crosses::Yes,
        le_preset => Crosses::Yes,
        le_call_preset => Crosses::Yes,
        le_call_game => Crosses::Yes,
        le_mic_preset => Crosses::Yes,
        le_swap_channels => Crosses::Yes,
        le_alone_channel => Crosses::Yes,
        headset_mic => Crosses::Yes,
        // The service would write such a file as SYSTEM, and refuses the
        // profile from its clients (the core program's rules)
        mic_device_id => Crosses::If(names_no_wav_file),
        mic_device_name => Crosses::Yes,
        mic_muted => Crosses::Yes,
        mic_default_input => Crosses::Yes,
        mic_auto_ignore => Crosses::Yes,
        voice_codec => Crosses::Yes,
        mic_rate => Crosses::Yes,
        le_mic_side => Crosses::Yes,
        mic_processing => Crosses::Each(MIC_PROCESSING),
        call_mic_processing => Crosses::EachIn(MIC_PROCESSING),
        codec_settings => Crosses::EachIn(CODEC_VALUES),
        codec_order => Crosses::Yes,
        media_eq => Crosses::Each(MEDIA_EQ),
        call_media_eq => Crosses::EachIn(MEDIA_EQ),
        crossfeed => Crosses::Each(CROSSFEED),
        channel_balance => Crosses::Each(CHANNEL_BALANCE),
        volume_ramp => Crosses::Each(VOLUME_RAMP),
        stable_device_ids => Crosses::Values(any_key),
        // The codec options without a field of their own; no other key
        other as "" => Crosses::CodecOptions,
    }
}

crossing! {
    /// One codec's settings in a profile
    CODEC_VALUES for CodecValues {
        quality => Crosses::Yes,
        sample_rate => Crosses::Yes,
        bit_depth => Crosses::Yes,
        abr => Crosses::Yes,
        lhdcv5_low_latency => Crosses::Yes,
        aptxad_source_timed => Crosses::Yes,
        sbc_bitpool => Crosses::Yes,
        sbcxq_bitpool => Crosses::Yes,
        sbc_min_bitpool => Crosses::Yes,
        sbcxq_min_bitpool => Crosses::Yes,
        sbc_blocks => Crosses::Yes,
        sbc_subbands => Crosses::Yes,
        sbc_allocation => Crosses::Yes,
        sbc_channel_mode => Crosses::Yes,
        unlisted_options => Crosses::Yes,
        // The codec options without a field of their own; no other key
        other as "" => Crosses::CodecOptions,
    }
}

crossing! {
    MIC_PROCESSING for MicProcessing {
        enabled => Crosses::Yes,
        gain_db => Crosses::Yes,
        suppression => Crosses::Yes,
        gate_db => Crosses::Yes,
        compressor => Crosses::Yes,
        // The old switch, which older profiles are read with
        + "noise_suppression" => Crosses::Yes,
    }
}

crossing! {
    MEDIA_EQ for MediaEq {
        enabled => Crosses::Yes,
        bands => Crosses::EachIn(EQ_BAND),
    }
}

crossing! {
    EQ_BAND for EqBand {
        frequency => Crosses::Yes,
        gain => Crosses::Yes,
        q => Crosses::Yes,
        band_type => Crosses::Yes,
    }
}

crossing! {
    CROSSFEED for CrossfeedSetting {
        enabled => Crosses::Yes,
        preset => Crosses::Yes,
    }
}

crossing! {
    APP_RULE for AppRule {
        app_exe => Crosses::Yes,
        app_name => Crosses::Yes,
        eq_preset => Crosses::Yes,
        low_latency => Crosses::Yes,
    }
}

crossing! {
    CHANNEL_BALANCE for ChannelBalance {
        balance => Crosses::Yes,
        mono => Crosses::Yes,
        swap_lr => Crosses::Yes,
    }
}

crossing! {
    VOLUME_RAMP for VolumeRamp {
        enabled => Crosses::Yes,
        idle_seconds => Crosses::Yes,
        ramp_ms => Crosses::Yes,
        start_percent => Crosses::Yes,
        arm_on_connect => Crosses::Yes,
    }
}

fn any_key(_: &str) -> bool {
    true
}

fn is_hotkey(key: &str) -> bool {
    ipc::HotkeyAction::ALL.iter().any(|a| a.as_str() == key)
}

/// No fields in it, so there is nothing that a table would have to name
fn plain(v: &Value) -> bool {
    match v {
        Value::Object(_) => false,
        Value::Array(a) => a.iter().all(|v| !v.is_object() && !v.is_array()),
        _ => true,
    }
}

/// `from` with only what `table` lets cross; the rest as in `defaults`
/// (left out where a default is not written)
fn crossed(from: &Map<String, Value>, defaults: &Map<String, Value>, table: &[(&str, Crosses)]) -> Map<String, Value> {
    let empty = Map::new();
    let mut out = Map::new();
    for (key, crosses) in table {
        let mine = from.get(*key);
        let default = defaults.get(*key);
        let value = match crosses {
            Crosses::Yes => mine.filter(|v| plain(v)).cloned(),
            Crosses::If(passes) => mine.filter(|v| plain(v) && passes(v)).or(default).cloned(),
            Crosses::No => default.cloned(),
            Crosses::Each(fields) => match mine.and_then(Value::as_object) {
                Some(m) => {
                    let defaults = default.and_then(Value::as_object).unwrap_or(&empty);
                    Some(Value::Object(crossed(m, defaults, fields)))
                }
                // serde also reads a struct from a list
                None => default.cloned(),
            },
            Crosses::EachIn(fields) => {
                let one = |v: &Value| Some(Value::Object(crossed(v.as_object()?, &empty, fields)));
                match mine {
                    Some(Value::Array(a)) => Some(a.iter().filter_map(one).collect()),
                    Some(Value::Object(o)) => Some(o.iter().filter_map(|(k, v)| Some((k.clone(), one(v)?))).collect()),
                    _ => default.cloned(),
                }
            }
            Crosses::Values(passes) => mine.and_then(Value::as_object).map(|o| {
                o.iter().filter(|(k, v)| passes(k) && plain(v)).map(|(k, v)| (k.clone(), v.clone())).collect()
            }),
            Crosses::CodecOptions => {
                for def in crate::profiles::untyped_options() {
                    let value = from.get(def.key).and_then(|v| crate::profiles::option_from_json(def, v));
                    if let Some(v) = value {
                        out.insert(def.key.to_owned(), crate::profiles::option_to_json(&v));
                    }
                }
                None
            }
        };
        if let Some(v) = value {
            out.insert((*key).to_owned(), v);
        }
    }
    out
}

/// settings.json with only what may cross into the service ([`SETTINGS`]).
/// Must read as the settings.
fn settings(data: &[u8]) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_slice(data).ok()?;
    serde_json::from_value::<Settings>(v.clone()).ok()?;
    let Ok(Value::Object(defaults)) = serde_json::to_value(Settings::default()) else { return None };
    serde_json::to_vec_pretty(&crossed(v.as_object()?, &defaults, SETTINGS)).ok()
}

/// profiles.json with only what may cross into the service ([`PROFILE`]).
/// Every profile must read as one.
fn profiles(data: &[u8]) -> Option<Vec<u8>> {
    const MAX_PROFILES: usize = 1000;
    let v: Value = serde_json::from_slice(data).ok()?;
    let list = v.get("profiles")?.as_array()?;
    if list.len() > MAX_PROFILES {
        return None;
    }
    let mut out = Vec::new();
    for p in list {
        serde_json::from_value::<Profile>(p.clone()).ok()?;
        out.push(Value::Object(crossed(p.as_object()?, &Map::new(), PROFILE)));
    }
    serde_json::to_vec_pretty(&serde_json::json!({ "profiles": out })).ok()
}

/// As voice::resolve_mic_output tells a file from a device
fn names_no_wav_file(output: &Value) -> bool {
    output.as_str().is_some_and(|o| !o.trim().to_ascii_lowercase().ends_with(".wav"))
}

/// link_keys.txt rebuilt from its valid lines only ("XX-XX-XX-XX-XX-XX
/// <32 hex digits> <type>", bt_store::link_keys' format); None when a line
/// is neither that, a comment nor empty
fn link_keys(data: &[u8]) -> Option<Vec<u8>> {
    const MAX_KEYS: usize = 32;
    let t = text(data)?;
    let mut out = String::from("# BTstack link key database \u{2014} do not edit while app is running\n");
    let mut keys = 0;
    for line in t.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (addr, key, ty) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || !is_addr(addr) || key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // HCI link key types 0..=8
        let ty: u8 = ty.parse().ok().filter(|t| *t <= 8)?;
        keys += 1;
        if keys > MAX_KEYS {
            return None;
        }
        out.push_str(&format!("{} {} {ty}\n", addr.to_ascii_uppercase(), key.to_ascii_lowercase()));
    }
    Some(out.into_bytes())
}

fn is_addr(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 17
        && b.iter().enumerate().all(|(i, c)| if i % 3 == 2 { *c == b'-' || *c == b':' } else { c.is_ascii_hexdigit() })
}

/// le_audio_bonds.tlv: "BTstack\0", then entries of a big-endian tag and
/// length and the value, to the last byte (bt_store::le_bond_file)
fn tlv(data: &[u8]) -> bool {
    const MAX_VALUE: usize = 2048;
    if data.len() < 8 || &data[..8] != b"BTstack\0" {
        return false;
    }
    let mut at = 8;
    while at < data.len() {
        if at + 8 > data.len() {
            return false;
        }
        let len = u32::from_be_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        at += 8;
        if len > MAX_VALUE || at + len > data.len() {
            return false;
        }
        at += len;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths;
    use session_host::migration::to_hex;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> TempDir {
            let d = std::env::temp_dir().join(format!("kikulink-service-data-{name}-{}", std::process::id()));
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

    fn rel(root: &Path, p: &Path) -> String {
        p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn every_file_of_the_layout_has_a_place() {
        let r = Path::new(r"C:\root");
        let day = "2026-11-22";
        let files = [
            paths::settings_file(r),
            paths::profiles_file(r),
            paths::eq_presets_file(r),
            paths::capture_file(r, "20261122_101010"),
            paths::auracast_code_file(r),
            paths::driver_packages_file(r),
            paths::pairing_dir(r).join(crate::asha::KNOWN_FILE),
            paths::pairing_dir(r).join(crate::asha::VOLUMES_FILE),
            paths::pairing_dir(r).join(bt_store::asha_pairs::FILE_NAME),
            paths::devices_file(r),
            paths::le_devices_file(r),
            paths::le_sets_file(r),
            paths::device_codecs_file(r),
            paths::device_services_file(r),
            crate::hid::devices_file(r),
            crate::hid::descriptors_dir(r).join("x.bin"),
            paths::link_keys_file(r),
            paths::le_bonds_file(r),
            bt_store::le_bond_file::adapter_file(&paths::le_bonds_file(r), &[0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6]),
            bt_store::link_keys::adapter_file(&paths::link_keys_file(r), &[0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6]),
            paths::pairing_dir(r).join("le_audio_csip.txt"),
            paths::pairing_dir(r).join(bt_store::le_gatt_cache::FILE_NAME),
            paths::windows_le_keys_file(r),
            paths::repair_backup_file(r),
            paths::keys_for_windows_file(r),
            paths::replaced_windows_keys_file(r),
            paths::adapter_caps_file(r),
            paths::driver_record_file(r, "USB\\VID_1"),
            r.join("firmware").join("rtl8761bu_fw.bin"),
            paths::core_log_file(r, day),
            paths::driver_log_file(r, day),
            paths::verbose_file(r),
            paths::recorder_dir(r).join("hci-1.pklg"),
            paths::crash_dir(r).join("kikulink-core-1.txt"),
            paths::probe_dir(r).join("p.json"),
            paths::bundles_dir(r).join("b.zip"),
            paths::backup_v1_dir(r).join("settings.json"),
            paths::profiles_backup_file(r),
        ];
        for p in &files {
            let e = classify(&rel(r, p)).unwrap_or_else(|| panic!("{} has no place", rel(r, p)));
            assert_eq!(e.place, Place::Machine, "{}", rel(r, p));
        }
        // The window's own files stay with the user
        assert_eq!(classify(&rel(r, &paths::ui_log_file(r, day))).unwrap().place, Place::User);
        assert_eq!(classify("logs/crash/kikulink-ui-20261122.txt").unwrap().place, Place::User);
        assert_eq!(classify("logs/crash/kikulink-core-20261122.txt").unwrap().place, Place::Machine);
        // The keyboard and mouse files need the elevated confirmation
        for p in [crate::hid::devices_file(r), crate::hid::descriptors_dir(r).join("x.bin")] {
            assert_eq!(classify(&rel(r, &p)).unwrap().moved, Moved::NeedsConsent);
        }
        assert!(classify("other.txt").is_none());
    }

    /// A file added to crate::paths needs a row in CLASSIFICATION: every
    /// name joined to the root or to one of its folders is looked up
    #[test]
    fn every_file_name_in_paths_has_a_place() {
        let source = include_str!("paths.rs");
        let source = source.split("#[cfg(test)]").next().unwrap();
        let folders = [
            ("config", ""),
            ("devices_dir(config)", "devices/"),
            ("pairing_dir(config)", "pairing/"),
            ("adapters_dir(config)", "adapters/"),
        ];
        let mut found = 0;
        for (folder, below) in folders {
            for rest in source.split(&format!("{folder}.join(\"")).skip(1) {
                let name = rest.split('"').next().unwrap();
                // A folder: its files are looked up on their own
                if !name.contains('.') {
                    continue;
                }
                found += 1;
                assert!(classify(&format!("{below}{name}")).is_some(), "{below}{name} has no place");
            }
        }
        assert!(found > 20, "{found}");
    }

    #[test]
    fn the_move_takes_exactly_the_agents_list() {
        // The agent's list, and each adapter's LE bonds beside the list's
        let moved: Vec<&str> = CLASSIFICATION
            .iter()
            .filter(|e| e.moved == Moved::Yes && e.path != ADAPTER_LE_BONDS)
            .map(|e| e.path)
            .collect();
        let list: Vec<&str> = Item::ALL.iter().map(|i| i.relative_path()).collect();
        assert_eq!(moved, list);
        let r = Path::new(r"C:\root");
        let adapter = bt_store::le_bond_file::adapter_file(&item_path(r, Item::LeBonds), &[0xA1; 6]);
        assert_eq!(rel(r, &adapter), format!("{ADAPTER_LE_BONDS}A1A1A1A1A1A1.tlv"));
        assert_eq!(classify(&rel(r, &adapter)).unwrap().moved, Moved::Yes);
        // The devices that turned a derived key down stay with the user
        assert_eq!(classify("pairing/link_keys_refused.txt").unwrap().moved, Moved::No);
        assert_eq!(
            session_host::migration::adapter_of_le_bonds_file(adapter.file_name().unwrap().to_str().unwrap()),
            Some("A1A1A1A1A1A1".into())
        );
        // The same places as crate::paths
        assert_eq!(item_path(r, Item::Settings), paths::settings_file(r));
        assert_eq!(item_path(r, Item::Profiles), paths::profiles_file(r));
        assert_eq!(item_path(r, Item::EqPresets), paths::eq_presets_file(r));
        assert_eq!(item_path(r, Item::Devices), paths::devices_file(r));
        assert_eq!(item_path(r, Item::LeDevices), paths::le_devices_file(r));
        assert_eq!(item_path(r, Item::LeSets), paths::le_sets_file(r));
        assert_eq!(item_path(r, Item::DeviceCodecs), paths::device_codecs_file(r));
        assert_eq!(item_path(r, Item::DeviceServices), paths::device_services_file(r));
        assert_eq!(item_path(r, Item::LinkKeys), paths::link_keys_file(r));
        assert_eq!(item_path(r, Item::LeBonds), paths::le_bonds_file(r));
        assert_eq!(item_path(r, Item::LeCsip), paths::pairing_dir(r).join("le_audio_csip.txt"));
        assert_eq!(item_path(r, Item::WindowsLeKeys), paths::windows_le_keys_file(r));
        // Every secret file is one bt_host encrypts
        for i in Item::ALL {
            assert_eq!(i.secret(), i.relative_path().starts_with("pairing/"), "{i:?}");
        }
    }

    fn data(item: Item, bytes: &[u8]) -> Entry {
        Entry { item, found: Found::Data { hex: to_hex(bytes) } }
    }

    const KEY_LINE: &str = "00-A2-D0-00-00-02 00112233445566778899aabbccddeeff 4\n";

    fn sample() -> Vec<Entry> {
        vec![
            data(Item::Settings, br#"{"language":"de","hid_host":true,"debug_mode":true,"remote_sink":"10.0.0.1","dev_debug":{"mtk_command":"FD98 08 01"}}"#),
            data(Item::Profiles, br#"{"profiles":[{"name":"p1"}]}"#),
            data(Item::Devices, b"00:A2:D0:00:00:02|Headphones\n"),
            data(Item::LinkKeys, KEY_LINE.as_bytes()),
            data(Item::LeBonds, b"BTstack\0\0BTD\0\0\0\x02ab"),
            Entry { item: Item::LeCsip, found: Found::Missing },
        ]
    }

    #[test]
    fn the_move_checks_encrypts_and_records() {
        crate::os_hooks::os();
        let t = TempDir::new("move");
        let root = &t.0;
        let out = migrate(root, || Ok(sample())).unwrap();
        assert_eq!(out.taken, 5);
        assert_eq!(out.refused, 0);
        assert_eq!(out.missing, Item::ALL.len() - 5);
        // The feature is off, the experiments gone and the admin-class
        // settings back at their defaults; the rest kept
        let s: serde_json::Value = serde_json::from_slice(&std::fs::read(paths::settings_file(root)).unwrap()).unwrap();
        assert_eq!(s["hid_host"], false);
        assert_eq!(s["debug_mode"], false);
        assert_eq!(s["language"], "de");
        assert_eq!(s["remote_sink"], "");
        assert!(s.get("dev_debug").is_none());
        // Secrets encrypted for this process's scope, readable by the stack
        let on_disk = std::fs::read(paths::link_keys_file(root)).unwrap();
        assert!(os_api::secrets::is_encrypted(&on_disk));
        let keys = bt_store::link_keys::FileLinkKeyStore::open(&paths::link_keys_file(root));
        assert_eq!(keys.entries().len(), 1);
        assert!(os_api::secrets::is_encrypted(&std::fs::read(paths::le_bonds_file(root)).unwrap()));
        assert!(root.join(MARKER).is_file());
        // Never twice: the agent is not even asked
        let again = migrate(root, || -> Result<Vec<Entry>, String> { panic!("asked again") }).unwrap();
        assert!(again.already_done);
    }

    /// The admin-class settings of the user's file, GAIA's choices and the
    /// local AI endpoint among them, do not move into the service folder
    #[test]
    fn admin_settings_do_not_move_into_the_service_folder() {
        let raw = br#"{"language":"th","auto_restore_driver":true,"share_compat_data":true,"gaia":{"eq_source":"kikulink","anc_source":"kikulink"},"lm_studio_url":"https://example.invalid","lm_studio_model":"m","lm_studio_api_key":"sk-local"}"#;
        let out = check(Item::Settings, raw).unwrap();
        let s: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(s["language"], "th");
        assert_eq!(s["auto_restore_driver"], false);
        assert_eq!(s["share_compat_data"], false);
        assert_eq!(s["gaia"]["eq_source"], "both");
        assert_eq!(s["gaia"]["anc_source"], "gaia");
        assert!(s.get("lm_studio_url").is_none());
        assert!(s.get("lm_studio_model").is_none());
        assert!(s.get("lm_studio_api_key").is_none());
    }

    /// The names in the tables are those of settings.json: every key it is
    /// written with has a row
    #[test]
    fn every_key_of_the_settings_file_has_a_row() {
        crate::os_hooks::os();
        let rows = |table: &[(&'static str, Crosses)]| table.iter().map(|(key, _)| *key).collect::<Vec<_>>();
        let check = |v: Value, table: &[(&'static str, Crosses)], unwritten: &[&str]| {
            let v = v.as_object().unwrap().clone();
            let rows = rows(table);
            for key in v.keys() {
                assert!(rows.contains(&key.as_str()), "{key} has no row");
            }
            let missing: Vec<&str> = rows.into_iter().filter(|key| !v.contains_key(*key)).collect();
            assert_eq!(missing, unwritten);
        };
        // Read from old files only, or not written while they are empty
        let unwritten = [
            "device_options",
            "crossfeed",
            "dev_vendors",
            "dev_debug",
            "stable_device_ids",
            "device_modes",
            "adapter_labels",
            "max_media_payload",
            "",
        ];
        check(serde_json::to_value(Settings::default()).unwrap(), SETTINGS, &unwritten);
        check(serde_json::to_value(DevOverrides::default()).unwrap(), OVERRIDES, &[]);
        check(serde_json::to_value(DevFeatures::default()).unwrap(), FEATURES, &[]);
    }

    /// A key without a row does not cross, at any depth of a profile;
    /// everything else does
    #[test]
    fn a_profile_crosses_by_its_rows_only() {
        crate::os_hooks::os();
        let values = |later: bool| {
            let mut card = serde_json::json!({"quality": "sq", "sample_rate": 48000, "sbc_bitpool": 40 });
            let mut mic = serde_json::json!({"enabled": true, "gain_db": 3, "noise_suppression": true, "gate_db": -50});
            let mut band =
                serde_json::json!({"frequency": 100.0, "gain": 2.0, "q": 1.0, "band_type": dsp::BandType::LowShelf});
            let mut crossfeed = serde_json::json!({"enabled": true, "preset": "strong"});
            if later {
                for v in [&mut card, &mut mic, &mut band, &mut crossfeed] {
                    v["a_later_key"] = serde_json::json!({"run": "x"});
                }
            }
            let mut eq = serde_json::json!({"enabled": true, "bands": [band]});
            let mut p = serde_json::json!({
                "name": "a", "device_address": "00:A2:D0:00:00:02", "codec": "aac", "headset_mic": "auto",
                "capture_mode": "virtual", "audio_device_id": "{x}", "max_media_payload": 1023, "mic_muted": true,
                "codec_order": ["aac", "ldac"], "stable_device_ids": {"{x}": "y"}, "crossfeed": crossfeed,
                "mic_processing": mic, "call_mic_processing": {"msbc": mic}, "codec_settings": {"ldac": card} });
            if later {
                eq["a_later_key"] = 1.into();
                p["a_later_key"] = 1.into();
                p["mute"] = serde_json::json!({"a": 1});
            }
            p["media_eq"] = eq.clone();
            p["call_media_eq"] = serde_json::json!({ "msbc": eq });
            p
        };
        let cross = |p: &Value| -> Value {
            let mut file = serde_json::json!({ "profiles": [p] });
            file["a_later_key"] = 1.into();
            serde_json::from_slice(&check(Item::Profiles, file.to_string().as_bytes()).unwrap()).unwrap()
        };
        assert_eq!(cross(&values(true)), serde_json::json!({ "profiles": [values(false)] }));
        // A codec option beside the others, of the right kind only (no codec
        // has one now)
        for def in crate::profiles::untyped_options() {
            let value = match def.kind {
                codec::OptionKind::Bool => Value::from(true),
                codec::OptionKind::Int => Value::from(3),
                codec::OptionKind::Text => Value::from("x"),
            };
            let good = serde_json::json!({"name": "a", def.key: value});
            assert_eq!(cross(&good)["profiles"][0], good);
            let bad = serde_json::json!({"name": "a", def.key: {"run": 1}});
            assert_eq!(cross(&bad)["profiles"][0], serde_json::json!({"name": "a"}));
        }
        assert_eq!(check(Item::Profiles, br#"{"profiles": [{"codec_order": 1}]}"#), None);
        // Each name in the tables is a key of the file
        let written = serde_json::to_value(Profile::default()).unwrap();
        for key in written.as_object().unwrap().keys() {
            assert!(PROFILE.iter().any(|(row, _)| row == key), "{key} has no row");
        }
    }

    #[test]
    fn nested_settings_cross_by_their_rows_only() {
        crate::os_hooks::os();
        let cross = |v: Value| -> Value {
            serde_json::from_slice(&check(Item::Settings, v.to_string().as_bytes()).unwrap()).unwrap()
        };
        let v = cross(serde_json::json!({
            "gaia": {"eq_source": "both", "a_later_key": 1},
            "device_modes": {"00:A2:D0:00:00:02": {"le_off": true, "codecs_off": ["sbc"], "a_later_key": 1}},
            "device_options": {"00:A2:D0:00:00:02": {"a_later_key": 1}},
            "hotkeys": {"volume_up": "Ctrl+Up", "a_later_key": "Ctrl+X"},
        }));
        assert_eq!(v["gaia"], serde_json::json!({"eq_source": "both"}));
        assert_eq!(
            v["device_modes"],
            serde_json::json!({"00:A2:D0:00:00:02": {"le_off": true, "codecs_off": ["sbc"]}})
        );
        assert_eq!(v["hotkeys"], serde_json::json!({"volume_up": "Ctrl+Up"}));
        assert_eq!(v.get("device_options"), None);
    }

    /// The user's settings after the move
    fn moved(settings: Value) -> Settings {
        serde_json::from_slice(&check(Item::Settings, settings.to_string().as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn what_reaches_past_the_stream_does_not_cross() {
        crate::os_hooks::os();
        let s = moved(serde_json::json!({
            "debug_mode": true,
            "hid_host": true,
            "own_driver": true,
            "remote_sink": "10.0.0.1",
            "shared_radio_enabled": true,
            "shared_radio_adapter": "0A12:0001",
            "shared_radio_all": true,
            "shared_radio_voice": true,
            "shared_radio_peers": [{"address": "00:A2:D0:00:00:02"}],
            "dev_vendors": {"oppo": {"mode": "always", "options": []}},
            "dev_log": {"keep_days": 300, "always_verbose": "trace", "capture_private": true, "capture_audio": true},
            "dev_debug": {"mtk_register": "40 02 1 2", "le_keys_to_windows": true},
            "dev_overrides": {"packet_dump": true, "aac_bitrate_kbps": 256},
            "dev_features": {
                "crossfeed": true, "peripherals": true, "pairing_keys": true, "receiver_test": true,
                "a2dp_sink": true, "le_audio_sink": true, "pc_link": true, "multi_output": true,
                "virtual_keyboard": true, "hid_as_usb": true, "hid_xbox360": true, "own_cable": true, "tws": true
            },
            "pc_link": {
                "role": "receive", "port": 5000, "mic_output": "C:\\x.wav",
                "paired": [{"id": "0123456789abcdef0123456789abcdef", "name": "PC"}]
            },
            "stable_device_ids": {"a": "b"},
            "a_later_key": true
        }));
        let kept = Settings {
            dev_overrides: DevOverrides { aac_bitrate_kbps: 256, ..DevOverrides::default() },
            dev_features: DevFeatures { crossfeed: true, peripherals: true, tws: true, ..DevFeatures::default() },
            ..Settings::default()
        };
        // Not in the file: read with what an old file means by it
        let absent = moved(serde_json::json!({}));
        let kept = Settings {
            schema_version: absent.schema_version,
            setup_done: absent.setup_done,
            cables_dialog_shown: absent.cables_dialog_shown,
            le_audio_experimental: absent.le_audio_experimental,
            le_mode: absent.le_mode,
            ..kept
        };
        assert_eq!(s, kept);
        // A struct written as a list does not get past the rows
        assert_eq!(
            moved(serde_json::json!({"dev_features": [true, true, true, true, true]})).dev_features,
            DevFeatures::default()
        );
    }

    #[test]
    fn ordinary_settings_cross_as_they_are() {
        crate::os_hooks::os();
        let s = Settings {
            language: "ja".into(),
            theme: "light".into(),
            start_with_windows: true,
            hotkeys: [("resync".to_owned(), "ctrl+alt+r".to_owned())].into(),
            saved_volumes: [("00:A2:D0:00:00:02".to_owned(), 40)].into(),
            mute_output: true,
            volume_mixer: true,
            adapter_id: r"USB\VID_0BDA&PID_8771\1".into(),
            adapter_labels: [("00:A2:D0:00:00:01".to_owned(), "Desk".to_owned())].into(),
            last_profile: "Headphones | LDAC".into(),
            hearing_aids: true,
            auto_codec: false,
            ..Settings::default()
        };
        assert_eq!(moved(serde_json::to_value(&s).unwrap()), s);
    }

    /// The firmware files stay with the user, so the adapter goes back to
    /// Automatic: a chip chosen by hand would wait for a file that is not
    /// there
    #[test]
    fn a_firmware_choice_without_its_files_does_not_cross() {
        crate::os_hooks::os();
        assert_eq!(classify("firmware/").unwrap().moved, Moved::No);
        let chosen = [
            serde_json::json!({"bt_chip_pid": 0x8771, "bt_chip_fw_stem": "rtl8761bu", "realtek_custom_firmware": true}),
            serde_json::json!({"bt_chip_pid": bt_chips::chips::CUSTOM_CHIP_PID}),
            serde_json::json!({"bt_chip_fw_stem": "rtl8723bu"}),
        ];
        for file in chosen {
            let s = moved(file);
            assert!(bt_chips::chips::is_auto_chip(s.bt_chip_pid, &s.bt_chip_fw_stem));
            assert!(!s.realtek_custom_firmware);
        }
    }

    /// A forged file with every option that is reset turned on, one by one
    /// from the tables, and paths where names belong: the service starts with
    /// its defaults for all of them
    #[test]
    fn nothing_of_a_forged_file_crosses() {
        crate::os_hooks::os();
        /// Something else than the default, of the same kind
        fn other(v: &Value) -> Value {
            match v {
                Value::Bool(b) => Value::Bool(!b),
                Value::Number(_) => Value::from(1),
                Value::String(_) => Value::from("forged"),
                Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), other(v))).collect(),
                other => other.clone(),
            }
        }
        /// Keys that a default file does not have, and lists: a value of
        /// each that reads
        fn sample(key: &str) -> Option<Value> {
            Some(match key {
                "dev_vendors" => serde_json::json!({"oppo": {"mode": "always", "options": []}}),
                "dev_debug" => serde_json::json!({"mtk_command": "01 02", "le_keys_to_windows": true}),
                "device_options" => serde_json::json!({"a": 1}),
                "stable_device_ids" => serde_json::json!({"a": "b"}),
                "shared_radio_peers" => serde_json::json!([{"address": "00:A2:D0:00:00:02"}]),
                _ => return None,
            })
        }
        fn forge(table: &[(&str, Crosses)], defaults: &Map<String, Value>, reset: &mut usize) -> Map<String, Value> {
            let mut out = Map::new();
            for (key, crosses) in table {
                let value = match crosses {
                    Crosses::Each(fields) => Value::Object(forge(fields, defaults[*key].as_object().unwrap(), reset)),
                    Crosses::No if key.is_empty() => continue,
                    Crosses::No => {
                        *reset += 1;
                        let v = sample(key).unwrap_or_else(|| other(&defaults[*key]));
                        assert_ne!(Some(&v), defaults.get(*key), "{key} is not forged");
                        v
                    }
                    Crosses::Yes | Crosses::If(_) | Crosses::EachIn(_) | Crosses::Values(_) | Crosses::CodecOptions => {
                        continue;
                    }
                };
                out.insert((*key).to_owned(), value);
            }
            out
        }
        let defaults = serde_json::to_value(Settings::default()).unwrap();
        let mut reset = 0;
        let forged = forge(SETTINGS, defaults.as_object().unwrap(), &mut reset);
        assert!(reset > 25, "{reset}");
        // The service's settings without any file of the user
        let fresh = moved(serde_json::json!({}));
        for stem in [r"..\..\Users\x", r"C:\Users\Public\x"] {
            let mut file = forged.clone();
            file.insert("bt_chip_fw_stem".into(), stem.into());
            file.insert("a_later_key".into(), true.into());
            // It is what it claims to be: every option reads as forged
            let read: Settings = serde_json::from_value(file.clone().into()).unwrap();
            assert!(
                read.debug_mode
                    && read.hid_host
                    && read.own_driver
                    && read.shared_radio_enabled
                    && !read.dev_vendors.is_empty()
            );
            assert!(read.dev_overrides.packet_dump && read.dev_features.a2dp_sink && read.bt_chip_fw_stem == stem);
            assert_eq!(moved(file.into()), fresh, "{stem}");
        }
    }

    #[test]
    fn a_microphone_file_does_not_cross() {
        let data = serde_json::json!({"profiles": [
            {"name": "a", "mic_device_id": "C:\\Windows\\x.WAV "},
            {"name": "b", "mic_device_id": "{0.0.0.00000000}.{1234}"},
            {"name": "c"}
        ]});
        let v: Value = serde_json::from_slice(&check(Item::Profiles, data.to_string().as_bytes()).unwrap()).unwrap();
        assert_eq!(v["profiles"][0], serde_json::json!({"name": "a"}));
        for i in [1, 2] {
            assert_eq!(v["profiles"][i], data["profiles"][i]);
        }
    }

    /// The service was removed without its data and added again: no key for
    /// a keyboard on its list comes from the user's files
    #[test]
    fn the_keys_of_listed_keyboards_never_come_from_the_user() {
        crate::os_hooks::os();
        let t = TempDir::new("listed-keys");
        let root = &t.0;
        const KEYBOARD: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02];
        const BUDS: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x03];
        let bond = |addr: [u8; 6], ltk: u8| {
            let mut v = vec![0u8; 60];
            v[8..14].copy_from_slice(&addr);
            v[30..46].fill(ltk);
            v[56] = 16;
            v
        };
        let bonds = |list: &[Vec<u8>]| {
            let mut out = b"BTstack\0".to_vec();
            for (i, v) in (0u8..).zip(list) {
                out.extend([b'B', b'T', b'D', i, 0, 0, 0, v.len() as u8]);
                out.extend(v);
            }
            out
        };
        let adapter = |list: &[Vec<u8>]| AdapterLeBonds {
            adapter: "A1B2C3D4E5F6".into(),
            found: Found::Data { hex: to_hex(&bonds(list)) },
        };
        let waiting = |last: &str, ltk: u8| {
            format!(
                "00:A2:D0:00:00:{last} 1 C0:11:22:33:44:55 {} {} 16 0 {} 1 1\n",
                "07".repeat(16),
                format!("{ltk:02x}").repeat(16),
                "00".repeat(8)
            )
        };
        let first = Collected {
            entries: vec![
                data(Item::LinkKeys, KEY_LINE.as_bytes()),
                data(Item::LeBonds, &bonds(&[bond(KEYBOARD, 0x11)])),
                data(Item::WindowsLeKeys, waiting("02", 0x11).as_bytes()),
            ],
            adapter_le_bonds: vec![adapter(&[bond(KEYBOARD, 0x11)])],
        };
        migrate(root, || Ok(first)).unwrap();
        std::fs::create_dir_all(paths::devices_dir(root)).unwrap();
        std::fs::write(crate::hid::devices_file(root), "00:a2:d0:00:00:02|Keyboard|a later kind\n").unwrap();
        assert!(move_again(root).unwrap());
        let forged = format!("{}00:A2:D0:00:00:03 {} 4\n", KEY_LINE.replace("0011", "ffff"), "ab".repeat(16));
        let again = Collected {
            entries: vec![
                data(Item::LinkKeys, forged.as_bytes()),
                data(Item::LeBonds, &bonds(&[bond(BUDS, 0x33), bond(KEYBOARD, 0xFF)])),
                data(Item::WindowsLeKeys, (waiting("02", 0xFF) + &waiting("03", 0x33)).as_bytes()),
            ],
            adapter_le_bonds: vec![adapter(&[bond(KEYBOARD, 0xFF), bond(BUDS, 0x33)])],
        };
        assert_eq!(migrate(root, || Ok(again)).unwrap().replaced, 4);

        let keys = bt_store::link_keys::FileLinkKeyStore::open(&paths::link_keys_file(root));
        let key = |addr| keys.entries().iter().filter(|e| e.addr == addr).map(|e| e.key[0]).collect::<Vec<_>>();
        assert_eq!((key(KEYBOARD), key(BUDS)), (vec![0x00], vec![0xAB]));
        let shared = paths::le_bonds_file(root);
        let own = bt_store::le_bond_file::adapter_file(&shared, &[0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6]);
        for file in [shared, own] {
            let mut bonds: Vec<_> =
                bt_store::le_bond_file::read(&file).unwrap().iter().map(|b| (b.addr, b.ltk[0])).collect();
            bonds.sort_unstable();
            assert_eq!(bonds, [(KEYBOARD, 0x11), (BUDS, 0x33)]);
        }
        // A list that cannot be read stops the move: it would otherwise look
        // empty, and every keyboard's keys be replaced
        assert!(move_again(root).unwrap());
        let list = crate::hid::devices_file(root);
        let kept = std::fs::read(&list).unwrap();
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        let e = migrate(root, || -> Result<Collected, String> { panic!("nothing is asked for") }).unwrap_err();
        assert!(e.contains("keyboard and mouse list"), "{e}");
        assert!(!root.join(MARKER).exists());
        std::fs::remove_dir(&list).unwrap();
        std::fs::write(&list, kept).unwrap();

        let mut waiting: Vec<_> = bt_store::le_import::load(&paths::windows_le_keys_file(root))
            .iter()
            .map(|p| (p.classic, p.bond.ltk[0]))
            .collect();
        waiting.sort_unstable();
        assert_eq!(waiting, [(KEYBOARD, 0x11), (BUDS, 0x33)]);
    }

    /// A keyboard listed with a private address: its keys are saved under its
    /// identity address, and are its own all the same
    #[test]
    fn a_keyboard_listed_with_a_private_address_keeps_its_keys() {
        let t = TempDir::new("private");
        let root = &t.0;
        // The specification's example of a key and an address made with it
        const IRK: &str = "ec0234a357c8ad05341010a60a397d9b";
        const IDENTITY: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02];
        const BUDS: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x03];
        let bonds = |ltk: u8| {
            let mut out = b"BTstack\0".to_vec();
            for (i, addr, irk) in [(0, IDENTITY, from_hex(IRK).unwrap()), (1, BUDS, vec![5; 16])] {
                let mut v = vec![0u8; 60];
                v[8..14].copy_from_slice(&addr);
                v[14..30].copy_from_slice(&irk);
                v[30..46].fill(ltk);
                v[56] = 16;
                out.extend([b'B', b'T', b'D', i, 0, 0, 0, 60]);
                out.extend(v);
            }
            out
        };
        let sent = |ltk: u8| Collected {
            entries: vec![
                data(Item::LinkKeys, KEY_LINE.replace("0011", &format!("{ltk:02x}11")).as_bytes()),
                data(Item::LeBonds, &bonds(ltk)),
            ],
            adapter_le_bonds: Vec::new(),
        };
        migrate(root, || Ok(sent(0x11))).unwrap();
        std::fs::create_dir_all(paths::devices_dir(root)).unwrap();
        std::fs::write(crate::hid::devices_file(root), "70:81:94:0D:FB:AA|Keyboard|le:random\n").unwrap();
        assert!(move_again(root).unwrap());
        migrate(root, || Ok(sent(0x33))).unwrap();
        let mut now: Vec<_> = bt_store::le_bond_file::read(&paths::le_bonds_file(root))
            .unwrap()
            .iter()
            .map(|b| (b.addr, b.ltk[0]))
            .collect();
        now.sort_unstable();
        assert_eq!(now, [(IDENTITY, 0x11), (BUDS, 0x33)]);
        // The key of its classic side, too
        let keys = bt_store::link_keys::FileLinkKeyStore::open(&paths::link_keys_file(root));
        assert_eq!(keys.entries().iter().find(|e| e.addr == IDENTITY).unwrap().key[0], 0x11);
    }

    #[test]
    fn data_set_aside_is_told_until_it_was_seen() {
        let t = TempDir::new("aside");
        let root = t.0.join("data");
        let (first, second) = (t.0.join("data.untrusted-1"), t.0.join("data.untrusted-2"));
        for d in [&root, &first, &second] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert!(set_aside(&root).is_empty());
        note_set_aside(&root, std::slice::from_ref(&first)).unwrap();
        note_set_aside(&root, std::slice::from_ref(&second)).unwrap();
        assert_eq!(set_aside(&root), [first.display().to_string(), second.display().to_string()]);
        // One that is gone needs no word any more
        std::fs::remove_dir(&first).unwrap();
        assert_eq!(set_aside(&root), [second.display().to_string()]);
        set_aside_seen(&root).unwrap();
        set_aside_seen(&root).unwrap();
        assert!(set_aside(&root).is_empty());
    }

    #[test]
    fn existing_service_data_is_not_overwritten() {
        let t = TempDir::new("keep");
        let root = &t.0;
        std::fs::write(paths::settings_file(root), r#"{"language":"fr"}"#).unwrap();
        let out = migrate(root, || Ok(sample())).unwrap();
        assert_eq!((out.taken, out.kept), (4, 1));
        assert_eq!(std::fs::read_to_string(paths::settings_file(root)).unwrap(), r#"{"language":"fr"}"#);
    }

    /// The service ran before anyone signed in and wrote its defaults: the
    /// user's files replace them; a file that was there before the service
    /// first ran is kept
    #[test]
    fn defaults_the_service_wrote_itself_are_replaced() {
        let t = TempDir::new("defaults");
        let root = &t.0;
        std::fs::create_dir_all(root.join("devices")).unwrap();
        std::fs::write(paths::devices_file(root), "00:A2:D0:00:00:07|Admin's\n").unwrap();
        note_pending(root).unwrap();
        assert!(root.join(PENDING).is_file());
        // The core's defaults, written after the record
        std::fs::write(paths::settings_file(root), r#"{"language":"en"}"#).unwrap();
        // A second start does not record again (the defaults stay replaceable)
        note_pending(root).unwrap();
        let out = migrate(root, || Ok(sample())).unwrap();
        assert_eq!((out.taken, out.kept, out.replaced), (4, 1, 1));
        let s: serde_json::Value = serde_json::from_slice(&std::fs::read(paths::settings_file(root)).unwrap()).unwrap();
        assert_eq!(s["language"], "de", "the user's settings replaced the defaults");
        assert!(std::fs::read_to_string(paths::devices_file(root)).unwrap().contains("Admin's"));
        assert!(!root.join(PENDING).exists(), "the record goes with the move");
        // Once moved, nothing is recorded again
        note_pending(root).unwrap();
        assert!(!root.join(PENDING).exists());
    }

    #[test]
    fn a_service_added_again_takes_the_users_files_again() {
        let t = TempDir::new("again");
        let root = &t.0;
        // Nothing moved yet: nothing to do
        assert!(!move_again(root).unwrap());
        migrate(root, || Ok(sample())).unwrap();
        // The service's own file the user has no copy of
        std::fs::write(
            paths::devices_dir(root).join("hid_devices.txt"),
            "kept
",
        )
        .unwrap();
        assert!(move_again(root).unwrap());
        assert!(!root.join(MARKER).exists());
        // Its next start records nothing over it
        note_pending(root).unwrap();
        let newer = vec![
            data(Item::Settings, br#"{"language":"fr"}"#),
            data(
                Item::Devices,
                b"00:A2:D0:00:00:03|Newer
",
            ),
            Entry { item: Item::Profiles, found: Found::Missing },
        ];
        let out = migrate(root, || Ok(newer)).unwrap();
        assert_eq!((out.taken, out.kept, out.replaced), (2, 0, 2));
        let s: serde_json::Value = serde_json::from_slice(&std::fs::read(paths::settings_file(root)).unwrap()).unwrap();
        assert_eq!(s["language"], "fr", "the user's settings since then");
        assert!(std::fs::read_to_string(paths::devices_file(root)).unwrap().contains("Newer"));
        // What the user has no copy of stays
        assert!(std::fs::read_to_string(root.join("profiles.json")).unwrap().contains("p1"));
        assert!(paths::devices_dir(root).join("hid_devices.txt").exists());
        assert!(root.join(MARKER).is_file());
    }

    #[test]
    fn no_answer_records_nothing_and_runs_again() {
        let t = TempDir::new("noagent");
        let root = &t.0;
        assert!(migrate(root, || Err::<Vec<Entry>, String>("no agent".into())).is_err());
        assert!(!root.join(MARKER).exists());
        assert_eq!(migrate(root, || Ok(sample())).unwrap().taken, 5);
    }

    #[test]
    fn malformed_oversized_and_repeated_entries_are_refused() {
        let t = TempDir::new("bad");
        let root = &t.0;
        let big = vec![b'a'; Item::Devices.max_bytes() + 1];
        let entries = vec![
            // Not the settings (a type that does not fit)
            data(Item::Settings, br#"{"language": 5}"#),
            // Not JSON
            data(Item::Profiles, b"\xff\xfe"),
            // Larger than the item may be
            data(Item::Devices, &big),
            Entry { item: Item::LeDevices, found: Found::TooLarge },
            // Not hex
            Entry { item: Item::LeSets, found: Found::Data { hex: "zz".into() } },
            // A key line that is not one
            data(Item::LinkKeys, b"00-A2-D0-00-00-02 short 4\n"),
            // A TLV cut short
            data(Item::LeBonds, b"BTstack\0\0BTD\0\0\0\x09ab"),
            // Control characters
            data(Item::LeCsip, b"a\x1b[2Jb\n"),
            // A good one, then the same item again with other content
            data(Item::WindowsLeKeys, b"ok\n"),
            data(Item::WindowsLeKeys, b"second\n"),
        ];
        let out = migrate(root, || Ok(entries)).unwrap();
        assert_eq!(out.taken, 1);
        assert_eq!(out.refused, 9);
        for item in Item::ALL.iter().filter(|i| **i != Item::WindowsLeKeys) {
            assert!(!item_path(root, *item).exists(), "{item:?}");
        }
        assert_eq!(crate::os_hooks::os().read_secret(&paths::windows_le_keys_file(root)).unwrap(), b"ok\n");
        assert!(root.join(MARKER).is_file());
    }

    const BONDS: &[u8] = b"BTstack\0\0BTD\0\0\0\x02ab";

    fn adapter_bonds(adapter: &str, bytes: &[u8]) -> AdapterLeBonds {
        AdapterLeBonds { adapter: adapter.into(), found: Found::Data { hex: to_hex(bytes) } }
    }

    fn adapter_path(root: &Path, adapter: [u8; 6]) -> PathBuf {
        bt_store::le_bond_file::adapter_file(&paths::le_bonds_file(root), &adapter)
    }

    #[test]
    fn each_adapters_le_bonds_move_with_the_shared_file() {
        let t = TempDir::new("adapters");
        let root = &t.0;
        let collected = Collected {
            entries: sample(),
            adapter_le_bonds: vec![
                adapter_bonds("A1B2C3D4E5F6", BONDS),
                // Lower case names the same adapter: once only
                adapter_bonds("a1b2c3d4e5f6", b"BTstack\0"),
                adapter_bonds("0011223344FF", BONDS),
                // Not an address: no path is built from it
                adapter_bonds("..\\..\\x", BONDS),
                adapter_bonds("A1B2C3D4E5", BONDS),
                // Not a bonds file
                adapter_bonds("0A0B0C0D0E0F", b"Other\0\0\0"),
                AdapterLeBonds { adapter: "0A0B0C0D0E10".into(), found: Found::Unreadable },
            ],
        };
        let out = migrate(root, || Ok(collected)).unwrap();
        assert_eq!((out.taken, out.refused), (5 + 2, 4));
        for adapter in [[0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6], [0x00, 0x11, 0x22, 0x33, 0x44, 0xFF]] {
            let path = adapter_path(root, adapter);
            assert!(os_api::secrets::is_encrypted(&std::fs::read(&path).unwrap()));
            assert_eq!(crate::os_hooks::os().read_secret(&path).unwrap(), BONDS);
        }
        let files = bt_store::le_bond_file::adapter_files(&paths::le_bonds_file(root));
        assert_eq!(files.len(), 2, "{files:?}");
    }

    #[test]
    fn no_more_adapters_than_the_agent_may_send() {
        let t = TempDir::new("many");
        let root = &t.0;
        let many = (0..MAX_ADAPTER_LE_BONDS + 3).map(|i| adapter_bonds(&format!("FF00000000{i:02X}"), BONDS)).collect();
        let out = migrate(root, || Ok(Collected { entries: Vec::new(), adapter_le_bonds: many })).unwrap();
        assert_eq!((out.taken, out.refused), (MAX_ADAPTER_LE_BONDS, 3));
    }

    /// An adapter's file the service wrote itself before the move (its
    /// stack ran while nobody was signed in) is replaced by the user's; one
    /// that was there before the service first ran is kept
    #[test]
    fn an_adapters_file_the_service_wrote_itself_is_replaced() {
        let t = TempDir::new("adapter-defaults");
        let root = &t.0;
        let (admins, services) = ([0x0A; 6], [0x0B; 6]);
        crate::os_hooks::os().write_secret(&adapter_path(root, admins), b"BTstack\0").unwrap();
        note_pending(root).unwrap();
        crate::os_hooks::os().write_secret(&adapter_path(root, services), b"BTstack\0").unwrap();
        let bonds = vec![adapter_bonds("0A0A0A0A0A0A", BONDS), adapter_bonds("0B0B0B0B0B0B", BONDS)];
        let out = migrate(root, || Ok(Collected { entries: Vec::new(), adapter_le_bonds: bonds })).unwrap();
        assert_eq!((out.taken, out.kept, out.replaced), (1, 1, 1));
        assert_eq!(crate::os_hooks::os().read_secret(&adapter_path(root, admins)).unwrap(), b"BTstack\0");
        assert_eq!(crate::os_hooks::os().read_secret(&adapter_path(root, services)).unwrap(), BONDS);
        // Without the record (a folder from before it) every file is kept
        let t = TempDir::new("adapter-kept");
        let root = &t.0;
        crate::os_hooks::os().write_secret(&adapter_path(root, services), b"BTstack\0").unwrap();
        let bonds = vec![adapter_bonds("0B0B0B0B0B0B", BONDS)];
        let out = migrate(root, || Ok(Collected { entries: Vec::new(), adapter_le_bonds: bonds })).unwrap();
        assert_eq!((out.taken, out.kept), (0, 1));
    }

    #[test]
    fn the_checks_one_by_one() {
        // Link keys rebuilt in the stack's format, comments dropped
        let keys = format!("# header\n\n{}", KEY_LINE.to_lowercase());
        assert_eq!(
            String::from_utf8(check(Item::LinkKeys, keys.as_bytes()).unwrap()).unwrap().lines().nth(1).unwrap(),
            KEY_LINE.trim()
        );
        assert!(check(Item::LinkKeys, b"00-A2-D0-00-00-02 00112233445566778899aabbccddeeff 9\n").is_none());
        assert!(check(Item::LinkKeys, b"00-A2-D0-00-00-02 00112233445566778899aabbccddeeff 4 extra\n").is_none());
        let many: String =
            (0..33).map(|i| format!("00-A2-D0-00-00-{i:02X} 00112233445566778899aabbccddeeff 4\n")).collect();
        assert!(check(Item::LinkKeys, many.as_bytes()).is_none());
        // TLV: empty is fine, a header only too, trailing bytes not
        assert!(check(Item::LeBonds, b"BTstack\0").is_some());
        assert!(check(Item::LeBonds, b"BTstack\0\x01").is_none());
        assert!(check(Item::LeBonds, b"Other\0\0\0").is_none());
        // JSON objects only
        assert!(check(Item::DeviceCodecs, b"[]").is_none());
        assert!(check(Item::DeviceCodecs, b"{}").is_some());
        assert!(check(Item::Profiles, br#"{"profiles":[1]}"#).is_none());
        assert!(check(Item::Settings, b"[]").is_none());
        assert!(check(Item::EqPresets, br#"{"presets":[{"name":"Music","bands":[]}]}"#).is_some());
        assert!(check(Item::EqPresets, br#"{"presets":[1]}"#).is_none());
        // Long lines
        let long = vec![b'a'; 1025];
        assert!(check(Item::Devices, &long).is_none());
    }
}
