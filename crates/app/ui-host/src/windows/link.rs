//! The way to the core on Windows: the service's pipe when a core runs as a
//! service (checked first: [`open_service`]), else the user's Named Pipe. A
//! core that does not run is started.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::net::windows::named_pipe::NamedPipeClient;

use super::{Host, Status};
use crate::APP_VERSION;
use crate::service::Route;

/// The connection to the core
pub(super) type Stream = NamedPipeClient;
/// The name of the user's pipe
pub(super) type Address = String;

/// All pipe instances busy: try again shortly
const ERROR_PIPE_BUSY: i32 = 231;
/// How long the core may take to create its pipe after we started it
const CORE_START_WAIT: Duration = Duration::from_secs(8);
/// Starting the core again after it did not come up
const CORE_RESPAWN_INTERVAL: Duration = Duration::from_secs(30);
/// Reading the service add-on's state again while it is stopped or needs
/// an update
const SERVICE_RECHECK: Duration = Duration::from_secs(2);

/// The user's pipe; Err: why it has no name
pub(super) fn address() -> Result<Address, String> {
    win_sys::pipe::current_user_sid().map(|sid| ipc::pipe_name(&sid)).map_err(|e| format!("user SID: {e}"))
}

/// Opens the pipe, starting the core when it does not exist. Only the new
/// name: a 2.0.x core that still runs (only the old name) is not connected
/// to; the core started here asks it to exit and takes over (resident.rs).
pub(super) async fn connect(host: &Host, name: &Address) -> Stream {
    let mut spawned: Option<Instant> = None;
    // The last start failed (its reason is the status already)
    let mut spawn_failed = false;
    loop {
        // The service add-on decides which core serves the window. Read
        // again each round: an update, a start or a removal shows at once.
        match crate::service::current() {
            Route::NotAdded => {}
            Route::Running { .. } => {
                match open_service() {
                    Service::Pipe(pipe) => {
                        host.service.store(true, Ordering::Release);
                        return pipe;
                    }
                    // Starting: its pipe comes shortly. Never a core of
                    // our own beside the service.
                    Service::None | Service::Busy => tokio::time::sleep(Duration::from_millis(200)).await,
                    Service::Untrusted(reason) => {
                        host.set_status(Status::ServiceUntrusted { reason });
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                }
                continue;
            }
            Route::Stopped { .. } => {
                host.set_status(Status::ServiceStopped);
                tokio::time::sleep(SERVICE_RECHECK).await;
                continue;
            }
            Route::NeedsUpdate { version } => {
                host.set_status(Status::ServiceNeedsUpdate { version, app: APP_VERSION.into() });
                tokio::time::sleep(SERVICE_RECHECK).await;
                continue;
            }
            Route::AppOlder { version } => {
                host.set_status(Status::ServiceNewer { version, app: APP_VERSION.into() });
                tokio::time::sleep(SERVICE_RECHECK).await;
                continue;
            }
        }
        match open_service() {
            Service::Pipe(pipe) => {
                host.service.store(true, Ordering::Release);
                return pipe;
            }
            Service::None => {}
            Service::Busy => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            Service::Untrusted(reason) => {
                // Someone else serves the service's name: not trusted, and
                // no core of our own started beside the service
                host.set_status(Status::ServiceUntrusted { reason });
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }
        }
        match win_sys::pipe_peer::open_client(name) {
            Ok(pipe) => {
                // The per-user name is derivable from this user's SID,
                // so whoever serves it must prove to be this user's own
                // core beside this program before anything is sent to
                // it (a squatter would receive every request)
                match check_user_server(&pipe) {
                    Ok(()) => {
                        host.service.store(false, Ordering::Release);
                        return pipe;
                    }
                    Err(reason) => {
                        tracing::warn!("IPC: per-user pipe not trusted: {reason}");
                        host.set_status(Status::Rejected { reason });
                        tokio::time::sleep(Duration::from_secs(10)).await;
                        continue;
                    }
                }
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && host.updating() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let due = spawned.is_none_or(|t| t.elapsed() >= CORE_RESPAWN_INTERVAL);
                if due {
                    spawned = Some(Instant::now());
                    spawn_failed = match spawn_core() {
                        Ok(()) => false,
                        Err(detail) => {
                            // Keep looking: the user may start it by hand
                            host.set_status(Status::CoreMissing { detail });
                            true
                        }
                    };
                } else if !spawn_failed && spawned.is_some_and(|t| t.elapsed() >= CORE_START_WAIT) {
                    host.set_status(Status::CoreMissing { detail: "kikulink-core.exe did not open its pipe".into() });
                }
            }
            Err(_) => {}
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The service's pipe (a core running as a service), once its server is
/// the service folder's core (a test instance: the core beside this
/// program) and, for the real service, runs in
/// session 0 and is the process the service control manager runs as the
/// installed service (service_trust::service_server_trusted).
///
/// A user cannot read a SYSTEM process's token. What the user can read
/// instead: the server's session (0, where no program the user starts
/// runs), its program, and the manager's record of the service (its
/// configured program and its process id), through read-only queries.
fn open_service() -> Service {
    let pipe = match win_sys::pipe_peer::open_client(&ipc::service_pipe_name()) {
        Ok(p) => p,
        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => return Service::Busy,
        Err(_) => return Service::None,
    };
    // The real service runs the service folder's copy of the core; only a
    // test instance's runs beside this program
    let beside = match std::env::current_exe() {
        Ok(exe) => exe.with_file_name(service_trust::CORE_EXE),
        Err(e) => return Service::Untrusted(e.to_string()),
    };
    match check_server(&pipe, &beside) {
        Ok(()) => Service::Pipe(pipe),
        Err(why) => Service::Untrusted(why),
    }
}

enum Service {
    /// No core runs as a service
    None,
    Busy,
    Pipe(NamedPipeClient),
    /// Another program serves the name: why
    Untrusted(String),
}

/// Whether the process serving `pipe` is the service's core (a test
/// instance: `beside`), checked the one way every client checks it
fn check_server(pipe: &NamedPipeClient, beside: &std::path::Path) -> Result<(), String> {
    use std::os::windows::io::AsHandle;
    service_trust::check_service_pipe(pipe.as_handle(), beside)
}

/// Whether the process serving the per-user `pipe` is this user's own
/// core beside this program (service_trust::user_server_trusted)
fn check_user_server(pipe: &NamedPipeClient) -> Result<(), String> {
    use std::os::windows::io::AsHandle;
    let server = win_sys::pipe_peer::server_process(pipe.as_handle()).map_err(|e| e.to_string())?;
    let own_sid = win_sys::pipe::current_user_sid().map_err(|e| e.to_string())?;
    let own_session = win_sys::pipe::process_session_id(std::process::id()).map_err(|e| e.to_string())?;
    let beside = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(service_trust::CORE_EXE);
    service_trust::user_server_trusted(&server, &own_sid, own_session, &beside).map_err(|e| e.to_string())
}

/// Starts `kikulink-core.exe --background` from kikulink.exe's folder (the
/// installer puts it there)
fn spawn_core() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // The core outlives the UI: no console, not in our process group (a
    // Ctrl+C in a developer's terminal must not reach it)
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let core = exe.with_file_name("kikulink-core.exe");
    if !core.is_file() {
        return Err(format!("{} not found", core.display()));
    }
    std::process::Command::new(&core)
        .arg("--background")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", core.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service's pipe is trusted only when the service folder's core
    /// serves it as the service: here the test program serves a pipe of its
    /// own, beside itself, in this session, and is not trusted (the cases of
    /// the check itself are service-trust's tests)
    #[test]
    fn the_service_pipe_is_checked_before_it_is_trusted() {
        if !ipc::instance_suffix().is_empty() {
            return;
        }
        let name = format!(r"\\.\pipe\kikulink-test-ui-host-check-{}", std::process::id());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let _server = win_sys::pipe_peer::create_service_server(&name, true).unwrap();
            let pipe = win_sys::pipe_peer::open_client(&name).unwrap();
            let me = std::env::current_exe().unwrap();
            assert!(check_server(&pipe, &me).is_err());
        });
    }
}
