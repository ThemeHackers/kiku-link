//! What the application does itself with a device it is connected to: its
//! channels to the device's services, and what the device lists of them

use std::collections::VecDeque;

use bt_proto::BdAddr;
use bt_proto::sdp::{Record, Uuid};

use crate::Time;
use crate::a2dp::Core;
use crate::channels::{AppEvent, CHANNEL, Channels, End, Target};
use crate::l2cap::Client;
use crate::rfcomm::Rfcomm;
use crate::sdp::{Answer, QueryError};

/// Data queued on a channel before more is refused: frames of a plain
/// channel, bytes of an RFCOMM channel
const MAX_FRAMES: usize = 64;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// No open channel with this number
    NoChannel,
    /// The device takes it more slowly than it comes
    Full,
    /// Longer than the device takes at once
    TooLong,
}

#[derive(Debug)]
struct Query {
    id: u32,
    addr: BdAddr,
    uuid: Uuid,
    ranges: Vec<(u16, u16)>,
}

#[derive(Debug)]
pub enum Output {
    Channel(AppEvent),
    Records { id: u32, result: Result<Vec<Record>, QueryError> },
}

#[derive(Debug, Default)]
pub struct App {
    pub channels: Channels,
    pub rfcomm: Rfcomm,
    /// The first one runs: some devices take one SDP channel at a time
    queries: VecDeque<Query>,
    asking: bool,
    results: VecDeque<(u32, Result<Vec<Record>, QueryError>)>,
}

impl App {
    pub fn next_output(&mut self) -> Option<Output> {
        let event = self.channels.next_event().or_else(|| self.rfcomm.next_event()).map(Output::Channel);
        event.or_else(|| self.results.pop_front().map(|(id, result)| Output::Records { id, result }))
    }

    /// Nothing waits for its owner
    pub fn is_idle(&self) -> bool {
        self.channels.is_idle() && self.rfcomm.is_idle() && self.results.is_empty()
    }

    pub fn open(&mut self, now: Time, core: &mut Core, id: u32, addr: BdAddr, to: Target) {
        match (core.links.handle(addr), to) {
            (None, _) => self.channels.fail(id, End::Remote),
            (Some(h), Target::Rfcomm(channel)) => self.rfcomm.open(now, &mut core.l2cap, id, h, channel),
            (Some(h), Target::L2cap(psm)) => self.channels.open(now, &mut core.l2cap, id, h, psm),
        }
    }

    pub fn send(&mut self, core: &mut Core, id: u32, data: &[u8]) -> Result<(), SendError> {
        if let Some((handle, mtu)) = self.channels.room(id) {
            if data.len() > mtu.into() {
                return Err(SendError::TooLong);
            }
            if core.tx.control_waiting(handle) >= MAX_FRAMES {
                return Err(SendError::Full);
            }
            self.channels.send(&mut core.l2cap, id, data);
            return Ok(());
        }
        let queued = self.rfcomm.queued(id).ok_or(SendError::NoChannel)?;
        if queued + data.len() > MAX_BYTES {
            return Err(SendError::Full);
        }
        self.rfcomm.send(&mut core.l2cap, id, data);
        Ok(())
    }

    /// Closes a channel behind the data sent before; false: no such channel
    pub fn close(&mut self, now: Time, core: &mut Core, id: u32) -> bool {
        self.channels.close(now, &mut core.l2cap, id) || self.rfcomm.close(now, &mut core.l2cap, id)
    }

    /// Lets devices open channels to `psm`; false when something else has it
    pub fn listen(&mut self, core: &mut Core, psm: u16) -> bool {
        core.l2cap.serve(psm, Client::App, CHANNEL)
    }

    pub fn unlisten(&mut self, core: &mut Core, psm: u16) {
        core.l2cap.unserve(psm, Client::App);
    }

    pub fn query(&mut self, now: Time, core: &mut Core, id: u32, addr: BdAddr, uuid: Uuid, ranges: Vec<(u16, u16)>) {
        self.queries.push_back(Query { id, addr, uuid, ranges });
        self.next_query(now, core);
    }

    fn next_query(&mut self, now: Time, core: &mut Core) {
        while !self.asking
            && let Some(q) = self.queries.front()
        {
            match core.links.handle(q.addr) {
                Some(h) => {
                    core.sdp.query(now, &mut core.l2cap, Client::App, h, q.uuid, &q.ranges);
                    self.asking = true;
                }
                None => {
                    self.results.push_back((q.id, Err(QueryError::Lost)));
                    self.queries.pop_front();
                }
            }
        }
    }

    pub fn on_sdp(&mut self, now: Time, core: &mut Core, answer: Answer) {
        self.asking = false;
        if let Some(q) = self.queries.pop_front() {
            self.results.push_back((q.id, answer.result));
        }
        self.next_query(now, core);
    }
}
