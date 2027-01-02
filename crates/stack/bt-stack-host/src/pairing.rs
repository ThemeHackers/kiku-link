//! The role `Pairing`: the link keys and the LE bonds

use bt_api::{CtkdOutcome, ImportedLeBond, LeBondAdded, LeKeys, Pairing, PairingBackup, addr_str};

use crate::StackHost;
use crate::le_audio::modules::csip;
use crate::state::Addr;

impl StackHost {
    fn local(&self) -> Option<Addr> {
        self.stack.controller().addr.map(|a| a.0)
    }

    /// The coordinated set of a device whose bond goes
    pub(crate) fn forget_set(&self, addr: Addr) {
        if let Some(p) = &self.profiles {
            p.poster.post(move |ctx| csip::forget_stored(ctx, addr));
        }
    }
}

impl Pairing for StackHost {
    fn forget_link_key(&self, addr: [u8; 6]) -> bool {
        self.keys.forget(addr, self.local());
        // With LE devices on, its LE side may be one the user added
        if !self.le_audio {
            self.bonds.forget_of_classic(&addr);
            self.bonds.wait_saved();
        }
        true
    }

    fn take_pairing(&self, addr: [u8; 6], classic: bool, le: bool) -> Option<PairingBackup> {
        let link_key = self.keys.with(|k| {
            let key = if classic { k.get(&addr) } else { None };
            if key.is_some() {
                k.delete(&addr);
            }
            key
        });
        self.keys.wait_saved();
        let le_bonds = if le { self.bonds.delete(&addr) } else { Vec::new() };
        if le {
            self.forget_set(addr);
        }
        tracing::info!(
            "pairing of {} taken out on this adapter: link key {}, {} LE bond(s)",
            addr_str(&addr),
            if link_key.is_some() { "yes" } else { "none" },
            le_bonds.len()
        );
        Some(PairingBackup { addr, adapter: self.local(), link_key, le_bonds })
    }

    /// LE bonds in the backup cannot go back with LE off: None with any, so
    /// that the caller keeps them for a stack that has LE
    fn restore_pairing(&self, backup: &PairingBackup) -> Option<usize> {
        if backup.adapter.is_some() && self.local() != backup.adapter {
            tracing::warn!("pairing of {}: another adapter runs now, not put back", addr_str(&backup.addr));
            return None;
        }
        let mut back = 0;
        if let Some((key, key_type)) = &backup.link_key {
            self.keys.with(|k| {
                if k.get(&backup.addr).is_none() {
                    k.put(&backup.addr, key, *key_type);
                    back += 1;
                }
            });
            self.keys.wait_saved();
        }
        let bonds = match &backup.le_bonds[..] {
            [] => Some(0),
            list => self.bonds.restore(&backup.addr, list),
        };
        back += bonds.unwrap_or(0);
        tracing::info!("pairing of {}: {back} key(s) put back", addr_str(&backup.addr));
        bonds.map(|_| back)
    }

    fn forget_le_bond(&self, addr: [u8; 6]) -> bool {
        self.forget_set(addr);
        self.bonds.forget(&addr)
    }

    fn forget_link_key_only(&self, addr: [u8; 6]) -> bool {
        self.keys.forget(addr, self.local());
        true
    }

    fn store_link_key(&self, addr: [u8; 6], key: [u8; 16], key_type: i32) -> bool {
        self.keys.with(|k| k.put(&addr, &key, key_type));
        self.keys.wait_saved();
        true
    }

    fn le_keys(&self, addr: [u8; 6]) -> Option<Result<LeKeys, CtkdOutcome>> {
        Some(self.bonds.keys_of_classic(&addr))
    }

    fn add_le_bond(&self, classic: [u8; 6], bond: ImportedLeBond) -> Option<LeBondAdded> {
        let added = self.bonds.add_from_windows(&classic, &bond);
        self.bonds.wait_saved();
        Some(added)
    }
}
