//! Whose device an address is, for the shared radio: this host's saved and
//! paired devices, and the classic devices Windows paired with through the
//! shared adapter (`devices\shared_radio_paired.txt`, one address per line).
//! The latter are remembered so that such a device reaches Windows when it
//! connects by itself, after a restart too. No keys and no names: Windows
//! keeps those.

use std::path::PathBuf;

use hci_transport::shared::{DeviceBook, HostDevices};

use crate::paths;

pub struct SharedDevices {
    config: PathBuf,
}

impl SharedDevices {
    pub fn new(config: PathBuf) -> Self {
        Self { config }
    }
}

impl DeviceBook for SharedDevices {
    fn host(&self) -> HostDevices {
        let keys = bt_store::link_keys::entries_for_adapter(&paths::link_keys_file(&self.config), None);
        HostDevices {
            audio: crate::devices::load(&self.config).into_iter().map(|d| d.address).collect(),
            paired: keys.iter().map(|k| bt_api::addr_str(&k.addr)).collect(),
        }
    }

    fn windows(&self) -> Vec<String> {
        let text = std::fs::read_to_string(paths::shared_radio_paired_file(&self.config)).unwrap_or_default();
        text.lines().map(str::trim).filter(|l| bt_api::parse_addr(l).is_some()).map(str::to_uppercase).collect()
    }

    fn save_windows(&self, addresses: &[String]) {
        let file = paths::shared_radio_paired_file(&self.config);
        let text: String = addresses.iter().map(|a| format!("{a}\n")).collect();
        let saved = std::fs::create_dir_all(paths::devices_dir(&self.config)).and_then(|()| std::fs::write(file, text));
        if let Err(e) = saved {
            tracing::warn!("shared radio: the devices paired with Windows were not saved: {}", e.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_devices_are_remembered() {
        // The key file is the program's, as at its start
        crate::os_hooks::install_this_pc();
        let dir = std::env::temp_dir().join(format!("bc-shared-devices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let book = SharedDevices::new(dir.clone());
        assert!(book.windows().is_empty());
        assert_eq!(book.host(), HostDevices::default());
        let two = ["00:A2:D0:00:00:21".to_owned(), "00:A2:D0:00:00:22".to_owned()];
        book.save_windows(&two);
        assert_eq!(SharedDevices::new(dir.clone()).windows(), two);
        std::fs::write(paths::shared_radio_paired_file(&dir), "junk\n00:a2:d0:00:00:21\r\n\n").unwrap();
        assert_eq!(book.windows(), two[..1]);
        book.save_windows(&[]);
        assert!(book.windows().is_empty());
        bt_store::link_keys::store(&paths::link_keys_file(&dir), &[0, 0xA2, 0xD0, 0, 0, 0x30], &[7; 16], 4);
        std::fs::write(paths::devices_file(&dir), "00:A2:D0:00:00:11|Phones\n").unwrap();
        let ours = book.host();
        assert_eq!(ours.audio, ["00:A2:D0:00:00:11"]);
        assert_eq!(ours.paired, ["00:A2:D0:00:00:30"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
