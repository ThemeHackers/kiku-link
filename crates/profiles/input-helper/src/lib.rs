//! Input of BlueCaster's keyboards and mice passed to Windows: the one crate
//! that does so. Two sinks for the stack's HID engine:
//!
//! - [`local`]: `SendInput` in the core's own process, and [`guard`], the
//!   process that releases held keys if the core dies.
//! - The input helper: typed and pointed on every Windows desktop, including
//!   the sign-in screen, the lock screen and UAC prompts.
//!
//! A process in a service's session 0 cannot pass input to the user's
//! desktop, and `GetKeyState` has no desktop there. So the core starts a
//! helper (`bluecaster-core.exe --input-helper <pipe>`) in the console
//! session; in the service it runs as SYSTEM, which may attach to the
//! secure desktop. As an ordinary process (tests, a headless core run by
//! hand) it is a plain child of the core, running as the same user.
//!
//! - [`protocol`]: the pipe's frames, every field checked.
//! - [`queue`]: the core's queue (never blocks the BTstack thread) and its
//!   record of what may be held down.
//! - [`client`]: the core's sink ([`client::HelperSink`]): starts the
//!   helper, checks it, writes the queue, restarts it.
//! - [`helper`]: the helper process.
//! - [`engine`], [`desktop`]: the helper's injecting thread: held keys,
//!   desktop switches, lock keys, Ctrl+Alt+Del.
//!
//! Only Windows takes input so far. What it needs from Windows is in
//! `src/windows/`; `src/portable/` answers for the other systems: no input
//! goes in, no helper and no guard starts. The protocol, the queue and the
//! engine's rules are shared. The dry run (hid-types' `DryRunSink`) needs
//! none of this and works everywhere.
//!
//! Never add here: reading a device's reports (hid-input), or anything of
//! the stack.
//!
//! Logs: counts and states only, never keys, text or names.

#![forbid(unsafe_code)]

pub mod client;
pub mod desktop;
pub mod engine;
#[cfg_attr(windows, path = "windows/guard.rs")]
#[cfg_attr(not(windows), path = "portable/guard.rs")]
pub mod guard;
pub mod helper;
mod input;
pub mod local;
#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(not(windows), path = "portable/mod.rs")]
mod os;
// Compared with Windows' own there
#[cfg(all(windows, test))]
#[path = "portable/held.rs"]
mod portable_held;
pub mod protocol;
pub mod queue;

pub use client::{HelperConfig, HelperSink, Launcher, SessionLauncher};
pub use helper::{HELPER_ARG, RECORD_ARG};
pub use hid_input::sink::{HidCounters, InputSink};
pub use hid_input::sink::{SelfTest, SelfTestFailure};
