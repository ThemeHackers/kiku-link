//! What the core and the crates below it need from Windows and do not call
//! themselves. The program hands its [`Os`] in once at start ([`install`]);
//! the core calls it through [`os`], and the crates below get their hooks
//! filled in from it. A crate of the codecs, processing, profiles or stack
//! layer that needs something from the OS gets a hook here, and the core a
//! call in os-api, not a dependency on win-sys (docs/architecture.md, Crate
//! Structure).
//!
//! Nothing here is called for a packet or an audio block: a thread raises
//! its priority once as it starts.
//!
//! The threads' priority hooks are set in `Service::new`, with the
//! service's other start-up steps ([`install_thread_priorities`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use os_api::Os;
use os_api::process::ProAudio;

use crate::messages::Msg;

/// Log target: where the priority hooks were before (verbose logging and
/// the reports match on the module's path)
const LOG_TARGET: &str = "bluecaster_core::service";

static OS: OnceLock<Arc<dyn Os>> = OnceLock::new();

/// Hands `os` to the core and fills the hooks in, once per process: the
/// first one stays. Every program that uses the core calls it first, before
/// a stream, a stack or a file of the settings folder.
pub fn install(os: Arc<dyn Os>) {
    OS.get_or_init(|| {
        let (at, us) = os.steady_moment();
        pipeline::clicks::set_shared_clock(at, us);
        // The pairing keys encrypted at rest
        bt_store::secret_files::set(bt_store::secret_files::SecretFiles {
            read: |path| self::os().read_secret(path),
            write: |path, data| self::os().write_secret(path, data),
        });
        // A crash report that names the failed BTstack check
        crate::stack::set_check_failed_hook(|reason| self::os().before_fatal_end(reason));
        os
    });
}

/// What the program handed in. Panics when it did not call [`install`]: a
/// mistake in the program, never a user's setup.
pub(crate) fn os() -> &'static dyn Os {
    // This crate's unit tests run on the stand-in
    #[cfg(test)]
    install(Arc::new(os_api::fake::FakeOs::default()));
    &**OS.get().expect("the program did not call bluecaster_core::os_hooks::install at start")
}

/// How the last [`unlock_secrets`] of each settings folder ended
static UNLOCKED: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

/// Has the system's keystore unlocked for the pairing files of `config`,
/// and its key made if there is none yet; whether they can be read and
/// saved. The user may be asked, so this can take minutes: call it before a
/// stack starts, on a thread that may wait and with no lock held. From then
/// on the files need no keystore, so the stack's thread never waits for the
/// user. Windows never asks: nothing happens there.
pub(crate) fn unlock_secrets(config: &Path) -> bool {
    if !os().may_ask_user() {
        return true;
    }
    let answer = os().unlock(&crate::paths::pairing_dir(config));
    let before = UNLOCKED.lock().unwrap_or_else(|e| e.into_inner()).insert(config.to_owned(), answer.is_ok());
    // Once: without an adapter a stack may be tried every few seconds
    if let Err(e) = &answer
        && before != Some(false)
    {
        tracing::warn!("the saved pairings cannot be used: {e}");
    }
    answer.is_ok()
}

/// What the last [`unlock_secrets`] returned. None: not called yet, and
/// reading or saving a pairing file now may ask the user.
pub(crate) fn secrets_unlocked(config: &Path) -> Option<bool> {
    if !os().may_ask_user() {
        return Some(true);
    }
    UNLOCKED.lock().unwrap_or_else(|e| e.into_inner()).get(config).copied()
}

/// The user's message while the pairing files cannot be read or saved
pub(crate) const PAIRINGS_LOCKED: &str = "error.pairings_locked";

/// The error to show for `msg`: a device that turned down a connection
/// without its saved pairing is not at fault when BlueCaster could not read
/// that pairing
pub(crate) fn true_cause(msg: Msg, config: &Path) -> Msg {
    match without_pairings(&msg, secrets_unlocked(config)) {
        Some(cause) => {
            tracing::info!("without the saved pairings: {}", msg.english());
            cause
        }
        None => msg,
    }
}

fn without_pairings(msg: &Msg, unlocked: Option<bool>) -> Option<Msg> {
    const PAIRING_ERRORS: [&str; 5] = [
        "error.connect_auth_failed",
        "error.connect_refused",
        "error.pairing_hint",
        "error.le_audio_pairing_lost",
        "error.le_audio_pairing_refused",
    ];
    (unlocked == Some(false) && PAIRING_ERRORS.contains(&msg.key)).then(|| Msg::new(PAIRINGS_LOCKED))
}

/// For a test run by hand (ignored) that reads this PC: the real Windows.
/// Run it alone, as the first one installed stays.
#[cfg(test)]
pub(crate) fn install_this_pc() {
    install(Arc::new(os_host::HostOs {}));
}

/// The threads that every media packet passes through raise their own
/// priority as they start: the encode threads, the USB writer, the
/// Bluetooth stack's thread
pub(crate) fn install_thread_priorities() {
    pipeline::set_thread_priority_hook(|| pro_audio("encode thread"));
    hci_transport::set_thread_priority_hook(pro_audio);
    crate::stack::set_thread_priority_hook(pro_audio);
}

/// MMCSS "Pro Audio" for the calling thread (the priority hooks), on macOS
/// real-time scheduling, on Linux what the system grants (`ProAudio::how`).
/// Said in the log either way: a thread that runs without it is one place a
/// stutter can come from (issue #84). On macOS a refusal is said once: the
/// next thread would get the same answer. Linux says each thing once.
fn pro_audio(thread: &str) -> Box<dyn std::any::Any> {
    let guard = match os().raise_to_pro_audio() {
        Ok(ProAudio { how: Some(how), guard, .. }) => {
            if first_time(format!("{thread}: {how}")) {
                tracing::info!(target: LOG_TARGET, "{thread}: {how}");
            }
            Some(guard)
        }
        Err(e) if cfg!(target_os = "linux") => {
            // The same for every thread
            if first_time(e.to_string()) {
                tracing::info!(target: LOG_TARGET, "{thread}: normal priority ({e})");
            }
            None
        }
        Ok(p) if cfg!(target_os = "macos") => {
            tracing::info!(target: LOG_TARGET, "{thread}: real-time priority");
            Some(p.guard)
        }
        Ok(p) => {
            tracing::info!(target: LOG_TARGET, "{thread}: MMCSS Pro Audio (task {})", p.task);
            Some(p.guard)
        }
        Err(e) if cfg!(target_os = "macos") => {
            static REFUSED: std::sync::Once = std::sync::Once::new();
            REFUSED.call_once(|| {
                tracing::warn!(target: LOG_TARGET, "{thread}: no real-time priority, normal priority: {e}");
            });
            None
        }
        Err(e) => {
            tracing::warn!(target: LOG_TARGET, "{thread}: MMCSS registration failed, normal priority: {e}");
            None
        }
    };
    Box::new(guard)
}

/// Whether `line` has not been in the log yet
fn first_time(line: String) -> bool {
    static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    SAID.lock().unwrap_or_else(|e| e.into_inner()).insert(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use os_api::Secrets as _;

    /// Only an error that the missing pairing may explain, and only while
    /// the pairings are locked
    #[test]
    fn locked_pairings_are_named_as_the_cause() {
        let shown = |key, unlocked| {
            let msg = Msg::new(key);
            without_pairings(&msg, unlocked).unwrap_or(msg).key
        };
        assert_eq!(shown("error.connect_auth_failed", Some(false)), PAIRINGS_LOCKED);
        assert_eq!(shown("error.connect_auth_failed", Some(true)), "error.connect_auth_failed");
        assert_eq!(shown("error.connect_auth_failed", None), "error.connect_auth_failed");
        assert_eq!(shown("error.connect_no_answer", Some(false)), "error.connect_no_answer");
        assert_ne!(Msg::new(PAIRINGS_LOCKED).english(), PAIRINGS_LOCKED, "it has a text");
        // A system that never asks has nothing to unlock
        let dir = Path::new("never asked");
        assert_eq!(secrets_unlocked(dir), Some(true));
        assert!(unlock_secrets(dir));
        assert_eq!(secrets_unlocked(dir), Some(true));
    }

    /// bt-store's files are the program's secret files
    #[test]
    fn the_pairing_files_use_what_was_handed_in() {
        os();
        let dir = std::env::temp_dir().join(format!("bluecaster-os-hooks-{}", std::process::id()));
        let file = crate::paths::link_keys_file(&dir);
        bt_store::link_keys::store(&file, &[1, 2, 3, 4, 5, 6], &[7; 16], 4);
        assert!(os_api::secrets::is_encrypted(&std::fs::read(&file).unwrap()));
        assert!(os_api::fake::FakeOs::default().read_secret(&file).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
