//! The USB primitives [`crate::usb::UsbTransport`] and [`crate::iso_intr`]
//! run on, apart from how they reach the adapter.
//!
//! Everything that makes HCI over USB work (endpoint discovery, the event,
//! ACL and SCO loops, the SCO alternate settings, the MediaTek and Intel
//! quirks, HCI Reset on close) is written once against these traits. A
//! link only carries USB requests to the adapter:
//!
//! - [`winusb::WinUsbLink`]: the adapter on WinUSB, through `nusb` and
//!   win-sys (isochronous pipes, raw control transfers)
//! - [`driver::DriverLink`]: the adapter on BlueCaster's own driver
//!   (`BlueCasterUsb`), through the IOCTLs of the driver-proto crate
//! - `iokit::IoKitLink`: the adapter on macOS, through `nusb`, whose copy
//!   here has isochronous transfers for it
//! - `usbfs::UsbFsLink`: the adapter on Linux, in the same way
//!
//! The first two are Windows only. [`OsLink`] is the one through nusb on
//! the OS this is built for; an OS without one gets `absent`'s, which
//! refuses to open.
//!
//! The method list of [`UsbLink`], [`LinkDevice`], [`LinkInterface`],
//! [`LinkPipe`], [`IsochInStream`] and [`IsochOutStream`] is every USB
//! operation the transport uses: a link that implements them all loses
//! nothing of what the WinUSB link does.
//!
//! nusb's descriptor parser and transfer types ([`Buffer`], [`Completion`],
//! [`TransferError`], [`ControlIn`], [`ControlOut`]) are the vocabulary of
//! these traits for every link (plain data types: any link can make
//! them); only [`winusb`], `iokit` and `usbfs` do I/O through nusb. The isochronous
//! streams' [`WaitHandle`]s are win-sys events on Windows, which every link
//! there has, and neutral ones elsewhere (`os`).

use std::task::{Context, Poll};
use std::time::Duration;

use nusb::Speed;
use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Buffer, Completion, ControlIn, ControlOut, TransferError};

use crate::usb::{OpenRefusal, UsbCandidate};

#[cfg(not(windows))]
pub mod absent;
pub mod cycle;
#[cfg(windows)]
pub mod driver;
#[cfg(any(test, feature = "test-util"))]
pub mod fake;
// The scenarios run on the driver link too, so they stay on Windows, and its
// fake with them
#[cfg(all(test, windows))]
mod fake_driver;
#[cfg(target_os = "macos")]
pub mod iokit;
#[cfg(any(target_os = "macos", test))]
mod iokit_parts;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod nusb_isoch;
mod nusb_pipe;
mod os;
#[cfg(windows)]
pub mod probe;
#[cfg(all(test, windows))]
mod scenarios;
#[cfg(target_os = "linux")]
pub mod usbfs;
#[cfg(windows)]
pub mod winusb;

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub use absent::NoUsbLink as OsLink;
#[cfg(target_os = "macos")]
pub use iokit::IoKitLink as OsLink;
#[cfg(not(windows))]
pub(crate) use os::NOT_SUPPORTED;
pub(crate) use os::{Event, packets_for, wait_any};
pub use os::{PipeInfo, WaitHandle, Win32Error};
#[cfg(target_os = "linux")]
pub use usbfs::UsbFsLink as OsLink;
#[cfg(windows)]
pub use winusb::WinUsbLink as OsLink;

/// How the adapter is reached
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LinkMethod {
    /// The adapter is on WinUSB (macOS: reached through IOKit, Linux:
    /// through usbfs, which need no driver of their own)
    #[default]
    WinUsb,
    /// The adapter is on BlueCaster's own driver (Windows only)
    Driver,
}

/// Why a link cannot be used at all
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// BlueCaster's driver is not installed on this PC
    NotInstalled,
    /// Windows could not be asked whether it is (the error)
    Unknown(String),
    /// This process may not open the driver's devices: only BlueCaster's
    /// service (LocalSystem) or an elevated administrator may
    NeedsService,
    /// This OS has no such link
    #[cfg(not(windows))]
    NotSupported,
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unavailable::NotInstalled => f.write_str("the BlueCaster driver is not installed"),
            Unavailable::NeedsService => {
                f.write_str("this process may not open the BlueCaster driver's devices (not LocalSystem or elevated)")
            }
            #[cfg(not(windows))]
            Unavailable::NotSupported => f.write_str("this way to reach a USB adapter is not supported on this system"),
            Unavailable::Unknown(e) => write!(f, "cannot tell whether the BlueCaster driver is installed: {e}"),
        }
    }
}

/// A refused open, claim, alternate setting, endpoint or clear halt
#[derive(Clone)]
pub struct LinkError {
    pub refusal: OpenRefusal,
    /// The OS' error, if any (Win32; macOS: IOReturn; Linux: errno)
    pub code: Option<u32>,
    /// The driver answered, but this app cannot work with its version
    pub mismatch: Option<driver_proto::Mismatch>,
    message: String,
    /// What `{:?}` shows (the WinUSB link: nusb's error as it was logged)
    detail: String,
}

impl LinkError {
    pub fn new(refusal: OpenRefusal, code: Option<u32>, message: impl Into<String>) -> LinkError {
        let message = message.into();
        let detail = format!("LinkError {{ refusal: {refusal:?}, code: {code:?}, message: {message:?} }}");
        LinkError { refusal, code, mismatch: None, message, detail }
    }

    /// The driver of version `mismatch` was refused
    pub fn mismatch(mismatch: driver_proto::Mismatch) -> LinkError {
        LinkError { mismatch: Some(mismatch), ..LinkError::new(OpenRefusal::Other, None, mismatch.to_string()) }
    }
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::fmt::Debug for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for LinkError {}

/// A USB device as the link lists it, before it is opened
#[derive(Debug, Clone)]
pub struct FoundDevice<T> {
    pub vid: u16,
    pub pid: u16,
    pub instance_id: String,
    /// Driver service ("WinUSB", "BTHUSB", ...)
    pub driver: Option<String>,
    pub product: Option<String>,
    /// Device class, subclass, protocol
    pub class: (u8, u8, u8),
    /// Interface number, class, subclass, protocol of each interface
    pub interfaces: Vec<(u8, u8, u8, u8)>,
    /// Bus and port, for the debug log
    pub location: String,
    /// What the link opens it with
    pub token: T,
}

/// A way to reach USB Bluetooth adapters
pub trait UsbLink: Send + 'static {
    type Token: Send;
    type Device: LinkDevice;

    fn method(&self) -> LinkMethod;

    /// The driver an adapter has to be on for this link, as the user knows
    /// it ("WinUSB")
    fn driver_name(&self) -> &'static str;

    /// Err: this link cannot be used at all (why, for the log and the UI)
    fn available(&self) -> Result<(), Unavailable> {
        Ok(())
    }

    /// The adapter is on this link's driver
    fn accepts(&self, candidate: &UsbCandidate) -> bool;

    /// The link has isochronous streams; without them the transport offers
    /// no SCO audio and leaves interface 1 alone
    fn isochronous(&self) -> bool {
        true
    }

    /// What to add to the message when interface 0 could not be claimed.
    /// Seen right after WinUSB was assigned while Windows still had the old
    /// driver loaded (issue #81: "failed to initialize WinUSB (error 50)").
    fn claim_hint(&self, _refusal: OpenRefusal) -> String {
        format!(" (if {} was just assigned: replug the adapter or restart Windows)", self.driver_name())
    }

    /// Every USB device present, in enumeration order
    fn list(&self) -> Result<Vec<FoundDevice<Self::Token>>, String>;

    fn open(&self, device: &FoundDevice<Self::Token>) -> Result<Self::Device, LinkError>;
}

/// An opened adapter. Descriptors are cached: no I/O.
pub trait LinkDevice: Send + 'static {
    type Interface: LinkInterface;

    fn device_descriptor(&self) -> DeviceDescriptor;
    fn speed(&self) -> Option<Speed>;
    fn active_configuration(&self) -> Result<ConfigurationDescriptor<'_>, String>;
    fn configurations(&self) -> Vec<ConfigurationDescriptor<'_>>;
    fn claim_interface(&self, number: u8) -> Result<Self::Interface, LinkError>;

    /// Whether the link's isochronous streams work on an endpoint with this
    /// bInterval; without them the transport offers no SCO audio
    fn isoch_interval(&self, _high_speed: bool, _interval: u8) -> bool {
        true
    }

    /// Has the adapter's USB port reset: the adapter leaves and comes back
    /// as if it were replugged. Ok: the hub took the request. This device is
    /// of no use from then on; close it, and open the adapter again once it
    /// is back ([`cycle`]). Only a link whose driver does this without
    /// administrator rights has it.
    fn cycle_port(&self) -> Result<(), LinkError> {
        Err(LinkError::new(OpenRefusal::Other, None, "this link cannot reset the adapter's USB port"))
    }
}

/// A claimed interface; clones share it. Released when the last clone
/// (and every pipe and stream of it) is dropped.
pub trait LinkInterface: Clone + Send + 'static {
    type InterruptIn: LinkPipe;
    type InterruptOut: LinkPipe;
    type BulkIn: LinkPipe;
    type BulkOut: LinkPipe;
    type IsochIn: IsochInStream;
    type IsochOut: IsochOutStream;

    /// The interface's alternate settings in the active configuration
    fn descriptors(&self) -> Vec<InterfaceDescriptor<'_>>;
    fn alt_setting(&self) -> u8;
    fn set_alt_setting(&self, alt: u8) -> Result<(), LinkError>;

    fn interrupt_in(&self, address: u8) -> Result<Self::InterruptIn, LinkError>;
    fn interrupt_out(&self, address: u8) -> Result<Self::InterruptOut, LinkError>;
    fn bulk_in(&self, address: u8) -> Result<Self::BulkIn, LinkError>;
    fn bulk_out(&self, address: u8) -> Result<Self::BulkOut, LinkError>;

    /// Control transfers on the default pipe
    fn control_in(&self, request: ControlIn, timeout: Duration) -> Result<Vec<u8>, TransferError>;
    fn control_out(&self, request: ControlOut<'_>, timeout: Duration) -> Result<(), TransferError>;
    /// A host-to-device control transfer with the SETUP packet as it is
    /// (reserved recipients); Ok: the bytes sent
    fn control_out_raw(&self, setup: [u8; 8], data: &[u8], timeout: Duration) -> Result<u32, Win32Error>;

    /// The pipes of alternate setting `alt` as the driver has them
    fn isoch_pipes(&self, alt: u8) -> Result<Vec<PipeInfo>, Win32Error>;
    /// Isochronous streams on a pipe of the current alternate setting
    fn isoch_in(
        &self,
        pipe: u8,
        transfers: usize,
        packets: usize,
        packet_len: usize,
    ) -> Result<Self::IsochIn, Win32Error>;
    fn isoch_out(&self, pipe: u8, slots: usize, slot_len: usize) -> Result<Self::IsochOut, Win32Error>;
}

/// A bulk or interrupt pipe with a queue of transfers that complete in
/// order
pub trait LinkPipe: Send + 'static {
    fn address(&self) -> u8;
    fn max_packet_size(&self) -> usize;
    /// Transfers submitted and not yet returned by a completion
    fn pending(&self) -> usize;
    fn submit(&mut self, buffer: Buffer);
    fn cancel_all(&mut self);
    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion>;
    fn poll_next_complete(&mut self, cx: &mut Context<'_>) -> Poll<Completion>;
    fn clear_halt(&mut self) -> Result<(), LinkError>;
}

/// Isochronous IN transfers in fixed slots (win_sys::usb_isoch::IsochIn)
pub trait IsochInStream: Send + 'static {
    fn transfers(&self) -> usize;
    /// `continue_stream`: right after the transfer before, else as soon as
    /// possible
    fn submit(&mut self, slot: usize, continue_stream: bool) -> Result<(), Win32Error>;
    fn wait_handle(&self, slot: usize) -> WaitHandle<'_>;
    /// None while it is still pending
    fn complete(&mut self, slot: usize) -> Option<Result<(), Win32Error>>;
    /// The isochronous packets of a completed transfer
    fn packets(&self, slot: usize) -> Vec<Result<&[u8], i32>>;
    /// Cancels everything; whether every transfer came back
    fn abort(&mut self) -> bool;
}

/// Isochronous OUT transfers in fixed slots (win_sys::usb_isoch::IsochOut)
pub trait IsochOutStream: Send + 'static {
    fn slots(&self) -> usize;
    fn submit(&mut self, slot: usize, data: &[u8], continue_stream: bool) -> Result<(), Win32Error>;
    fn wait_handle(&self, slot: usize) -> WaitHandle<'_>;
    /// None while it is still pending; Ok: the bytes written
    fn complete(&mut self, slot: usize) -> Option<Result<u32, Win32Error>>;
    fn abort(&mut self) -> bool;
}

/// The current alternate setting's descriptor (nusb's Interface::descriptor)
pub(crate) fn current_descriptor<I: LinkInterface>(interface: &I) -> Option<InterfaceDescriptor<'_>> {
    let alt = interface.alt_setting();
    interface.descriptors().into_iter().find(|i| i.alternate_setting() == alt)
}
