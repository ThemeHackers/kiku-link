//! Classic L2CAP channels in basic mode to a device the stack has a link
//! with, for a vendor's control protocol that runs on a PSM of its own
//! rather than over RFCOMM. One L2CAP packet is one message: data is sent
//! and received whole, never cut or joined.

use std::sync::mpsc;
use std::time::Duration;

/// An open channel: its id (unique in this process, also across restarts
/// of the stack) and the largest packet the device takes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct L2capOpened {
    pub id: u32,
    pub mtu: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L2capError {
    /// The stack has no A2DP connection to the device (or is not running)
    NotConnected,
    /// The stack or the device refused (the stack's or the device's status:
    /// BTstack's today)
    Refused(u8),
    /// No open channel or listener with this id (closed, or the stack
    /// restarted)
    NoChannel,
    /// Too many channels or listeners, or the channel's send queue is full
    Busy,
    /// A packet larger than the device takes
    TooLong,
    /// No answer in time: the channel is closed if it opens later; a send
    /// or close may still be taken
    NoAnswer,
}

/// Why a channel closed (not for a close of its own client)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L2capCloseReason {
    /// The device closed it, or the link to the device went down
    Remote,
    /// The A2DP connection to the device ended, together with the link
    Disconnected,
    /// The Bluetooth stack stopped (restart, adapter removed, core exit)
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L2capEvent {
    /// A channel the device opened is open (the first event of an accepted
    /// channel; a channel of [`crate::L2cap::l2cap_open`] has none)
    Opened(L2capOpened),
    Data(Vec<u8>),
    /// The last event of the channel
    Closed(L2capCloseReason),
}

/// Receives a channel's events with its id, on the stack's thread: it must
/// not block. False after [`L2capEvent::Data`] or
/// [`L2capEvent::Opened`]: close the channel (no event follows).
pub type L2capSink = Box<dyn FnMut(u32, L2capEvent) -> bool + Send>;

/// Asked on the stack's thread when the device opens a channel to a PSM
/// listened on: a sink takes the channel, None declines it. Must not block.
pub type L2capAccept = Box<dyn FnMut() -> Option<L2capSink> + Send>;

/// The outcome of [`crate::L2cap::l2cap_send`] / `l2cap_close`, which
/// return before the stack's thread has taken them
pub struct L2capReply {
    rx: mpsc::Receiver<Result<(), L2capError>>,
    timeout: Duration,
}

impl L2capReply {
    /// The stack answers on `rx`; [`L2capReply::wait`] waits `timeout` for
    /// it
    pub fn new(rx: mpsc::Receiver<Result<(), L2capError>>, timeout: Duration) -> L2capReply {
        L2capReply { rx, timeout }
    }

    pub fn wait(self) -> Result<(), L2capError> {
        match self.rx.recv_timeout(self.timeout) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(L2capError::NoAnswer),
            // The stack stopped: its channels are gone
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(L2capError::NoChannel),
        }
    }
}
