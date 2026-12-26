//! The Linux system calls BlueCaster needs and no safe Rust library covers,
//! as small safe functions: what win-sys is on Windows and mac-sys on macOS.
//! (The calls on HCI sockets are in hci-socket-sys, for a helper program
//! that has a privilege and stays small.)
//!
//! - [`thread_priority`]: the scheduling of the threads that carry audio.
//! - `realtime_kit`: asks RealtimeKit for it over D-Bus.
//! - `sched`: the system calls behind it. The unsafe code is there.
//!
//! Empty on other systems.

#![cfg(target_os = "linux")]

mod realtime_kit;
mod sched;
pub mod thread_priority;
