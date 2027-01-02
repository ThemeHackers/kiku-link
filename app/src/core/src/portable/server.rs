//! The IPC server's Unix domain socket (ipc::socket), on every system but
//! Windows. There is no service mode: the socket lets only the user's own
//! programs in, and they may ask everything.

use std::time::Duration;

use tokio::net::UnixListener;

use super::session;
use crate::running::Starting;

/// How long the server waits after it could not take a client (too many open
/// files)
const ACCEPT_RETRY: Duration = Duration::from_millis(500);

/// Serves the clients of the user `owner` on `listener` until the process
/// ends
pub async fn serve(state: impl Into<Starting>, listener: UnixListener, owner: u32) {
    let state = state.into();
    // Without the path: it can hold the user's name
    tracing::info!("IPC: listening on the user's socket");
    loop {
        match ipc::socket::accept(&listener, owner).await {
            Ok(client) => {
                let state = state.clone();
                tokio::spawn(async move {
                    if let Err(e) = session(state, client, None).await {
                        tracing::debug!("IPC: client ended: {e}");
                    }
                });
            }
            Err(e) => {
                tracing::warn!("IPC: a client could not connect: {e}");
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use ipc::socket::SocketFile;
    use ipc::{ClientMessage, Method, PROTOCOL_VERSION, read_frame, write_frame};
    use serde_json::Value;
    use tokio::net::UnixStream;

    use super::*;
    use crate::state::CoreState;

    fn state(config_dir: PathBuf) -> Arc<CoreState> {
        crate::os::install();
        let (tx, _rx) = std::sync::mpsc::channel();
        let options = bluecaster_core::ServiceOptions {
            config_dir,
            hci_tcp: None,
            capture: bt_hci::capture::HciCapture::new(),
            afh: None,
            usb: Default::default(),
        };
        CoreState::new(
            Arc::new(bluecaster_core::Service::new(options, tx)),
            Box::new(|_| {}),
            Box::new(|| {}),
            Box::new(|_| {}),
        )
    }

    /// Serves `state` at `path`; the file is gone once the result is dropped
    fn start(state: &Arc<CoreState>, path: &Path) -> SocketFile {
        let (listener, file) = ipc::socket::bind(path).unwrap();
        tokio::spawn(serve(state.clone(), UnixListener::from_std(listener).unwrap(), file.owner()));
        file
    }

    async fn next(client: &mut UnixStream) -> Value {
        let read = tokio::time::timeout(Duration::from_secs(10), read_frame(client));
        read.await.expect("no message").unwrap().expect("the connection ended")
    }

    /// The next message of `kind`; others are skipped
    async fn next_of(client: &mut UnixStream, kind: &str) -> Value {
        loop {
            let m = next(client).await;
            if m["type"] == kind {
                return m;
            }
        }
    }

    #[test]
    fn a_client_talks_to_the_core_over_the_socket() {
        // In /tmp: macOS' own temporary folder has a long path
        let dir = PathBuf::from(format!("/tmp/bc-core-ipc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("run").join("core-test.sock");
        let state = state(dir.clone());
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let file = start(&state, &path);
            let mut client = ipc::socket::connect(&path).await.unwrap();
            let hello = |protocol| ClientMessage::Hello { protocol, client: "test".into() };
            write_frame(&mut client, &hello(PROTOCOL_VERSION)).await.unwrap();
            assert_eq!(next(&mut client).await["type"], "welcome");
            assert_eq!(next(&mut client).await["type"], "snapshot");

            // Requests: one that is answered, one only Windows can do, one
            // this core does not know
            write_frame(&mut client, &ClientMessage::Request { id: 1, call: Method::StateSnapshot }).await.unwrap();
            let r = next_of(&mut client, "response").await;
            assert_eq!((r["id"].as_u64(), r["error"].is_null()), (Some(1), true), "{r}");
            assert!(r["result"].is_object(), "{r}");
            write_frame(&mut client, &ClientMessage::Request { id: 2, call: Method::AudioInstallVbCable })
                .await
                .unwrap();
            let r = next_of(&mut client, "response").await;
            assert_eq!((r["id"].as_u64(), r["error"]["code"].as_str()), (Some(2), Some("vb_cable.install_failed")));
            let unknown = serde_json::json!({"type": "request", "id": 3, "method": "future.thing", "params": {}});
            write_frame(&mut client, &unknown).await.unwrap();
            let r = next_of(&mut client, "response").await;
            assert_eq!((r["id"].as_u64(), r["error"]["code"].as_str()), (Some(3), Some("ipc.bad_request")));

            // An event of the core
            state.publish(ipc::Event::UiClose);
            loop {
                if next_of(&mut client, "event").await["event"]["kind"] == "ui_close" {
                    break;
                }
            }

            // A client of another protocol version
            let mut old = ipc::socket::connect(&path).await.unwrap();
            write_frame(&mut old, &hello(PROTOCOL_VERSION + 1)).await.unwrap();
            assert_eq!(next(&mut old).await["type"], "reject");

            // A second core of the instance does not take the socket
            assert_eq!(ipc::socket::bind(&path).unwrap_err().kind(), std::io::ErrorKind::AddrInUse);
            write_frame(&mut client, &ClientMessage::Request { id: 4, call: Method::StateSnapshot }).await.unwrap();
            assert_eq!(next_of(&mut client, "response").await["id"], 4);
            drop(file);
            assert!(!path.exists());
        });
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
