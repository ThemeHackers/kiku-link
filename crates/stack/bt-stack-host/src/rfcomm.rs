//! The role `Rfcomm`: channels to the services of the device being streamed
//! to, for a maker's control protocol. The stack never connects or pairs
//! for them.

use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use bt_api::rfcomm::{OPEN_DEADLINE, Refusal, RefusalReason, uuid_str};
use bt_api::{Rfcomm, RfcommCloseReason, RfcommError, RfcommEvent, RfcommOpened, RfcommReply, RfcommSink};
use bt_stack::sdp::{Uuid, attribute, uuid};
use bt_stack::{
    BdAddr, ChannelEnd, ChannelError, ChannelEvent, ChannelSink, Done, End, QueryError, SendError, Target,
    next_channel_id, status,
};

use crate::StackHost;
use crate::state::{Addr, lock};

/// Channels open or opening at a time (all clients together)
const MAX_CHANNELS: usize = 8;
/// The stack's thread takes a job at once, unless it is stuck
pub const JOB_TIMEOUT: Duration = Duration::from_secs(5);

/// The channels of one kind, open or opening
#[derive(Default)]
pub struct Open(Mutex<Vec<u32>>);

impl Open {
    /// False: there are as many as there may be
    pub fn add(&self, id: u32, max: usize) -> bool {
        let mut list = lock(&self.0);
        let room = list.len() < max;
        if room {
            list.push(id);
        }
        room
    }

    pub fn remove(&self, id: u32) {
        lock(&self.0).retain(|i| *i != id);
    }
}

/// One open runs at a time, the others wait: devices have had trouble with
/// SDP queries and new channels at once
#[derive(Default)]
pub struct Turn {
    taken: Mutex<bool>,
    free: Condvar,
}

struct TurnGuard<'a>(&'a Turn);

impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        *lock(&self.0.taken) = false;
        self.0.free.notify_one();
    }
}

impl Turn {
    fn take(&self, deadline: Instant) -> Option<TurnGuard<'_>> {
        let mut taken = lock(&self.taken);
        while *taken {
            let left = deadline.checked_duration_since(Instant::now())?;
            taken = self.free.wait_timeout(taken, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        *taken = true;
        Some(TurnGuard(self))
    }
}

fn refused(why: RefusalReason, status: u8) -> RfcommError {
    RfcommError::Refused(Refusal { why, status })
}

fn open_error(e: ChannelError) -> RfcommError {
    match e {
        ChannelError::Closed(End::Declined) => refused(RefusalReason::Declined, status::REJECTED_LIMITED_RESOURCES),
        ChannelError::Closed(End::AlreadyOpen) => {
            refused(RefusalReason::AlreadyOpen, status::CONNECTION_ALREADY_EXISTS)
        }
        ChannelError::Closed(End::Refused(result)) => refused(RefusalReason::Other, result as u8),
        ChannelError::Closed(End::NoAnswer) | ChannelError::Timeout => RfcommError::NoAnswer,
        ChannelError::Closed(End::Remote | End::Disconnected) | ChannelError::Stopped => RfcommError::NotConnected,
        _ => refused(RefusalReason::Other, status::UNSPECIFIED_ERROR),
    }
}

fn call_error(e: ChannelError) -> RfcommError {
    match e {
        ChannelError::Send(SendError::Full) => RfcommError::Busy,
        _ => RfcommError::NoChannel,
    }
}

/// The answer of a call that does not wait
fn answer() -> (Done, RfcommReply) {
    let (tx, rx) = mpsc::sync_channel(1);
    let done: Done = Box::new(move |r| {
        let _ = tx.send(r.map_err(call_error));
    });
    (done, RfcommReply::new(rx, JOB_TIMEOUT))
}

impl StackHost {
    /// It is being streamed to, or could be at once
    pub(crate) fn streams_to(&self, addr: Addr) -> bool {
        self.shared.update(|s| s.connected && s.is_target(addr))
    }

    /// What passes a channel's events on to its client
    fn rfcomm_sink(&self, mut sink: RfcommSink) -> ChannelSink {
        let open = Arc::clone(&self.rfcomm);
        Box::new(move |id, event| {
            let reason = match event {
                ChannelEvent::Opened { .. } => return true,
                ChannelEvent::Data(data) => {
                    tracing::trace!("RFCOMM: #{id} received {} bytes", data.len());
                    let taken = sink(id, RfcommEvent::Data(data));
                    if !taken {
                        tracing::info!("RFCOMM: #{id} closed, its client does not take its data");
                        open.remove(id);
                    }
                    return taken;
                }
                ChannelEvent::Closed(end) => match end {
                    ChannelEnd::Remote => {
                        tracing::info!("RFCOMM: #{id} closed by the device or the link");
                        RfcommCloseReason::Remote
                    }
                    ChannelEnd::Disconnected => {
                        tracing::info!("RFCOMM: #{id} closed with the A2DP connection");
                        RfcommCloseReason::Disconnected
                    }
                    ChannelEnd::Stopped => {
                        tracing::info!("RFCOMM: #{id} closed, the stack stops");
                        RfcommCloseReason::Stopped
                    }
                },
            };
            open.remove(id);
            sink(id, RfcommEvent::Closed(reason))
        })
    }

    /// The server channel of a service, by the device's SDP
    fn server_channel(&self, id: u32, addr: Addr, service: [u8; 16]) -> Result<u8, RfcommError> {
        let ranges = [attribute::SERVICE_CLASS_ID_LIST, attribute::PROTOCOL_DESCRIPTOR_LIST].map(|a| (a, a));
        match self.stack.query(BdAddr(addr), Uuid(service), ranges.to_vec()) {
            Ok(records) => {
                let of = |r: &bt_stack::sdp::Record| {
                    r.protocol_parameter(&uuid::RFCOMM).and_then(|c| u8::try_from(c).ok()).filter(|c| *c != 0)
                };
                let channel = records.iter().find_map(of);
                tracing::debug!("RFCOMM: #{id} SDP lists server channel {channel:?}");
                channel.ok_or(RfcommError::ServiceNotFound)
            }
            Err(QueryError::NoAnswer) => Err(RfcommError::NoAnswer),
            Err(QueryError::Lost) if !self.streams_to(addr) => Err(RfcommError::NotConnected),
            Err(_) => Err(refused(RefusalReason::Other, status::UNSPECIFIED_ERROR)),
        }
    }

    fn open_rfcomm(
        &self,
        addr: Addr,
        service: &str,
        sink: RfcommSink,
        channel: impl FnOnce(u32) -> Result<u8, RfcommError>,
    ) -> Result<RfcommOpened, RfcommError> {
        if !self.streams_to(addr) {
            tracing::info!("RFCOMM: no connection to the device, not opening");
            return Err(RfcommError::NotConnected);
        }
        let id = next_channel_id();
        if !self.rfcomm.add(id, MAX_CHANNELS) {
            tracing::info!("RFCOMM: {MAX_CHANNELS} channels open or opening, not opening another");
            return Err(RfcommError::Busy);
        }
        tracing::info!("RFCOMM: opening #{id} for {service}");
        let deadline = Instant::now() + OPEN_DEADLINE;
        let result = match self.rfcomm_turn.take(deadline) {
            None => Err(RfcommError::Busy),
            Some(_turn) => channel(id).and_then(|channel| {
                let left = deadline.saturating_duration_since(Instant::now());
                let sink = self.rfcomm_sink(sink);
                self.stack.open_channel(id, BdAddr(addr), Target::Rfcomm(channel), sink, left).map_err(open_error)
            }),
        };
        match result {
            Ok(mtu) => {
                tracing::info!("RFCOMM: #{id} open (frames up to {mtu} bytes)");
                Ok(RfcommOpened { id, mtu })
            }
            Err(e) => {
                self.rfcomm.remove(id);
                tracing::info!("RFCOMM: #{id} not opened: {e:?}");
                Err(e)
            }
        }
    }
}

impl Rfcomm for StackHost {
    fn rfcomm_open(&self, addr: [u8; 6], uuid: [u8; 16], sink: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        let service = format!("service {}", uuid_str(&uuid));
        self.open_rfcomm(addr, &service, sink, |id| self.server_channel(id, addr, uuid))
    }

    fn rfcomm_open_channel(&self, addr: [u8; 6], channel: u8, sink: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        self.open_rfcomm(addr, &format!("server channel {channel}"), sink, |_| Ok(channel))
    }

    fn rfcomm_send(&self, id: u32, data: Vec<u8>) -> RfcommReply {
        let (done, reply) = answer();
        self.stack.send_channel(id, data, done);
        reply
    }

    fn rfcomm_close(&self, id: u32) -> RfcommReply {
        let (done, reply) = answer();
        let open = Arc::clone(&self.rfcomm);
        self.stack.close_channel(
            id,
            Box::new(move |r| {
                if r.is_ok() {
                    tracing::info!("RFCOMM: #{id} closed by its client");
                    open.remove(id);
                }
                done(r);
            }),
        );
        reply
    }
}
