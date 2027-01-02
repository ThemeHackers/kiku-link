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

use std::io;
use std::time::{Duration, Instant};

use ipc::Method;

use crate::client::{Answer, Cores, core_running, request};

/// Stopping a stream and resetting the adapter takes a few seconds
const EXIT_TIMEOUT: Duration = Duration::from_secs(15);
/// A core that runs and cannot be reached yet has just started: asked again
/// this often, for as long as this
const RETRY: Duration = Duration::from_millis(100);
const REACH_TIMEOUT: Duration = Duration::from_secs(15);

pub fn run() -> i32 {
    if !core_running(Cores::AndOld) {
        return 2;
    }
    let ask = || request(Cores::AndOld, "bluecaster-quit", Method::AppQuit);
    if let Err(e) = ask_once_reached(ask, || core_running(Cores::AndOld)) {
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

/// Asks the core to exit. One that is `running` but serves no pipe yet is
/// asked again until it does; Ok also when it went away meanwhile.
fn ask_once_reached(ask: impl Fn() -> io::Result<Answer>, running: impl Fn() -> bool) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match ask() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !running() {
                    return Ok(());
                }
                if start.elapsed() >= REACH_TIMEOUT {
                    return Err(e);
                }
                std::thread::sleep(RETRY);
            }
            answer => return answer.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// The core holds its mutex a moment before it serves its pipe
    #[test]
    fn a_core_without_its_pipe_yet_is_asked_again() {
        let asked = Cell::new(0);
        let ask = |reached_at: u32, end: fn() -> io::Result<Answer>| {
            asked.set(0);
            move |asked: &Cell<u32>| {
                asked.set(asked.get() + 1);
                if asked.get() < reached_at { Err(io::ErrorKind::NotFound.into()) } else { end() }
            }
        };
        let quits = ask(3, || Ok(Answer::Gone));
        assert!(ask_once_reached(|| quits(&asked), || true).is_ok());
        assert_eq!(asked.get(), 3);
        // Reached: a failure there is told, and not asked again
        let fails = ask(2, || Err(io::Error::other("no answer")));
        assert!(ask_once_reached(|| fails(&asked), || true).is_err());
        assert_eq!(asked.get(), 2);
        // It ended without ever serving one
        let never = ask(u32::MAX, || Ok(Answer::Done));
        assert!(ask_once_reached(|| never(&asked), || asked.get() < 2).is_ok());
        assert_eq!(asked.get(), 2);
    }
}
