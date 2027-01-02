//! LE connections of Windows'.
//!
//! Windows connects to one device, or to any of its accept list, and waits
//! for as long as it takes. A controller listens for the device all that
//! time. The broker does not leave that to the adapter, for two reasons: the
//! adapter knows a device with changing addresses only by the one it had,
//! and this host's scan, which hears the device come back, has to pause
//! meanwhile. So Windows' connection waits here, and the scan goes on. When
//! a device it is for advertises, the adapter connects to the address it
//! was heard from. If that takes longer than [`ATTEMPT_MAX`], the broker
//! cancels it and listens again. Windows sees one connection attempt.
//!
//! Which addresses are one device's: [`super::identities`].

use std::time::{Duration, Instant};

use super::identities::LeAddress;
use super::*;

/// A device heard this recently still listens: the adapter connects at once
const FRESH: Duration = Duration::from_secs(1);
/// The adapter connects to a device it heard within this, or not at all
const ATTEMPT_MAX: Duration = Duration::from_secs(10);
/// While it connects, it listens for the device at least this much (0.625
/// ms units, interval and window: 11.25 of 60 ms). Windows may ask for less,
/// as it waits for long
const ATTEMPT_SCAN: (u16, u16) = (0x60, 0x12);

const UNKNOWN_CONNECTION: u8 = 0x02;
const DISALLOWED: u8 = 0x0C;
const LIMITED_RESOURCES: u8 = 0x0D;
const UNSUPPORTED: u8 = 0x11;
const INVALID_PARAMETERS: u8 = 0x12;
const UNACCEPTABLE_ADDRESS: u8 = 0x0F;
/// LE Enhanced Connection Complete, in Windows' event mask
const ENHANCED_COMPLETE: u64 = 1 << 9;

/// Windows' LE Create Connection, until its Connection Complete
#[derive(Debug, Clone)]
pub(super) struct Create {
    op: u16,
    /// As Windows sent them
    params: Vec<u8>,
    /// The peer asked for; None: any in Windows' accept list
    peer: Option<usize>,
}

/// The adapter connects to a device
#[derive(Debug, Clone, Copy)]
pub(super) struct Attempt {
    pub peer: usize,
    /// The address it had as the adapter was told
    address: LeAddress,
    since: Instant,
    /// The broker cancelled it, to listen again
    given_up: bool,
    /// Windows is gone: it does not hear of the end
    pub(super) abandoned: bool,
}

/// Offsets into Create Connection's parameters
struct Layout {
    filter: usize,
    own: usize,
    peer: usize,
    /// Scan interval and window
    scan: usize,
    interval: usize,
}

const LEGACY: Layout = Layout { filter: 4, own: 12, peer: 5, scan: 0, interval: 13 };
/// With the 1M PHY's parameters, the first
const EXTENDED: Layout = Layout { filter: 0, own: 1, peer: 2, scan: 10, interval: 14 };

impl Broker {
    /// The selected peripheral that has this address: as it was selected, as
    /// it was heard, or its identity
    pub(super) fn peer(&self, raw: &[u8]) -> Option<usize> {
        self.peers.iter().position(|p| p.has(raw))
    }

    fn peer_at(&self, address: LeAddress, identity: Option<LeAddress>) -> Option<usize> {
        self.peer(&address.addr).or_else(|| self.peer(&identity?.addr))
    }

    /// The address Windows gets for one on the air, as its controller would
    /// resolve it, and whether it did
    fn shown(&self, address: LeAddress) -> (LeAddress, bool) {
        match self.identities.resolve(address).filter(|_| self.identities.on) {
            Some(identity) => (identity, true),
            None => (address, false),
        }
    }

    /// Windows told whose key it is: the peripherals with an address of that
    /// device's are the same one from now on, whatever address it takes. One
    /// that was selected by a private address is found again after a restart
    /// this way.
    pub(super) fn learn_identities(&mut self) {
        for p in &mut self.peers {
            let heard = LeAddress { kind: p.address_type.unwrap_or(1), addr: p.on_air };
            let selected = LeAddress { kind: 1, addr: p.raw };
            if let Some(identity) = self.identities.resolve(heard).or_else(|| self.identities.resolve(selected)) {
                p.identity = Some(identity.addr);
            }
        }
    }

    /// Every advertising report of a physical LE Meta event: the selected
    /// peripherals' are noted and offered to Windows' scan, and those of all
    /// others while they are shared
    pub(crate) fn advertising(&mut self, io: &mut dyn Io, packet: &[u8]) {
        if self.peers.is_empty() && !self.nearby.all {
            return;
        }
        for_each_advertisement(packet, |ext, body| {
            // body: legacy event type, address type, address, ...;
            // extended: event type (2), address type, address, ...
            let (at, rssi_at) = if ext { (2, 13) } else { (1, body.len() - 1) };
            // Extended: 0xFF, no address
            let Some(address) = body.get(at..).and_then(LeAddress::read).filter(|_| body[at] <= 3) else { return };
            let identity = self.identities.heard(address);
            let found = self.peer_at(address, identity);
            if body.len() <= rssi_at || (found.is_none() && !self.nearby.all) {
                return;
            }
            if found.is_none_or(|i| !self.peers[i].listed) {
                let hidden = self.hidden(address.addr) || identity.is_some_and(|i| self.hidden(i.addr));
                let kind = if ext { u16_at(body, 0) } else { u16::from(body[0]) };
                if hidden || !self.nearby.passes((self.clock)(), address, kind) {
                    if let Some(i) = found.filter(|_| !hidden) {
                        self.reported(io, i, address, ext, body);
                    }
                    return;
                }
            }
            let mut report = body.to_vec();
            if let (shown, true) = self.shown(address) {
                report[at] = 2 | shown.kind;
                report[at + 1..at + 7].copy_from_slice(&shown.addr);
            }
            io.advertisement(&discovery_event(ext, &report));
            if let Some(i) = found {
                self.reported(io, i, address, ext, body);
            }
        });
    }

    fn reported(&mut self, io: &mut dyn Io, i: usize, address: LeAddress, ext: bool, body: &[u8]) {
        let connectable = if ext { body[0] & 1 != 0 } else { body[0] <= 1 };
        let rssi = if ext { body[13] } else { body[body.len() - 1] };
        self.heard(io, i, address, rssi as i8, connectable);
    }

    /// A selected peripheral advertised
    pub(super) fn heard(&mut self, io: &mut dyn Io, i: usize, address: LeAddress, rssi: i8, connectable: bool) {
        let now = (self.clock)();
        let p = &mut self.peers[i];
        // An advertisement's scan response has the same address
        p.address_type = Some(address.kind);
        p.on_air = address.addr;
        p.seen = Some(now);
        p.adv_rssi = Some(rssi);
        if connectable && self.attempt.is_none() && self.wanted(i) && !self.peer_leaves(i) && self.taken() < MAX_LINKS {
            self.connect(io, i, Origin::Waited);
        }
    }

    /// Windows waits for a connection to this peer
    fn wanted(&self, i: usize) -> bool {
        let p = &self.peers[i];
        p.handle.is_none()
            && self.create.as_ref().is_some_and(|c| match c.peer {
                Some(peer) => peer == i,
                None => self.accept_list.iter().any(|a| p.has(a)),
            })
    }

    /// Windows' LE Create Connection (legacy or extended)
    pub(super) fn guest_create(&mut self, io: &mut dyn Io, op: u16, p: &[u8]) {
        if self.create.is_some()
            || self.attempt.is_some_and(|a| !a.abandoned)
            || self.taken() >= MAX_LINKS
            || !self.audio_ready
        {
            io.guest(&status_event(op, DISALLOWED));
            return;
        }
        if !self.credits.room(true) {
            io.guest(&status_event(op, LIMITED_RESOURCES));
            return;
        }
        let layout = if op == OP_LE_CREATE && p.len() == 25 {
            &LEGACY
        } else if op == OP_LE_EXT_CREATE && p.len() >= 26 {
            // Without the 1M PHY's parameters, the first are another PHY's
            if p[9] & 1 == 0 {
                io.guest(&status_event(op, UNSUPPORTED));
                return;
            }
            &EXTENDED
        } else {
            io.guest(&status_event(op, INVALID_PARAMETERS));
            return;
        };
        // Windows' private address cannot be shared with this host: only
        // the random address it set
        if p[layout.own] & 1 != 0 && self.random_address.is_none() {
            io.guest(&status_event(op, DISALLOWED));
            return;
        }
        let peer = if p[layout.filter] != 0 {
            None
        } else {
            let Some(asked) = LeAddress::read(&p[layout.peer..]) else { return };
            let mut found = self.peer_at(asked, self.identities.resolve(asked));
            if self.nearby.all && found.is_none_or(|i| !self.peers[i].listed) {
                if self.hidden(asked.addr) {
                    io.guest(&status_event(op, UNACCEPTABLE_ADDRESS));
                    return;
                }
                found = found.or_else(|| self.adopt(asked));
            }
            let Some(i) = found.filter(|&i| self.peers[i].address_type.is_some()) else {
                io.guest(&status_event(op, UNKNOWN_CONNECTION));
                return;
            };
            Some(i)
        };
        self.create = Some(Create { op, params: p.to_vec(), peer });
        // The one that advertised last. Ties (never heard) go to the first
        let mut best: Option<usize> = None;
        for i in (0..self.peers.len()).filter(|&i| self.wanted(i)) {
            if best.is_none_or(|b| self.peers[i].seen > self.peers[b].seen) {
                best = Some(i);
            }
        }
        let Some(best) = best else {
            self.create = None;
            io.guest(&status_event(op, UNKNOWN_CONNECTION));
            return;
        };
        let now = (self.clock)();
        let known = self.peers[best].address_type.is_some();
        let fresh = self.peers[best].seen.is_some_and(|t| now.saturating_duration_since(t) < FRESH);
        // The connection of the Windows that left must be over
        let busy = self.attempt.is_some() || self.peer_leaves(best);
        if self.scans() && (!fresh || busy) {
            io.decided("LE connection waits until the device advertises");
            io.guest(&status_event(op, 0));
        } else if busy {
            self.create = None;
            io.guest(&status_event(op, DISALLOWED));
        } else if known {
            self.connect(io, best, Origin::Guest);
        } else {
            // Nothing would hear it
            self.create = None;
            io.guest(&status_event(op, UNKNOWN_CONNECTION));
        }
    }

    /// Windows' connection is, or would be, to this peer
    pub(super) fn connecting_to(&self, i: usize) -> bool {
        self.attempt.is_some_and(|a| a.peer == i) || self.create.as_ref().is_some_and(|c| c.peer == Some(i))
    }

    /// This host scans, or does so again after Windows' connection
    fn scans(&self) -> bool {
        self.scan_enable.as_ref().and_then(|e| e.get(4)).is_some_and(|&on| on != 0)
    }

    /// Windows' connection goes to the adapter: rewritten to the address the
    /// peer has now, and to the adapter's scan family
    fn connect(&mut self, io: &mut dyn Io, peer: usize, origin: Origin) {
        let Some(Create { op, params, .. }) = self.create.clone() else { return };
        let mut params = params;
        let layout = if op == OP_LE_CREATE { &LEGACY } else { &EXTENDED };
        let p = &self.peers[peer];
        let address = LeAddress { kind: p.address_type.unwrap_or(0), addr: p.on_air };
        // Never the adapter's accept or resolving list
        params[layout.filter] = 0;
        params[layout.peer] = address.kind;
        params[layout.peer + 1..layout.peer + 7].copy_from_slice(&address.addr);
        // A private address of Windows' own: the identity it stands for
        params[layout.own] &= 1;
        let (interval, window) = (u16_at(&params, layout.scan), u16_at(&params, layout.scan + 2));
        let least = ATTEMPT_SCAN;
        if u32::from(window) * u32::from(least.0) < u32::from(least.1) * u32::from(interval) {
            params[layout.scan..layout.scan + 2].copy_from_slice(&least.0.to_le_bytes());
            params[layout.scan + 2..layout.scan + 4].copy_from_slice(&least.1.to_le_bytes());
        }
        // Leave scheduling room for BR/EDR: Windows asks for 7.5 ms; the
        // peripheral may negotiate faster once it is set up
        let at = layout.interval;
        if u16_at(&params, at + 2) < 12 {
            params[at..at + 2].copy_from_slice(&12u16.to_le_bytes());
            params[at + 2..at + 4].copy_from_slice(&24u16.to_le_bytes());
        }
        let own_is_random = params[layout.own] == 1;
        if self.scans()
            && let Some(e) = self.scan_enable.clone()
        {
            self.queue(io, Origin::Internal, cmd(u16_at(&e, 1), &vec![0; e.len().saturating_sub(4)]));
            self.resume_scan = Some(e);
        }
        if own_is_random {
            let random = self.random_address.clone().unwrap_or_default();
            self.queue(io, Origin::Internal, cmd(OP_LE_SET_RANDOM_ADDRESS, &random));
        }
        tracing::info!(target: "shared_radio", "Windows connects to a peripheral");
        // Intel refuses legacy and extended procedures mixed in one reset
        // epoch: the family of this host's scan. Same timing, on the 1M PHY
        let scan_op = self.scan_enable.as_deref().map(|e| u16_at(e, 1));
        let mut physical_op = op;
        if scan_op == Some(OP_LE_EXT_SCAN_ENABLE) && op == OP_LE_CREATE {
            let mut v = vec![0, params[12], params[5]];
            v.extend_from_slice(&params[6..12]);
            v.push(1);
            v.extend_from_slice(&params[..4]);
            v.extend_from_slice(&params[13..]);
            params = v;
            physical_op = OP_LE_EXT_CREATE;
        } else if scan_op == Some(OP_LE_SCAN_ENABLE) && op == OP_LE_EXT_CREATE {
            let mut v = params[10..14].to_vec();
            v.extend_from_slice(&[0, params[2]]);
            v.extend_from_slice(&params[3..9]);
            v.push(params[1]);
            v.extend_from_slice(&params[14..26]);
            params = v;
            physical_op = OP_LE_CREATE;
        }
        self.attempt = Some(Attempt { peer, address, since: (self.clock)(), given_up: false, abandoned: false });
        if origin == Origin::Guest {
            self.create_alias = Some(op);
        }
        tracing::debug!(target: "shared_radio", "LE create Windows={op:04x} controller={physical_op:04x}");
        self.queue(io, origin, cmd(physical_op, &params));
    }

    /// The adapter connects to this peer for Windows
    #[cfg(test)]
    pub(super) fn create_for_test(&mut self, peer: usize) {
        let address = LeAddress { kind: 0, addr: self.peers[peer].raw };
        self.create = Some(Create { op: OP_LE_CREATE, params: vec![0; 25], peer: Some(peer) });
        self.attempt = Some(Attempt { peer, address, since: (self.clock)(), given_up: false, abandoned: false });
    }

    /// Windows' LE Create Connection Cancel. False: it connects to nothing
    pub(super) fn guest_cancels(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        match &mut self.attempt {
            Some(a) if a.given_up && !a.abandoned => {
                // The broker's cancel is on its way: its completion is
                // Windows' now
                a.given_up = false;
                io.guest(&complete(OP_LE_CREATE_CANCEL, 0));
            }
            Some(a) if !a.abandoned => self.queue(io, Origin::Guest, packet.to_vec()),
            _ if self.create.is_some() => {
                io.guest(&complete(OP_LE_CREATE_CANCEL, 0));
                self.connection_failed(io, UNKNOWN_CONNECTION);
            }
            _ => return false,
        }
        true
    }

    /// Once a second: an attempt that takes too long ends, and Windows'
    /// connection waits again
    pub(super) fn le_step(&mut self, io: &mut dyn Io, now: Instant) {
        // Only while there is a scan to go back to
        if let Some(a) = &mut self.attempt
            && self.resume_scan.is_some()
            && !a.given_up
            && !a.abandoned
            && now.saturating_duration_since(a.since) >= ATTEMPT_MAX
        {
            a.given_up = true;
            io.decided("LE connection waits again");
            self.queue(io, Origin::Internal, cmd(OP_LE_CREATE_CANCEL, &[]));
        }
    }

    /// Windows left, or reset its controller: its connection attempt ends
    pub(super) fn le_guest_closed(&mut self, io: &mut dyn Io) {
        self.create = None;
        if let Some(a) = &mut self.attempt
            && !a.abandoned
        {
            a.abandoned = true;
            if !a.given_up {
                self.queue(io, Origin::Internal, cmd(OP_LE_CREATE_CANCEL, &[]));
            }
        }
    }

    /// Windows' connection ends without a link: the completion it waits for
    pub(super) fn connection_failed(&mut self, io: &mut dyn Io, status: u8) {
        self.create = None;
        let abandoned = self.attempt.is_some_and(|a| a.abandoned);
        if !abandoned {
            self.attempt = None;
        }
        let nobody = LeAddress { kind: 0, addr: [0; 6] };
        io.guest(&self.connection_event(&[status, 0, 0, 0], nobody, &[0; 7]));
        if !abandoned {
            self.restore_scan(io);
        }
    }

    /// LE Connection Complete as Windows' event mask has it. `start`: status,
    /// handle and role; `end`: the parameters and the clock accuracy
    fn connection_event(&self, start: &[u8], address: LeAddress, end: &[u8]) -> Vec<u8> {
        let (shown, resolved) = self.shown(address);
        let enhanced = self.guest_le_mask & ENHANCED_COMPLETE != 0;
        let mut p = vec![EVENT, 0x3E, if enhanced { 31 } else { 19 }, if enhanced { 10 } else { 1 }];
        p.extend_from_slice(start);
        p.push(if enhanced && resolved { 2 | shown.kind } else { shown.kind });
        p.extend_from_slice(&shown.addr);
        if enhanced {
            // Windows' own private address: none. The device's, if it has one
            p.extend_from_slice(&[0; 6]);
            p.extend_from_slice(&if resolved { address.addr } else { [0; 6] });
        }
        p.extend_from_slice(end);
        p
    }

    /// LE (Enhanced) Connection Complete: true when it ended an attempt for
    /// Windows
    pub(super) fn le_connected(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        let Some(a) = self.attempt else { return false };
        let status = packet[4];
        // The parameters: behind two private addresses when enhanced
        let end = if packet[3] == 10 { 27 } else { 15 };
        if packet.len() < end + 7 || (status == 0 && packet[9..15] != a.address.addr) {
            return false;
        }
        self.attempt = None;
        if status != 0 && a.given_up && !a.abandoned {
            // Windows' connection waits again
            self.restore_scan(io);
            return true;
        }
        self.unanswered_create = false;
        if a.abandoned {
            // Windows may wait for another connection by now
            if status == 0 {
                // The link beat the cancel
                self.end_le_link(io, u16_at(packet, 5) & 0x0FFF, a.peer);
            }
        } else {
            self.create = None;
            if status == 0 {
                self.identities.heard(a.address);
                self.link_up(a.peer, packet, end);
                tracing::info!(target: "shared_radio", "Windows LE connection established");
                io.links_changed(true);
            } else {
                tracing::info!(target: "shared_radio", "Windows LE connection failed with status 0x{status:02x}");
            }
            io.guest(&self.connection_event(&packet[4..8], a.address, &packet[end..end + 7]));
        }
        // Connected or not, the scan goes on: Windows finds and connects its
        // other peripherals by their advertisements
        self.restore_scan(io);
        true
    }
}

#[cfg(test)]
mod tests;
