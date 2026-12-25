//! LDAC: Sony's high-resolution Bluetooth codec (44.1 / 48 / 88.2 / 96 kHz,
//! 16 or 24-bit, 330 / 660 / 990 kbps), encoded by libldac from AOSP
//! (Apache-2.0, crate `ldac-sys`) with its adaptive bit rate module.
//!
//! libldac takes 128 PCM frames per call at every sample rate but encodes
//! 128-sample frames at 44.1 / 48 kHz and 256-sample frames at 88.2 /
//! 96 kHz, and it holds frames back until a packet's worth is ready: most
//! [`Encoder::encode`] calls return nothing, and the RTP timestamp has to
//! advance by the frames actually emitted ([`Encoder::pcm_frames_per_codec_frame`]),
//! not by the calls. libldac sizes its packets for a 2-DH5 baseband packet
//! (at most 661 bytes of frames) whatever the MTU, and it wants the
//! transport (L2CAP) MTU, of at least 679 bytes.
//!
//! This crate is LDAC's encoder and its negotiation, on top of codec-api and
//! ldac-sys. The negotiation is always built, so crate codec reads an LDAC
//! offer even without the encoder. The encoder comes with the feature
//! `encoder`, which codec's feature `ldac` turns on. No other codec and no
//! unsafe code may be added here (the unsafe code is in ldac-sys).

#![forbid(unsafe_code)]

mod a2dp;
mod descriptor;
pub use descriptor::{LDAC, LdacCodec};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::LdacPacketRules;
