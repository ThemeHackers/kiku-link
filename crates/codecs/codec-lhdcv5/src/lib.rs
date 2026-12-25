//! LHDC V5: Savitech's high-resolution Bluetooth codec (44.1 / 48 / 96 /
//! 192 kHz, 16 or 24-bit stereo, 5 ms frames, 64 to 1000 kbps over A2DP),
//! encoded by a portable C port of the encoder Android ships (crate
//! `lhdcv5-sys`; the port and the AOSP original are Apache-2.0; LHDC itself
//! is Savitech's, whose licensing terms for products advertising LHDC are
//! separate from the code licence).
//!
//! The encoder takes one 5 ms frame of interleaved stereo PCM per call
//! (packed s16le or s24le: mono is duplicated, 24-bit input is repacked
//! from the top of the int32 container) and returns a complete packet of
//! one or more frames, each with its own 2-byte frame header, every few
//! calls. Parameters follow Android's a2dp_vendor_lhdcv5_encoder.cc as v1
//! did: 20 ms encode interval, packets sized for the MTU minus the 2-byte
//! media payload header, the sink's bit rate limits applied after init, and
//! the ABR stages of lhdcv5BT_enc.c ([`LhdcV5Encoder::abr_adjust`]; the
//! climb back up is faster than Android's).
//!
//! This crate is LHDC V5's encoder and its negotiation, on top of codec-api and
//! lhdcv5-sys. The negotiation is always built, so crate codec reads an LHDC V5
//! offer even without the encoder. The encoder comes with the feature
//! `encoder`, which codec's feature `lhdcv5` turns on. No other codec and no
//! unsafe code may be added here (the unsafe code is in lhdcv5-sys).

#![forbid(unsafe_code)]

pub mod a2dp;
mod descriptor;
pub use descriptor::{LHDCV5, LhdcV5Codec, LhdcV5Peer};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::LhdcV5PacketRules;
