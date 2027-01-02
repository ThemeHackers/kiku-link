//! The core that keeps running on other systems than Windows. The clients of
//! its socket control it, and on Linux its tray icon (tray.rs), which also
//! opens the window. macOS has none: the item in the menu bar is the
//! window's.
//!
//! One core per instance: the one that has the socket. A second start finds
//! that it answers and ends. app.quit ends the core (`--quit`, a client), and
//! so do Ctrl+C, SIGTERM and SIGHUP.

use std::io::{self, ErrorKind, Write as _};
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};

use hci_transport::UsbSelector;
use ipc::socket::SocketFile;
use ipc::{Event, Notification};
use os_api::Process as _;
use session_host::shell::BalloonModel;
use tokio::net::UnixListener;

use crate::running::{self, RESTART_WAIT, Starting};
use crate::state::{BalloonRequest, CoreState};

/// Service mode's Exit. Only Windows has the service: never called here.
pub(crate) fn close_for_user(_state: &CoreState) {}

/// Service mode's window came back: never called here either
pub(crate) fn user_returned() {}

/// Where this instance's core listens
pub(crate) fn socket_path() -> PathBuf {
    ipc::socket::path(&bluecaster_core::paths::config_dir(), &ipc::instance_suffix())
}

/// Why the core ends
enum End {
    /// app.quit, or a restart for restored settings: the state has done its
    /// part already
    Asked,
    /// A signal: Ctrl+C, or the system shuts down
    Signal,
    /// No client can connect
    IpcFailed,
}

/// `usb`: the adapter named on the command line
pub fn run(args: &[String], usb: UsbSelector) -> i32 {
    let has = |option: &str| args.iter().any(|a| a == option);
    // First: whoever has the socket may use the adapter
    let (listener, file) = match listen(&socket_path(), has(crate::settings_backup::RESTARTED_ARG)) {
        Ok(bound) => bound,
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            tracing::info!("the core runs already");
            let _ = writeln!(io::stdout(), "BlueCaster is already running.");
            return 0;
        }
        Err(e) => {
            tracing::error!("IPC server: {e}");
            let _ = writeln!(io::stderr(), "BlueCaster could not start: {e}");
            return 1;
        }
    };
    // As Windows' core does. Linux slows no program down for having no window.
    if cfg!(target_os = "macos") {
        match crate::os::host().run_at_full_speed() {
            Ok(()) => tracing::info!("App Nap: off for this process"),
            Err(e) => tracing::warn!("App Nap: could not be turned off: {e}"),
        }
    }
    let (end, ended) = mpsc::channel();
    {
        let end = end.clone();
        let on_signal = move || {
            let _ = end.send(End::Signal);
        };
        if let Err(e) = ctrlc::set_handler(on_signal) {
            tracing::warn!("signals are not handled: {e}");
        }
    }
    // Before the adapters are read: a client is answered at once
    let (start, starting) = Starting::new();
    let owner = file.owner();
    let failed = end.clone();
    running::spawn_ipc(starting, move |state| async move {
        match UnixListener::from_std(listener) {
            Ok(listener) => crate::server::serve(state, listener, owner).await,
            Err(e) => {
                tracing::error!("IPC server: {e}");
                let _ = failed.send(End::IpcFailed);
            }
        }
    });
    let (events_tx, events) = mpsc::channel();
    let service = running::service_on(usb, bluecaster_core::paths::config_dir(), events_tx);
    // The way to the window, once there is a state to send it through
    let window = Arc::new(OnceLock::<Weak<CoreState>>::new());
    #[cfg(target_os = "linux")]
    let tray = crate::tray::TrayThread::new();
    #[cfg(target_os = "linux")]
    let show = tray.show();
    #[cfg(not(target_os = "linux"))]
    let show = |_: crate::state::TrayView| {};
    let state = {
        let end = end.clone();
        let quit = move || {
            let _ = end.send(End::Asked);
        };
        // macOS shows notifications of an application only, and the window's
        // process is that one
        let told = window.clone();
        let balloon = move |b: BalloonRequest| {
            if !cfg!(target_os = "macos") {
                session_host::shell::show_balloon(&BalloonModel { title: b.title, text: b.text, url: b.url });
            } else if let Some(state) = told.get().and_then(Weak::upgrade) {
                state.publish(Event::Notification(Notification { title: b.title, text: b.text, url: b.url }));
            }
        };
        CoreState::new(service, Box::new(show), Box::new(quit), Box::new(balloon))
    };
    let _ = window.set(Arc::downgrade(&state));
    // Classic surround's rear core quits with the core that started it
    crate::classic::watch_parent(&state);
    // Classic surround's rear core plays unseen: the icon is the main core's
    #[cfg(target_os = "linux")]
    let tray = (!crate::classic::is_rear_core()).then(|| tray.start(&state, has(crate::start::TRAY)));
    // Classic surround's rear core has no shortcut keys of its own
    #[cfg(target_os = "linux")]
    let keys = (!crate::classic::is_rear_core()).then(|| crate::desktop_keys::start(&state));
    state.apply_hotkeys();
    running::watch(&state, events);
    state.resume_last_session();
    start.done(&state);
    // The window shows the result, and so does a notification. Classic
    // surround's rear core leaves it to the core that started it.
    if !crate::classic::is_rear_core() {
        state.check_update_if_due();
    }
    if !["--background", "--minimized", crate::start::TRAY].into_iter().any(has) {
        let _ =
            writeln!(io::stdout(), "BlueCaster is running. To stop it, press Ctrl+C or run bluecaster-core --quit.");
    }

    let why = ended.recv().unwrap_or(End::Signal);
    #[cfg(target_os = "linux")]
    drop((tray, keys));
    if matches!(why, End::Signal) {
        state.end_with_system();
    }
    running::shut_down(&state);
    running::apply_settings_change();
    // The adapter is free: another core may start
    drop(file);
    if matches!(why, End::IpcFailed) { 1 } else { 0 }
}

/// This instance's socket. `restarted` (crate::settings_backup::start_again):
/// the core before this one is still exiting, so it is tried again until
/// that one has.
fn listen(path: &Path, restarted: bool) -> io::Result<(StdUnixListener, SocketFile)> {
    let started = Instant::now();
    loop {
        match ipc::socket::bind(path) {
            Err(e) if e.kind() == ErrorKind::AddrInUse && restarted && started.elapsed() < RESTART_WAIT => {
                std::thread::sleep(Duration::from_millis(100));
            }
            bound => return bound,
        }
    }
}
