//! Group `activity`: what the user's applications do that the core
//! follows. The Application source's process (looked for by its executable
//! name, watched until it exits) and whether an application records from
//! the headset microphone's output (Auto headset mode).
//!
//! The session thread asks [`ActivityHost::process_exited`] on every tick
//! and Auto's watcher reads the recording every 50 ms: through the agent
//! neither is a request per call. The first call for a process (or the
//! watch's start) is a request, the agent then watches and sends an event
//! when the process exits ([`Event::Exited`]) or the recording starts or
//! stops ([`Event::Recording`]), and the calls read the core's copy. A new
//! agent gets the watches again (its handler says [`Event::Ready`]).

#[cfg(windows)]
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use audio_capture::CaptureError;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
use crate::hub::Hub;
use crate::{LocalHost, system};

#[cfg(windows)]
mod remote;

pub const GROUP: &str = "activity";

/// How long a request waits for the agent (the session thread waits on it)
pub const OP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Reply: `Option<u32>`, as [`audio_capture::find_process`]
    FindProcess { exe: String },
    /// Watches a process until it exits ([`Event::Exited`]). Reply: bool,
    /// exited already (or no such process)
    WatchProcess { pid: u32 },
    /// Reply: `Option<bool>` as [`audio_capture::mic_capture_active`], or
    /// a failure with the capture error as its detail
    MicCaptureActive {
        device: String,
        #[serde(default)]
        ignore: Vec<String>,
    },
    /// Reply: `Vec<String>`, as [`audio_capture::mic_recorders`]
    MicRecorders { device: String },
    /// Watches whether an application records from the capture side of
    /// the render endpoint `device`, every `every_ms` ([`Event::Recording`]).
    /// Reply: `Option<bool>`, None: it has no capture side (not watched)
    WatchRecording {
        watch: u64,
        device: String,
        every_ms: u32,
        #[serde(default)]
        ignore: Vec<String>,
    },
    /// Ends a recording watch (sent without waiting). Reply: null
    Unwatch { watch: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// A new agent's handler is ready: the core gives it its watches
    Ready,
    Exited {
        pid: u32,
    },
    Recording {
        watch: u64,
        active: bool,
    },
}

/// The facade's activity methods. Requests block (at most [`OP_TIMEOUT`]
/// through the agent): not for the BTstack thread or an audio thread.
pub trait ActivityHost {
    /// [`audio_capture::find_process`]
    fn find_process(&self, exe: &str) -> Option<u32>;
    /// [`audio_capture::process_exited`]. Through the agent: watched, so
    /// only the first call for a process waits; false while no agent knows
    /// (no agent connected).
    fn process_exited(&self, process_id: u32) -> bool;
    /// [`audio_capture::mic_capture_active`]
    fn mic_capture_active(&self, device_id: &str, ignore: &[String]) -> Result<Option<bool>, CaptureError>;
    /// [`audio_capture::mic_recorders`]
    fn mic_recorders(&self, device_id: &str) -> Vec<String>;
    /// Watches whether an application records from the capture side of
    /// the render endpoint `device_id`, looked at every `every`. Ok(None):
    /// it has no capture side.
    fn watch_recording(
        &self,
        device_id: &str,
        every: Duration,
        ignore: &[String],
    ) -> Result<Option<RecordingWatch>, String>;
}

impl ActivityHost for LocalHost {
    fn find_process(&self, exe: &str) -> Option<u32> {
        audio_capture::find_process(exe)
    }

    fn process_exited(&self, process_id: u32) -> bool {
        audio_capture::process_exited(process_id)
    }

    fn mic_capture_active(&self, device_id: &str, ignore: &[String]) -> Result<Option<bool>, CaptureError> {
        #[cfg(windows)]
        return audio_capture::mic_capture_active(device_id, ignore);
        #[cfg(not(windows))]
        {
            let _ = ignore;
            audio_capture::mic_capture_active(device_id)
        }
    }

    fn mic_recorders(&self, device_id: &str) -> Vec<String> {
        audio_capture::mic_recorders(device_id)
    }

    fn watch_recording(
        &self,
        device_id: &str,
        _every: Duration,
        ignore: &[String],
    ) -> Result<Option<RecordingWatch>, String> {
        let _ = ignore;
        Ok(system::Recorders::open(device_id)?.map(|r| RecordingWatch(Watch::Local(r))))
    }
}

/// [`ActivityHost::find_process`] of this process's host
pub fn find_process(exe: &str) -> Option<u32> {
    crate::host().find_process(exe)
}

/// [`ActivityHost::process_exited`] of this process's host
pub fn process_exited(process_id: u32) -> bool {
    crate::host().process_exited(process_id)
}

/// [`ActivityHost::mic_capture_active`] of this process's host
pub fn mic_capture_active(device_id: &str, ignore: &[String]) -> Result<Option<bool>, CaptureError> {
    crate::host().mic_capture_active(device_id, ignore)
}

/// [`ActivityHost::mic_recorders`] of this process's host
pub fn mic_recorders(device_id: &str) -> Vec<String> {
    crate::host().mic_recorders(device_id)
}

/// [`ActivityHost::watch_recording`] of this process's host
pub fn watch_recording(device_id: &str, every: Duration, ignore: &[String]) -> Result<Option<RecordingWatch>, String> {
    crate::host().watch_recording(device_id, every, ignore)
}

/// Whether an application records from a capture side; the watch ends
/// when it is dropped. In this process it is bound to the thread that
/// opened it (COM).
pub struct RecordingWatch(Watch);

enum Watch {
    Local(system::Recorders),
    #[cfg(windows)]
    Remote { hub: Arc<Hub>, watch: u64, active: Arc<AtomicBool> },
}

impl std::fmt::Debug for RecordingWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingWatch").field("active", &self.active()).finish()
    }
}

impl RecordingWatch {
    /// Someone records now. Through the agent: as it last reported (kept
    /// while no agent is connected); never waits.
    pub fn active(&self) -> bool {
        match &self.0 {
            Watch::Local(r) => r.active(),
            #[cfg(windows)]
            Watch::Remote { active, .. } => active.load(Ordering::Acquire),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode, to_body};

    #[test]
    fn events_have_a_stable_shape() {
        assert_eq!(serde_json::to_string(&Event::Exited { pid: 4 }).unwrap(), r#"{"kind":"exited","pid":4}"#);
        let r = Request::WatchRecording { watch: 1, device: "d".into(), every_ms: 50, ignore: Vec::new() };
        assert_eq!(decode::<Request>(to_body(&r)).unwrap(), r);
    }

    #[test]
    fn the_local_host_asks_the_system() {
        assert_eq!(LocalHost.find_process(""), None);
        assert!(LocalHost.process_exited(u32::MAX - 3));
        // Elsewhere no process is known, not even this one
        #[cfg(windows)]
        assert!(!LocalHost.process_exited(std::process::id()));
        assert!(LocalHost.watch_recording("no such device", Duration::from_millis(50), &[]).is_err_or_none());
    }

    trait ErrOrNone {
        fn is_err_or_none(&self) -> bool;
    }

    impl<T, E> ErrOrNone for Result<Option<T>, E> {
        fn is_err_or_none(&self) -> bool {
            !matches!(self, Ok(Some(_)))
        }
    }
}
