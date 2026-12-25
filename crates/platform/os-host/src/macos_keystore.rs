//! The key of the secret files in the user's Keychain: a generic password,
//! with the application as its service and the scope as its account.
//!
//! macOS asks the user itself, inside a call and for as long as they take,
//! when the keychain is locked or when the item was made by a program with
//! another signature. So each question runs on a thread of its own, and the
//! caller waits for it no longer than [`CALLS`], or [`PROMPT`] while the user
//! is asked. A question is first asked with macOS' prompts turned off, which
//! tells a keychain that needs the user from one that does not answer.
//!
//! A call that waits for the user cannot be ended from here. Its thread and
//! its prompt stay until the user answers, and no second one is started
//! beside it. The user is asked again only after a restart if they refused or
//! let the prompt time out. Later calls only look whether the keychain was
//! unlocked since.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use core_foundation::data::CFData;
use security_framework::base::Error;
use security_framework::item::{ItemAddOptions, ItemAddValue, ItemClass};
use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
use security_framework::passwords::{PasswordOptions, generic_password};
use zeroize::Zeroizing;

use crate::secret_store::{FileKey, ItemName, Keystore, KeystoreError};

/// For a question that needs no user
const CALLS: Duration = Duration::from_secs(10);
/// For the user to type the keychain's password
const PROMPT: Duration = Duration::from_secs(60);

// SecBase.h
const USER_CANCELED: i32 = -128;
const NOT_AVAILABLE: i32 = -25291;
const AUTH_FAILED: i32 = -25293;
const NO_SUCH_KEYCHAIN: i32 = -25294;
const DUPLICATE_ITEM: i32 = -25299;
const ITEM_NOT_FOUND: i32 = -25300;
const NO_DEFAULT_KEYCHAIN: i32 = -25307;
const INTERACTION_NOT_ALLOWED: i32 = -25308;
const INTERACTION_REQUIRED: i32 = -25315;

pub(crate) struct Keychain {
    /// The user was asked and did not agree, or not in time
    declined: AtomicBool,
    /// A question's thread is still running
    busy: Arc<AtomicBool>,
    calls: Duration,
    prompt: Duration,
}

impl Default for Keychain {
    fn default() -> Keychain {
        Keychain { declined: AtomicBool::new(false), busy: Arc::default(), calls: CALLS, prompt: PROMPT }
    }
}

impl Keystore for Keychain {
    /// One at most: a keychain holds one item per service and account
    fn keys(&self, name: &ItemName) -> Result<Vec<FileKey>, KeystoreError> {
        let name = name.clone();
        self.question(move |may_prompt| keys(&name, may_prompt))
    }

    fn store(&self, name: &ItemName, key: &FileKey) -> Result<(), KeystoreError> {
        let (name, key) = (name.clone(), key.clone());
        self.question(move |may_prompt| store(&name, &key, may_prompt))
    }
}

/// Clears [`Keychain::busy`] when the question's thread is done with it, also
/// if it panics or never started
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Keychain {
    /// Asks `question` (whether macOS may prompt) without the user, then with
    /// them if it takes them and they did not decline before
    fn question<T: Send + 'static>(
        &self,
        question: impl Fn(bool) -> Result<T, KeystoreError> + Clone + Send + 'static,
    ) -> Result<T, KeystoreError> {
        let quiet = question.clone();
        let answer = self.within(self.calls, move || quiet(false));
        if !matches!(answer, Err(KeystoreError::Locked)) || self.declined.load(Ordering::Relaxed) {
            return answer;
        }
        match self.within(self.prompt, move || question(true)) {
            Err(KeystoreError::Locked | KeystoreError::NoAnswer) => {
                self.declined.store(true, Ordering::Relaxed);
                Err(KeystoreError::Locked)
            }
            other => other,
        }
    }

    /// Runs `call` on a thread of its own; NoAnswer after `limit`, or while
    /// an earlier one still runs
    fn within<T: Send + 'static>(
        &self,
        limit: Duration,
        call: impl FnOnce() -> Result<T, KeystoreError> + Send + 'static,
    ) -> Result<T, KeystoreError> {
        if self.busy.swap(true, Ordering::Acquire) {
            return Err(KeystoreError::NoAnswer);
        }
        let busy = Busy(self.busy.clone());
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("keychain".into())
            .spawn(move || {
                let answer = {
                    let _busy = busy;
                    call()
                };
                let _ = tx.send(answer);
            })
            .map_err(|_| KeystoreError::Failed("no thread".to_owned()))?;
        rx.recv_timeout(limit).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => KeystoreError::NoAnswer,
            mpsc::RecvTimeoutError::Disconnected => KeystoreError::Failed("the question ended early".to_owned()),
        })?
    }
}

/// Turns macOS' prompts off for this process until the guard drops. A call
/// that needs the user is then an error. One question runs at a time, so no
/// other one's guard turns them on again in between.
fn quiet_unless(may_prompt: bool) -> Result<Option<KeychainUserInteractionLock>, KeystoreError> {
    if may_prompt { Ok(None) } else { SecKeychain::disable_user_interaction().map(Some).map_err(failed) }
}

fn keys(name: &ItemName, may_prompt: bool) -> Result<Vec<FileKey>, KeystoreError> {
    let _quiet = quiet_unless(may_prompt)?;
    match generic_password(PasswordOptions::new_generic_password(&name.application, name.scope)) {
        Ok(secret) => {
            let secret = Zeroizing::new(secret);
            // Not "none": that would set the files aside
            let key = FileKey::from_bytes(&secret).ok_or_else(|| KeystoreError::Failed("not a key".to_owned()))?;
            Ok(vec![key])
        }
        Err(e) if e.code() == ITEM_NOT_FOUND => {
            // Without any keychain nothing is found either
            SecKeychain::default().map_err(failed)?;
            Ok(Vec::new())
        }
        Err(e) => Err(failed(e)),
    }
}

/// Adds and never updates: the crate's `set_generic_password` would replace
/// a key that is there already and has files of its own
fn store(name: &ItemName, key: &FileKey, may_prompt: bool) -> Result<(), KeystoreError> {
    let _quiet = quiet_unless(may_prompt)?;
    // CoreFoundation's copy of the key is freed but cannot be wiped from here
    let data = CFData::from_buffer(key.as_bytes());
    let mut item = ItemAddOptions::new(ItemAddValue::Data { class: ItemClass::generic_password(), data });
    item.set_service(&name.application).set_account_name(name.scope).set_label(&name.label);
    match item.add() {
        Err(e) if e.code() != DUPLICATE_ITEM => Err(failed(e)),
        _ => Ok(()),
    }
}

fn failed(e: Error) -> KeystoreError {
    of_status(e.code())
}

/// Keeps the number of an error only, not the system's text for it
fn of_status(status: i32) -> KeystoreError {
    match status {
        USER_CANCELED | AUTH_FAILED | INTERACTION_NOT_ALLOWED | INTERACTION_REQUIRED => KeystoreError::Locked,
        NOT_AVAILABLE | NO_SUCH_KEYCHAIN | NO_DEFAULT_KEYCHAIN => KeystoreError::Missing,
        other => KeystoreError::Failed(format!("OSStatus {other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicU32;

    use super::*;
    use crate::secret_store::tests::{Folder, mode, store as secret_store};
    use crate::secret_store::{SCOPE, WithoutKeystore};
    use os_api::secrets::KEYSTORE_MAGIC;

    /// The test's own key, never the app's
    const INSTANCE: &str = "-os-host-test";

    /// Never shows a prompt, which nobody would answer on a build machine
    fn never_asks() -> Keychain {
        Keychain { declined: AtomicBool::new(true), ..Keychain::default() }
    }

    /// Deletes the test's key; whether there was one
    fn delete_key() -> Result<bool, KeystoreError> {
        let name = ItemName::new(INSTANCE, SCOPE);
        never_asks().question(move |may_prompt| {
            let _quiet = quiet_unless(may_prompt)?;
            match security_framework::passwords::delete_generic_password(&name.application, name.scope) {
                Ok(()) => Ok(true),
                Err(e) if e.code() == ITEM_NOT_FOUND => Ok(false),
                Err(e) => Err(failed(e)),
            }
        })
    }

    #[test]
    fn what_a_status_means() {
        for status in [-128, -25293, -25308, -25315] {
            assert_eq!(of_status(status), KeystoreError::Locked);
        }
        for status in [-25291, -25294, -25307] {
            assert_eq!(of_status(status), KeystoreError::Missing);
        }
        assert_eq!(of_status(-34018), KeystoreError::Failed("OSStatus -34018".to_owned()));
    }

    #[test]
    fn the_user_is_asked_once_and_only_if_needed() {
        // Not at all
        let k = Keychain::default();
        assert_eq!(k.question(Ok), Ok(false));
        for error in [KeystoreError::Missing, KeystoreError::Failed(String::new())] {
            let e = error.clone();
            let answer =
                k.question(move |may_prompt| if may_prompt { panic!("asked") } else { Err::<(), _>(e.clone()) });
            assert_eq!(answer, Err(error));
        }
        // They unlock it
        assert_eq!(k.question(|may_prompt| if may_prompt { Ok(1) } else { Err(KeystoreError::Locked) }), Ok(1));
        // They refuse, and are left alone from then on
        let prompts = Arc::new(AtomicU32::new(0));
        for _ in 0..2 {
            let prompts = prompts.clone();
            let answer = k.question(move |may_prompt| {
                prompts.fetch_add(may_prompt.into(), Ordering::Relaxed);
                Err::<(), _>(KeystoreError::Locked)
            });
            assert_eq!(answer, Err(KeystoreError::Locked));
        }
        assert_eq!(prompts.load(Ordering::Relaxed), 1);
        // Unlocked elsewhere since
        assert_eq!(k.question(|_| Ok(2)), Ok(2));
    }

    #[test]
    fn a_prompt_nobody_answers_ends_the_wait() {
        let k = Keychain { prompt: Duration::from_millis(20), ..Keychain::default() };
        let (answer, prompt) = mpsc::channel::<()>();
        let prompt = Arc::new(std::sync::Mutex::new(prompt));
        let asked = k.question(move |may_prompt| {
            if may_prompt {
                let _ = prompt.lock().unwrap().recv();
            }
            Err::<(), _>(KeystoreError::Locked)
        });
        assert_eq!(asked, Err(KeystoreError::Locked));
        // No second thread beside the one that waits
        assert_eq!(k.question(|_| Ok(())), Err(KeystoreError::NoAnswer));
        drop(answer);
        while k.busy.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(k.question(|_| Ok(())), Ok(()));
    }

    /// With the keychain of the user who runs the tests. The only test that
    /// uses it: turning the prompts off is for the whole process.
    #[test]
    fn a_real_keychain_keeps_the_key() {
        let dir = Folder::new("keychain");
        let file = dir.file();
        // As a new process: nothing is kept from the one before
        let process = || secret_store(never_asks(), WithoutKeystore::Refuse, INSTANCE);
        // A key left by a run that ended early, then whether one can be kept
        let name = ItemName::new(INSTANCE, SCOPE);
        let key = FileKey::from_bytes(&[7; 32]).unwrap();
        match delete_key().and_then(|_| never_asks().store(&name, &key)) {
            Err(e @ (KeystoreError::Missing | KeystoreError::Locked | KeystoreError::NoAnswer)) => {
                eprintln!("skipped: no keychain that can be used without the user ({e})");
                return;
            }
            other => other.unwrap(),
        }
        // Another key does not replace it
        never_asks().store(&name, &FileKey::from_bytes(&[8; 32]).unwrap()).unwrap();
        assert!(never_asks().keys(&name).unwrap() == [key]);
        assert_eq!(delete_key(), Ok(true));
        assert!(never_asks().keys(&name).unwrap().is_empty());

        process().write_secret(&file, b"a link key").unwrap();
        assert!(fs::read(&file).unwrap().starts_with(KEYSTORE_MAGIC));
        assert_eq!(mode(&file), 0o600);
        assert_eq!(process().read_secret(&file).unwrap(), b"a link key");
        // A plain file from before
        fs::write(&file, b"plain").unwrap();
        assert_eq!(process().read_secret(&file).unwrap(), b"plain");
        assert!(fs::read(&file).unwrap().starts_with(KEYSTORE_MAGIC));
        assert_eq!(delete_key(), Ok(true));
        // The key is gone, so the file is set aside
        assert_eq!(process().read_secret(&file).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert!(file.with_file_name("keys.undecryptable").exists());
        assert_eq!(delete_key(), Ok(false), "reading makes no key");
    }
}
