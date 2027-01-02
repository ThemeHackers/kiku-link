//! The Linux system calls BlueCaster needs and no safe Rust library covers,
//! as small safe functions: what win-sys is on Windows and mac-sys on macOS.
//! (The calls on HCI sockets are in hci-socket-sys, for a helper program
//! that has a privilege and stays small.)
//!
//! - [`thread_priority`]: the scheduling of the threads that carry audio.
//! - `realtime_kit`: asks RealtimeKit for it over D-Bus.
//! - `sched`: the system calls behind it. The unsafe code is there.
//! - [`sleep`]: sleep and resume, from systemd-logind over D-Bus.
//! - [`bluez`]: the devices paired with the system's own Bluetooth.
//! - [`mpris`]: the media players of the user's session, over D-Bus.
//! - [`notifications`]: those of the user's desktop, over D-Bus.
//! - [`shortcuts`]: shortcut keys that work in every application, from the
//!   desktop's portal over D-Bus.
//! - [`tray`]: the icon in the desktop's tray and its menu, over D-Bus.
//! - `wayland`: takes the user to a window of another toolkit's (feature
//!   "wayland", for the window's process).
//! - [`wifi`]: the frequencies the Wi-Fi is on, from NetworkManager.
//!
//! `test_bus` is for tests alone, also those of other crates (feature
//! "test-bus").
//!
//! Empty on other systems.

#![cfg(target_os = "linux")]

pub mod bluez;
pub mod mpris;
pub mod notifications;
mod realtime_kit;
mod sched;
pub mod shortcuts;
pub mod sleep;
#[cfg(any(test, feature = "test-bus"))]
pub mod test_bus;
pub mod thread_priority;
pub mod tray;
#[cfg(feature = "wayland")]
pub mod wayland;
pub mod wifi;
