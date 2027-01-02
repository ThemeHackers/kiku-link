//! The hosts of the adapters: programs that connect to an adapter's TCP port,
//! or the Linux system itself. All of them talk H4.

use std::io::Read;
use std::net::TcpListener;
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

/// A new adapter of this Linux system. Returns the system's name for it
#[cfg(target_os = "linux")]
pub fn attach(id: ControllerId, inputs: &Sender<Input>) -> Result<String, String> {
    use std::io::Write;

    const NODE: &str = "/dev/vhci";
    /// The device's own packets: they make the controller, and tell its number
    const OWN: u8 = 0xFF;

    let failed = |e: std::io::Error| format!("{NODE}: {e} (needs root, and the kernel module hci_vhci)");
    let mut node = std::fs::OpenOptions::new().read(true).write(true).open(NODE).map_err(failed)?;
    let writer = node.try_clone().map_err(failed)?;
    node.write_all(&[OWN, 0]).map_err(failed)?;
    let mut answer = [0; 4];
    node.read_exact(&mut answer).map_err(failed)?;
    let [OWN, _, low, high] = answer else { return Err(format!("{NODE}: unexpected answer")) };
    let inputs = inputs.clone();
    std::thread::spawn(move || {
        if inputs.send(Input::HostArrived(id, Outlet::to(writer, || {}))).is_ok() {
            let end = read(node, id, &inputs);
            let _ = inputs.send(Input::HostLeft(id, end));
        }
    });
    Ok(format!("hci{}", u16::from_le_bytes([low, high])))
}

#[cfg(not(target_os = "linux"))]
pub fn attach(_: ControllerId, _: &Sender<Input>) -> Result<String, String> {
    Err("vhci: only Linux can have a virtual adapter of its own".into())
}

/// Passes packets on until the host is gone; why, if it is its fault
fn read(mut stream: impl Read, id: ControllerId, inputs: &Sender<Input>) -> Option<String> {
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
