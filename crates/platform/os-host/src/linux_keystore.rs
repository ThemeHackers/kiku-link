//! The key of the secret files in the desktop's keyring: the Secret Service
//! of GNOME Keyring or KWallet, over the session's D-Bus. oo7 speaks it.
//!
//! oo7 is async, and `secret_store` is not. Each question runs on a thread
//! of its own, and the caller waits for it: a caller inside an async runtime
//! blocks as it does for the file itself, and nothing here needs that
//! runtime to go on (`zbus::block_on` drives the connection).
//!
//! Every wait has an end: [`CALLS`] for the keyring's own answers,
//! [`PROMPT`] while the user is asked for the keyring's password, and
//! [`QUESTION`] for all of it should anything block beyond that. The user is
//! asked again only after a restart if they closed the prompt or let it
//! time out. Later calls only look whether the keyring was unlocked since.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use oo7::dbus::{Collection, Error, Item, Service, ServiceError};
use oo7::zbus::{self, DBusError};

use crate::secret_store::{FileKey, ItemName, Keystore, KeystoreError};

/// For a few calls in a row that need no user. Starting the keyring's
/// program can be one of them.
const CALLS: Duration = Duration::from_secs(10);
/// For the user to type the keyring's password. The core waits for it with
/// its start, so it is no longer than that takes.
const PROMPT: Duration = Duration::from_secs(60);
/// For a whole question: more than its parts can take together
const QUESTION: Duration = Duration::from_secs(180);

#[derive(Default)]
pub(crate) struct SecretService {
    /// The user was asked to unlock the keyring and did not
    declined: Arc<AtomicBool>,
}

impl SecretService {
    fn prompts(&self) -> Prompts {
        Prompts { declined: self.declined.clone(), limit: PROMPT }
    }
}

impl Keystore for SecretService {
    fn keys(&self, name: &ItemName) -> Result<Vec<FileKey>, KeystoreError> {
        let (name, prompts) = (name.clone(), self.prompts());
        ask(async move { keys(&name, &prompts).await })
    }

    fn store(&self, name: &ItemName, key: &FileKey) -> Result<(), KeystoreError> {
        let (name, key, prompts) = (name.clone(), key.clone(), self.prompts());
        ask(async move { store(&name, &key, &prompts).await })
    }
}

/// Runs `question` to its end on a thread of its own
fn ask<T: Send + 'static>(
    question: impl Future<Output = Result<T, KeystoreError>> + Send + 'static,
) -> Result<T, KeystoreError> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("keyring".into())
        .spawn(move || {
            let _ = tx.send(zbus::block_on(question));
        })
        .map_err(|_| KeystoreError::Failed("no thread".to_owned()))?;
    rx.recv_timeout(QUESTION).map_err(|e| match e {
        mpsc::RecvTimeoutError::Timeout => KeystoreError::NoAnswer,
        mpsc::RecvTimeoutError::Disconnected => KeystoreError::Failed("the question ended early".to_owned()),
    })?
}

/// `calls`, or NoAnswer after `limit`
async fn within<T>(limit: Duration, calls: impl Future<Output = Result<T, KeystoreError>>) -> Result<T, KeystoreError> {
    futures_lite::future::or(calls, async {
        async_io::Timer::after(limit).await;
        Err(KeystoreError::NoAnswer)
    })
    .await
}

/// Decides whether the user may be asked, and for how long
struct Prompts {
    declined: Arc<AtomicBool>,
    limit: Duration,
}

impl Prompts {
    /// Runs `call`, which may show a prompt
    async fn ask<T>(&self, call: impl Future<Output = Result<T, Error>>) -> Result<T, KeystoreError> {
        if self.declined.load(Ordering::Relaxed) {
            return Err(KeystoreError::Locked);
        }
        let answer = within(self.limit, async { call.await.map_err(failed) }).await;
        match answer {
            Err(KeystoreError::Locked | KeystoreError::NoAnswer) => {
                self.declined.store(true, Ordering::Relaxed);
                Err(KeystoreError::Locked)
            }
            other => other,
        }
    }
}

fn attributes(name: &ItemName) -> [(&'static str, String); 2] {
    [("application", name.application.clone()), ("scope", name.scope.to_owned())]
}

async fn keys(name: &ItemName, prompts: &Prompts) -> Result<Vec<FileKey>, KeystoreError> {
    let service = within(CALLS, connect()).await?;
    let mut items = within(CALLS, find(&service, name)).await?;
    if items.is_empty() {
        // A locked keyring may not say what it holds
        let default = within(CALLS, async { service.with_alias(Service::DEFAULT_COLLECTION).await.map_err(failed) });
        if let Some(keyring) = default.await?
            && unlock_keyring(&keyring, prompts).await?
        {
            items = within(CALLS, find(&service, name)).await?;
        }
    }
    let mut keys = Vec::new();
    for item in &items {
        if within(CALLS, async { item.is_locked().await.map_err(failed) }).await? {
            prompts.ask(item.unlock(None)).await?;
        }
        let (created, secret) =
            within(CALLS, async { Ok((item.created().await.map_err(failed)?, item.secret().await.map_err(failed)?)) })
                .await?;
        if let Some(key) = FileKey::from_bytes(secret.as_bytes()) {
            keys.push((created, key));
        }
    }
    // The same order in every process, the oldest first
    keys.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.as_bytes().cmp(y.as_bytes())));
    Ok(keys.into_iter().map(|(_, key)| key).collect())
}

async fn store(name: &ItemName, key: &FileKey, prompts: &Prompts) -> Result<(), KeystoreError> {
    let service = within(CALLS, connect()).await?;
    let default = within(CALLS, async { service.with_alias(Service::DEFAULT_COLLECTION).await.map_err(failed) });
    let keyring = match default.await? {
        Some(keyring) => keyring,
        // The user's first keyring: they are asked for its password
        None => prompts.ask(service.default_collection()).await?,
    };
    unlock_keyring(&keyring, prompts).await?;
    // Does not replace: a key that is there already has files of its own
    prompts.ask(keyring.create_item(&name.label, &attributes(name), key.as_bytes(), false, None)).await?;
    Ok(())
}

/// Whether it was locked. The user is asked for its password then.
async fn unlock_keyring(keyring: &Collection, prompts: &Prompts) -> Result<bool, KeystoreError> {
    let locked = within(CALLS, async { keyring.is_locked().await.map_err(failed) }).await?;
    if locked {
        prompts.ask(keyring.unlock(None)).await?;
    }
    Ok(locked)
}

/// The key's items in all of the user's keyrings: the default one may have
/// changed since the key was stored
async fn find(service: &Service, name: &ItemName) -> Result<Vec<Item>, KeystoreError> {
    let mut items = Vec::new();
    for keyring in service.collections().await.map_err(failed)? {
        items.extend(keyring.search_items(&attributes(name)).await.map_err(failed)?);
    }
    Ok(items)
}

/// Missing when there is no session bus, or nobody on it is or starts a
/// keyring
async fn connect() -> Result<Service, KeystoreError> {
    Service::new().await.map_err(|e| if is_missing(&e) { KeystoreError::Missing } else { failed(e) })
}

fn bus_error(e: &Error) -> Option<&zbus::Error> {
    match e {
        Error::ZBus(e) | Error::Service(ServiceError::ZBus(e)) => Some(e),
        _ => None,
    }
}

fn is_missing(e: &Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    match bus_error(e) {
        // No address, no socket there, or nobody listens on it
        Some(zbus::Error::Address(_)) => true,
        Some(zbus::Error::Connection(e, _) | zbus::Error::InputOutput(e)) => {
            matches!(e.kind(), NotFound | ConnectionRefused)
        }
        Some(zbus::Error::FDO(e)) => {
            matches!(**e, zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_))
        }
        _ => false,
    }
}

/// Keeps the kind of an error only: its text can name the user's keyrings
fn failed(e: Error) -> KeystoreError {
    let kind = match &e {
        Error::Dismissed | Error::Service(ServiceError::IsLocked(_)) => return KeystoreError::Locked,
        Error::Service(ServiceError::NoSession(_)) => "no session",
        Error::Service(ServiceError::NoSuchObject(_)) | Error::Deleted | Error::NotFound(_) => "no such item",
        Error::IO(_) => "input or output",
        Error::Crypto(_) => "decryption",
        Error::ZBus(_) | Error::Service(ServiceError::ZBus(_)) => match bus_error(&e) {
            Some(zbus::Error::MethodError(name, ..)) => return KeystoreError::Failed(name.to_string()),
            Some(zbus::Error::FDO(e)) => return KeystoreError::Failed(e.name().to_string()),
            Some(zbus::Error::InputOutput(e)) if e.kind() == std::io::ErrorKind::TimedOut => {
                return KeystoreError::NoAnswer;
            }
            _ => "D-Bus",
        },
    };
    KeystoreError::Failed(kind.to_owned())
}

/// The ignored ones need a certain system, so they run by hand: `cargo test
/// -p os-host -- --ignored <name>`, with the variable each asks for
#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::secret_store::tests::{Folder, logged, mode, store};
    use crate::secret_store::{SCOPE, WithoutKeystore};
    use os_api::secrets::KEYSTORE_MAGIC;

    /// The test's own key, never the app's
    const INSTANCE: &str = "-os-host-test";

    fn asked_for(variable: &str) -> bool {
        let yes = std::env::var_os(variable).is_some_and(|v| v == "1");
        if !yes {
            eprintln!("skipped: {variable} is not 1");
        }
        yes
    }

    /// Deletes the test's keys; how many there were
    fn delete_keys() -> usize {
        ask(async {
            let service = connect().await?;
            let items = find(&service, &ItemName::new(INSTANCE, SCOPE)).await?;
            for item in &items {
                item.delete(None).await.map_err(failed)?;
            }
            Ok(items.len())
        })
        .unwrap()
    }

    fn starts_encrypted(file: &Path) -> bool {
        fs::read(file).unwrap().starts_with(KEYSTORE_MAGIC)
    }

    #[test]
    fn a_prompt_nobody_answers_is_not_shown_again() {
        let prompts = Prompts { declined: Arc::default(), limit: Duration::from_millis(20) };
        let first: Result<(), _> = ask(async move {
            let answer = prompts.ask(std::future::pending::<Result<(), Error>>()).await;
            assert_eq!(answer, Err(KeystoreError::Locked));
            prompts.ask(async { panic!("asked again") }).await
        });
        assert_eq!(first, Err(KeystoreError::Locked));
        // Another kind of error is no refusal
        let prompts = Prompts { declined: Arc::default(), limit: PROMPT };
        ask(async move {
            assert!(matches!(prompts.ask(async { Err::<(), _>(Error::Deleted) }).await, Err(KeystoreError::Failed(_))));
            prompts.ask(async { Ok(()) }).await
        })
        .unwrap();
    }

    #[test]
    fn an_error_reply_keeps_its_meaning() {
        let reply = |name: &str| -> Error {
            let call = zbus::Message::method_call("/", "Get").build(&()).unwrap();
            zbus::Error::from(zbus::Message::error(&call.header(), name).build(&"why").unwrap()).into()
        };
        assert!(is_missing(&reply("org.freedesktop.DBus.Error.ServiceUnknown")));
        assert!(is_missing(&reply("org.freedesktop.DBus.Error.NameHasNoOwner")));
        for name in ["org.freedesktop.DBus.Error.AccessDenied", "org.example.Error.Other"] {
            assert!(!is_missing(&reply(name)));
            assert_eq!(failed(reply(name)), KeystoreError::Failed(name.to_owned()));
        }
    }

    #[test]
    #[ignore = "needs an unlocked keyring and BLUECASTER_TEST_SECRET_SERVICE=1"]
    fn a_real_keyring_keeps_the_key() {
        if !asked_for("BLUECASTER_TEST_SECRET_SERVICE") {
            return;
        }
        delete_keys();
        let dir = Folder::new("keyring");
        let file = dir.file();
        // As a new process: nothing is kept from the one before
        let process = || store(SecretService::default(), WithoutKeystore::PlainFiles, INSTANCE);
        process().write_secret(&file, b"a link key").unwrap();
        assert!(starts_encrypted(&file));
        assert_eq!(mode(&file), 0o600);
        assert_eq!(process().read_secret(&file).unwrap(), b"a link key");
        // From inside an async runtime, too
        let inside = futures_lite::future::block_on(async { process().read_secret(&file) });
        assert_eq!(inside.unwrap(), b"a link key");
        // A plain file from before
        fs::write(&file, b"plain").unwrap();
        assert_eq!(process().read_secret(&file).unwrap(), b"plain");
        assert!(starts_encrypted(&file));
        assert_eq!(delete_keys(), 1, "one key for all of it");
        // The key is gone, so the file is set aside
        assert_eq!(process().read_secret(&file).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert!(file.with_file_name("keys.undecryptable").exists());
        assert_eq!(delete_keys(), 0, "reading makes no key");
    }

    #[test]
    #[ignore = "needs a keyring nobody unlocks and BLUECASTER_TEST_LOCKED_KEYRING=1"]
    fn a_locked_keyring_is_an_error() {
        if !asked_for("BLUECASTER_TEST_LOCKED_KEYRING") {
            return;
        }
        let dir = Folder::new("locked-keyring");
        let s = store(SecretService::default(), WithoutKeystore::PlainFiles, INSTANCE);
        let started = std::time::Instant::now();
        for _ in 0..2 {
            let e = s.write_secret(&dir.file(), b"a link key").unwrap_err();
            eprintln!("after {:?}: {:?}, {e}", started.elapsed(), e.kind());
            assert!(!dir.file().exists());
        }
        assert!(started.elapsed() < QUESTION);
    }

    #[test]
    #[ignore = "needs a system without a keyring and BLUECASTER_TEST_NO_KEYRING=1"]
    fn without_a_keyring_the_file_is_plain() {
        if !asked_for("BLUECASTER_TEST_NO_KEYRING") {
            return;
        }
        let dir = Folder::new("no-keyring");
        let file = dir.file();
        let log = logged(|| {
            let s = store(SecretService::default(), WithoutKeystore::PlainFiles, INSTANCE);
            for data in [b"one", b"two"] {
                s.write_secret(&file, data).unwrap();
                assert_eq!(s.read_secret(&file).unwrap(), data);
            }
        });
        eprintln!("{log}");
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert_eq!(mode(&file), 0o600);
        assert_eq!(log.lines().count(), 1, "{log}");
    }
}
