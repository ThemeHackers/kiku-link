//! Tells when an audio device came or went, or a default device changed:
//! [`crate::watch`]'s thread says that something may have, and a thread here
//! compares the devices. It also has that watch started again after PipeWire
//! went away.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::CaptureError;
use crate::watch::{self, Devices, Side};

/// More changes than this often are taken as one: a device that comes brings
/// several
const SETTLE: Duration = Duration::from_millis(50);
/// PipeWire is not there: looked for again after this long, and then after
/// twice the time, up to the longest
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_secs(30);

pub(crate) enum Told {
    MayHaveChanged,
    Stop,
}

/// Runs until it is dropped, which waits for a call of its function to end
#[must_use = "the watch ends when this is dropped"]
pub struct DeviceWatch {
    tell: mpsc::Sender<Told>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        watch::tell(None);
        let _ = self.tell.send(Told::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a change is one of: the devices, and the two in use
type Seen = (Vec<watch::Entry>, [Option<String>; 2]);

fn seen(d: Devices) -> Seen {
    let defaults = [Side::Output, Side::Input].map(|s| d.default_of(s).map(str::to_owned));
    (d.list, defaults)
}

/// Calls `changed` after each change of the devices, on a thread of its own
/// (it may block; changes meanwhile are one call), until the result is
/// dropped. One per process. It works without PipeWire too, and tells of its
/// devices once it runs.
pub fn watch_devices(changed: Box<dyn Fn() + Send>) -> Result<DeviceWatch, CaptureError> {
    let (tell, told) = mpsc::channel();
    watch::tell(Some(tell.clone()));
    let thread = thread::Builder::new()
        .name("audio-notify".into())
        .spawn(move || run(&told, &changed, &|| watch::devices().ok()))
        .map_err(|e| CaptureError::Thread(e.to_string()))?;
    Ok(DeviceWatch { tell, thread: Some(thread) })
}

/// `devices`: the devices now, None without PipeWire
fn run(told: &mpsc::Receiver<Told>, changed: &dyn Fn(), devices: &dyn Fn() -> Option<Devices>) {
    let mut last: Option<Seen> = None;
    let mut first = true;
    let mut retry = FIRST_RETRY;
    loop {
        let now = devices();
        let wait = if now.is_some() {
            retry = FIRST_RETRY;
            None
        } else {
            let wait = retry;
            retry = (retry * 2).min(LONGEST_RETRY);
            Some(wait)
        };
        // Without PipeWire for a moment: compared once it is back
        if let Some(now) = now.map(seen) {
            if !first && last.as_ref() != Some(&now) {
                changed();
            }
            last = Some(now);
        }
        first = false;
        let next = match wait {
            None => told.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => told.recv_timeout(wait),
        };
        match next {
            Ok(Told::MayHaveChanged) => {
                // What else comes with it
                loop {
                    match told.recv_timeout(SETTLE) {
                        Ok(Told::MayHaveChanged) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Ok(Told::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Told::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use super::*;

    fn with(names: &[&str]) -> Option<Devices> {
        let entry = |(n, name): (usize, &&str)| watch::Entry {
            global: n as u32,
            name: (*name).to_owned(),
            description: (*name).to_owned(),
            side: Side::Output,
            channels: 2,
            mask: 3,
            is_virtual: false,
        };
        let mut devices = Devices::default();
        devices.list = names.iter().enumerate().map(entry).collect();
        Some(devices)
    }

    #[test]
    fn a_change_is_told_once_and_nothing_else_is() {
        let devices = Arc::new(Mutex::new(with(&["a"])));
        let (tell, told) = mpsc::channel();
        let (calls_tx, calls) = mpsc::channel();
        let its = devices.clone();
        let thread =
            thread::spawn(move || run(&told, &move || calls_tx.send(()).unwrap(), &|| its.lock().unwrap().clone()));
        let say = |n: usize| (0..n).for_each(|_| tell.send(Told::MayHaveChanged).unwrap());
        let quiet = || calls.recv_timeout(Duration::from_millis(300)).is_err();
        assert!(quiet(), "the devices at the start are no change");
        say(3);
        assert!(quiet(), "the same devices");
        *devices.lock().unwrap() = with(&["a", "b"]);
        say(5);
        calls.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(quiet());
        // PipeWire restarts: no call for its end, none for the same devices
        *devices.lock().unwrap() = None;
        say(1);
        assert!(quiet());
        *devices.lock().unwrap() = with(&["a"]);
        // Found again without a word
        calls.recv_timeout(Duration::from_secs(10)).unwrap();
        let t = Instant::now();
        tell.send(Told::Stop).unwrap();
        thread.join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
