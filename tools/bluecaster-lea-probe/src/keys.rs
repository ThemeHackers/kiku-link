//! The keys of paired sources, in a JSON file.
//!
//! The file is laid out as the one of the probe's first version, which was a
//! Python script on another Bluetooth stack: pairings made with it go on
//! working. What such a file has besides stays in it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use bluecaster_emu_host::Address;
use bluecaster_emu_host::keys::{KeyStore, PeerKeys};
use serde_json::{Map, Value, json};

/// All sources are here, whatever the adapter: the first version told none
/// apart either
const SECTION: &str = "__DEFAULT__";

pub struct KeyFile {
    path: PathBuf,
    sections: Map<String, Value>,
}

/// How the files name a device: public addresses have a mark at the end
pub fn name_of(address: Address) -> String {
    format!("{address}{}", if address.random { "" } else { "/P" })
}

fn address(name: &str) -> Option<Address> {
    let (text, random) = name.strip_suffix("/P").map_or((name, true), |text| (text, false));
    Some(Address { random, ..text.parse().ok()? })
}

fn key(device: &Value, name: &str) -> Option<[u8; 16]> {
    let text = device[name]["value"].as_str().filter(|t| t.len() == 32)?;
    u128::from_str_radix(text, 16).ok().map(u128::to_be_bytes)
}

/// The keys of LE are written lowest byte first, the link key is not
fn turned(mut key: [u8; 16]) -> [u8; 16] {
    key.reverse();
    key
}

/// An object of a JSON file that need not exist yet
pub fn read_object(path: &Path) -> Result<Map<String, Value>, String> {
    let failed = |e: String| format!("{}: {e}", path.display());
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| failed(e.to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(failed(e.to_string())),
    }
}

impl KeyFile {
    /// The file need not exist yet
    pub fn open(path: PathBuf) -> Result<KeyFile, String> {
        let sections = read_object(&path)?;
        Ok(KeyFile { path, sections })
    }

    pub fn all(&self) -> Vec<(Address, PeerKeys)> {
        let devices = self.sections.values().filter_map(Value::as_object).flatten();
        let keys = |device| PeerKeys {
            link_key: key(device, "link_key"),
            long_term_key: key(device, "ltk").map(turned),
            identity_key: key(device, "irk").map(turned),
        };
        devices.filter_map(|(name, device)| Some((address(name)?, keys(device)))).collect()
    }

    /// The same for a host
    pub fn store(&self) -> Result<KeyStore, String> {
        let mut store = KeyStore::in_memory();
        for (address, keys) in self.all() {
            store.update(address, |known| *known = keys)?;
        }
        Ok(store)
    }

    pub fn keep(&mut self, source: Address, keys: &PeerKeys) -> io::Result<()> {
        let device = &mut self.sections.entry(SECTION).or_insert_with(|| json!({}))[name_of(source)];
        device["address_type"] = u8::from(source.random).into();
        let le = [("ltk", keys.long_term_key), ("irk", keys.identity_key)].map(|(name, key)| (name, key.map(turned)));
        for (name, key) in le.into_iter().chain([("link_key", keys.link_key)]) {
            if let Some(key) = key {
                let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
                device[name] = json!({ "authenticated": false, "value": hex });
            }
        }
        write_private(&self.path, &format!("{:#}\n", Value::Object(self.sections.clone())))
    }
}

/// Replaces a file by one that only its owner can read
pub fn write_private(path: &Path, text: &str) -> io::Result<()> {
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
pub mod tests {
    use super::*;

    pub const PC: Address = Address { bytes: [0, 0xA2, 0xD0, 0, 0, 1], random: false };
    const PHONE: Address = Address { bytes: [0xC0, 0xA2, 0xD0, 0, 0, 2], random: true };

    /// A file for a test, with this text if any
    pub fn file(name: &str, text: Option<&str>) -> PathBuf {
        let path = std::env::temp_dir().join(format!("bluecaster-lea-probe-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        if let Some(text) = text {
            std::fs::write(&path, text).unwrap();
        }
        path
    }

    #[test]
    fn keys_are_kept() {
        let path = file("keep", None);
        let mut keys = KeyFile::open(path.clone()).unwrap();
        assert_eq!(keys.all(), []);
        let pc = PeerKeys { link_key: None, long_term_key: Some([7; 16]), identity_key: Some([8; 16]) };
        let phone = PeerKeys { link_key: Some([9; 16]), ..PeerKeys::default() };
        keys.keep(PC, &pc).unwrap();
        keys.keep(PHONE, &phone).unwrap();
        let keys = KeyFile::open(path.clone()).unwrap();
        assert_eq!(keys.all(), [(PC, pc.clone()), (PHONE, phone)]);
        assert_eq!(keys.store().unwrap().get(PC), Some(&pc));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn pairings_of_the_first_version_go_on() {
        let old = r#"{"__DEFAULT__": {"00:A2:D0:00:00:01/P": {"address_type": 0, "class_of_device": 5,
            "irk": {"authenticated": false, "value": "00112233445566778899aabbccddeeff"},
            "ltk": {"authenticated": false, "value": "000102030405060708090a0b0c0d0e0f"},
            "link_key": {"authenticated": false, "value": "000102030405060708090a0b0c0d0e0f"}}}}"#;
        let path = file("old", Some(old));
        let mut keys = KeyFile::open(path.clone()).unwrap();
        let count = std::array::from_fn(|i| i as u8);
        let expected = PeerKeys {
            link_key: Some(count),
            long_term_key: Some(turned(count)),
            identity_key: Some(std::array::from_fn(|i| 0xFF - 0x11 * i as u8)),
        };
        assert_eq!(keys.all(), [(PC, expected.clone())]);
        keys.keep(PC, &PeerKeys { long_term_key: Some([5; 16]), ..expected }).unwrap();
        let keys = KeyFile::open(path.clone()).unwrap();
        assert_eq!((keys.all().len(), keys.all()[0].1.long_term_key), (1, Some([5; 16])));
        assert_eq!(keys.sections[SECTION]["00:A2:D0:00:00:01/P"]["class_of_device"], 5);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_file_that_is_none_is_told() {
        let path = file("broken", Some("[]"));
        assert!(KeyFile::open(path.clone()).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
