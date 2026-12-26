//! Virtual Bluetooth controllers, joined by one virtual link.
//!
//! A [`Controller`] is what a host stack sees of a Bluetooth adapter: it
//! takes HCI commands and ACL data, and answers with events and data. A
//! [`Link`] holds any number of them and carries what they send each other,
//! in the order it was sent. Written from the Bluetooth Core Specification
//! (Vol 4 Part E for HCI, Vol 6 Part B for LE). A controller does BR/EDR,
//! and LE too when its [`Config`] says so.
//!
//! There is no thread, no socket and no clock in here. The caller passes the
//! time in ([`Link::advance`]) and asks when it is needed next
//! ([`Link::next_timeout`]), so a test runs through a page timeout at once.
//!
//! The crate shares no code with the stacks it tests, not even constants.
//!
//! - [`Link`]: the controllers and their messages (`message.rs`)
//! - [`Controller`]: one controller; its parts are the modules in
//!   `controller/`, one per group of HCI commands, those of LE in
//!   `controller/le/`
//! - [`Fault`]: what a controller does wrong, as data
//! - [`Note`]: what happened, for a test to wait for
//!
//! What to add for SCO and periodic advertising: their messages in
//! `Message`, a module in `controller/` or `controller/le/` for their
//! commands, and the packet type of SCO in [`Link::from_host`].

#![forbid(unsafe_code)]

mod addr;
mod aes;
pub mod codes;
pub mod commands;
mod config;
mod controller;
mod fault;
mod link;
mod message;
mod note;
mod wire;

pub use addr::{BdAddr, LeAddr};
pub use config::{Config, LeConfig};
pub use controller::{
    Controller, Counters, LeActivity, LeLinkState, LeParameters, LeStreamState, LinkState, Mode, Role,
};
pub use fault::{Fault, FaultId, Rule};
pub use link::{ControllerId, HostError, Link, packet_end};
pub use note::{Note, What};

use message::{Lmp, Message, Paging};

/// Time since the link began
pub type Time = std::time::Duration;
