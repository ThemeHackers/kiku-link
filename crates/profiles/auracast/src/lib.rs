//! Sending an Auracast broadcast: what is decided above the stack that
//! carries it and below the app that asks for it.
//!
//! - [`config`]: what was asked for ([`LeBroadcast`]) as the broadcast's
//!   configuration: name, code, preset, latency, layout and Broadcast_ID
//! - [`volume`]: the broadcast's volume, applied before encoding
//! - [`rear`]: a layout sent as two broadcasts on two adapters: which half
//!   goes out where, and in which order they start
//! - [`assistant`]: tells receivers (BASS) to play the broadcast and
//!   follows what they do
//!
//! The broadcast itself goes out through [`bt_api::Auracast`], the
//! receivers are reached through [`bt_api::GattClient`] and
//! [`bt_api::LeCentral`], and `le-audio` has the formats (BASE, layouts,
//! BASS). The session that opens the capture, starts the broadcast and
//! starts it again after the adapter was lost is the core's (le_stream.rs).
//! Nothing of it may be added here: no settings, no IPC types, no messages
//! for the user, no capture, no process handling and no dependency on
//! `bt-host` or the core. What only the core knows comes in as an argument
//! or through a trait ([`assistant::BroadcastSide`], [`assistant::Remote`]).

#![forbid(unsafe_code)]

pub mod assistant;
pub mod config;
pub mod rear;
pub mod volume;

pub use config::{LeBroadcast, broadcast_config, broadcast_id_of};
