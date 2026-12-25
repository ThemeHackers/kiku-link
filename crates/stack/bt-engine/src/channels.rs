//! Channels of the application's own to a device's service: over RFCOMM
//! (`rfcomm`), or a plain L2CAP channel to a PSM. The application names each
//! by a number of its choice.

use std::collections::VecDeque;

use bt_proto::l2cap::connection_result;

use crate::Time;
use crate::acl::Class;
use crate::l2cap::{ChannelConfig, ChannelEvent, Client, CloseReason, L2cap};

/// What fits one ACL packet of the 3-DH5 kind, with the headers around it
pub const MTU: u16 = 1691;

pub const CHANNEL: ChannelConfig = ChannelConfig { mtu: MTU, flush_timeout: None, secure: true };

/// What a channel goes to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// An RFCOMM server channel (1 to 30)
    Rfcomm(u8),
    /// An L2CAP PSM
    L2cap(u16),
}

/// Why a channel ended, or never opened
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The device closed it, or the link broke
    Remote,
    /// The connection to the device was closed from here
    Disconnected,
    /// The device has no such service, or no room for another client
    Declined,
    /// ... it said so with this Connection Response result
    Refused(u16),
    /// There is one to that RFCOMM server channel already
    AlreadyOpen,
    NoAnswer,
    /// It could not be secured or configured
    Failed,
}

/// How a channel ends whose L2CAP channel did, `open` or not
pub fn end_of(reason: CloseReason, open: bool) -> End {
    match reason {
        CloseReason::Local | CloseReason::Unconfirmed => End::Disconnected,
        CloseReason::Remote | CloseReason::LinkDown => End::Remote,
        _ if open => End::Remote,
        CloseReason::Refused(result) => End::Refused(result),
        CloseReason::NoAnswer | CloseReason::ConfigStalled => End::NoAnswer,
        CloseReason::Security | CloseReason::ConfigRefused => End::Failed,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    /// The device wants a channel to a PSM listened on:
    /// [`crate::Engine::answer_channel`]
    Incoming {
        cid: u16,
        handle: u16,
        psm: u16,
    },
    /// The device opens this side's RFCOMM service on the link `handle`:
    /// [`AppEvent::Open`] or [`AppEvent::Closed`] follows
    Accepted {
        id: u32,
        handle: u16,
    },
    /// It takes up to `mtu` bytes at once
    Open {
        id: u32,
        mtu: u16,
    },
    Data {
        id: u32,
        data: Vec<u8>,
    },
    /// Its last event. None follows [`crate::Engine::close_channel`].
    Closed {
        id: u32,
        end: End,
    },
}

#[derive(Debug)]
struct Channel {
    id: u32,
    cid: u16,
    handle: u16,
    open: bool,
    mtu: u16,
}

/// The plain L2CAP channels
#[derive(Debug, Default)]
pub struct Channels {
    list: Vec<Channel>,
    out: VecDeque<AppEvent>,
}

impl Channels {
    pub fn next_event(&mut self) -> Option<AppEvent> {
        self.out.pop_front()
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.out.is_empty()
    }

    /// Tells the end of a channel that never was
    pub fn fail(&mut self, id: u32, end: End) {
        self.out.push_back(AppEvent::Closed { id, end });
    }

    pub fn open(&mut self, now: Time, l2cap: &mut L2cap, id: u32, handle: u16, psm: u16) {
        match l2cap.open(now, handle, psm, Client::App, CHANNEL) {
            Some(cid) => self.list.push(Channel { id, cid, handle, open: false, mtu: 0 }),
            None => self.fail(id, End::Remote),
        }
    }

    /// Takes the channel `cid` of [`AppEvent::Incoming`] as `id`, or not
    pub fn answer(&mut self, now: Time, l2cap: &mut L2cap, handle: u16, cid: u16, id: Option<u32>) {
        match id {
            Some(id) => {
                self.list.push(Channel { id, cid, handle, open: false, mtu: 0 });
                l2cap.accept(now, cid);
            }
            None => l2cap.refuse(cid, connection_result::NO_RESOURCES),
        }
    }

    /// Its link and what it takes at once; None when it is not open
    pub fn room(&self, id: u32) -> Option<(u16, u16)> {
        self.list.iter().find(|c| c.id == id && c.open).map(|c| (c.handle, c.mtu))
    }

    pub fn send(&mut self, l2cap: &mut L2cap, id: u32, data: &[u8]) -> bool {
        let c = self.list.iter().find(|c| c.id == id && c.open);
        c.is_some_and(|c| l2cap.send(c.cid, data, Class::Control))
    }

    /// Closes it behind the data sent before; false: no such channel
    pub fn close(&mut self, now: Time, l2cap: &mut L2cap, id: u32) -> bool {
        let Some(i) = self.list.iter().position(|c| c.id == id) else { return false };
        l2cap.close(now, self.list.remove(i).cid);
        true
    }

    pub fn on_channel(&mut self, event: ChannelEvent) {
        let at = |list: &[Channel], cid| list.iter().position(|c| c.cid == cid);
        match event {
            ChannelEvent::Incoming { cid, handle, psm } => {
                self.out.push_back(AppEvent::Incoming { cid, handle, psm });
            }
            ChannelEvent::Open { cid, mtu, .. } => {
                if let Some(i) = at(&self.list, cid) {
                    let c = &mut self.list[i];
                    (c.open, c.mtu) = (true, mtu);
                    self.out.push_back(AppEvent::Open { id: c.id, mtu });
                }
            }
            ChannelEvent::Data { cid, data } => {
                if let Some(i) = at(&self.list, cid) {
                    self.out.push_back(AppEvent::Data { id: self.list[i].id, data });
                }
            }
            ChannelEvent::Closed { cid, reason, .. } => {
                if let Some(i) = at(&self.list, cid) {
                    let c = self.list.remove(i);
                    self.out.push_back(AppEvent::Closed { id: c.id, end: end_of(reason, c.open) });
                }
            }
        }
    }
}
