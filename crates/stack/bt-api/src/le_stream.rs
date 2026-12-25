//! What an LE Audio stream has, unicast ([`crate::LeUnicast`]) or broadcast
//! ([`crate::Auracast`]): its request, plan and counters, and where its SDUs
//! go in and come out.

use le_audio::plan::StreamPlan;
use media_queue::{LeRxHandle, LeSduSink};

use crate::le::LeDeviceId;

/// What a unicast stream tries; the stack's profiles may change it before
/// it plans
pub use le_audio::plan::StreamRequest as LeStreamRequest;

/// The stream for the UI / log
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeStreamStatus {
    pub active: bool,
    pub plan: StreamPlan,
    pub devices: Vec<LeDeviceId>,
    /// `plan.describe()`
    pub summary: String,
}

/// Counters of the running stream
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LeStreamStats {
    /// SDU sets from captured audio
    pub sets_encoded: u64,
    /// SDU sets sent (audio + silence)
    pub sets_sent: u64,
    pub sdus_sent: u64,
    /// Bytes of the SDUs sent (Link Quality's bit rate)
    pub bytes_sent: u64,
    /// Sets sent while the buffer was empty
    pub silence_sets: u64,
    /// Times the buffer ran empty
    pub underruns: u64,
    /// Sets dropped, buffer full
    pub overflows: u64,
    pub send_errors: u64,
    /// Sets the buffer fills before sending audio (queue + 3, growing to
    /// queue + 7 after underruns)
    pub prefill: u32,
    /// SDUs dropped unsent: their CIS had no room in the controller in
    /// time (or the send failed)
    pub late_sdus: u64,
    /// Persistent stereo skew after local recovery attempts.
    pub cis_resync_needed: bool,
    /// CIS that are up but had no SDU completed for 2 s (the others play)
    pub cis_stalled: u32,
    /// The largest transport latency C->P of the stream's CIS (LE CIS
    /// Established), us; 0 while none is known (or a broadcast)
    pub transport_latency_us: u32,
}

/// What the start of an LE Audio stream or broadcast returns once audio may
/// flow
pub struct LeStreamStarted {
    pub status: LeStreamStatus,
    /// Push the encoded SDU sets here (pipeline's LE encode thread)
    pub sink: LeSduSink,
    /// The microphone's SDUs (a conversational stream with a source
    /// direction; pipeline's le_rx decodes them)
    pub rx: Option<LeRxHandle>,
}
