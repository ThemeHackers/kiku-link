//! What carries encoded audio from the encode threads into the Bluetooth
//! stack, and the stack's feedback back to them.
//!
//! The encode threads (crate pipeline) produce media packets, LE Audio SDU
//! sets and ASHA SDUs; the stack (bt-host today) sends them and reports
//! how the link keeps up ([`LinkStats`]). Both sides meet here, so that
//! the encode side never depends on the stack: the A2DP media packet ring
//! ([`media`]) with a neutral wake-up the stack supplies ([`WakeFn`]), the
//! LE Audio SDU jitter buffer's encode end ([`LeSduSink`]), the received
//! microphone SDUs ([`iso`]), the ASHA output contract ([`AshaOut`]) and
//! the link statistics ([`stats`]).
//!
//! The stack is BTstack today; an own stack can take its place without
//! touching the encode side. So nothing specific to one stack may be added
//! here: no BTstack (or other stack) types, no dependency on a crate in
//! crates/stack, no encoders and no unsafe code. Hot path rule: per packet
//! no allocation, lock, queue or thread beyond what is here.

#![forbid(unsafe_code)]

pub mod asha;
pub mod iso;
mod le;
pub mod media;
pub mod stats;

pub use asha::AshaOut;
pub use iso::{
    ISO_STATUS_LOST, ISO_STATUS_POSSIBLY_INVALID, ISO_STATUS_VALID, LeRxHandle, LeRxStats, LeRxStream, MAX_RX_SDU,
    RxSdu,
};
pub use le::LeSduSink;
pub use media::{MAX_MEDIA_PACKET_SIZE, MediaPacket, MediaSink, RTP_HEADER_SIZE, StreamingFlag, WakeFn};
pub use stats::{
    DeviceId, EncodeTiming, EncodeTotals, LinkDetails, LinkMode, LinkRadio, LinkStats, LiveCodec, MaxGauge,
    RemoteFeatures, RemoteVersion, StreamTiming,
};
