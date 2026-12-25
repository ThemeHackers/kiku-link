//! kikulink.exe's side without the window: the connection to
//! kikulink-core.exe ([`connection`]), the service add-on ([`service`]),
//! in-app updates ([`update`]), the process' log ([`logging`]), opening
//! pages, folders and files ([`shell`]), starting again after a fatal
//! failure ([`recovery`]), the one running instance ([`single_instance`])
//! and, on Windows, the removal of what the 3.0.x window left
//! (`webview_data`).
//!
//! What needs the operating system is in windows/ and has a twin in
//! portable/ for the other systems. A module there either does the same or
//! says that its part is not available.
//!
//! No window toolkit here: the host runs its own tokio runtime, and what
//! happens reaches the window as [`HostEvent`]s on a channel whose
//! receiver works on any executor. Requests answer on oneshot channels in
//! the same way.

#![forbid(unsafe_code)]

pub mod autoeq;
pub mod connection;
pub mod lm_studio;
pub mod logging;
pub mod recovery;
pub mod service;
pub mod shell;
pub mod single_instance;
pub mod uninstall;
pub mod update;
#[cfg(windows)]
#[path = "windows/webview_data.rs"]
pub mod webview_data;

/// What the modules above need of the operating system
#[cfg_attr(windows, path = "windows/system.rs")]
#[cfg_attr(not(windows), path = "portable/system.rs")]
mod system;

pub use connection::{Host, HostEvent, Status, start};

/// This program's version; the service add-on must be exactly this one
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
