//! The Linux link: nusb's usbfs backend for control, bulk and interrupt
//! transfers, and the isochronous ones ([`nusb_isoch`]) our copy of nusb adds for
//! SCO audio. No control transfers to reserved recipients.
//!
//! The adapter normally belongs to the system's own Bluetooth: a claim takes
//! the interface from the kernel's driver, and closing gives it back. A
//! process that is killed gives nothing back; a replug does.
//!
//! Opening takes write access to the device's file in /dev/bus/usb, which
//! only root has until a udev rule grants it (packaging/linux).

use std::time::Duration;

use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Bulk, ControlIn, ControlOut, In, Interrupt, Out, TransferError};
use nusb::{Device, DeviceInfo, Endpoint, Interface, MaybeFuture, Speed};

use super::{
    FoundDevice, LinkDevice, LinkError, LinkInterface, LinkMethod, NOT_SUPPORTED, PipeInfo, UsbLink, Win32Error,
    nusb_isoch,
};
use crate::usb::{OpenRefusal, UsbCandidate};

/// errno EPERM and EACCES
const NOT_ALLOWED: [u32; 2] = [1, 13];

/// nusb's error; a claim that is not allowed is "other" to nusb
fn link_error(e: nusb::Error) -> LinkError {
    let mut e = LinkError::from(e);
    if e.code.is_some_and(|c| NOT_ALLOWED.contains(&c)) {
        e.refusal = OpenRefusal::PermissionDenied;
    }
    e
}

/// The adapter's identity on Linux, in the form of a Windows instance ID
/// (`USB\VID_0BDA&PID_8771\1-4.2`), as os-host's device list writes it too.
/// The last part is the port's name in sysfs (bus and port chain): it stays
/// over a replug and a restart, and no serial number ends up in the log.
fn instance_id(vid: u16, pid: u16, port: &str) -> String {
    format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\{port}")
}

/// Adapters through usbfs
#[derive(Debug, Clone, Copy, Default)]
pub struct UsbFsLink;

impl UsbLink for UsbFsLink {
    type Token = DeviceInfo;
    type Device = Device;

    /// The method that goes through nusb, on every OS
    fn method(&self) -> LinkMethod {
        LinkMethod::WinUsb
    }

    fn driver_name(&self) -> &'static str {
        "usbfs"
    }

    /// No driver to assign: a claim takes the interface from the one it has
    fn accepts(&self, _candidate: &UsbCandidate) -> bool {
        true
    }

    fn claim_hint(&self, refusal: OpenRefusal) -> String {
        match refusal {
            OpenRefusal::Busy => " (another program is using the adapter)".into(),
            _ => String::new(),
        }
    }

    fn list(&self) -> Result<Vec<FoundDevice<DeviceInfo>>, String> {
        let devices = nusb::list_devices().wait().map_err(|e| e.to_string())?;
        Ok(devices
            .map(|info| {
                let port = info.sysfs_path().file_name().unwrap_or_default().to_string_lossy();
                FoundDevice {
                    vid: info.vendor_id(),
                    pid: info.product_id(),
                    instance_id: instance_id(info.vendor_id(), info.product_id(), &port),
                    driver: None,
                    product: info.product_string().map(str::to_owned),
                    class: (info.class(), info.subclass(), info.protocol()),
                    interfaces: info
                        .interfaces()
                        .map(|i| (i.interface_number(), i.class(), i.subclass(), i.protocol()))
                        .collect(),
                    location: format!("bus {}, port chain {:?}", info.busnum(), info.port_chain()),
                    token: info,
                }
            })
            .collect())
    }

    fn open(&self, device: &FoundDevice<DeviceInfo>) -> Result<Device, LinkError> {
        let opened = device.token.open().wait().map_err(link_error)?;
        // One that is not configured has no interfaces to claim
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

    /// Takes the interface from the system's Bluetooth driver, if that has
    /// it. nusb gives it back when the last user of the interface is gone.
    fn claim_interface(&self, number: u8) -> Result<Interface, LinkError> {
        self.detach_and_claim_interface(number).wait().map_err(link_error)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::UsbSelector;

    #[test]
    fn the_identity_works_as_a_selector() {
        let id = instance_id(0x0BDA, 0x8771, "1-4.2");
        assert_eq!(id, r"USB\VID_0BDA&PID_8771\1-4.2");
        assert_eq!(UsbSelector::from_arg(&id).unwrap().instance_id, Some(id));
    }

    /// A build machine may have no USB at all: an error or a list, no panic
    #[test]
    fn devices_are_listed_without_access_to_them() {
        for d in UsbFsLink.list().unwrap_or_default() {
            assert!(d.instance_id.starts_with(r"USB\VID_"));
        }
    }
}
