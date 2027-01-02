//! This process: its clock, what it costs and how Windows schedules it

use std::any::Any;
use std::time::{Duration, Instant};

use crate::OsError;

/// This process as Windows sees it
pub trait Process: Send + Sync {
    /// One moment as an [`Instant`] and in microseconds on the counter that
    /// is the same in every process of this PC until it restarts
    fn steady_moment(&self) -> (Instant, u64);
    /// CPU time this process has used (kernel and user, all threads)
    fn process_cpu_time(&self) -> Option<Duration>;
    /// Threads of this process
    fn process_threads(&self) -> Option<u32>;
    /// The system timer's current resolution
    fn timer_resolution(&self) -> Option<Duration>;
    /// Opts this process out of Windows' power throttling (macOS: App Nap),
    /// for as long as it runs
    fn run_at_full_speed(&self) -> Result<(), OsError>;
    /// Raises the calling thread to MMCSS "Pro Audio" (macOS: real-time
    /// scheduling; Linux: that or a nice level) until the result is
    /// dropped, which must happen on the same thread. Called once as a
    /// thread starts, never while it works.
    fn raise_to_pro_audio(&self) -> Result<ProAudio, OsError>;
    /// This process runs in the session Windows keeps for services
    fn in_service_session(&self) -> bool;
    /// Writes a crash report that names `reason`: this process ends right
    /// after the call
    fn before_fatal_end(&self, reason: &str);
}

/// A thread's "Pro Audio" priority ([`Process::raise_to_pro_audio`])
pub struct ProAudio {
    /// The task index MMCSS assigned; 0 on other systems, which have none
    pub task: u32,
    /// Linux: what the thread got and from whom, for the log. None where
    /// there is only one kind.
    pub how: Option<String>,
    /// Dropping it gives the priority back. Not `Send`: it belongs to its
    /// thread.
    pub guard: Box<dyn Any>,
}
