//! Group `capture`: audio sources run in the agent, their PCM in a channel
//! (agent to core). The core creates each channel's ring, the agent opens
//! it, runs the source ([`audio_capture::CaptureWorker`]) and writes into
//! it; `audio_capture`'s pump reads it in the core. Any number of channels
//! can be open at once (the stream's capture, the microphone uplink).
//!
//! The existing `audio_capture::Capture::open` calls reach this group
//! through [`RemoteCaptureAgent`], installed by
//! [`crate::use_session_agent`].

use audio_capture::{Capture, CaptureError, CaptureOptions, Format, Source};
use serde::{Deserialize, Serialize};

use crate::LocalHost;

#[cfg(windows)]
mod remote;
#[cfg(windows)]
pub(crate) use remote::RemoteCaptureAgent;

pub const GROUP: &str = "capture";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Opens `source` into the channel `name` (created by the core). Reply:
    /// [`Opened`], or a failure with the `CaptureWireError` as its detail
    Open { channel: u64, name: String, source: Source, options: CaptureOptions },
    /// Starts an opened channel. Reply: null
    Start { channel: u64 },
    /// Stops and closes a channel (sent without waiting). Reply: null
    Close { channel: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub format: Format,
    /// The speakers of the channels (`Capture::channel_mask`)
    pub channel_mask: u32,
}

pub trait CaptureHost {
    /// Opens `source` (where the host runs it); start it as any
    /// [`Capture`]. Blocks until the source is open: not for an audio
    /// thread.
    fn open_capture(&self, source: &Source, options: &CaptureOptions) -> Result<Capture, CaptureError>;
}

impl CaptureHost for LocalHost {
    fn open_capture(&self, source: &Source, options: &CaptureOptions) -> Result<Capture, CaptureError> {
        Capture::open_local(source, options)
    }
}

/// Opens `source` with this process's host
pub fn open_capture(source: &Source, options: &CaptureOptions) -> Result<Capture, CaptureError> {
    crate::host().open_capture(source, options)
}
