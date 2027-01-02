//! A test signal played to an output device beside the stream (the
//! measurements' second output, for a comparison): generated on the device's
//! own render thread at its mix rate, as fast as the device takes it, so no
//! queue and no drift control. Left and right go to the first two channels
//! (a mono device gets their mean); the others stay silent.

#[cfg_attr(windows, path = "windows/signal_output.rs")]
#[cfg_attr(target_os = "macos", path = "macos/signal_output.rs")]
#[cfg_attr(target_os = "linux", path = "linux/signal_output.rs")]
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), path = "portable/signal_output.rs")]
mod signal_output;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use test_signal::Signal;

use crate::render::RenderError;

/// How long `open` waits for the thread to open the device
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
struct Shared {
    stop: AtomicBool,
    ended: AtomicBool,
    end_error: OnceLock<String>,
}

/// Plays a signal until dropped
pub struct SignalPlayer {
    rate: u32,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl SignalPlayer {
    /// Opens the output device `device_id` (empty: the default one) in
    /// shared mode at its mix rate and plays `signal` there (the thread
    /// "signal-render", on Windows at MMCSS "Audio")
    pub fn open(device_id: &str, signal: Signal) -> Result<SignalPlayer, RenderError> {
        let shared = Arc::new(Shared::default());
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let id = device_id.to_owned();
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("signal-render".into())
            .spawn(move || signal_output::signal_thread(&id, signal, ready_tx, thread_shared))
            .map_err(|e| RenderError::Thread(e.to_string()))?;
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(rate)) => Ok(SignalPlayer { rate, shared, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                shared.stop.store(true, Ordering::Release);
                Err(RenderError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(RenderError::ThreadGone)
            }
        }
    }

    /// The device's rate, which the signal is generated at
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The device went away or failed: nothing more plays
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire)
    }

    pub fn end_error(&self) -> Option<&str> {
        self.shared.end_error.get().map(String::as_str)
    }
}

impl Drop for SignalPlayer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl std::fmt::Debug for SignalPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignalPlayer").field("rate", &self.rate).field("ended", &self.ended()).finish()
    }
}

/// Little-endian f32 frames of `channels` from stereo frames: left and
/// right on the first two, a single channel their mean, the rest silent
#[cfg(any(windows, test))]
pub(crate) fn spread(frames: &[[f32; 2]], channels: usize, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(frames.len() * channels * 4);
    for f in frames {
        for c in 0..channels {
            let v = match (channels, c) {
                (1, _) => (f[0] + f[1]) * 0.5,
                (_, 0) => f[0],
                (_, 1) => f[1],
                _ => 0.0,
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_and_right_go_to_the_first_two_channels() {
        let mut out = Vec::new();
        spread(&[[0.5, -0.25]], 4, &mut out);
        let v: Vec<f32> = out.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        assert_eq!(v, [0.5, -0.25, 0.0, 0.0]);
        spread(&[[0.5, -0.25]], 1, &mut out);
        assert_eq!(f32::from_le_bytes(out[..4].try_into().unwrap()), 0.125);
    }
}
