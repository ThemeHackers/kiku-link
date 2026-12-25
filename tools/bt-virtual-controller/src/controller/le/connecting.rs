//! Connecting to a device that advertises, and giving up (7.8.12, 7.8.13,
//! 7.8.66, 7.7.65.1, 7.7.65.10).

use super::addresses::Peer;
use super::advertising::{CONNECTABLE, LEGACY_PDUS};
use super::link::LeLink;
use super::{Controller, LeTimer, SHORTEST};
use crate::codes::{error, le_event};
use crate::commands as cmd;
use crate::controller::Timer;
use crate::message::{Advertisement, Advertising, Ll};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, LeAddr, LeParameters, Role, What};

/// What the central's clock is worth: 0 to 20 ppm is the best
const CLOCK_ACCURACY: u8 = 7;

pub struct Initiating {
    /// None: any device of the accept list
    target: Option<LeAddr>,
    own_type: u8,
    parameters: LeParameters,
    extended: bool,
}

impl Initiating {
    pub fn uses_accept_list(&self) -> bool {
        self.target.is_none()
    }
}

impl Controller {
    pub(super) fn le_connect_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        if opcode == cmd::LE_CREATE_CONNECTION_CANCEL {
            let cancelled = self.le.initiating.take().is_some();
            self.answer(opcode, if cancelled { error::SUCCESS } else { error::COMMAND_DISALLOWED });
            if cancelled {
                self.le_connection_failed(error::UNKNOWN_CONNECTION, Role::Central);
            }
            return Some(());
        }
        let extended = opcode == cmd::LE_EXTENDED_CREATE_CONNECTION;
        let (by_accept_list, target, own_type, phys);
        if extended {
            by_accept_list = r.u8().filter(|&f| f <= 1)? != 0;
            own_type = r.u8()?;
            target = r.le_addr()?;
            phys = r.u8()?;
            let (_scan_interval, _scan_window) = (r.u16()?, r.u16()?);
        } else {
            let (_scan_interval, _scan_window) = (r.u16()?, r.u16()?);
            by_accept_list = r.u8().filter(|&f| f <= 1)? != 0;
            target = r.le_addr()?;
            own_type = r.u8()?;
            phys = 1;
        }
        // The shortest interval the host allows; the 1M PHY comes first
        let (interval, parameters) = LeParameters::read(&mut r)?;
        let parameters = LeParameters { interval, ..parameters };
        if own_type > 3 {
            return None;
        }
        let status = if self.le.initiating.is_some() {
            error::COMMAND_DISALLOWED
        } else if own_type & 1 != 0 && self.le.addresses.random.is_none() {
            error::INVALID_PARAMETERS
        } else if phys & 1 == 0 || phys > 3 {
            // Advertisements begin on 1M: the coded PHY is not modelled
            error::UNSUPPORTED_PARAMETER
        } else if !by_accept_list && self.le.links.values().any(|l| l.peer == target) {
            error::CONNECTION_ALREADY_EXISTS
        } else {
            let target = (!by_accept_list).then_some(target);
            self.le.initiating = Some(Initiating { target, own_type, parameters, extended });
            error::SUCCESS
        };
        self.answer(opcode, status);
        Some(())
    }

    pub(super) fn initiator_hears(&mut self, from: BdAddr, peer: &Peer, heard: &Advertisement) {
        let Some(initiating) = &self.le.initiating else { return };
        let (own_type, parameters) = (initiating.own_type, initiating.parameters);
        let wanted = initiating.target.map_or_else(|| self.accepts(peer), |t| peer.is(t));
        let possible = heard.properties & CONNECTABLE != 0
            && (initiating.extended || heard.properties & LEGACY_PDUS != 0)
            && !self.le.links.contains_key(&from);
        if !wanted || !possible {
            return;
        }
        let random = self.le.addresses.random;
        if let Some(initiator) = self.own_address(own_type, random, Some(peer.address())) {
            self.send(from, Advertising::ConnectRequest { handle: heard.handle, initiator, parameters });
        }
    }

    /// The advertiser took the connection
    pub(super) fn on_le_connected(&mut self, from: BdAddr, advertiser: LeAddr, parameters: LeParameters) {
        let peer = self.recognise(advertiser);
        let (Some(peer), Some(initiating)) = (peer, self.le.initiating.take()) else {
            // Given up meanwhile
            self.send(from, Ll::Lost { reason: error::NOT_ESTABLISHED });
            return;
        };
        let random = self.le.addresses.random;
        let own = self.own_address(initiating.own_type, random, Some(peer.address())).unwrap_or(advertiser);
        self.le_connected(from, &peer, own, Role::Central, parameters);
    }

    /// The handle of the new connection
    pub(super) fn le_connected(
        &mut self,
        from: BdAddr,
        peer: &Peer,
        own: LeAddr,
        role: Role,
        parameters: LeParameters,
    ) -> u16 {
        let (handle, id) = (self.free_handle(), self.next_count());
        self.le.links.insert(from, LeLink::new(id, handle, role, peer.address(), parameters));
        self.note(What::LeConnected { peer: from, handle, role });
        self.le_connection_complete(error::SUCCESS, handle, role, Some((peer, own)), parameters);
        if self.le.suggested_length.0 > SHORTEST {
            self.send(from, Ll::Length { octets: self.le.suggested_length.0 });
        }
        if let Some(Fault::LeConnectionLost { after, reason }) =
            self.take_fault(|f| matches!(f, Fault::LeConnectionLost { .. }))
        {
            self.start_timer(after, Timer::Le(LeTimer::LinkEnds { peer: from, id, reason }));
        }
        handle
    }

    pub(super) fn le_connection_failed(&mut self, status: u8, role: Role) {
        self.le_connection_complete(status, 0, role, None, LeParameters::default());
    }

    /// `who`: the peer and this side's address
    fn le_connection_complete(
        &mut self,
        status: u8,
        handle: u16,
        role: Role,
        who: Option<(&Peer, LeAddr)>,
        parameters: LeParameters,
    ) {
        let params = Params::new().u8(status).u16(handle).u8(role as u8);
        // One event or the other
        let enhanced = self.hears_le_event(le_event::ENHANCED_CONNECTION_COMPLETE);
        let nobody = BdAddr([0; 6]);
        let params = match who {
            None => params.u8(0).addr(nobody).bytes(&[0; 12][..if enhanced { 12 } else { 0 }]),
            Some((peer, own)) if enhanced => {
                let local =
                    if own.is_resolvable() && self.le.addresses.random != Some(own.addr) { own.addr } else { nobody };
                let remote = peer.identity.map_or(nobody, |_| peer.on_air.addr);
                peer.params(params).addr(local).addr(remote)
            }
            // The older event does not tell an identity from an address on
            // air
            Some((peer, _)) => params.le_addr(peer.address()),
        };
        let accuracy = if role == Role::Peripheral && status == error::SUCCESS { CLOCK_ACCURACY } else { 0 };
        let params = parameters.params(params).u8(accuracy);
        let subevent = if enhanced { le_event::ENHANCED_CONNECTION_COMPLETE } else { le_event::CONNECTION_COMPLETE };
        self.le_event(subevent, params);
    }
}
