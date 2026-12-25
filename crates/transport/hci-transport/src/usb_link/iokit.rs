//! The macOS link: nusb's IOKit backend for control, bulk and interrupt
//! transfers, and the isochronous ones ([`nusb_isoch`]) our copy of nusb adds
//! for SCO audio. Not tried on an adapter yet. No control transfers to
//! reserved recipients.
//!
//! macOS' own Bluetooth takes a USB Bluetooth adapter when it is plugged in,
//! instead of the Mac's own radio (Apple's Technical Note TN2295, of 2012,
//! names the NVRAM variable that turns this off:
//! `bluetoothHostControllerSwitchBehavior=never`). An interface belongs to
//! one driver or program at a time, and nusb cannot take it from another on
//! macOS: `detach_and_claim_interface` is a plain claim there. nusb opens
//! the device all the same, then refuses the claim at once with
//! kIOReturnExclusiveAccess (`ErrorKind::Busy`). Selecting a configuration
//! fails with the same code as `ErrorKind::Other`; `iokit_parts::refusal`
//! makes that Busy too.
//!
//! The device is never reset: on macOS nusb's `reset` re-enumerates it,
//! which takes the adapter away from under the claimed interfaces, and
//! kernel panics were reported for it on recent macOS versions.

use std::time::Duration;

use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Bulk, ControlIn, ControlOut, In, Interrupt, Out, TransferError};
use nusb::{Device, DeviceInfo, Endpoint, Interface, MaybeFuture, Speed};

use super::iokit_parts::{instance_id, isoch_interval, refusal};
use super::{
    FoundDevice, LinkDevice, LinkError, LinkInterface, LinkMethod, NOT_SUPPORTED, PipeInfo, UsbLink, Win32Error,
    nusb_isoch,
};
use crate::usb::{OpenRefusal, UsbCandidate};

/// nusb's error with the refusal IOKit's code stands for
fn link_error(e: nusb::Error) -> LinkError {
    let e = LinkError::from(e);
    let refusal = e.code.and_then(refusal).unwrap_or(e.refusal);
    LinkError { refusal, ..e }
}

/// Adapters through IOKit
#[derive(Debug, Clone, Copy, Default)]
pub struct IoKitLink;

impl UsbLink for IoKitLink {
    type Token = DeviceInfo;
    type Device = Device;

    /// The method that goes through nusb, on every OS
    fn method(&self) -> LinkMethod {
        LinkMethod::WinUsb
    }

    fn driver_name(&self) -> &'static str {
        "IOKit"
    }

    /// macOS has no driver to assign: whether the adapter is free shows when
    /// its interface is claimed
    fn accepts(&self, _candidate: &UsbCandidate) -> bool {
        true
    }

    fn claim_hint(&self, refusal: OpenRefusal) -> String {
        match refusal {
            OpenRefusal::Busy => " (macOS or another program is using the adapter)".into(),
            _ => String::new(),
        }
    }

    fn list(&self) -> Result<Vec<FoundDevice<DeviceInfo>>, String> {
        let devices = nusb::list_devices().wait().map_err(|e| e.to_string())?;
        Ok(devices
            .map(|info| FoundDevice {
                vid: info.vendor_id(),
                pid: info.product_id(),
                instance_id: instance_id(info.vendor_id(), info.product_id(), info.location_id()),
                driver: None,
                product: info.product_string().map(str::to_owned),
                class: (info.class(), info.subclass(), info.protocol()),
                interfaces: info
                    .interfaces()
                    .map(|i| (i.interface_number(), i.class(), i.subclass(), i.protocol()))
                    .collect(),
                location: format!("bus {:?}, port chain {:?}", info.bus_id(), info.port_chain()),
                token: info,
            })
            .collect())
    }

    fn open(&self, device: &FoundDevice<DeviceInfo>) -> Result<Device, LinkError> {
        let opened = device.token.open().wait().map_err(link_error)?;
        // A device no macOS driver took may not be configured, and then has
        // no interfaces to claim
        if opened.active_configuration().is_err()
            && let Some(first) = opened.configurations().next().map(|c| c.configuration_value())
        {
            tracing::debug!("USB: the adapter is not configured, selecting configuration {first}");
            opened.set_configuration(first).wait().map_err(link_error)?;
        }
        Ok(opened)
    }
}

impl LinkDevice for Device {
    type Interface = Interface;

    fn device_descriptor(&self) -> DeviceDescriptor {
        Device::device_descriptor(self)
    }

    fn speed(&self) -> Option<Speed> {
        Device::speed(self)
    }

    fn active_configuration(&self) -> Result<ConfigurationDescriptor<'_>, String> {
        Device::active_configuration(self).map_err(|e| e.to_string())
    }

    fn configurations(&self) -> Vec<ConfigurationDescriptor<'_>> {
        Device::configurations(self).collect()
    }

    fn claim_interface(&self, number: u8) -> Result<Interface, LinkError> {
        Device::claim_interface(self, number).wait().map_err(link_error)
    }

    fn isoch_interval(&self, high_speed: bool, interval: u8) -> bool {
        isoch_interval(high_speed, interval)
    }
}

impl LinkInterface for Interface {
    type InterruptIn = Endpoint<Interrupt, In>;
    type InterruptOut = Endpoint<Interrupt, Out>;
    type BulkIn = Endpoint<Bulk, In>;
    type BulkOut = Endpoint<Bulk, Out>;
    type IsochIn = nusb_isoch::IsochIn;
    type IsochOut = nusb_isoch::IsochOut;

    fn descriptors(&self) -> Vec<InterfaceDescriptor<'_>> {
        Interface::descriptors(self).collect()
    }

    fn alt_setting(&self) -> u8 {
        self.get_alt_setting()
    }

    fn set_alt_setting(&self, alt: u8) -> Result<(), LinkError> {
        Interface::set_alt_setting(self, alt).wait().map_err(link_error)
    }

    fn interrupt_in(&self, address: u8) -> Result<Self::InterruptIn, LinkError> {
        self.endpoint::<Interrupt, In>(address).map_err(link_error)
    }

    fn interrupt_out(&self, address: u8) -> Result<Self::InterruptOut, LinkError> {
        self.endpoint::<Interrupt, Out>(address).map_err(link_error)
    }

    fn bulk_in(&self, address: u8) -> Result<Self::BulkIn, LinkError> {
        self.endpoint::<Bulk, In>(address).map_err(link_error)
    }

    fn bulk_out(&self, address: u8) -> Result<Self::BulkOut, LinkError> {
        self.endpoint::<Bulk, Out>(address).map_err(link_error)
    }

    fn control_in(&self, request: ControlIn, timeout: Duration) -> Result<Vec<u8>, TransferError> {
        Interface::control_in(self, request, timeout).wait()
    }

    fn control_out(&self, request: ControlOut<'_>, timeout: Duration) -> Result<(), TransferError> {
        Interface::control_out(self, request, timeout).wait()
    }

    fn control_out_raw(&self, _setup: [u8; 8], _data: &[u8], _timeout: Duration) -> Result<u32, Win32Error> {
        // nusb cannot send these
        Err(NOT_SUPPORTED)
    }

    /// The descriptors say it all
    fn isoch_pipes(&self, _alt: u8) -> Result<Vec<PipeInfo>, Win32Error> {
        Ok(Vec::new())
    }

    fn isoch_in(
        &self,
        pipe: u8,
        transfers: usize,
        packets: usize,
        packet_len: usize,
    ) -> Result<nusb_isoch::IsochIn, Win32Error> {
        nusb_isoch::IsochIn::open(self, pipe, transfers, packets, packet_len)
    }

    fn isoch_out(&self, pipe: u8, slots: usize, _slot_len: usize) -> Result<nusb_isoch::IsochOut, Win32Error> {
        nusb_isoch::IsochOut::open(self, pipe, slots)
    }
}
