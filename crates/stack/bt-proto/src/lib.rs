//! The PDUs of BlueCaster's own Bluetooth host stack, written from the
//! Bluetooth specifications: how each one looks on the wire, and nothing of
//! when it is sent. The state machines are in crate bt-engine.
//!
//! - [`hci`]: commands, events and ACL data packets (Core Vol 4 Part E)
//! - [`l2cap`]: basic frames and signaling commands (Core Vol 3 Part A)
//! - [`sdp`]: data elements and the PDUs of a query (Core Vol 3 Part B)
//! - [`avdtp`]: signaling messages, their fragments, capabilities (AVDTP 1.3)
//! - [`rtp`]: the media packet header (AVDTP 7.2.1)
//! - [`avctp`], [`avrcp`]: the remote control's messages and their frames
//!   (AVCTP 1.4, AVRCP 1.6)
//! - [`rfcomm`]: frames and control messages (RFCOMM 1.2, TS 07.10)
//! - [`hfp`]: the AT commands of the Hands-Free Profile (HFP 1.9)
//! - [`att`]: the attribute protocol of LE devices (Core Vol 3 Part F)
//! - [`smp`]: pairing over LE (Core Vol 3 Part H)
//!
//! Parsing never panics and never trusts a length: what a device sends may
//! be cut short or wrong ([`ParseError`]). A new protocol gets its own
//! module here and uses [`wire`] to read and write its fields.

#![forbid(unsafe_code)]

mod addr;
pub mod att;
pub mod avctp;
pub mod avdtp;
pub mod avrcp;
pub mod hci;
pub mod hfp;
pub mod l2cap;
pub mod rfcomm;
pub mod rtp;
pub mod sdp;
pub mod smp;
pub mod wire;

pub use addr::BdAddr;

/// Why received bytes are no valid PDU
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// It ends before its fields or its own length say
    Truncated,
    /// A field holds a value the specification does not allow
    Invalid(&'static str),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Truncated => f.write_str("cut short"),
            ParseError::Invalid(what) => write!(f, "invalid {what}"),
        }
    }
}

impl std::error::Error for ParseError {}
