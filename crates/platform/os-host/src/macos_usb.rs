//! The USB devices as IOKit's registry describes them, through nusb's list:
//! no device is opened or woken. What is made of that list is plain values,
//! and its tests run on every system.
//!
//! A Bluetooth adapter counts as on WinUSB (`DriverKind::WinUsb`: BlueCaster
//! can open it), as on Linux: there is no driver to assign. Whether macOS'
//! own Bluetooth has it shows only when the transport opens it
//! (hci-transport's `usb_link::iokit`).
//!
//! The registry's list has no endpoints. An adapter of the vendor class
//! (FF/01/01) is therefore known by its USB ID alone, from the core's tables.

use std::collections::HashMap;
use std::hash::Hash;

use driver_info::node::DevNodeStatus;
use driver_info::usb::{UsbClass, UsbDevice, UsbNode};
use driver_info::{DriverInfo, DriverKind};
use os_api::adapters::AdapterEvent;

/// What the list tells of a device. Not its serial number, which is
/// personal.
#[derive(Debug, Clone, Default)]
pub(crate) struct Listed {
    pub(crate) vid: u16,
    pub(crate) pid: u16,
    /// IOKit's location ID: the bus in the first byte, then one hex digit
    /// for the port on each hub on the way, zeros after the last
    pub(crate) location: u32,
    pub(crate) class: (u8, u8, u8),
    /// Number and class of each interface
    pub(crate) interfaces: Vec<(u8, (u8, u8, u8))>,
    pub(crate) product: Option<String>,
    pub(crate) manufacturer: Option<String>,
}

#[cfg(target_os = "macos")]
impl From<&nusb::DeviceInfo> for Listed {
    fn from(d: &nusb::DeviceInfo) -> Listed {
        Listed {
            vid: d.vendor_id(),
            pid: d.product_id(),
            location: d.location_id(),
            class: (d.class(), d.subclass(), d.protocol()),
            interfaces: d
                .interfaces()
                .map(|i| (i.interface_number(), (i.class(), i.subclass(), i.protocol())))
                .collect(),
            product: d.product_string().map(str::to_owned),
            manufacturer: d.manufacturer_string().map(str::to_owned),
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn list() -> Result<Vec<Listed>, nusb::Error> {
    use nusb::MaybeFuture as _;
    Ok(nusb::list_devices().wait()?.map(|d| Listed::from(&d)).collect())
}

/// Each device's instance ID with the serial number it tells
#[cfg(target_os = "macos")]
pub(crate) fn serials() -> Result<Vec<(String, String)>, nusb::Error> {
    use nusb::MaybeFuture as _;
    let of = |d: nusb::DeviceInfo| Some((instance_id(&Listed::from(&d)), d.serial_number()?.trim().to_owned()));
    Ok(nusb::list_devices().wait()?.filter_map(of).filter(|(_, serial)| !serial.is_empty()).collect())
}

/// The bits of a location ID that name ports
const PORTS: u32 = 0x00FF_FFFF;

/// A USB controller's own hub, on no port
fn is_root(location: u32) -> bool {
    location & PORTS == 0
}

/// The device's identity, as hci-transport's macOS link writes it: the
/// selector and the settings find the adapter by it
fn instance_id(d: &Listed) -> String {
    format!(r"USB\VID_{:04X}&PID_{:04X}\{:08X}", d.vid, d.pid, d.location)
}

fn root_hub_id(location: u32) -> String {
    format!(r"USB\ROOT_HUB\{:08X}", location & !PORTS)
}

/// The location of the hub a device is on: its own without the last port
fn hub_of(location: u32) -> u32 {
    let digits_after = (location & PORTS).trailing_zeros() / 4;
    location & !(0xF << (4 * digits_after))
}

fn usb_class((class, subclass, protocol): (u8, u8, u8)) -> UsbClass {
    UsbClass { class, subclass, protocol }
}

fn device(d: &Listed) -> UsbDevice {
    let mut interfaces = d.interfaces.clone();
    interfaces.sort_by_key(|i| i.0);
    let interfaces: Vec<UsbClass> = interfaces.into_iter().map(|i| usb_class(i.1)).collect();
    // 00 and EF: the interfaces say what it is
    let own_class = Some(usb_class(d.class)).filter(|c| !matches!(c.class, 0x00 | 0xEF));
    let bluetooth = own_class == Some(UsbClass::BLUETOOTH) || interfaces.first() == Some(&UsbClass::BLUETOOTH);
    let single = match interfaces.as_slice() {
        [only] => Some(*only),
        _ => None,
    };
    let usb_class = own_class.or(single);
    let product = d.product.as_deref().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned);
    UsbDevice {
        instance_id: instance_id(d),
        // Its address is not asked for while it is free: that would take
        // it from macOS' Bluetooth
        device_path: String::new(),
        vid: d.vid,
        pid: d.pid,
        name: product.clone().unwrap_or_else(|| "USB device".into()),
        bus_reported_name: product,
        manufacturer: d.manufacturer.clone().unwrap_or_default(),
        hardware_ids: vec![format!(r"USB\VID_{:04X}&PID_{:04X}", d.vid, d.pid)],
        compatible_ids: if bluetooth { vec![r"USB\Class_E0&SubClass_01&Prot_01".into()] } else { Vec::new() },
        usb_class,
        function_classes: if usb_class.is_none() { interfaces } else { Vec::new() },
        // The list does not tell which driver a device has
        driver: DriverInfo::default(),
        driver_kind: if bluetooth { DriverKind::WinUsb } else { DriverKind::None },
        problem_code: None,
        probe: None,
        status: DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() },
        functions: Vec::new(),
    }
}

/// Every USB device but the controllers' own hubs, in a steady order
pub(crate) fn devices(mut listed: Vec<Listed>) -> Vec<UsbDevice> {
    listed.sort_by_key(|d| d.location);
    listed.iter().filter(|d| !is_root(d.location)).map(device).collect()
}

/// Every USB device with the hub it is on
pub(crate) fn nodes(mut listed: Vec<Listed>) -> Vec<UsbNode> {
    listed.sort_by_key(|d| d.location);
    let hub = |location: u32| {
        if is_root(location) {
            Some(root_hub_id(location))
        } else {
            listed.iter().find(|d| d.location == location).map(instance_id)
        }
    };
    listed
        .iter()
        .filter(|d| !is_root(d.location))
        .map(|d| UsbNode {
            instance_id: instance_id(d),
            vid: d.vid,
            pid: d.pid,
            hub: hub(hub_of(d.location)),
            root_hub: Some(root_hub_id(d.location)),
        })
        .collect()
}

/// The present devices by the key their notifications name them with
/// (nusb's `DeviceId`: the registry entry, new at every plug). The one of a
/// removal has nothing but that key.
#[derive(Debug)]
pub(crate) struct Present<Id>(HashMap<Id, String>);

impl<Id: Copy + Eq + Hash> Present<Id> {
    /// Those listed as the watch starts
    pub(crate) fn new(listed: impl IntoIterator<Item = (Id, Listed)>) -> Present<Id> {
        Present(listed.into_iter().map(|(id, d)| (id, instance_id(&d))).collect())
    }

    /// The events of a device that arrived. nusb tells of arrivals before
    /// removals, so one that was replugged at once may arrive while it is
    /// still here under its old key: it left first.
    pub(crate) fn arrived(&mut self, id: Id, device: &Listed) -> Vec<AdapterEvent> {
        let instance_id = instance_id(device);
        let before = self.0.len();
        self.0.retain(|known, name| *known == id || *name != instance_id);
        let mut events = Vec::new();
        if self.0.len() < before {
            events.push(event(false, instance_id.clone()));
        }
        self.0.insert(id, instance_id.clone());
        events.push(event(true, instance_id));
        events
    }

    /// The event of a device that left. None: not known, or told of already
    /// by [`Self::arrived`].
    pub(crate) fn left(&mut self, id: Id) -> Option<AdapterEvent> {
        self.0.remove(&id).map(|instance_id| event(false, instance_id))
    }
}

/// Of any USB device: macOS binds no driver of BlueCaster's to an adapter,
/// and lends none of its own
fn event(arrived: bool, instance_id: String) -> AdapterEvent {
    AdapterEvent { arrived, bound: false, system_driver: false, instance_id }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUETOOTH: (u8, u8, u8) = (0xE0, 1, 1);

    fn listed(vid: u16, pid: u16, location: u32, class: (u8, u8, u8), interfaces: &[(u8, u8, u8)]) -> Listed {
        let interfaces = (0..).zip(interfaces.iter().copied()).collect();
        Listed { vid, pid, location, class, interfaces, ..Listed::default() }
    }

    #[test]
    fn adapters_are_told_from_other_devices() {
        let mut two = listed(0x0E8D, 0x7925, 0x0130_0000, (0xEF, 2, 1), &[BLUETOOTH, BLUETOOTH]);
        two.interfaces.reverse();
        two.product = Some(" An adapter ".into());
        let found = devices(vec![
            two,
            listed(0x0A12, 0x0001, 0x0142_0000, BLUETOOTH, &[BLUETOOTH]),
            // Not configured: no interfaces
            listed(0x0BDA, 0x8771, 0x0150_0000, BLUETOOTH, &[]),
            // The vendor class, a serial cable, a phone with several functions
            listed(0x1234, 0x5678, 0x0160_0000, (0xFF, 1, 1), &[(0xFF, 1, 1)]),
            listed(0x067B, 0x2303, 0x0170_0000, (0, 0, 0), &[(0xFF, 0, 0)]),
            listed(0x18D1, 0x4EE2, 0x0180_0000, (0, 0, 0), &[(6, 1, 1), (0xFF, 0x42, 1)]),
            listed(0x05AC, 0x8007, 0x0100_0000, (9, 0, 1), &[(9, 0, 0)]),
        ]);
        let kinds: Vec<_> = found.iter().map(|d| (d.pid, d.driver_kind, d.says_bluetooth())).collect();
        assert_eq!(
            kinds,
            [
                (0x7925, DriverKind::WinUsb, true),
                (0x0001, DriverKind::WinUsb, true),
                (0x8771, DriverKind::WinUsb, true),
                (0x5678, DriverKind::None, false),
                (0x2303, DriverKind::None, false),
                (0x4EE2, DriverKind::None, false),
            ]
        );
        assert!(!found[0].other_class());
        assert_eq!(found[0].display_name(), "An adapter");
        // As hci-transport's test of its own has it
        assert_eq!(found[2].instance_id, r"USB\VID_0BDA&PID_8771\01500000");
        assert_eq!(found[3].usb_class, Some(UsbClass::VENDOR_BLUETOOTH));
        assert!(!found[3].other_class());
        assert!(found[5].other_class());
        assert!(found.iter().all(|d| !d.in_use()));

        // A network adapter: neither configuration says Bluetooth
        for class in [(0xFF, 0xFF, 0), (2, 6, 0)] {
            let network = &devices(vec![listed(0x0BDA, 0x8152, 0x0190_0000, (0, 0, 0), &[class])])[0];
            assert!(!network.looks_like_bluetooth());
        }
    }

    #[test]
    fn a_removal_names_the_device_that_was_there() {
        let adapter = listed(0x0BDA, 0x8771, 0x0142_0000, BLUETOOTH, &[]);
        let stick = listed(0x0781, 0x5567, 0x0143_0000, (0, 0, 0), &[]);
        let id = r"USB\VID_0BDA&PID_8771\01420000";
        // As the adapter list names it
        assert_eq!(devices(vec![adapter.clone()])[0].instance_id, id);
        let told = |arrived| event(arrived, id.into());

        let mut present = Present::new([(1u64, adapter.clone()), (2, stick)]);
        assert_eq!(present.left(1), Some(told(false)));
        assert_eq!(present.left(1), None);
        assert_eq!(present.left(9), None, "never seen");
        assert_eq!(present.arrived(3, &adapter), [told(true)]);
        // In the list and told of, too: it came between the two
        assert_eq!(present.arrived(3, &adapter), [told(true)]);
        // Replugged: the arrival is told first
        assert_eq!(present.arrived(4, &adapter), [told(false), told(true)]);
        assert_eq!(present.left(3), None);
        assert_eq!(present.left(4), Some(told(false)));
        assert_eq!(present.0.len(), 1);
    }

    #[test]
    fn devices_know_their_hub() {
        let hub = (9, 0, 2);
        let nodes = nodes(vec![
            listed(0x0A12, 0x0001, 0x0142_0000, BLUETOOTH, &[]),
            listed(0x05E3, 0x0610, 0x0140_0000, hub, &[]),
            // On a hub that is not in the list
            listed(0x046D, 0xC52B, 0x0251_0000, (0, 0, 0), &[]),
        ]);
        assert_eq!(nodes[0].hub.as_deref(), Some(r"USB\ROOT_HUB\01000000"));
        assert!(driver_info::usb::is_root_hub(nodes[0].hub.as_deref().unwrap()));
        assert_eq!(nodes[1].hub.as_deref(), Some(r"USB\VID_05E3&PID_0610\01400000"));
        assert_eq!(nodes[1].root_hub, nodes[0].hub);
        assert_eq!((nodes[2].hub.as_deref(), nodes[2].root_hub.as_deref()), (None, Some(r"USB\ROOT_HUB\02000000")));
        // Six hubs deep
        assert_eq!(hub_of(0x0112_3456), 0x0112_3450);
    }
}
