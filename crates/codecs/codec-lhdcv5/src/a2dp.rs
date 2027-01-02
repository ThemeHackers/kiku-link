//! How LHDC V5 reads a device's codec information and builds its
//! configuration (the negotiation half of its descriptor,
//! [`crate::LhdcV5Codec`])

use a2dp_caps::caps::{
    Asks, CODEC_TYPE_VENDOR, ConfigError, ConfigRequest, LHDCV5_CODEC_ID, LHDCV5_VENDOR_ID, LocalEndpoint,
    vendor_header,
};
use codec_api::{Accept, CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

// LHDC V5 (Android a2dp_vendor_lhdcv5_constants.h): 11 bytes
//   P6 rates 0x20 44.1k 0x10 48k 0x04 96k 0x01 192k
//   P7 bit depth 0x04 16 0x02 24, bits 7..4 bit rate limits
//   P8 version bitmap (0x01 V5 ver.1), 0x10 5 ms frames
const LHDCV5_INFO_LEN: usize = 11;
pub const LHDCV5_SR_44100: u8 = 0x20;
pub const LHDCV5_SR_48000: u8 = 0x10;
pub const LHDCV5_SR_96000: u8 = 0x04;
pub const LHDCV5_SR_192000: u8 = 0x01;
const LHDCV5_SR_MASK: u8 = 0x35;
pub const LHDCV5_BITS_16: u8 = 0x04;
pub const LHDCV5_BITS_24: u8 = 0x02;
const LHDCV5_BITS_MASK: u8 = 0x07;
const LHDCV5_BITRATE_LIMITS_MASK: u8 = 0xF0;
const LHDCV5_VERSION_1: u8 = 0x01;
const LHDCV5_VERSION_MASK: u8 = 0x0F;
const LHDCV5_FRAME_5MS: u8 = 0x10;
const LHDCV5_CAPS_P8: u8 = LHDCV5_VERSION_1 | LHDCV5_FRAME_5MS;
/// P9[6] Low Latency (A2DP_LHDCV5_FEATURE_LL)
pub const LHDCV5_FEATURE_LL: u8 = 0x40;

/// LHDC V5 codec information: the vendor header, then `tail`, 11 bytes in
/// all
fn element(tail: &[u8]) -> Vec<u8> {
    let mut info = vendor_header(LHDCV5_VENDOR_ID, LHDCV5_CODEC_ID);
    info.extend_from_slice(tail);
    info.resize(LHDCV5_INFO_LEN, 0);
    info
}

/// Every rate, 16 and 24-bit, V5 ver.1 with 5 ms frames; configured by
/// default 48 kHz 24-bit
pub(crate) fn local_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::LhdcV5,
        codec_type: CODEC_TYPE_VENDOR,
        caps: element(&[LHDCV5_SR_MASK, LHDCV5_BITS_16 | LHDCV5_BITS_24, LHDCV5_CAPS_P8]),
        config: element(&[LHDCV5_SR_48000, LHDCV5_BITS_24, LHDCV5_CAPS_P8]),
    }
}

/// The A2DP sink tool's endpoint: every rate, 16 and 24-bit stereo, 5 ms
/// frames. The source sets the configuration, so `config` is empty.
pub(crate) fn sink_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::LhdcV5,
        codec_type: CODEC_TYPE_VENDOR,
        caps: element(&[LHDCV5_SR_MASK, LHDCV5_BITS_16 | LHDCV5_BITS_24, LHDCV5_CAPS_P8]),
        config: Vec::new(),
    }
}

/// The stream a source configured on the sink endpoint: byte 6 one rate
/// bit, byte 7 the bit depth (16 or 24-bit), byte 8 V5 ver.1 and 5 ms
/// frames. LHDC V5's A2DP channel mode is always stereo.
pub(crate) fn sink_format(info: &[u8]) -> Result<SinkFormat, String> {
    if info.len() < LHDCV5_INFO_LEN {
        return Err("codec information too short".into());
    }
    let rate = match info[6] & LHDCV5_SR_MASK {
        LHDCV5_SR_44100 => 44100,
        LHDCV5_SR_48000 => 48000,
        LHDCV5_SR_96000 => 96000,
        LHDCV5_SR_192000 => 192000,
        _ => return Err("no sample rate".into()),
    };
    let bits = match info[7] & LHDCV5_BITS_MASK {
        LHDCV5_BITS_16 => 16,
        LHDCV5_BITS_24 => 24,
        _ => return Err("no 16 or 24-bit depth".into()),
    };
    if info[8] & LHDCV5_VERSION_MASK & LHDCV5_VERSION_1 == 0 || info[8] & LHDCV5_FRAME_5MS == 0 {
        return Err("not LHDC V5 with 5 ms frames".into());
    }
    Ok(SinkFormat { rate, channels: 2, bits, detail: format!(", {bits}-bit") })
}

/// V5 ver.1 with 5 ms frames, a rate and a bit depth BlueCaster encodes,
/// and the encoder built in
pub(crate) fn accept(offer: &Offer) -> Accept {
    let info = &offer.info;
    let usable = info.len() >= LHDCV5_INFO_LEN
        && info[6] & LHDCV5_SR_MASK != 0
        && info[7] & (LHDCV5_BITS_16 | LHDCV5_BITS_24) != 0
        && info[8] & LHDCV5_VERSION_MASK & LHDCV5_VERSION_1 != 0
        && info[8] & LHDCV5_FRAME_5MS != 0;
    if !usable || !CodecKind::LhdcV5.available() {
        return Accept::Ignored("version / frame length / rates");
    }
    Accept::Taken
}

/// The rates the sink lists (P6)
pub fn rates(offer: &Offer) -> u8 {
    offer.byte(6) & LHDCV5_SR_MASK
}

/// The sink lists 24-bit
pub fn lists_24bit(offer: &Offer) -> bool {
    offer.byte(7) & LHDCV5_BITS_24 != 0
}

/// The sink's bit rate limits (P7 bits 7..4)
pub fn bitrate_limits(offer: &Offer) -> u8 {
    offer.byte(7) & LHDCV5_BITRATE_LIMITS_MASK
}

/// The sink lists low latency (P9[6])
pub fn lists_low_latency(offer: &Offer) -> bool {
    offer.byte(9) & LHDCV5_FEATURE_LL != 0
}

/// Low latency goes into the configuration: asked for and listed by the
/// sink
pub fn low_latency(offer: &Offer, asks: Asks) -> bool {
    asks.lhdcv5_low_latency && lists_low_latency(offer)
}

/// The rates, the bit depths and the largest bit rate (400 / 500 / 900
/// kbps) the sink lists
pub(crate) fn listed(offer: &Offer) -> Listed {
    let rates = rates(offer);
    let mut listed: Vec<u32> =
        [(LHDCV5_SR_44100, 44100), (LHDCV5_SR_48000, 48000), (LHDCV5_SR_96000, 96000), (LHDCV5_SR_192000, 192000)]
            .into_iter()
            .filter(|&(b, _)| rates & b != 0)
            .map(|(_, r)| r)
            .collect();
    listed.sort_unstable();
    let bits = offer.byte(7) & LHDCV5_BITS_MASK;
    Listed {
        rates: listed,
        depths: [(LHDCV5_BITS_16, 16), (LHDCV5_BITS_24, 24)]
            .into_iter()
            .filter(|&(b, _)| bits & b != 0)
            .map(|(_, d)| d)
            .collect(),
        max_bitrate: match bitrate_limits(offer) & 0x30 {
            0x10 => 400_000,
            0x20 => 500_000,
            0x30 => 900_000,
            _ => 0,
        },
    }
}

/// Every rate and bit depth, no largest bit rate
pub(crate) fn widen(offer: &mut Offer) {
    if offer.info.len() >= LHDCV5_INFO_LEN {
        offer.info[6] |= LHDCV5_SR_MASK;
        offer.info[7] = (offer.info[7] | LHDCV5_BITS_16 | LHDCV5_BITS_24) & !0x30;
    }
}

/// Capture rate: 44.1 / 48 / 96 / 192 kHz as the remote lists them,
/// preferring `wanted`. LHDC V5 has no 88.2 kHz: a profile an earlier
/// version saved with it gets Auto's rate, as any rate the sink does not
/// list (issue #86: not 96 kHz behind a "88200 Hz")
pub(crate) fn pick_rate(offer: &Offer, wanted: u32) -> u32 {
    let rates = rates(offer);
    tracing::debug!(target: LOG_TARGET, "caps: LHDC V5 rate for {wanted} Hz from rates 0x{rates:02x}");
    let has = |bit: u8| rates & bit != 0;
    match wanted {
        44100 if has(LHDCV5_SR_44100) => return 44100,
        48000 if has(LHDCV5_SR_48000) => return 48000,
        96000 if has(LHDCV5_SR_96000) => return 96000,
        192000 if has(LHDCV5_SR_192000) => return 192000,
        _ => {}
    }
    for (bit, rate) in
        [(LHDCV5_SR_48000, 48000), (LHDCV5_SR_44100, 44100), (LHDCV5_SR_96000, 96000), (LHDCV5_SR_192000, 192000)]
    {
        if has(bit) {
            return rate;
        }
    }
    wanted
}

/// One rate, one bit depth, the sink's bit rate limits echoed, V5 ver.1,
/// 5 ms frames, no optional features but low latency; stereo only
pub(crate) fn configure(offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let kind = CodecKind::LhdcV5;
    let freq = match setup.sample_rate {
        44100 => LHDCV5_SR_44100,
        48000 => LHDCV5_SR_48000,
        96000 => LHDCV5_SR_96000,
        192000 => LHDCV5_SR_192000,
        _ => 0,
    };
    if freq & rates(offer) == 0 {
        return Err(ConfigError::SampleRate(kind, setup.sample_rate));
    }
    let bits = if setup.bits == 24 { LHDCV5_BITS_24 } else { LHDCV5_BITS_16 };
    if bits & offer.byte(7) & LHDCV5_BITS_MASK == 0 {
        return Err(ConfigError::BitDepth(kind, setup.bits));
    }
    let mut info = vendor_header(LHDCV5_VENDOR_ID, LHDCV5_CODEC_ID);
    info.extend_from_slice(&[freq, bits | bitrate_limits(offer), LHDCV5_CAPS_P8]);
    // P9[6] Low Latency, as Android sets it when both sides list it and
    // the profile asks for it
    if low_latency(offer, setup.asks) {
        info.push(LHDCV5_FEATURE_LL);
        tracing::info!(target: LOG_TARGET, "LHDC V5: asking for low latency (P9 0x{LHDCV5_FEATURE_LL:02x})");
    }
    info.resize(LHDCV5_INFO_LEN, 0);
    Ok(ConfigRequest::Vendor(info))
}
