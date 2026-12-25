//! Capture from a device or an app where BlueCaster has no backend yet. The
//! functions are the ones [`crate::Capture`] calls on every system: a new
//! backend is a module with the same ones.

use std::convert::Infallible;
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::target::Target;
use crate::{CaptureError, CaptureOptions, Format, Shared, Sink};

/// An opened stream that waits for `start`. [`Opened::open`] always fails for
/// now, so no value of this type exists
pub(crate) struct Opened {
    pub format: Format,
    /// The speakers of the interleaved channels (as on Windows:
    /// WAVEFORMATEXTENSIBLE dwChannelMask; 0 = not stated)
    pub channel_mask: u32,
    never: Infallible,
}

impl Opened {
    pub fn open(target: Target, _options: &CaptureOptions) -> Result<Opened, CaptureError> {
        Err(CaptureError::Unsupported(match target {
            Target::Device(_) => "capturing an output device",
            Target::Process(_) => "capturing an application",
            Target::Input(_) => "recording from an input device",
        }))
    }

    /// Hand over the sink and start the stream
    pub fn start(self, _sink: Box<dyn Sink>) -> Result<(JoinHandle<()>, Arc<Shared>), CaptureError> {
        match self.never {}
    }

    /// Close without starting
    pub fn close(self) {
        match self.never {}
    }
}
