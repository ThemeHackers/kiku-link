//! Received ISO SDUs (the headset microphone of a conversational LE Audio
//! stream): the stack thread moves `(stream, sequence, status, SDU)` into a
//! lock-free ring of [`RxSdu`] (fixed size, no allocation per packet); the
//! consumer end ([`LeRxHandle`]) goes to the decode thread (pipeline's
//! `le_rx`).

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// The longest SDU the ring carries (HCI_ISO_PAYLOAD_SIZE of BTstack)
pub const MAX_RX_SDU: usize = 400;

/// Packet status flag: the SDU is valid
pub const ISO_STATUS_VALID: u8 = 0;
/// Packet status flag: possibly invalid (errors may be in it)
pub const ISO_STATUS_POSSIBLY_INVALID: u8 = 1;
/// Packet status flag: lost data (no SDU)
pub const ISO_STATUS_LOST: u8 = 2;

/// One received SDU in the ring (fixed size: moving it allocates nothing)
#[derive(Clone, Copy)]
pub struct RxSdu {
    /// Index of the source stream ([`LeRxHandle::streams`])
    pub stream: u8,
    pub sequence: u16,
    /// Packet status flag
    pub status: u8,
    pub len: u16,
    pub data: [u8; MAX_RX_SDU],
}

impl RxSdu {
    pub fn sdu(&self) -> &[u8] {
        &self.data[..usize::from(self.len).min(MAX_RX_SDU)]
    }
}

impl Default for RxSdu {
    fn default() -> Self {
        RxSdu { stream: 0, sequence: 0, status: 0, len: 0, data: [0; MAX_RX_SDU] }
    }
}

impl std::fmt::Debug for RxSdu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RxSdu")
            .field("stream", &self.stream)
            .field("sequence", &self.sequence)
            .field("status", &self.status)
            .field("len", &self.len)
            .finish()
    }
}

/// Counters of the receiving side (stack thread)
#[derive(Debug, Default)]
pub struct LeRxStats {
    /// ISO data packets of the stream's source CIS
    pub packets: AtomicU64,
    /// Packets with status "possibly invalid" or "lost"
    pub bad_status: AtomicU64,
    /// Dropped: the ring was full (the decode thread did not keep up)
    pub ring_full: AtomicU64,
    /// Malformed, too long, or of a CIS without a source direction
    pub ignored: AtomicU64,
}

/// One source direction of the stream (a source CIS, plan order)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeRxStream {
    pub device_id: u32,
    pub cis_id: u8,
    pub ase_id: u8,
    /// LC3 channels in the SDU
    pub channels: u8,
    /// Octets per frame and channel
    pub octets: u16,
}

/// The decode thread's end of the received SDUs (bt-host's
/// `LeStreamStarted::rx`)
pub struct LeRxHandle {
    pub consumer: rtrb::Consumer<RxSdu>,
    /// Source streams in plan order (RxSdu::stream indexes them)
    pub streams: Vec<LeRxStream>,
    /// The source preset's LC3 parameters
    pub sample_rate: u32,
    pub frame_us: u32,
    /// The source preset's name, e.g. "32_2_1"
    pub preset: String,
    /// The source preset's vendor codec (Game Mode's microphone), None: LC3
    pub vendor: Option<le_stream::presets::VendorCodec>,
    pub stats: Arc<LeRxStats>,
}

impl std::fmt::Debug for LeRxHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeRxHandle")
            .field("streams", &self.streams)
            .field("sample_rate", &self.sample_rate)
            .field("frame_us", &self.frame_us)
            .field("preset", &self.preset)
            .field("vendor", &self.vendor)
            .finish()
    }
}
