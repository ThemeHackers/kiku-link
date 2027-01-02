//! A present USB device that may be a Bluetooth adapter, and what its IDs,
//! classes and driver say about that. Which VID:PID are which chips is
//! bt-chips' table; nothing here knows chips.

use crate::node::{DevNodeStatus, UsbFunction};
use crate::{DriverInfo, DriverKind};

/// Interface class / subclass / protocol of a USB device or interface
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbClass {
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

impl UsbClass {
    /// E0/01/01: Bluetooth programming interface (the standard class)
    pub const BLUETOOTH: UsbClass = UsbClass { class: 0xE0, subclass: 0x01, protocol: 0x01 };
    /// FF/01/01: vendor class some Broadcom-based adapters report
    pub const VENDOR_BLUETOOTH: UsbClass = UsbClass { class: 0xFF, subclass: 0x01, protocol: 0x01 };
}

impl std::fmt::Display for UsbClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02X}/{:02X}/{:02X}", self.class, self.subclass, self.protocol)
    }
}

/// Interface 0 as WinUSB reports it (only for WinUSB-bound devices)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceProbe {
    pub class: UsbClass,
    pub num_endpoints: u8,
    /// Interrupt IN (events), bulk IN and bulk OUT (ACL data) are present
    pub hci_endpoints: bool,
}

/// One present USB device
#[derive(Debug, Clone)]
pub struct UsbDevice {
    /// e.g. `USB\VID_0BDA&PID_8771\00E04C239987`; what the driver module and
    /// the helper take to name the device
    pub instance_id: String,
    /// Path of its GUID_DEVINTERFACE_USB_DEVICE interface (for CreateFile);
    /// empty for a device without an active one (its driver failed)
    pub device_path: String,
    pub vid: u16,
    pub pid: u16,
    /// FriendlyName, else the device description
    pub name: String,
    /// The product string the device itself reports, if any
    pub bus_reported_name: Option<String>,
    pub manufacturer: String,
    pub hardware_ids: Vec<String>,
    pub compatible_ids: Vec<String>,
    /// From the compatible IDs (`USB\Class_E0&SubClass_01&Prot_01`)
    pub usb_class: Option<UsbClass>,
    /// A composite device (`USB\COMPOSITE`): the classes of its functions'
    /// device nodes (the `MI_xx` children), from their compatible IDs
    pub function_classes: Vec<UsbClass>,
    pub driver: DriverInfo,
    pub driver_kind: DriverKind,
    /// Device Manager's problem code (28 = no driver, ...), None if fine
    pub problem_code: Option<u32>,
    /// WinUSB-bound devices only: interface 0, or why it could not be
    /// read ("open failed (error 5)" = another program uses the adapter)
    pub probe: Option<Result<InterfaceProbe, String>>,
    /// Device Manager's status: started, restart pending, the problem code
    /// (`problem_code` is its `problem`)
    pub status: DevNodeStatus,
    /// A composite device (`USB\COMPOSITE`): its functions (the `MI_xx`
    /// children) with their own drivers; empty for other devices
    pub functions: Vec<UsbFunction>,
}

impl UsbDevice {
    /// A function of this composite device on WinUSB while the device
    /// itself is not: WinUSB was given to one interface (Zadig's "List All
    /// Devices" lists them) instead of the device BlueCaster opens (issue
    /// #674). The first such function. BlueCaster's own driver on a
    /// function counts the same.
    pub fn winusb_function(&self) -> Option<&UsbFunction> {
        if self.driver_kind.is_bluecaster() {
            return None;
        }
        self.functions.iter().find(|f| f.driver_kind.is_bluecaster())
    }

    /// The name to show: the product string the device reports, else
    /// FriendlyName / description. FriendlyName can be stale: a vendor
    /// driver's INF writes it and switching to WinUSB leaves it behind
    /// (a UB500 showed "TP-TP+ UB500 Adapter").
    pub fn display_name(&self) -> &str {
        self.bus_reported_name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&self.name)
    }

    /// The compatible IDs name the Bluetooth class (E0/01/01), whatever
    /// driver owns the device
    pub fn has_bluetooth_compat_id(&self) -> bool {
        self.compatible_ids.iter().any(|id| id.to_ascii_uppercase().starts_with(r"USB\CLASS_E0&SUBCLASS_01&PROT_01"))
    }

    /// Interface 0, read through WinUSB, is Bluetooth: Some(false) for the
    /// standard class, Some(true) for the vendor class FF/01/01 with the
    /// HCI endpoints (BTstack then needs the VID:PID registered), None if
    /// not Bluetooth or not probed
    pub fn winusb_bluetooth(&self) -> Option<bool> {
        match &self.probe {
            Some(Ok(p)) if p.class == UsbClass::BLUETOOTH => Some(false),
            Some(Ok(p)) if p.class == UsbClass::VENDOR_BLUETOOTH && p.hci_endpoints => Some(true),
            _ => None,
        }
    }

    /// Windows could not read the device's descriptors: it lists it under
    /// its placeholder VID 0000 ("Unknown USB Device (Device Descriptor
    /// Request Failed)") with a problem code. A chip whose firmware hung
    /// stays so until it loses power (issue #86)
    pub fn unreadable(&self) -> bool {
        self.vid == 0 && self.problem_code.is_some()
    }

    /// WinUSB refused to open the device for the probe: another program
    /// (v1, another BlueCaster) holds it
    pub fn in_use(&self) -> bool {
        matches!(&self.probe, Some(Err(e)) if e.starts_with("open failed (error 5)"))
    }

    /// The device node which is a USB hub: USB class = 09,  
    /// compatible ID = `USB\USBxx_HUB` (what usbhub3's nodes carry instead
    /// of a class triple), hub service, a root hub's instance ID.
    pub fn is_hub(&self) -> bool {
        if self.usb_class.is_some_and(|c| c.class == 0x09) {
            return true;
        }
        if self.compatible_ids.iter().any(|id| {
            let u = id.to_ascii_uppercase();
            u.strip_prefix(r"USB\USB").is_some_and(|rest| rest.ends_with("_HUB"))
        }) {
            return true;
        }
        // usbhub / usbhub2 / usbhub3 / usbhub4
        let service = self.driver.service.to_ascii_lowercase();
        if service.starts_with("usbhub") {
            return true;
        }
        is_root_hub(&self.instance_id)
    }

    /// Worth listing as a possible adapter: WinUSB-bound, Bluetooth class
    /// or compatible ID, or Windows' Bluetooth setup class. A vendor-class
    /// adapter without a driver is caught only by a VID known to bt-host's
    /// chip table, which the caller adds.
    pub fn looks_like_bluetooth(&self) -> bool {
        self.driver_kind.is_bluecaster() || self.says_bluetooth()
    }

    /// The device itself or its driver says Bluetooth: the Bluetooth class
    /// or compatible ID, Windows' Bluetooth setup class, or interface 0 read
    /// through WinUSB. WinUSB alone does not: Windows puts it on other
    /// devices too (a USB-C dock's Billboard Device, class 11).
    pub fn says_bluetooth(&self) -> bool {
        self.driver_kind == DriverKind::Bluetooth
            // BlueCaster's own driver runs Bluetooth adapters only
            || self.driver_kind == DriverKind::OwnDriver
            || self.has_bluetooth_compat_id()
            || self.usb_class == Some(UsbClass::BLUETOOTH)
            || self.winusb_bluetooth().is_some()
    }

    /// The device says it is something else: its class (or, composite,
    /// every function's) is one no Bluetooth adapter has (audio, HID,
    /// storage, a phone's MTP or ADB, ...). A chip maker's VID alone then
    /// does not make it an adapter: a CSR headset charging, a MediaTek phone.
    /// No class known, the vendor class or any Bluetooth function: false.
    pub fn other_class(&self) -> bool {
        if self.is_hub() {
            return true;
        }
        if self.has_bluetooth_compat_id() || self.function_classes.contains(&UsbClass::BLUETOOTH) {
            return false;
        }
        match self.usb_class {
            Some(c) => !c.may_be_bluetooth(),
            None => !self.function_classes.is_empty() && self.function_classes.iter().all(|c| !c.may_be_bluetooth()),
        }
    }
}

impl UsbDevice {
    /// Another vendor's driver owns a vendor-class device that does not
    /// say Bluetooth (FF/01/01): a chip's debug or update interface, such
    /// as Qualcomm's "USB Debug Interface" (0A12:4000) of an audio dongle.
    /// A chip maker's VID then does not make it an adapter.
    pub fn vendor_function(&self) -> bool {
        self.driver_kind == DriverKind::Other
            && matches!(self.usb_class, Some(c) if c.class == 0xFF && c != UsbClass::VENDOR_BLUETOOTH)
    }
}

impl UsbClass {
    /// A class a Bluetooth adapter may report: Bluetooth (E0), or the vendor
    /// class (FF) some report instead, but not Android's debug interface on
    /// it (FF/42: ADB, fastboot)
    pub fn may_be_bluetooth(self) -> bool {
        match self.class {
            0xE0 => true,
            0xFF => self.subclass != 0x42,
            // Miscellaneous / application-specific: unclear, kept
            0xEF | 0xFE => true,
            _ => false,
        }
    }
}

/// VID and PID from an instance ID or device path (`VID_0BDA&PID_8771`,
/// either case)
pub fn parse_vid_pid(s: &str) -> Option<(u16, u16)> {
    let upper = s.to_ascii_uppercase();
    let hex4 = |tag: &str| -> Option<u16> {
        let at = upper.find(tag)? + tag.len();
        u16::from_str_radix(upper.get(at..at + 4)?, 16).ok()
    };
    Some((hex4("VID_")?, hex4("PID_")?))
}

/// The class triple of a compatible ID `USB\Class_E0&SubClass_01&Prot_01`
/// (None for `USB\Class_E0&SubClass_01`, `USB\COMPOSITE`, ...)
pub fn parse_usb_class_id(id: &str) -> Option<UsbClass> {
    let upper = id.to_ascii_uppercase();
    let rest = upper.strip_prefix(r"USB\CLASS_")?;
    let mut parts = rest.split('&');
    let class = u8::from_str_radix(parts.next()?, 16).ok()?;
    let subclass = u8::from_str_radix(parts.next()?.strip_prefix("SUBCLASS_")?, 16).ok()?;
    let protocol = u8::from_str_radix(parts.next()?.strip_prefix("PROT_")?, 16).ok()?;
    Some(UsbClass { class, subclass, protocol })
}

/// A present USB device (not one function of a composite device) and the
/// hub it is plugged into
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbNode {
    /// `USB\VID_046D&PID_C52B\...`: never shown, it may end in a serial number
    pub instance_id: String,
    pub vid: u16,
    pub pid: u16,
    /// The hub's instance ID (`USB\ROOT_HUB30\...` for the PC's own ports)
    pub hub: Option<String>,
    /// The root hub above it (the USB controller's): the hub itself for a
    /// device on the PC's own ports
    pub root_hub: Option<String>,
}

/// `USB\ROOT_HUB30\...`, `USB\ROOT_HUB20\...`: a USB controller's own hub
pub fn is_root_hub(instance_id: &str) -> bool {
    instance_id.get(..12).is_some_and(|p| p.eq_ignore_ascii_case(r"USB\ROOT_HUB"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_hubs_are_told_apart() {
        assert!(is_root_hub(r"USB\ROOT_HUB30\4&1A2B3C4D&0&0"));
        assert!(is_root_hub(r"usb\root_hub20\4&1"));
        assert!(!is_root_hub(r"USB\VID_05E3&PID_0610\5&1"));
        assert!(!is_root_hub(r"USB\ROOT"));
    }

    #[test]
    fn vid_pid_from_ids_and_paths() {
        assert_eq!(parse_vid_pid(r"USB\VID_0BDA&PID_8771\00E04C239987"), Some((0x0BDA, 0x8771)));
        assert_eq!(
            parse_vid_pid(r"\\?\usb#vid_2357&pid_0604#00e04c000001#{a5dcbf10-6530-11d2-901f-00c04fb951ed}"),
            Some((0x2357, 0x0604))
        );
        assert_eq!(parse_vid_pid(r"USB\ROOT_HUB30\4&1234"), None);
        assert_eq!(parse_vid_pid(r"USB\VID_0BDA&PID_87"), None);
    }

    #[test]
    fn class_from_compatible_ids() {
        assert_eq!(parse_usb_class_id(r"USB\Class_E0&SubClass_01&Prot_01"), Some(UsbClass::BLUETOOTH));
        assert_eq!(parse_usb_class_id(r"USB\Class_ff&SubClass_01&Prot_01"), Some(UsbClass::VENDOR_BLUETOOTH));
        assert_eq!(parse_usb_class_id(r"USB\Class_E0&SubClass_01"), None);
        assert_eq!(parse_usb_class_id(r"USB\COMPOSITE"), None);
        assert_eq!(UsbClass::BLUETOOTH.to_string(), "E0/01/01");
    }

    #[test]
    fn other_classes_are_told_apart() {
        let class = |id: &str| parse_usb_class_id(id).unwrap();
        let mut d = UsbDevice {
            instance_id: r"USB\VID_0A12&PID_1243\1".into(),
            device_path: String::new(),
            vid: 0x0A12,
            pid: 0x1243,
            name: String::new(),
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: vec![],
            compatible_ids: vec![],
            usb_class: None,
            function_classes: vec![],
            driver: DriverInfo::default(),
            driver_kind: DriverKind::None,
            problem_code: None,
            probe: None,
            status: DevNodeStatus::default(),
            functions: vec![],
        };
        // Nothing known, the vendor class (a BT400): may be an adapter
        assert!(!d.other_class());
        d.usb_class = Some(UsbClass::VENDOR_BLUETOOTH);
        assert!(!d.other_class());
        // A CSR headset charging (HID), a phone in MTP mode, mass storage
        for id in [
            r"USB\Class_03&SubClass_00&Prot_00",
            r"USB\Class_06&SubClass_01&Prot_01",
            r"USB\Class_08&SubClass_06&Prot_50",
        ] {
            d.usb_class = Some(class(id));
            assert!(d.other_class(), "{id}");
        }
        // Composite: a phone (MTP + ADB) is something else; a combo card
        // with a Bluetooth function, or a function of unknown kind, is not
        d.usb_class = None;
        d.function_classes =
            vec![class(r"USB\Class_06&SubClass_01&Prot_01"), class(r"USB\Class_FF&SubClass_42&Prot_01")];
        assert!(d.other_class());
        d.function_classes = vec![UsbClass::BLUETOOTH, class(r"USB\Class_E0&SubClass_01&Prot_01")];
        assert!(!d.other_class());
        d.function_classes =
            vec![class(r"USB\Class_03&SubClass_00&Prot_00"), class(r"USB\Class_FF&SubClass_00&Prot_00")];
        assert!(!d.other_class());
        // The Bluetooth compatible ID always wins
        d.function_classes = vec![];
        d.usb_class = Some(class(r"USB\Class_03&SubClass_00&Prot_00"));
        d.compatible_ids = vec![r"USB\Class_E0&SubClass_01&Prot_01".into()];
        assert!(!d.other_class());
    }

    /// A hub is not an adapter, whatever its VID:PID (Broadcom's USB 2.0 Hub
    /// 0A5C:4500 comes in a BCM2046 module)
    #[test]
    fn hubs_are_not_adapters() {
        let mut d = UsbDevice {
            instance_id: r"USB\VID_0A5C&PID_4500\6&d679fee&0&1".into(),
            device_path: String::new(),
            vid: 0x0A5C,
            pid: 0x4500,
            name: "USB Root Hub (USB 3.0)".into(),
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: vec![r"USB\VID_0A5C&PID_4500&REV_0100".into(), r"USB\VID_0A5C&PID_4500".into()],
            compatible_ids: vec![r"USB\USB20_HUB".into()],
            usb_class: None,
            function_classes: vec![],
            driver: DriverInfo { service: "USBHUB3".into(), class_name: "USB".into(), ..Default::default() },
            driver_kind: DriverKind::classify("USBHUB3", "USB"),
            problem_code: None,
            probe: None,
            status: DevNodeStatus::default(),
            functions: vec![],
        };
        assert_eq!(d.driver_kind, DriverKind::Other);
        assert!(d.is_hub());
        assert!(d.other_class(), "a hub is something else");
        assert!(!d.looks_like_bluetooth());
        assert!(!d.says_bluetooth());

        d.compatible_ids.clear();
        d.driver.service = String::new();
        d.usb_class = Some(UsbClass { class: 0x09, subclass: 0x00, protocol: 0x01 });
        assert!(d.is_hub(), "class 09");
        d.usb_class = None;
        d.instance_id = r"USB\ROOT_HUB30\4&1234&0&0".into();
        assert!(d.is_hub(), "root hub");
        d.instance_id = r"USB\VID_0A5C&PID_4500\6&1".into();
        d.compatible_ids = vec![r"USB\USB30_HUB".into()];
        assert!(d.is_hub(), "USB30_HUB");

        let bt = UsbDevice {
            compatible_ids: vec![r"USB\Class_E0&SubClass_01&Prot_01".into()],
            usb_class: Some(UsbClass::BLUETOOTH),
            vid: 0x0A5C,
            pid: 0x21E8,
            ..d
        };
        assert!(!bt.is_hub());
        assert!(!bt.other_class());
    }

    #[test]
    fn devices_on_winusb_or_a_vendor_driver_that_are_no_adapter() {
        let class = |id: &str| parse_usb_class_id(id).unwrap();
        let mut d = UsbDevice {
            instance_id: r"USB\VID_2109&PID_8822\1".into(),
            device_path: String::new(),
            vid: 0x2109,
            pid: 0x8822,
            name: String::new(),
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: vec![],
            compatible_ids: vec![],
            usb_class: Some(class(r"USB\Class_11&SubClass_00&Prot_00")),
            function_classes: vec![],
            driver: DriverInfo::default(),
            driver_kind: DriverKind::WinUsb,
            problem_code: None,
            probe: None,
            status: DevNodeStatus::default(),
            functions: vec![],
        };
        // A USB-C Billboard Device, on WinUSB by Windows: it only looks
        // like an adapter, and says it is something else
        assert!(d.looks_like_bluetooth());
        assert!(!d.says_bluetooth());
        assert!(d.other_class());
        // An adapter put on WinUSB: the Bluetooth or the vendor class
        d.usb_class = Some(UsbClass::BLUETOOTH);
        assert!(d.says_bluetooth());
        d.usb_class = Some(UsbClass::VENDOR_BLUETOOTH);
        assert!(d.looks_like_bluetooth());
        assert!(!d.other_class());
        // Qualcomm's USB Debug Interface: FF/00/00 with its own driver
        d.vid = 0x0A12;
        d.pid = 0x4000;
        d.usb_class = Some(class(r"USB\Class_FF&SubClass_00&Prot_00"));
        d.driver_kind = DriverKind::Other;
        assert!(d.vendor_function());
        // A vendor-class adapter with its vendor's driver, or with none
        d.usb_class = Some(UsbClass::VENDOR_BLUETOOTH);
        assert!(!d.vendor_function());
        d.usb_class = Some(class(r"USB\Class_FF&SubClass_00&Prot_00"));
        d.driver_kind = DriverKind::None;
        assert!(!d.vendor_function());
    }

    /// A UB500 with TP-Link's BTHUSB driver failed (Code 31), as the second
    /// pass lists it: still offered as an adapter
    #[test]
    fn failed_driver_still_looks_like_bluetooth() {
        let driver = DriverInfo {
            service: "BTHUSB".into(),
            inf_name: "oem91.inf".into(),
            class_name: "Bluetooth".into(),
            ..Default::default()
        };
        let mut d = UsbDevice {
            instance_id: r"USB\VID_2357&PID_0604\00E04C000001".into(),
            device_path: String::new(),
            vid: 0x2357,
            pid: 0x0604,
            name: "TP-Link Bluetooth USB Adapter".into(),
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: vec![],
            compatible_ids: vec![r"USB\Class_E0&SubClass_01&Prot_01".into(), r"USB\Class_E0&SubClass_01".into()],
            usb_class: Some(UsbClass::BLUETOOTH),
            function_classes: vec![],
            driver_kind: DriverKind::classify(&driver.service, &driver.class_name),
            driver,
            problem_code: Some(31),
            probe: None,
            status: DevNodeStatus::default(),
            functions: vec![],
        };
        assert_eq!(d.driver_kind, DriverKind::Bluetooth);
        assert!(d.looks_like_bluetooth());
        assert!(!d.unreadable());
        // no driver left at all: the compatible ID still tells
        d.driver = DriverInfo::default();
        d.driver_kind = DriverKind::None;
        assert!(d.looks_like_bluetooth());
        // Windows could not read it: its placeholder VID, Code 43 (issue #86)
        d.instance_id = r"USB\VID_0000&PID_0002\5&2C6E2E2E&0&10".into();
        (d.vid, d.pid) = parse_vid_pid(&d.instance_id).unwrap();
        d.problem_code = Some(43);
        assert!(d.unreadable());
    }

    /// MediaTek's composite adapter (issue #674): WinUSB given to its first
    /// function while the device stays on usbccgp
    #[test]
    fn winusb_on_a_function_instead_of_the_device() {
        let function = |mi: u8, service: &str| UsbFunction {
            instance_id: format!(r"USB\VID_0E8D&PID_0616&MI_{mi:02X}\7&1&0&000{mi}"),
            interface: Some(mi),
            class: Some(UsbClass::BLUETOOTH),
            driver: DriverInfo { service: service.into(), ..Default::default() },
            driver_kind: DriverKind::classify(service, ""),
            status: DevNodeStatus::default(),
        };
        let mut d = UsbDevice {
            instance_id: r"USB\VID_0E8D&PID_0616\000000000".into(),
            device_path: String::new(),
            vid: 0x0E8D,
            pid: 0x0616,
            name: String::new(),
            bus_reported_name: None,
            manufacturer: String::new(),
            hardware_ids: vec![],
            compatible_ids: vec![r"USB\COMPOSITE".into()],
            usb_class: None,
            function_classes: vec![UsbClass::BLUETOOTH],
            driver: DriverInfo { service: "usbccgp".into(), ..Default::default() },
            driver_kind: DriverKind::Other,
            problem_code: None,
            probe: None,
            status: DevNodeStatus::default(),
            functions: vec![function(0, "BTHUSB"), function(1, "BTHUSB")],
        };
        // As Windows sets it up: no confusion
        assert_eq!(d.winusb_function(), None);
        // WinUSB on MI_00
        d.functions[0] = function(0, "WinUSB");
        assert_eq!(d.winusb_function().and_then(|f| f.interface), Some(0));
        // The device itself on WinUSB has no functions any more; if a stale
        // list said otherwise, the device is what counts
        d.driver_kind = DriverKind::WinUsb;
        assert_eq!(d.winusb_function(), None);
        // BlueCaster's own driver on MI_01 counts the same
        d.driver_kind = DriverKind::Other;
        d.functions[0] = function(0, "BTHUSB");
        d.functions[1] = function(1, "BlueCasterUsb");
        assert_eq!(d.winusb_function().map(|f| (f.interface, f.driver_kind)), Some((Some(1), DriverKind::OwnDriver)));
    }
}
