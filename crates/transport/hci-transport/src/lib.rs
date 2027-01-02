//! HCI transports for BTstack ([`bt_hci::HciBackend`]):
//!
//! - [`usb::UsbTransport`]: a USB Bluetooth controller (HCI over USB,
//!   "H2") through a [`usb_link::UsbLink`]: WinUSB (macOS: IOKit, Linux:
//!   usbfs) through `nusb`, or on Windows BlueCaster's own driver
//! - [`tcp::TcpH4`]: H4 over TCP to a virtual controller (bluecaster-emu)
//! - [`hci_socket::HciSocketTransport`]: a controller the system's own
//!   driver runs (Linux), over an HCI socket
//! - [`shared::SharedRadio`]: a USB controller shared with Windows' BLE
//!   peripherals (experimental), wrapping [`usb::UsbTransport`] on the
//!   adapter's link. Elsewhere only the emulator's opens.
//!
//! [`source::Transport`] makes the one a [`TransportConfig`] names, for a
//! stack that knows them only as [`bt_hci::TransportSource`].
//!
//! All deliver whole HCI packets: they reassemble events and ACL packets
//! that arrive split over several transfers or reads.

#![forbid(unsafe_code)]

pub mod hci_socket;
pub mod iso_intr;
pub mod reassembly;
pub mod shared;
pub mod source;
pub mod tcp;
pub mod usb;
#[cfg(windows)]
pub mod usb_device;
#[cfg(windows)]
pub mod usb_hid;
pub mod usb_link;

pub use hci_socket::HciSocketTransport;
#[cfg(debug_assertions)]
pub use source::EmulatedShare;
pub use source::{StandIn, Transport, TransportConfig};
pub use tcp::TcpH4;
pub use usb::{UsbCandidate, UsbSelector, UsbTransport, usb_backend};
pub use usb_link::LinkMethod;

/// usbip-win2's client is where its setup puts it
#[cfg(windows)]
pub fn usbip_client_installed() -> bool {
    shared::usbip_exe().is_ok()
}

/// The USB threads audio waits for raise their priority (MMCSS "Pro Audio"
/// on Windows, as the encode thread) through a hook core installs, so this
/// crate stays free of Win32. The hook gets the thread's name for the log.
/// What it returns is dropped when the thread ends.
pub type ThreadPriorityHook = fn(&'static str) -> Box<dyn std::any::Any>;

static THREAD_PRIORITY_HOOK: std::sync::OnceLock<ThreadPriorityHook> = std::sync::OnceLock::new();

pub fn set_thread_priority_hook(hook: ThreadPriorityHook) {
    let _ = THREAD_PRIORITY_HOOK.set(hook);
    // Every completion comes through this one thread. On Windows, that is
    // usb_link::winusb::set_completion_pool.
    #[cfg(target_os = "linux")]
    nusb::event_thread::on_start(|| thread_priority("USB completion thread"));
}

fn thread_priority(thread: &'static str) -> Option<Box<dyn std::any::Any>> {
    THREAD_PRIORITY_HOOK.get().map(|h| h(thread))
}
