//! The apps of application capture on macOS: which ones there are and which
//! of their processes play. Core Audio lists the processes that use it, and
//! the kernel tells their programs. What makes an app is in [`crate::app`].
//!
//! A process gets on Core Audio's list when it first uses audio, so an app
//! that has not yet done that is not found.
//!
//! Not run on a Mac yet.

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, MutexGuard};

use mac_sys::audio_process::{self, AudioProcess};
use mac_sys::process::{Started, path_of, started};
use mac_sys::system;

use crate::app::{app_of, belongs, offered, top};
use crate::audio_app::AudioApp;
use crate::side::TAP_MIN_VERSION;

/// Whether BlueCaster can capture a single application here
pub fn app_capture_supported() -> bool {
    system::version().is_none_or(|v| v >= TAP_MIN_VERSION)
}

/// Apps that use audio, one entry per app, sorted by name (case-insensitive)
pub fn audio_apps() -> Vec<AudioApp> {
    let mut apps = BTreeMap::new();
    for client in clients() {
        if !offered(&client.path, client.plays()) {
            continue;
        }
        let Some(name) = app_of(&client.path) else { continue };
        let app = AudioApp { process_id: client.pid, exe: name.to_owned(), name: name.to_owned() };
        apps.entry(name.to_lowercase()).or_insert(app);
    }
    tracing::debug!("audio apps: {} apps that use audio", apps.len());
    apps.into_values().collect()
}

/// A process that uses Core Audio
struct Client {
    process: AudioProcess,
    pid: u32,
    path: String,
}

impl Client {
    fn plays(&self) -> bool {
        self.process.runs_output().unwrap_or(false)
    }
}

fn clients() -> Vec<Client> {
    let processes = audio_process::processes().unwrap_or_else(|e| {
        tracing::debug!("audio apps: listing the processes failed: {e}");
        Vec::new()
    });
    let client = |process: AudioProcess| {
        // One may end meanwhile
        let pid = process.pid().ok()?;
        Some(Client { process, pid, path: path_of(pid)? })
    };
    processes.into_iter().filter_map(client).collect()
}

fn clients_of(app: &str) -> Vec<Client> {
    clients().into_iter().filter(|c| belongs(&c.path, app)).collect()
}

/// The processes of `app` that use Core Audio, for a tap
pub(crate) fn processes_of(app: &str) -> Vec<AudioProcess> {
    clients_of(app).into_iter().map(|c| c.process).collect()
}

/// A process that [`find_process`] gave out: its number may be another
/// process' later
struct Given {
    app: String,
    started: Started,
}

fn given() -> MutexGuard<'static, HashMap<u32, Given>> {
    static GIVEN: LazyLock<Mutex<HashMap<u32, Given>>> = LazyLock::new(Mutex::default);
    GIVEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Process ID of the running app with this name, once it uses audio: its
/// first process, which stays when a helper ends
pub fn find_process(exe: &str) -> Option<u32> {
    let clients = clients_of(exe);
    let client = clients.iter().find(|c| c.plays()).or(clients.first())?;
    let parent = |pid| started(pid).map(|s| s.parent).filter(|&p| path_of(p).is_some_and(|path| belongs(&path, exe)));
    let picked = top(client.pid, parent);
    let start = started(picked)?;
    let mut given = given();
    given.retain(|&pid, g| runs(pid, g));
    given.insert(picked, Given { app: exe.to_owned(), started: start });
    Some(picked)
}

/// Whether the process that [`find_process`] gave out has exited
pub fn process_exited(process_id: u32) -> bool {
    given().get(&process_id).is_none_or(|g| !runs(process_id, g))
}

/// The app of a process, as [`find_process`] was asked for it, for one that
/// still runs
pub(crate) fn app_of_process(process_id: u32) -> Option<String> {
    if let Some(g) = given().get(&process_id) {
        return runs(process_id, g).then(|| g.app.clone());
    }
    let start = started(process_id)?;
    let app = app_of(&path_of(process_id)?)?.to_owned();
    given().insert(process_id, Given { app: app.clone(), started: start });
    Some(app)
}

/// Same number and same start. The parent changes when the first one ends.
fn runs(pid: u32, given: &Given) -> bool {
    started(pid).is_some_and(|s| s.at == given.started.at)
}

// None of these needs an app that uses audio: a test machine may have none
#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn the_list_has_each_app_once() {
        let apps = audio_apps();
        let mut names: Vec<String> = apps.iter().map(|a| a.exe.to_lowercase()).collect();
        assert!(names.is_sorted());
        names.dedup();
        assert_eq!(names.len(), apps.len());
        assert!(apps.iter().all(|a| a.process_id > 0 && !a.exe.is_empty()));
    }

    #[test]
    fn an_exit_is_noticed() {
        assert_eq!(find_process(""), None);
        assert_eq!(find_process("no such app"), None);
        // Never asked for
        assert!(process_exited(u32::MAX));
        let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        assert_eq!(app_of_process(child.id()).as_deref(), Some("sleep"));
        assert!(!process_exited(child.id()));
        child.kill().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !process_exited(child.id()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(process_exited(child.id()));
        assert_eq!(app_of_process(child.id()), None);
        child.wait().unwrap();
    }
}
