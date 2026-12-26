//! BlueCaster's own Bluetooth host stack, as state machines without I/O:
//! packets, commands and the time go in, packets and events come out. No
//! threads and no clock, so every sequence can be tested. The runtime
//! (bt-stack) drives it; the PDUs are bt-proto's.
//!
//! From below to above:
//! - `hci`: bring-up, commands and their flow control
//! - `acl`: data cut into packets, the controller's buffers
//! - `link`: ACL links, pairing, encryption, roles
//! - `l2cap`: channels; every protocol is a client of it
//! - `sdp`, `avdtp`: the protocols, `a2dp`: the order of a connection
//! - `avrcp`: the volume and the buttons beside it
//! - `rfcomm`, `channels`: channels of the application's own, `app`: these
//!   and its SDP queries
//! - `hfp`: the voice link and the battery level, over a channel like those
//! - `hid`: keyboards and mice over BR/EDR
//! - `inquiry`: devices around, and their names
//! - `details`: what the controllers tell of a link
//! - `le`: advertisers, LE links and the GATT client on them
//! - `iso`: isochronous channels, for streams to LE devices and broadcasts
//! - `smp`: pairing over LE, and the LE keys of devices paired over BR/EDR
//! - `note`: what is told for the log only
//! - [`Engine`]: puts them together
//!
//! Each module has a queue of outputs its owner drains; none calls another
//! behind the engine's back. A further protocol is a new
//! [`l2cap::Client`] with its module, a further kind of link a module next
//! to `link`.

#![forbid(unsafe_code)]

pub mod a2dp;
pub mod acl;
pub mod app;
pub mod avdtp;
pub mod avrcp;
pub mod channels;
pub mod details;
mod engine;
pub mod hci;
pub mod hfp;
pub mod hid;
pub mod inquiry;
pub mod iso;
pub mod l2cap;
pub mod le;
pub mod link;
mod note;
pub mod rfcomm;
pub mod sdp;
pub mod sink;
pub mod smp;

pub use bt_proto::hci::Role;
pub use engine::{Config, Engine, Event};
pub use note::Note;

/// The time since some start, the same for all calls
pub type Time = std::time::Duration;
