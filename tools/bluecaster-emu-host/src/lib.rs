//! A small Bluetooth host for the emulated devices BlueCaster is tested
//! against: keyboards, mice, file transfer, and the stand-in for the
//! operating system on the shared adapter.
//!
//! Written from the specifications (Bluetooth Core, RFCOMM, SDP, HID over
//! GATT). It shares no code with the stacks it tests, not even constants.
//!
//! [`Host`] has no thread, socket or clock. It takes packets from a
//! controller and hands out the packets for it. Whatever takes time returns a
//! [`Ticket`], which gets a result later; what happens on its own is an
//! [`Event`]. [`runtime::Runtime`] adds the threads: it moves packets over a
//! [`transport::Transport`] and lets commands wait for their tickets.
//!
//! - `host.rs`: HCI commands and events, links, data and its buffers; its
//!   parts for one transport are `classic.rs` and `le.rs`
//! - `l2cap.rs`, `sdp.rs`, `rfcomm.rs`: BR/EDR, `smp.rs`, `gatt_server.rs`: LE
//! - [`client`]: requests to the other side that take several steps (SDP, GATT)
//! - [`transport`], [`usbip`]: the way to a controller

#![forbid(unsafe_code)]

pub mod address;
pub mod capture;
mod classic;
pub mod client;
mod crypto;
pub mod data;
pub mod gatt_server;
pub mod hci;
mod host;
pub mod keys;
mod l2cap;
mod le;
mod rfcomm;
pub mod runtime;
pub mod sdp;
mod smp;
mod ticket;
pub mod transport;
pub mod usbip;
mod wire;

pub use address::Address;
pub use host::{Config, Event, Host, Identity, Link, StreamId};
pub use l2cap::ChannelId;
pub use le::{Advertising, OwnAddress};
pub use smp::{IoCapability, PairingRules};
pub use ticket::{Failure, Reply, Ticket};
