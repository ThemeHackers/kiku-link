//! Where a stack keeps its pairing data: what it asks of the key files while
//! it runs. The files themselves are in the crate bt-store.

/// Stores BR/EDR link keys for the stack (addresses in display order, most
/// significant byte first)
pub trait LinkKeyStore {
    fn get(&mut self, addr: &[u8; 6]) -> Option<([u8; 16], i32)>;
    fn put(&mut self, addr: &[u8; 6], key: &[u8; 16], key_type: i32);
    fn delete(&mut self, addr: &[u8; 6]);
    /// Entry `index` in storage order, for the stack's iterator
    fn at(&self, index: usize) -> Option<([u8; 6], [u8; 16], i32)>;
    /// Keeps the classic key an LE pairing just replaced (cross-transport key
    /// derivation), for when the device turns out to still use it
    fn keep_replaced(&mut self, _addr: &[u8; 6], _key: &[u8; 16], _key_type: i32) {}
    /// The key [`keep_replaced`](Self::keep_replaced) kept for `addr`,
    /// removed from where it was kept
    fn take_replaced(&mut self, _addr: &[u8; 6]) -> Option<([u8; 16], i32)> {
        None
    }
    /// Marks `addr`'s stored key as derived from an LE pairing; a key
    /// [`put`](Self::put) later is not
    fn mark_from_le(&mut self, _addr: &[u8; 6]) {}
    /// Whether `addr`'s stored key is one an LE pairing derived
    fn is_from_le(&mut self, _addr: &[u8; 6]) -> bool {
        false
    }
    /// Remembers that `addr` turned down the key an LE pairing derived:
    /// later LE pairings leave its classic key alone
    fn refuse_from_le(&mut self, _addr: &[u8; 6]) {}
    /// Whether `addr` turned down a key an LE pairing derived
    fn refuses_from_le(&mut self, _addr: &[u8; 6]) -> bool {
        false
    }
}

/// Keeps the stack's LE values by tag (the LE bonds, the GATT server's
/// client configurations); values are copied in and out
pub trait TlvStore {
    fn get(&mut self, tag: u32) -> Option<Vec<u8>>;
    /// An empty value deletes the tag
    fn store(&mut self, tag: u32, value: &[u8]);
    fn delete(&mut self, tag: u32);
}
