//! HID host input: what a Bluetooth keyboard or mouse sends, read and turned
//! into the inputs Windows takes.
//!
//! - [`descriptor`]: the device's report descriptor parsed into the layout of
//!   its input reports. The descriptor comes from the remote device, so the
//!   parser bounds everything and never panics.
//! - [`decode`]: input reports turned into key, button, move and wheel
//!   events, as changes against the previous reports.
//!   [`Decoder::release_all`] lifts everything still held.
//! - [`keymap`]: HID usages to Windows scan codes and virtual keys.
//! - [`inject`]: the events as inputs for Windows.
//! - [`leds`]: Num Lock, Caps Lock and Scroll Lock as the keyboard's LED
//!   output report.
//! - [`sink`]: where the engine's input goes, and the counters.
//!
//! Never add here: a call into Windows. The sinks that pass input to it are
//! in input-helper, and the stack, which reads reports with this crate,
//! must not depend on one.
//!
//! Nothing here logs key codes or report contents: this is keyboard input.

#![forbid(unsafe_code)]

pub mod decode;
pub mod descriptor;
pub mod inject;
pub mod keymap;
pub mod leds;
pub mod sink;

pub use decode::{Decoder, InputEvent, InputKind};
pub use descriptor::{DescriptorError, ReportDescriptor};
pub use leds::LedOutput;
