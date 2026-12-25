//! aptX Adaptive (Qualcomm vendor 0x000000D7, codec 0x00AD), encoded by the
//! pure-Rust encoder of AKS-Logic/aptx-adaptive-linux (crate
//! `aptx-adaptive`, MIT, vendored in `crates/codecs/aptx-adaptive`).
//!
//! The encoder covers the R1 and R2 bitstreams of a host (software) source:
//! high quality (HQ) and low latency (LL), with the reference's per-packet
//! loop, mode tables and bit rate levels (`aptx_adaptive::Stream`). BlueCaster
//! streams 48 kHz stereo, the rate every aptX Adaptive sink takes and the only
//! one an R1 sink is ever streamed at, or 96 kHz in HQ to an R2 sink that
//! lists it when the profile asks for 96 kHz (as upstream's plugin: config 3,
//! the 96 kHz table row; confirmed on real headphones, issue #86). The encoder
//! also has 44.1 kHz for R2 sinks, not used.
//!
//! Framing as upstream's spec (`a2dp-integration.md` §7D, §7F, §7H), which
//! matches a Snapdragon phone's stream: one codec packet per media packet,
//! each 16-bit word byte-swapped, behind a plain 12-byte RTP header and no
//! media payload header. The RTP header is not BTstack's, whose timestamp and
//! SSRC mean something else here: payload type 96, a sequence number +1 per
//! packet, the timestamp = the packet's samples per channel (its high 16 bits,
//! a latency adjustment in ms, 0) and the SSRC = the sink's latency mode
//! (0xA3 HQ, 0xA1 LL). So the encoder writes the whole RTP packet and the
//! packetizer sends it as is (as FastStream, without BTstack's header).
//! A source-timed stream (the profile's choice, `Asks::aptxad_source_timed`:
//! the Bose QC Ultra drops a host-timed one) instead carries a time to play:
//! the timestamp is the piconet clock in µs at which the packet plays, and
//! the SSRC is 0xAE in either mode.
//!
//! Levels (bit rate, packet period) with an R1 sink in HQ: 2 = 318 kbps /
//! 16 ms, 3 = 364 / 14 (the reference's start), 4 = 427 / 12, all 656-byte
//! packets; R2 HQ adds level 5 (427 kbps; 4 is 340). The quality picks the
//! level: High the top one, Standard 3, Mobile 2. Under ABR the level starts
//! there and steps down (to 2) while the send queue backs up and back up (to
//! the start) once it stays empty, as PipeWire's reduce / increase_bitpool
//! drive upstream's plugin. Quality::LowLatency streams LL: 265 kbps / 10 ms
//! / 348-byte packets with an R1 sink (the HQ bitstream on the LL row), 270 /
//! 10 / 348 with an R2 sink, at every level (no ABR). At 96 kHz (R2, HQ):
//! 2 = 255 kbps / 20 ms, 3 = 340 / 15, 4 = 420 / 12, 5 = 646 / 8, all
//! 656-byte packets.
//!
//! aptX is a Qualcomm trademark. The encoder and its numeric tables were
//! reconstructed by its authors from shipped binaries and on-air captures
//! (see the crate's LEGAL.md); the codec may be covered by patents in some
//! jurisdictions (THIRD_PARTY_LICENSES.md).
//!
//! This crate is aptX Adaptive's encoder and its negotiation, on top of
//! codec-api and the vendored crate aptx-adaptive. The negotiation is always
//! built, so crate codec reads an aptX Adaptive offer even without the encoder.
//! The encoder comes with the feature `encoder`, which codec's feature
//! `aptx-adaptive` turns on. No other codec, no C library and no unsafe code
//! may be added here.

#![forbid(unsafe_code)]

pub mod a2dp;
mod descriptor;
pub use descriptor::{APTX_ADAPTIVE, AptxAdaptiveCodec, AptxAdaptivePeer};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::AptxAdaptivePacketRules;
