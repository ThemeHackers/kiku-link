//! The keys of paired devices, in memory or in a file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::Address;
use crate::crypto;

/// What pairing with a device left
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerKeys {
    /// BR/EDR
    pub link_key: Option<[u8; 16]>,
    /// LE, highest byte first like all keys here
    pub long_term_key: Option<[u8; 16]>,
    /// Tells the device by its private addresses
    pub identity_key: Option<[u8; 16]>,
}

#[derive(Default)]
pub struct KeyStore {
    path: Option<PathBuf>,
    peers: BTreeMap<Address, PeerKeys>,
}

impl KeyStore {
    /// Forgets everything when the program ends
    pub fn in_memory() -> KeyStore {
        KeyStore::default()
    }

    /// Kept in a JSON file, which need not exist yet
    pub fn in_file(path: PathBuf) -> Result<KeyStore, String> {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let stored: Map<String, Value> = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut peers = BTreeMap::new();
        for (name, value) in &stored {
            let (text, random) = name.strip_suffix("/random").map_or((name.as_str(), false), |a| (a, true));
            let address = Address { random, ..text.parse()? };
            let key = |field: &str| value[field].as_str().map(key_from_hex).transpose();
            let keys = PeerKeys {
                link_key: key("link_key")?,
                long_term_key: key("long_term_key")?,
                identity_key: key("identity_key")?,
            };
            peers.insert(address, keys);
        }
        Ok(KeyStore { path: Some(path), peers })
    }

    pub fn get(&self, address: Address) -> Option<&PeerKeys> {
        self.peers.get(&address)
    }

    /// The devices that use private addresses, with the keys that tell them
    pub(crate) fn identities(&self) -> impl Iterator<Item = (Address, [u8; 16])> {
        self.peers.iter().filter_map(|(address, keys)| Some((*address, keys.identity_key?)))
    }

    /// Changes what is known about a device
    pub fn update(&mut self, address: Address, change: impl FnOnce(&mut PeerKeys)) -> Result<(), String> {
        change(self.peers.entry(address).or_default());
        let Some(path) = &self.path else { return Ok(()) };
        let hex = |key: Option<[u8; 16]>| key.map(|k| k.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let stored: Map<String, Value> = self
            .peers
            .iter()
            .map(|(address, keys)| {
                let name = format!("{address}{}", if address.random { "/random" } else { "" });
                let value = json!({
                    "link_key": hex(keys.link_key),
                    "long_term_key": hex(keys.long_term_key),
                    "identity_key": hex(keys.identity_key),
                });
                (name, value)
            })
            .collect();
        std::fs::write(path, format!("{:#}\n", Value::Object(stored))).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The paired device behind a private address, or else the address itself
    pub fn identity_of(&self, address: Address) -> Address {
        if !address.is_resolvable() {
            return address;
        }
        let known = |keys: &PeerKeys| keys.identity_key.is_some_and(|key| crypto::resolves(&key, address));
        self.peers.iter().find(|(_, keys)| known(keys)).map_or(address, |(identity, _)| *identity)
    }
}

fn key_from_hex(text: &str) -> Result<[u8; 16], String> {
    let number = (text.len() == 32).then(|| u128::from_str_radix(text, 16).ok()).flatten();
    number.map(u128::to_be_bytes).ok_or_else(|| "a key is not 32 hex digits".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_outlive_the_store() {
        let path = std::env::temp_dir().join(format!("bluecaster-emu-host-keys-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let public = Address::public([0, 0xA2, 0xD0, 0, 0, 1]);
        let random = Address::random([0xF0, 0xA2, 0xD0, 0, 0, 1]);
        let mut store = KeyStore::in_file(path.clone()).unwrap();
        store.update(public, |k| k.link_key = Some([7; 16])).unwrap();
        store.update(random, |k| k.long_term_key = Some([0xAB; 16])).unwrap();
        let read = KeyStore::in_file(path.clone()).unwrap();
        assert_eq!(read.peers, store.peers);
        assert_eq!(read.get(public).unwrap().link_key, Some([7; 16]));
        assert_eq!(read.get(random).unwrap().link_key, None);
        std::fs::write(&path, r#"{"00:A2:D0:00:00:01": {"link_key": "12"}}"#).unwrap();
        assert!(KeyStore::in_file(path.clone()).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn private_addresses_are_recognized() {
        let mut store = KeyStore::in_memory();
        let identity = Address::public([1, 2, 3, 4, 5, 6]);
        store.update(identity, |k| k.identity_key = Some([9; 16])).unwrap();
        let private = crypto::private_address(&[9; 16]);
        assert_eq!(store.identity_of(private), identity);
        let other = crypto::private_address(&[8; 16]);
        assert_eq!(store.identity_of(other), other);
    }
}
