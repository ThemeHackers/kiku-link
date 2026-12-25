//! The one running window on every system but Windows: the process that
//! listens on the window's socket. Later launches connect to it.

use std::io::ErrorKind;
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::PathBuf;
use std::time::Duration;

use ipc::socket::SocketFile;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

use super::{FORWARD_TIMEOUT, IDENTIFIER, Launch, take};
use crate::logging::paths;

/// The window's socket
pub(super) type Address = PathBuf;

/// The socket, listened on. The fields drop in this order: the file goes
/// while the socket still answers, so it is never the next process' file.
pub(super) struct Guard {
    file: SocketFile,
    listener: StdUnixListener,
}

/// The listener for the thread that serves it, and the user it serves
pub(super) type Server = (StdUnixListener, u32);

/// The socket beside the core's. A socket's path must be short, so the name
/// has the identifier only when it is not the app's own.
pub(super) fn address(id: &str) -> std::io::Result<Address> {
    let name = if id == IDENTIFIER { "ui.sock".into() } else { format!("ui-{id}.sock") };
    Ok(ipc::socket::path(&paths::user_config_dir(), "").with_file_name(name))
}

/// None: another process is the running one
pub(super) fn acquire(address: &Address) -> std::io::Result<Option<Guard>> {
    match ipc::socket::bind(address) {
        Ok((listener, file)) => Ok(Some(Guard { file, listener })),
        Err(e) if e.kind() == ErrorKind::AddrInUse => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn server(guard: &Guard, _address: Address) -> std::io::Result<Server> {
    Ok((guard.listener.try_clone()?, guard.file.owner()))
}

/// Worth another try: the running instance just went away
pub(super) fn retry(e: &std::io::Error) -> bool {
    use ErrorKind::{BrokenPipe, ConnectionRefused, ConnectionReset, NotFound, UnexpectedEof};
    matches!(e.kind(), NotFound | ConnectionRefused | ConnectionReset | BrokenPipe | UnexpectedEof)
}

/// Serves the socket until `stopped`
pub(super) async fn listen(
    (listener, owner): Server,
    tx: &mpsc::UnboundedSender<Launch>,
    mut stopped: oneshot::Receiver<()>,
    ready: &std::sync::mpsc::Sender<std::io::Result<()>>,
) {
    let listener = match UnixListener::from_std(listener) {
        Ok(l) => {
            let _ = ready.send(Ok(()));
            l
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    loop {
        tokio::select! {
            _ = &mut stopped => return,
            client = ipc::socket::accept(&listener, owner) => match client {
                // A launch that does not finish in time is dropped
                Ok(client) => {
                    let _ = tokio::time::timeout(FORWARD_TIMEOUT, take(client, tx)).await;
                }
                Err(e) => {
                    tracing::warn!("single instance: no connection taken ({:?})", e.kind());
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }
}

/// Connects to the running instance's socket
pub(super) async fn open(address: &Address) -> std::io::Result<UnixStream> {
    ipc::socket::connect(address).await
}
