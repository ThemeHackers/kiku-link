//! Input devices that Windows sees as USB devices of their own, instead of
//! the key presses and mouse moves the other devices become (experimental,
//! developer mode): game controllers and touch devices have no such form.
//!
//! - [`router`]: which device is shown and how, its reports to Windows and
//!   Windows' back to it. Implements `hid_types::InputBridge`, which both
//!   stacks talk to.
//! - [`pads`]: the controllers whose own reports are known, by their Device
//!   ID: reports read into a [`PadState`], rumble written.
//! - [`xbox360`]: that state as an Xbox 360 controller's report, and the
//!   rumble Windows asks that controller for.
//!
//! Never add here: the USB side (the program that starts the router hands it
//! over), or a decision by a device's name. Nothing here logs what was
//! pressed.

#![forbid(unsafe_code)]

pub mod pads;
pub mod router;
pub mod xbox360;

pub use hid_types::{DeviceId, InputBridge};
pub use pads::{PadState, Rumble};
pub use router::{FromHost, Router, Spec, UsbDevice};
