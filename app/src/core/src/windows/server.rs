//! The IPC server's Named Pipes: the user's own, and the same server under
//! the pipe's 2.0.x name too (third-party clients written for A2DPWB; see
//! ipc::old_pipe_name).
//!
//! Service mode ([`serve_service`]): one pipe for every user, no 2.0.x
//! name, and every client is identified from the pipe (win_sys::pipe_peer).

#[cfg(test)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::net::windows::named_pipe::NamedPipeServer;

use super::{Admission, Identify, session};
use crate::running::Starting;

/// While the old name cannot be had (a 2.0.x core that did not exit owns
/// it): tries again this often
const OLD_NAME_RETRY: Duration = Duration::from_secs(5);

/// Live IPC connections cap (the UI, the island, the tray and a helper fit
/// easily); prevents a rogue client from exhausting pipe sessions.
const MAX_CONNECTIONS: usize = 16;

/// Accepts connections on `name` and `old_name` (same DACL, protocol and
/// handler) until the process ends. Err if another core of this user owns
/// `name`; the old name is served once it is free.
pub async fn serve(state: impl Into<Starting>, name: String, old_name: String) -> std::io::Result<()> {
    let state = state.into();
    let server = win_sys::pipe::create_server(&name, true)?;
    tracing::info!("IPC: listening on {name}");
    tokio::spawn(serve_old(state.clone(), old_name));
    accept(state, &name, server).await
}

/// The 2.0.x name: not served while a 2.0.x core still owns it, tried again
/// until it is free; a failure there does not end the core
async fn serve_old(state: Starting, name: String) {
    let mut told = false;
    loop {
        match win_sys::pipe::create_server(&name, true) {
            Ok(server) => {
                tracing::info!("IPC: listening on {name} too (the 2.0.x name)");
                told = false;
                if let Err(e) = accept(state.clone(), &name, server).await {
                    tracing::warn!("IPC: {name}: {e}");
                }
            }
            Err(e) if !told => {
                tracing::warn!("IPC: cannot serve {name} (a 2.0.x core may still run): {e}");
                told = true;
            }
            Err(_) => {}
        }
        tokio::time::sleep(OLD_NAME_RETRY).await;
    }
}

/// Service mode: accepts connections on the service pipe `name`
/// (ipc::service_pipe_name) until the process ends; Err if another
/// process owns the name
pub async fn serve_service(state: impl Into<Starting>, name: String) -> std::io::Result<()> {
    let state = state.into();
    let server = win_sys::pipe_peer::create_service_server(&name, true)?;
    tracing::info!("IPC: listening on the service pipe");
    accept_with(state, &name, server, true).await
}

async fn accept(state: Starting, name: &str, server: NamedPipeServer) -> std::io::Result<()> {
    accept_with(state, name, server, false).await
}

/// The next pipe instance, retrying a transient failure instead of
/// ending the server (a client that connects and vanishes must not
/// take the core down with it)
async fn next_instance(name: &str, service: bool) -> NamedPipeServer {
    loop {
        let made = if service {
            win_sys::pipe_peer::create_service_server(name, false)
        } else {
            win_sys::pipe::create_server(name, false)
        };
        match made {
            Ok(s) => return s,
            Err(e) => {
                tracing::warn!("IPC: next pipe instance failed ({e}); retrying");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

async fn accept_with(state: Starting, name: &str, mut server: NamedPipeServer, service: bool) -> std::io::Result<()> {
    loop {
        if let Err(e) = server.connect().await {
            tracing::warn!("IPC: connect failed ({e}); waiting for the next client");
            server = next_instance(name, service).await;
            continue;
        }
        let client = server;
        server = next_instance(name, service).await;
        if live.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            live.fetch_sub(1, Ordering::SeqCst);
            tracing::warn!("IPC: too many connections; dropping one");
            continue;
        }
        let state = state.clone();
        let live = live.clone();
        tokio::spawn(async move {
            if let Err(e) = session(state, client, service.then_some(admission as Identify<_>)).await {
                tracing::debug!("IPC: client ended: {e}");
            }
            live.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Tests: the identity the server sees instead of the pipe's (an
/// elevated client without a UAC prompt). Not in a release build.
#[cfg(test)]
pub(crate) static TEST_IDENTITY: Mutex<Option<win_sys::pipe_peer::ClientIdentity>> = Mutex::new(None);

/// The client on `pipe`, from its token and process
fn identify(pipe: &NamedPipeServer) -> std::io::Result<win_sys::pipe_peer::ClientIdentity> {
    #[cfg(test)]
    if let Some(id) = TEST_IDENTITY.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Ok(id);
    }
    use std::os::windows::io::AsHandle;
    win_sys::pipe_peer::client_identity(pipe.as_handle())
}

/// [`Identify`] for a pipe: its client's token and process
fn admission(pipe: &NamedPipeServer) -> Admission {
    let id = identify(pipe);
    Box::new(move |ticket| service_caller(id, ticket))
}

/// Service mode: the rules' view of the client, or why it may not connect
fn service_caller(
    id: std::io::Result<win_sys::pipe_peer::ClientIdentity>,
    ticket: Option<&str>,
) -> Result<crate::rules::Caller, &'static str> {
    let id = id.map_err(|_| "the client is not known")?;
    let programs = crate::rules::own_elevated_programs();
    let caller = crate::rules::Caller::of(&id, &programs, ticket);
    if id.session_id == 0 && !caller.elevated {
        return Err("not an interactive session");
    }
    Ok(caller)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ipc::{ClientMessage, Method, PROTOCOL_VERSION, read_frame, write_frame};

    use super::*;
    use crate::state::CoreState;

    /// The core answers under both names (test names, not the user's pipe)
    #[test]
    fn serves_the_new_and_the_old_name() {
        crate::os::install();
        use tokio::net::windows::named_pipe::ClientOptions;
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("kikulink-server-names-{pid}"));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state = CoreState::new(
            Arc::new(kikulink_core::Service::new(options, tx)),
            Box::new(|_| {}),
            Box::new(|| {}),
            Box::new(|_| {}),
        );
        let name = format!(r"\\.\pipe\kikulink-test-server-{pid}");
        let old_name = format!(r"\\.\pipe\a2dpwb-test-server-{pid}");
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            tokio::spawn(serve(state, name.clone(), old_name.clone()));
            for n in [&name, &old_name] {
                let started = std::time::Instant::now();
                let pipe = loop {
                    match ClientOptions::new().open(n) {
                        Ok(p) => break p,
                        Err(e) if started.elapsed() > Duration::from_secs(5) => panic!("{n}: {e}"),
                        Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                    }
                };
                let (mut rd, mut wr) = tokio::io::split(pipe);
                let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
                write_frame(&mut wr, &hello).await.unwrap();
                let welcome: serde_json::Value = read_frame(&mut rd).await.unwrap().unwrap();
                assert_eq!(welcome["type"], "welcome", "{n}: {welcome}");
            }
            // A second core cannot have the new name
            assert!(win_sys::pipe::create_server(&name, true).is_err());
        });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Service mode through a real pipe, with the identity the test seam
    /// gives: a normal client is refused hid.code, an elevated one of our
    /// program gets past the rules (developer mode is off: developer.off),
    /// a client in session 0 that is not elevated may not connect
    #[test]
    fn service_mode_checks_each_client() {
        crate::os::install();
        use tokio::net::windows::named_pipe::ClientOptions;
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("kikulink-server-service-{pid}"));
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = kikulink_core::ServiceOptions {
            config_dir: dir.clone(),
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        let state = CoreState::new(
            Arc::new(kikulink_core::Service::new(options, tx)),
            Box::new(|_| {}),
            Box::new(|| {}),
            Box::new(|_| {}),
        );
        let name = format!(r"\\.\pipe\kikulink-test-service-rules-{pid}");
        let identity = |elevated: bool, session_id: u32| win_sys::pipe_peer::ClientIdentity {
            pid,
            session_id,
            user_sid: "S-1-5-21-1".into(),
            elevated,
            integrity: win_sys::pipe_peer::INTEGRITY_HIGH,
            image: std::env::current_exe().ok(),
        };
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            tokio::spawn(serve_service(state, name.clone()));
            // One request on a new connection: the response's error code, or
            // the reject
            let ask = |id: win_sys::pipe_peer::ClientIdentity, call: Method| {
                let name = name.clone();
                async move {
                    *TEST_IDENTITY.lock().unwrap() = Some(id);
                    let started = std::time::Instant::now();
                    let pipe = loop {
                        match ClientOptions::new().open(&name) {
                            Ok(p) => break p,
                            Err(e) if started.elapsed() > Duration::from_secs(5) => panic!("{e}"),
                            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                        }
                    };
                    let (mut rd, mut wr) = tokio::io::split(pipe);
                    let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "test".into() };
                    write_frame(&mut wr, &hello).await.unwrap();
                    // A refused client may find the pipe already closed
                    // here; the reject is still there to read
                    let _ = write_frame(&mut wr, &ClientMessage::Request { id: 1, call }).await;
                    loop {
                        let m: serde_json::Value = read_frame(&mut rd).await.unwrap().unwrap();
                        match m["type"].as_str() {
                            Some("reject") => return "reject".to_string(),
                            Some("response") => {
                                return m["error"]["code"].as_str().unwrap_or("ok").to_string();
                            }
                            _ => {}
                        }
                    }
                }
            };
            // hid.enable needs an administrator (hid.code is open)
            let enable = || Method::HidEnable { code: "1".into(), other_input_at_hand: true, risk_understood: true };
            assert_eq!(ask(identity(false, 1), enable()).await, ipc::access::NEEDS_ADMIN);
            assert_ne!(ask(identity(true, 1), enable()).await, ipc::access::NEEDS_ADMIN);
            assert_eq!(ask(identity(false, 1), Method::HidCode).await, "developer.off");
            assert_eq!(ask(identity(false, 1), Method::HidStatus).await, "ok");
            assert_eq!(ask(identity(true, 1), Method::AppQuit).await, ipc::access::NOT_IN_SERVICE);
            assert_eq!(ask(identity(false, 0), Method::HidStatus).await, "reject");
            // Another program's elevated process is a normal client
            let other =
                win_sys::pipe_peer::ClientIdentity { image: Some("C:\\x\\cmd.exe".into()), ..identity(true, 1) };
            assert_eq!(ask(other, enable()).await, ipc::access::NEEDS_ADMIN);
        });
        *TEST_IDENTITY.lock().unwrap() = None;
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
