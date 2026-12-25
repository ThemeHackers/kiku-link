//! The macOS system calls BlueCaster needs and no safe Rust library covers,
//! as small safe functions. Like win-sys on Windows, this is the one crate
//! with unsafe code for macOS: it takes no decision and writes no log line.
//!
//! - [`audio`]: what Core Audio knows about a device and cpal does not tell,
//!   the device volume and the default device.
//! - [`audio_notify`]: the audio devices, the default device or a volume
//!   changing.
//! - [`clock`]: the clock every process shares, as a number.
//! - [`power`]: sleep and wake, and what powers the Mac.
//! - [`process`]: the CPU time and the threads of this process.
//! - [`status_item`]: an item in the menu bar, with its menu.
//! - [`system`]: the version of macOS.
//! - [`thread_priority`]: the scheduling of the threads that carry audio.
//!
//! Empty on other systems.

#![cfg(target_os = "macos")]

pub mod audio;
pub mod audio_notify;
pub mod clock;
pub mod power;
pub mod process;
pub mod status_item;
pub mod system;
pub mod thread_priority;

use std::fmt;

/// A call the system refused
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error {
    /// The function's name
    pub call: &'static str,
    /// kern_return_t of a Mach call, errno of a pthread call, OSStatus of a
    /// Core Audio call; 0 for a call that gives no reason (AppKit's)
    pub code: i32,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: error {}", self.call, self.code)
    }
}

impl std::error::Error for Error {}
