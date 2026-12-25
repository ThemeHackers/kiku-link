//! How AAC reads a device's codec information and builds its
//! configuration (the negotiation half of its descriptor,
//! [`crate::AacCodec`])
//!
//! AAC codec information (A2DP 4.5.2, 6 bytes) is laid out and parsed by
//! a2dp-caps ([`AacCapabilities`]); shorter, the capabilities are not
//! known, and every setting BlueCaster has is taken as listed.

use a2dp_caps::caps::{
    AAC_CH_1, AAC_CH_2, AAC_FREQ_44100, AAC_FREQ_48000, AAC_OBJ_MPEG2_LC, AAC_OBJ_MPEG4_LC, AacCapabilities,
    AacObjectType, CODEC_TYPE_AAC, ConfigError, ConfigRequest, LocalEndpoint,
};
use codec_api::{CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

/// The largest AAC bit rate configured (the High quality's)
pub const AAC_MAX_BITRATE: u32 = 256_000;

/// MPEG-2 and MPEG-4 AAC-LC, 44.1+48k (byte 1 0x01, byte 2 0x80), 1 or 2
/// channels, 256 kbps; configured 44.1k stereo
pub(crate) fn local_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::Aac,
        codec_type: CODEC_TYPE_AAC,
        caps: vec![0xC0, 0x01, 0x8C, 0x03, 0xE8, 0x00],
        config: vec![0x80, 0x01, 0x04, 0x03, 0xE8, 0x00],
    }
}

/// The A2DP sink tool's endpoint: MPEG-2 and MPEG-4 AAC-LC; 8 to 48 kHz
/// (byte 1 0xFF, byte 2 0x80), mono or stereo (0x0C), VBR, 320 kbps
pub(crate) fn sink_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::Aac,
        codec_type: CODEC_TYPE_AAC,
        caps: vec![0xC0, 0xFF, 0x8C, 0x84, 0xE2, 0x00],
        config: Vec::new(),
    }
}

/// The stream a source configured on the sink endpoint
pub(crate) fn sink_format(info: &[u8]) -> SinkFormat {
    let c = AacCapabilities::from_info(info).unwrap_or_default();
    let rate = if let [rate] = c.sample_rates()[..] { rate } else { 0 };
    let channels = match c.channels {
        AAC_CH_1 => 1,
        AAC_CH_2 => 2,
        0x02 => 6,
        0x01 => 8,
        _ => 0,
    };
    SinkFormat::of_channels(rate, channels)
}

/// The capabilities of an offer, when it reported them
pub fn caps(offer: &Offer) -> Option<AacCapabilities> {
    AacCapabilities::from_info(&offer.info)
}

/// AAC-LC (MPEG-2 or MPEG-4) at 44.1 or 48 kHz, mono or stereo: what the
/// encoder makes
pub fn usable(caps: &AacCapabilities) -> bool {
    caps.object_types & (AAC_OBJ_MPEG2_LC | AAC_OBJ_MPEG4_LC) != 0
        && caps.sampling_frequency & (AAC_FREQ_44100 | AAC_FREQ_48000) != 0
        && caps.channels & (AAC_CH_1 | AAC_CH_2) != 0
}

/// An offer the encoder can stream to: usable capabilities, or none known
pub(crate) fn usable_offer(offer: &Offer) -> bool {
    caps(offer).is_none_or(|c| usable(&c))
}

/// With several AAC SEPs the first usable one stays, else the last; one
/// whose capabilities are not known replaces any
pub(crate) fn prefer(held: &Offer, new: &Offer) -> bool {
    let (Some(held_caps), Some(_)) = (caps(held), caps(new)) else { return true };
    if usable(&held_caps) {
        tracing::debug!(
            target: LOG_TARGET,
            "caps: AAC SEID {} skipped, keeping usable SEID {}",
            new.seid,
            held.seid
        );
        return false;
    }
    true
}

pub(crate) fn log_taken(offer: &Offer) {
    if let Some(c) = caps(offer) {
        tracing::debug!(target: LOG_TARGET, "caps: AAC from SEID {}: {c:?}, usable {}", offer.seid, usable(&c));
    }
}

/// The largest bit rate of the configuration: the sink's when it gives one
/// below [`AAC_MAX_BITRATE`] (as PipeWire's select_config)
pub fn max_bitrate(offer: &Offer) -> u32 {
    match caps(offer).map_or(0, |c| c.bit_rate) {
        0 => AAC_MAX_BITRATE,
        b => b.min(AAC_MAX_BITRATE),
    }
}

/// The sink lists variable bit rate AAC
pub fn vbr(offer: &Offer) -> bool {
    caps(offer).is_some_and(|c| c.vbr)
}

/// The rates it lists and its bit rate field as it is
pub(crate) fn listed(offer: &Offer) -> Listed {
    let caps = caps(offer);
    Listed {
        rates: caps.map(|c| c.sample_rates()).unwrap_or_default(),
        depths: Vec::new(),
        max_bitrate: caps.map_or(0, |c| c.bit_rate),
    }
}

/// 44.1 and 48 kHz, no largest bit rate, VBR (capabilities not known: as
/// they are)
pub(crate) fn widen(offer: &mut Offer) {
    if let [_, b1, b2, b3, b4, b5, ..] = offer.info.as_mut_slice() {
        // 44.1 kHz is byte 1 bit 0, 48 kHz byte 2 bit 7; VBR byte 3 bit 7,
        // the bit rate the rest of bytes 3..5
        *b1 |= (AAC_FREQ_44100 >> 4) as u8;
        *b2 |= ((AAC_FREQ_48000 & 0x0F) as u8) << 4;
        *b3 = 0x80;
        *b4 = 0;
        *b5 = 0;
    }
}

/// Capture rate: 44.1 or 48 kHz as the sink lists them, preferring 44.1k
/// for `wanted` 44.1k, else 48k
pub(crate) fn pick_rate(offer: &Offer, wanted: u32) -> u32 {
    let caps = caps(offer);
    let freqs = caps.map_or(AAC_FREQ_44100 | AAC_FREQ_48000, |c| c.sampling_frequency);
    let has441 = freqs & AAC_FREQ_44100 != 0;
    let has48 = freqs & AAC_FREQ_48000 != 0;
    let rate = if (wanted == 44100 && has441) || !has48 { 44100 } else { 48000 };
    tracing::debug!(
        target: LOG_TARGET,
        "caps: AAC rate {wanted} -> {rate} (frequencies 0x{freqs:x}, caps known {})",
        caps.is_some()
    );
    rate
}

/// AAC-LC at one rate, constant bit rate up to the largest, variable when
/// asked for and listed
pub(crate) fn configure(offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let caps = caps(offer);
    let freq = match setup.sample_rate {
        44100 => AAC_FREQ_44100,
        48000 => AAC_FREQ_48000,
        _ => 0,
    };
    if freq == 0 || caps.is_some_and(|c| c.sampling_frequency & freq == 0) {
        return Err(ConfigError::SampleRate(CodecKind::Aac, setup.sample_rate));
    }
    // MPEG-2 AAC-LC (mandatory for sinks) unless the sink lists MPEG-4
    // AAC-LC only; the bit stream is the same
    let object_type = match caps {
        Some(c) if c.object_types & AAC_OBJ_MPEG2_LC == 0 => AacObjectType::Mpeg4Lc,
        _ => AacObjectType::Mpeg2Lc,
    };
    Ok(ConfigRequest::Aac {
        object_type,
        sampling_frequency: setup.sample_rate,
        channels: setup.channels as u8,
        bit_rate: if a2dp_caps::dev::overrides().aac_config_bitrate0 { 0 } else { max_bitrate(offer) },
        vbr: setup.asks.vbr && vbr(offer),
    })
}
