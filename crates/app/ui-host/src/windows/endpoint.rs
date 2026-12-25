//! The one running window on Windows: a named mutex says which process it
//! is, and a Named Pipe of its own takes what later launches ask for.

use std::time::Duration;

use tokio::net::windows::named_pipe::NamedPipeClient;
use tokio::sync::{mpsc, oneshot};
use win_sys::single_instance::SingleInstance;

use super::{FORWARD_TIMEOUT, Launch, take};

/// All pipe instances busy: try again shortly
const ERROR_PIPE_BUSY: i32 = 231;

/// The names of the mutex and the pipe
pub(super) struct Address {
    mutex: String,
    pipe: String,
}

/// The mutex, held
pub(super) type Guard = SingleInstance;
/// The name of the pipe to serve
pub(super) type Server = String;

pub(super) fn address(id: &str) -> std::io::Result<Address> {
    Ok(Address { mutex: format!("{id}-sim"), pipe: pipe_name(id)? })
}

/// None: another process is the running one
pub(super) fn acquire(address: &Address) -> Result<Option<Guard>, String> {
    SingleInstance::acquire(&address.mutex).map_err(|e| e.to_string())
}

pub(super) fn server(_guard: &Guard, address: Address) -> std::io::Result<Server> {
    Ok(address.pipe)
}

/// Worth another try: starting (no pipe yet) or busy
pub(super) fn retry(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(ERROR_PIPE_BUSY)
}

/// The user's own pipe in this session: `\\.\pipe\<id>-sip-<SID>-<session>`
fn pipe_name(id: &str) -> std::io::Result<String> {
    let sid = win_sys::pipe::current_user_sid()?;
    let session = win_sys::pipe::process_session_id(std::process::id())?;
    Ok(format!(r"\\.\pipe\{id}-sip-{sid}-{session}"))
}

/// Serves the pipe until `stopped`
pub(super) async fn listen(
    pipe: Server,
    tx: &mpsc::UnboundedSender<Launch>,
    mut stopped: oneshot::Receiver<()>,
    ready: &std::sync::mpsc::Sender<std::io::Result<()>>,
) {
    let mut server = match win_sys::pipe::create_server(&pipe, true) {
        Ok(s) => {
            let _ = ready.send(Ok(()));
            s
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    loop {
        tokio::select! {
            _ = &mut stopped => return,
            connected = server.connect() => {
                // The next instance first, so that another launch
                // meanwhile finds the pipe
                let next = loop {
                    match win_sys::pipe::create_server(&pipe, false) {
                        Ok(s) => break s,
                        Err(e) => {
                            tracing::warn!("single instance: no next pipe instance ({:?})", e.kind());
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                };
                let client = std::mem::replace(&mut server, next);
                if connected.is_ok() {
                    // A launch that does not finish in time is dropped
                    let _ = tokio::time::timeout(FORWARD_TIMEOUT, take(client, tx)).await;
                }
            }
        }
    }
}

/// Opens the running instance's pipe
pub(super) async fn open(address: &Address) -> std::io::Result<NamedPipeClient> {
    let client = win_sys::pipe_peer::open_client(&address.pipe)?;
    // Windows lets this process bring a window to the front (the
    // user's click started it), not the running one: hand that right
    // over before it shows its window
    {
        use std::os::windows::io::AsHandle;
        if let Ok(server) = win_sys::pipe_peer::server_process(client.as_handle()) {
            win_sys::shell::allow_set_foreground(server.pid);
        }
    }
    Ok(client)
}
