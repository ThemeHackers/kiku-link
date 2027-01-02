//! Controller bring-up before HCI init, without a host stack.
//!
//! - [`bringup`]: what every chip loader shares. A loader is a state
//!   machine fed with the controller's HCI events, the results of its USB
//!   requests and its timer; it answers with [`bringup::Action`]s that the
//!   host stack carries out on the raw transport. [`bringup::sim`] is a
//!   simulated controller for the tests.
//! - The loaders: [`intel`], [`mediatek`], [`qualcomm`], [`atheros`],
//!   [`broadcom`], [`broadcom_hcd`] (a user's own patch),
//!   [`realtek_common`] (most Realtek chips),
//!   [`realtek_btnic`] (Realtek chips in their Windows driver's own
//!   sequence), and [`mtk_debug_steps`] (Adapters > Developer
//!   steps around the MediaTek loader).
//! - [`mtk_command`]: the command a MediaTek controller needs after HCI init
//!   to send LE Audio, and Adapters > Developer's typed one.
//! - [`broadcom_voice`]: the command a Broadcom controller needs after HCI
//!   init to carry voice over USB.
//! - [`probe`] and [`script`]: loaders that read what a chip is, or run a
//!   tester's steps on it. [`tool`]: how a host stack runs the two.
//! - [`chips`]: the chip tables (vendor of a USB ID, chip names, firmware
//!   file names and checks).
//! - [`quirks`]: controllers that list commands they cannot do.
//! - [`firmware_pick`], [`driver_files`], [`driver_package`],
//!   [`driver_facts`]: where firmware comes from (the firmware folder, the
//!   vendors' Windows drivers in the driver store) and what the installed
//!   drivers say about an adapter.
//!
//! The host stack (bt-host, BTstack today) drives these state machines and
//! re-exports this crate's modules at their old paths. So nothing specific
//! to one host stack may be added here: no BTstack types, constants or
//! tables, and no dependency on btstack-sys or bt-host. What the stack
//! knows comes in as plain data, as BTstack's Realtek firmware table does
//! (`btstack_table` arguments, e.g. [`chips::resolve_realtek_pid`]).
//!
//! Never add a dependency on win-sys either. What Windows says about an
//! adapter's driver comes in as the types of driver-info.
//!
//! Log lines keep the targets they had in bt-host (`bt_host::intel`, ...,
//! each module's `LOG_TARGET`): the core's diagnostics and verbose logging
//! match on them.

#![forbid(unsafe_code)]

pub mod atheros;
pub mod bringup;
pub mod broadcom;
pub mod broadcom_hcd;
pub mod broadcom_voice;
pub mod chips;
mod compressed;
pub mod driver_facts;
pub mod driver_files;
pub mod driver_package;
pub mod firmware_pick;
#[cfg(test)]
mod fuzz;
pub mod intel;
pub mod mediatek;
pub mod mtk_command;
pub mod mtk_debug_steps;
pub mod probe;
pub mod qualcomm;
pub mod quirks;
pub mod realtek_btnic;
pub mod realtek_common;
pub mod script;
pub mod tool;

use driver_info::inf;
