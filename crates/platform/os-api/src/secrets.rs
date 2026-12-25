//! Files only this account can read: the pairing keys at rest

use std::io;
use std::path::Path;

/// Encrypts for the account the process runs as, in the process's [`Scope`].
/// Off Windows the key for it is in the system's keystore. A Linux system
/// without one saves them as plain files only the user can read. macOS
/// without a usable Keychain saves nothing.
pub trait Secrets: Send + Sync {
    /// The content of the secret file `path`. A plain-text file is returned
    /// as it is and rewritten encrypted. NotFound when there is no file, or
    /// when this account cannot decrypt it (it is then set aside). Another
    /// error when it cannot be read now, as while the keystore is locked: the
    /// file stays, and must not be taken for an empty one.
    fn read_secret(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// Writes `data` encrypted to `path`: the folder is made, and the old
    /// file stays until the new one is complete
    fn write_secret(&self, path: &Path, data: &[u8]) -> io::Result<()>;
    /// Encrypts `data` for the current account without writing a file (Windows
    /// DPAPI); returns `Unsupported` on platforms without byte-level DPAPI.
    fn protect(&self, _data: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "protect is not supported on this platform"))
    }
    /// The data of an encrypted file's content after its magic (this
    /// system's: [`MAGIC`] on Windows, [`KEYSTORE_MAGIC`] elsewhere).
    /// InvalidData when another account (or PC, or scope) encrypted it, or it
    /// is damaged; another error when it cannot be read now.
    fn unprotect(&self, blob: &[u8]) -> io::Result<Vec<u8>>;
    /// This process keeps its secrets in the service's scope from now on
    /// (the core in service mode, at start, before any secret is read)
    fn use_service_scope(&self);
    /// The scope this process uses
    fn secret_scope(&self) -> Scope;
    /// Whether this system may ask the user before the secrets can be read
    /// or written. The calls above may then wait for the user, until the
    /// first [`Secrets::unlock`] has ended.
    fn may_ask_user(&self) -> bool {
        false
    }
    /// Gets the key of the secret files ready, and makes it if there is none
    /// yet. The user may be asked meanwhile, so it can take minutes: call it
    /// on a thread that may wait, before a stack starts. From then on the
    /// calls above answer from memory and never wait. `folder` holds the
    /// files to be read with the key. An error: until a later call succeeds,
    /// the encrypted files cannot be read, or nothing can be saved.
    fn unlock(&self, _folder: &Path) -> io::Result<()> {
        Ok(())
    }
}

/// Start of a file encrypted on Windows, with DPAPI (none of the plain-text
/// formats starts so)
pub const MAGIC: &[u8; 8] = b"BCDPAPI1";

/// Start of a file encrypted on another system, with a key in its keystore
/// (os-host's `secret_store` has the format)
pub const KEYSTORE_MAGIC: &[u8; 8] = b"BCKEYST1";

/// Whose files the secrets are: the one place that decides how they are
/// protected. Both scopes encrypt for the account the process runs as
/// (DPAPI's user scope) and never with CRYPTPROTECT_LOCAL_MACHINE, which
/// lets any process on the PC decrypt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The signed-in user's folder (the app, the session agent)
    User,
    /// The service's data folder (the core in service mode, for the
    /// service's own account)
    Service,
}

/// Whether the file's bytes are an encrypted file. Windows knows only its
/// own: it cannot decrypt another system's, so a settings backup with such
/// files is refused there.
pub fn is_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC) || (cfg!(not(windows)) && bytes.starts_with(KEYSTORE_MAGIC))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_files_are_encrypted() {
        assert!(is_encrypted(b"BCDPAPI1blob"));
        assert_eq!(is_encrypted(b"BCKEYST1blob"), cfg!(not(windows)));
        for plain in [&b""[..], b"BTstack\0", b"# BTstack link key database", b"BCKEYST"] {
            assert!(!is_encrypted(plain));
        }
    }
}
