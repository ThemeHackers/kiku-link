//! `bluecaster-core --quit`: asks the running core of this user to exit
//! (app.quit over the IPC, as the UI does) and waits until it has. On
//! Windows the installer and the uninstaller run it before they replace or
//! remove the program's files, so that streaming stops and the adapter is
//! released cleanly instead of the process being killed.
//!
//! A 2.0.x core (A2DPWB, Windows) is stopped the same way.
//!
//! Exit code 0 when a core ran and has exited, 2 when none ran, 1 when it
//! still runs after the wait (the installer then ends the process itself).

use std::time::{Duration, Instant};

use ipc::Method;

use crate::client::{Cores, core_running, request};

/// Stopping a stream and resetting the adapter takes a few seconds
const EXIT_TIMEOUT: Duration = Duration::from_secs(15);

pub fn run() -> i32 {
    if !core_running(Cores::AndOld) {
        return 2;
    }
    if let Err(e) = request(Cores::AndOld, "bluecaster-quit", Method::AppQuit) {
        eprintln!("bluecaster-core --quit: {e}");
    }
    let start = Instant::now();
    while core_running(Cores::AndOld) {
        if start.elapsed() >= EXIT_TIMEOUT {
            eprintln!("bluecaster-core --quit: BlueCaster is still running");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    0
}
