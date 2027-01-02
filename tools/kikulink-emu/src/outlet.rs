use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{Sender, channel};

/// Writes to one host or control client on a thread of its own, so that a client that
/// does not read never holds up the others
pub struct Outlet {
    queue: Sender<Vec<u8>>,
}

impl Outlet {
    /// The connection is closed once the outlet is dropped and everything is
    /// written
    pub fn new(stream: TcpStream) -> Outlet {
        let end = stream.try_clone();
        Outlet::to(stream, move || {
            if let Ok(end) = end {
                let _ = end.shutdown(Shutdown::Both);
            }
        })
    }

    /// `end` is called once nothing more is written
    pub fn to(mut stream: impl Write + Send + 'static, end: impl FnOnce() + Send + 'static) -> Outlet {
        let (queue, packets) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for packet in packets {
                if stream.write_all(&packet).is_err() {
                    break;
                }
            }
            end();
        });
        Outlet { queue }
    }

    /// Nothing happens if the client is gone: its reader tells
    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.queue.send(bytes);
    }
}
