//! The USB devices as sysfs describes them (/sys/bus/usb/devices): read from
//! its files alone, so no device is opened or woken.
//!
//! A Bluetooth adapter counts as on WinUSB (`DriverKind::WinUsb`: BlueCaster
//! can open it) whichever driver the kernel has on it: there is no driver to
//! assign on Linux, the transport takes the interface when it opens the
//! adapter. Whether the user may open it shows only then.

use std::fs;
use std::path::{Path, PathBuf};

use driver_info::node::DevNodeStatus;
use driver_info::usb::{InterfaceProbe, UsbClass, UsbDevice, UsbNode};
use driver_info::{DriverInfo, DriverKind};
use rustix::fs::Access;

/// One folder per device ("1-4.2", "usb1") and per interface ("1-4.2:1.0")
pub(crate) const DEVICES: &str = "/sys/bus/usb/devices";

/// A device's file is `<bus>/<device>` in here, each with three digits
pub(crate) const NODES: &str = "/dev/bus/usb";

/// The driver an interface has while a program holds it
const CLAIMED: &str = "usbfs";

pub(crate) fn text(dir: &Path, name: &str) -> Option<String> {
    let t = fs::read_to_string(dir.join(name)).ok()?;
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

fn hex(dir: &Path, name: &str) -> Option<u16> {
    u16::from_str_radix(&text(dir, name)?, 16).ok()
}

fn class(dir: &Path, prefix: &str) -> Option<UsbClass> {
    let part = |name: &str| hex(dir, &format!("{prefix}{name}")).and_then(|v| u8::try_from(v).ok());
    Some(UsbClass { class: part("Class")?, subclass: part("SubClass")?, protocol: part("Protocol")? })
}

/// The name of the driver that has it
fn driver(dir: &Path) -> Option<String> {
    let target = fs::read_link(dir.join("driver")).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

/// The names of the folders in `dir`, in a steady order
pub(crate) fn folders(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let mut names: Vec<String> = names.collect();
    names.sort();
    names
}

struct Interface {
    number: u16,
    class: UsbClass,
    driver: Option<String>,
    probe: InterfaceProbe,
}

fn interface(dir: &Path) -> Option<Interface> {
    let class = class(dir, "bInterface")?;
    // Type and direction of each endpoint in use
    let pipes: Vec<(u16, bool)> = folders(dir)
        .iter()
        .filter(|n| n.starts_with("ep_"))
        .filter_map(|n| {
            let ep = dir.join(n);
            Some((hex(&ep, "bmAttributes")? & 3, hex(&ep, "bEndpointAddress")? & 0x80 != 0))
        })
        .collect();
    const BULK: u16 = 2;
    const INTERRUPT: u16 = 3;
    let hci_endpoints = [(INTERRUPT, true), (BULK, true), (BULK, false)].iter().all(|p| pipes.contains(p));
    let num_endpoints = hex(dir, "bNumEndpoints").and_then(|n| u8::try_from(n).ok()).unwrap_or(0);
    Some(Interface {
        number: hex(dir, "bInterfaceNumber")?,
        class,
        driver: driver(dir),
        probe: InterfaceProbe { class, num_endpoints, hci_endpoints },
    })
}

/// VID:PID of a device's folder, hubs included
pub(crate) fn ids(dir: &Path) -> Option<(u16, u16)> {
    Some((hex(dir, "idVendor")?, hex(dir, "idProduct")?))
}

/// The device's identity, as hci-transport's Linux link writes it. The port
/// (the folder's name) and no serial number: the log shows it.
pub(crate) fn instance_id((vid, pid): (u16, u16), port: &str) -> String {
    format!(r"USB\VID_{vid:04X}&PID_{pid:04X}\{port}")
}

/// Each device's instance ID with the serial number it tells
pub(crate) fn serials(root: &Path) -> Vec<(String, String)> {
    let of = |port: &String| {
        let dir = root.join(port);
        Some((instance_id(ids(&dir)?, port), text(&dir, "serial")?))
    };
    folders(root).iter().filter(|n| !is_root(n) && !n.contains(':')).filter_map(of).collect()
}

/// "usb1": a USB controller's own hub
fn is_root(name: &str) -> bool {
    name.starts_with("usb")
}

fn device(root: &Path, port: &str, all: &[String]) -> Option<UsbDevice> {
    let dir = root.join(port);
    let (vid, pid) = ids(&dir)?;
    let of_device = format!("{port}:");
    let mut interfaces: Vec<Interface> =
        all.iter().filter(|n| n.starts_with(&of_device)).filter_map(|n| interface(&root.join(n))).collect();
    interfaces.sort_by_key(|i| i.number);
    let first = interfaces.first();
    // 00 and EF: the interfaces say what it is
    let own_class = class(&dir, "bDevice").filter(|c| !matches!(c.class, 0x00 | 0xEF));
    let bluetooth = own_class == Some(UsbClass::BLUETOOTH) || first.is_some_and(|i| i.class == UsbClass::BLUETOOTH);
    let vendor = first.is_some_and(|i| i.class == UsbClass::VENDOR_BLUETOOTH && i.probe.hci_endpoints);
    let service = first.and_then(|i| i.driver.clone()).unwrap_or_default();
    let driver_kind = match (bluetooth || vendor, service.is_empty()) {
        (true, _) => DriverKind::WinUsb,
        (false, true) => DriverKind::None,
        (false, false) => DriverKind::Other,
    };
    let single = match interfaces.as_slice() {
        [only] => Some(only.class),
        _ => None,
    };
    let usb_class = own_class.or(single);
    let probe = first.filter(|_| driver_kind == DriverKind::WinUsb).map(|i| {
        if i.driver.as_deref() == Some(CLAIMED) {
            // Windows' answer for the same: `UsbDevice::in_use` reads it
            Err("open failed (error 5)".to_owned())
        } else {
            Ok(i.probe.clone())
        }
    });
    let product = text(&dir, "product");
    Some(UsbDevice {
        instance_id: instance_id((vid, pid), port),
        // Its address is not asked for while it is free: that would take
        // it from the system's Bluetooth
        device_path: String::new(),
        vid,
        pid,
        name: product.clone().unwrap_or_else(|| "USB device".into()),
        bus_reported_name: product,
        manufacturer: text(&dir, "manufacturer").unwrap_or_default(),
        hardware_ids: vec![format!(r"USB\VID_{vid:04X}&PID_{pid:04X}")],
        compatible_ids: if bluetooth { vec![r"USB\Class_E0&SubClass_01&Prot_01".into()] } else { Vec::new() },
        usb_class,
        function_classes: if usb_class.is_none() { interfaces.iter().map(|i| i.class).collect() } else { Vec::new() },
        driver: DriverInfo { service, ..Default::default() },
        driver_kind,
        problem_code: None,
        probe,
        status: DevNodeStatus { present: true, started: true, driver_loaded: true, ..Default::default() },
        functions: Vec::new(),
    })
}

/// Every USB device but the controllers' own hubs; none where there is no
/// sysfs
pub(crate) fn devices(root: &Path) -> Vec<UsbDevice> {
    let all = folders(root);
    all.iter().filter(|n| !n.contains(':') && !is_root(n)).filter_map(|n| device(root, n, &all)).collect()
}

/// The file in `nodes` (/dev/bus/usb) a program opens the device by
fn node(root: &Path, nodes: &Path, instance_id: &str) -> Option<PathBuf> {
    let (_, port) = instance_id.rsplit_once('\\')?;
    // The port comes from outside: a folder's name, never a path
    let port = folders(root).into_iter().find(|n| n == port)?;
    let number = |name: &str| text(&root.join(&port), name)?.parse::<u16>().ok();
    Some(nodes.join(format!("{:03}", number("busnum")?)).join(format!("{:03}", number("devnum")?)))
}

/// Whether the user may open the device, by its file's permissions alone.
/// None: there is no such device.
pub(crate) fn may_open(root: &Path, nodes: &Path, instance_id: &str) -> Option<bool> {
    let node = node(root, nodes, instance_id)?;
    Some(rustix::fs::access(&node, Access::READ_OK | Access::WRITE_OK).is_ok())
}

/// The folder of the hub `port` is on: "1-4.2" is on "1-4", which is on
/// "usb1"
fn hub_of(port: &str) -> Option<String> {
    match port.rsplit_once('.') {
        Some((hub, _)) => Some(hub.to_owned()),
        None => Some(format!("usb{}", port.split_once('-')?.0)),
    }
}

/// Every USB device with the hub it is on
pub(crate) fn nodes(root: &Path) -> Vec<UsbNode> {
    let id = |name: &str| {
        if is_root(name) {
            Some(format!(r"USB\ROOT_HUB\{name}"))
        } else {
            Some(instance_id(ids(&root.join(name))?, name))
        }
    };
    folders(root)
        .iter()
        .filter(|n| !n.contains(':') && !is_root(n))
        .filter_map(|n| {
            let (vid, pid) = ids(&root.join(n))?;
            Some(UsbNode {
                instance_id: instance_id((vid, pid), n),
                vid,
                pid,
                hub: hub_of(n).and_then(|h| id(&h)),
                root_hub: n.split_once('-').and_then(|(bus, _)| id(&format!("usb{bus}"))),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Sys(PathBuf);

    impl Drop for Sys {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Sys {
        fn new(name: &str) -> Sys {
            let dir = std::env::temp_dir().join(format!("bluecaster-usb-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Sys(dir)
        }

        fn files(&self, folder: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(folder);
            fs::create_dir_all(&dir).unwrap();
            for (name, value) in files {
                fs::write(dir.join(name), format!("{value}\n")).unwrap();
            }
        }

        fn device(&self, port: &str, vid: &str, pid: &str, class: [&str; 3]) {
            let [c, s, p] = class;
            let files = [("idVendor", vid), ("idProduct", pid), ("serial", "SECRET42"), ("product", " An adapter")];
            self.files(port, &files);
            self.files(port, &[("bDeviceClass", c), ("bDeviceSubClass", s), ("bDeviceProtocol", p)]);
        }

        /// With the endpoints of HCI, or of none
        fn interface(&self, name: &str, class: [&str; 3], hci: bool, driver: &str) {
            let [c, s, p] = class;
            let number = format!("0{}", name.rsplit_once('.').unwrap().1);
            self.files(name, &[("bInterfaceNumber", &number), ("bNumEndpoints", if hci { "03" } else { "00" })]);
            self.files(name, &[("bInterfaceClass", c), ("bInterfaceSubClass", s), ("bInterfaceProtocol", p)]);
            if hci {
                for (address, kind) in [("81", "03"), ("82", "02"), ("02", "02")] {
                    let files = [("bEndpointAddress", address), ("bmAttributes", kind)];
                    self.files(&format!("{name}/ep_{address}"), &files);
                }
            }
            if !driver.is_empty() {
                symlink(format!("../../../bus/usb/drivers/{driver}"), self.0.join(name).join("driver")).unwrap();
            }
        }
    }

    const BLUETOOTH: [&str; 3] = ["e0", "01", "01"];

    #[test]
    fn a_devices_serial_number_is_read_by_its_port() {
        let sys = Sys::new("serials");
        sys.device("usb1", "1d6b", "0002", ["09", "00", "01"]);
        sys.device("1-4.2", "0a12", "0001", BLUETOOTH);
        sys.interface("1-4.2:1.0", BLUETOOTH, true, "");
        // One without a serial number
        sys.files("1-5", &[("idVendor", "0e8d"), ("idProduct", "7925")]);
        assert_eq!(serials(&sys.0), [(r"USB\VID_0A12&PID_0001\1-4.2".to_owned(), "SECRET42".to_owned())]);
    }

    #[test]
    fn adapters_are_told_from_other_devices() {
        let sys = Sys::new("list");
        sys.device("usb1", "1d6b", "0002", ["09", "00", "01"]);
        // Class on the device; one with the class on its interfaces only,
        // which a program has open
        sys.device("1-4.2", "0a12", "0001", BLUETOOTH);
        sys.interface("1-4.2:1.0", BLUETOOTH, true, "somedriver");
        sys.interface("1-4.2:1.1", BLUETOOTH, false, "somedriver");
        sys.device("1-5", "0e8d", "7925", ["ef", "02", "01"]);
        sys.interface("1-5:1.0", BLUETOOTH, true, "usbfs");
        // The vendor class, with the pipes of HCI and without
        sys.device("1-6", "0b05", "17cb", ["ff", "01", "01"]);
        sys.interface("1-6:1.0", ["ff", "01", "01"], true, "");
        sys.device("1-7", "1234", "5678", ["ff", "01", "01"]);
        sys.interface("1-7:1.0", ["ff", "01", "01"], false, "");
        // A serial cable has the same pipes
        sys.device("1-8", "067b", "2303", ["00", "00", "00"]);
        sys.interface("1-8:1.0", ["ff", "00", "00"], true, "serial");

        let found = devices(&sys.0);
        let kinds: Vec<_> = found.iter().map(|d| (d.pid, d.driver_kind, d.says_bluetooth(), d.in_use())).collect();
        assert_eq!(
            kinds,
            [
                (0x0001, DriverKind::WinUsb, true, false),
                (0x7925, DriverKind::WinUsb, true, true),
                (0x17CB, DriverKind::WinUsb, true, false),
                (0x5678, DriverKind::None, false, false),
                (0x2303, DriverKind::Other, false, false),
            ]
        );
        assert_eq!(found[0].instance_id, r"USB\VID_0A12&PID_0001\1-4.2");
        assert_eq!(found[0].display_name(), "An adapter");
        assert_eq!(found[2].winusb_bluetooth(), Some(true));
        assert!(!format!("{found:?}").contains("SECRET42"), "a serial number is personal");
    }

    #[test]
    fn devices_know_their_hub() {
        let sys = Sys::new("hubs");
        sys.device("usb1", "1d6b", "0002", ["09", "00", "01"]);
        sys.device("1-4", "05e3", "0610", ["09", "00", "01"]);
        sys.device("1-4.2", "0a12", "0001", BLUETOOTH);
        let nodes = nodes(&sys.0);
        assert_eq!(nodes[0].hub.as_deref(), Some(r"USB\ROOT_HUB\usb1"));
        assert_eq!(nodes[1].hub.as_deref(), Some(r"USB\VID_05E3&PID_0610\1-4"));
        assert_eq!(nodes[1].root_hub, nodes[0].hub);
    }

    #[test]
    fn whether_the_user_may_open_a_device() {
        let sys = Sys::new("access");
        sys.device("1-4.2", "0a12", "0001", BLUETOOTH);
        let asked = |id: &str| may_open(&sys.0, &sys.0.join("nodes"), id);
        let id = r"USB\VID_0A12&PID_0001\1-4.2";
        assert_eq!(asked(id), None, "its file is not known");
        sys.files("1-4.2", &[("busnum", "1"), ("devnum", "12")]);
        assert_eq!(asked(id), Some(false), "it has no file");
        sys.files("nodes/001", &[("012", "")]);
        assert_eq!(asked(id), Some(true));
        assert_eq!(asked(r"USB\VID_0A12&PID_0001\1-9"), None);
        assert_eq!(asked(r"USB\VID_0A12&PID_0001\../nodes"), None);
        assert_eq!(asked("1-4.2"), None);
    }

    #[test]
    fn a_system_without_usb_has_no_devices() {
        assert!(devices(Path::new("/nonexistent")).is_empty());
        assert!(nodes(Path::new("/nonexistent")).is_empty());
        // Whatever this machine has
        devices(Path::new(DEVICES));
    }
}
