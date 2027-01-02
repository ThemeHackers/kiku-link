//! ACL connections: data, the buffers it takes up, and flushing (5.4.2,
//! 7.3.4, 7.3.29, 7.7.19).

use std::collections::VecDeque;

use super::policy::{Mode, Role};
use super::security::Security;
use super::{Controller, LinkState, SLOT};
use crate::codes::{error, event, h4};
use crate::commands as cmd;
use crate::message::{AclFrame, Outgoing};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Message, Time};

/// Packet boundary flags
const CONTINUES: u8 = 1;
const FIRST_FLUSHABLE: u8 = 2;

pub struct AclLink {
    pub peer: BdAddr,
    pub handle: u16,
    pub role: Role,
    pub mode: Mode,
    pub policy: u16,
    /// In slots; 0: none
    pub supervision: u16,
    pub opened_by_peer: bool,
    /// The link is over, and only the peer noticed: what the host sends is
    /// lost, and the peer can connect again
    pub peer_left: bool,
    pub security: Security,
    /// In slots; 0: never
    flush_timeout: u16,
    /// Frames that take up a buffer
    waiting: VecDeque<Waiting>,
    /// The host's current L2CAP frame can be flushed
    flushable: bool,
    /// The start of the current L2CAP frame was flushed: the rest too
    flushed: bool,
}

struct Waiting {
    sequence: u64,
    since: Time,
    flushable: bool,
}

impl AclLink {
    pub fn new(peer: BdAddr, handle: u16, role: Role, policy: u16, opened_by_peer: bool) -> AclLink {
        AclLink {
            peer,
            handle,
            role,
            mode: Mode::Active,
            policy,
            // 20 s (7.3.42)
            supervision: 0x7D00,
            opened_by_peer,
            peer_left: false,
            security: Security::default(),
            flush_timeout: 0,
            waiting: VecDeque::new(),
            flushable: false,
            flushed: false,
        }
    }

    pub fn state(&self) -> LinkState {
        LinkState {
            peer: self.peer,
            handle: self.handle,
            role: self.role,
            mode: self.mode,
            opened_by_peer: self.opened_by_peer,
            key_size: self.security.key_size(),
            buffers_used: self.waiting.len(),
        }
    }

    /// When the oldest frame has waited too long
    pub fn flush_at(&self) -> Option<Time> {
        let oldest = self.waiting.iter().find(|w| w.flushable)?;
        (self.flush_timeout != 0).then(|| oldest.since + SLOT * u32::from(self.flush_timeout))
    }
}

impl Controller {
    pub(crate) fn on_acl_from_host(&mut self, packet: &[u8]) {
        let mut r = Reader(packet);
        let (Some(head), Some(length)) = (r.u16(), r.u16()) else { return };
        let Some(data) = r.bytes(length.into()) else { return };
        let (handle, boundary) = (head & 0x0FFF, (head >> 12) as u8 & 3);
        self.counters.acl_from_host += 1;
        let le_peer = self.le_peer_of(handle);
        let Some(peer) = le_peer.or_else(|| self.peer_of(handle)) else {
            // Sent before the host heard of the disconnection
            self.counters.acl_dropped += 1;
            return;
        };
        let (used, longest, packets) = self.buffers(le_peer.is_some());
        if used >= packets || length > longest {
            self.counters.acl_dropped += 1;
            self.mistake("more ACL data than the controller has buffers for");
            // Link type ACL
            self.event(event::DATA_BUFFER_OVERFLOW, Params::new().u8(1));
            return;
        }
        if le_peer.is_some() {
            self.on_le_acl_from_host(peer, boundary != CONTINUES, data);
            return;
        }
        let (sequence, since) = (self.next_count(), self.now);
        let link = self.links.get_mut(&peer).expect("found above");
        if link.peer_left {
            self.counters.acl_dropped += 1;
            self.completed(handle, 1);
            return;
        }
        let first = boundary != CONTINUES;
        if first {
            (link.flushable, link.flushed) = (boundary == FIRST_FLUSHABLE, false);
        } else if link.flushed {
            self.counters.acl_dropped += 1;
            self.completed(handle, 1);
            return;
        }
        link.waiting.push_back(Waiting { sequence, since, flushable: link.flushable });
        self.send(peer, Message::Acl(AclFrame { sequence, first, data: data.to_vec() }));
    }

    /// The buffers a transport uses: how many are taken, the bytes in one,
    /// and how many there are
    fn buffers(&self, le: bool) -> (usize, u16, usize) {
        let classic = self.links.values().map(|l| l.waiting.len()).sum::<usize>();
        let own = self.config.le.as_ref().and_then(|c| c.buffers);
        match own {
            Some((length, packets)) if le => (self.le.buffers_used(), length, packets.into()),
            Some(_) => (classic, self.config.acl_length, self.config.acl_packets.into()),
            None => (classic + self.le.buffers_used(), self.config.acl_length, self.config.acl_packets.into()),
        }
    }

    pub(super) fn on_frame(&mut self, from: BdAddr, frame: AclFrame) {
        self.send(from, Message::AclTaken { sequence: frame.sequence });
        self.frame_to_host(self.links[&from].handle, &frame);
    }

    pub(super) fn frame_to_host(&mut self, handle: u16, frame: &AclFrame) {
        let boundary = if frame.first { FIRST_FLUSHABLE } else { CONTINUES };
        let head = handle | u16::from(boundary) << 12;
        self.counters.acl_to_host += 1;
        let packet = Params::new().u8(h4::ACL).u16(head).u16(frame.data.len() as u16).bytes(&frame.data);
        self.to_host.push_back(packet.0);
    }

    pub(super) fn on_frame_taken(&mut self, from: BdAddr, sequence: u64) {
        let Some(link) = self.links.get_mut(&from) else { return };
        let before = link.waiting.len();
        link.waiting.retain(|w| w.sequence != sequence);
        let (handle, count) = (link.handle, before - link.waiting.len());
        self.completed(handle, count);
    }

    pub(super) fn completed(&mut self, handle: u16, count: usize) {
        if count > 0 {
            self.counters.acl_completed += count as u64;
            let params = Params::new().u8(1).u16(handle).u16(count as u16);
            self.event(event::NUMBER_OF_COMPLETED_PACKETS, params);
        }
    }

    pub(super) fn flush_late_frames(&mut self) {
        let late: Vec<BdAddr> =
            self.links.values().filter(|l| l.flush_at().is_some_and(|t| t <= self.now)).map(|l| l.peer).collect();
        for peer in late {
            // Everything flushable that waits, not only what is too old: what
            // follows a gap would come too late as well
            self.flush(peer, |w| w.flushable);
        }
    }

    fn flush(&mut self, peer: BdAddr, which: impl Fn(&Waiting) -> bool) {
        let Some(link) = self.links.get_mut(&peer) else { return };
        let (gone, kept): (VecDeque<_>, _) = std::mem::take(&mut link.waiting).into_iter().partition(which);
        link.waiting = kept;
        if gone.is_empty() {
            return;
        }
        link.flushed = true;
        let handle = link.handle;
        self.counters.acl_dropped += gone.len() as u64;
        let sequences = gone.iter().map(|w| w.sequence).collect();
        self.outgoing.push_back(Outgoing::Discard { to: peer, sequences });
        self.event(event::FLUSH_OCCURRED, Params::new().u16(handle));
        self.completed(handle, gone.len());
    }

    pub(super) fn flush_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let handle = r.handle()?;
        let timeout = if opcode == cmd::WRITE_AUTOMATIC_FLUSH_TIMEOUT { r.u16().filter(|&t| t <= 0x07FF)? } else { 0 };
        let Some(peer) = self.peer_or_refuse(opcode, handle) else { return Some(()) };
        let link = self.links.get_mut(&peer).expect("found above");
        let result = Params::new().u8(error::SUCCESS).u16(handle);
        match opcode {
            cmd::WRITE_AUTOMATIC_FLUSH_TIMEOUT => {
                link.flush_timeout = timeout;
                self.complete(opcode, result);
            }
            cmd::READ_AUTOMATIC_FLUSH_TIMEOUT => {
                let result = result.u16(link.flush_timeout);
                self.complete(opcode, result);
            }
            _ => {
                self.complete(opcode, result);
                self.flush(peer, |_| true);
            }
        }
        Some(())
    }
}
