//! The LE Audio encode thread's end of a stream's SDU jitter buffer.

use std::sync::{Arc, Mutex};

use le_stream::sdu_queue::{SduQueue, SduSet};

/// The encode thread's end of the stream's SDU jitter buffer
/// ([`le_stream::sdu_queue`]); the stack thread pops from the same queue
#[derive(Clone)]
pub struct LeSduSink {
    queue: Arc<Mutex<SduQueue>>,
}

impl LeSduSink {
    pub fn pacing_ppm(&self) -> i32 {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).pacing_ppm()
    }

    /// The stack: the encode thread's end of `queue`
    pub fn new(queue: Arc<Mutex<SduQueue>>) -> LeSduSink {
        LeSduSink { queue }
    }

    /// One SDU per CIS for the next frame interval, in plan order
    pub fn push(&self, set: SduSet) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.push(set);
        tracing::trace!("LE Audio: SDU set queued, {} buffered", q.len());
    }

    /// A set to encode the next frame into (one the sender has sent and
    /// given back), so that no round allocates; None: allocate one
    pub fn spare(&self) -> Option<SduSet> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).spare()
    }

    /// Current `(queued, target_prefill)` while audio is actively streaming
    /// (non-blocking: returns `None` if locked or still prefilling).
    pub fn fill_level(&self) -> Option<(usize, usize)> {
        self.queue.try_lock().ok()?.fill_level()
    }
}
