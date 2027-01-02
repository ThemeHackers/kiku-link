//! The link keys of paired devices, in a JSON file: for each of this PC's
//! adapters the devices, each with its key.
//!
//! The file is laid out as the one of the receiver's first version, which was
//! a Python script on another Bluetooth stack: pairings made with it go on
//! working. What such a file has beside link keys stays in it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use bluecaster_emu_host::Address;
use serde_json::{Map, Value, json};

pub type LinkKey = [u8; 16];

pub struct KeyFile {
    path: PathBuf,
    adapters: Map<String, Value>,
}

/// Public addresses may have a mark at the end
fn address(text: &str) -> Option<Address> {
    text.trim_end_matches("/P").parse().ok()
}

/// As the first version wrote it, or as plain text
fn link_key(device: &Value) -> Option<LinkKey> {
    let key = &device["link_key"];
    let text = key.as_str().or_else(|| key["value"].as_str()).filter(|t| t.len() == 32)?;
    u128::from_str_radix(text, 16).ok().map(u128::to_be_bytes)
}

impl KeyFile {
    /// The file need not exist yet
    pub fn open(path: PathBuf) -> Result<KeyFile, String> {
        let failed = |e: String| format!("{}: {e}", path.display());
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => "{}".into(),
            Err(e) => return Err(failed(e.to_string())),
        };
        let adapters = serde_json::from_str(&text).map_err(|e| failed(e.to_string()))?;
        Ok(KeyFile { path, adapters })
    }

    /// The keys for one adapter of this PC. If the file does not know it,
    /// those of all: the first version did not always tell adapters apart
    pub fn of(&self, adapter: Address) -> Vec<(Address, LinkKey)> {
        let own = self.adapters.iter().find(|(name, _)| address(name) == Some(adapter));
        let from: Vec<&Value> = own.map_or_else(|| self.adapters.values().collect(), |(_, devices)| vec![devices]);
        let devices = from.into_iter().filter_map(Value::as_object).flatten();
        devices.filter_map(|(name, device)| Some((address(name)?, link_key(device)?))).collect()
    }

    /// Keeps all keys an adapter has now
    pub fn keep(&mut self, adapter: Address, keys: &[(Address, LinkKey)]) -> io::Result<()> {
        let name = self.adapters.keys().find(|name| address(name) == Some(adapter)).cloned();
        let devices = self.adapters.entry(name.unwrap_or_else(|| adapter.to_string())).or_insert_with(|| json!({}));
        for (device, key) in keys {
            let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
            let known = devices.as_object().and_then(|d| d.keys().find(|n| address(n) == Some(*device)).cloned());
            devices[known.unwrap_or_else(|| device.to_string())]["link_key"] = json!({ "value": hex });
        }
        write_private(&self.path, &format!("{:#}\n", Value::Object(self.adapters.clone())))
    }
}

/// Replaces a file by one that only its owner can read
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".tmp");
    let new = PathBuf::from(new);
    // One left from before may have been open to others
    let _ = std::fs::remove_file(&new);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADAPTER: Address = Address { bytes: [0, 0x1A, 0x7D, 0, 0, 1], random: false };
    const PC: Address = Address { bytes: [0, 0xA2, 0xD0, 0, 0, 1], random: false };
    const PHONE: Address = Address { bytes: [0, 0xA2, 0xD0, 0, 0, 2], random: false };

    fn file(name: &str, text: Option<&str>) -> PathBuf {
        let path = std::env::temp_dir().join(format!("bluecaster-sink-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        path
    }

    #[test]
    fn keys_are_kept_for_each_adapter() {
        let path = file("keep", None);
        let mut keys = KeyFile::open(path.clone()).unwrap();
        assert_eq!(keys.of(ADAPTER), []);
        keys.keep(ADAPTER, &[(PC, [7; 16])]).unwrap();
        keys.keep(PHONE, &[(PC, [8; 16])]).unwrap();
        keys.keep(ADAPTER, &[(PC, [7; 16]), (PHONE, [9; 16])]).unwrap();
        let keys = KeyFile::open(path.clone()).unwrap();
        assert_eq!(keys.of(ADAPTER), [(PC, [7; 16]), (PHONE, [9; 16])]);
        assert_eq!(keys.of(PHONE), [(PC, [8; 16])]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn pairings_of_the_first_version_go_on() {
        let old = r#"{"00:1A:7D:00:00:01/P": {"00:A2:D0:00:00:01/P": {"address_type": 0, "link_key":
            {"authenticated": false, "value": "000102030405060708090a0b0c0d0e0f"}, "link_key_type": 4},
            "00:A2:D0:00:00:02/P": {"irk": {"value": "00"}}}}"#;
        let path = file("old", Some(old));
        let mut keys = KeyFile::open(path.clone()).unwrap();
        let key = std::array::from_fn(|i| i as u8);
        assert_eq!(keys.of(ADAPTER), [(PC, key)]);
        // An adapter it does not know: as well as any
        assert_eq!(keys.of(PHONE), [(PC, key)]);
        keys.keep(ADAPTER, &[(PC, [5; 16])]).unwrap();
        let keys = KeyFile::open(path.clone()).unwrap();
        assert_eq!((keys.adapters.len(), keys.of(ADAPTER)), (1, vec![(PC, [5; 16])]));
        assert_eq!(keys.adapters["00:1A:7D:00:00:01/P"]["00:A2:D0:00:00:01/P"]["link_key_type"], 4);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_file_that_is_none_is_told() {
        let path = file("broken", Some("[]"));
        assert!(KeyFile::open(path.clone()).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
