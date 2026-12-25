//! aptX, aptX HD and aptX Low Latency encoders (libopenaptx 0.2.0).
//!
//! aptX (Qualcomm/APT vendor 0x4F, codec 0x01) is a fixed 4:1 ADPCM codec:
//! every group of 4 stereo samples becomes 4 bytes (aptX, 352.8 / 384 kbps at
//! 44.1 / 48 kHz) or 6 bytes (aptX HD, 24-bit, 529.2 / 576 kbps). aptX Low
//! Latency is the same bitstream as aptX; only the codec configuration and the
//! smaller packets (see [`aptx_ll_max_packet_bytes`]) differ. The encoder is
//! libopenaptx, an open implementation derived from FFmpeg, not Qualcomm code;
//! it is LGPL-2.1-or-later and stays in the separate `openaptx-sys` crate
//! (static library of its own, pinned to 0.2.0: later releases are
//! GPL-3.0-or-later). aptX is a Qualcomm trademark and may be covered by
//! patents in some jurisdictions (THIRD_PARTY_LICENSES.md §2).
//!
//! This crate is the aptX, aptX HD and aptX LL encoders and their negotiation,
//! on top of codec-api and openaptx-sys. The negotiation is always built, so
//! crate codec reads their offers even without the encoder. The encoder comes
//! with the feature `encoder`, which codec's feature `aptx` turns on. No other
//! codec and no unsafe code may be added here (the unsafe code is in
//! openaptx-sys).

#![forbid(unsafe_code)]

pub mod a2dp;
mod descriptor;
pub use descriptor::{APTX, APTX_HD, APTX_LL, AptxFamily};

#[cfg(feature = "encoder")]
mod encoder;
#[cfg(feature = "encoder")]
pub use encoder::*;
#[cfg(feature = "encoder")]
mod packet;
#[cfg(feature = "encoder")]
pub use packet::AptxPacketRules;
