//! Opus: Android's A2DP Opus vendor codec (vendor 0x000000E0 Google, codec
//! 0x0001; AOSP system/stack/a2dp/a2dp_vendor_opus*.cc, Android 13+),
//! encoded by libopus (crate `opus-sys`, BSD-3-Clause).
//!
//! The stream is 48 kHz, mono or stereo, in 10 or 20 ms frames (20 ms is
//! Android's default and the only duration it has a bit rate for). Each
//! media packet carries one Opus packet of one frame behind a 1-byte media
//! payload header with the frame count in its low 4 bits
//! (A2DP_BuildMediaPayloadHeaderOpus; PipeWire's decoder rejects any other
//! count), with an RTP header in front.
//!
//! Encoder setup as AOSP a2dp_vendor_opus_encoder.cc, with libopus' default
//! constrained VBR (Android never changes it), except for the application:
//! Android asks for OPUS_APPLICATION_AUDIO, BlueCaster for
//! OPUS_APPLICATION_RESTRICTED_LOWDELAY. At these bit rates both encode
//! music with CELT alone, so the stream is the same kind and any decoder
//! plays it; the low-delay application only leaves out the 4 ms the encoder
//! holds audio back to line up with its speech coder (lookahead 2.5 ms
//! instead of 6.5 ms). Android
//! asks for 256 kbps stereo / 128 kbps mono (A2DP_VendorGetBitRateOpus);
//! PipeWire (a2dp-codec-opus-g.c) uses the same 128 kbps per channel. Here
//! that is Quality::High, with Standard 192 / Mobile 128 kbps (stereo; half
//! for mono), as for AAC. The bit rate is capped so a frame fits the media
//! payload, and every packet is encoded with that payload as its limit, so
//! a VBR peak never exceeds the MTU. Complexity 10 (libopus' default, as
//! PipeWire; Android uses 5 to save phone CPU).
//!
//! PipeWire's own "Opus 05" (vendor 0x000005F1, codec 0x1005; PipeWire
//! a2dp-codec-opus.c, `opus_05`) streams the same way for stereo music: an
//! Opus multistream packet of one stream (one coupled stream for stereo,
//! which is a plain Opus packet) per media packet, behind the same 1-byte
//! header (PipeWire's rtp_payload: frame count 1, no fragmentation, which
//! its decoder takes as is), with an RTP header. PipeWire's encoder uses
//! OPUS_APPLICATION_AUDIO and libopus' default constrained VBR too, from 96
//! to 320 kbps; here the quality levels are Android Opus' and the target
//! is also capped at the bit rate configured (the sink's limit, units of
//! 1024 bps). PipeWire adapts the bit rate to the send queue; BlueCaster does
//! not (no ABR).
//!
//! This crate is the Opus and Opus 05 encoders and their negotiation, on top of
//! codec-api and opus-sys. The negotiation is always built, so crate codec
//! reads their offers even without the encoder. The encoder comes with the
//! feature `encoder`, which codec's feature `opus` turns on. No other codec and
//! no unsafe code may be added here (the unsafe code is in opus-sys).

#![forbid(unsafe_code)]

pub mod a2dp;
mod descriptor;
pub use descriptor::{OPUS, OPUS05, OpusFamily, OpusPeer};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::OpusPacketRules;
