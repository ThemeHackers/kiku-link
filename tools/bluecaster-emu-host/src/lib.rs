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
//! - `l2cap.rs`, `sdp.rs`, `rfcomm.rs`, `sco.rs`, `classic_smp.rs`: BR/EDR,
//!   `smp.rs`, `gatt_server.rs`, `le_channels.rs`, `iso.rs`, `broadcast.rs`: LE
//! - [`client`]: requests to the other side that take several steps (SDP, GATT)
//! - [`transport`], [`usbip`], `user_channel.rs` (Linux): the way to a controller
//! - [`control`]: the control channel of the virtual adapters

#![forbid(unsafe_code)]

pub mod address;
mod broadcast;
pub mod capture;
mod classic;
mod classic_smp;
pub mod client;
pub mod control;
mod crypto;
pub mod data;
pub mod gatt_server;
pub mod hci;
mod host;
mod iso;
pub mod keys;
mod l2cap;
mod le;
mod le_channels;
mod rfcomm;
pub mod runtime;
mod sco;
pub mod sdp;
mod smp;
mod ticket;
pub mod transport;
pub mod usbip;
#[cfg(target_os = "linux")]
pub mod user_channel;
mod uuid;
mod wire;

pub use address::Address;
pub use broadcast::GroupInfo;
pub use classic_smp::LeKeys;
pub use crypto::{private_address, set_key_for};
pub use host::{Config, Event, Extended, Host, Identity, Link, StreamId};
pub use iso::{IsoDirection, Sdu, StreamTiming};
pub use l2cap::{ChannelAnswer, ChannelId, ChannelRequest, CloseRequest};
pub use le::{Advertising, KeyRefusal, LeParameters, OwnAddress};
pub use le_channels::LeChannelLimits;
pub use sco::Voice;
pub use smp::{IoCapability, PairingRules};
pub use ticket::{Failure, Reply, Ticket};
pub use uuid::Uuid;
