//! The part of BlueCaster's USB driver (`drivers/bluecaster-usb`) that
//! needs no kernel: what the driver decides, apart from the WDF and USB
//! stack calls that carry it out. The driver links this crate; its tests
//! run on any host, without the WDK.
//!
//! - [`status`]: the status each request completes with
//! - [`descriptors`]: the endpoints in a configuration descriptor
//! - [`table`]: interfaces, their current pipes and a handle's claims
//! - [`request`]: which queue an IOCTL runs on, and field checks
//! - [`isoch`]: the shape and packet layout of isochronous streams
//! - [`flight`]: transfer slots and counters of transfers in flight
//! - [`power`]: whether the adapter is there, and which handles are alive
//!
//! It runs in the kernel: `no_std`, no allocation, no panic on any input a
//! device or an app can send, and types that sit in a WDF object context
//! are valid when all their bytes are zero (WDF zero-fills contexts).

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod descriptors;
pub mod flight;
pub mod isoch;
pub mod power;
pub mod request;
pub mod stats;
pub mod status;
pub mod table;
