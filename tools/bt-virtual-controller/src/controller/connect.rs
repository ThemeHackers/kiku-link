//! Paging, connections and their end, remote names (7.1.5 to 7.1.9,
//! 7.1.19).

use std::collections::BTreeMap;

use super::acl::AclLink;
use super::{Controller, Role, SLOT, Timer};
use crate::codes::{error, event};
use crate::commands as cmd;
use crate::message::{Ll, Outgoing};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, Lmp, Paging, Time, What};

const NAME_LENGTH: usize = 248;

/// Connections in the making. The numbers tell an attempt from a later one
/// to the same peer.
#[derive(Default)]
pub struct Connecting {
    pages: BTreeMap<BdAddr, Attempt>,
    /// Pages of others, which this host has not answered
    requests: BTreeMap<BdAddr, Attempt>,
    names: BTreeMap<BdAddr, u64>,
}

struct Attempt {
    id: u64,
    /// The paging side lets the other become the central
    may_switch: bool,
}

impl Controller {
    pub(super) fn connect_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        match opcode {
            cmd::CREATE_CONNECTION => {
                let (peer, _packet_types, _scan, _reserved, _clock) = (r.addr()?, r.u16()?, r.u8()?, r.u8()?, r.u16()?);
                let may_switch = r.u8()? != 0;
                self.page(opcode, peer, may_switch);
            }
            cmd::CREATE_CONNECTION_CANCEL => {
                let peer = r.addr()?;
                let cancelled = self.connecting.pages.remove(&peer).is_some();
                let status = match (cancelled, self.links.contains_key(&peer)) {
                    (true, _) => error::SUCCESS,
                    (false, true) => error::CONNECTION_ALREADY_EXISTS,
                    (false, false) => error::UNKNOWN_CONNECTION,
                };
                self.complete(opcode, Params::new().u8(status).addr(peer));
                if cancelled {
                    self.send(peer, Paging::Withdrawn);
                    self.page_failed(peer, error::UNKNOWN_CONNECTION);
                }
            }
            cmd::ACCEPT_CONNECTION_REQUEST => {
                let (peer, role) = (r.addr()?, r.u8()?);
                let Some(request) = self.connecting.requests.remove(&peer) else {
                    self.status(opcode, error::UNKNOWN_CONNECTION);
                    return Some(());
                };
                self.status(opcode, error::SUCCESS);
                let switch = role == Role::Central as u8;
                if switch && !request.may_switch {
                    self.send(peer, Paging::Rejected { reason: error::ROLE_CHANGE_NOT_ALLOWED });
                    self.connection_failed(peer, error::ROLE_CHANGE_NOT_ALLOWED);
                } else {
                    self.send(peer, Paging::Accepted { switch });
                    self.connected(peer, Role::Peripheral, switch, true);
                }
            }
            cmd::REJECT_CONNECTION_REQUEST => {
                let (peer, reason) = (r.addr()?, r.u8()?);
                if self.connecting.requests.remove(&peer).is_none() {
                    self.status(opcode, error::UNKNOWN_CONNECTION);
                    return Some(());
                }
                self.status(opcode, error::SUCCESS);
                self.send(peer, Paging::Rejected { reason });
                self.connection_failed(peer, reason);
            }
            cmd::DISCONNECT => {
                let (handle, reason) = (r.handle()?, r.u8()?);
                if self.is_stream(handle) {
                    self.disconnect_stream(opcode, handle, reason);
                    return Some(());
                }
                if let Some(peer) = self.sync_peer_of(handle) {
                    self.disconnect_sync(opcode, peer, reason);
                    return Some(());
                }
                if let Some(peer) = self.le_peer_of(handle) {
                    self.status(opcode, error::SUCCESS);
                    self.flush_streams_of(peer);
                    self.send(peer, Ll::Terminate { reason });
                    return Some(());
                }
                if let Some(peer) = self.peer_or_refuse(opcode, handle) {
                    self.status(opcode, error::SUCCESS);
                    // Over once the peer took it; a peer that hangs never does
                    self.send(peer, Lmp::Detach { reason });
                }
            }
            cmd::REMOTE_NAME_REQUEST => {
                let peer = r.addr()?;
                self.status(opcode, error::SUCCESS);
                let id = self.next_count();
                self.connecting.names.insert(peer, id);
                self.send(peer, Paging::NameRequest);
                self.start_timer(self.page_timeout_length(), Timer::NameTimeout(peer, id));
            }
            _ => {
                // Remote Name Request Cancel
                let peer = r.addr()?;
                let cancelled = self.connecting.names.contains_key(&peer);
                let status = if cancelled { error::SUCCESS } else { error::UNKNOWN_CONNECTION };
                self.complete(opcode, Params::new().u8(status).addr(peer));
                self.name_ended(peer, error::UNKNOWN_CONNECTION, &[]);
            }
        }
        Some(())
    }

    fn page_timeout_length(&self) -> Time {
        SLOT * u32::from(self.settings.page_timeout())
    }

    fn page(&mut self, opcode: u16, peer: BdAddr, may_switch: bool) {
        let status = if self.links.contains_key(&peer) {
            error::CONNECTION_ALREADY_EXISTS
        } else if self.connecting.pages.contains_key(&peer) || self.connecting.requests.contains_key(&peer) {
            error::COMMAND_DISALLOWED
        } else {
            error::SUCCESS
        };
        self.status(opcode, status);
        if status != error::SUCCESS {
            return;
        }
        let id = self.next_count();
        self.connecting.pages.insert(peer, Attempt { id, may_switch });
        self.note(What::Paging { peer });
        self.send(peer, Paging::Request { class_of_device: self.settings.class_of_device(), may_switch });
        self.start_timer(self.page_timeout_length(), Timer::PageTimeout(peer, id));
    }

    pub(super) fn on_paging(&mut self, from: BdAddr, paging: Paging) {
        match paging {
            Paging::Request { class_of_device, may_switch } => self.on_page(from, class_of_device, may_switch),
            Paging::Reached => {
                // Its host decides now, for as long as it may take
                self.timers.retain(|t| !matches!(t.2, Timer::PageTimeout(peer, _) if peer == from));
            }
            Paging::Accepted { switch } => {
                if self.connecting.pages.remove(&from).is_some() {
                    self.connected(from, Role::Central, switch, false);
                } else {
                    self.send(from, Lmp::Lost);
                }
            }
            Paging::Rejected { reason } => {
                if self.connecting.pages.remove(&from).is_some() {
                    self.page_failed(from, reason);
                }
            }
            Paging::Withdrawn => _ = self.connecting.requests.remove(&from),
            Paging::NameRequest => {
                if self.links.contains_key(&from) || self.answers_pages(from) {
                    self.send(from, Paging::Name(self.settings.name().to_vec()));
                }
            }
            Paging::Name(name) => self.name_ended(from, error::SUCCESS, &name),
        }
    }

    /// Whether a page gets through; a rule may keep it from that
    fn answers_pages(&mut self, from: BdAddr) -> bool {
        if !self.settings.page_scan() {
            return false;
        }
        let Some(fault) = self.take_fault(|f| matches!(f, Fault::PagesUnanswered { .. })) else { return true };
        self.counters.pages_unanswered += 1;
        if let Fault::PagesUnanswered { reported_after: Some(after) } = fault {
            let answer = Paging::Rejected { reason: error::PAGE_TIMEOUT };
            self.start_timer(after, Timer::Send(from, answer.into()));
        }
        false
    }

    fn on_page(&mut self, from: BdAddr, class_of_device: u32, may_switch: bool) {
        // Both page each other: one page gets through, that of the higher
        // address (a real pair settles it by chance)
        let crossed = self.connecting.pages.contains_key(&from);
        let connected = self.links.get(&from).is_some_and(|l| !l.peer_left);
        if connected || crossed && self.config.address > from || !self.answers_pages(from) {
            return;
        }
        if crossed {
            self.connecting.pages.remove(&from);
            self.page_failed(from, error::CONNECTION_ALREADY_EXISTS);
        }
        self.send(from, Paging::Reached);
        let id = self.next_count();
        self.connecting.requests.insert(from, Attempt { id, may_switch });
        self.event(event::CONNECTION_REQUEST, Params::new().addr(from).u24(class_of_device).u8(LINK_TYPE_ACL));
        self.start_timer(SLOT * u32::from(self.settings.accept_timeout()), Timer::AcceptTimeout(from, id));
    }

    pub(super) fn page_timeout(&mut self, peer: BdAddr, id: u64) {
        if self.connecting.pages.get(&peer).is_some_and(|a| a.id == id) {
            self.connecting.pages.remove(&peer);
            self.send(peer, Paging::Withdrawn);
            self.page_failed(peer, error::PAGE_TIMEOUT);
        }
    }

    pub(super) fn accept_timeout(&mut self, peer: BdAddr, id: u64) {
        if self.connecting.requests.get(&peer).is_some_and(|a| a.id == id) {
            self.connecting.requests.remove(&peer);
            self.send(peer, Paging::Rejected { reason: error::CONNECTION_ACCEPT_TIMEOUT });
            self.connection_failed(peer, error::CONNECTION_ACCEPT_TIMEOUT);
        }
    }

    /// The controller starts anew: nobody waits for it
    pub(super) fn withdraw_pages(&mut self) {
        let Connecting { pages, requests, .. } = std::mem::take(&mut self.connecting);
        for peer in pages.into_keys() {
            self.send(peer, Paging::Withdrawn);
        }
        for peer in requests.into_keys() {
            self.send(peer, Paging::Rejected { reason: error::PAGE_TIMEOUT });
        }
    }

    fn page_failed(&mut self, peer: BdAddr, status: u8) {
        self.note(What::PageFailed { peer, status });
        self.connection_failed(peer, status);
    }

    fn connection_failed(&mut self, peer: BdAddr, status: u8) {
        self.connection_complete(status, 0, peer);
    }

    fn connection_complete(&mut self, status: u8, handle: u16, peer: BdAddr) {
        let params = Params::new().u8(status).u16(handle).addr(peer).u8(LINK_TYPE_ACL).u8(0);
        self.event(event::CONNECTION_COMPLETE, params);
    }

    fn connected(&mut self, peer: BdAddr, role: Role, switch: bool, opened_by_peer: bool) {
        let handle = self.free_handle();
        let role = if switch { role.other() } else { role };
        let policy = self.settings.link_policy();
        self.links.insert(peer, AclLink::new(peer, handle, role, policy, opened_by_peer));
        self.note(What::Connected { peer, handle, role });
        if switch {
            self.event(event::ROLE_CHANGE, Params::new().u8(error::SUCCESS).addr(peer).u8(role as u8));
        }
        self.connection_complete(error::SUCCESS, handle, peer);
    }

    /// The connection to `peer` broke: its supervision timeout ran out
    pub(crate) fn lose_link(&mut self, peer: BdAddr) {
        if self.connecting.pages.remove(&peer).is_some() {
            // It was accepted, but this side never learned of it
            self.page_failed(peer, error::CONNECTION_TIMEOUT);
        }
        self.drop_link(peer, error::CONNECTION_TIMEOUT);
    }

    /// The connection to `peer` is over, and this side does not notice.
    /// False: there is none
    pub(crate) fn miss_the_end(&mut self, peer: BdAddr) -> bool {
        let link = self.links.get_mut(&peer);
        link.map(|l| l.peer_left = true).is_some()
    }

    pub(crate) fn drop_link(&mut self, peer: BdAddr, reason: u8) {
        if self.links.contains_key(&peer) {
            // Voice needs the connection: it ends first
            self.drop_sync_of(peer, reason);
        }
        let Some(link) = self.links.remove(&peer) else { return };
        self.outgoing.push_back(Outgoing::Forget { peer });
        self.note(What::Disconnected { peer, handle: link.handle, reason });
        self.event(event::DISCONNECTION_COMPLETE, Params::new().u8(error::SUCCESS).u16(link.handle).u8(reason));
    }

    pub(super) fn name_timeout(&mut self, peer: BdAddr, id: u64) {
        if self.connecting.names.get(&peer) == Some(&id) {
            self.name_ended(peer, error::PAGE_TIMEOUT, &[]);
        }
    }

    fn name_ended(&mut self, peer: BdAddr, status: u8, name: &[u8]) {
        if self.connecting.names.remove(&peer).is_some() {
            let params = Params::new().u8(status).addr(peer).padded(name, NAME_LENGTH);
            self.event(event::REMOTE_NAME_REQUEST_COMPLETE, params);
        }
    }
}

const LINK_TYPE_ACL: u8 = 1;
