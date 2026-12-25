//! The core's end of the pipe to the helper (win_sys::pipe)

use std::io;
use std::os::windows::io::AsHandle;

use tokio::net::windows::named_pipe::NamedPipeServer;
pub use win_sys::pipe::create_server;
pub use win_sys::pipe_peer::random_hex;

/// Waits until a client connects
pub async fn connected(server: &NamedPipeServer) -> io::Result<()> {
    server.connect().await
}

/// The process at the other end, as Windows says
pub fn client_process_id(server: &NamedPipeServer) -> io::Result<u32> {
    win_sys::pipe::client_process_id(server.as_handle())
}
