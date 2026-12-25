//! The pairing keys: the role [`Pairing`], a device's keys taken out of the
//! stack ([`PairingBackup`]) and the LE bonds of classic devices. Keys are
//! secrets: nothing here logs them.

use crate::le::LeKeys;

/// Why BlueCaster has no LE keys of a classic device (issue #86: "not
/// available" alone did not say)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtkdOutcome {
    /// The stack keeps no LE keys (LE is off), so nothing is asked
    NoLe,
    /// Not asked during this run yet (no connection since)
    NotAsked,
    /// Asked, no answer yet
    Asking,
    /// The link is not encrypted with Secure Connections
    NotSecure,
    /// The device opened the connection; only one BlueCaster opens asks
    DeviceLed,
    /// The device does not take SMP over BR/EDR (no CID 7)
    NoSupport,
    /// The device refused
    Refused,
    /// The device did not answer in time
    NoAnswer,
    /// The device answered without keys
    NoneGiven,
}

/// An LE bond to add ([`Pairing::add_le_bond`]); keys most
/// significant octet first, as printed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportedLeBond {
    /// Public 0, random 1 (as [`crate::LeAddr::addr_type`])
    pub identity_addr_type: u8,
    pub identity_addr: [u8; 6],
    /// All zero: none
    pub irk: [u8; 16],
    pub ltk: [u8; 16],
    pub key_size: u8,
    pub ediv: u16,
    /// Most significant octet first
    pub rand: [u8; 8],
    pub authenticated: bool,
    pub secure_connection: bool,
}

/// What [`Pairing::add_le_bond`] did
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeBondAdded {
    Added,
    /// The device has LE keys already
    Kept,
    /// The stack keeps no LE keys (LE is off)
    NoLe,
    Failed,
}

/// The pairing keys of a device [`Pairing::take_pairing`] took out of the
/// stack (no Debug: they are secrets)
#[derive(Clone)]
pub struct PairingBackup {
    pub addr: [u8; 6],
    /// The adapter they were taken from (None: its address was not read)
    pub adapter: Option<[u8; 6]>,
    /// The link key and its HCI key type
    pub link_key: Option<([u8; 16], i32)>,
    pub le_bonds: Vec<ImportedLeBond>,
}

impl PairingBackup {
    /// A backup of a link key alone, as [`Pairing::take_pairing`] makes one
    /// (for tests of what keeps the backups)
    #[doc(hidden)]
    pub fn of_link_key(addr: [u8; 6], adapter: Option<[u8; 6]>, key: [u8; 16], key_type: i32) -> PairingBackup {
        PairingBackup { addr, adapter, link_key: Some((key, key_type)), le_bonds: Vec::new() }
    }

    /// The backup as one line of text, for a file encrypted like the link
    /// keys ([`PairingBackup::from_line`] reads it): the device, the
    /// adapter (`-`: not known), then `K` key type for the link key and
    /// `B` ... for each LE bond
    pub fn to_line(&self) -> String {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let mut line = format!("{} {}", hex(&self.addr), self.adapter.map_or("-".into(), |a| hex(&a)));
        if let Some((key, key_type)) = &self.link_key {
            line.push_str(&format!(" K {} {key_type}", hex(key)));
        }
        for b in &self.le_bonds {
            line.push_str(&format!(
                " B {} {} {} {} {} {} {} {} {}",
                b.identity_addr_type,
                hex(&b.identity_addr),
                hex(&b.irk),
                hex(&b.ltk),
                b.key_size,
                b.ediv,
                hex(&b.rand),
                u8::from(b.authenticated),
                u8::from(b.secure_connection)
            ));
        }
        line
    }

    /// A backup from its line ([`PairingBackup::to_line`]); None for a
    /// line that is not one
    pub fn from_line(line: &str) -> Option<PairingBackup> {
        fn bytes<const N: usize>(s: &str) -> Option<[u8; N]> {
            let s = s.as_bytes();
            if s.len() != N * 2 {
                return None;
            }
            let digit = |c: u8| char::from(c).to_digit(16);
            let mut out = [0u8; N];
            for (i, o) in out.iter_mut().enumerate() {
                *o = (digit(s[i * 2])? * 16 + digit(s[i * 2 + 1])?) as u8;
            }
            Some(out)
        }
        let mut t = line.split_whitespace();
        let addr = bytes::<6>(t.next()?)?;
        let adapter = match t.next()? {
            "-" => None,
            a => Some(bytes::<6>(a)?),
        };
        let mut backup = PairingBackup { addr, adapter, link_key: None, le_bonds: Vec::new() };
        while let Some(kind) = t.next() {
            match kind {
                "K" => backup.link_key = Some((bytes::<16>(t.next()?)?, t.next()?.parse().ok()?)),
                "B" => backup.le_bonds.push(ImportedLeBond {
                    identity_addr_type: t.next()?.parse().ok()?,
                    identity_addr: bytes::<6>(t.next()?)?,
                    irk: bytes::<16>(t.next()?)?,
                    ltk: bytes::<16>(t.next()?)?,
                    key_size: t.next()?.parse().ok()?,
                    ediv: t.next()?.parse().ok()?,
                    rand: bytes::<8>(t.next()?)?,
                    authenticated: t.next()? == "1",
                    secure_connection: t.next()? == "1",
                }),
                _ => return None,
            }
        }
        Some(backup)
    }

    /// No key was taken: nothing to put back
    pub fn is_empty(&self) -> bool {
        self.link_key.is_none() && self.le_bonds.is_empty()
    }
}

/// The pairing keys of the running stack and its files: classic link keys
/// and LE bonds.
pub trait Pairing: Send + Sync {
    /// Drops `addr`'s link key from the running stack and the files (every
    /// adapter's): the device can no longer connect by itself. False when
    /// the stack did not answer.
    fn forget_link_key(&self, addr: [u8; 6]) -> bool;

    /// Takes the pairing keys of `addr` out of the running stack, the
    /// adapter's own ones only (its link key with `classic`, its LE bonds
    /// with `le`), and hands them back for [`Pairing::restore_pairing`]: the
    /// next connection pairs anew, and if that fails the keys go back. The
    /// other adapters' keys of the device stay (they may still work there).
    /// None when the stack did not answer.
    fn take_pairing(&self, addr: [u8; 6], classic: bool, le: bool) -> Option<PairingBackup>;

    /// Puts back what [`Pairing::take_pairing`] took, where the device has
    /// no new keys yet (a pairing anew that succeeded stays). How many keys
    /// went back; None when they could not go back now (the stack did not
    /// answer, or it runs another adapter): the caller keeps the backup.
    fn restore_pairing(&self, backup: &PairingBackup) -> Option<usize>;

    /// Drops the LE bond of the identity `addr` (and the set's key kept with
    /// it) from the running stack, which writes its bonds file. False when
    /// no stack with LE holds the bonds: the caller edits the files.
    fn forget_le_bond(&self, addr: [u8; 6]) -> bool;

    /// Drops `addr`'s link key alone from the running stack and its file
    /// (one from an LE pairing, issue #86). False when the stack did not
    /// answer.
    fn forget_link_key_only(&self, addr: [u8; 6]) -> bool;

    /// Stores a link key in the running stack and its file (one taken from
    /// Windows): the device connects with it from then on. False when the
    /// stack did not answer.
    fn store_link_key(&self, addr: [u8; 6], key: [u8; 16], key_type: i32) -> bool;

    /// The LE keys of the classic device `addr` (derived from its link key),
    /// else why there are none; None when the stack did not answer
    fn le_keys(&self, addr: [u8; 6]) -> Option<Result<LeKeys, CtkdOutcome>>;

    /// Adds an LE bond of the classic device `classic` taken from Windows;
    /// None when the stack did not answer
    fn add_le_bond(&self, classic: [u8; 6], bond: ImportedLeBond) -> Option<LeBondAdded>;
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn a_backup_reads_back_from_its_line() {
        let bond = ImportedLeBond {
            identity_addr_type: 1,
            identity_addr: [1, 2, 3, 4, 5, 6],
            irk: [0x11; 16],
            ltk: [0x22; 16],
            key_size: 16,
            ediv: 0xBEEF,
            rand: [0x33; 8],
            authenticated: true,
            secure_connection: false,
        };
        let backup = PairingBackup {
            addr: [1, 2, 3, 4, 5, 6],
            adapter: Some([0xA1; 6]),
            link_key: Some(([0x44; 16], 7)),
            le_bonds: vec![bond, ImportedLeBond { secure_connection: true, ..bond }],
        };
        let read = PairingBackup::from_line(&backup.to_line()).unwrap();
        assert_eq!((read.addr, read.adapter, read.link_key), (backup.addr, backup.adapter, backup.link_key));
        assert_eq!(read.le_bonds, backup.le_bonds);
        // A link key alone, the adapter not known
        let alone = PairingBackup::of_link_key([9; 6], None, [8; 16], 4);
        let read = PairingBackup::from_line(&alone.to_line()).unwrap();
        assert_eq!((read.adapter, read.link_key, read.le_bonds.len()), (None, Some(([8; 16], 4)), 0));
        for bad in ["", "010203040506", "010203040506 - K 44", "010203040506 - X"] {
            assert!(PairingBackup::from_line(bad).is_none(), "{bad}");
        }
    }

    /// The device, its link key and the key's type
    type StoredKey = ([u8; 6], [u8; 16], i32);

    /// A host with no stack behind it: the link keys, in memory
    #[derive(Default)]
    struct Fake(Mutex<Vec<StoredKey>>);

    impl Fake {
        fn take(&self, addr: [u8; 6]) -> Option<([u8; 16], i32)> {
            let mut keys = self.0.lock().unwrap();
            let i = keys.iter().position(|k| k.0 == addr)?;
            let (_, key, key_type) = keys.remove(i);
            Some((key, key_type))
        }
    }

    impl Pairing for Fake {
        fn forget_link_key(&self, addr: [u8; 6]) -> bool {
            self.take(addr);
            true
        }

        fn take_pairing(&self, addr: [u8; 6], classic: bool, _: bool) -> Option<PairingBackup> {
            let link_key = if classic { self.take(addr) } else { None };
            Some(PairingBackup { addr, adapter: None, link_key, le_bonds: Vec::new() })
        }

        fn restore_pairing(&self, backup: &PairingBackup) -> Option<usize> {
            let Some((key, key_type)) = backup.link_key else { return Some(0) };
            self.store_link_key(backup.addr, key, key_type).then_some(1)
        }

        fn forget_le_bond(&self, _: [u8; 6]) -> bool {
            false
        }

        fn forget_link_key_only(&self, addr: [u8; 6]) -> bool {
            self.forget_link_key(addr)
        }

        fn store_link_key(&self, addr: [u8; 6], key: [u8; 16], key_type: i32) -> bool {
            self.0.lock().unwrap().push((addr, key, key_type));
            true
        }

        fn le_keys(&self, _: [u8; 6]) -> Option<Result<LeKeys, CtkdOutcome>> {
            Some(Err(CtkdOutcome::NoLe))
        }

        fn add_le_bond(&self, _: [u8; 6], _: ImportedLeBond) -> Option<LeBondAdded> {
            Some(LeBondAdded::NoLe)
        }
    }

    #[test]
    fn a_pairing_is_taken_and_put_back_without_a_stack() {
        let host: &dyn Pairing = &Fake::default();
        let device = [9; 6];
        assert!(host.store_link_key(device, [8; 16], 4));
        let backup = host.take_pairing(device, true, true).unwrap();
        assert!(!backup.is_empty());
        assert!(host.take_pairing(device, true, true).unwrap().is_empty());
        assert_eq!(host.restore_pairing(&backup), Some(1));
        assert_eq!(host.take_pairing(device, true, false).unwrap().link_key, Some(([8; 16], 4)));
        assert_eq!(host.le_keys(device), Some(Err(CtkdOutcome::NoLe)));
    }
}
