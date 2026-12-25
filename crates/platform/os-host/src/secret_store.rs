//! The secret files on every system but Windows. One random key lies in the
//! system's keystore (the desktop's keyring, the Keychain), and each file is
//! encrypted with it, so the files and folders stay as they are on Windows.
//!
//! A system adds its keystore by implementing [`Keystore`] and handing it to
//! [`SecretStore::new`]. The format, the names, the cache and the rules for
//! a keystore that is missing or locked are here, the same for all.
//!
//! An encrypted file:
//!
//! | Bytes | Content |
//! |---|---|
//! | 0..8 | [`KEYSTORE_MAGIC`] |
//! | 8 | [`VERSION`] |
//! | 9..33 | the nonce, random and new for every write |
//! | 33.. | XChaCha20-Poly1305 of the data, with its 16-byte tag at the end |
//!
//! The tag also covers the magic, the version and the scope. It does not
//! cover the file's name: a secret file may be renamed or copied, as on
//! Windows.
//!
//! What happens to a file:
//! - One that no key of the keystore opens is set aside as
//!   `<name>.undecryptable` and read as missing, as on Windows.
//! - One that cannot be read now, because the keystore is locked, does not
//!   answer or is gone, stays, and so does its content: this process does
//!   not write over it until it has read it.
//! - A plain one is read as it is, and encrypted once there is a keystore.
//! - One of Windows' (DPAPI) cannot be read here and stays as it is.
//!
//! When the keystore is asked: it may show a prompt and take minutes to
//! answer, so [`SecretStore::unlock`] asks it once, before a Bluetooth stack
//! starts. Reads and writes after that use its answer from memory, be it the
//! key or an error, and never wait. Only a program that did not unlock the
//! store has its reads and writes ask. The key is in this process's memory
//! alone and goes with it.
//!
//! Logs name no file (some names hold an adapter's address), no folder and
//! no text of the keystore's that could name either.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chacha20poly1305::aead::AeadInOut as _;
use chacha20poly1305::{KeyInit as _, Tag, XChaCha20Poly1305, XNonce};
use os_api::secrets::{KEYSTORE_MAGIC, MAGIC, Scope};
use zeroize::Zeroizing;

// ---- What a system implements --------------------------------------------

/// Where a system keeps the key of the secret files. The calls may block
/// while the user is asked to unlock the keystore, but only for a limited
/// time. [`SecretStore`] makes one call at a time and keeps the key, so a
/// keystore needs no cache of its own.
pub(crate) trait Keystore: Send + Sync {
    /// Every key stored under `name`, always in the same order: new files
    /// use the first. Empty when there is none, and only then: a keystore
    /// that cannot tell because it is locked returns an error.
    fn keys(&self, name: &ItemName) -> Result<Vec<FileKey>, KeystoreError>;
    /// Stores `key` under `name`. A key that is already there must stay:
    /// another process may have just stored it.
    fn store(&self, name: &ItemName, key: &FileKey) -> Result<(), KeystoreError>;
}

/// Why a keystore gave no answer
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeystoreError {
    /// This system has no keystore. Never said of one that is there but
    /// does not work.
    Missing,
    /// It is locked, and the user did not unlock it
    Locked,
    /// It did not answer in time
    NoAnswer,
    /// Anything else. The text goes to the log: an error's name or code,
    /// nothing that could hold a path or a user's name.
    Failed(String),
}

impl fmt::Display for KeystoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("this system has no keyring"),
            Self::Locked => f.write_str("the system keyring is locked"),
            Self::NoAnswer => f.write_str("the system keyring did not answer"),
            Self::Failed(why) => write!(f, "the system keyring reported an error ({why})"),
        }
    }
}

impl From<KeystoreError> for io::Error {
    /// Never NotFound or InvalidData, which say something about the file
    fn from(e: KeystoreError) -> io::Error {
        let kind = match e {
            KeystoreError::Missing => io::ErrorKind::Unsupported,
            KeystoreError::Locked => io::ErrorKind::PermissionDenied,
            KeystoreError::NoAnswer => io::ErrorKind::TimedOut,
            KeystoreError::Failed(_) => io::ErrorKind::Other,
        };
        io::Error::new(kind, e.to_string())
    }
}

/// A system whose keystore BlueCaster does not use yet
#[cfg_attr(not(test), allow(dead_code, reason = "a system with a keystore needs it no more"))]
pub(crate) struct NoKeystore;

impl Keystore for NoKeystore {
    fn keys(&self, _name: &ItemName) -> Result<Vec<FileKey>, KeystoreError> {
        Err(KeystoreError::Missing)
    }

    fn store(&self, _name: &ItemName, _key: &FileKey) -> Result<(), KeystoreError> {
        Err(KeystoreError::Missing)
    }
}

/// The key's entry in the keystore, named the same on every system
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ItemName {
    /// The program: the Keychain's service, the keyring's `application`. A
    /// test instance has its own, so it never meets the installed one's key.
    pub(crate) application: String,
    /// Whose files the key is for: the Keychain's account, the keyring's
    /// `scope`
    pub(crate) scope: &'static str,
    /// What the user reads in their keyring app
    pub(crate) label: String,
}

impl ItemName {
    /// `instance` as [`ipc::instance_suffix`] has it: empty, or `-<name>`
    pub(crate) fn new(instance: &str, scope: Scope) -> ItemName {
        let label = "BlueCaster pairing data key";
        ItemName {
            application: format!("io.github.seiyafunaokajp.bluecaster{instance}"),
            scope: match scope {
                Scope::User => "user",
                Scope::Service => "service",
            },
            label: match instance.trim_start_matches('-') {
                "" => label.to_owned(),
                name => format!("{label} ({name})"),
            },
        }
    }
}

const KEY_LEN: usize = 32;

/// A key that encrypts secret files; wiped from memory when dropped
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FileKey(Zeroizing<[u8; KEY_LEN]>);

impl FileKey {
    fn random() -> io::Result<FileKey> {
        let mut key = Zeroizing::new([0; KEY_LEN]);
        random(key.as_mut_slice())?;
        Ok(FileKey(key))
    }

    /// The key a keystore gave back; None if that is no key of ours
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<FileKey> {
        let mut key = Zeroizing::new([0; KEY_LEN]);
        if bytes.len() != KEY_LEN {
            return None;
        }
        key.copy_from_slice(bytes);
        Some(FileKey(key))
    }

    /// For the keystore to keep
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        // The crate's zeroize feature clears its copy when dropped
        XChaCha20Poly1305::new(&(*self.0).into())
    }
}

impl fmt::Debug for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FileKey(..)")
    }
}

// ---- The rules -----------------------------------------------------------

/// What a system does with a secret when it has no keystore
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WithoutKeystore {
    /// Save it as a plain file only the user can read, and say so once in
    /// the log
    #[cfg_attr(not(test), allow(dead_code, reason = "each system picks one of the two"))]
    PlainFiles,
    /// Do not save it: the write fails
    #[cfg_attr(not(test), allow(dead_code, reason = "each system picks one of the two"))]
    Refuse,
}

/// Whether a secret may be saved without encryption after the keystore
/// answered `why`. This is the one place that decides it:
/// - only where the system allows it at all ([`WithoutKeystore`]);
/// - only if there is no keystore. One that is locked, refuses or does not
///   answer is an error, or whoever keeps it from answering could have the
///   keys written in plain text;
/// - never over an encrypted file: its keystore may be back at the next
///   start (a login without the desktop has none).
fn may_save_plain(without: WithoutKeystore, why: &KeystoreError, over_encrypted: bool) -> bool {
    without == WithoutKeystore::PlainFiles && *why == KeystoreError::Missing && !over_encrypted
}

/// For how long an error of the keystore answers the next calls too. The
/// core reads several files in a row, and each would wait for a keystore
/// that does not answer.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(10);

// ---- The files -----------------------------------------------------------

/// There is no service mode here, so every secret is the user's
pub(crate) const SCOPE: Scope = Scope::User;

/// Reads and writes the secret files. One per process, as it keeps the key.
pub(crate) struct SecretStore {
    keystore: Box<dyn Keystore>,
    without: WithoutKeystore,
    name: ItemName,
    ask_again_after: Duration,
    /// Never held while the keystore is asked
    keys: Mutex<Keys>,
    /// Held while the keystore is asked: one question at a time
    asking: Mutex<()>,
    /// The files whose content the keystore kept from this process. The core
    /// takes such a file for an empty one, and what it writes next lacks the
    /// keys in it.
    unread: Mutex<HashSet<PathBuf>>,
    /// The log has the warning about plain files
    warned: AtomicBool,
}

#[derive(Default)]
struct Keys {
    /// What the keystore had, never empty
    known: Option<Arc<Vec<FileKey>>>,
    error: Option<(Instant, KeystoreError)>,
    /// [`SecretStore::unlock`] has ended: the above is the answer, and only
    /// another unlock asks again
    settled: bool,
    /// Encrypted content that no key opened when the keystore was last asked
    foreign: Vec<Vec<u8>>,
}

impl Keys {
    fn open(&self, blob: &[u8]) -> Option<Vec<u8>> {
        open_with(self.known.as_ref()?, blob)
    }

    /// Why a settled store has no key
    fn why_none(&self) -> KeystoreError {
        self.error.as_ref().map_or_else(|| KeystoreError::Failed("no key".to_owned()), |(_, e)| e.clone())
    }
}

fn open_with(keys: &[FileKey], blob: &[u8]) -> Option<Vec<u8>> {
    keys.iter().find_map(|key| open(key, SCOPE, blob))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SecretStore {
    pub(crate) fn new(keystore: Box<dyn Keystore>, without: WithoutKeystore) -> SecretStore {
        SecretStore::named(keystore, without, ItemName::new(&ipc::instance_suffix(), SCOPE))
    }

    fn named(keystore: Box<dyn Keystore>, without: WithoutKeystore, name: ItemName) -> SecretStore {
        SecretStore {
            keystore,
            without,
            name,
            ask_again_after: ASK_AGAIN_AFTER,
            keys: Mutex::default(),
            asking: Mutex::default(),
            unread: Mutex::default(),
            warned: AtomicBool::new(false),
        }
    }

    /// os-api's `unlock`. Asks nothing if the key is known and opens every
    /// file of `folder`.
    pub(crate) fn unlock(&self, folder: &Path) -> io::Result<()> {
        let files = encrypted_files(folder);
        let known_before = lock(&self.keys).known.is_some();
        let mut answer = self.fetch_or_make(None);
        if known_before && let Ok(keys) = &answer {
            // Another process may have stored its key since the keystore was
            // asked
            let foreign = lock(&self.keys).foreign.clone();
            if files.iter().any(|blob| !foreign.contains(blob) && open_with(keys, blob).is_none()) {
                answer = self.fetch_or_make(Some(keys));
            }
        }
        let mut state = lock(&self.keys);
        if let Ok(keys) = &answer {
            for blob in &files {
                if !state.foreign.contains(blob) && open_with(keys, blob).is_none() {
                    state.foreign.push(blob.clone());
                }
            }
        }
        state.settled = true;
        match answer {
            Ok(_) => Ok(()),
            // Plain files, and none that needs the key
            Err(KeystoreError::Missing) if self.without == WithoutKeystore::PlainFiles && files.is_empty() => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// os-api's `read_secret`
    pub(crate) fn read_secret(&self, path: &Path) -> io::Result<Vec<u8>> {
        let data = fs::read(path)?;
        if data.starts_with(MAGIC) {
            return Err(from_windows());
        }
        // The keys are of use even where the permissions cannot be changed
        let _ = keep_private(path);
        let Some(blob) = data.strip_prefix(KEYSTORE_MAGIC.as_slice()) else {
            if !data.is_empty() {
                self.encrypt_plain(path, &data);
            }
            return Ok(data);
        };
        match self.unprotect(blob) {
            Ok(data) => {
                lock(&self.unread).remove(path);
                Ok(data)
            }
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let moved = fs::rename(path, with_suffix(path, ".undecryptable")).is_ok();
                tracing::warn!(
                    "a pairing file cannot be decrypted with the key in the system keyring; its keys are not used{}",
                    if moved { ", file kept as .undecryptable" } else { "" }
                );
                Err(io::Error::new(io::ErrorKind::NotFound, "secret file not decryptable"))
            }
            Err(e) => {
                lock(&self.unread).insert(path.to_owned());
                tracing::warn!("a pairing file cannot be read now: {e}");
                Err(e)
            }
        }
    }

    /// os-api's `write_secret`. A folder that is there already keeps its
    /// permissions: it may hold more than BlueCaster's files.
    pub(crate) fn write_secret(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        if lock(&self.unread).contains(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the file could not be read before, so it is not replaced",
            ));
        }
        match self.key_for_writing() {
            Ok(key) => replace_file(path, &seal(&key, SCOPE, data)?),
            Err(e) if may_save_plain(self.without, &e, is_ours(path)) => {
                self.warn_of_plain_files();
                replace_file(path, data)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// os-api's `unprotect`: `blob` is what follows [`KEYSTORE_MAGIC`].
    /// InvalidData when no key of the keystore opens it.
    pub(crate) fn unprotect(&self, blob: &[u8]) -> io::Result<Vec<u8>> {
        match blob.first() {
            Some(&VERSION) => {}
            Some(&DPAPI_START) => return Err(from_windows()),
            // Left alone: the version that wrote it can read it
            Some(_) => {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "a newer version encrypted the file"));
            }
            None => return Err(io::ErrorKind::InvalidData.into()),
        }
        let known = {
            let state = lock(&self.keys);
            if let Some(data) = state.open(blob) {
                return Ok(data);
            }
            if state.settled {
                return Err(match &state.known {
                    None => state.why_none().into(),
                    Some(_) if state.foreign.iter().any(|f| f == blob) => io::ErrorKind::InvalidData.into(),
                    // Written since the unlock, perhaps with another
                    // process's key: the next unlock finds out
                    Some(_) => io::Error::other("the file was encrypted with a key that is not known yet"),
                });
            }
            state.known.clone()
        };
        // Another process may have stored its key after this one looked
        let keys = self.ask(known.as_ref(), |s| s.keystore.keys(&s.name))?;
        open_with(&keys, blob).ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    /// Encrypts a plain file that was just read. It stays plain if that
    /// fails: its keys are of use either way.
    fn encrypt_plain(&self, path: &Path, data: &[u8]) {
        let done = match self.key_for_writing() {
            Ok(key) => seal(&key, SCOPE, data).and_then(|sealed| replace_file(path, &sealed)),
            Err(KeystoreError::Missing) => {
                self.warn_of_plain_files();
                return;
            }
            Err(e) => Err(e.into()),
        };
        match done {
            Ok(()) => tracing::info!("a pairing file was plain text and is now encrypted"),
            Err(e) => tracing::warn!("a pairing file is still plain text: {e}"),
        }
    }

    /// The key for new files, made and stored if there is none yet
    fn key_for_writing(&self) -> Result<FileKey, KeystoreError> {
        let held = {
            let state = lock(&self.keys);
            match &state.known {
                Some(keys) => Some(keys.clone()),
                None if state.settled => return Err(state.why_none()),
                None => None,
            }
        };
        let keys = match held {
            Some(keys) => keys,
            None => self.fetch_or_make(None)?,
        };
        keys.first().cloned().ok_or_else(|| KeystoreError::Failed("no key".to_owned()))
    }

    /// The keystore's keys, one made and stored if there is none yet.
    /// `stale` as in [`SecretStore::ask`].
    fn fetch_or_make(&self, stale: Option<&Arc<Vec<FileKey>>>) -> Result<Arc<Vec<FileKey>>, KeystoreError> {
        self.ask(stale, |s| {
            let keys = s.keystore.keys(&s.name)?;
            if !keys.is_empty() {
                return Ok(keys);
            }
            let key = FileKey::random().map_err(|_| KeystoreError::Failed("no random numbers".to_owned()))?;
            s.keystore.store(&s.name, &key)?;
            // Read back: one is really there, and if another process stored
            // its own at the same time, both use the same one. A keystore
            // with room for one key (the Keychain) has only the other's then
            let keys = s.keystore.keys(&s.name)?;
            if keys.is_empty() { Err(KeystoreError::Failed("the key was not kept".to_owned())) } else { Ok(keys) }
        })
    }

    /// Asks the keystore and keeps its answer. Not if the keys are known,
    /// unless they are `stale`: those the caller found not to be enough.
    /// Other threads wait for the same answer instead of asking the user
    /// again.
    fn ask(
        &self,
        stale: Option<&Arc<Vec<FileKey>>>,
        question: impl FnOnce(&SecretStore) -> Result<Vec<FileKey>, KeystoreError>,
    ) -> Result<Arc<Vec<FileKey>>, KeystoreError> {
        let _asking = lock(&self.asking);
        {
            let state = lock(&self.keys);
            if let Some(known) = &state.known
                && !stale.is_some_and(|s| Arc::ptr_eq(s, known))
            {
                return Ok(known.clone());
            }
            if let Some((at, e)) = &state.error
                && at.elapsed() < self.ask_again_after
            {
                return Err(e.clone());
            }
        }
        let answer = question(self);
        let mut state = lock(&self.keys);
        match answer {
            Ok(keys) => {
                let keys = Arc::new(keys);
                state.known = (!keys.is_empty()).then(|| keys.clone());
                state.error = None;
                Ok(keys)
            }
            Err(e) => {
                state.error = Some((Instant::now(), e.clone()));
                Err(e)
            }
        }
    }

    fn warn_of_plain_files(&self) {
        if !self.warned.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "No system keyring is in use, so the pairing keys are saved without encryption, in files only this user account can read."
            );
        }
    }
}

/// What follows the magic in each file of `folder` that a key of the
/// keystore may open. Not those set aside, which nobody reads.
fn encrypted_files(folder: &Path) -> Vec<Vec<u8>> {
    let Ok(files) = fs::read_dir(folder) else { return Vec::new() };
    files
        .flatten()
        .map(|file| file.path())
        .filter(|path| !path.extension().is_some_and(|e| e == "undecryptable" || e == "tmp"))
        .filter_map(|path| fs::read(path).ok()?.strip_prefix(KEYSTORE_MAGIC.as_slice()).map(<[u8]>::to_vec))
        .filter(|blob| blob.first() == Some(&VERSION))
        .collect()
}

fn from_windows() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "the file was encrypted on Windows and can only be read there")
}

/// Whether the file at `path` is one that this module encrypted
fn is_ours(path: &Path) -> bool {
    let mut start = [0; KEYSTORE_MAGIC.len()];
    File::open(path).and_then(|mut f| f.read_exact(&mut start)).is_ok() && start == *KEYSTORE_MAGIC
}

// ---- The format ----------------------------------------------------------

/// The first byte after the magic. Not 1, which is how Windows' blobs start
/// ([`DPAPI_START`]): `unprotect` gets a blob without its magic and still
/// tells the two apart.
const VERSION: u8 = 2;
const DPAPI_START: u8 = 1;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

/// What the tag covers beside the data
fn bound(scope: Scope) -> Vec<u8> {
    let scope: &[u8] = match scope {
        Scope::User => b"user",
        Scope::Service => b"service",
    };
    [KEYSTORE_MAGIC.as_slice(), &[VERSION], scope].concat()
}

fn random(buf: &mut [u8]) -> io::Result<()> {
    getrandom::fill(buf).map_err(|_| io::Error::other("the system gave no random numbers"))
}

/// `data` as a whole encrypted file
fn seal(key: &FileKey, scope: Scope, data: &[u8]) -> io::Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    random(&mut nonce)?;
    let head = KEYSTORE_MAGIC.len() + 1 + NONCE_LEN;
    // As large as it gets, so that no copy of the plain text is left behind
    let mut out = Vec::with_capacity(head + data.len() + TAG_LEN);
    out.extend_from_slice(KEYSTORE_MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(data);
    let tag = key
        .cipher()
        .encrypt_inout_detached(&XNonce::from(nonce), &bound(scope), (&mut out[head..]).into())
        .map_err(|_| io::Error::other("the data is too large to encrypt"))?;
    out.extend_from_slice(&tag);
    Ok(out)
}

/// The data of an encrypted file's content after the magic; None if it is
/// damaged, or of another key or scope
fn open(key: &FileKey, scope: Scope, blob: &[u8]) -> Option<Vec<u8>> {
    let (version, rest) = blob.split_first()?;
    let (nonce, rest) = rest.split_first_chunk::<NONCE_LEN>()?;
    let (data, tag) = rest.split_last_chunk::<TAG_LEN>()?;
    if *version != VERSION {
        return None;
    }
    let mut data = data.to_vec();
    key.cipher()
        .decrypt_inout_detached(&XNonce::from(*nonce), &bound(scope), data.as_mut_slice().into(), &Tag::from(*tag))
        .ok()?;
    Some(data)
}

// ---- Files for this user alone -------------------------------------------

/// A secret file and its folder: for this user alone
const SECRET_FILE: u32 = 0o600;
const SECRET_FOLDER: u32 = 0o700;

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Puts a file with `content` at `path`. The folder is made, and the old
/// file stays until the new one is complete.
fn replace_file(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(SECRET_FOLDER).create(dir)?;
    }
    let tmp = with_suffix(path, ".tmp");
    // One left behind by a crash
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    write_private(&tmp, content).and_then(|()| fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Takes the other users' access to a secret file away, which a file copied
/// here from elsewhere may give
fn keep_private(path: &Path) -> io::Result<()> {
    let file = File::open(path)?;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        file.set_permissions(Permissions::from_mode(SECRET_FILE))?;
    }
    Ok(())
}

/// Writes a new file that no other user can open at any moment
fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(SECRET_FILE).open(path)?;
    file.write_all(content)?;
    file.sync_all()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A keystore in memory, which other stores share as other processes
    /// would
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<FakeState>>);

    #[derive(Default)]
    struct FakeState {
        items: Vec<(ItemName, FileKey)>,
        error: Option<KeystoreError>,
        asked: u32,
    }

    impl Fake {
        fn fails(&self, error: Option<KeystoreError>) {
            lock(&self.0).error = error;
        }

        fn asked(&self) -> u32 {
            lock(&self.0).asked
        }

        fn clear(&self) {
            lock(&self.0).items.clear();
        }
    }

    impl Keystore for Fake {
        fn keys(&self, name: &ItemName) -> Result<Vec<FileKey>, KeystoreError> {
            let mut s = lock(&self.0);
            s.asked += 1;
            match &s.error {
                Some(e) => Err(e.clone()),
                None => Ok(s.items.iter().filter(|(n, _)| n == name).map(|(_, k)| k.clone()).collect()),
            }
        }

        fn store(&self, name: &ItemName, key: &FileKey) -> Result<(), KeystoreError> {
            lock(&self.0).items.push((name.clone(), key.clone()));
            Ok(())
        }
    }

    /// A store as a new process has it. It asks the keystore every time.
    pub(crate) fn store(keystore: impl Keystore + 'static, without: WithoutKeystore, instance: &str) -> SecretStore {
        let mut s = SecretStore::named(Box::new(keystore), without, ItemName::new(instance, SCOPE));
        s.ask_again_after = Duration::ZERO;
        s
    }

    fn process(keystore: &Fake) -> SecretStore {
        store(keystore.clone(), WithoutKeystore::PlainFiles, "")
    }

    /// A folder of the test's own, not made yet, and gone after it
    pub(crate) struct Folder(PathBuf);

    impl Folder {
        pub(crate) fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("bluecaster-secrets-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Folder(dir)
        }

        pub(crate) fn file(&self) -> PathBuf {
            self.0.join("pairing").join("keys")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A file every user can read, in a folder every user can open
    fn put(file: &Path, data: &[u8]) {
        let dir = file.parent().unwrap();
        fs::create_dir_all(dir).unwrap();
        fs::set_permissions(dir, Permissions::from_mode(0o755)).unwrap();
        fs::write(file, data).unwrap();
        fs::set_permissions(file, Permissions::from_mode(0o644)).unwrap();
    }

    fn kind<T: fmt::Debug>(r: io::Result<T>) -> io::ErrorKind {
        r.unwrap_err().kind()
    }

    /// What `f` writes to the log
    pub(crate) fn logged(f: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                lock(&self.0).extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let log = tracing_subscriber::fmt().with_ansi(false).with_writer(move || writer.clone()).finish();
        tracing::subscriber::with_default(log, f);
        String::from_utf8(lock(&sink.0).clone()).unwrap()
    }

    // ---- The format

    #[test]
    fn sealed_data_opens_again() {
        let key = FileKey::random().unwrap();
        for data in [b"".as_slice(), b"a link key"] {
            let file = seal(&key, Scope::User, data).unwrap();
            assert_eq!(file.len(), 8 + 1 + 24 + data.len() + 16);
            let blob = file.strip_prefix(KEYSTORE_MAGIC).unwrap();
            assert_eq!(open(&key, Scope::User, blob).as_deref(), Some(data));
            assert_eq!(open(&key, Scope::Service, blob), None);
            assert_eq!(open(&FileKey::random().unwrap(), Scope::User, blob), None);
            // A new nonce each time
            assert_ne!(seal(&key, Scope::User, data).unwrap()[9..33], file[9..33]);
        }
    }

    #[test]
    fn a_changed_or_cut_file_does_not_open() {
        let key = FileKey::random().unwrap();
        let file = seal(&key, Scope::User, b"a link key").unwrap();
        // Version, nonce, data and tag
        let blob = &file[8..];
        for i in 0..blob.len() {
            let mut changed = blob.to_vec();
            changed[i] ^= 1;
            assert_eq!(open(&key, Scope::User, &changed), None, "byte {i}");
            assert_eq!(open(&key, Scope::User, &blob[..i]), None, "{i} bytes");
        }
        assert_eq!(open(&key, Scope::User, &[blob, b"x"].concat()), None);
    }

    /// The tag covers the magic and the version, too: a later format cannot
    /// be passed off as this one
    #[test]
    fn the_tag_covers_the_header() {
        assert_eq!(bound(Scope::User), b"BCKEYST1\x02user");
        assert_eq!(bound(Scope::Service), b"BCKEYST1\x02service");
    }

    #[test]
    fn a_key_is_never_shown() {
        assert_eq!(format!("{:?}", FileKey::random().unwrap()), "FileKey(..)");
        assert!(FileKey::from_bytes(&[7; 31]).is_none());
        assert_eq!(FileKey::from_bytes(&[7; 32]).unwrap().as_bytes(), [7; 32]);
    }

    #[test]
    fn the_names_in_the_keystore() {
        let app = ItemName::new("", Scope::User);
        assert_eq!(app.application, "io.github.seiyafunaokajp.bluecaster");
        assert_eq!((app.scope, app.label.as_str()), ("user", "BlueCaster pairing data key"));
        let test = ItemName::new("-try", Scope::Service);
        assert_eq!(test.application, "io.github.seiyafunaokajp.bluecaster-try");
        assert_eq!((test.scope, test.label.as_str()), ("service", "BlueCaster pairing data key (try)"));
    }

    // ---- With a keystore

    #[test]
    fn a_secret_is_encrypted_and_this_users_alone() {
        let (dir, keystore) = (Folder::new("encrypted"), Fake::default());
        let (file, s) = (dir.file(), process(&keystore));
        assert_eq!(kind(s.read_secret(&file)), io::ErrorKind::NotFound);
        assert_eq!(keystore.asked(), 0, "no file, no question");
        s.write_secret(&file, b"first").unwrap();
        s.write_secret(&file, b"second").unwrap();
        let on_disk = fs::read(&file).unwrap();
        assert!(os_api::secrets::is_encrypted(&on_disk));
        assert!(!on_disk.windows(6).any(|w| w == b"second"));
        assert_eq!(s.read_secret(&file).unwrap(), b"second");
        assert_eq!(s.unprotect(&on_disk[8..]).unwrap(), b"second");
        assert_eq!((mode(&file), mode(file.parent().unwrap()), mode(&dir.0)), (0o600, 0o700, 0o700));
        assert_eq!(keystore.asked(), 2, "looked, stored, read back, then kept");
        // The next start, with the same key
        assert_eq!(process(&keystore).read_secret(&file).unwrap(), b"second");
        assert_eq!(lock(&keystore.0).items.len(), 1);
        // A renamed file still opens
        let moved = file.with_file_name("moved");
        fs::rename(&file, &moved).unwrap();
        assert_eq!(s.read_secret(&moved).unwrap(), b"second");
    }

    #[test]
    fn a_plain_file_is_encrypted_when_read() {
        for without in [WithoutKeystore::PlainFiles, WithoutKeystore::Refuse] {
            let dir = Folder::new("plain");
            let (file, s) = (dir.file(), store(Fake::default(), without, ""));
            put(&file, b"key");
            assert_eq!(s.read_secret(&file).unwrap(), b"key");
            assert!(is_ours(&file));
            assert_eq!(mode(&file), 0o600);
            assert_eq!(s.read_secret(&file).unwrap(), b"key");
            // Nothing in it: stays
            put(&file, b"");
            assert_eq!(s.read_secret(&file).unwrap(), b"");
            assert_eq!(fs::read(&file).unwrap(), b"");
        }
    }

    #[test]
    fn a_file_no_key_opens_is_set_aside() {
        let (dir, keystore) = (Folder::new("aside"), Fake::default());
        let file = dir.file();
        let aside = file.with_file_name("keys.undecryptable");
        process(&keystore).write_secret(&file, b"key").unwrap();
        let good = fs::read(&file).unwrap();
        // Damaged, cut, and the key gone from the keystore
        let mut damaged = good.clone();
        *damaged.last_mut().unwrap() ^= 1;
        for (content, key_gone) in [(&damaged[..], false), (&good[..20], false), (&good[..8], false), (&good[..], true)]
        {
            if key_gone {
                keystore.clear();
            }
            fs::write(&file, content).unwrap();
            let s = process(&keystore);
            assert_eq!(kind(s.read_secret(&file)), io::ErrorKind::NotFound);
            assert!(!file.exists());
            assert_eq!(fs::read(&aside).unwrap(), content);
        }
        // Paired anew
        let s = process(&keystore);
        s.write_secret(&file, b"new").unwrap();
        assert_eq!(s.read_secret(&file).unwrap(), b"new");
    }

    /// Two processes that both found no key and stored one each
    #[test]
    fn a_key_stored_by_another_process_is_found() {
        let (dir, keystore) = (Folder::new("two"), Fake::default());
        let (file, one) = (dir.file(), process(&keystore));
        one.write_secret(&file, b"one").unwrap();
        let other = FileKey::random().unwrap();
        keystore.store(&ItemName::new("", SCOPE), &other).unwrap();
        fs::write(&file, seal(&other, SCOPE, b"two").unwrap()).unwrap();
        assert_eq!(one.read_secret(&file).unwrap(), b"two");
    }

    /// The same where the keystore has room for one key: the first one stays
    #[test]
    fn a_key_another_process_stored_first_is_used() {
        struct Taken(FileKey, AtomicBool);
        impl Keystore for Taken {
            fn keys(&self, _name: &ItemName) -> Result<Vec<FileKey>, KeystoreError> {
                Ok(if self.1.load(Ordering::Relaxed) { vec![self.0.clone()] } else { Vec::new() })
            }

            /// The other process was faster
            fn store(&self, _name: &ItemName, _key: &FileKey) -> Result<(), KeystoreError> {
                self.1.store(true, Ordering::Relaxed);
                Ok(())
            }
        }
        let (dir, other) = (Folder::new("taken"), FileKey::random().unwrap());
        let s = store(Taken(other.clone(), AtomicBool::new(false)), WithoutKeystore::Refuse, "");
        s.write_secret(&dir.file(), b"key").unwrap();
        assert_eq!(open(&other, SCOPE, &fs::read(dir.file()).unwrap()[8..]).unwrap(), b"key");
    }

    #[test]
    fn windows_and_newer_files_stay() {
        let dir = Folder::new("foreign");
        let (file, s) = (dir.file(), process(&Fake::default()));
        for content in [&b"BCDPAPI1\x01\0\0\0blob"[..], b"BCKEYST1\x03later"] {
            put(&file, content);
            assert_eq!(kind(s.read_secret(&file)), io::ErrorKind::Unsupported);
            assert_eq!(kind(s.unprotect(&content[8..])), io::ErrorKind::Unsupported);
            assert_eq!(fs::read(&file).unwrap(), content);
        }
    }

    // ---- Without a keystore

    #[test]
    fn who_may_save_plain_text() {
        use WithoutKeystore::{PlainFiles, Refuse};
        assert!(may_save_plain(PlainFiles, &KeystoreError::Missing, false));
        assert!(!may_save_plain(PlainFiles, &KeystoreError::Missing, true));
        assert!(!may_save_plain(Refuse, &KeystoreError::Missing, false));
        for e in [KeystoreError::Locked, KeystoreError::NoAnswer, KeystoreError::Failed(String::new())] {
            assert!(!may_save_plain(PlainFiles, &e, false));
        }
    }

    #[test]
    fn without_a_keystore_the_files_are_plain_and_private() {
        let dir = Folder::new("fallback");
        let (file, s) = (dir.file(), store(NoKeystore, WithoutKeystore::PlainFiles, ""));
        let log = logged(|| {
            s.write_secret(&file, b"first").unwrap();
            // Over the old file, with one a crash left behind
            fs::write(file.with_file_name("keys.tmp"), b"half").unwrap();
            s.write_secret(&file, b"second").unwrap();
            assert_eq!(s.read_secret(&file).unwrap(), b"second");
        });
        assert_eq!(fs::read(&file).unwrap(), b"second");
        assert!(!file.with_file_name("keys.tmp").exists());
        assert_eq!((mode(&file), mode(file.parent().unwrap()), mode(&dir.0)), (0o600, 0o700, 0o700));
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("WARN") && log.contains("without encryption"), "{log}");
    }

    #[test]
    fn a_copied_plain_file_becomes_private() {
        let dir = Folder::new("copied");
        let (file, s) = (dir.file(), store(NoKeystore, WithoutKeystore::PlainFiles, ""));
        put(&file, b"key");
        assert_eq!(s.read_secret(&file).unwrap(), b"key");
        assert_eq!(mode(&file), 0o600);
        put(&file, b"old");
        s.write_secret(&file, b"new").unwrap();
        assert_eq!(mode(&file), 0o600);
        // The folder was there before and stays as it is
        assert_eq!(mode(file.parent().unwrap()), 0o755);
    }

    #[test]
    fn a_system_can_refuse_plain_files() {
        let dir = Folder::new("refuse");
        let (file, s) = (dir.file(), store(NoKeystore, WithoutKeystore::Refuse, ""));
        assert_eq!(kind(s.write_secret(&file, b"key")), io::ErrorKind::Unsupported);
        assert!(!file.exists());
        // One from before is still read
        put(&file, b"key");
        assert_eq!(s.read_secret(&file).unwrap(), b"key");
        assert_eq!(fs::read(&file).unwrap(), b"key");
    }

    #[test]
    fn an_encrypted_file_waits_for_its_keystore() {
        let (dir, keystore) = (Folder::new("waits"), Fake::default());
        let file = dir.file();
        process(&keystore).write_secret(&file, b"key").unwrap();
        let on_disk = fs::read(&file).unwrap();
        for (error, expected) in [
            (KeystoreError::Missing, io::ErrorKind::Unsupported),
            (KeystoreError::Locked, io::ErrorKind::PermissionDenied),
            (KeystoreError::NoAnswer, io::ErrorKind::TimedOut),
            (KeystoreError::Failed("x".into()), io::ErrorKind::Other),
        ] {
            keystore.fails(Some(error));
            // Not even one that was not read before is written over
            assert_eq!(kind(process(&keystore).write_secret(&file, b"new")), expected);
            let s = process(&keystore);
            assert_eq!(kind(s.read_secret(&file)), expected);
            // Unlocked now, but the core still thinks the file was empty
            keystore.fails(None);
            assert!(s.write_secret(&file, b"new").is_err());
            assert_eq!(fs::read(&file).unwrap(), on_disk);
            assert_eq!(s.read_secret(&file).unwrap(), b"key");
            s.write_secret(&file, b"key").unwrap();
            fs::write(&file, &on_disk).unwrap();
        }
    }

    #[test]
    fn a_locked_keystore_saves_no_plain_text() {
        let (dir, keystore) = (Folder::new("locked"), Fake::default());
        let (file, s) = (dir.file(), process(&keystore));
        keystore.fails(Some(KeystoreError::Locked));
        assert_eq!(kind(s.write_secret(&file, b"key")), io::ErrorKind::PermissionDenied);
        assert!(!file.exists());
        // A plain one from before is read, and encrypted once it is unlocked
        put(&file, b"key");
        assert_eq!(s.read_secret(&file).unwrap(), b"key");
        assert_eq!(fs::read(&file).unwrap(), b"key");
        keystore.fails(None);
        assert_eq!(s.read_secret(&file).unwrap(), b"key");
        assert!(is_ours(&file));
    }

    #[test]
    fn an_error_answers_for_a_while() {
        let (dir, keystore) = (Folder::new("again"), Fake::default());
        let (file, mut s) = (dir.file(), process(&keystore));
        s.ask_again_after = ASK_AGAIN_AFTER;
        keystore.fails(Some(KeystoreError::Locked));
        for _ in 0..3 {
            assert!(s.write_secret(&file, b"key").is_err());
        }
        assert_eq!(keystore.asked(), 1);
    }

    // ---- Unlocked before the stack starts

    /// A keystore with a prompt on the screen: it answers once the lock is
    /// free
    #[derive(Clone, Default)]
    struct Prompt(Fake, Arc<Mutex<()>>);

    impl Keystore for Prompt {
        fn keys(&self, name: &ItemName) -> Result<Vec<FileKey>, KeystoreError> {
            let keys = self.0.keys(name);
            drop(lock(&self.1));
            keys
        }

        fn store(&self, name: &ItemName, key: &FileKey) -> Result<(), KeystoreError> {
            self.0.store(name, key)
        }
    }

    #[test]
    fn an_unlocked_store_asks_no_more() {
        let (dir, keystore) = (Folder::new("unlock"), Fake::default());
        let (file, s) = (dir.file(), process(&keystore));
        // Nothing saved yet, not even a folder: the key is made already
        s.unlock(file.parent().unwrap()).unwrap();
        assert_eq!((keystore.asked(), lock(&keystore.0).items.len()), (2, 1));
        // From here on a question would fail
        keystore.fails(Some(KeystoreError::NoAnswer));
        s.write_secret(&file, b"key").unwrap();
        assert!(is_ours(&file));
        assert_eq!(s.read_secret(&file).unwrap(), b"key");
        s.unlock(file.parent().unwrap()).unwrap();
        assert_eq!(keystore.asked(), 2);
        // The next start reads it with one question
        keystore.fails(None);
        let next = process(&keystore);
        next.unlock(file.parent().unwrap()).unwrap();
        assert_eq!(next.read_secret(&file).unwrap(), b"key");
        assert_eq!(keystore.asked(), 3);
    }

    #[test]
    fn a_refused_store_fails_at_once_and_keeps_the_files() {
        for without in [WithoutKeystore::PlainFiles, WithoutKeystore::Refuse] {
            let (dir, keystore) = (Folder::new("refused"), Fake::default());
            let file = dir.file();
            let (folder, new) = (file.parent().unwrap(), file.with_file_name("new"));
            process(&keystore).write_secret(&file, b"key").unwrap();
            let on_disk = fs::read(&file).unwrap();
            let s = store(keystore.clone(), without, "");
            keystore.fails(Some(KeystoreError::Locked));
            assert_eq!(kind(s.unlock(folder)), io::ErrorKind::PermissionDenied);
            let asked = keystore.asked();
            // Unlocked by now, but nothing asks before the next unlock
            keystore.fails(None);
            assert_eq!(kind(s.read_secret(&file)), io::ErrorKind::PermissionDenied);
            assert_eq!(kind(s.write_secret(&file, b"other")), io::ErrorKind::PermissionDenied);
            assert_eq!(kind(s.write_secret(&new, b"new")), io::ErrorKind::PermissionDenied);
            assert_eq!(keystore.asked(), asked);
            assert_eq!(fs::read(&file).unwrap(), on_disk);
            assert!(!new.exists());
            s.unlock(folder).unwrap();
            assert_eq!(s.read_secret(&file).unwrap(), b"key");
            s.write_secret(&new, b"new").unwrap();
        }
    }

    #[test]
    fn a_missing_keystore_is_an_error_only_if_it_is_needed() {
        let dir = Folder::new("unlock-missing");
        let file = dir.file();
        let folder = file.parent().unwrap();
        assert_eq!(
            kind(store(NoKeystore, WithoutKeystore::Refuse, "").unlock(folder)),
            io::ErrorKind::Unsupported,
            "nothing can be saved"
        );
        let s = store(NoKeystore, WithoutKeystore::PlainFiles, "");
        s.unlock(folder).unwrap();
        s.write_secret(&file, b"plain").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"plain");
        process(&Fake::default()).write_secret(&file, b"key").unwrap();
        assert_eq!(kind(s.unlock(folder)), io::ErrorKind::Unsupported);
        assert!(s.write_secret(&file, b"plain").is_err());
        assert!(is_ours(&file));
        // One set aside is not needed
        fs::rename(&file, file.with_file_name("keys.undecryptable")).unwrap();
        s.unlock(folder).unwrap();
    }

    #[test]
    fn an_unlock_tells_foreign_files_from_new_ones() {
        let (dir, keystore) = (Folder::new("unlock-foreign"), Fake::default());
        let file = dir.file();
        let (folder, late) = (file.parent().unwrap(), file.with_file_name("late"));
        process(&keystore).write_secret(&file, b"key").unwrap();
        keystore.clear();
        let s = process(&keystore);
        s.unlock(folder).unwrap();
        // Another process stores a key and writes a file after the unlock
        let other = FileKey::random().unwrap();
        keystore.store(&ItemName::new("", SCOPE), &other).unwrap();
        fs::write(&late, seal(&other, SCOPE, b"late").unwrap()).unwrap();
        let asked = keystore.asked();
        assert_eq!(kind(s.read_secret(&file)), io::ErrorKind::NotFound);
        assert!(file.with_file_name("keys.undecryptable").exists());
        assert_eq!(kind(s.read_secret(&late)), io::ErrorKind::Other);
        assert_eq!(keystore.asked(), asked);
        s.unlock(folder).unwrap();
        assert_eq!(s.read_secret(&late).unwrap(), b"late");
    }

    /// The stack's thread, while another one unlocks the store again
    #[test]
    fn a_prompt_holds_up_no_read_or_write() {
        let (dir, keystore) = (Folder::new("prompt"), Prompt::default());
        let file = dir.file();
        let folder = file.parent().unwrap();
        let s = store(keystore.clone(), WithoutKeystore::Refuse, "");
        keystore.0.fails(Some(KeystoreError::Locked));
        assert!(s.unlock(folder).is_err());
        let asked = keystore.0.asked();
        let prompt = lock(&keystore.1);
        std::thread::scope(|scope| {
            let again = scope.spawn(|| s.unlock(folder));
            while keystore.0.asked() == asked {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(kind(s.write_secret(&file, b"key")), io::ErrorKind::PermissionDenied);
            assert!(!again.is_finished());
            drop(prompt);
            assert!(again.join().unwrap().is_err());
        });
    }

    /// Two threads at the start: one question
    #[test]
    fn threads_share_one_answer() {
        let (dir, keystore) = (Folder::new("shared"), Prompt::default());
        let file = dir.file();
        let s = store(keystore.clone(), WithoutKeystore::Refuse, "");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| s.unlock(file.parent().unwrap()).unwrap());
            }
        });
        assert_eq!(keystore.0.asked(), 2, "looked, stored, read back");
    }

    #[test]
    fn a_failed_write_leaves_no_file_behind() {
        let dir = Folder::new("failed");
        // A folder in the file's place, which no file can replace
        let file = dir.file();
        fs::create_dir_all(&file).unwrap();
        assert!(process(&Fake::default()).write_secret(&file, b"key").is_err());
        assert!(file.is_dir());
        assert!(!file.with_file_name("keys.tmp").exists());
    }
}
