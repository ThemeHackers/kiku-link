//! The KikuLink Island's supervisor: the island is its own process
//! (kikulink-island.exe, app/src/island), started while
//! Settings.island_enabled is on and stopped when it is turned off.
//! This process only spawns it (next to this executable) and keeps the
//! child handle; the island reads the core and draws itself.
//!
//! The island's life is tied to the core, not to this window process: it
//! is spawned detached (no `--parent`), so closing or quitting this
//! window does not take it down — it ends when its own connection to the
//! core ends. A launch that finds an island from an earlier window
//! process adopts it instead of starting a second one (the island's
//! single-instance mutex would refuse a twin anyway), and this process
//! exiting leaves a spawned island running for the next launch to adopt.

use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ipc::Settings;
use win_sys::process::ProcessWatch;

/// The island under this process' care, if any
enum IslandProc {
    /// Spawned by this process (its handle)
    Owned(Child),
    /// Already running when this process looked (from an earlier window
    /// process): watched by pid, stopped by termination
    Adopted(u32, ProcessWatch),
}

static CHILD: Mutex<Option<IslandProc>> = Mutex::new(None);
/// When the current island was started: a child that exits at once (a
/// broken build) must not be respawned in a tight loop on every core update
static STARTED: Mutex<Option<Instant>> = Mutex::new(None);
/// Consecutive starts that died young: the respawn delay doubles per one
/// (5 s, 10 s, 20 s … capped), and a start that lives a while resets it
static YOUNG_DEATHS: Mutex<u32> = Mutex::new(0);
/// How many times the island was restarted (the Processes screen shows it
/// for the island's row): manual restarts and respawns after a crash
static RESTARTS: Mutex<u32> = Mutex::new(0);
/// Settings.island_enabled as last synced (a restart starts it at once)
static ENABLED: Mutex<bool> = Mutex::new(false);

const BASE_RESPAWN_AFTER: Duration = Duration::from_secs(5);
const MAX_RESPAWN_AFTER: Duration = Duration::from_secs(60);
/// A start alive at least this long is healthy: the backoff resets
const HEALTHY_AFTER: Duration = Duration::from_secs(30);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn bump(counter: &Mutex<u32>) {
    let mut guard = lock(counter);
    *guard = guard.saturating_add(1);
}

/// How long a (re)start waits after the last one, backed off per young death
fn respawn_after() -> Duration {
    let deaths = *lock(&YOUNG_DEATHS);
    // 5 s doubled per death, capped: 5, 10, 20, 40, 60 …
    let secs = (BASE_RESPAWN_AFTER.as_secs() << deaths.min(4)).min(MAX_RESPAWN_AFTER.as_secs());
    Duration::from_secs(secs.max(BASE_RESPAWN_AFTER.as_secs()))
}

/// Follows Settings.island_enabled: the island runs while it is on
pub fn sync(settings: &Settings) {
    *lock(&ENABLED) = settings.island_enabled;
    // No island in tests or in the demo pictures: there is no sibling
    // program to run there, and none is wanted on the desktop
    if cfg!(test) || std::env::var_os("KIKULINK_UI_DEMO").is_some() {
        return;
    }
    if !settings.island_enabled {
        stop();
        return;
    }
    if running() {
        return;
    }
    if lock(&STARTED).is_some_and(|at| at.elapsed() < respawn_after()) {
        return;
    }
    spawn();
}

/// Restarts the island now (the Processes screen's button for its row)
pub fn restart() {
    let was_running = running();
    stop();
    *lock(&YOUNG_DEATHS) = 0;
    *lock(&STARTED) = None;
    if was_running {
        bump(&RESTARTS);
    }
    if cfg!(test) || std::env::var_os("KIKULINK_UI_DEMO").is_some() {
        return;
    }
    if *lock(&ENABLED) {
        spawn();
    }
}

/// How often the island was restarted under this window process
pub fn restart_count() -> u32 {
    *lock(&RESTARTS)
}

/// This process is exiting: leave the island running (its life follows
/// the core, not this window — see the module note). Dropping the child
/// handle does not stop the process on Windows; forget it so no later
/// code here mistakes it for gone.
pub fn shutdown() {
    if let Some(proc) = lock(&CHILD).take() {
        match proc {
            IslandProc::Owned(child) => {
                tracing::info!("[island] left running on exit (pid {})", child.id());
                std::mem::forget(child);
            }
            IslandProc::Adopted(pid, _) => {
                tracing::info!("[island] adopted island {pid} stays on exit");
            }
        }
    }
}

fn stop() {
    match lock(&CHILD).take() {
        Some(IslandProc::Owned(mut child)) => {
            let _ = child.kill();
            // Reap it before a respawn with a bounded wait so a wedged child
            // cannot hang the UI indefinitely.
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            tracing::info!("[island] stopped (pid {})", child.id());
        }
        Some(IslandProc::Adopted(pid, watch)) => {
            // The mutex is released as the process ends; wait for that so a
            // following spawn is not refused by a still-held mutex. Terminated
            // through the watch's pinned handle, never by a re-opened PID
            match watch.terminate(3000) {
                Ok(()) => tracing::info!("[island] adopted island {pid} stopped"),
                Err(e) => tracing::warn!("[island] cannot stop adopted island {pid}: {e}"),
            }
        }
        None => {}
    }
}

/// Whether the island runs, reaping it once it has exited. A start that
/// stayed up a while clears the backoff; one that died young grows it and
/// counts as a restart for the next spawn.
fn running() -> bool {
    let mut slot = lock(&CHILD);
    let alive = match slot.as_mut() {
        Some(IslandProc::Owned(child)) => matches!(child.try_wait(), Ok(None)),
        Some(IslandProc::Adopted(_, watch)) => !watch.exited(),
        None => false,
    };
    if alive {
        if lock(&STARTED).is_some_and(|at| at.elapsed() >= HEALTHY_AFTER) {
            *lock(&YOUNG_DEATHS) = 0;
        }
        return true;
    }
    if slot.is_some() {
        *slot = None;
        // It ended on its own (a crash, the core going away): the next
        // spawn is a restart, and a young death backs the respawn off
        let young = lock(&STARTED).is_none_or(|at| at.elapsed() < HEALTHY_AFTER);
        if young {
            bump(&YOUNG_DEATHS);
        }
        bump(&RESTARTS);
        tracing::warn!("[island] ended on its own; will start it again shortly");
    }
    false
}

/// An island already running beside this executable (left by an earlier
/// window process), if any: adopted, never doubled. Beside this
/// executable matters: a development build's island (same file name,
/// another folder, another single-instance mutex) is not this install's
/// to adopt
fn existing_island() -> Option<u32> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    // Only this logon session's island is ours to adopt: an island of
    // another session (fast user switching) keeps its own screen, and
    // a same-named process there must not be taken for ours
    let own_session = win_sys::pipe::process_session_id(std::process::id()).ok()?;
    let same_dir =
        |path: &str| std::path::Path::new(path).parent().is_some_and(|d| win_sys::service_files::same_path(d, &dir));
    let mut found = None;
    if let Ok(procs) = win_sys::process::processes() {
        for p in procs {
            if !p.exe.eq_ignore_ascii_case("kikulink-island.exe") {
                continue;
            }
            if win_sys::pipe::process_session_id(p.pid).ok() == Some(own_session)
                && win_sys::process::image_path(p.pid).is_some_and(|path| same_dir(&path))
                && (found.is_none_or(|f| p.pid < f))
            {
                found = Some(p.pid);
            }
        }
    }
    found
}

fn spawn() {
    // A failed start still stamps STARTED (below, on each failure):
    // sync runs on every core update, and warning/spawning at that rate
    // would flood the log when the program is missing or broken
    let stamp = |started: &Mutex<Option<Instant>>| *lock(started) = Some(Instant::now());
    if let Some(pid) = existing_island() {
        let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        match ProcessWatch::open_terminable(pid) {
            Some(watch) => {
                // Re-verify the image path directly on the pinned handle so PID reuse
                // between existing_island() and open_terminable() cannot adopt another app.
                let same_island = watch.image_path().is_some_and(|path| {
                    let p = std::path::Path::new(&path);
                    p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("kikulink-island.exe"))
                        && dir.as_deref().zip(p.parent()).is_some_and(|(a, b)| win_sys::service_files::same_path(a, b))
                });
                if same_island {
                    tracing::info!("[island] adopted the running island (pid {pid})");
                    *lock(&CHILD) = Some(IslandProc::Adopted(pid, watch));
                    stamp(&STARTED);
                    return;
                }
                tracing::warn!("[island] pid {pid} changed before adoption; not adopting");
            }
            None => {
                tracing::warn!("[island] island {pid} is running but cannot be watched");
                stamp(&STARTED);
                return;
            }
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        tracing::warn!("[island] cannot find this executable to locate kikulink-island.exe");
        stamp(&STARTED);
        return;
    };
    let island = exe.with_file_name("kikulink-island.exe");
    if !island.is_file() {
        tracing::warn!("[island] {} is not next to this executable; island stays off", island.display());
        stamp(&STARTED);
        return;
    }
    // Detached on purpose (no --parent): the island's life follows the
    // core connection it holds itself, so it outlives this window and
    // the next launch adopts it (see the module note)
    match Command::new(&island).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(child) => {
            tracing::info!("[island] started (pid {})", child.id());
            *lock(&CHILD) = Some(IslandProc::Owned(child));
            stamp(&STARTED);
        }
        Err(e) => {
            tracing::warn!("[island] cannot start {}: {e}", island.display());
            stamp(&STARTED);
        }
    }
}
