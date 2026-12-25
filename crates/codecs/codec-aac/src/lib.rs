//! AAC encoder (Fraunhofer FDK AAC).
//!
//! A2DP's AAC is MPEG-2/4 AAC-LC; each media packet carries one access unit
//! as a LATM AudioMuxElement with the StreamMuxConfig in band
//! (muxConfigPresent = 1, no LOAS sync layer) and no media payload header,
//! as Android and PipeWire send it. The encoder is fdk-aac, under the
//! Fraunhofer FDK AAC licence (free redistribution with the licence text, but
//! no patent licence: AAC is patent-encumbered and licensing it is the
//! distributor's matter); it is built in the separate `fdkaac-sys` crate
//! (THIRD_PARTY_LICENSES.md §3).
//!
//! This crate is AAC's encoder and its negotiation, on top of codec-api and
//! fdkaac-sys. The negotiation is always built, so crate codec reads an AAC
//! offer even without the encoder. The encoder comes with the feature
//! `encoder`, which codec's feature `aac` turns on. No other codec and no
//! unsafe code may be added here (the unsafe code is in fdkaac-sys).

#![forbid(unsafe_code)]

pub mod a2dp;
mod descriptor;
pub use descriptor::{AAC, AacCodec, AacPeer};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::AacPacketRules;
