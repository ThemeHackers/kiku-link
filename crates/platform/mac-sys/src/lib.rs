//! The macOS system calls BlueCaster needs and no safe Rust library covers,
//! as small safe functions. Like win-sys on Windows, this is the one crate
//! with unsafe code for macOS: it takes no decision and writes no log line.
//!
//! - [`accent`]: the accent colour of the user's settings.
//! - [`audio`]: what Core Audio knows about a device and cpal does not tell,
//!   the device volume and the default device.
//! - [`audio_notify`]: the audio devices, the default device, a volume or the
//!   processes that use audio changing.
//! - [`audio_process`]: the processes that play or record, and from which
//!   device.
//! - [`audio_tap`]: what applications play, as a device to record.
//! - [`clock`]: the clock every process shares, as a number.
//! - [`hotkey`]: shortcut keys that work in every application, and what the
//!   keys of the keyboard type.
//! - [`media_key`]: the media keys of a keyboard, pressed by this process.
//! - [`notifications`]: this application's notifications, and the user's
//!   permission for them.
//! - [`power`]: sleep and wake, and what powers the Mac.
//! - [`process`]: the CPU time and the threads of this process, and its
//!   opt-out of App Nap; the program of another one.
//! - [`status_item`]: an item in the menu bar, with its menu.
//! - [`system`]: the version of macOS.
//! - [`thread_priority`]: the scheduling of the threads that carry audio.
//! - [`wifi`]: the Wi-Fi interfaces and the channels they are on.
//!
//! Empty on other systems.

#![cfg(target_os = "macos")]

pub mod accent;
pub mod audio;
pub mod audio_notify;
pub mod audio_process;
pub mod audio_tap;
pub mod clock;
pub mod hotkey;
pub mod media_key;
pub mod notifications;
pub mod power;
pub mod process;
pub mod status_item;
pub mod system;
pub mod thread_priority;
pub mod wifi;

use std::fmt;

/// A call the system refused
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error {
    /// The function's name
    pub call: &'static str,
    /// kern_return_t of a Mach call, errno of a pthread call, OSStatus of a
    /// Core Audio or Carbon call; 0 for a call that gives no reason (AppKit's,
    /// CoreWLAN's), the NSError's code of a notification
    pub code: i32,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: error {}", self.call, self.code)
    }
}

impl std::error::Error for Error {}
