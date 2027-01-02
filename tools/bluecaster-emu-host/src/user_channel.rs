//! An adapter of this Linux system, through the kernel's HCI user channel:
//! the driver keeps moving the packets, and the system's Bluetooth service
//! goes without the adapter until this program gives it back.

use std::io;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::Duration;

pub use hci_socket_sys::Error;
use hci_socket_sys::HciSocket;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::{read, retry_on_intr, write};

use crate::transport::{Sink, Source, Transport};

/// The system's Bluetooth service may turn the adapter on again between the
/// two calls that take it: they are tried so often
const ATTEMPTS: u32 = 10;
const PAUSE: Duration = Duration::from_millis(300);
/// The longest packet of HCI, with its type
const LONGEST: usize = 1 + 4 + 0xFFFF;

/// Takes the adapter hci`index`. It goes back to the system when both halves
/// are dropped.
pub fn open(index: u16) -> Result<Transport, Error> {
    let socket = HciSocket::open()?;
    let mut attempt = 1;
    loop {
        // Only an adapter that is off is given away. Other errors: it is off
        // already, or the next call tells
        if let Err(e @ (Error::Permission | Error::Missing)) = socket.bring_down(index) {
            return Err(e);
        }
        match socket.bind_user_channel(index) {
            Ok(()) => break,
            Err(Error::Busy) if attempt < ATTEMPTS => std::thread::sleep(PAUSE),
            Err(e) => return Err(e),
        }
        attempt += 1;
    }
    let (ended, open) = rustix::pipe::pipe().map_err(Error::from)?;
    let socket = Arc::new(socket);
    let sink = UserSink { socket: socket.clone(), _open: open };
    Ok(Transport { sink: Box::new(sink), source: Box::new(UserSource { socket, ended, buffer: vec![0; LONGEST] }) })
}

struct UserSink {
    socket: Arc<HciSocket>,
    /// Closes with this half, which ends the wait of the other one
    _open: OwnedFd,
}

impl Sink for UserSink {
    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        // One packet for each write, never a part of one
        retry_on_intr(|| write(&*self.socket, packet))?;
        Ok(())
    }
}

struct UserSource {
    socket: Arc<HciSocket>,
    ended: OwnedFd,
    buffer: Vec<u8>,
}

impl Source for UserSource {
    fn receive(&mut self) -> io::Result<Vec<u8>> {
        let mut waits = [PollFd::new(&*self.socket, PollFlags::IN), PollFd::new(&self.ended, PollFlags::IN)];
        retry_on_intr(|| poll(&mut waits, None))?;
        if !waits[1].revents().is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        match retry_on_intr(|| read(&*self.socket, &mut self.buffer[..]))? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            length => Ok(self.buffer[..length].to_vec()),
        }
    }
}
