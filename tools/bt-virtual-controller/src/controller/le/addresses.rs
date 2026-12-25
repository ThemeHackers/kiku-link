//! Addresses: the accept list, and private addresses the controller makes
//! and resolves (Core Vol 6 Part B, 1.3, 4.3.1 and 6).

use super::{Controller, connecting};
use crate::codes::error;
use crate::commands as cmd;
use crate::wire::{Params, Reader};
use crate::{BdAddr, LeAddr, Time, aes};

/// Entries in either list
const LIST_SIZE: usize = 16;

pub struct Addresses {
    pub random: Option<BdAddr>,
    accept_list: Vec<LeAddr>,
    resolving_list: Vec<Entry>,
    resolves: bool,
    /// How long a private address is used
    lifetime: Time,
}

impl Default for Addresses {
    fn default() -> Addresses {
        Addresses {
            random: None,
            accept_list: Vec::new(),
            resolving_list: Vec::new(),
            resolves: false,
            lifetime: Time::from_secs(900),
        }
    }
}

/// A device whose keys the host gave. A key of zeros: that side uses its
/// identity address.
struct Entry {
    identity: LeAddr,
    peer_key: [u8; 16],
    local_key: [u8; 16],
    /// Device privacy mode: the peer may use its identity address too
    accepts_identity: bool,
    /// The addresses used last: this controller's with when it was made, and
    /// the peer's
    local: Option<(BdAddr, Time)>,
    peer: Option<BdAddr>,
}

/// Who a device on air is
#[derive(Debug, Clone, Copy)]
pub struct Peer {
    pub on_air: LeAddr,
    /// If the controller resolved it
    pub identity: Option<LeAddr>,
}

impl Peer {
    pub fn address(&self) -> LeAddr {
        self.identity.unwrap_or(self.on_air)
    }

    /// Type and address, with types 2 and 3 for an identity
    pub fn params(&self, params: Params) -> Params {
        let kind = |a: LeAddr| u8::from(a.random);
        params.u8(self.identity.map_or(kind(self.on_air), |i| 2 + kind(i))).addr(self.address().addr)
    }

    pub fn is(&self, address: LeAddr) -> bool {
        self.on_air == address || self.identity == Some(address)
    }
}

/// The hash of a private address (Vol 3 Part H, 2.2.2)
fn hash(key: &[u8; 16], random: [u8; 3]) -> [u8; 3] {
    let mut block = [0; 16];
    block[13..].copy_from_slice(&random);
    let [.., a, b, c] = aes::encrypt(key, &block);
    [a, b, c]
}

fn is_made_with(key: &[u8; 16], address: LeAddr) -> bool {
    let [a, b, c, h @ ..] = address.addr.0;
    *key != [0; 16] && address.is_resolvable() && hash(key, [a, b, c]) == h
}

impl Controller {
    pub(super) fn address_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let status = match opcode {
            cmd::LE_SET_RANDOM_ADDRESS => {
                let address = r.addr()?;
                let legacy = self.le.sets.get(&super::advertising::LEGACY).is_some_and(|s| s.runs());
                if legacy || self.le.scan.runs() || self.le.initiating.is_some() {
                    error::COMMAND_DISALLOWED
                } else {
                    self.le.addresses.random = Some(address);
                    error::SUCCESS
                }
            }
            cmd::LE_READ_ACCEPT_LIST_SIZE | cmd::LE_READ_RESOLVING_LIST_SIZE => {
                self.complete(opcode, Params::new().u8(error::SUCCESS).u8(LIST_SIZE as u8));
                return Some(());
            }
            cmd::LE_CLEAR_ACCEPT_LIST | cmd::LE_ADD_TO_ACCEPT_LIST | cmd::LE_REMOVE_FROM_ACCEPT_LIST => {
                self.change_accept_list(opcode, r)?
            }
            cmd::LE_READ_PEER_RESOLVABLE_ADDRESS | cmd::LE_READ_LOCAL_RESOLVABLE_ADDRESS => {
                let identity = r.le_addr()?;
                let entry = self.le.addresses.resolving_list.iter().find(|e| e.identity == identity);
                let local = opcode == cmd::LE_READ_LOCAL_RESOLVABLE_ADDRESS;
                let address = entry.and_then(|e| if local { e.local.map(|l| l.0) } else { e.peer });
                let status = if entry.is_some() { error::SUCCESS } else { error::UNKNOWN_CONNECTION };
                self.complete(opcode, Params::new().u8(status).addr(address.unwrap_or(BdAddr([0; 6]))));
                return Some(());
            }
            cmd::LE_SET_RESOLVABLE_ADDRESS_TIMEOUT => {
                let seconds = r.u16().filter(|s| (1..=0x0E10).contains(s))?;
                self.le.addresses.lifetime = Time::from_secs(seconds.into());
                error::SUCCESS
            }
            cmd::LE_SET_ADDRESS_RESOLUTION_ENABLE => {
                let on = r.u8().filter(|&v| v <= 1)? != 0;
                if self.le.uses_radio() {
                    error::COMMAND_DISALLOWED
                } else {
                    self.le.addresses.resolves = on;
                    error::SUCCESS
                }
            }
            _ => self.change_resolving_list(opcode, r)?,
        };
        self.answer(opcode, status);
        Some(())
    }

    fn change_accept_list(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<u8> {
        let address = match opcode {
            cmd::LE_CLEAR_ACCEPT_LIST => None,
            _ => {
                // 0xFF, for anonymous advertisements, is not modelled
                let kind = r.u8().filter(|&k| k <= 1)?;
                Some(LeAddr { addr: r.addr()?, random: kind != 0 })
            }
        };
        let used = self.le.sets.values().any(|s| s.uses_accept_list())
            || self.le.scan.uses_accept_list()
            || self.le.initiating.as_ref().is_some_and(connecting::Initiating::uses_accept_list);
        if used {
            self.mistake("the accept list changed while it was in use");
            return Some(error::COMMAND_DISALLOWED);
        }
        let list = &mut self.le.addresses.accept_list;
        match address {
            None => list.clear(),
            Some(address) if opcode == cmd::LE_REMOVE_FROM_ACCEPT_LIST => list.retain(|&a| a != address),
            Some(address) if list.contains(&address) => {}
            Some(_) if list.len() == LIST_SIZE => return Some(error::MEMORY_CAPACITY_EXCEEDED),
            Some(address) => list.push(address),
        }
        Some(error::SUCCESS)
    }

    fn change_resolving_list(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<u8> {
        let identity = if opcode == cmd::LE_CLEAR_RESOLVING_LIST { None } else { Some(r.le_addr()?) };
        let mut key = || {
            r.array().map(|mut k: [u8; 16]| {
                k.reverse();
                k
            })
        };
        let keys = if opcode == cmd::LE_ADD_TO_RESOLVING_LIST { Some((key()?, key()?)) } else { None };
        let accepts_identity =
            if opcode == cmd::LE_SET_PRIVACY_MODE { r.u8().filter(|&m| m <= 1)? != 0 } else { false };
        if self.le.addresses.resolves && self.le.uses_radio() {
            self.mistake("the resolving list changed while it was in use");
            return Some(error::COMMAND_DISALLOWED);
        }
        let list = &mut self.le.addresses.resolving_list;
        let Some(identity) = identity else {
            list.clear();
            return Some(error::SUCCESS);
        };
        let at = list.iter().position(|e| e.identity == identity);
        Some(match (keys, at) {
            (Some(_), Some(_)) => error::INVALID_PARAMETERS,
            (Some(_), None) if list.len() == LIST_SIZE => error::MEMORY_CAPACITY_EXCEEDED,
            (Some((peer_key, local_key)), None) => {
                list.push(Entry { identity, peer_key, local_key, accepts_identity: false, local: None, peer: None });
                error::SUCCESS
            }
            (None, None) => error::UNKNOWN_CONNECTION,
            (None, Some(i)) => {
                if opcode == cmd::LE_SET_PRIVACY_MODE {
                    list[i].accepts_identity = accepts_identity;
                } else {
                    list.remove(i);
                }
                error::SUCCESS
            }
        })
    }

    pub(super) fn accepts(&self, peer: &Peer) -> bool {
        self.le.addresses.accept_list.iter().any(|&a| peer.is(a))
    }

    /// Who is behind an address on air. None: the host has a key for the
    /// device, and it may not use its identity address (network privacy
    /// mode).
    pub(super) fn recognise(&mut self, on_air: LeAddr) -> Option<Peer> {
        let addresses = &mut self.le.addresses;
        let mut identity = None;
        if addresses.resolves {
            if let Some(entry) = addresses.resolving_list.iter_mut().find(|e| is_made_with(&e.peer_key, on_air)) {
                entry.peer = Some(on_air.addr);
                identity = Some(entry.identity);
            }
            let hides = |e: &Entry| e.identity == on_air && e.peer_key != [0; 16] && !e.accepts_identity;
            if addresses.resolving_list.iter().any(hides) {
                return None;
            }
        }
        Some(Peer { on_air, identity })
    }

    /// Whether an advertisement directed at this address is for this
    /// controller
    pub(super) fn is_own_address(&self, address: LeAddr) -> bool {
        let addresses = &self.le.addresses;
        let own = if address.random { addresses.random } else { Some(self.config.address) };
        own == Some(address.addr) || addresses.resolving_list.iter().any(|e| is_made_with(&e.local_key, address))
    }

    /// The address to use towards `peer`, by the own address type of a
    /// command. None: a random one is wanted and the host set none.
    pub(super) fn own_address(&mut self, kind: u8, random: Option<BdAddr>, peer: Option<LeAddr>) -> Option<LeAddr> {
        let list = &self.le.addresses.resolving_list;
        let entry = list.iter().position(|e| Some(e.identity) == peer && e.local_key != [0; 16]);
        if kind >= 2
            && let Some(i) = entry
        {
            return Some(LeAddr { addr: self.private_address(i), random: true });
        }
        if kind & 1 == 0 {
            Some(LeAddr { addr: self.config.address, random: false })
        } else {
            random.map(|addr| LeAddr { addr, random: true })
        }
    }

    fn private_address(&mut self, entry: usize) -> BdAddr {
        let (now, lifetime) = (self.now, self.le.addresses.lifetime);
        if let Some((address, since)) = self.le.addresses.resolving_list[entry].local
            && now < since + lifetime
        {
            return address;
        }
        let [a, b, c, ..] = self.next_random().to_le_bytes();
        let entry = &mut self.le.addresses.resolving_list[entry];
        // 0b01 marks a resolvable address
        let random = [a & 0x3F | 0x40, b, c];
        let [d, e, f] = hash(&entry.local_key, random);
        let address = BdAddr([random[0], b, c, d, e, f]);
        entry.local = Some((address, now));
        address
    }
}
