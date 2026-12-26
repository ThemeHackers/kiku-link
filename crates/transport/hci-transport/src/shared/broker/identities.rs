//! LE devices that change their address (private addresses), and who they
//! are.
//!
//! A device with LE Privacy advertises from a resolvable private address,
//! another one every few minutes. Its Identity Resolving Key (IRK), which it
//! gave Windows as they paired, tells whether an address is one of its own.
//! Windows gives the key to its controller with LE Add Device To Resolving
//! List, and the broker, which plays that controller, resolves addresses
//! here in software: the adapter's own resolving list stays unused, as the
//! adapter also serves this host.
//!
//! The keys are secrets. They stay in memory, and only for as long as
//! Windows keeps the device in its list: never write them to a file, a log
//! or the trace.

use super::super::vhci::{LIST_SIZE, encrypt};

pub(super) const OP_ADD: u16 = 0x2027;
pub(super) const OP_REMOVE: u16 = 0x2028;
pub(super) const OP_CLEAR: u16 = 0x2029;
pub(super) const OP_READ_PEER_ADDRESS: u16 = 0x202B;
pub(super) const OP_ENABLE: u16 = 0x202D;

const UNKNOWN_CONNECTION: u8 = 0x02;
const MEMORY_FULL: u8 = 0x07;
const INVALID_PARAMETERS: u8 = 0x12;

/// An LE device address with its type: 0 public, 1 random
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LeAddress {
    pub kind: u8,
    pub addr: [u8; 6],
}

impl LeAddress {
    /// Type and address as HCI has them; types 2 and 3 are the identities 0
    /// and 1
    pub(super) fn read(p: &[u8]) -> Option<LeAddress> {
        Some(LeAddress { kind: p.first()? & 1, addr: p.get(1..7)?.try_into().ok()? })
    }

    /// The type is unknown: a random address by its form is taken as one
    pub(super) fn resolvable(self) -> bool {
        self.kind == 1 && self.addr[5] >> 6 == 0b01
    }
}

/// No Debug: it has a key
struct Entry {
    identity: LeAddress,
    /// None: all zeros, the device has no private addresses
    irk: Option<[u8; 16]>,
    /// The private address it used last
    last: Option<[u8; 6]>,
}

impl Entry {
    /// The address was made with this device's key: its lower half is the
    /// hash `ah` of its upper half (Core Vol 3 Part H, 2.2.2)
    fn made(&self, address: LeAddress) -> bool {
        let Some(irk) = self.irk.filter(|_| address.resolvable()) else { return false };
        // Key and plaintext, least significant octet first: the random part,
        // padded with zeros
        let mut block = [0u8; 32];
        block[..16].copy_from_slice(&irk);
        block[16..19].copy_from_slice(&address.addr[3..]);
        encrypt(&block).is_some_and(|hash| hash[..3] == address.addr[..3])
    }
}

/// Windows' resolving list
#[derive(Default)]
pub(super) struct Identities {
    list: Vec<Entry>,
    /// Windows turned address resolution on: it gets identities in reports
    /// and connections, else the addresses as they were received
    pub on: bool,
}

impl Identities {
    /// Windows' command about the list: the answer's return parameters
    pub(super) fn command(&mut self, op: u16, p: &[u8]) -> Option<Vec<u8>> {
        Some(match op {
            OP_ADD => vec![self.add(p)],
            OP_REMOVE => {
                let Some(identity) = LeAddress::read(p).filter(|_| p.len() == 7) else {
                    return Some(vec![INVALID_PARAMETERS]);
                };
                match self.list.iter().position(|e| e.identity == identity) {
                    Some(at) => {
                        self.list.remove(at);
                        vec![0]
                    }
                    None => vec![UNKNOWN_CONNECTION],
                }
            }
            OP_CLEAR => {
                self.list.clear();
                vec![0]
            }
            OP_READ_PEER_ADDRESS => {
                let identity = LeAddress::read(p);
                let last = self.list.iter().find(|e| Some(e.identity) == identity).and_then(|e| e.last);
                match last {
                    Some(address) => [&[0][..], &address].concat(),
                    None => [&[UNKNOWN_CONNECTION][..], &[0; 6]].concat(),
                }
            }
            OP_ENABLE => match p {
                &[on @ 0..=1] => {
                    self.on = on == 1;
                    vec![0]
                }
                _ => vec![INVALID_PARAMETERS],
            },
            _ => return None,
        })
    }

    /// Identity address type and address, the device's IRK, this
    /// controller's IRK (not needed: it has no private address)
    fn add(&mut self, p: &[u8]) -> u8 {
        let Some(identity) = LeAddress::read(p).filter(|_| p.len() == 39) else { return INVALID_PARAMETERS };
        let irk = p[7..23].try_into().ok().filter(|key: &[u8; 16]| key.iter().any(|&b| b != 0));
        if let Some(entry) = self.list.iter_mut().find(|e| e.identity == identity) {
            entry.irk = irk;
            return 0;
        }
        if self.list.len() >= usize::from(LIST_SIZE) {
            return MEMORY_FULL;
        }
        self.list.push(Entry { identity, irk, last: None });
        0
    }

    pub(super) fn reset(&mut self) {
        *self = Identities::default();
    }

    /// Whose private address this is
    pub(super) fn resolve(&self, address: LeAddress) -> Option<LeAddress> {
        self.list.iter().find(|e| e.made(address)).map(|e| e.identity)
    }

    /// The same for one that was just heard, or connected
    pub(super) fn heard(&mut self, address: LeAddress) -> Option<LeAddress> {
        let entry = self.list.iter_mut().find(|e| e.made(address))?;
        entry.last = Some(address.addr);
        Some(entry.identity)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The Core Specification's sample data for `ah` (Vol 3 Part H, D.7):
    /// IRK, prand 0x708194, hash 0x0DFBAA; least significant octet first
    pub const IRK: [u8; 16] =
        [0x9B, 0x7D, 0x39, 0x0A, 0xA6, 0x10, 0x10, 0x34, 0x05, 0xAD, 0xC8, 0x57, 0xA3, 0x34, 0x02, 0xEC];
    pub const PRIVATE: LeAddress = LeAddress { kind: 1, addr: [0xAA, 0xFB, 0x0D, 0x94, 0x81, 0x70] };
    pub const IDENTITY: LeAddress = LeAddress { kind: 0, addr: [0x20, 0, 0, 0xD0, 0xA2, 0] };

    /// Another private address of the same device
    pub fn another(n: u8) -> LeAddress {
        let mut block = [0u8; 32];
        block[..16].copy_from_slice(&IRK);
        block[16..19].copy_from_slice(&[n, 0x55, 0x40]);
        let hash = encrypt(&block).unwrap();
        LeAddress { kind: 1, addr: [hash[0], hash[1], hash[2], n, 0x55, 0x40] }
    }

    pub fn add(identity: LeAddress, irk: [u8; 16]) -> Vec<u8> {
        [&[identity.kind][..], &identity.addr, &irk, &[0; 16]].concat()
    }

    #[test]
    fn private_addresses_resolve() {
        let mut l = Identities::default();
        assert_eq!(l.resolve(PRIVATE), None);
        assert_eq!(l.command(OP_ADD, &add(IDENTITY, IRK)), Some(vec![0]));
        assert_eq!(l.resolve(PRIVATE), Some(IDENTITY));
        assert_eq!(l.resolve(another(7)), Some(IDENTITY));
        // Another device's, a public one, and one that is not resolvable
        let mut wrong = PRIVATE;
        wrong.addr[0] ^= 1;
        assert_eq!(l.resolve(wrong), None);
        assert_eq!(l.resolve(LeAddress { kind: 0, ..PRIVATE }), None);
        assert_eq!(l.resolve(LeAddress { kind: 1, addr: [0xAA, 0xFB, 0x0D, 0x94, 0x81, 0xF0] }), None);
        assert_eq!(l.command(OP_CLEAR, &[]), Some(vec![0]));
        assert_eq!(l.resolve(PRIVATE), None);
    }

    /// All zeros: the device has no key, and none of the addresses is its
    #[test]
    fn a_device_without_a_key() {
        let mut l = Identities::default();
        l.command(OP_ADD, &add(IDENTITY, [0; 16]));
        let mut block = [0u8; 32];
        block[16..19].copy_from_slice(&[1, 2, 0x43]);
        let hash = encrypt(&block).unwrap();
        assert_eq!(l.resolve(LeAddress { kind: 1, addr: [hash[0], hash[1], hash[2], 1, 2, 0x43] }), None);
    }

    #[test]
    fn the_address_used_last() {
        let mut l = Identities::default();
        let read = [&[IDENTITY.kind][..], &IDENTITY.addr].concat();
        let none = Some(vec![2, 0, 0, 0, 0, 0, 0]);
        assert_eq!(l.command(OP_READ_PEER_ADDRESS, &read), none);
        l.command(OP_ADD, &add(IDENTITY, IRK));
        assert_eq!(l.command(OP_READ_PEER_ADDRESS, &read), none);
        assert_eq!(l.heard(PRIVATE), Some(IDENTITY));
        assert_eq!(l.command(OP_READ_PEER_ADDRESS, &read), Some([&[0][..], &PRIVATE.addr].concat()));
    }

    #[test]
    fn the_list() {
        let mut l = Identities::default();
        let device = |n: u8| LeAddress { kind: 1, addr: [n, 1, 2, 3, 4, 0xC5] };
        let mut send = |op, p: &[u8]| l.command(op, p).unwrap()[0];
        let remove = |n: u8| [&[1][..], &device(n).addr].concat();
        for n in 0..LIST_SIZE {
            assert_eq!(send(OP_ADD, &add(device(n), IRK)), 0);
        }
        assert_eq!(send(OP_ADD, &add(device(0), IRK)), 0);
        assert_eq!(send(OP_ADD, &add(device(8), IRK)), MEMORY_FULL);
        assert_eq!(send(OP_REMOVE, &remove(3)), 0);
        assert_eq!(send(OP_REMOVE, &remove(3)), UNKNOWN_CONNECTION);
        assert_eq!(send(OP_ADD, &add(device(8), IRK)), 0);
        assert_eq!(send(OP_ADD, &[0; 38]), INVALID_PARAMETERS);
        assert_eq!(send(OP_REMOVE, &[0; 6]), INVALID_PARAMETERS);
        assert_eq!(send(OP_ENABLE, &[1]), 0);
        assert_eq!(send(OP_ENABLE, &[]), INVALID_PARAMETERS);
        assert!(l.on);
        l.reset();
        assert!(!l.on && l.list.is_empty());
        assert_eq!(l.command(0x202A, &[]), None);
    }
}
