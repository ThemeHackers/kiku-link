//! The Bluetooth controllers the kernel's driver runs, as sysfs lists them:
//! read from its files alone. The files name no address, and none is asked
//! for.

use std::fs;
use std::path::Path;

use os_api::adapters::SystemController;

use crate::linux_usb::{folders, ids, instance_id, text};

/// One folder per controller ("hci0") and per connection ("hci0:12")
pub(crate) const CONTROLLERS: &str = "/sys/class/bluetooth";
/// The wireless switches, one folder each
pub(crate) const SWITCHES: &str = "/sys/class/rfkill";

/// N of "hciN"; None for a connection's folder
fn index(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("hci")?;
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?
}

/// Whether `name` is a controller's: "hci0", not its connection "hci0:12"
pub(crate) fn is_controller(name: &str) -> bool {
    index(name).is_some()
}

/// The USB device the controller is a function of, as the device list has it:
/// `device` leads to its interface ("…/1-4.2/1-4.2:1.0")
fn usb_instance_id(interface: &Path) -> Option<String> {
    let device = interface.parent()?;
    Some(instance_id(ids(device)?, device.file_name()?.to_str()?))
}

/// One controller; `id`: its folder's name
fn controller(root: &Path, switches: &Path, id: String) -> SystemController {
    let behind = fs::canonicalize(root.join(&id).join("device")).ok();
    let place = behind.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    SystemController {
        usb_instance_id: behind.as_deref().and_then(usb_instance_id),
        place: place.unwrap_or_else(|| id.clone()),
        blocked: blocked(switches, &id),
        id,
    }
}

/// Whether the controller's own switch is off, by software or by a key
fn blocked(switches: &Path, id: &str) -> bool {
    folders(switches).iter().map(|n| switches.join(n)).any(|s| {
        text(&s, "type").as_deref() == Some("bluetooth")
            && text(&s, "name").as_deref() == Some(id)
            && ["soft", "hard"].iter().any(|by| text(&s, by).as_deref() == Some("1"))
    })
}

/// Whether a program made the controller, through the kernel's virtual HCI
/// device: it belongs to no device of this computer. BlueCaster makes one for
/// the system while it shares its adapter, and must never take it.
fn is_virtual(root: &Path, id: &str) -> bool {
    fs::canonicalize(root.join(id)).is_ok_and(|p| p.ends_with(Path::new("devices/virtual/bluetooth").join(id)))
}

/// In the order of their numbers, without virtual ones; none where there is
/// no sysfs
pub(crate) fn controllers(root: &Path, switches: &Path) -> Vec<SystemController> {
    let mut found: Vec<(u32, String)> = folders(root).into_iter().filter_map(|n| Some((index(&n)?, n))).collect();
    found.retain(|(_, id)| !is_virtual(root, id));
    found.sort();
    found.into_iter().map(|(_, id)| controller(root, switches, id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    struct Sys(PathBuf);

    impl Drop for Sys {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Sys {
        fn files(&self, folder: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(folder);
            fs::create_dir_all(&dir).unwrap();
            for (name, value) in files {
                fs::write(dir.join(name), format!("{value}\n")).unwrap();
            }
        }

        /// A controller whose `device` is `target` in the devices' folder
        fn controller(&self, id: &str, target: &str) {
            self.files(&format!("class/{id}"), &[]);
            symlink(self.0.join("devices").join(target), self.0.join("class").join(id).join("device")).unwrap();
        }

        fn switch(&self, folder: &str, kind: &str, name: &str, soft: &str, hard: &str) {
            let files = [("type", kind), ("name", name), ("soft", soft), ("hard", hard)];
            self.files(&format!("rfkill/{folder}"), &files);
        }

        fn found(&self) -> Vec<SystemController> {
            controllers(&self.0.join("class"), &self.0.join("rfkill"))
        }
    }

    #[test]
    fn controllers_name_their_usb_adapter_and_their_switch() {
        let sys = Sys(std::env::temp_dir().join(format!("bluecaster-hci-{}", std::process::id())));
        let _ = fs::remove_dir_all(&sys.0);
        assert!(sys.found().is_empty());
        sys.files("devices/usb1/1-4/1-4.2", &[("idVendor", "0bda"), ("idProduct", "8771"), ("serial", "SECRET42")]);
        sys.files("devices/usb1/1-4/1-4.2/1-4.2:1.0", &[]);
        sys.files("devices/serial0/serial0-0", &[]);
        sys.controller("hci10", "usb1/1-4/1-4.2/1-4.2:1.0");
        sys.controller("hci2", "serial0/serial0-0");
        sys.files("class/hci3", &[]);
        // One that a program made, BlueCaster for one
        sys.files("devices/virtual/bluetooth/hci4", &[]);
        symlink(sys.0.join("devices/virtual/bluetooth/hci4"), sys.0.join("class/hci4")).unwrap();
        // A connection of hci10's
        sys.files("class/hci10:12", &[]);
        sys.switch("rfkill0", "wlan", "hci2", "1", "1");
        sys.switch("rfkill1", "bluetooth", "hci10", "0", "0");
        sys.switch("rfkill2", "bluetooth", "hci3", "1", "0");
        sys.switch("rfkill3", "bluetooth", "hci2", "0", "0");

        let found = sys.found();
        let listed: Vec<_> = found.iter().map(|c| (c.id.as_str(), c.usb_instance_id.as_deref(), c.blocked)).collect();
        // As linux_usb and hci-transport write the same adapter
        let adapter = Some(r"USB\VID_0BDA&PID_8771\1-4.2");
        assert_eq!(listed, [("hci2", None, false), ("hci3", None, true), ("hci10", adapter, false)]);
        assert!(!format!("{found:?}").contains("SECRET42"));
        let places: Vec<_> = found.iter().map(|c| c.place.as_str()).collect();
        assert_eq!(places, ["serial0-0", "hci3", "1-4.2:1.0"]);
        sys.switch("rfkill1", "bluetooth", "hci10", "0", "1");
        assert!(sys.found()[2].blocked, "by a key");
    }

    #[test]
    fn whatever_this_machine_has_is_listed() {
        controllers(Path::new(CONTROLLERS), Path::new(SWITCHES));
    }
}
