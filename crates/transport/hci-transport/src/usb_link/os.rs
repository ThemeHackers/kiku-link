//! The events and isochronous types the transport's SCO code is written
//! with: win-sys' on Windows, elsewhere neutral ones of the same names
//! ([`neutral`]).

#[cfg(any(not(windows), test))]
#[cfg_attr(windows, allow(dead_code))]
mod neutral;

#[cfg(not(windows))]
pub use neutral::*;
#[cfg(windows)]
pub use win_sys::usb_isoch::{Event, PipeInfo, WaitHandle, Win32Error, packets_for, wait_any};
