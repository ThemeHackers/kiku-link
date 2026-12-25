//! The core's end of the pipe to the helper: none can be made here, so the
//! other calls are never reached

use std::io;

/// Stands in for the pipe
pub type Server = tokio::io::Empty;

pub fn random_hex(_bytes: usize) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn create_server(_name: &str, _first: bool) -> io::Result<Server> {
    Err(io::ErrorKind::Unsupported.into())
}

pub async fn connected(_server: &Server) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn client_process_id(_server: &Server) -> io::Result<u32> {
    Err(io::ErrorKind::Unsupported.into())
}
