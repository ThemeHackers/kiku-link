//! The user's core on other systems than Windows: it runs while its socket
//! answers. No 2.0.x core exists here, so [`Cores`] makes no difference.

use std::io::{self, ErrorKind};

use tokio::net::UnixStream;

use super::{Cores, REQUEST_TIMEOUT};

/// This user's core of this instance runs. An error that does not tell
/// counts as running: the core is then never reported as gone while it may
/// still have the adapter.
pub(crate) fn core_running(cores: Cores) -> bool {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return true };
    match rt.block_on(async { tokio::time::timeout(REQUEST_TIMEOUT, connect(cores)).await }) {
        Ok(Err(e)) => !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused),
        Ok(Ok(_)) | Err(_) => true,
    }
}

pub(crate) async fn connect(_cores: Cores) -> io::Result<UnixStream> {
    ipc::socket::connect(&crate::headless::socket_path()).await
}
