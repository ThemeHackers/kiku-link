//! Linux' HCI sockets, as far as `bluecaster-hci-open` needs them: open one,
//! turn a controller off, and bind the socket to the controller's user
//! channel. The program that holds such a socket talks HCI to the controller
//! by itself: one H4 packet per write and per read.
//!
//! The unsafe code is here because rustix has no address type for HCI and
//! leaves the meaning of an ioctl to its caller. Everything else that is done
//! with the socket goes through rustix's safe calls, in other crates.
//!
//! Empty on other systems.

#![cfg(target_os = "linux")]

use std::fmt;
use std::num::NonZero;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::io::Errno;
use rustix::net::addr::{SocketAddrArg, SocketAddrLen, SocketAddrOpaque};
use rustix::net::{AddressFamily, Protocol, SocketFlags, SocketType, bind, socket_with};

/// BTPROTO_HCI
const PROTOCOL_HCI: Protocol = Protocol::from_raw(NonZero::<u32>::MIN);
/// HCI_CHANNEL_USER
const CHANNEL_USER: u16 = 1;
/// HCIDEVDOWN
const DEVICE_DOWN: rustix::ioctl::Opcode = rustix::ioctl::opcode::write::<i32>(b'H', 202);

/// What an HCI socket call was refused with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// EPERM, EACCES: without CAP_NET_ADMIN
    Permission,
    /// EBUSY: the controller is on, held by another program or being set up
    Busy,
    /// ENODEV: no such controller
    Missing,
    /// ERFKILL: Bluetooth is blocked
    Blocked,
    /// EAFNOSUPPORT, EPROTONOSUPPORT: a kernel without Bluetooth
    Unsupported,
    /// Any other errno
    Other(i32),
}

impl From<Errno> for Error {
    fn from(e: Errno) -> Error {
        match e {
            Errno::PERM | Errno::ACCESS => Error::Permission,
            Errno::BUSY => Error::Busy,
            Errno::NODEV => Error::Missing,
            Errno::RFKILL => Error::Blocked,
            Errno::AFNOSUPPORT | Errno::PROTONOSUPPORT => Error::Unsupported,
            e => Error::Other(e.raw_os_error()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Permission => f.write_str("not permitted"),
            Error::Busy => f.write_str("the controller is in use"),
            Error::Missing => f.write_str("no such controller"),
            Error::Blocked => f.write_str("Bluetooth is blocked"),
            Error::Unsupported => f.write_str("no Bluetooth in this system"),
            Error::Other(errno) => write!(f, "error {errno}"),
        }
    }
}

impl std::error::Error for Error {}

/// struct sockaddr_hci: three numbers in the machine's byte order
#[repr(C)]
struct HciAddress {
    family: u16,
    device: u16,
    channel: u16,
}

// SAFETY: with_sockaddr hands out a pointer to `self`, which lives longer than
// the call, and its exact size. All of its 6 bytes are initialized (three u16,
// no padding), and they are what the kernel reads as an HCI address.
unsafe impl SocketAddrArg for HciAddress {
    unsafe fn with_sockaddr<R>(&self, f: impl FnOnce(*const SocketAddrOpaque, SocketAddrLen) -> R) -> R {
        f(std::ptr::from_ref(self).cast(), size_of::<HciAddress>() as SocketAddrLen)
    }
}

/// A raw HCI socket
#[derive(Debug)]
pub struct HciSocket(OwnedFd);

impl HciSocket {
    /// Bound to no controller yet. Needs no privilege.
    pub fn open() -> Result<HciSocket, Error> {
        let flags = SocketFlags::CLOEXEC;
        Ok(HciSocket(socket_with(AddressFamily::BLUETOOTH, SocketType::RAW, flags, Some(PROTOCOL_HCI))?))
    }

    /// Turns the controller hci`index` off: its connections end
    pub fn bring_down(&self, index: u16) -> Result<(), Error> {
        // SAFETY: on an HCI socket, which is all this type holds, HCIDEVDOWN
        // takes the controller's index as the argument's value and reads or
        // writes no memory of this process.
        unsafe {
            let request = rustix::ioctl::IntegerSetter::<DEVICE_DOWN>::new_usize(index.into());
            rustix::ioctl::ioctl(&self.0, request)?;
        }
        Ok(())
    }

    /// Binds the socket to the user channel of hci`index`, which must be off
    pub fn bind_user_channel(&self, index: u16) -> Result<(), Error> {
        let address = HciAddress { family: AddressFamily::BLUETOOTH.as_raw(), device: index, channel: CHANNEL_USER };
        Ok(bind(&self.0, &address)?)
    }
}

impl AsFd for HciSocket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_six_bytes() {
        assert_eq!(size_of::<HciAddress>(), 6);
        assert_eq!(AddressFamily::BLUETOOTH.as_raw(), 31);
        assert_eq!(DEVICE_DOWN, 0x4004_48CA);
    }

    #[test]
    fn each_refusal_has_its_name() {
        let named = [
            (Errno::PERM, Error::Permission),
            (Errno::BUSY, Error::Busy),
            (Errno::NODEV, Error::Missing),
            (Errno::RFKILL, Error::Blocked),
            (Errno::AFNOSUPPORT, Error::Unsupported),
            (Errno::INVAL, Error::Other(22)),
        ];
        for (errno, error) in named {
            assert_eq!(Error::from(errno), error);
        }
    }

    /// On every machine: hci999 is not there, or this process may not ask
    #[test]
    fn a_controller_that_is_not_there_is_refused() {
        let socket = match HciSocket::open() {
            Ok(s) => s,
            Err(e) => return assert_eq!(e, Error::Unsupported),
        };
        for refused in [socket.bring_down(999), socket.bind_user_channel(999)] {
            assert!(matches!(refused, Err(Error::Missing | Error::Permission)), "{refused:?}");
        }
    }
}
