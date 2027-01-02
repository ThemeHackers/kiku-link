//! The other direction: a program puts audio on the cable's microphone
//! without playing it to the speaker. audio-render does that with the
//! headset's microphone; this is only the device.

use std::sync::Arc;
use std::time::Instant;

use audio_driver_proto::{CAP_RATE, CAP_WRITE, Format, WriteHeader, Written};

use super::{Device, Port, Removal, connect, failed, lock, refused};
use crate::CaptureError;

/// The microphone of a cable, taken for as long as this lives
pub(crate) struct Microphone<P: Port> {
    device: P::Device,
    removal: Arc<Removal>,
    port: P,
    input: Vec<u8>,
}

impl<P: Port> Microphone<P> {
    /// Takes the microphone of cable `number`. Fails while another program
    /// reads from the cable or writes to it.
    pub fn open(port: P, number: u32) -> Result<Microphone<P>, CaptureError> {
        let removal = Arc::default();
        let (device, _) = connect(&port, Some(number), &removal, CAP_WRITE | CAP_RATE)?;
        Ok(Microphone { device, removal, port, input: Vec::new() })
    }

    /// Records these 16-bit stereo frames `target_us` from now at the
    /// earliest
    pub fn write(&mut self, sample_rate: u32, target_us: u32, frames: &[[i16; 2]]) -> Result<Written, CaptureError> {
        let format = Format { sample_rate, channels: 2, container_bits: 16, valid_bits: 16 };
        self.input.clear();
        self.input.extend_from_slice(&WriteHeader { format, target_us }.to_bytes());
        self.input.extend(frames.iter().flatten().flat_map(|s| s.to_le_bytes()));
        let answer = self.device.write(&self.input).map_err(|e| failed("writing to the cable", e))?;
        Written::decode(&answer).ok_or_else(|| refused("a wrong answer to a write"))
    }

    /// Makes the cable faster than the PC's clock, in parts per billion
    pub fn set_rate(&self, ppb: i32) -> Result<(), CaptureError> {
        self.device.set_rate(ppb).map_err(|e| failed("correcting the cable's rate", e))
    }

    /// Windows wants to stop or update the device: this has to be dropped now
    pub fn wanted_back(&self) -> bool {
        let asked = self.removal.asked();
        if asked {
            *lock(self.port.let_go()) = Some(Instant::now());
        }
        asked
    }
}
