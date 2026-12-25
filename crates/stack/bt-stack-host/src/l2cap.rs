//! The role `L2cap`: plain channels to and from the device being streamed
//! to, for a maker's control protocol on a PSM of its own. One packet is one
//! message.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use bt_api::{L2cap, L2capAccept, L2capCloseReason, L2capError, L2capEvent, L2capOpened, L2capReply, L2capSink};
use bt_stack::{
    BdAddr, ChannelEnd, ChannelError, ChannelEvent, ChannelSink, Done, End, SendError, Target, next_channel_id, status,
};

use crate::StackHost;
use crate::rfcomm::{JOB_TIMEOUT, Open};

/// Channels open or opening at a time (all clients together)
const MAX_CHANNELS: usize = 8;
/// Listeners at a time
const MAX_LISTENERS: usize = 4;
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

fn error(e: ChannelError) -> L2capError {
    match e {
        ChannelError::Closed(End::Refused(result)) => L2capError::Refused(result as u8),
        ChannelError::Closed(End::NoAnswer) | ChannelError::Timeout => L2capError::NoAnswer,
        ChannelError::Closed(End::Remote | End::Disconnected) | ChannelError::Stopped => L2capError::NotConnected,
        ChannelError::Closed(_) => L2capError::Refused(status::UNSPECIFIED_ERROR),
        ChannelError::Send(SendError::Full) => L2capError::Busy,
        ChannelError::Send(SendError::TooLong) => L2capError::TooLong,
        ChannelError::Send(SendError::NoChannel) | ChannelError::Unknown => L2capError::NoChannel,
        ChannelError::Taken => L2capError::Refused(status::COMMAND_DISALLOWED),
    }
}

/// The answer of a call that does not wait
fn answer() -> (Done, L2capReply) {
    let (tx, rx) = mpsc::sync_channel(1);
    let done: Done = Box::new(move |r| {
        let _ = tx.send(r.map_err(error));
    });
    (done, L2capReply::new(rx, JOB_TIMEOUT))
}

/// What passes a channel's events on to its client
fn wrap(mut sink: L2capSink, open: Arc<Open>) -> ChannelSink {
    Box::new(move |id, event| {
        let reason = match event {
            ChannelEvent::Opened { mtu } => {
                tracing::info!("L2CAP: #{id} open (packets up to {mtu} bytes)");
                let taken = sink(id, L2capEvent::Opened(L2capOpened { id, mtu }));
                if !taken {
                    open.remove(id);
                }
                return taken;
            }
            ChannelEvent::Data(data) => {
                tracing::trace!("L2CAP: #{id} received {} bytes", data.len());
                let taken = sink(id, L2capEvent::Data(data));
                if !taken {
                    tracing::info!("L2CAP: #{id} closed, its client does not take its data");
                    open.remove(id);
                }
                return taken;
            }
            ChannelEvent::Closed(ChannelEnd::Remote) => {
                tracing::info!("L2CAP: #{id} closed by the device or the link");
                L2capCloseReason::Remote
            }
            ChannelEvent::Closed(ChannelEnd::Disconnected) => {
                tracing::info!("L2CAP: #{id} closed with the A2DP connection");
                L2capCloseReason::Disconnected
            }
            ChannelEvent::Closed(ChannelEnd::Stopped) => {
                tracing::info!("L2CAP: #{id} closed, the stack stops");
                L2capCloseReason::Stopped
            }
        };
        open.remove(id);
        sink(id, L2capEvent::Closed(reason))
    })
}

/// Counts a listener for as long as the stack has it
struct Listening(u32, Arc<Open>);

impl Drop for Listening {
    fn drop(&mut self) {
        self.1.remove(self.0);
    }
}

impl L2cap for StackHost {
    fn l2cap_listen(&self, addr: [u8; 6], psm: u16, mut accept: L2capAccept) -> Result<u32, L2capError> {
        if !self.streams_to(addr) {
            return Err(L2capError::NotConnected);
        }
        let id = next_channel_id();
        if !self.l2cap_listeners.add(id, MAX_LISTENERS) {
            return Err(L2capError::Busy);
        }
        let (listening, open) = (Listening(id, Arc::clone(&self.l2cap_listeners)), Arc::clone(&self.l2cap));
        let accept = Box::new(move |channel| {
            let _ = &listening;
            let sink = open.add(channel, MAX_CHANNELS).then(&mut accept).flatten();
            if sink.is_some() {
                tracing::info!("L2CAP: the device opens PSM 0x{psm:04X}, accepted as #{channel}");
            } else {
                tracing::info!("L2CAP: the device opens PSM 0x{psm:04X}, declined (nobody takes it)");
                open.remove(channel);
            }
            sink.map(|sink| wrap(sink, Arc::clone(&open)))
        });
        let (done, reply) = answer();
        self.stack.listen(id, BdAddr(addr), psm, accept, done);
        match reply.wait() {
            Ok(()) => {
                tracing::info!("L2CAP: listening on PSM 0x{psm:04X} (#{id})");
                Ok(id)
            }
            Err(e) => {
                tracing::info!("L2CAP: cannot listen on PSM 0x{psm:04X} ({e:?})");
                Err(e)
            }
        }
    }

    fn l2cap_unlisten(&self, id: u32) -> L2capReply {
        let (done, reply) = answer();
        self.stack.unlisten(
            id,
            Box::new(move |r| {
                if r.is_ok() {
                    tracing::info!("L2CAP: no longer listening (#{id})");
                }
                done(r);
            }),
        );
        reply
    }

    fn l2cap_open(&self, addr: [u8; 6], psm: u16, sink: L2capSink) -> Result<L2capOpened, L2capError> {
        if !self.streams_to(addr) {
            tracing::info!("L2CAP: no connection to the device, not opening PSM 0x{psm:04X}");
            return Err(L2capError::NotConnected);
        }
        let id = next_channel_id();
        if !self.l2cap.add(id, MAX_CHANNELS) {
            tracing::info!("L2CAP: {MAX_CHANNELS} channels open or opening, not opening another");
            return Err(L2capError::Busy);
        }
        tracing::info!("L2CAP: opening #{id} to PSM 0x{psm:04X}");
        let sink = wrap(sink, Arc::clone(&self.l2cap));
        match self.stack.open_channel(id, BdAddr(addr), Target::L2cap(psm), sink, OPEN_TIMEOUT) {
            Ok(mtu) => {
                tracing::info!("L2CAP: #{id} open (packets up to {mtu} bytes)");
                Ok(L2capOpened { id, mtu })
            }
            Err(e) => {
                self.l2cap.remove(id);
                let e = error(e);
                tracing::info!("L2CAP: #{id} not opened: {e:?}");
                Err(e)
            }
        }
    }

    fn l2cap_send(&self, id: u32, data: Vec<u8>) -> L2capReply {
        let (done, reply) = answer();
        self.stack.send_channel(id, data, done);
        reply
    }

    fn l2cap_close(&self, id: u32) -> L2capReply {
        let (done, reply) = answer();
        let open = Arc::clone(&self.l2cap);
        self.stack.close_channel(
            id,
            Box::new(move |r| {
                if r.is_ok() {
                    tracing::info!("L2CAP: #{id} closed by its client");
                    open.remove(id);
                }
                done(r);
            }),
        );
        reply
    }
}
