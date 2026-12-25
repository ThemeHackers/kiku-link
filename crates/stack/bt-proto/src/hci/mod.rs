//! HCI commands, events, ACL, SCO and ISO data packets (Core Vol 4 Part E), without
//! the H4 packet type byte: the transport carries it separately.
//!
//! Only what the stack uses is typed. Another command is a variant of
//! [`Command`] with its line in `encode`, another event one of [`Event`]
//! with its line in `parse`; until then [`Command::Raw`] and
//! [`Event::Other`] carry it.

mod acl;
mod command;
mod event;
pub mod iso;
pub mod le;
mod sco;
pub mod status;

pub use acl::{AclHeader, Boundary};
pub use command::{Command, opcode};
pub use event::{Event, Inquired, LinkType, SyncLink};
pub use iso::{IsoCommand, IsoHeader};
pub use le::{LeCommand, LeEvent};
pub use sco::{ScoHeader, SyncParams, packet_type};

/// A connection handle takes 12 bits
pub const HANDLE_MASK: u16 = 0x0FFF;

/// Our part in a piconet
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Central,
    Peripheral,
}

impl Role {
    pub fn from_wire(v: u8) -> Role {
        if v == 0 { Role::Central } else { Role::Peripheral }
    }

    pub fn to_wire(self) -> u8 {
        match self {
            Role::Central => 0,
            Role::Peripheral => 1,
        }
    }
}
