//! The calls of the cases that use this system's own Bluetooth.

use std::ffi::{c_int, c_ulong, c_void};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;

const AF_BLUETOOTH: c_int = 31;
const SOCK_RAW: c_int = 3;
const SOCK_CLOEXEC: c_int = 0o2_000_000;
const HCI: c_int = 1;
const USER_CHANNEL: u16 = 1;
const O_NOCTTY: i32 = 0o400;
const UNLOCK_TERMINAL: c_ulong = 0x4004_5431;
const NUMBER_OF_TERMINAL: c_ulong = 0x8004_5430;

/// The calls Bluetooth tools turn a controller on and off with
pub const TURN_ON: c_ulong = 0x4004_48C9;
pub const TURN_OFF: c_ulong = 0x4004_48CA;

unsafe extern "C" {
    fn geteuid() -> u32;
    fn seteuid(user: u32) -> c_int;
    fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn ioctl(file: c_int, call: c_ulong, ...) -> c_int;
    fn bind(socket: c_int, address: *const c_void, length: u32) -> c_int;
}

fn result(returned: c_int) -> io::Result<c_int> {
    if returned >= 0 { Ok(returned) } else { Err(io::Error::last_os_error()) }
}

pub fn is_root() -> bool {
    // SAFETY: takes nothing
    unsafe { geteuid() == 0 }
}

/// Until it is dropped, the whole program acts as this user; it has to be
/// root's
pub struct ActingAs(());

impl ActingAs {
    pub fn user(id: u32) -> io::Result<ActingAs> {
        // SAFETY: takes no pointer
        result(unsafe { seteuid(id) }).map(|_| ActingAs(()))
    }
}

impl Drop for ActingAs {
    fn drop(&mut self) {
        // SAFETY: takes no pointer
        let back = result(unsafe { seteuid(0) });
        back.expect("root may always be root again");
    }
}

fn bluetooth() -> io::Result<OwnedFd> {
    // SAFETY: takes no pointer
    let socket = result(unsafe { socket(AF_BLUETOOTH, SOCK_RAW | SOCK_CLOEXEC, HCI) })?;
    // SAFETY: a new file of which nobody else knows
    Ok(unsafe { OwnedFd::from_raw_fd(socket) })
}

/// [`TURN_ON`] or [`TURN_OFF`] for the controller with this number
pub fn switch(controller: u16, call: c_ulong) -> io::Result<()> {
    let socket = bluetooth()?;
    // SAFETY: both calls take the number itself
    result(unsafe { ioctl(socket.as_raw_fd(), call, c_ulong::from(controller)) }).map(drop)
}

/// The user channel of a controller, held as another program would
pub fn take_channel(controller: u16) -> io::Result<OwnedFd> {
    let socket = bluetooth()?;
    let address = [AF_BLUETOOTH as u16, controller, USER_CHANNEL];
    // SAFETY: the address is there during the call, and of that length
    result(unsafe { bind(socket.as_raw_fd(), address.as_ptr().cast(), size_of_val(&address) as u32) })?;
    Ok(socket)
}

/// A new terminal: the user's side, and the program's
pub fn terminal() -> io::Result<(File, File)> {
    let open = |path: &str| OpenOptions::new().read(true).write(true).custom_flags(O_NOCTTY).open(path);
    let user = open("/dev/ptmx")?;
    let (locked, mut number): (c_int, c_int) = (0, 0);
    // SAFETY: the call reads one int
    result(unsafe { ioctl(user.as_raw_fd(), UNLOCK_TERMINAL, &raw const locked) })?;
    // SAFETY: the call writes one int
    result(unsafe { ioctl(user.as_raw_fd(), NUMBER_OF_TERMINAL, &raw mut number) })?;
    let program = open(&format!("/dev/pts/{number}"))?;
    Ok((user, program))
}
