//! Tells of USB devices that come and go, and of Bluetooth controllers the
//! system's driver has ready: the kernel sends a message for each to whoever
//! listens (netlink), and so does udev once it has set a device's
//! permissions. Both are heard: a system without udev has the kernel's only.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;

use os_api::adapters::{AdapterCallback, AdapterEvent, AdapterWatch};
use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use rustix::io::Errno;
use rustix::net::netlink::{KOBJECT_UEVENT, SocketAddrNetlink};
use rustix::net::{AddressFamily, RecvFlags, SocketFlags, SocketType, bind, recv, socket_with};

use crate::linux_hci;
use crate::linux_usb::instance_id;

/// The senders heard: 1 is the kernel, 2 is udev
const GROUPS: u32 = 1 | 2;
/// The kernel's messages have at most 2 KiB, udev's may add to them
const READ_BUFFER: usize = 16 * 1024;
/// Starts udev's messages, whose header ends where it says
const UDEV: &[u8] = b"libudev\0";

/// What a message tells of
#[derive(Debug, PartialEq, Eq)]
enum Told {
    Usb {
        arrived: bool,
        instance_id: String,
    },
    /// The controller of that name ("hci0") is there, or its wireless
    /// switch was turned on. That one left is told of by its USB device.
    Controller(String),
}

/// The `KEY=value` parts of a message
fn properties(message: &[u8]) -> Option<&[u8]> {
    if !message.starts_with(UDEV) {
        return Some(message);
    }
    let number = |at: usize| Some(u32::from_ne_bytes(message.get(at..at + 4)?.try_into().ok()?) as usize);
    let start = number(16)?;
    message.get(start..start.checked_add(number(20)?)?)
}

/// None: a message on something else, or one not understood
fn parse(message: &[u8]) -> Option<Told> {
    let properties = properties(message)?;
    let value = |key: &str| {
        let of_key = |part: &[u8]| part.strip_prefix(key.as_bytes())?.strip_prefix(b"=").map(<[u8]>::to_vec);
        String::from_utf8(properties.split(|b| *b == 0).find_map(of_key)?).ok()
    };
    let (action, path) = (value("ACTION")?, value("DEVPATH")?);
    let name = path.rsplit('/').next()?;
    match value("SUBSYSTEM")?.as_str() {
        "usb" if value("DEVTYPE").as_deref() == Some("usb_device") => {
            let arrived = match action.as_str() {
                "add" => true,
                "remove" => false,
                _ => return None,
            };
            // "bda/8771/200"
            let product = value("PRODUCT")?;
            let mut ids = product.split('/').map(|n| u16::from_str_radix(n, 16).ok());
            Some(Told::Usb { arrived, instance_id: instance_id((ids.next()??, ids.next()??), name) })
        }
        "bluetooth" if action == "add" && linux_hci::is_controller(name) => Some(Told::Controller(name.to_owned())),
        "rfkill" if action == "change" && value("RFKILL_STATE").as_deref() == Some("1") => {
            value("RFKILL_NAME").filter(|n| linux_hci::is_controller(n)).map(Told::Controller)
        }
        _ => None,
    }
}

fn event(told: Told) -> Option<AdapterEvent> {
    match told {
        Told::Usb { arrived, instance_id } => {
            Some(AdapterEvent { arrived, bound: false, system_driver: false, instance_id })
        }
        Told::Controller(id) => {
            let present = linux_hci::controllers(Path::new(linux_hci::CONTROLLERS), Path::new(linux_hci::SWITCHES));
            let instance_id = present.iter().find(|c| c.id == id)?.instance_id();
            Some(AdapterEvent { arrived: true, bound: false, system_driver: true, instance_id })
        }
    }
}

/// Reads until `stop` is written to, or the socket fails
fn run(socket: &OwnedFd, stop: &OwnedFd, callback: &AdapterCallback) -> io::Result<()> {
    let mut buffer = vec![0u8; READ_BUFFER];
    loop {
        let mut fds = [
            PollFd::from_borrowed_fd(stop.as_fd(), PollFlags::IN),
            PollFd::from_borrowed_fd(socket.as_fd(), PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Err(Errno::INTR) => continue,
            r => r?,
        };
        if !fds[0].revents().is_empty() {
            return Ok(());
        }
        match recv(socket, &mut buffer[..], RecvFlags::DONTWAIT) {
            Ok((n, _)) => {
                if let Some(event) = buffer.get(..n).and_then(parse).and_then(event) {
                    callback(event);
                }
            }
            // NOBUFS: some were lost, the next ones come
            Err(Errno::AGAIN | Errno::INTR | Errno::NOBUFS) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Until it is dropped
pub(crate) struct Watch {
    stop: Arc<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl AdapterWatch for Watch {}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = rustix::io::write(&*self.stop, &1u64.to_ne_bytes());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn watch(callback: AdapterCallback) -> io::Result<Watch> {
    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        Some(KOBJECT_UEVENT),
    )?;
    bind(&socket, &SocketAddrNetlink::new(0, GROUPS))?;
    let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
    let its_stop = stop.clone();
    let thread = std::thread::Builder::new().name("usb-events".into()).spawn(move || {
        if let Err(e) = run(&socket, &its_stop, &callback) {
            tracing::warn!("no more messages on USB devices: {e}");
        }
    })?;
    Ok(Watch { stop, thread: Some(thread) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel(parts: &[&str]) -> Vec<u8> {
        let mut m = b"add@/devices/x\0".to_vec();
        for p in parts {
            m.extend_from_slice(p.as_bytes());
            m.push(0);
        }
        m
    }

    fn usb(told: &str, arrived: bool) -> Option<Told> {
        Some(Told::Usb { arrived, instance_id: told.into() })
    }

    #[test]
    fn devices_and_controllers_are_understood() {
        let device = |action: &str| {
            kernel(&[
                action,
                "DEVPATH=/devices/pci0000:00/usb1/1-4/1-4.2",
                "SUBSYSTEM=usb",
                "DEVTYPE=usb_device",
                "PRODUCT=bda/8771/200",
            ])
        };
        let id = r"USB\VID_0BDA&PID_8771\1-4.2";
        assert_eq!(parse(&device("ACTION=add")), usb(id, true));
        assert_eq!(parse(&device("ACTION=remove")), usb(id, false));
        assert_eq!(parse(&device("ACTION=bind")), None);

        let hci = |action: &str, name: &str| {
            kernel(&[action, &format!("DEVPATH=/devices/usb1/1-4/1-4:1.0/bluetooth/{name}"), "SUBSYSTEM=bluetooth"])
        };
        assert_eq!(parse(&hci("ACTION=add", "hci3")), Some(Told::Controller("hci3".into())));
        assert_eq!(parse(&hci("ACTION=add", "hci3:12")), None, "a connection");
        assert_eq!(parse(&hci("ACTION=remove", "hci3")), None);

        let switch = |state: &str| {
            kernel(&["ACTION=change", "DEVPATH=/x/rfkill4", "SUBSYSTEM=rfkill", "RFKILL_NAME=hci0", state])
        };
        assert_eq!(parse(&switch("RFKILL_STATE=1")), Some(Told::Controller("hci0".into())));
        assert_eq!(parse(&switch("RFKILL_STATE=0")), None);
    }

    #[test]
    fn udevs_messages_have_a_header() {
        let body = kernel(&["ACTION=add", "DEVPATH=/d/1-1", "SUBSYSTEM=usb", "DEVTYPE=usb_device", "PRODUCT=a12/1/0"]);
        let mut m = UDEV.to_vec();
        m.extend_from_slice(&[0xFE, 0xED, 0xCA, 0xFE]);
        for n in [40, 40, body.len() as u32] {
            m.extend_from_slice(&n.to_ne_bytes());
        }
        m.resize(40, 0);
        m.extend_from_slice(&body);
        assert_eq!(parse(&m), usb(r"USB\VID_0A12&PID_0001\1-1", true));
        for n in 0..m.len() {
            assert_ne!(parse(&m[..n]), usb(r"USB\VID_0A12&PID_0001\1-1", true), "cut to {n}");
        }
        m[16..20].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(parse(&m), None);
    }

    #[test]
    fn a_watch_ends_when_it_is_dropped() {
        drop(watch(Box::new(|_| {})).unwrap());
    }
}
