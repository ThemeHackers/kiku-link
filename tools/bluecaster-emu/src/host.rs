//! One adapter's TCP port: a host stack connects and talks H4.

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Sender;

use bt_virtual_controller::{ControllerId, packet_end};

use crate::emulator::Input;
use crate::outlet::Outlet;

/// Serves one host after another. A second one waits until the first is
/// gone, so its first packets never mix with the end of the other's.
pub fn serve(listener: &TcpListener, id: ControllerId, inputs: &Sender<Input>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        // Small packets must not wait for Nagle
        let writer = stream.set_nodelay(true).and_then(|()| stream.try_clone());
        let Ok(writer) = writer else { continue };
        if inputs.send(Input::HostArrived(id, Outlet::new(writer))).is_err() {
            return;
        }
        let end = read(stream, id, inputs);
        if inputs.send(Input::HostLeft(id, end)).is_err() {
            return;
        }
    }
}

/// Passes packets on until the host is gone; why, if it is its fault
fn read(mut stream: TcpStream, id: ControllerId, inputs: &Sender<Input>) -> Option<String> {
    let mut buffer = Vec::with_capacity(8192);
    let mut chunk = [0; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
        let mut rest = buffer.as_slice();
        loop {
            match packet_end(rest) {
                Ok(Some(end)) => {
                    let (packet, after) = rest.split_at(end);
                    if inputs.send(Input::FromHost(id, packet.to_vec())).is_err() {
                        return None;
                    }
                    rest = after;
                }
                Ok(None) => break,
                Err(e) => return Some(e.to_string()),
            }
        }
        let used = buffer.len() - rest.len();
        buffer.drain(..used);
    }
}
