//! What the core takes from the operating system (os-api's roles),
//! implemented for each system BlueCaster runs on. The program makes one
//! [`HostOs`] at start and hands it to the core; nothing else names this
//! crate.
//!
//! - `windows`: `WindowsOs`, on win-sys. win-sys stays a thin crate of safe
//!   calls that knows no trait, and this crate only passes calls on: the
//!   arguments, the results and the errors as os-api has them.
//! - `macos`: `MacOs`, on std, the tools macOS comes with, mac-sys and nusb.
//!   What is not there yet says so.
//! - `macos_text`: reads what those tools print. Its tests run on every
//!   system.
//! - `macos_power`: what macOS' power messages mean. Its tests run on every
//!   system.
//! - `macos_usb`: the USB devices, from nusb's list. Its tests run on every
//!   system.
//! - `macos_usb_events`: USB devices that come and go, as nusb tells of them.
//! - `macos_wifi`: what CoreWLAN tells of a Wi-Fi interface. Its tests run on
//!   every system.
//! - `macos_keystore`: the key of the secret files in the Keychain.
//! - `linux`: `LinuxOs`, on std, the files in /proc and linux-sys. What is
//!   not there yet says so, too.
//! - `linux_text`: reads those files and the language variables. Its tests
//!   run on every system.
//! - `linux_usb`: the USB devices from the files in /sys.
//! - `linux_usb_events`: the kernel's messages on devices that come and go.
//! - `linux_power`: what powers the computer, from the files in /sys.
//! - `linux_hci`: the Bluetooth controllers of the kernel's driver, from the
//!   files in /sys.
//! - `linux_wifi`: what a Wi-Fi frequency means, and whether there is Wi-Fi.
//! - `linux_keystore`: the key of the secret files in the desktop's keyring.
//! - `secret_store`: the secret files on every system but Windows, encrypted
//!   with a key in the system's keystore.
//! - `unix`: what is the same on every system but Windows, for `MacOs`,
//!   `LinuxOs` and the types of further systems to call.
//!
//! A system without a type here has no [`HostOs`]: the crate builds, but the
//! program does not.
//!
//! Never add here: a decision (that is the core's), a log line (except
//! what `secret_store` says of its files, as win-sys does on Windows), a
//! system call of its own (win-sys', mac-sys' and linux-sys'), or unsafe code.

#![forbid(unsafe_code)]

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_hci;
#[cfg(target_os = "linux")]
mod linux_keystore;
#[cfg(target_os = "linux")]
mod linux_power;
#[cfg(any(target_os = "linux", test))]
mod linux_text;
#[cfg(target_os = "linux")]
mod linux_usb;
#[cfg(target_os = "linux")]
mod linux_usb_events;
#[cfg(target_os = "linux")]
mod linux_wifi;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_keystore;
#[cfg(any(target_os = "macos", test))]
mod macos_power;
#[cfg(any(target_os = "macos", test))]
mod macos_text;
#[cfg(any(target_os = "macos", test))]
mod macos_usb;
#[cfg(target_os = "macos")]
mod macos_usb_events;
#[cfg(any(target_os = "macos", test))]
mod macos_wifi;
#[cfg(not(windows))]
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code, reason = "not called on this system"))]
mod secret_store;
// A system without a type of its own calls none of it yet, and on Windows
// only the tests build it.
#[cfg(any(not(windows), test))]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux")),
    expect(dead_code, reason = "not all of it is called on this system")
)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::LinuxOs;
#[cfg(target_os = "macos")]
pub use macos::MacOs;
#[cfg(windows)]
pub use windows::WindowsOs;

/// The operating system this program was built for. Its value is
/// `HostOs {}`, on every system.
#[cfg(windows)]
pub type HostOs = WindowsOs;
/// The operating system this program was built for. Its value is
/// `HostOs {}`, on every system.
#[cfg(target_os = "macos")]
pub type HostOs = MacOs;
/// The operating system this program was built for. Its value is
/// `HostOs {}`, on every system.
#[cfg(target_os = "linux")]
pub type HostOs = LinuxOs;
