//! Codec information (A2DP "Media Codec Specific Information Elements")
//! and the types of the negotiation: the codec IDs and types, SBC's and
//! AAC's capability layouts, the local endpoint, the configuration sent with
//! SET_CONFIGURATION and why a codec is not used. What a device offers
//! (`RemoteCaps`) and the codec choice are in crate codec (`codec::caps`),
//! which re-exports this module.
//!
//! Vendor codec information here is what BTstack calls the media codec
//! information: vendor ID (4 bytes LE), codec ID (2 bytes LE), then the
//! codec-specific bytes. The values follow v1 (btstack_transport.cpp), which
//! follows Android and PipeWire.

use crate::CodecKind;
use crate::sbc::{Allocation, ChannelMode};

pub const LDAC_VENDOR_ID: u32 = 0x0000_012D; // Sony
pub const LDAC_CODEC_ID: u16 = 0x00AA;
pub const APTXHD_VENDOR_ID: u32 = 0x0000_00D7; // Qualcomm
pub const APTXHD_CODEC_ID: u16 = 0x0024;
pub const APTXLL_VENDOR_ID: u32 = 0x0000_000A; // CSR
pub const APTXLL_VENDOR_ID2: u32 = 0x0000_00D7; // some sinks list aptX LL under Qualcomm
pub const APTXLL_CODEC_ID: u16 = 0x0002;
pub const APTX_VENDOR_ID: u32 = 0x0000_004F; // APT
pub const APTX_CODEC_ID: u16 = 0x0001;
/// aptX Adaptive (Qualcomm)
pub const APTXAD_VENDOR_ID: u32 = 0x0000_00D7;
pub const APTXAD_CODEC_ID: u16 = 0x00AD;
pub const LHDCV5_VENDOR_ID: u32 = 0x0000_053A; // Savitech
pub const LHDCV5_CODEC_ID: u16 = 0x4C35;
pub const OPUS_VENDOR_ID: u32 = 0x0000_00E0; // Google
pub const OPUS_CODEC_ID: u16 = 0x0001;
pub const OPUS05_VENDOR_ID: u32 = 0x0000_05F1; // The Linux Foundation (PipeWire)
pub const OPUS05_CODEC_ID: u16 = 0x1005;
pub const SSC_VENDOR_ID: u32 = 0x0000_0075; // Samsung
pub const SSC_CODEC_ID: u16 = 0x0103;
pub const FASTSTREAM_VENDOR_ID: u32 = 0x0000_000A; // CSR
pub const FASTSTREAM_CODEC_ID: u16 = 0x0001;

/// AVDTP media codec types
pub const CODEC_TYPE_SBC: u8 = 0x00;
pub const CODEC_TYPE_AAC: u8 = 0x02;
pub const CODEC_TYPE_VENDOR: u8 = 0xFF;

// SBC codec information (A2DP 4.3.2), as BTstack's SBC capability event
// splits it: sampling frequency 0x08 16k 0x04 32k 0x02 44.1k 0x01 48k;
// channel mode 0x08 mono 0x04 dual 0x02 stereo 0x01 joint stereo; block
// length 0x08 4 .. 0x01 16; subbands 0x02 4 0x01 8; allocation 0x02 SNR
// 0x01 loudness

/// A remote SEP's SBC capabilities (the bitmaps of BTstack's
/// A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CAPABILITY)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SbcCapabilities {
    pub sampling_frequency: u8,
    pub channel_mode: u8,
    pub block_length: u8,
    pub subbands: u8,
    pub allocation_method: u8,
    pub min_bitpool: u8,
    pub max_bitpool: u8,
}

impl SbcCapabilities {
    /// The capabilities in SBC codec information (A2DP 4.3.2, 4 bytes);
    /// None when it is shorter
    pub fn from_info(info: &[u8]) -> Option<SbcCapabilities> {
        let &[b0, b1, min_bitpool, max_bitpool, ..] = info else { return None };
        Some(SbcCapabilities {
            sampling_frequency: b0 >> 4,
            channel_mode: b0 & 0x0F,
            block_length: b1 >> 4,
            subbands: (b1 & 0x0F) >> 2,
            allocation_method: b1 & 0x03,
            min_bitpool,
            max_bitpool,
        })
    }

    /// The capabilities as SBC codec information (4 bytes): what
    /// [`Self::from_info`] reads back. Only the bits each field has are
    /// kept (4 of the frequencies, channel modes and block lengths, 2 of
    /// the subbands and allocations).
    pub fn info(&self) -> Vec<u8> {
        vec![
            (self.sampling_frequency << 4) | (self.channel_mode & 0x0F),
            (self.block_length << 4) | ((self.subbands & 0x03) << 2) | (self.allocation_method & 0x03),
            self.min_bitpool,
            self.max_bitpool,
        ]
    }

    /// Sampling frequencies offered, in Hz
    pub fn sample_rates(&self) -> Vec<u32> {
        offered(self.sampling_frequency.into(), &[(0x08, 16000), (0x04, 32000), (0x02, 44100), (0x01, 48000)])
    }

    pub fn channel_modes(&self) -> Vec<ChannelMode> {
        use ChannelMode::*;
        offered(self.channel_mode.into(), &[(0x08, Mono), (0x04, DualChannel), (0x02, Stereo), (0x01, JointStereo)])
    }

    pub fn block_lengths(&self) -> Vec<u8> {
        offered(self.block_length.into(), &[(0x08, 4), (0x04, 8), (0x02, 12), (0x01, 16)])
    }

    pub fn subband_counts(&self) -> Vec<u8> {
        offered(self.subbands.into(), &[(0x02, 4), (0x01, 8)])
    }

    pub fn allocations(&self) -> Vec<Allocation> {
        offered(self.allocation_method.into(), &[(0x02, Allocation::Snr), (0x01, Allocation::Loudness)])
    }
}

/// The values whose bit is set in `bits`, in the order of `table`
fn offered<T: Copy>(bits: u16, table: &[(u16, T)]) -> Vec<T> {
    table.iter().filter(|(bit, _)| bits & bit != 0).map(|&(_, v)| v).collect()
}

// AAC codec information (A2DP 4.5.2), as BTstack's AAC capability event
// splits it: object types (byte 0 >> 1) 0x40 MPEG-2 AAC-LC 0x20 MPEG-4
// AAC-LC; sampling frequencies (12 bits) 0x010 44.1k 0x008 48k; channels
// 0x08 one 0x04 two; the largest bit rate (0 = not given)
pub const AAC_OBJ_MPEG2_LC: u8 = 0x40;
pub const AAC_OBJ_MPEG4_LC: u8 = 0x20;
pub const AAC_FREQ_44100: u16 = 0x010;
pub const AAC_FREQ_48000: u16 = 0x008;
pub const AAC_CH_1: u8 = 0x08;
pub const AAC_CH_2: u8 = 0x04;

/// A remote SEP's AAC capabilities (the fields of BTstack's
/// A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CAPABILITY)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AacCapabilities {
    pub object_types: u8,
    pub sampling_frequency: u16,
    pub channels: u8,
    pub bit_rate: u32,
    pub vbr: bool,
}

impl AacCapabilities {
    /// The capabilities in AAC codec information (A2DP 4.5.2, 6 bytes);
    /// None when it is shorter. DRC (byte 0 bit 0) is not kept.
    pub fn from_info(info: &[u8]) -> Option<AacCapabilities> {
        let &[b0, b1, b2, b3, b4, b5, ..] = info else { return None };
        Some(AacCapabilities {
            object_types: b0 >> 1,
            sampling_frequency: (u16::from(b1) << 4) | u16::from(b2 >> 4),
            channels: b2 & 0x0F,
            bit_rate: (u32::from(b3 & 0x7F) << 16) | (u32::from(b4) << 8) | u32::from(b5),
            vbr: b3 & 0x80 != 0,
        })
    }

    /// The capabilities as AAC codec information (6 bytes, DRC off): what
    /// [`Self::from_info`] reads back. Only the bits each field has are
    /// kept (7 of the object types, 12 of the frequencies, 4 of the
    /// channels, 23 of the bit rate).
    pub fn info(&self) -> Vec<u8> {
        let rate = self.bit_rate & 0x7F_FFFF;
        vec![
            self.object_types << 1,
            (self.sampling_frequency >> 4) as u8,
            (((self.sampling_frequency & 0x0F) as u8) << 4) | (self.channels & 0x0F),
            (u8::from(self.vbr) << 7) | (rate >> 16) as u8,
            (rate >> 8) as u8,
            rate as u8,
        ]
    }

    /// Object types offered, by name
    pub fn object_type_names(&self) -> Vec<&'static str> {
        offered(
            self.object_types.into(),
            &[
                (0x40, "MPEG-2 AAC-LC"),
                (0x20, "MPEG-4 AAC-LC"),
                (0x10, "MPEG-4 AAC-LTP"),
                (0x08, "MPEG-4 AAC scalable"),
                (0x04, "MPEG-4 HE-AAC"),
                (0x02, "MPEG-4 HE-AAC v2"),
                (0x01, "MPEG-4 AAC-ELD v2"),
            ],
        )
    }

    /// Sampling frequencies offered, in Hz
    pub fn sample_rates(&self) -> Vec<u32> {
        offered(
            self.sampling_frequency,
            &[
                (0x800, 8000),
                (0x400, 11025),
                (0x200, 12000),
                (0x100, 16000),
                (0x080, 22050),
                (0x040, 24000),
                (0x020, 32000),
                (0x010, 44100),
                (0x008, 48000),
                (0x004, 64000),
                (0x002, 88200),
                (0x001, 96000),
            ],
        )
    }

    pub fn channel_counts(&self) -> Vec<u8> {
        offered(self.channels.into(), &[(AAC_CH_1.into(), 1), (AAC_CH_2.into(), 2)])
    }
}

impl AacObjectType {
    pub fn name(self) -> &'static str {
        match self {
            AacObjectType::Mpeg2Lc => "MPEG-2 AAC-LC",
            AacObjectType::Mpeg4Lc => "MPEG-4 AAC-LC",
        }
    }
}

/// AAC object type of a configuration
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AacObjectType {
    Mpeg2Lc,
    Mpeg4Lc,
}

/// The local SEP a codec streams from: SBC XQ shares SBC's (it offers all
/// channel modes and a bitpool up to 53)
pub fn endpoint_kind(kind: CodecKind) -> CodecKind {
    kind.shares_endpoint_of()
}

/// Vendor codec information's header: the vendor ID and codec ID, little
/// endian
pub fn vendor_header(vendor_id: u32, codec_id: u16) -> Vec<u8> {
    let mut v = vendor_id.to_le_bytes().to_vec();
    v.extend_from_slice(&codec_id.to_le_bytes());
    v
}

/// The vendor ID and codec ID of vendor codec information; None when it is
/// shorter than its header
pub fn read_vendor(info: &[u8]) -> Option<(u32, u16)> {
    if info.len() < 6 {
        return None;
    }
    Some((u32::from_le_bytes([info[0], info[1], info[2], info[3]]), u16::from_le_bytes([info[4], info[5]])))
}

/// A local stream endpoint: what we register with BTstack
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEndpoint {
    pub kind: CodecKind,
    /// AVDTP media codec type ([`CODEC_TYPE_SBC`], ...)
    pub codec_type: u8,
    /// Capabilities we offer
    pub caps: Vec<u8>,
    /// Default configuration (BTstack's initial value; the real one goes
    /// with SET_CONFIGURATION)
    pub config: Vec<u8>,
}

/// The codecs the A2DP sink tool decodes (developer mode): one sink
/// endpoint each. SBC also takes SBC XQ. Not aptX Adaptive: there is no
/// decoder for it.
pub const SINK_CODECS: [CodecKind; 11] = [
    CodecKind::Sbc,
    CodecKind::Aac,
    CodecKind::Aptx,
    CodecKind::AptxHd,
    CodecKind::AptxLl,
    CodecKind::FastStream,
    CodecKind::Opus,
    CodecKind::Opus05,
    CodecKind::Ssc,
    CodecKind::Ldac,
    CodecKind::LhdcV5,
];

/// The codecs the A2DP sink tool offers unless chosen otherwise: all of
/// [`SINK_CODECS`] but Google's Opus. A Pixel 6 switched between Opus and
/// aptX HD at every start of playback for minutes, and nothing played.
pub fn sink_default_codecs() -> Vec<CodecKind> {
    SINK_CODECS.into_iter().filter(|&k| k != CodecKind::Opus).collect()
}

/// The sink tool's codecs from codec keys ([`CodecKind::key`]): those of
/// [`SINK_CODECS`] named, in that list's order, and SBC always (A2DP's
/// mandatory codec). Err: a key that is not one of [`SINK_CODECS`].
pub fn sink_codecs_from_keys<S: AsRef<str>>(keys: &[S]) -> Result<Vec<CodecKind>, String> {
    let mut named = Vec::new();
    for key in keys {
        let key = key.as_ref().trim();
        if key.is_empty() {
            continue;
        }
        match CodecKind::from_key(key).filter(|k| SINK_CODECS.contains(k)) {
            Some(k) => named.push(k),
            None => return Err(key.to_string()),
        }
    }
    Ok(sink_codecs(&named))
}

/// `chosen` as the sink tool offers it: in [`SINK_CODECS`]'s order, without
/// repeats or codecs it does not decode, SBC always
pub fn sink_codecs(chosen: &[CodecKind]) -> Vec<CodecKind> {
    SINK_CODECS.into_iter().filter(|k| *k == CodecKind::Sbc || chosen.contains(k)).collect()
}

/// A codec the remote offers on one of its SEPs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RemoteSep {
    pub seid: u8,
}

/// How a vendor codec capability was taken, for the log
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorCapability {
    Taken(CodecKind),
    /// Known codec, but not usable (e.g. mono-only aptX, an LHDC version we
    /// do not encode)
    Ignored(CodecKind, &'static str),
    /// aptX Adaptive, which this build does not encode
    AptxAdaptive,
    Unknown {
        vendor_id: u32,
        codec_id: u16,
    },
    TooShort,
}

/// Of `listed` (lowest first), the rate nearest the PC's `source` rate:
/// `source` itself, else one of its family (44.1 kHz multiples or not: no
/// fractional resampling), the highest below it, else the lowest above it;
/// else from the other family the lowest above it (nothing lost), else the
/// highest below it. `source` when none is listed (the encoder's own picker
/// decides)
pub fn nearest_rate(listed: &[u32], source: u32) -> u32 {
    let family = |r: u32| r.is_multiple_of(11025);
    let (same, other): (Vec<u32>, Vec<u32>) = listed.iter().partition(|&&r| family(r) == family(source));
    let below = |rates: &[u32]| rates.iter().rev().find(|&&r| r <= source).copied();
    let above = |rates: &[u32]| rates.iter().find(|&&r| r >= source).copied();
    below(&same).or_else(|| above(&same)).or_else(|| above(&other)).or_else(|| below(&other)).unwrap_or(source)
}

/// aptX Adaptive: where the configured rate and source type are (after the
/// vendor header), and the source type of a host encoder
const APTXAD_RATE: usize = 6;
const APTXAD_SOURCE_TYPE_HOST: u8 = 0x02;

/// The optional features a profile asks of a configuration, each taken only
/// where the sink lists it
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Asks {
    /// AAC's variable bit rate
    pub vbr: bool,
    /// LHDC V5's low latency (P9[6]); the encoder then runs every 10 ms
    pub lhdcv5_low_latency: bool,
    /// aptX Adaptive source-timed: without the host source type, for sinks
    /// that drop a host-timed stream (the Bose QC Ultra)
    pub aptxad_source_timed: bool,
}

/// SET_CONFIGURATION of a stream
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Configuration {
    pub kind: CodecKind,
    pub remote_seid: u8,
    pub request: ConfigRequest,
}

impl Configuration {
    /// aptX Adaptive configured source-timed (no host source type,
    /// [`Asks::aptxad_source_timed`])
    pub fn aptxad_source_timed(&self) -> bool {
        match &self.request {
            ConfigRequest::Vendor(info) if self.kind == CodecKind::AptxAdaptive => {
                info.get(APTXAD_RATE).is_some_and(|r| r & APTXAD_SOURCE_TYPE_HOST == 0)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigRequest {
    /// By default 16 blocks, 8 subbands, loudness; SBC joint stereo, SBC XQ
    /// dual channel (both mono for one channel)
    Sbc {
        sampling_frequency: u16,
        channel_mode: ChannelMode,
        blocks: u8,
        subbands: u8,
        allocation: Allocation,
        min_bitpool: u8,
        max_bitpool: u8,
    },
    /// AAC-LC, constant bit rate up to `bit_rate` (variable when `vbr`)
    Aac { object_type: AacObjectType, sampling_frequency: u32, channels: u8, bit_rate: u32, vbr: bool },
    /// Vendor codec information
    Vendor(Vec<u8>),
}

impl ConfigRequest {
    /// The AVDTP media codec type and codec information sent with
    /// SET_CONFIGURATION. SBC and AAC are laid out as A2DP 4.3.2 and 4.5.2
    /// say, bit for bit as BTstack stores them: a value outside a field's
    /// choices (an SBC or AAC rate, an AAC channel count) leaves its bits
    /// clear, which BTstack refuses.
    pub fn codec_info(&self) -> (u8, Vec<u8>) {
        match self {
            ConfigRequest::Sbc {
                sampling_frequency,
                channel_mode,
                blocks,
                subbands,
                allocation,
                min_bitpool,
                max_bitpool,
            } => {
                let freq: u8 = match sampling_frequency {
                    16000 => 0x08,
                    32000 => 0x04,
                    44100 => 0x02,
                    48000 => 0x01,
                    _ => 0,
                };
                let mode: u8 = match channel_mode {
                    ChannelMode::Mono => 0x08,
                    ChannelMode::DualChannel => 0x04,
                    ChannelMode::Stereo => 0x02,
                    ChannelMode::JointStereo => 0x01,
                };
                let blocks: u8 = match blocks {
                    4 => 0x08,
                    8 => 0x04,
                    12 => 0x02,
                    _ => 0x01,
                };
                let subbands: u8 = if *subbands == 4 { 0x02 } else { 0x01 };
                let allocation: u8 = match allocation {
                    Allocation::Loudness => 0x01,
                    Allocation::Snr => 0x02,
                };
                (
                    CODEC_TYPE_SBC,
                    vec![(freq << 4) | mode, (blocks << 4) | (subbands << 2) | allocation, *min_bitpool, *max_bitpool],
                )
            }
            ConfigRequest::Aac { object_type, sampling_frequency, channels, bit_rate, vbr } => {
                let object: u8 = match object_type {
                    AacObjectType::Mpeg2Lc => 0x80,
                    AacObjectType::Mpeg4Lc => 0x40,
                };
                // BTstack takes the rate as 16 bits
                let freq: u16 = match *sampling_frequency as u16 {
                    8000 => 0x800,
                    11025 => 0x400,
                    12000 => 0x200,
                    16000 => 0x100,
                    22050 => 0x080,
                    24000 => 0x040,
                    32000 => 0x020,
                    44100 => 0x010,
                    48000 => 0x008,
                    64000 => 0x004,
                    _ => 0,
                };
                let channels: u8 = match channels {
                    1 => 0x08,
                    2 => 0x04,
                    6 => 0x02,
                    8 => 0x01,
                    _ => 0,
                };
                let rate = bit_rate & 0x7F_FFFF;
                (
                    CODEC_TYPE_AAC,
                    vec![
                        object,
                        (freq >> 4) as u8,
                        (((freq & 0x0F) as u8) << 4) | channels,
                        (u8::from(*vbr) << 7) | (rate >> 16) as u8,
                        (rate >> 8) as u8,
                        rate as u8,
                    ],
                )
            }
            ConfigRequest::Vendor(info) => (CODEC_TYPE_VENDOR, info.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("the device does not offer {0}")]
    NotOffered(CodecKind),
    #[error("{0} does not support {1} Hz here")]
    SampleRate(CodecKind, u32),
    #[error("{0} does not support {1}-bit here")]
    BitDepth(CodecKind, u8),
    #[error("{0} does not support {1} channel(s) here")]
    Channels(CodecKind, u8),
}

/// Why the codec of a profile is not used
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// The codec may be on a SEP another device streams to (multipoint):
    /// BTstack does not query SEPs in use
    SepInUse {
        in_use: u8,
        total: u8,
    },
    /// The sink offers only aptX Adaptive, which has no open encoder
    AdaptiveOnly,
    NotSupported,
    /// A codec of developer mode ([`CodecKind::developer_only`]) while it
    /// is off
    DeveloperMode,
}

/// The codec to stream with
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub kind: CodecKind,
    /// The requested codec was replaced by `kind` (codec fallback)
    pub replaced: Option<(CodecKind, Unavailable)>,
}
