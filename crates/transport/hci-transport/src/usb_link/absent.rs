//! The links an OS does not have (everywhere but on Windows): opening an
//! adapter through one says so ([`Unavailable::NotSupported`]), and nothing
//! is ever listed or opened.

use std::task::{Context, Poll};
use std::time::Duration;

use nusb::Speed;
use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Buffer, Completion, ControlIn, ControlOut, TransferError};

use super::{
    FoundDevice, IsochInStream, IsochOutStream, LinkDevice, LinkError, LinkInterface, LinkMethod, LinkPipe, PipeInfo,
    Unavailable, UsbLink, WaitHandle, Win32Error,
};
use crate::usb::UsbCandidate;

macro_rules! absent_link {
    ($(#[$doc:meta])* $name:ident, $method:expr, $driver:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $name;

        impl UsbLink for $name {
            type Token = Never;
            type Device = Never;

            fn method(&self) -> LinkMethod {
                $method
            }

            fn driver_name(&self) -> &'static str {
                $driver
            }

            fn available(&self) -> Result<(), Unavailable> {
                Err(Unavailable::NotSupported)
            }

            fn accepts(&self, _candidate: &UsbCandidate) -> bool {
                false
            }

            fn list(&self) -> Result<Vec<FoundDevice<Never>>, String> {
                Err(Unavailable::NotSupported.to_string())
            }

            fn open(&self, device: &FoundDevice<Never>) -> Result<Never, LinkError> {
                match device.token {}
            }
        }
    };
}

absent_link!(
    /// BlueCaster's own driver, which exists on Windows only
    NoDriverLink,
    LinkMethod::Driver,
    "BlueCaster driver"
);

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
absent_link!(
    /// The link through nusb on an OS that has none here yet
    NoUsbLink,
    LinkMethod::WinUsb,
    "USB"
);

/// A device, interface, pipe or isochronous stream of a link without them:
/// it has no values, so none of its methods can be called
#[derive(Debug, Clone, Copy)]
pub enum Never {}

impl LinkDevice for Never {
    type Interface = Never;

    fn device_descriptor(&self) -> DeviceDescriptor {
        match *self {}
    }

    fn speed(&self) -> Option<Speed> {
        match *self {}
    }

    fn active_configuration(&self) -> Result<ConfigurationDescriptor<'_>, String> {
        match *self {}
    }

    fn configurations(&self) -> Vec<ConfigurationDescriptor<'_>> {
        match *self {}
    }

    fn claim_interface(&self, _: u8) -> Result<Never, LinkError> {
        match *self {}
    }
}

impl LinkInterface for Never {
    type InterruptIn = Never;
    type InterruptOut = Never;
    type BulkIn = Never;
    type BulkOut = Never;
    type IsochIn = Never;
    type IsochOut = Never;

    fn descriptors(&self) -> Vec<InterfaceDescriptor<'_>> {
        match *self {}
    }

    fn alt_setting(&self) -> u8 {
        match *self {}
    }

    fn set_alt_setting(&self, _: u8) -> Result<(), LinkError> {
        match *self {}
    }

    fn interrupt_in(&self, _: u8) -> Result<Never, LinkError> {
        match *self {}
    }

    fn interrupt_out(&self, _: u8) -> Result<Never, LinkError> {
        match *self {}
    }

    fn bulk_in(&self, _: u8) -> Result<Never, LinkError> {
        match *self {}
    }

    fn bulk_out(&self, _: u8) -> Result<Never, LinkError> {
        match *self {}
    }

    fn control_in(&self, _: ControlIn, _: Duration) -> Result<Vec<u8>, TransferError> {
        match *self {}
    }

    fn control_out(&self, _: ControlOut<'_>, _: Duration) -> Result<(), TransferError> {
        match *self {}
    }

    fn control_out_raw(&self, _: [u8; 8], _: &[u8], _: Duration) -> Result<u32, Win32Error> {
        match *self {}
    }

    fn isoch_pipes(&self, _: u8) -> Result<Vec<PipeInfo>, Win32Error> {
        match *self {}
    }

    fn isoch_in(&self, _: u8, _: usize, _: usize, _: usize) -> Result<Never, Win32Error> {
        match *self {}
    }

    fn isoch_out(&self, _: u8, _: usize, _: usize) -> Result<Never, Win32Error> {
        match *self {}
    }
}

impl LinkPipe for Never {
    fn address(&self) -> u8 {
        match *self {}
    }

    fn max_packet_size(&self) -> usize {
        match *self {}
    }

    fn pending(&self) -> usize {
        match *self {}
    }

    fn submit(&mut self, _: Buffer) {
        match *self {}
    }

    fn cancel_all(&mut self) {
        match *self {}
    }

    fn wait_next_complete(&mut self, _: Duration) -> Option<Completion> {
        match *self {}
    }

    fn poll_next_complete(&mut self, _: &mut Context<'_>) -> Poll<Completion> {
        match *self {}
    }

    fn clear_halt(&mut self) -> Result<(), LinkError> {
        match *self {}
    }
}

impl IsochInStream for Never {
    fn transfers(&self) -> usize {
        match *self {}
    }

    fn submit(&mut self, _: usize, _: bool) -> Result<(), Win32Error> {
        match *self {}
    }

    fn wait_handle(&self, _: usize) -> WaitHandle<'_> {
        match *self {}
    }

    fn complete(&mut self, _: usize) -> Option<Result<(), Win32Error>> {
        match *self {}
    }

    fn packets(&self, _: usize) -> Vec<Result<&[u8], i32>> {
        match *self {}
    }

    fn abort(&mut self) -> bool {
        match *self {}
    }
}

impl IsochOutStream for Never {
    fn slots(&self) -> usize {
        match *self {}
    }

    fn submit(&mut self, _: usize, _: &[u8], _: bool) -> Result<(), Win32Error> {
        match *self {}
    }

    fn wait_handle(&self, _: usize) -> WaitHandle<'_> {
        match *self {}
    }

    fn complete(&mut self, _: usize) -> Option<Result<u32, Win32Error>> {
        match *self {}
    }

    fn abort(&mut self) -> bool {
        match *self {}
    }
}
