//! What Windows says of the BlueCaster service, and whether a program may
//! trust the process that serves the service's pipe.
//!
//! - `service_state`: the service add-on as an unelevated program sees it
//!   (the service control manager's record, the service folder), which core
//!   a client expects, and `check_service_pipe`, the one check that every
//!   client makes before it trusts the pipe
//! - `server`: the rules behind that check
//! - `state`: the service's record and state, as data
//! - `no_service`: the same questions where there is no Windows service
//!   (macOS): the answer is always that none is installed
//!
//! The first two are Windows only.
//!
//! The protocol itself (messages, pipe names, frames, the version rule) is
//! crate ipc, which knows nothing of Windows.
//!
//! Never add here: a change to the service (win_sys::service and the core's
//! set-up tool do that), or a second way to decide which server is trusted.

#![forbid(unsafe_code)]

// Its tests run on Windows too
#[cfg(any(not(windows), test))]
mod no_service;
#[cfg(windows)]
pub mod server;
#[cfg(windows)]
pub mod service_state;
mod state;

#[cfg(not(windows))]
pub use ipc::service_state::test_instance;
#[cfg(not(windows))]
pub use no_service::{CORE_EXE, service_core, service_record, service_state};
#[cfg(windows)]
pub use server::{server_trusted, service_program, service_server_trusted};
#[cfg(windows)]
pub use service_state::*;
pub use state::{ServiceRecord, ServiceState};

/// The set-up tool's exit code for a service that was removed while some of
/// its data could not be deleted: the window tells it from a failed removal
pub const EXIT_DATA_LEFT: i32 = 27;
