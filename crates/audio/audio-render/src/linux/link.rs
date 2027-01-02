//! What stands between PipeWire's real-time thread and the thread that opened
//! a stream: where the audio comes from, and why the stream ended. Without
//! PipeWire itself, so the tests run on every system.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::render::RenderError;

/// The least time without a question for audio that counts as not playing
const QUIET: Duration = Duration::from_millis(100);
/// The most frames given at once: PipeWire's largest quantum
pub(crate) const MAX_FRAMES: usize = 8192;

/// Why a stream ended that nobody stopped
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum End {
    DeviceGone,
    PipeWireGone,
    /// PipeWire's message
    Failed(String),
    Panicked,
}

impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            End::DeviceGone => "the device went away",
            End::PipeWireGone => "PipeWire stopped",
            End::Failed(message) => message,
            End::Panicked => "the audio source failed",
        })
    }
}

impl End {
    pub fn error(&self) -> RenderError {
        RenderError::PipeWire { context: "playing to the audio output", message: self.to_string() }
    }
}

type Fill = Box<dyn FnMut(&mut [f32]) + Send>;

/// Where the audio comes from, for whichever thread takes it
struct Feed {
    fill: Fill,
    samples: Vec<f32>,
    /// While PipeWire does not ask: since when (µs since `Link::started`)
    /// and the frames taken since
    idle: Option<(u64, u64)>,
}

/// Between PipeWire's real-time thread and the thread that opened the stream
pub(crate) struct Link {
    /// The real-time thread takes this lock for every packet. The other
    /// thread takes it only once PipeWire has not asked for a while. So the
    /// real-time thread waits at most when the questions begin again, and
    /// then only for one short fill.
    feed: Mutex<Feed>,
    rate: u32,
    pub channels: usize,
    /// Not asked for this long: the audio is taken by the clock
    quiet: Duration,
    /// Time zero of `last_us` and `Feed::idle`
    started: Instant,
    /// When PipeWire asked last
    last_us: AtomicU64,
    /// Why the stream ended by itself: the first reason stays
    pub end: OnceLock<End>,
}

impl Link {
    /// `quiet`: at least [`QUIET`]
    pub fn new(rate: u32, channels: usize, quiet: Duration, fill: Fill) -> Link {
        Link {
            feed: Mutex::new(Feed { fill, samples: vec![0.0; MAX_FRAMES * channels], idle: None }),
            rate,
            channels,
            quiet: quiet.max(QUIET),
            started: Instant::now(),
            last_us: AtomicU64::new(0),
            end: OnceLock::new(),
        }
    }

    pub fn end(&self, why: End) {
        let _ = self.end.set(why);
    }

    fn now_us(&self) -> u64 {
        self.started.elapsed().as_micros() as u64
    }

    /// The next `frames` of the audio into `bytes` as 32-bit float; false if
    /// there are none
    pub fn packet(&self, frames: usize, bytes: &mut [u8]) -> bool {
        self.last_us.store(self.now_us(), Ordering::Relaxed);
        if self.end.get().is_some() {
            return false;
        }
        let Ok(mut feed) = self.feed.lock() else { return false };
        feed.idle = None;
        let Feed { fill, samples, .. } = &mut *feed;
        let samples = &mut samples[..frames * self.channels];
        // A panic must not unwind into PipeWire
        if catch_unwind(AssertUnwindSafe(|| fill(samples))).is_err() {
            self.end(End::Panicked);
            return false;
        }
        for (to, sample) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
            *to = sample.to_le_bytes();
        }
        true
    }

    /// Takes the audio that is due and drops it once PipeWire has not asked
    /// for `quiet`
    pub fn idle(&self) {
        self.idle_at(self.now_us());
    }

    fn idle_at(&self, now: u64) {
        let quiet = self.quiet.as_micros() as u64;
        if now.saturating_sub(self.last_us.load(Ordering::Relaxed)) < quiet {
            return;
        }
        let Ok(mut feed) = self.feed.lock() else { return };
        // Read again under the lock: PipeWire may have asked in between
        let last = self.last_us.load(Ordering::Relaxed);
        if now.saturating_sub(last) < quiet {
            return;
        }
        let (since, taken) = feed.idle.unwrap_or((last, 0));
        let due = (now - since) * u64::from(self.rate) / 1_000_000;
        let mut left = due.saturating_sub(taken) as usize;
        feed.idle = Some((since, due.max(taken)));
        let Feed { fill, samples, .. } = &mut *feed;
        while left > 0 {
            let frames = left.min(MAX_FRAMES);
            if catch_unwind(AssertUnwindSafe(|| fill(&mut samples[..frames * self.channels]))).is_err() {
                self.end(End::Panicked);
                return;
            }
            left -= frames;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// A link whose audio counts up from 1, and the frames taken so far
    fn counting(rate: u32) -> (Link, Arc<AtomicU64>) {
        let taken = Arc::new(AtomicU64::new(0));
        let count = taken.clone();
        let fill = move |data: &mut [f32]| {
            for frame in data.as_chunks_mut::<2>().0 {
                *frame = [(count.fetch_add(1, Ordering::Relaxed) + 1) as f32; 2];
            }
        };
        (Link::new(rate, 2, QUIET, Box::new(fill)), taken)
    }

    #[test]
    fn a_packet_holds_the_next_frames() {
        let (link, taken) = counting(48_000);
        let mut bytes = [0u8; 3 * 8];
        assert!(link.packet(3, &mut bytes));
        let samples: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|&b| f32::from_le_bytes(b)).collect();
        assert_eq!(samples, [1.0, 1.0, 2.0, 2.0, 3.0, 3.0]);
        assert_eq!(taken.load(Ordering::Relaxed), 3);
        link.end(End::DeviceGone);
        assert!(!link.packet(3, &mut bytes));
    }

    #[test]
    fn audio_nobody_asks_for_is_taken_by_the_clock() {
        let (link, taken) = counting(16_000);
        let taken = || taken.load(Ordering::Relaxed);
        let last = link.last_us.load(Ordering::Relaxed);
        link.idle_at(last + 99_000);
        assert_eq!(taken(), 0, "PipeWire may still ask");
        // All of what came since the last question
        link.idle_at(last + 100_000);
        assert_eq!(taken(), 1600);
        link.idle_at(last + 110_000);
        assert_eq!(taken(), 1760);
        // A long wait of the thread, more than one buffer
        link.idle_at(last + 1_110_000);
        assert_eq!(taken(), 17_760);
        // PipeWire asks again: its question counts from now
        link.last_us.store(2_000_000, Ordering::Relaxed);
        link.feed.lock().unwrap().idle = None;
        link.idle_at(2_099_000);
        assert_eq!(taken(), 17_760);
        link.idle_at(2_100_000);
        assert_eq!(taken(), 19_360);
    }

    #[test]
    fn a_failing_source_ends_the_stream() {
        let link = Link::new(48_000, 2, QUIET, Box::new(|_| panic!("on purpose")));
        assert!(!link.packet(1, &mut [0; 8]));
        assert_eq!(link.end.get(), Some(&End::Panicked));
    }
}
