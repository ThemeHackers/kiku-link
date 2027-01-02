//! The LE bonds: one store, asked by the stack's thread and by the calls of
//! `Pairing` and `LeCentral`. The file is the one BTstack's bonds are in
//! (bt-store), in its format, so that a device paired with either stack is
//! paired with both:
//!
//! | Tag | Value |
//! |:--|:--|
//! | `BTD` + slot | a bond, [`BOND_LEN`] bytes |
//! | `AWK` + slot | the classic device the bond came from, and its identity |
//! | `AWG` + slot | which new bond of that device it is |
//! | `AWN` 0 | the last number given there |
//! | `AWS` + slot | what a device subscribed to on this PC: its identity, the GATT database's hash, (value handle, CCC) pairs |
//!
//! A classic device gives its LE keys over the link it is paired on (cross-
//! transport key derivation). When it is asked, and what came of it, is here
//! too.
//!
//! The threads that pace audio change the store, and wait for its lock: LE
//! Audio headphones subscribe to a dozen values while they play. So the file
//! is written on a thread of its own ([`Saver`]), as every file of the stack
//! is. The calls that make or remove bonds for a user wait for it, without the
//! lock ([`Bonds::wait_saved`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bt_api::store::TlvStore;
use bt_api::{CtkdOutcome, ImportedLeBond, LeAddr, LeBondAdded, LeKeys, addr_str};
use bt_stack::{BdAddr, Bond, CrossFailure, PairFailure, status};
use bt_store::saver::{Forgetting, SAVE_LIMIT, Saver};
use bt_store::{le_bond_file, le_import};

use crate::keys::Keys;
use crate::state::{Addr, lock};

/// Slots of the bonds
const MAX_BONDS: usize = 64;
const BOND_LEN: usize = 60;
const NOTE_LEN: usize = 13;
const GENERATION_COUNTER: u32 = u32::from_be_bytes(*b"AWN\0");

fn tag(name: &[u8; 3], slot: usize) -> u32 {
    u32::from_be_bytes([name[0], name[1], name[2], slot as u8])
}

/// Of this run only
#[derive(Default)]
struct Memory(Vec<(u32, Vec<u8>)>);

impl TlvStore for Memory {
    fn get(&mut self, tag: u32) -> Option<Vec<u8>> {
        self.0.iter().find(|e| e.0 == tag).map(|e| e.1.clone())
    }

    fn store(&mut self, tag: u32, value: &[u8]) {
        self.delete(tag);
        if !value.is_empty() {
            self.0.push((tag, value.to_vec()));
        }
    }

    fn delete(&mut self, tag: u32) {
        self.0.retain(|e| e.0 != tag);
    }
}

/// Where the bonds are kept
#[derive(Debug, Clone, Default)]
pub struct BondFiles {
    /// The bonds of all adapters; each adapter's own go into a file beside
    /// it. None: kept in memory only.
    pub bonds: Option<PathBuf>,
    /// Keys taken from Windows, which wait for a stack
    pub imported: Option<PathBuf>,
}

fn is_none(key: &[u8; 16]) -> bool {
    *key == [0; 16]
}

fn encode(sequence: u32, b: &ImportedLeBond) -> Vec<u8> {
    let mut v = Vec::with_capacity(BOND_LEN);
    v.extend(sequence.to_le_bytes());
    v.extend(u32::from(b.identity_addr_type).to_le_bytes());
    v.extend(b.identity_addr);
    v.extend(b.irk);
    v.extend(b.ltk);
    v.extend(b.ediv.to_le_bytes());
    v.extend(b.rand);
    v.extend([b.key_size, b.authenticated.into(), 0, b.secure_connection.into()]);
    v
}

/// A bond and its place in the order they were made
fn decode(v: &[u8]) -> Option<(u32, ImportedLeBond)> {
    let (v, _) = v.split_first_chunk::<BOND_LEN>()?;
    let part = |at: usize| v[at..].first_chunk::<16>().copied().unwrap_or_default();
    let kind = u32::from_le_bytes([v[4], v[5], v[6], v[7]]);
    let bond = ImportedLeBond {
        identity_addr_type: u8::try_from(kind).ok().filter(|t| *t <= 1)?,
        identity_addr: v[8..].first_chunk().copied()?,
        irk: part(14),
        ltk: part(30),
        ediv: u16::from_le_bytes([v[46], v[47]]),
        rand: v[48..].first_chunk().copied()?,
        key_size: v[56],
        authenticated: v[57] != 0,
        secure_connection: v[59] != 0,
    };
    Some((u32::from_le_bytes([v[0], v[1], v[2], v[3]]), bond))
}

/// A GATT database's hash and (value handle, CCC) pairs
pub type ClientConfigs = ([u8; 16], Vec<(u16, u16)>);

fn encode_configs(identity: &Addr, hash: &[u8; 16], configs: &[(u16, u16)]) -> Vec<u8> {
    let mut v = [&identity[..], &hash[..]].concat();
    for (handle, value) in configs {
        v.extend(handle.to_le_bytes());
        v.extend(value.to_le_bytes());
    }
    v
}

fn decode_configs(v: &[u8]) -> Option<ClientConfigs> {
    let (hash, pairs) = v.get(6..)?.split_first_chunk()?;
    let pair = |p: &[u8; 4]| (u16::from_le_bytes([p[0], p[1]]), u16::from_le_bytes([p[2], p[3]]));
    Some((*hash, pairs.as_chunks().0.iter().map(pair).collect()))
}

fn read_u32(v: Option<Vec<u8>>) -> u32 {
    v.and_then(|v| v.first_chunk().copied()).map_or(0, u32::from_le_bytes)
}

fn note(classic: &Addr, b: &ImportedLeBond) -> [u8; NOTE_LEN] {
    let mut v = [0; NOTE_LEN];
    v[..6].copy_from_slice(classic);
    v[6] = b.identity_addr_type;
    v[7..].copy_from_slice(&b.identity_addr);
    v
}

/// What a pairing gave, as it is kept. `addr`: for a device that told no
/// identity.
fn bond_of(b: &Bond, addr: LeAddr) -> Option<ImportedLeBond> {
    let identity = b.identity.map_or(addr, |i| LeAddr { addr: i.addr.0, addr_type: i.random.into() });
    Some(ImportedLeBond {
        identity_addr_type: identity.addr_type,
        identity_addr: identity.addr,
        irk: b.irk.unwrap_or_default(),
        ltk: b.ltk?,
        key_size: b.key_size,
        ediv: b.ediv,
        rand: b.rand,
        authenticated: b.authenticated,
        secure_connection: b.secure_connections,
    })
}

struct Store {
    tlv: Box<dyn TlvStore + Send>,
    files: BondFiles,
    /// Writes `tlv`'s file
    saver: Option<Arc<Saver>>,
    /// The file `tlv` is, once it is the adapter's own
    held: Option<PathBuf>,
    /// Classic devices are asked for their keys
    cross_keys: bool,
    /// Classic devices asked during this run (each once), those paired just
    /// now, and what came of it
    asked: Vec<Addr>,
    paired: Vec<Addr>,
    outcomes: Vec<(Addr, CtkdOutcome)>,
}

impl Store {
    fn bonds(&mut self) -> Vec<(usize, u32, ImportedLeBond)> {
        let slots = 0..MAX_BONDS;
        slots.filter_map(|i| self.tlv.get(tag(b"BTD", i)).and_then(|v| decode(&v)).map(|(s, b)| (i, s, b))).collect()
    }

    fn client_slot(&mut self, identity: &Addr) -> Option<usize> {
        (0..MAX_BONDS).find(|&i| self.tlv.get(tag(b"AWS", i)).is_some_and(|v| v.starts_with(identity)))
    }

    fn drop_slot(&mut self, slot: usize) {
        for name in [b"BTD", b"AWK", b"AWG", b"AWS"] {
            self.tlv.delete(tag(name, slot));
        }
    }

    /// In place of the device's older one; its slot
    fn add(&mut self, bond: &ImportedLeBond) -> usize {
        let all = self.bonds();
        let sequence = all.iter().map(|b| b.1).max().map_or(0, |s| s.wrapping_add(1));
        let same = |b: &ImportedLeBond| {
            (b.identity_addr, b.identity_addr_type) == (bond.identity_addr, bond.identity_addr_type)
        };
        let known = all.iter().find(|b| same(&b.2)).map(|b| b.0);
        let free = || (0..MAX_BONDS).find(|i| all.iter().all(|b| b.0 != *i));
        let slot = known.or_else(free).unwrap_or_else(|| {
            tracing::warn!("LE Audio: no room for another bond: the oldest one makes place");
            all.iter().min_by_key(|b| b.1).map_or(0, |b| b.0)
        });
        if known.is_none() {
            self.drop_slot(slot);
        }
        self.tlv.store(tag(b"BTD", slot), &encode(sequence, bond));
        // A device paired anew subscribes anew
        self.tlv.delete(tag(b"AWS", slot));
        slot
    }

    fn came_from(&mut self, slot: usize, classic: &Addr) -> bool {
        self.tlv.get(tag(b"AWK", slot)).is_some_and(|v| v.len() == NOTE_LEN && v[..6] == classic[..])
    }

    /// Of a classic device: one bond each
    fn add_of_classic(&mut self, classic: &Addr, bond: &ImportedLeBond) {
        let slot = self.add(bond);
        for i in (0..MAX_BONDS).filter(|i| *i != slot) {
            if self.came_from(i, classic) {
                self.tlv.delete(tag(b"AWK", i));
                self.tlv.delete(tag(b"AWG", i));
            }
        }
        self.tlv.store(tag(b"AWK", slot), &note(classic, bond));
        let generation = read_u32(self.tlv.get(GENERATION_COUNTER)).wrapping_add(1).max(1);
        self.tlv.store(GENERATION_COUNTER, &generation.to_le_bytes());
        self.tlv.store(tag(b"AWG", slot), &generation.to_le_bytes());
    }

    fn keys_of_classic(&mut self, addr: &Addr) -> Option<LeKeys> {
        let all = self.bonds();
        let derived =
            all.iter().find(|(i, _, b)| self.tlv.get(tag(b"AWK", *i)).is_some_and(|v| v == note(addr, b))).copied();
        let same = || all.iter().find(|b| b.2.identity_addr_type == 0 && b.2.identity_addr == *addr).copied();
        let (slot, _, b) = derived.or_else(same)?;
        let ltk = Some(b.ltk).filter(|k| !is_none(k));
        Some(LeKeys {
            identity_addr_type: b.identity_addr_type,
            identity_addr: b.identity_addr,
            irk: Some(b.irk).filter(|k| !is_none(k)),
            ltk,
            key_size: if ltk.is_some() { b.key_size } else { 0 },
            generation: if derived.is_some() { read_u32(self.tlv.get(tag(b"AWG", slot))) } else { 0 },
        })
    }

    fn outcome(&self, addr: &Addr) -> CtkdOutcome {
        self.outcomes.iter().find(|o| o.0 == *addr).map_or(CtkdOutcome::NotAsked, |o| o.1)
    }

    /// `skipped`: nothing was asked, which does not hide what an earlier
    /// question gave
    fn set_outcome(&mut self, addr: Addr, outcome: CtkdOutcome, skipped: bool) {
        use CtkdOutcome::{DeviceLed, NotAsked, NotSecure};
        if skipped && !matches!(self.outcome(&addr), NotAsked | NotSecure | DeviceLed) {
            return;
        }
        self.outcomes.retain(|o| o.0 != addr);
        self.outcomes.push((addr, outcome));
    }
}

/// None: this stack keeps no LE keys
#[derive(Clone, Default)]
pub struct Bonds(Option<Arc<Mutex<Store>>>);

impl Bonds {
    pub fn new(files: BondFiles, cross_keys: bool, saver: Option<Arc<Saver>>) -> Bonds {
        let tlv: Box<dyn TlvStore + Send> = match &files.bonds {
            Some(f) => Box::new(le_bond_file::TlvFile::open(f).saved_by(saver.clone())),
            None => Box::<Memory>::default(),
        };
        let store = Store {
            tlv,
            files,
            saver,
            held: None,
            cross_keys,
            asked: Vec::new(),
            paired: Vec::new(),
            outcomes: Vec::new(),
        };
        Bonds(Some(Arc::new(Mutex::new(store))))
    }

    /// As [`Keys::with`]: nothing slow, and no call of the stack
    fn with<R: Default>(&self, f: impl FnOnce(&mut Store) -> R) -> R {
        self.0.as_ref().map(|s| f(&mut lock(s))).unwrap_or_default()
    }

    /// The changes so far are on the disk after this, unless that takes too
    /// long ([`SAVE_LIMIT`]). Not for a thread that paces audio.
    pub fn wait_saved(&self) {
        if let Some(saver) = self.with(|s| s.saver.clone()) {
            saver.wait_until(Instant::now() + SAVE_LIMIT);
        }
    }

    pub fn is_on(&self) -> bool {
        self.0.is_some()
    }

    /// The adapter's address is known: its own bonds from now on, and with
    /// them the keys taken from Windows
    pub fn open_for_adapter(&self, local: &Addr) {
        self.with(|s| {
            let Some(shared) = s.files.bonds.clone() else { return };
            let own = le_bond_file::TlvFile::open_for_adapter(&shared, local);
            s.tlv = Box::new(own.saved_by(s.saver.clone()));
            s.held = Some(le_bond_file::adapter_file(&shared, local));
        });
        let Some(file) = self.with(|s| s.files.imported.clone()) else { return };
        let pending = le_import::load(&file);
        for p in &pending {
            let added = self.add_from_windows(&p.classic, &p.bond);
            tracing::info!(target: "le", "Windows' LE keys of a paired device: {added:?}");
        }
        if pending.is_empty() {
            return;
        }
        le_import::remove(&file, self.with(|s| s.saver.clone()).as_ref());
    }

    // ---- LE devices ----

    /// The key an LE link to this identity is encrypted with
    pub fn key_for(&self, identity: &LeAddr) -> Option<ImportedLeBond> {
        let is = |b: &ImportedLeBond| b.identity_addr == identity.addr && b.identity_addr_type == identity.addr_type;
        self.with(|s| s.bonds().into_iter().map(|b| b.2).find(|b| is(b) && !is_none(&b.ltk)))
    }

    /// What a bonded device subscribed to in the PC's GATT server, and the
    /// hash of the database it knew then
    pub fn client_configs(&self, identity: &LeAddr) -> Option<ClientConfigs> {
        self.with(|s| {
            let slot = s.client_slot(&identity.addr)?;
            decode_configs(&s.tlv.get(tag(b"AWS", slot))?)
        })
    }

    /// Nothing is kept of a device without a bond
    pub fn store_client_configs(&self, identity: &LeAddr, hash: &[u8; 16], configs: &[(u16, u16)]) {
        self.with(|s| {
            // The slot of its bond, so that both go together
            let Some(slot) = s.bonds().iter().find(|b| b.2.identity_addr == identity.addr).map(|b| b.0) else { return };
            if let Some(old) = s.client_slot(&identity.addr).filter(|&o| o != slot) {
                s.tlv.delete(tag(b"AWS", old));
            }
            s.tlv.store(tag(b"AWS", slot), &encode_configs(&identity.addr, hash, configs));
        });
    }

    /// The identity behind a resolvable private address
    pub fn resolve(&self, addr: &LeAddr) -> Option<LeAddr> {
        if !addr.is_rpa() {
            return None;
        }
        self.with(|s| {
            let b = s.bonds().into_iter().map(|b| b.2).find(|b| bt_stack::resolves(&b.irk, BdAddr(addr.addr)))?;
            Some(LeAddr { addr: b.identity_addr, addr_type: b.identity_addr_type })
        })
    }

    /// Keeps what an LE pairing gave: the identity it is kept under, and how
    /// many bonds there are now
    pub fn store_pairing(&self, peer: LeAddr, bond: &Bond, keys: &Keys) -> (LeAddr, usize) {
        let Some((identity, count)) = self.store_le_pairing(peer, bond) else { return (peer, 0) };
        if self.with(|s| s.cross_keys) {
            if bond.link_key.is_some() {
                // With CT2 on both sides the key comes from h7, else from h6
                let function = if bond.link_key_h7 { "h7" } else { "h6" };
                tracing::info!(target: "le", "LE pairing: BR/EDR link key made with the {function} key function");
            }
            let outcome = keys.with(|k| from_le(k, &identity, bond));
            // No address here: logs go into public issues
            tracing::info!(target: "le", "LE pairing: BR/EDR link key {outcome}");
        }
        self.wait_saved();
        (identity, count)
    }

    /// The same without the BR/EDR key: of a device that connected to the
    /// sink tool, which is an LE device to it. None: it gave no key to keep.
    /// Does not wait until the bond is saved: the LE Audio thread asks.
    pub fn store_le_pairing(&self, peer: LeAddr, bond: &Bond) -> Option<(LeAddr, usize)> {
        let b = bond_of(bond, peer)?;
        let count = self.with(|s| {
            s.add(&b);
            s.bonds().len()
        });
        Some((LeAddr { addr: b.identity_addr, addr_type: b.identity_addr_type }, count))
    }

    /// From this adapter's file only
    pub fn delete(&self, identity: &Addr) -> Vec<ImportedLeBond> {
        let gone = self.with(|s| {
            let gone: Vec<_> = s.bonds().into_iter().filter(|b| b.2.identity_addr == *identity).collect();
            gone.iter().for_each(|b| s.drop_slot(b.0));
            gone.into_iter().map(|b| b.2).collect()
        });
        self.wait_saved();
        gone
    }

    /// From every adapter's
    pub fn forget(&self, identity: &Addr) -> bool {
        let forgetting = Forgetting::begin();
        self.delete(identity);
        let (files, saver) = self.with(|s| {
            let files = s.files.bonds.clone().map(|f| (s.held.clone().unwrap_or_else(|| f.clone()), f));
            (files, s.saver.clone())
        });
        if let Some((held, shared)) = files {
            forget_in_others(&shared, &held, identity, saver.as_ref());
            drop(forgetting);
            self.wait_saved();
        }
        self.is_on()
    }

    /// Puts bonds back where the device has no new one; how many
    pub fn restore(&self, identity: &Addr, bonds: &[ImportedLeBond]) -> Option<usize> {
        if !self.is_on() {
            return None;
        }
        let back = self.with(|s| {
            if s.bonds().iter().any(|b| b.2.identity_addr == *identity) {
                return 0;
            }
            bonds.iter().for_each(|b| {
                s.add(b);
            });
            bonds.len()
        });
        self.wait_saved();
        Some(back)
    }

    // ---- LE keys of classic devices ----

    pub fn keys_of_classic(&self, addr: &Addr) -> Result<LeKeys, CtkdOutcome> {
        if !self.is_on() {
            return Err(CtkdOutcome::NoLe);
        }
        self.with(|s| Some(s.keys_of_classic(addr).ok_or_else(|| s.outcome(addr)))).unwrap_or(Err(CtkdOutcome::NoLe))
    }

    pub fn add_from_windows(&self, classic: &Addr, bond: &ImportedLeBond) -> LeBondAdded {
        if !self.is_on() {
            return LeBondAdded::NoLe;
        }
        let kept = self.with(|s| {
            let kept = s.keys_of_classic(classic).is_some();
            if !kept {
                s.add_of_classic(classic, bond);
            }
            kept
        });
        if kept {
            return LeBondAdded::Kept;
        }
        tracing::info!(
            target: "le",
            "Windows' LE keys taken (identity type {}, IRK {})",
            bond.identity_addr_type,
            if is_none(&bond.irk) { "none" } else { "taken" }
        );
        LeBondAdded::Added
    }

    /// The link key they were made from is gone, and they with it
    pub fn forget_of_classic(&self, addr: &Addr) {
        self.with(|s| {
            if let Some(slot) = (0..MAX_BONDS).find(|i| s.came_from(*i, addr)) {
                s.drop_slot(slot);
                s.asked.retain(|a| a != addr);
                s.outcomes.retain(|o| o.0 != *addr);
            }
        });
    }

    /// The device has a new link key, which its LE keys are made from anew
    pub fn on_paired(&self, addr: Addr) {
        self.with(|s| s.paired.push(addr));
    }

    /// A link was encrypted. `secure`: with Secure Connections; `central`:
    /// this side leads it, and so the exchange of keys. Whether to ask now.
    pub fn on_encrypted(&self, addr: Addr, secure: bool, central: bool) -> bool {
        self.with(|s| {
            let paired = s.paired.contains(&addr);
            s.paired.retain(|a| *a != addr);
            if !s.cross_keys {
                return false;
            }
            if !secure || !central {
                let why = if secure { CtkdOutcome::DeviceLed } else { CtkdOutcome::NotSecure };
                s.set_outcome(addr, why, true);
                return false;
            }
            if !paired {
                if s.asked.contains(&addr) || s.keys_of_classic(&addr).is_some() {
                    return false;
                }
                tracing::info!(target: "le", "CTKD: asking {} for its LE keys", addr_str(&addr));
            }
            s.asked.push(addr);
            s.set_outcome(addr, CtkdOutcome::Asking, false);
            true
        })
    }

    /// What came of asking a classic device, or of its own asking
    pub fn on_cross_keys(&self, addr: Addr, result: &Result<Bond, CrossFailure>) {
        let public = LeAddr { addr, addr_type: LeAddr::PUBLIC };
        if let Some(b) = result.as_ref().ok().and_then(|b| bond_of(b, public)) {
            self.with(|s| {
                s.add_of_classic(&addr, &b);
                s.outcomes.retain(|o| o.0 != addr);
            });
            tracing::info!(
                target: "le",
                "CTKD: {} gave its LE keys (identity {}, type {}, IRK {})",
                addr_str(&addr),
                addr_str(&b.identity_addr),
                b.identity_addr_type,
                if is_none(&b.irk) { "none" } else { "received" }
            );
            return;
        }
        let (outcome, status, reason) = match result {
            Ok(_) => (CtkdOutcome::NoneGiven, status::SUCCESS, 0),
            Err(CrossFailure::NotSecure) => {
                return self.with(|s| s.set_outcome(addr, CtkdOutcome::NotSecure, true));
            }
            Err(CrossFailure::NoChannel) => {
                self.with(|s| s.set_outcome(addr, CtkdOutcome::NoSupport, false));
                return tracing::info!(target: "le", "CTKD: {} does not take SMP over BR/EDR", addr_str(&addr));
            }
            Err(CrossFailure::Pairing(failure)) => match *failure {
                PairFailure::Timeout => (CtkdOutcome::NoAnswer, status::CONNECTION_TIMEOUT, 0),
                // Asked again at its next connection
                PairFailure::LinkDown(_) => (CtkdOutcome::NotAsked, status::REMOTE_USER_TERMINATED, 0),
                PairFailure::Refused(reason) | PairFailure::Rejected(reason) => {
                    (CtkdOutcome::Refused, status::AUTHENTICATION_FAILURE, reason)
                }
                PairFailure::Encryption(s) => (CtkdOutcome::Refused, s, 0),
            },
        };
        self.with(|s| {
            if outcome == CtkdOutcome::NotAsked {
                s.asked.retain(|a| *a != addr);
            }
            s.set_outcome(addr, outcome, false);
        });
        tracing::info!(
            target: "le",
            "CTKD: no LE keys from {} ({outcome:?}, status {status:#04x}, reason {reason:#04x})",
            addr_str(&addr)
        );
    }
}

fn forget_in_others(shared: &Path, held: &Path, identity: &Addr, saver: Option<&Arc<Saver>>) {
    match le_bond_file::forget_except(shared, Some(held), identity, saver) {
        Ok(n) => tracing::debug!("LE bond forgotten: {n} more in the other adapters' files"),
        Err(e) => tracing::warn!("LE bond forgotten: another adapter's bonds file cannot be changed ({})", e.kind()),
    }
}

/// Link key types: from Secure Connections, and those a user confirmed
const UNAUTHENTICATED_P256: i32 = 7;
const AUTHENTICATED: [i32; 2] = [5, 8];

/// The BR/EDR link key an LE pairing gave: what is done with it, in words. A
/// device that agreed to it uses it from then on in place of the one it had.
///
/// It is never put in place of a key a user confirmed: anybody who pairs
/// over LE under the device's address could otherwise take over its classic
/// link. That key goes, as the device has replaced it, and the classic side
/// pairs again.
fn from_le(keys: &mut dyn bt_api::store::LinkKeyStore, identity: &LeAddr, bond: &Bond) -> &'static str {
    if !bond.secure_connections {
        return "not derived (LE legacy pairing)";
    }
    let Some(key) = bond.link_key else { return "not derived (the device does not distribute one)" };
    // A random one names no classic device
    if identity.addr_type != LeAddr::PUBLIC {
        return "derived but not stored (the identity address is not public)";
    }
    let addr = &identity.addr;
    if keys.refuses_from_le(addr) {
        return "derived but not stored (the device turned such a key down before; its classic key stays)";
    }
    let older = keys.get(addr);
    if older.is_some_and(|o| AUTHENTICATED.contains(&o.1)) {
        keys.delete(addr);
        return "derived without authentication; the older authenticated one dropped, the classic side pairs again";
    }
    // Some devices keep using it all the same
    if let Some((older, key_type)) = older {
        keys.keep_replaced(addr, &older, key_type);
    }
    keys.put(addr, &key, UNAUTHENTICATED_P256);
    keys.mark_from_le(addr);
    if older.is_some() { "derived and stored in place of the older one" } else { "derived and stored" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: Addr = [0, 0xA2, 0xD0, 0, 0, 2];

    fn bond(n: u8) -> ImportedLeBond {
        ImportedLeBond {
            identity_addr_type: 1,
            identity_addr: [0xC0, 0, 0, 0, 0, n],
            irk: [n; 16],
            ltk: [n + 1; 16],
            key_size: 16,
            ediv: 0x1234,
            rand: [1, 2, 3, 4, 5, 6, 7, n],
            authenticated: false,
            secure_connection: true,
        }
    }

    fn given(link_key: Option<[u8; 16]>) -> Bond {
        Bond {
            irk: Some([3; 16]),
            ltk: Some([4; 16]),
            key_size: 16,
            secure_connections: true,
            link_key,
            ..Bond::default()
        }
    }

    fn bonds() -> Bonds {
        Bonds::new(BondFiles::default(), true, None)
    }

    #[test]
    fn a_bond_is_kept_as_btstack_keeps_it() {
        let v = encode(7, &bond(9));
        let mut file = b"BTstack\0".to_vec();
        file.extend(tag(b"BTD", 0).to_be_bytes());
        file.extend((v.len() as u32).to_be_bytes());
        file.extend(&v);
        let read = le_bond_file::parse(&file)[0];
        let b = bond(9);
        assert_eq!((read.addr_type, read.addr, read.irk, read.ltk), (1, b.identity_addr, b.irk, b.ltk));
        assert_eq!((read.ediv, read.rand, read.key_size, read.secure_connection), (b.ediv, b.rand, 16, true));
        assert_eq!(decode(&v), Some((7, b)));
        assert_eq!(decode(&v[1..]), None);
    }

    #[test]
    fn a_device_has_one_bond_and_the_oldest_makes_room() {
        let b = bonds();
        assert_eq!(b.restore(&[0; 6], &(0..64).map(bond).collect::<Vec<_>>()), Some(64));
        b.with(|s| s.add(&ImportedLeBond { ltk: [0xEE; 16], ..bond(0) }));
        assert_eq!(b.with(|s| s.bonds().len()), 64);
        let id = |n| LeAddr { addr: bond(n).identity_addr, addr_type: 1 };
        assert_eq!(b.key_for(&id(0)).unwrap().ltk, [0xEE; 16]);
        b.with(|s| s.add(&bond(100)));
        assert!(b.key_for(&id(1)).is_none() && b.key_for(&id(0)).is_some() && b.key_for(&id(100)).is_some());
        assert_eq!(b.delete(&id(100).addr).len(), 1);
        assert_eq!(b.restore(&id(0).addr, &[bond(0)]), Some(0));
        assert!(Bonds::default().restore(&id(0).addr, &[]).is_none());
    }

    #[test]
    fn what_a_device_subscribed_to_goes_with_its_bond() {
        let b = bonds();
        let id = LeAddr { addr: bond(1).identity_addr, addr_type: bond(1).identity_addr_type };
        let configs = [(8, 2), (17, 1)];
        b.store_client_configs(&id, &[7; 16], &configs);
        assert_eq!(b.client_configs(&id), None, "not bonded");
        b.with(|s| s.add(&bond(2)));
        b.with(|s| s.add(&bond(1)));
        b.store_client_configs(&id, &[7; 16], &configs);
        assert_eq!(b.client_configs(&id), Some(([7; 16], configs.to_vec())));
        b.store_client_configs(&id, &[8; 16], &[]);
        assert_eq!(b.client_configs(&id), Some(([8; 16], Vec::new())));
        // Paired anew: it subscribes anew
        b.with(|s| s.add(&bond(1)));
        assert_eq!(b.client_configs(&id), None);
        b.store_client_configs(&id, &[7; 16], &configs);
        b.delete(&id.addr);
        assert_eq!(b.client_configs(&id), None);
        // Broken values
        assert_eq!(decode_configs(&[0; 21]), None);
        assert_eq!(decode_configs(&[0; 25]), Some(([0; 16], Vec::new())));
    }

    #[test]
    fn a_classic_device_is_asked_once_and_after_each_pairing() {
        let b = bonds();
        assert_eq!(b.keys_of_classic(&DEVICE), Err(CtkdOutcome::NotAsked));
        assert!(!b.on_encrypted(DEVICE, false, true));
        assert_eq!(b.keys_of_classic(&DEVICE), Err(CtkdOutcome::NotSecure));
        assert!(!b.on_encrypted(DEVICE, true, false));
        assert_eq!(b.keys_of_classic(&DEVICE), Err(CtkdOutcome::DeviceLed));
        assert!(b.on_encrypted(DEVICE, true, true));
        assert_eq!(b.keys_of_classic(&DEVICE), Err(CtkdOutcome::Asking));
        let failed = |f| Err(CrossFailure::Pairing(f));
        b.on_cross_keys(DEVICE, &failed(PairFailure::Refused(5)));
        assert!(!b.on_encrypted(DEVICE, true, true) && !b.on_encrypted(DEVICE, false, true));
        assert_eq!(b.keys_of_classic(&DEVICE), Err(CtkdOutcome::Refused));
        b.on_paired(DEVICE);
        assert!(b.on_encrypted(DEVICE, true, true));
        // The link ended: its next connection asks again
        b.on_cross_keys(DEVICE, &failed(PairFailure::LinkDown(8)));
        assert!(b.on_encrypted(DEVICE, true, true));
        b.on_cross_keys(DEVICE, &Ok(given(None)));
        let keys = b.keys_of_classic(&DEVICE).unwrap();
        assert_eq!((keys.identity_addr, keys.identity_addr_type, keys.generation), (DEVICE, 0, 1));
        b.on_paired(DEVICE);
        assert!(b.on_encrypted(DEVICE, true, true));
        b.on_cross_keys(DEVICE, &Ok(given(None)));
        assert_eq!(b.keys_of_classic(&DEVICE).unwrap().generation, 2);
        assert_eq!(b.add_from_windows(&DEVICE, &bond(1)), LeBondAdded::Kept);
        b.forget_of_classic(&DEVICE);
        assert_eq!(b.keys_of_classic(&DEVICE), Err(CtkdOutcome::NotAsked));
        assert_eq!(b.add_from_windows(&DEVICE, &bond(1)), LeBondAdded::Added);
        assert_eq!(b.keys_of_classic(&DEVICE).unwrap().identity_addr, bond(1).identity_addr);
        let off = Bonds::default();
        assert!(!off.on_encrypted(DEVICE, true, true));
        assert_eq!(off.keys_of_classic(&DEVICE), Err(CtkdOutcome::NoLe));
    }

    #[test]
    fn a_link_key_from_an_le_pairing_never_replaces_a_confirmed_one() {
        let keys = Keys::new(None, None);
        let public = LeAddr { addr: DEVICE, addr_type: 0 };
        let stored = |addr, b: &Bond| keys.with(|k| from_le(k, &addr, b));
        let now = || keys.with(|k| k.get(&DEVICE));
        assert!(stored(public, &Bond { secure_connections: false, ..given(None) }).contains("legacy"));
        assert!(stored(public, &given(None)).contains("does not distribute"));
        assert!(stored(LeAddr { addr_type: 1, ..public }, &given(Some([6; 16]))).contains("not public"));
        assert_eq!(now(), None);
        assert_eq!(stored(public, &given(Some([6; 16]))), "derived and stored");
        assert_eq!(now(), Some(([6; 16], 7)));
        assert!(stored(public, &given(Some([7; 16]))).contains("in place"));
        keys.with(|k| k.put(&DEVICE, &[8; 16], 8));
        assert!(stored(public, &given(Some([9; 16]))).contains("dropped"));
        assert_eq!(now(), None);
    }

    mod fuzz {
        use proptest::collection::vec;
        use proptest::prelude::*;

        use super::*;

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// Any record of the file; one that is taken is written the same
            #[test]
            fn any_record(v in vec(prop_oneof![2 => 0u8..2, 1 => any::<u8>()], 0..100)) {
                if let Some((sequence, bond)) = decode(&v) {
                    prop_assert_eq!(decode(&encode(sequence, &bond)), Some((sequence, bond)));
                }
                if let Some((hash, configs)) = decode_configs(&v) {
                    let again = encode_configs(&[7; 6], &hash, &configs);
                    prop_assert_eq!(decode_configs(&again), Some((hash, configs)));
                }
            }
        }
    }
}
