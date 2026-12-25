//! SSC: the Samsung Scalable Codec, in its 24-bit modes the Samsung Seamless
//! Codec (vendor 0x00000075 Samsung, codec 0x0103), the codec of Galaxy
//! phones and Galaxy Buds, encoded by the open-source SSC encoder (crate
//! `ssc-sys`, BSD-3-Clause; issue #700).
//!
//! The stream is stereo in frames of 864 samples per channel at every rate:
//! 44.1 or 48 kHz 16-bit, 48 kHz 24-bit ("HiFi") or 96 kHz 24-bit ("UHQ").
//! 44.1 and 48 kHz share one codec mode, 96 kHz has its own. A frame starts
//! with a 4-byte header that names its bit rate, and its size follows from
//! that: a sink takes the size from the header, so the bit rate may change
//! on every frame with nothing signalled. A media packet is an RTP header
//! and one or two frames back to back, with no media payload header. The RTP
//! timestamp counts the stream's packets from 1 ([`SscPacketRules`]).
//!
//! Bit rates as a Galaxy phone uses them:
//!
//! | Mode                | Best | Busier link | Frames per packet |
//! |---------------------|------|-------------|-------------------|
//! | 44.1 / 48 kHz, HiFi | 192  | 128, 88     | 1                 |
//! | the same, limited   | 128  | 88          | 1                 |
//! | UHQ 96 kHz          | 584  | 291, 152    | 1, 2, 2           |
//!
//! "Limited" is a sink without the unlimited-bit-rate flag in its codec
//! information ([`SscPeer::unlimited`]). The phone picks the step
//! from how busy its link is; here ABR does that from the send queue, and
//! without ABR the stream stays at the best step whose packet fits the
//! media payload. Not verified with Galaxy Buds: only with the decoder that
//! comes with the encoder.
//!
//! This crate is SSC's encoder and its negotiation, on top of codec-api and
//! ssc-sys. The negotiation is always built, so crate codec reads an SSC offer
//! even without the encoder. The encoder comes with the feature `encoder`,
//! which codec's feature `ssc` turns on. No other codec and no unsafe code may
//! be added here (the unsafe code is in ssc-sys).

#![forbid(unsafe_code)]

pub mod a2dp;
mod descriptor;
pub use descriptor::{SSC, SscCodec, SscPeer};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::SscPacketRules;
