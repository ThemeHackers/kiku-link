use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{Sender, channel};

/// Writes to one TCP client on a thread of its own, so that a client that
/// does not read never holds up the others
pub struct Outlet {
    queue: Sender<Vec<u8>>,
}

impl Outlet {
    /// The connection is closed once the outlet is dropped and everything is
    /// written
    pub fn new(mut stream: TcpStream) -> Outlet {
        let (queue, packets) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for packet in packets {
                if stream.write_all(&packet).is_err() {
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
        });
        Outlet { queue }
    }

    /// Nothing happens if the client is gone: its reader tells
    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.queue.send(bytes);
    }
}
