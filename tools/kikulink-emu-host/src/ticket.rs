//! Results of what a host was asked to do.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::hci::error_name;
use crate::l2cap::ChannelId;
use crate::sdp::Record;
use crate::{StreamId, l2cap};

/// Stands for a result that comes later ([`crate::Host::result`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticket(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Done,
    /// The answer's bytes
    Bytes(Vec<u8>),
    /// The handle of a new link
    Link(u16),
    Channel(ChannelId),
    Stream(StreamId),
    /// Services another device offers
    Records(Vec<Record>),
}

/// Why something was not done
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    LinkDown,
    /// An HCI error code
    Status(u8),
    /// The other side answered a request for a channel with this result (Core
    /// Vol 3 Part A, 4.3)
    ChannelRefused(u16),
    /// The other side ended it before it was ready
    Closed,
    TimedOut,
    Other(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::LinkDown => f.write_str("the link went down"),
            Failure::Status(status) => write!(f, "{}, 0x{status:02X}", error_name(*status)),
            Failure::ChannelRefused(result) => write!(f, "{}", l2cap::refusal(*result)),
            Failure::Closed => f.write_str("closed by the other side"),
            Failure::TimedOut => f.write_str("no answer in time"),
            Failure::Other(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Failure {}

#[derive(Default)]
pub(crate) struct Tickets {
    last: u64,
    /// Those somebody still wants to know the result of
    open: BTreeSet<Ticket>,
    results: BTreeMap<Ticket, Result<Reply, Failure>>,
}

impl Tickets {
    pub fn new_ticket(&mut self) -> Ticket {
        self.last += 1;
        self.open.insert(Ticket(self.last));
        Ticket(self.last)
    }

    /// The first result counts
    pub fn finish(&mut self, ticket: Ticket, result: Result<Reply, Failure>) {
        if self.open.remove(&ticket) {
            self.results.insert(ticket, result);
        }
    }

    pub fn take(&mut self, ticket: Ticket) -> Option<Result<Reply, Failure>> {
        self.results.remove(&ticket)
    }

    /// Nobody waits any more
    pub fn forget(&mut self, ticket: Ticket) {
        self.open.remove(&ticket);
        self.results.remove(&ticket);
    }
}
