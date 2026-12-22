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
//!
//! The method list of [`UsbLink`], [`LinkDevice`], [`LinkInterface`],
//! [`LinkPipe`], [`IsochInStream`] and [`IsochOutStream`] is every USB
//! operation the transport uses: a link that implements them all loses
//! nothing of what the WinUSB link does.
//!
//! nusb's descriptor parser and transfer types ([`Buffer`], [`Completion`],
//! [`TransferError`], [`ControlIn`], [`ControlOut`]) are the vocabulary of
//! these traits for every link (plain data types: any link can make
//! them); only [`winusb`] does I/O through nusb. The isochronous streams'
//! [`WaitHandle`]s are win-sys events, which every link on Windows has.

use std::task::{Context, Poll};
use std::time::Duration;

use nusb::Speed;
use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Buffer, Completion, ControlIn, ControlOut, TransferError};
pub use win_sys::usb_isoch::{PipeInfo, WaitHandle, Win32Error};

use crate::usb::{OpenRefusal, UsbCandidate};

pub mod driver;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod fake_driver;
pub mod probe;
#[cfg(test)]
mod scenarios;
pub mod winusb;

/// How the adapter is reached
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LinkMethod {
    /// The adapter is on WinUSB
    #[default]
    WinUsb,
    /// The adapter is on BlueCaster's own driver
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
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unavailable::NotInstalled => f.write_str("the BlueCaster driver is not installed"),
            Unavailable::NeedsService => {
                f.write_str("this process may not open the BlueCaster driver's devices (not LocalSystem or elevated)")
            }
            Unavailable::Unknown(e) => write!(f, "cannot tell whether the BlueCaster driver is installed: {e}"),
        }
    }
}

/// A refused open, claim, alternate setting, endpoint or clear halt
#[derive(Clone)]
pub struct LinkError {
    pub refusal: OpenRefusal,
    /// The Win32 error, if any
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
