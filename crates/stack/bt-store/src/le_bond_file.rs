//! `le_audio_bonds.tlv`: the LE TLV BTstack keeps (the bonds of
//! le_device_db_tlv, the GATT server's client configurations), held by
//! [`TlvFile`] while a stack runs and read without one ([`read`]: the
//! driver restore hands the bonds to Windows, developer mode, issue #86).
//!
//! The content, as btstack_tlv_windows wrote it in v1 and earlier v3
//! builds: the 8-byte header "BTstack\0", then entries of a big-endian tag,
//! a big-endian length and the value; a later entry of a tag replaces an
//! earlier one, length 0 deletes it. A bond is the tag "BTD" + index with
//! le_device_db_entry_t as its value (60 bytes; 100 with signed writes,
//! whose extra fields are not read). On disk it is encrypted for the
//! Windows user ([`crate::secret_files`]); a plain file of those builds is read
//! and rewritten encrypted.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use bt_api::store::TlvStore;

use crate::saver::{self, Forgetting, Saver};

/// The target of this module's log lines: its path from when it was in
/// bt-host, which the diagnostics match on
const LOG_TARGET: &str = "bt_host::le_bond_file";

/// One bond as BTstack keeps it: addresses in display order, keys and Rand
/// most significant octet first
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredLeBond {
    /// 0 public, 1 random
    pub addr_type: u8,
    pub addr: [u8; 6],
    /// All zero: none
    pub irk: [u8; 16],
    pub ltk: [u8; 16],
    pub ediv: u16,
    pub rand: [u8; 8],
    pub key_size: u8,
    pub authenticated: bool,
    pub secure_connection: bool,
}

/// One change at a time of a file that no stack holds: each begins with a
/// read. The threads of callers only, a stack's never waits here.
static CHANGE_LOCK: Mutex<()> = Mutex::new(());

const MAGIC: &[u8] = b"BTstack";
const HEADER_LEN: usize = 8;
/// btstack_tlv_windows refused longer values
const MAX_VALUE: usize = 2048;
/// sizeof(le_device_db_entry_t) without ENABLE_LE_SIGNED_WRITE
const ENTRY_LEN: usize = 60;
const ENTRY_LEN_SIGNED: usize = 100;

/// "BTD" + index, but not "BTDB", att_server's Database Hash (le_device_db
/// has no index 66, see btstack_config.h)
fn is_bond_tag(tag: u32) -> bool {
    tag >> 8 == u32::from_be_bytes([0, b'B', b'T', b'D']) && tag != u32::from_be_bytes(*b"BTDB")
}

/// The bonds with an LTK in the file `path`; Err when it cannot be read
/// (NotFound also when it cannot be decrypted)
pub fn read(path: &Path) -> std::io::Result<Vec<StoredLeBond>> {
    Ok(parse(&crate::secret_files::read(path)?))
}

/// The entries of the file's bytes in the order they were stored last (an
/// unreadable tail ends them, as it ended btstack_tlv_windows' reading)
fn entries(data: &[u8]) -> Vec<(u32, Vec<u8>)> {
    if data.len() < HEADER_LEN || &data[..MAGIC.len()] != MAGIC {
        return Vec::new();
    }
    let mut entries: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut at = HEADER_LEN;
    while at + 8 <= data.len() {
        let tag = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let len = u32::from_be_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        at += 8;
        if len > MAX_VALUE || at + len > data.len() {
            break;
        }
        entries.retain(|(t, _)| *t != tag);
        if len > 0 {
            entries.push((tag, data[at..at + len].to_vec()));
        }
        at += len;
    }
    entries
}

/// The file's bytes of `entries` (each once, nothing deleted)
fn format(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"BTstack\0".to_vec();
    for (tag, value) in entries {
        out.extend(tag.to_be_bytes());
        out.extend((value.len() as u32).to_be_bytes());
        out.extend(value);
    }
    out
}

/// The bonds of the file's bytes, in tag order
pub fn parse(data: &[u8]) -> Vec<StoredLeBond> {
    let mut entries = entries(data);
    entries.sort_by_key(|(t, _)| *t);
    entries.into_iter().filter(|(t, _)| is_bond_tag(*t)).filter_map(|(_, v)| entry(&v)).collect()
}

/// The bytes of the bonds file `new` with every bond of the identities
/// `keep` as in `old` (none there: none), whatever `new` says about them. For
/// a file from a source that is not trusted with those devices.
pub fn keeping_bonds_of(new: &[u8], old: &[u8], keep: &[[u8; 6]]) -> Vec<u8> {
    // By the address alone, also an entry that [`entry`] would not read
    let theirs = |(tag, value): &(u32, Vec<u8>)| {
        is_bond_tag(*tag) && value.get(8..14).is_some_and(|a| keep.iter().any(|k| k == a))
    };
    let mut out: Vec<(u32, Vec<u8>)> = entries(new).into_iter().filter(|e| !theirs(e)).collect();
    for (tag, value) in entries(old).into_iter().filter(theirs) {
        // The kept bond stays in its place; one of `new` there moves to a
        // free one
        if let Some(at) = out.iter().position(|(t, _)| *t == tag) {
            let free = (0..=u32::from(u8::MAX))
                .map(|i| u32::from_be_bytes(*b"BTD\0") | i)
                .find(|t| is_bond_tag(*t) && out.iter().all(|(o, _)| o != t));
            match free {
                Some(free) => out[at].0 = free,
                None => {
                    out.remove(at);
                }
            }
        }
        out.push((tag, value));
    }
    format(&out)
}

/// The bonds file of the adapter with the public address `local` (display
/// order), beside the shared file `shared`: `le_audio_bonds.tlv` ->
/// `le_audio_bonds_A1B2C3D4E5F6.tlv`. A device keeps its own keys for each
/// address it bonded with, so one adapter's keys are no use to another:
/// in one shared file a bond made on one adapter replaced the other's, and
/// that adapter's next link failed (0x06, then pairing refused).
pub fn adapter_file(shared: &Path, local: &[u8; 6]) -> PathBuf {
    let stem = shared.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let hex: String = local.iter().map(|b| format!("{b:02X}")).collect();
    let ext = shared.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    shared.with_file_name(format!("{stem}_{hex}{ext}"))
}

/// The adapters' bonds files beside the shared file `shared` (see
/// [`adapter_file`]), in name order
pub fn adapter_files(shared: &Path) -> Vec<PathBuf> {
    let Some(Ok(read)) = shared.parent().map(std::fs::read_dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> =
        read.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| is_adapter_file(shared, p)).collect();
    files.sort();
    files
}

fn is_adapter_file(shared: &Path, file: &Path) -> bool {
    let Some(stem) = shared.file_stem() else { return false };
    let prefix = format!("{}_", stem.to_string_lossy());
    let name_ok = file.file_stem().is_some_and(|s| {
        s.to_string_lossy()
            .strip_prefix(&prefix)
            .is_some_and(|hex| hex.len() == 12 && hex.chars().all(|c| c.is_ascii_hexdigit()))
    });
    name_ok && file.extension() == shared.extension()
}

/// [`adapter_files`] with those that still wait for the disk
pub(crate) fn adapter_files_to_come(shared: &Path) -> Vec<PathBuf> {
    // First these: they are in the folder once they wait no more
    let mut files = saver::not_written_yet();
    files.retain(|f| f.parent() == shared.parent() && is_adapter_file(shared, f));
    files.extend(adapter_files(shared));
    files.sort();
    files.dedup();
    files
}

/// Drops the bonds of the identity `addr` from the shared file `path` and
/// every adapter's file beside it ([`adapter_files`]) while no stack holds
/// them (a running one deletes through BTstack instead:
/// `BtHost::forget_le_bond`). Returns how many were dropped; a
/// missing file has none.
pub fn forget(path: &Path, addr: &[u8; 6]) -> std::io::Result<usize> {
    // Dropped last, which waits for the disk
    let saver = Saver::running();
    let _forgetting = Forgetting::begin();
    forget_except(path, None, addr, saver.as_ref())
}

/// [`forget`], but the file `held` (the one a running stack holds and
/// deletes from itself) is left alone. A file that cannot be changed does
/// not keep the bond in the files after it: every file is tried, then the
/// first error is returned. With a `saver` its thread writes the files, and
/// logs a write that fails. The caller has a [`Forgetting`] from before the
/// stack deleted the bond.
pub fn forget_except(
    path: &Path,
    held: Option<&Path>,
    addr: &[u8; 6],
    saver: Option<&Arc<Saver>>,
) -> std::io::Result<usize> {
    let mut dropped = 0;
    let mut failed = None;
    for file in std::iter::once(path.to_path_buf()).chain(adapter_files_to_come(path)) {
        if Some(file.as_path()) == held {
            continue;
        }
        match forget_in(&file, addr, saver) {
            Ok(n) => dropped += n,
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(dropped),
    }
}

/// The bonds kept for the adapter with the public address `local` (display
/// order) while no stack holds them: its own file ([`adapter_file`]), or
/// the shared file `shared` for an adapter that has none yet (None: the
/// adapter is not known). Err as [`read`].
pub fn read_for_adapter(shared: &Path, local: Option<&[u8; 6]>) -> std::io::Result<Vec<StoredLeBond>> {
    match local.map(|l| adapter_file(shared, l)).filter(|own| saver::exists(own)) {
        Some(own) => read(&own),
        None => read(shared),
    }
}

/// The devices bonded under a public address, on any adapter (`shared`: the
/// shared file)
pub fn public_devices(shared: &Path) -> Vec<[u8; 6]> {
    let mut files = adapter_files(shared);
    files.push(shared.to_path_buf());
    let bonds = files.iter().filter_map(|f| read(f).ok()).flatten();
    bonds.filter(|b| b.addr_type == 0).map(|b| b.addr).collect()
}

fn forget_in(path: &Path, addr: &[u8; 6], saver: Option<&Arc<Saver>>) -> std::io::Result<usize> {
    let _one = CHANGE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let data = match crate::secret_files::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut kept = entries(&data);
    let before = kept.len();
    kept.retain(|(t, v)| !(is_bond_tag(*t) && entry(v).is_some_and(|b| b.addr == *addr)));
    let dropped = before - kept.len();
    if dropped > 0 {
        match saver {
            Some(_) => saver::save(saver, path, format(&kept), write),
            None => crate::secret_files::write(path, &format(&kept))?,
        }
    }
    Ok(dropped)
}

/// The LE TLV of a running stack: in memory, the whole file rewritten
/// (encrypted, temp file + rename) on every change
pub struct TlvFile {
    path: PathBuf,
    entries: Vec<(u32, Vec<u8>)>,
    /// None: a change waits until the file is written
    saver: Option<Arc<Saver>>,
}

fn write(path: &Path, data: &[u8]) -> Result<(), ()> {
    crate::secret_files::to_disk(path, data)
        .map_err(|e| tracing::error!(target: LOG_TARGET, "LE Audio: cannot write the bonds file: {e}"))
}

impl TlvFile {
    /// Loads `path` (missing, unreadable or not decryptable: empty)
    pub fn open(path: &Path) -> TlvFile {
        let entries = match crate::secret_files::read(path) {
            Ok(data) => entries(&data),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                tracing::warn!(target: LOG_TARGET, "LE Audio: the bonds file cannot be read ({}), starting without bonds", e.kind());
                Vec::new()
            }
        };
        let bonds = entries.iter().filter(|(t, _)| is_bond_tag(*t)).count();
        tracing::info!(target: LOG_TARGET, "LE Audio: {bonds} bond(s) loaded");
        TlvFile { path: path.to_path_buf(), entries, saver: None }
    }

    /// Changes from now on wait for no disk
    pub fn saved_by(mut self, saver: Option<Arc<Saver>>) -> TlvFile {
        self.saver = saver;
        self
    }

    /// The bonds of the adapter with the public address `local`
    /// ([`adapter_file`] beside `shared`). An adapter without its own file
    /// yet starts from a copy of the shared one, the file of the builds
    /// before: its bonds were made on one of the adapters, which keeps
    /// them; another adapter re-pairs a device whose keys were not its own.
    pub fn open_for_adapter(shared: &Path, local: &[u8; 6]) -> TlvFile {
        let path = adapter_file(shared, local);
        if saver::exists(&path) {
            let file = TlvFile::open(&path);
            tracing::info!(target: LOG_TARGET, "LE Audio: the bonds of this adapter, its own file");
            return file;
        }
        let mut file = TlvFile::open(shared);
        file.path = path;
        if !file.entries.is_empty() {
            file.save();
        }
        tracing::info!(target: LOG_TARGET, "LE Audio: the first start on this adapter: its bonds start as a copy of the shared file");
        file
    }

    fn save(&self) {
        saver::save(self.saver.as_ref(), &self.path, format(&self.entries), write);
    }
}

impl TlvStore for TlvFile {
    fn get(&mut self, tag: u32) -> Option<Vec<u8>> {
        self.entries.iter().find(|(t, _)| *t == tag).map(|(_, v)| v.clone())
    }

    fn store(&mut self, tag: u32, value: &[u8]) {
        if value.len() > MAX_VALUE {
            tracing::warn!(target: LOG_TARGET, "LE Audio: TLV value of {} bytes not stored", value.len());
            return;
        }
        if self.entries.iter().any(|(t, v)| *t == tag && v == value) {
            return;
        }
        self.entries.retain(|(t, _)| *t != tag);
        if !value.is_empty() {
            self.entries.push((tag, value.to_vec()));
        }
        self.save();
    }

    fn delete(&mut self, tag: u32) {
        let before = self.entries.len();
        self.entries.retain(|(t, _)| *t != tag);
        if self.entries.len() != before {
            self.save();
        }
    }
}

/// le_device_db_entry_t (little-endian, MSVC layout): seq_nr u32, addr_type
/// int, addr[6], irk[16], ltk[16], ediv u16, rand[8], key_size,
/// authenticated, authorized, secure_connection
fn entry(v: &[u8]) -> Option<StoredLeBond> {
    if v.len() != ENTRY_LEN && v.len() != ENTRY_LEN_SIGNED {
        return None;
    }
    let addr_type = i32::from_le_bytes(v[4..8].try_into().ok()?);
    let ltk: [u8; 16] = v[30..46].try_into().ok()?;
    if ltk == [0; 16] || !(0..=1).contains(&addr_type) {
        return None;
    }
    Some(StoredLeBond {
        addr_type: addr_type as u8,
        addr: v[8..14].try_into().ok()?,
        irk: v[14..30].try_into().ok()?,
        ltk,
        ediv: u16::from_le_bytes([v[46], v[47]]),
        rand: v[48..56].try_into().ok()?,
        key_size: v[56],
        authenticated: v[57] != 0,
        secure_connection: v[59] != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret_files::for_tests;

    fn bond_value(addr: [u8; 6], ltk: u8, signed: bool) -> Vec<u8> {
        let mut v = vec![0u8; if signed { ENTRY_LEN_SIGNED } else { ENTRY_LEN }];
        v[0..4].copy_from_slice(&7u32.to_le_bytes());
        v[4..8].copy_from_slice(&0i32.to_le_bytes());
        v[8..14].copy_from_slice(&addr);
        v[14..30].copy_from_slice(&[0x11; 16]);
        v[30..46].copy_from_slice(&[ltk; 16]);
        v[46..48].copy_from_slice(&0x1234u16.to_le_bytes());
        v[48..56].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        v[56] = 16;
        v[57] = 1;
        v[59] = 1;
        v
    }

    fn tlv(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = b"BTstack\0".to_vec();
        for (tag, value) in entries {
            out.extend(tag.to_be_bytes());
            out.extend((value.len() as u32).to_be_bytes());
            out.extend(value);
        }
        out
    }

    const BTD0: u32 = u32::from_be_bytes([b'B', b'T', b'D', 0]);
    const BTD1: u32 = u32::from_be_bytes([b'B', b'T', b'D', 1]);

    #[test]
    fn bonds_come_out_as_btstack_keeps_them() {
        let a = [0xC0, 1, 2, 3, 4, 5];
        let b = [0xD0, 1, 2, 3, 4, 5];
        let data = tlv(&[
            (BTD0, bond_value(a, 0x22, false)),
            // Another store's tag: not a bond
            (u32::from_be_bytes(*b"GATT"), vec![1, 2, 3]),
            (BTD1, bond_value(b, 0x33, true)),
            // Stored again: the later one counts
            (BTD0, bond_value(a, 0x44, false)),
        ]);
        let bonds = parse(&data);
        assert_eq!(bonds.len(), 2);
        assert_eq!(bonds[0].addr, a);
        assert_eq!(bonds[0].ltk, [0x44; 16]);
        assert_eq!(bonds[0].irk, [0x11; 16]);
        assert_eq!((bonds[0].ediv, bonds[0].rand, bonds[0].key_size), (0x1234, [1, 2, 3, 4, 5, 6, 7, 8], 16));
        assert!(bonds[0].authenticated && bonds[0].secure_connection);
        assert_eq!(bonds[1].addr, b);
    }

    #[test]
    fn bonds_of_kept_devices_come_from_the_old_file_only() {
        let (keyboard, buds, other) = ([0xC0, 1, 2, 3, 4, 5], [0xD0, 1, 2, 3, 4, 5], [0xE0, 1, 2, 3, 4, 5]);
        let gatt = (u32::from_be_bytes(*b"GATT"), vec![1, 2, 3]);
        let old = tlv(&[(BTD0, bond_value(keyboard, 0x22, false)), (BTD1, bond_value(other, 0x23, false))]);
        // Another key for the keyboard, once more with an address type that
        // is not read, and a bond in the keyboard's place
        let mut odd = bond_value(keyboard, 0x99, false);
        odd[4] = 7;
        let new = tlv(&[
            (BTD0, bond_value(buds, 0x33, false)),
            (BTD1, bond_value(keyboard, 0x99, false)),
            (BTD1 + 1, odd),
            gatt.clone(),
        ]);
        let out = keeping_bonds_of(&new, &old, &[keyboard]);
        let mut bonds: Vec<_> = parse(&out).iter().map(|b| (b.addr, b.ltk[0])).collect();
        bonds.sort_unstable();
        assert_eq!(bonds, [(keyboard, 0x22), (buds, 0x33)]);
        assert_eq!(entries(&out).len(), 3);
        assert!(entries(&out).contains(&gatt));
        // Not known to the old file: no bond at all
        assert!(!parse(&keeping_bonds_of(&new, b"", &[keyboard])).iter().any(|b| b.addr == keyboard));
        assert_eq!(keeping_bonds_of(&new, &old, &[]), format(&entries(&new)));
    }

    #[test]
    fn deleted_empty_and_broken_entries_are_left_out() {
        let a = [0xC0, 1, 2, 3, 4, 5];
        // Deleted (length 0)
        assert!(parse(&tlv(&[(BTD0, bond_value(a, 0x22, false)), (BTD0, vec![])])).is_empty());
        // No LTK
        assert!(parse(&tlv(&[(BTD0, bond_value(a, 0, false))])).is_empty());
        // Another size
        assert!(parse(&tlv(&[(BTD0, vec![0; 59])])).is_empty());
        // No header, or a cut file
        assert!(parse(b"nothing").is_empty());
        let mut cut = tlv(&[(BTD0, bond_value(a, 0x22, false))]);
        cut.truncate(cut.len() - 1);
        assert!(parse(&cut).is_empty());
    }

    #[test]
    fn plain_bond_files_are_kept_encrypted() {
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("le_audio_bonds.tlv");
        let a = [0xC0, 1, 2, 3, 4, 5];
        let b = [0xD0, 1, 2, 3, 4, 5];
        let gatt = u32::from_be_bytes(*b"GATT");
        // As btstack_tlv_windows left it: appended, a tag stored twice
        let plain = tlv(&[(BTD0, bond_value(a, 0x22, false)), (gatt, vec![1]), (BTD0, bond_value(a, 0x44, false))]);
        std::fs::write(&file, &plain).unwrap();

        let mut store = TlvFile::open(&file);
        let on_disk = std::fs::read(&file).unwrap();
        assert!(for_tests::is_encrypted(&on_disk));
        assert!(!on_disk.windows(16).any(|w| w == [0x44; 16]));
        assert_eq!(store.get(BTD0).unwrap(), bond_value(a, 0x44, false).as_slice());
        assert_eq!(store.get(gatt).unwrap(), [1]);

        store.store(BTD1, &bond_value(b, 0x33, false));
        store.delete(gatt);
        store.store(BTD0, &[]);
        assert_eq!(store.get(BTD0), None);
        let bonds = read(&file).unwrap();
        assert_eq!(bonds.len(), 1);
        assert_eq!(bonds[0].ltk, [0x33; 16]);
        assert_eq!(TlvFile::open(&file).entries, vec![(BTD1, bond_value(b, 0x33, false))]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file of a build with 16 bonds, all taken, and att_server's 256 CCC
    /// values: every entry comes out and goes back as it was
    #[test]
    fn a_full_file_of_16_bonds_is_kept() {
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-16-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("le_audio_bonds.tlv");
        let tag = |t: &[u8; 3], i: u8| u32::from_be_bytes([t[0], t[1], t[2], i]);
        let mut held: Vec<(u32, Vec<u8>)> =
            (0..16).map(|i| (tag(b"BTD", i), bond_value([0xC0, 1, 2, 3, 4, i], 0x20 + i, false))).collect();
        held.extend((0..=255).map(|n| (tag(b"BTC", n), vec![n, 0, 0, 0, 9, 0, 1, n % 16])));
        // The Database Hash, whose tag looks like that of bond 66
        held.push((u32::from_be_bytes(*b"BTDB"), vec![0xAB; 16]));
        held.push((tag(b"AWS", 2), vec![1]));
        for_tests::write_secret(&file, &tlv(&held)).unwrap();

        assert_eq!(read(&file).unwrap().len(), 16);
        assert_eq!(held.iter().filter(|(t, _)| is_bond_tag(*t)).count(), 16);
        let mut store = TlvFile::open(&file);
        assert_eq!(store.entries, held);
        // The last bond there is room for now
        store.store(tag(b"BTD", 63), &bond_value([0xC0, 1, 2, 3, 4, 63], 0x77, false));
        let bonds = read(&file).unwrap();
        assert_eq!(bonds.len(), 17);
        assert_eq!(bonds[16].ltk, [0x77; 16]);
        assert_eq!(TlvFile::open(&file).entries[..held.len()], held[..]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forgotten_bond_leaves_the_file() {
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("le_audio_bonds.tlv");
        assert_eq!(forget(&file, &[1; 6]).unwrap(), 0);
        let a = [0xC0, 1, 2, 3, 4, 5];
        let b = [0xD0, 1, 2, 3, 4, 5];
        let gatt = u32::from_be_bytes(*b"GATT");
        let data = tlv(&[(BTD0, bond_value(a, 0x22, false)), (gatt, vec![1]), (BTD1, bond_value(b, 0x33, false))]);
        for_tests::write_secret(&file, &data).unwrap();
        assert_eq!(forget(&file, &a).unwrap(), 1);
        assert_eq!(forget(&file, &a).unwrap(), 0);
        let bonds = read(&file).unwrap();
        assert_eq!(bonds.len(), 1);
        assert_eq!(bonds[0].addr, b);
        // Other entries stay
        assert_eq!(TlvFile::open(&file).entries.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn each_adapter_has_its_own_file_beside_the_shared_one() {
        let shared = Path::new(r"C:\cfg\pairing\le_audio_bonds.tlv");
        assert_eq!(
            adapter_file(shared, &[0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6]),
            Path::new(r"C:\cfg\pairing\le_audio_bonds_A1B2C3D4E5F6.tlv")
        );
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("le_audio_bonds.tlv");
        for name in [
            "le_audio_bonds.tlv",
            "le_audio_bonds_A1B2C3D4E5F6.tlv",
            "le_audio_bonds_0011223344FF.tlv",
            "le_audio_bonds_A1B2C3D4E5F6.tmp",
            "le_audio_bonds_A1B2.tlv",
            "le_audio_bonds_A1B2C3D4E5FX.tlv",
            "le_audio_csip.txt",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let names: Vec<String> =
            adapter_files(&shared).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["le_audio_bonds_0011223344FF.tlv", "le_audio_bonds_A1B2C3D4E5F6.tlv"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn public_devices_come_from_every_adapters_file() {
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-public-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("le_audio_bonds.tlv");
        assert!(public_devices(&shared).is_empty());
        let (a, b, c) = ([0x5A, 1, 2, 3, 4, 5], [0x70, 1, 2, 3, 4, 5], [0x5B, 1, 2, 3, 4, 5]);
        let mut random = bond_value(c, 0x44, false);
        random[4] = 1;
        for_tests::write_secret(&shared, &tlv(&[(BTD0, bond_value(a, 0x22, false)), (BTD1, random)])).unwrap();
        let own = adapter_file(&shared, &[0x11; 6]);
        for_tests::write_secret(&own, &tlv(&[(BTD0, bond_value(b, 0x33, false))])).unwrap();
        let mut found = public_devices(&shared);
        found.sort();
        assert_eq!(found, [a, b]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_adapter_starts_from_the_shared_file_then_keeps_its_own() {
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-adapter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("le_audio_bonds.tlv");
        let (a, b, c) = ([0xC0, 1, 2, 3, 4, 5], [0xD0, 1, 2, 3, 4, 5], [0xE0, 1, 2, 3, 4, 5]);
        let (intel, realtek) = ([0x11; 6], [0x22; 6]);
        for_tests::write_secret(&shared, &tlv(&[(BTD0, bond_value(a, 0x22, false))])).unwrap();
        let shared_before = std::fs::read(&shared).unwrap();

        // The first start on an adapter: a copy of the shared file, written
        // as its own at once
        let mut on_intel = TlvFile::open_for_adapter(&shared, &intel);
        assert_eq!(read(&adapter_file(&shared, &intel)).unwrap()[0].addr, a);
        // A bond made there stays in its own file
        on_intel.store(BTD1, &bond_value(b, 0x33, false));
        assert_eq!(read(&adapter_file(&shared, &intel)).unwrap().len(), 2);
        assert_eq!(std::fs::read(&shared).unwrap(), shared_before);

        // Another adapter starts from the shared file, not from the first
        // adapter's
        let mut on_realtek = TlvFile::open_for_adapter(&shared, &realtek);
        on_realtek.store(BTD1, &bond_value(c, 0x44, false));
        let addrs = |f: &Path| read(f).unwrap().iter().map(|x| x.addr).collect::<Vec<_>>();
        assert_eq!(addrs(&adapter_file(&shared, &realtek)), [a, c]);
        // Next time each adapter opens its own file
        let again = TlvFile::open_for_adapter(&shared, &intel);
        assert_eq!(again.path, adapter_file(&shared, &intel));
        assert_eq!(addrs(&adapter_file(&shared, &intel)), [a, b]);
        // Without a stack an adapter's bonds are read from its own file;
        // one without a file (or not known) has the shared file's
        let kept = |local: Option<&[u8; 6]>| {
            read_for_adapter(&shared, local).unwrap().iter().map(|x| x.addr).collect::<Vec<_>>()
        };
        assert_eq!(kept(Some(&intel)), [a, b]);
        assert_eq!(kept(Some(&[0x44; 6])), [a]);
        assert_eq!(kept(None), [a]);

        // Forgetting a device takes it out of every file
        assert_eq!(forget(&shared, &a).unwrap(), 3);
        assert!(read(&shared).unwrap().is_empty());
        assert_eq!(addrs(&adapter_file(&shared, &intel)), [b]);
        assert_eq!(addrs(&adapter_file(&shared, &realtek)), [c]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_adapter_without_bonds_writes_no_empty_file() {
        let dir = std::env::temp_dir().join(format!("bluecaster-tlv-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("le_audio_bonds.tlv");
        let file = TlvFile::open_for_adapter(&shared, &[0x33; 6]);
        assert!(file.entries.is_empty());
        assert!(!adapter_file(&shared, &[0x33; 6]).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    mod fuzz {
        use proptest::prelude::*;

        use super::*;

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// Any file; what is kept of it is written so that it is read the
            /// same
            #[test]
            fn any_file(
                parts in proptest::collection::vec((0u32..4, 0usize..100, any::<u8>(), 0u8..12), 0..12),
                cut in any::<prop::sample::Index>(),
                magic in 0u8..12,
            ) {
                let mut f = if magic == 0 { b"BTstick\0".to_vec() } else { b"BTstack\0".to_vec() };
                for (tag, len, fill, damage) in parts {
                    f.extend((u32::from_be_bytes(*b"BTD\0") + tag).to_be_bytes());
                    // One in twelve lies about its length
                    let told = if damage == 0 { u32::from(fill) << 24 } else { len as u32 };
                    f.extend(told.to_be_bytes());
                    let mut value = vec![fill; len];
                    // An address type that is one
                    if let Some(kind) = value.get_mut(4..8) {
                        kind.copy_from_slice(&[fill & 1, 0, 0, 0]);
                    }
                    f.extend(value);
                }
                if magic < 6 {
                    f.truncate(cut.index(f.len() + 1));
                }
                let kept = entries(&f);
                prop_assert_eq!(entries(&format(&kept)), kept);
                parse(&f);
            }
        }
    }
}
