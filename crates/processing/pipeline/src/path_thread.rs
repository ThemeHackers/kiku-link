//! The threads that build or run an audio path: all of them get their stack
//! from here, none the default of its process or of Rust.
//!
//! The main thread of a Windows program has the 1 MiB that the linker gives
//! it, and a spawned thread has Rust's default. Code that starts a path moves
//! between them: the broadcast's rear on a second adapter ran on the main
//! thread of its own process, and overflowed it. So no path is built on a main
//! thread, and the size is stated once.

use std::fmt;
use std::thread::Builder;
use std::time::{Duration, Instant};

/// The stack of a thread that builds or runs an audio path.
///
/// Measured on Windows, unoptimised, where frames are at their largest: the
/// start of a path takes 80 KiB at most, the process for a second adapter
/// needs less than 96 KiB for all it does, and a whole session (connection,
/// negotiation and stream) less than 192 KiB. This is ten times that. Only
/// the pages that are used take memory, so a smaller stack would save nothing.
pub const STACK_SIZE: usize = 2 * 1024 * 1024;

/// The most stack that the start of an audio path may take: three times what
/// the largest start was measured to need, and an eighth of [`STACK_SIZE`].
/// The tests start each kind of path on a thread of this size. If one of them
/// overflows, look for state that is held in a value instead of on the heap
/// before raising this.
pub const START_BUDGET: usize = STACK_SIZE / 8;

/// The largest that a value of an audio path's state may be: its buffers and
/// filters are on the heap. The largest today is the mixer's, with 2.3 KiB,
/// half of it the settings that it plays.
pub const STATE_LIMIT: usize = 4 * 1024;

/// Does not compile when a `T` is larger than [`STATE_LIMIT`]
pub const fn assert_state_on_heap<T>() {
    assert!(size_of::<T>() <= STATE_LIMIT, "an audio path's state belongs on the heap");
}

const _: () = {
    assert_state_on_heap::<crate::PipelineConfig>();
    assert_state_on_heap::<crate::asha::AshaEncoder>();
    assert_state_on_heap::<crate::eq::EqProcessor>();
    assert_state_on_heap::<crate::le::LeEncoder>();
    assert_state_on_heap::<crate::le::LePipelineConfig>();
    assert_state_on_heap::<crate::le_rx::MicDecoder>();
    assert_state_on_heap::<crate::mix::Mixer>();
    assert_state_on_heap::<crate::mix::StereoPost>();
    assert_state_on_heap::<dsp::denoise::Denoiser>();
};

/// A new thread for an audio path, to be spawned
pub fn builder(name: &str) -> Builder {
    Builder::new().name(name.into()).stack_size(STACK_SIZE)
}

/// How long a thread took from the request for it to its first audio, by step.
/// Each value is the time since the request, so they only grow.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartTimes {
    asked: Instant,
    running: Duration,
    raised: Duration,
    ready: Duration,
}

impl StartTimes {
    /// On the thread that asks for the new one, just before it does
    pub(crate) fn asked() -> StartTimes {
        StartTimes { asked: Instant::now(), running: Duration::ZERO, raised: Duration::ZERO, ready: Duration::ZERO }
    }

    /// The new thread runs
    pub(crate) fn running(&mut self) {
        self.running = self.asked.elapsed();
    }

    /// It has its priority, or knows that it gets none yet
    pub(crate) fn raised(&mut self) {
        self.raised = self.asked.elapsed();
    }

    /// Its buffers are there, and it looks for audio
    pub(crate) fn ready(&mut self) {
        self.ready = self.asked.elapsed();
    }

    /// The first audio is there: what to log
    pub(crate) fn first_audio(self) -> StartReport {
        StartReport { times: self, audio: self.asked.elapsed() }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct StartReport {
    times: StartTimes,
    audio: Duration,
}

impl fmt::Display for StartReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let StartTimes { running, raised, ready, .. } = self.times;
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        write!(
            f,
            "first audio {:.1} ms after the start (running {:.1}, priority {:.1}, set up {:.1}, waiting {:.1} ms)",
            ms(self.audio),
            ms(running),
            ms(raised.saturating_sub(running)),
            ms(ready.saturating_sub(raised)),
            ms(self.audio.saturating_sub(ready))
        )
    }
}

/// Runs `f` on such a thread and waits for it: for a program's main thread,
/// whose own stack is not ours to choose. A panic in `f` goes on in the
/// caller.
pub fn run<T: Send>(name: &str, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let thread = builder(name).spawn_scoped(s, f).expect("spawning a thread for the audio path");
        thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_gives_back_what_the_thread_made() {
        let words = ["a", "b"];
        let (name, n) = run("path", || (std::thread::current().name().map(String::from), words.len()));
        assert_eq!((name.as_deref(), n), (Some("path"), 2));
    }

    #[test]
    fn a_slow_start_names_its_step() {
        let ms = Duration::from_millis;
        let times = StartTimes { asked: Instant::now(), running: ms(2), raised: ms(177), ready: ms(178) };
        assert_eq!(
            StartReport { times, audio: ms(188) }.to_string(),
            "first audio 188.0 ms after the start (running 2.0, priority 175.0, set up 1.0, waiting 10.0 ms)"
        );
    }

    #[test]
    fn a_panic_reaches_the_caller() {
        let caught = std::panic::catch_unwind(|| run("path", || panic!("in the thread")));
        assert_eq!(caught.unwrap_err().downcast_ref::<&str>(), Some(&"in the thread"));
    }
}
