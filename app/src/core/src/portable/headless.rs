//! The core that keeps running on other systems than Windows. It has no
//! tray, and nothing here starts the window: the clients of its socket
//! control it.
//!
//! One core per instance: the one that has the socket. A second start finds
//! that it answers and ends. app.quit ends the core (`--quit`, a client), and
//! so do Ctrl+C, SIGTERM and SIGHUP.

use std::io::{self, ErrorKind, Write as _};
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hci_transport::UsbSelector;
use ipc::socket::SocketFile;
use tokio::net::UnixListener;

use crate::running::{self, RESTART_WAIT};
use crate::state::CoreState;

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
    let (events_tx, events) = mpsc::channel();
    let service = running::service_on(usb, bluecaster_core::paths::config_dir(), events_tx);
    let state = {
        let end = end.clone();
        let quit = move || {
            let _ = end.send(End::Asked);
        };
        // No tray shows the state, or a notification
        CoreState::new(service, Box::new(|_| {}), Box::new(quit), Box::new(|_| {}))
    };
    // Classic surround's rear core quits with the core that started it
    crate::classic::watch_parent(&state);
    // Tells the clients which shortcut keys do not work
    state.apply_hotkeys();
    running::watch(&state, events);
    state.resume_last_session();
    let owner = file.owner();
    running::spawn_ipc(state.clone(), move |state| async move {
        match UnixListener::from_std(listener) {
            Ok(listener) => crate::server::serve(state, listener, owner).await,
            Err(e) => {
                tracing::error!("IPC server: {e}");
                let _ = end.send(End::IpcFailed);
            }
        }
    });
    if !has("--background") && !has("--minimized") {
        let _ =
            writeln!(io::stdout(), "BlueCaster is running. To stop it, press Ctrl+C or run bluecaster-core --quit.");
    }

    let why = ended.recv().unwrap_or(End::Signal);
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
