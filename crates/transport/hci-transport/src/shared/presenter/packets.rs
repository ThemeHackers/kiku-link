//! The emulator's way for a system without USB: whole H4 packets over a
//! loopback connection, one stand-in at a time. It takes the place of Linux'
//! `/dev/vhci` ([`super::linux`]) on every OS: the radio sees no difference.
//! Unlike the USB/IP device, it carries voice data.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use super::super::usbip::{PacketLink, ToRadio, Urb};
use crate::reassembly::packet_length;

/// How often `stop` is looked at
const POLL: Duration = Duration::from_millis(50);

/// The length of the first packet in `data`, its type included, once enough
/// of it is there
fn whole(data: &[u8]) -> io::Result<Option<usize>> {
    let Some((&kind, rest)) = data.split_first() else { return Ok(None) };
    let length = match kind {
        1 => (rest.len() >= 3).then(|| 3 + usize::from(rest[2])),
        2 | 3 | 5 => packet_length(kind, rest),
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    Ok(length.map(|n| 1 + n).filter(|n| *n <= data.len()))
}

/// Serves stand-ins until `stop`
pub(super) fn serve(listener: &TcpListener, radio: &Sender<ToRadio>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let ended = connection(stream, radio, stop);
                tracing::debug!(target: "shared_radio", "the stand-in's connection ended: {ended:?}");
                if radio.send(ToRadio::Detached).is_err() {
                    return;
                }
            }
            Err(_) => thread::sleep(POLL),
        }
    }
}

fn connection(mut stream: TcpStream, radio: &Sender<ToRadio>, stop: &AtomicBool) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(POLL))?;
    let gone = |_| io::Error::from(ErrorKind::BrokenPipe);
    radio.send(ToRadio::Taken(Box::new(Link(stream.try_clone()?)))).map_err(gone)?;
    let (mut data, mut chunk) = (Vec::new(), [0; 4096]);
    while !stop.load(Ordering::Acquire) {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => data.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
        while let Some(n) = whole(&data)? {
            let rest = data.split_off(n);
            let packet = std::mem::replace(&mut data, rest);
            radio.send(ToRadio::Urb(Urb::whole(&packet))).map_err(gone)?;
        }
    }
    Ok(())
}

/// The radio's end: the stand-in sees the controller gone once it is dropped
struct Link(TcpStream);

impl PacketLink for Link {
    fn send(&mut self, h4: &[u8]) -> io::Result<()> {
        self.0.write_all(h4)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_told_apart() {
        let packets: [&[u8]; 4] =
            [&[1, 3, 12, 0], &[2, 1, 0x20, 2, 0, 8, 9], &[3, 1, 0, 3, 7, 8, 9], &[5, 1, 0, 1, 0, 9]];
        for p in packets {
            let more = [p, &[1]].concat();
            assert_eq!(whole(&more).unwrap(), Some(p.len()));
            for cut in 0..p.len() {
                assert_eq!(whole(&p[..cut]).unwrap(), None, "{p:?} {cut}");
            }
        }
        // An event comes only from a controller
        assert!(whole(&[4, 1, 1, 0]).is_err());
    }
}
