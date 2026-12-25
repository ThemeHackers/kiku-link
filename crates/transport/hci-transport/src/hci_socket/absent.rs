//! Systems without such sockets: nothing opens

use std::io;

use super::{HciSocket, Helper, OpenFailure, Opener};

/// None is needed: nothing opens
pub fn helper() -> Helper {
    Helper::Missing
}

pub struct SystemOpener;

/// There is none
pub enum NoSocket {}

impl Opener for SystemOpener {
    type Socket = NoSocket;

    fn open(&mut self, _controller: &str) -> Result<NoSocket, OpenFailure> {
        Err(OpenFailure::NotSupported)
    }
}

impl HciSocket for NoSocket {
    fn write(&self, _packet: &[u8]) -> io::Result<usize> {
        match *self {}
    }

    fn read(&self, _buffer: &mut [u8]) -> io::Result<Option<usize>> {
        match *self {}
    }

    fn stop(&self) {
        match *self {}
    }
}
