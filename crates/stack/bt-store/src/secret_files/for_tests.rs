//! What this crate's tests encrypt with (tests/files.rs includes this file
//! too): the real encryption on Windows, os-api's stand-in elsewhere, where a
//! keystore may be locked or ask the user

#[cfg(not(windows))]
pub use stand_in::*;
#[cfg(windows)]
pub use win_sys::dpapi::{is_encrypted, read_secret, write_secret};

#[cfg(not(windows))]
mod stand_in {
    use std::io;
    use std::path::Path;

    use os_api::Secrets;
    use os_api::fake::FakeOs;
    pub use os_api::secrets::is_encrypted;

    pub fn read_secret(path: &Path) -> io::Result<Vec<u8>> {
        FakeOs::default().read_secret(path)
    }

    pub fn write_secret(path: &Path, data: &[u8]) -> io::Result<()> {
        FakeOs::default().write_secret(path, data)
    }
}
