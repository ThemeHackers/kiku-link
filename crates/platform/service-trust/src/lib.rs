//! What Windows says of the KikuLink service, and whether a program may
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

/// Whether the pipe a client opened is this user's own core's.
///
/// The per-user pipe's name is derivable from the user's SID, so
/// another local user could create it first and be mistaken for the
/// core (receiving every request the window sends). The server side
/// of the check, all read from the pipe and the server process,
/// never the name: the pipe's owner is this user, the server runs
/// in this session, and its program is the core beside this program
/// (a readable program is required; a same-user core's always is).
#[cfg(windows)]
pub fn user_server_trusted(
    server: &win_sys::pipe_peer::ServerProcess,
    own_sid: &str,
    own_session: u32,
    expected: &std::path::Path,
) -> Result<(), &'static str> {
    match server.owner_sid.as_deref() {
        Some(s) if s == own_sid => {}
        Some(_) => return Err("the pipe is owned by another user"),
        None => return Err("the pipe's owner cannot be read"),
    }
    if server.session_id != Some(own_session) {
        return Err("the pipe's server is not in this session");
    }
    match server.image.as_deref() {
        Some(p) if p.as_os_str().eq_ignore_ascii_case(expected.as_os_str()) => Ok(()),
        Some(_) => Err("another program serves the pipe"),
        None => Err("the pipe server's program cannot be read"),
    }
}

#[cfg(all(test, windows))]
mod user_pipe_tests {
    use super::user_server_trusted;
    use std::path::Path;
    use win_sys::pipe_peer::ServerProcess;

    #[test]
    fn only_own_users_core_in_this_session_is_trusted() {
        let me = "S-1-5-21-1-2-3-1001";
        let other = "S-1-5-21-1-2-3-1002";
        let core = Path::new(r"C:\Users\u\AppData\Local\KikuLink\kikulink-core.exe");
        let ours = |owner: Option<&str>, session: Option<u32>, image: Option<&str>| ServerProcess {
            pid: 44,
            session_id: session,
            image: image.map(std::path::PathBuf::from),
            owner_sid: owner.map(str::to_owned),
        };
        let img = core.to_str().unwrap();
        assert_eq!(user_server_trusted(&ours(Some(me), Some(3), Some(img)), me, 3, core), Ok(()));
        assert!(user_server_trusted(&ours(Some(other), Some(3), Some(img)), me, 3, core).is_err());
        assert!(user_server_trusted(&ours(Some(me), Some(4), Some(img)), me, 3, core).is_err());
        let fake = r"C:\Users\u\AppData\Local\Temp\kikulink-core.exe";
        assert!(user_server_trusted(&ours(Some(me), Some(3), Some(fake)), me, 3, core).is_err());
        assert!(user_server_trusted(&ours(None, Some(3), Some(img)), me, 3, core).is_err());
        assert!(user_server_trusted(&ours(Some(me), Some(3), None), me, 3, core).is_err());
    }
}

/// The set-up tool's exit code for a service that was removed while some of
/// its data could not be deleted: the window tells it from a failed removal
pub const EXIT_DATA_LEFT: i32 = 27;
