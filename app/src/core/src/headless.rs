//! `kikulink-core.exe --headless`: the resident core without a tray of
//! its own, what a Windows service will host later (an ordinary process
//! for now). The service, the IPC server for the UI and the sampler run as
//! in the resident mode; the session's work runs in the session agent
//! (`--agent --child`, started by the core), and so does the shell: the
//! agent shows the tray, its balloons and starts the UI (session_host's
//! `shell` group), and writes the Run values (`autostart`) and runs the
//! administrator steps (`elevation`) in the user's session.
//!
//! The core decides what the tray shows ([`tray_model`]) and what its
//! actions do ([`tray_action`]); the agent sends what the user chose. A new
//! agent asks for the tray at once ([`ToCore::Ready`]), so a tray lost with
//! its agent comes back with the next one. When the core goes, the agent's
//! tray goes with the connection (a child agent exits too).
//!
//! One core per instance: the same mutex as the resident mode, so a
//! headless core and a resident one of the same instance never run
//! together. A test instance (KIKULINK_INSTANCE) has its own mutex, pipes
//! and agent. `--test-shell` (tests, debug builds only) starts the agent
//! with a tray that only logs, Run values in memory and no administrator
//! steps.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use session_host::shell::{BalloonModel, ToCore, TrayModel, UiPage};

use crate::running::Starting;
use crate::state::{BalloonRequest, CoreState, TrayView};
use crate::tray_menu::{TrayCore, first_view, tray_action, tray_model};

/// The argument that runs the core headless
pub const HEADLESS_ARG: &str = "--headless";

/// The option that runs the headless core in service mode:
/// `--service-data <dir>` (kikulink_core::paths::set_service_data)
pub const SERVICE_DATA_ARG: &str = "--service-data";

/// The folder `--service-data` names (None: not given; Err: given
/// without a folder)
pub(crate) fn service_data_arg(args: &[String]) -> Option<Result<std::path::PathBuf, ()>> {
    let i = args.iter().position(|a| a == SERVICE_DATA_ARG)?;
    Some(match args.get(i + 1).filter(|d| !d.is_empty() && !d.starts_with("--")) {
        Some(d) => Ok(std::path::PathBuf::from(d)),
        None => Err(()),
    })
}

/// Service mode, before anything reads a path: the folder of
/// `--service-data` created for the service's account alone
/// (win_sys::acl), then made the data root. Some(exit code): it cannot run.
/// The log is not there yet: [`log_moved_aside`] follows once it is.
pub(crate) fn enter_service_mode(args: &[String]) -> Option<i32> {
    let dir = match service_data_arg(args)? {
        Ok(d) => d,
        Err(()) => {
            win_sys::console::attach_parent();
            eprintln!("{SERVICE_DATA_ARG} needs a folder");
            return Some(2);
        }
    };
    let as_system = win_sys::pipe::current_user_sid().is_ok_and(|s| s == win_sys::acl::SYSTEM_SID);
    match win_sys::acl::create_service_dir(&dir) {
        Ok(moved) => {
            // Only what the service itself does goes into Windows' log
            if as_system {
                tell_moved_aside(&dir, &moved);
            } else if moved.any() {
                let _ = kikulink_core::service_data::note_set_aside(&dir, &moved.to);
            }
            *MOVED_ASIDE.lock().unwrap_or_else(|e| e.into_inner()) = Some(moved);
        }
        Err(e) => {
            let what = data_folder_error(&dir, &e);
            win_sys::console::attach_parent();
            eprintln!("{what}");
            // The service has no console, and no log without its folder
            if as_system {
                win_sys::environment::write_error_event("KikuLink", &what);
            }
            return Some(1);
        }
    }
    kikulink_core::paths::set_service_data(dir);
    // Also when the service mode is started by hand (else os::install did)
    crate::os::use_signed_firmware();
    // The pairing keys are the service account's from here on
    win_sys::dpapi::use_service_scope();
    None
}

/// What the service's folder held and [`enter_service_mode`] did not trust
static MOVED_ASIDE: std::sync::Mutex<Option<win_sys::acl::MovedAside>> = std::sync::Mutex::new(None);

/// The service's data in `root` was moved aside: said in Windows'
/// Application log, for administrators, and in the window (a note in `root`)
pub(crate) fn tell_moved_aside(root: &std::path::Path, moved: &win_sys::acl::MovedAside) {
    if !moved.any() {
        return;
    }
    win_sys::environment::write_error_event("KikuLink", &moved_aside_text(moved));
    if let Err(e) = kikulink_core::service_data::note_set_aside(root, &moved.to) {
        tracing::warn!("service data: the window cannot say that data was moved aside ({})", e.kind());
    }
}

fn moved_aside_text(moved: &win_sys::acl::MovedAside) -> String {
    let to: Vec<String> = moved.to.iter().map(|p| p.display().to_string()).collect();
    format!(
        "Another account could change some of the KikuLink service's data, so KikuLink moved that data to {} and \
         no longer uses it. If devices, keyboards or settings are missing, set them up again. Adapters keep their \
         current driver. To return an adapter to Windows, open KikuLink and choose Restore original driver on the \
         Adapters page.",
        to.join(" and ")
    )
}

/// Why the service cannot use its data folder, and what an administrator
/// can do about it
fn data_folder_error(dir: &std::path::Path, e: &std::io::Error) -> String {
    let dir = dir.display();
    if e.kind() == std::io::ErrorKind::InvalidInput {
        return format!("KikuLink's data folder {dir} is a link. Delete the link, then start KikuLink again.");
    }
    format!(
        "KikuLink cannot secure its data folder {dir} ({e}). Rename or delete the folder, then start KikuLink again."
    )
}

fn log_moved_aside() {
    let moved = MOVED_ASIDE.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    if moved.folder {
        tracing::warn!(
            "service data: other accounts could change the folder, so it was moved aside and the service starts with a new one"
        );
    } else if moved.any() {
        tracing::warn!(
            "service data: other accounts could change {} files or folders, so these were moved aside",
            moved.items
        );
    }
}

/// How long the move waits for the agent that just connected
const MIGRATION_AGENT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Service mode: the signed-in user's data moved into the service's folder
/// once, through the session agent (kikulink_core::service_data), when an
/// agent connected (the first one, normally: a service starts before
/// anyone signs in). True when files were taken: the caller reads them
/// again. Not done (no answer): tried again with the next agent.
fn migrate_user_data(root: &std::path::Path) -> bool {
    use session_host::HostError;
    let outcome = kikulink_core::service_data::migrate(root, || {
        let hub = session_host::hub().ok_or("no session agent")?;
        hub.wait_agent(MIGRATION_AGENT_WAIT).ok_or("no session agent came")?;
        // The error's kind only: a reply that does not decode could quote it
        let kind = |e: HostError| {
            match e {
                HostError::AgentLost => "the session agent was lost",
                HostError::NoAgent => "no session agent",
                HostError::Timeout => "the session agent did not answer",
                HostError::Remote(_) => "the session agent refused",
                HostError::Protocol(_) => "the session agent's answer was malformed",
            }
            .to_string()
        };
        Ok(kikulink_core::service_data::Collected {
            entries: session_host::migration::collect().map_err(kind)?,
            adapter_le_bonds: session_host::migration::collect_adapter_le_bonds().map_err(kind)?,
        })
    });
    match outcome {
        Ok(o) if o.already_done => {
            tracing::info!("migration: done before");
            false
        }
        Ok(o) => {
            tracing::info!(
                "migration: {} files taken from the user's folder, {} kept, {} not there, {} refused ({} replaced the service's defaults)",
                o.taken,
                o.kept,
                o.missing,
                o.refused,
                o.replaced
            );
            o.taken > 0
        }
        Err(e) => {
            tracing::warn!("migration: not done ({e}); tried again with the next agent");
            false
        }
    }
}

/// Service mode: the move runs when an agent connects, one at a time; what
/// it took is read again at once
fn migrate_on_agent(state: &Weak<CoreState>, root: &std::path::Path) {
    static RUNNING: Mutex<()> = Mutex::new(());
    let _one = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    // No other change of the settings between the files written and read
    // again: one saved in between would put the old settings back
    let Some(s) = state.upgrade() else { return };
    let _tx = s.service.settings_tx();
    if migrate_user_data(root) {
        s.reload_from_disk();
    }
}

/// Service mode: what a service's stop control does (headless::run
/// returns after the core shut the stack down), and whether one came
/// before the core was ready to take it
static STOP: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);
static STOP_EARLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Makes a running headless core exit as the tray's Exit does (the
/// service's stop and shutdown controls)
pub(crate) fn request_stop() {
    STOP_EARLY.store(true, std::sync::atomic::Ordering::Release);
    if let Some(tx) = STOP.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(());
    }
}

/// Called once the headless core runs (the service then reports running)
type Running = Box<dyn FnOnce() + Send>;

fn balloon_model(b: BalloonRequest) -> BalloonModel {
    BalloonModel { title: b.title, text: b.text, url: b.url, level: b.level }
}

/// The core's side of the agent's tray: the last view, sent again to each
/// new agent
struct Tray {
    view: Mutex<TrayView>,
    /// Service mode: the user chose Exit ([`close_for_user`]): no icon
    /// until KikuLink is started again or a new agent comes
    closed: std::sync::atomic::AtomicBool,
}

/// The tray to send: the menu, or none at all (no items: the agent shows
/// no icon) after the user's Exit in service mode
fn shown_model(view: &TrayView, closed: bool) -> TrayModel {
    if closed {
        return TrayModel { tooltip: view.tooltip.clone(), items: Vec::new(), battery: None };
    }
    tray_model(view)
}

impl Tray {
    fn new() -> Tray {
        Tray { view: Mutex::new(first_view()), closed: std::sync::atomic::AtomicBool::new(false) }
    }

    fn view(&self) -> TrayView {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::Acquire)
    }

    fn show(&self, view: TrayView) {
        let model = shown_model(&view, self.closed());
        *self.view.lock().unwrap_or_else(|e| e.into_inner()) = view;
        // No agent now: the next one asks for it
        session_host::shell::show_tray(&model);
    }

    fn resend(&self) {
        session_host::shell::show_tray(&shown_model(&self.view(), self.closed()));
    }

    /// The icon goes (true) or comes back (false); true if that changed
    fn set_closed(&self, closed: bool) -> bool {
        let changed = self.closed.swap(closed, std::sync::atomic::Ordering::AcqRel) != closed;
        if changed {
            self.resend();
        }
        changed
    }
}

/// The headless core's tray, for [`close_for_user`] and [`user_returned`]
static TRAY: OnceLock<Arc<Tray>> = OnceLock::new();

/// Service mode's Exit (the tray's, and app.close): Windows runs the
/// service, so the core stays; what the user sees of KikuLink goes.
/// Streaming stops, the UI closes (event ui_close) and the tray icon goes
/// until KikuLink is started again ([`user_returned`]). Keyboards and
/// mice keep working: their input needs the core, not the UI.
pub(crate) fn close_for_user(state: &Arc<CoreState>) {
    tracing::info!("exit: streaming stops and the UI and the tray close; the service keeps running");
    state.auto_restore_on_exit();
    state.stop();
    state.publish(ipc::Event::UiClose);
    if let Some(t) = TRAY.get() {
        t.set_closed(true);
    }
}

/// KikuLink's window connected (the user started it again): the tray
/// icon comes back after an Exit
pub(crate) fn user_returned() {
    if TRAY.get().is_some_and(|t| t.set_closed(false)) {
        tracing::info!("tray: shown again");
    }
}

struct Core {
    state: Weak<CoreState>,
    tray: Arc<Tray>,
    replaces_v1: bool,
}

impl TrayCore for Core {
    fn state(&self) -> Option<Arc<CoreState>> {
        self.state.upgrade()
    }

    fn quit(&self) {
        let Some(s) = self.state.upgrade() else { return };
        // Service mode: Windows starts and stops the service
        if kikulink_core::paths::service_mode() {
            close_for_user(&s);
        } else {
            s.auto_restore_on_exit();
            s.quit();
        }
    }

    fn launch_ui(&self, page: UiPage) {
        if !session_host::shell::launch_ui(page) {
            tracing::info!("tray: no agent to start the UI");
        }
    }

    fn agent_ready(&self) {
        tracing::info!("tray: a session agent shows it now");
        // A new agent (a new session): an Exit of the last one is over
        if !self.tray.set_closed(false) {
            self.tray.resend();
        }
        // The agent's user's Run values: missing, v1's, or a copy gone
        if let Some(s) = self.state.upgrade() {
            s.refresh_autostart(self.replaces_v1);
        }
    }
}

pub fn run(args: &[String]) -> i32 {
    run_with(args, None)
}

/// [`run`]; `running` is called once the core is up (the service reports
/// running then), and [`request_stop`] ends it
pub(crate) fn run_with(args: &[String], running: Option<Running>) -> i32 {
    let test_shell = args.iter().any(|a| a == crate::agent::TEST_SHELL_ARG);
    if test_shell && !crate::agent::TEST_SWITCHES {
        tracing::error!("headless: {} is a test switch of debug builds", crate::agent::TEST_SHELL_ARG);
        return 2;
    }
    for var in [crate::agent::TEST_SESSIONS_VAR, crate::agent::TEST_START_DELAY_VAR] {
        if std::env::var_os(var).is_some() && !crate::agent::TEST_SWITCHES {
            tracing::error!("headless: {var} is a test switch of debug builds");
            return 2;
        }
    }
    crate::resident::run_at_full_speed();
    let _instance = match win_sys::single_instance::SingleInstance::acquire(&ipc::core_mutex_name()) {
        Ok(Some(g)) => g,
        Ok(None) => {
            tracing::info!("the core runs already");
            return 0;
        }
        Err(e) => {
            tracing::error!("single instance check failed: {e}");
            return 1;
        }
    };
    // As the resident mode: a 2.0.x core and v1 stop first
    let old_core_guard = crate::resident::replace_old_core();
    let holds_old_core_mutex = old_core_guard.is_some();
    let replaces_v1 = ipc::instance_suffix().is_empty();
    let v1_guard = if replaces_v1 { crate::resident::replace_v1() } else { None };
    let watches_v1 = replaces_v1 && v1_guard.is_none();
    if holds_old_core_mutex && !watches_v1 {
        kikulink_core::paths::old_apps_stopped();
    }
    // The session's work, the shell included, in the agent
    let extra: &[&str] = if test_shell { &[crate::agent::TEST_SHELL_ARG] } else { &[] };
    if let Err(e) = crate::agent::use_agent_with(extra) {
        tracing::error!("headless: {e}");
        return 1;
    }
    tracing::info!("headless: the tray is the session agent's");

    // Before the adapters are read: a client finds the core at once
    static IPC_FAILED: OnceLock<()> = OnceLock::new();
    let (start, starting) = Starting::new();
    crate::running::spawn_ipc(starting, move |state| async move {
        if watches_v1 {
            tokio::spawn(crate::resident::watch_v1(state.clone()));
        }
        if !holds_old_core_mutex {
            tokio::spawn(crate::resident::hold_old_core_mutex());
        }
        let quit = state.clone();
        // Service mode: one pipe for every user, and the request rules
        // (crate::rules)
        let served = if kikulink_core::paths::service_mode() {
            crate::server::serve_service(state, ipc::service_pipe_name()).await
        } else {
            let (name, old_name) = match win_sys::pipe::current_user_sid() {
                Ok(sid) => (ipc::pipe_name(&sid), ipc::old_pipe_name(&sid)),
                Err(e) => {
                    tracing::error!("cannot read the user SID: {e}");
                    return;
                }
            };
            crate::server::serve(state, name, old_name).await
        };
        if let Err(e) = served {
            tracing::error!("IPC server: {e}");
            let _ = IPC_FAILED.set(());
            // As for Exit, once there is a core to end
            if let Some(state) = quit.ready().await {
                state.quit();
            }
        }
    });

    let (tx, rx) = mpsc::channel();
    let config_dir = kikulink_core::paths::config_dir();
    if let Some(note) = kikulink_core::paths::take_folder_note() {
        tracing::info!("{note}");
    }
    log_moved_aside();
    // Service mode: the user's data comes with the first agent (nobody may
    // be signed in yet); what the service writes until then is replaceable
    let service_mode = kikulink_core::paths::service_mode();
    if service_mode && let Err(e) = kikulink_core::service_data::note_pending(&config_dir) {
        tracing::warn!("migration: the folder's files were not recorded ({})", e.kind());
    }
    if crate::agent::TEST_SWITCHES
        && let Some(ms) = std::env::var(crate::agent::TEST_START_DELAY_VAR).ok().and_then(|v| v.parse().ok())
    {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    let service = crate::running::service(config_dir, tx);
    // Keyboards and mice: through the input helper (as SYSTEM on every
    // desktop once this runs as a service); the guard stays for the
    // resident mode and the command line
    if let Ok(exe) = std::env::current_exe() {
        service.enable_hid_guard(exe.clone());
        service.enable_input_helper(exe, None);
    }
    let tray = Arc::new(Tray::new());
    let _ = TRAY.set(tray.clone());
    let (quit_tx, quit_rx) = mpsc::channel::<()>();
    *STOP.lock().unwrap_or_else(|e| e.into_inner()) = Some(quit_tx.clone());
    if STOP_EARLY.load(std::sync::atomic::Ordering::Acquire) {
        let _ = quit_tx.send(());
    }
    let quit_tx = Mutex::new(quit_tx);
    let state = {
        let t = tray.clone();
        CoreState::new(
            service.clone(),
            Box::new(move |v| t.show(v)),
            Box::new(move || {
                let _ = quit_tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
            }),
            Box::new(move |b| {
                // No agent now: the balloon is not shown (as without a tray)
                session_host::shell::show_balloon(&balloon_model(b));
            }),
        )
    };
    // The agent's actions, off the hub's thread (starting a profile, the
    // Run values: they may wait)
    let (actions_tx, actions_rx) = mpsc::channel::<ToCore>();
    let actions_tx = Mutex::new(actions_tx);
    session_host::shell::on_agent_event(move |a| {
        let _ = actions_tx.lock().unwrap_or_else(|e| e.into_inner()).send(a);
    });
    {
        let core = Core { state: Arc::downgrade(&state), tray: tray.clone(), replaces_v1 };
        let tray = tray.clone();
        std::thread::Builder::new()
            .name("tray-actions".into())
            .spawn(move || {
                while let Ok(a) = actions_rx.recv() {
                    tray_action(&core, &tray.view(), a);
                }
            })
            .expect("spawning the tray action thread");
    }
    crate::running::watch(&state, rx);
    #[cfg(windows)]
    if service_mode {
        let weak = Arc::downgrade(&state);
        crate::os::follow_up_firmware(move || {
            if let Some(s) = weak.upgrade() {
                s.refresh_adapters();
            }
        });
    }
    // Service mode: when the user's agent connects (below)
    if !service_mode {
        state.resume_last_session();
    }
    start.done(&state);
    // Not in service mode: the window looks for updates of the app, and the
    // set-up tool updates the service. The check also saves the settings
    // (its date) from the copy in memory, which at this point may still be
    // the service's own defaults: saved a moment after the user's settings
    // moved in, they would replace them.
    if !service_mode {
        state.check_update_if_due();
    }
    if let Some(hub) = session_host::hub() {
        // Every mode with a session agent: push effective audio tuning on connect
        // so the agent's WASAPI capture thread matches the core's configuration.
        {
            let weak = Arc::downgrade(&state);
            hub.on_agent_connected(move |_| {
                if let Some(s) = weak.upgrade() {
                    crate::processes::apply_effective_tuning(&s, true);
                }
            });
        }
        // Service mode: the user's data moves in with the first agent
        if service_mode {
            let weak = Arc::downgrade(&state);
            let root = state.config_dir();
            let (w, r) = (weak.clone(), root.clone());
            // The session that ran when the PC shut down connects again once
            // the user signed in: its capture needs their agent (issue #829)
            hub.on_agent_connected(move |_| {
                migrate_on_agent(&w, &r);
                if let Some(s) = w.upgrade() {
                    s.resume_last_session();
                }
            });
            // An agent that connected while the core was starting
            if hub.agent().is_some() {
                let spawned = std::thread::Builder::new().name("migration".into()).spawn(move || {
                    migrate_on_agent(&weak, &root);
                    if let Some(s) = weak.upgrade() {
                        s.resume_last_session();
                    }
                });
                if let Err(e) = spawned {
                    tracing::warn!("migration: cannot start it: {e}");
                }
            }
        }
        // Another user at the console (fast user switching), or nobody: a
        // stream fed from the old user's session stops. Its audio is that
        // user's (their apps, their output device) and its capture goes
        // with their agent; the next user starts their own.
        let weak = Arc::downgrade(&state);
        hub.on_session_change(move |_, _| {
            if let Some(s) = weak.upgrade()
                && s.service.is_running()
            {
                tracing::info!("headless: the console's user changed, the stream stops");
                // Not the user's Disconnect: signing out to restart the PC
                // passes here, and the session connects again after it
                s.end_stream();
            }
        });
    }
    if let Some(running) = running {
        running();
    }

    // Until app.quit, the tray's Exit or a failed IPC server (service mode:
    // a failed IPC server only; Windows stops the service), or the
    // service's stop (request_stop)
    let _ = quit_rx.recv();
    crate::running::shut_down(&state);
    // The agent's connection closes: its tray goes, the child agent exits
    if let Some(hub) = session_host::hub() {
        hub.tell_agent_to_exit();
        hub.shutdown();
    }
    drop((v1_guard, old_core_guard));
    if IPC_FAILED.get().is_some() { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After the user's Exit in service mode the agent gets a tray without
    /// items: no icon
    #[test]
    fn a_closed_tray_has_no_items() {
        let view = TrayView { battery: Some(55), ..first_view() };
        let closed = shown_model(&view, true);
        assert!(closed.items.is_empty() && closed.battery.is_none());
        assert_eq!(shown_model(&view, false), tray_model(&view));
        let t = Tray::new();
        assert!(!t.closed());
        assert!(t.set_closed(true) && t.closed());
        assert!(!t.set_closed(true), "already closed");
        assert!(t.set_closed(false) && !t.closed());
    }

    /// Windows' log and the window both name the folder
    #[test]
    fn data_moved_aside_is_told_with_its_place() {
        let base = std::env::temp_dir().join(format!("bc-aside-{}", std::process::id()));
        let (root, to) = (base.join("data"), base.join("data.untrusted-1"));
        for d in [&root, &to] {
            std::fs::create_dir_all(d).unwrap();
        }
        let moved = win_sys::acl::MovedAside { folder: true, items: 0, to: vec![to.clone()] };
        assert!(moved_aside_text(&moved).contains(&*to.to_string_lossy()));
        kikulink_core::service_data::note_set_aside(&root, &moved.to).unwrap();
        assert_eq!(kikulink_core::service_data::set_aside(&root), [to.display().to_string()]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
