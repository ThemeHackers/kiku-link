//! The way to a controller. What comes here moves whole H4 packets; the rest
//! of the host does not know what is behind it.
//!
//! [`tcp`] reaches the virtual controllers of `bluecaster-emu`, and
//! [`crate::usbip`] the one BlueCaster shares its adapter through.
//! On Linux, `user_channel.rs` takes an adapter from the system.
//! `bluecaster-emu-peer` has a [`Transport`] for a real adapter on USB. For
//! one on a serial port, [`h4`] would do all but open it.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use crate::hci::length_from_controller;

/// Takes packets for the controller, H4 type first
pub trait Sink: Send {
    fn send(&mut self, packet: &[u8]) -> io::Result<()>;
}

/// Waits for the packets of the controller, H4 type first
pub trait Source: Send {
    fn receive(&mut self) -> io::Result<Vec<u8>>;
}

/// An open way to a controller. The two halves are used on two threads.
pub struct Transport {
    pub sink: Box<dyn Sink>,
    pub source: Box<dyn Source>,
}

/// H4 over any two streams of bytes
pub fn h4(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> Transport {
    Transport { sink: Box::new(H4Sink(writer)), source: Box::new(H4Source { reader, buffer: Vec::new() }) }
}

struct H4Sink<W>(W);

impl<W: Write + Send> Sink for H4Sink<W> {
    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        self.0.write_all(packet)?;
        self.0.flush()
    }
}

struct H4Source<R> {
    reader: R,
    /// The start of a packet that is not complete
    buffer: Vec<u8>,
}

impl<R: Read + Send> Source for H4Source<R> {
    fn receive(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if let Some((&kind, rest)) = self.buffer.split_first() {
                let length = length_from_controller(kind, rest).map_err(io::Error::other)?;
                if let Some(length) = length.filter(|n| *n <= rest.len()) {
                    let after = self.buffer.split_off(1 + length);
                    return Ok(std::mem::replace(&mut self.buffer, after));
                }
            }
            let mut chunk = [0; 4096];
            match self.reader.read(&mut chunk)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => self.buffer.extend_from_slice(&chunk[..n]),
            }
        }
    }
}

/// H4 over TCP, as `bluecaster-emu` serves it
pub fn tcp(address: &str) -> io::Result<Transport> {
    let stream = connect(address, Duration::from_secs(10))?;
    let reader = stream.try_clone()?;
    Ok(h4(reader, Closing(stream)))
}

/// Connects, also to a program that is only starting
pub(crate) fn connect(address: &str, timeout: Duration) -> io::Result<TcpStream> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match TcpStream::connect(address) {
            Ok(stream) => {
                // Small packets must not wait for others
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(e) if std::time::Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Ends the connection with the sink, so that the source stops waiting
struct Closing(TcpStream);

impl Write for Closing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hands out its bytes a few at a time
    struct Drops(Vec<u8>);

    impl Read for Drops {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let n = self.0.len().min(3);
            buffer[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn packets_are_put_together() {
        let event = [4, 0x0E, 4, 1, 3, 12, 0];
        let data = [2, 1, 0x20, 2, 0, 8, 9];
        let mut source = h4(Drops([&event[..], &data, &event].concat()), Vec::new()).source;
        assert_eq!(source.receive().unwrap(), event);
        assert_eq!(source.receive().unwrap(), data);
        assert_eq!(source.receive().unwrap(), event);
        assert_eq!(source.receive().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }
}
