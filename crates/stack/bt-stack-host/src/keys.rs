//! The link keys: one store, asked by the stack's thread when a device
//! authenticates and by the calls of `Pairing`

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bt_api::addr_str;
use bt_api::store::LinkKeyStore;
use bt_stack::BdAddr;
use bt_store::link_keys::{self, FileLinkKeyStore};

use crate::bonds::Bonds;
use crate::state::{Addr, lock};

/// Of this run only
#[derive(Default)]
struct Memory(Vec<(Addr, [u8; 16], i32)>);

impl LinkKeyStore for Memory {
    fn get(&mut self, addr: &Addr) -> Option<([u8; 16], i32)> {
        self.0.iter().find(|k| k.0 == *addr).map(|k| (k.1, k.2))
    }

    fn put(&mut self, addr: &Addr, key: &[u8; 16], key_type: i32) {
        self.delete(addr);
        self.0.push((*addr, *key, key_type));
    }

    fn delete(&mut self, addr: &Addr) {
        self.0.retain(|k| k.0 != *addr);
    }

    fn at(&self, index: usize) -> Option<(Addr, [u8; 16], i32)> {
        self.0.get(index).copied()
    }
}

#[derive(Clone)]
pub struct Keys {
    /// The file all adapters share
    file: Option<Arc<Path>>,
    store: Arc<Mutex<Box<dyn LinkKeyStore + Send>>>,
}

impl Keys {
    pub fn new(file: Option<PathBuf>) -> Keys {
        let store: Box<dyn LinkKeyStore + Send> = match &file {
            Some(f) => Box::new(FileLinkKeyStore::open(f)),
            None => Box::<Memory>::default(),
        };
        Keys { file: file.map(Into::into), store: Arc::new(Mutex::new(store)) }
    }

    /// The adapter's address is known: its own keys from now on
    pub fn open_for_adapter(&self, local: Addr) {
        if let Some(file) = &self.file {
            *lock(&self.store) = Box::new(FileLinkKeyStore::open_for_adapter(file, &local));
        }
    }

    /// Works on the store. The stack's thread may wait for it meanwhile:
    /// nothing slow, and no call of the stack.
    pub fn with<R>(&self, f: impl FnOnce(&mut dyn LinkKeyStore) -> R) -> R {
        f(&mut **lock(&self.store))
    }

    /// Drops the key from this adapter's file and every other one's
    pub fn forget(&self, addr: Addr, local: Option<Addr>) {
        self.with(|k| k.delete(&addr));
        if let Some(file) = self.file.as_deref() {
            let held = local.map(|l| link_keys::adapter_file(file, &l));
            link_keys::forget_except(file, Some(held.as_deref().unwrap_or(file)), &addr);
        }
    }
}

/// The link keys as the stack has them: a new one means new LE keys too
pub struct StackKeys {
    pub keys: Keys,
    pub bonds: Bonds,
}

impl bt_stack::KeyStore for StackKeys {
    fn link_key(&mut self, addr: BdAddr) -> Option<[u8; 16]> {
        self.keys.with(|k| k.get(&addr.0)).map(|k| k.0)
    }

    fn store(&mut self, addr: BdAddr, key: [u8; 16], key_type: u8) {
        tracing::info!("new link key from pairing with {} (type {key_type})", addr_str(&addr.0));
        self.keys.with(|k| k.put(&addr.0, &key, key_type.into()));
        self.bonds.on_paired(addr.0);
    }
}
