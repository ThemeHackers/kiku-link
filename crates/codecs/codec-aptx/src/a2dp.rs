//! How aptX, aptX HD and aptX Low Latency read a device's codec
//! information and build their configuration (the negotiation half of
//! their descriptors, [`crate::AptxFamily`])

use a2dp_caps::caps::{
    APTX_CODEC_ID, APTX_VENDOR_ID, APTXHD_CODEC_ID, APTXHD_VENDOR_ID, APTXLL_CODEC_ID, APTXLL_VENDOR_ID,
    CODEC_TYPE_VENDOR, ConfigError, ConfigRequest, LocalEndpoint, read_vendor, vendor_header,
};
use codec_api::{Accept, CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

// aptX family byte 6: high nibble frequency (0x20 44.1k, 0x10 48k), low nibble channels (0x02 stereo, 0x01 mono)
const APTX_FREQ_44100: u8 = 0x20;
const APTX_FREQ_48000: u8 = 0x10;
const APTX_FREQ_MASK: u8 = 0xF0;
const APTX_CH_STEREO: u8 = 0x02;
const APTX_CAPS_ALL: u8 = APTX_FREQ_44100 | APTX_FREQ_48000 | APTX_CH_STEREO;
const APTX_CONFIG_DEFAULT: u8 = APTX_FREQ_48000 | APTX_CH_STEREO;

/// aptX: the vendor header and byte 6
const APTX_INFO_LEN: usize = 7;
/// aptX HD: classic aptX 7 bytes + 4 reserved
const APTXHD_INFO_LEN: usize = 11;
/// aptX LL: classic 7 bytes + flags (bit0 bidirect_link, bit1 has_new_caps);
/// with has_new_caps the sink appends 9 bytes
const APTXLL_INFO_LEN: usize = 8;
const APTXLL_EXT_INFO_LEN: usize = 17;
pub const APTXLL_HAS_NEW_CAPS: u8 = 0x02;
/// PipeWire's defaults for the extended LL configuration, raised by 3/2
pub const APTXLL_TARGET_LEVEL: u16 = 180 * 3 / 2;
pub const APTXLL_INITIAL_LEVEL: u16 = 360 * 3 / 2;
pub const APTXLL_GOOD_LEVEL: u16 = 180 * 3 / 2;
pub const APTXLL_SRA_MAX_RATE: u8 = 50;
pub const APTXLL_SRA_AVG_TIME: u8 = 1;

/// `kind`'s codec information: the vendor header (aptX LL: CSR's), then
/// byte 6, padded to the codec's length
fn element(kind: CodecKind, byte6: u8) -> Vec<u8> {
    let (vendor_id, codec_id, len) = match kind {
        CodecKind::AptxHd => (APTXHD_VENDOR_ID, APTXHD_CODEC_ID, APTXHD_INFO_LEN),
        CodecKind::AptxLl => (APTXLL_VENDOR_ID, APTXLL_CODEC_ID, APTXLL_INFO_LEN),
        _ => (APTX_VENDOR_ID, APTX_CODEC_ID, APTX_INFO_LEN),
    };
    let mut info = vendor_header(vendor_id, codec_id);
    info.push(byte6);
    info.resize(len, 0);
    info
}

/// 44.1 and 48 kHz stereo; configured by default 48 kHz. One local SEP of
/// aptX LL for sinks listing it under either vendor ID: the configuration
/// carries the remote's.
pub(crate) fn local_endpoint(kind: CodecKind) -> LocalEndpoint {
    LocalEndpoint { config: element(kind, APTX_CONFIG_DEFAULT), ..sink_endpoint(kind) }
}

/// The A2DP sink tool's endpoint: the same capabilities
pub(crate) fn sink_endpoint(kind: CodecKind) -> LocalEndpoint {
    LocalEndpoint { kind, codec_type: CODEC_TYPE_VENDOR, caps: element(kind, APTX_CAPS_ALL), config: Vec::new() }
}

/// The stream a source configured on the sink endpoint: aptX is stereo (mono
/// is not defined for A2DP sources)
pub(crate) fn sink_format(info: &[u8]) -> SinkFormat {
    let b = info.get(6).copied().unwrap_or(0);
    let rate = match b & APTX_FREQ_MASK {
        APTX_FREQ_48000 => 48000,
        APTX_FREQ_44100 => 44100,
        0x40 => 32000,
        0x80 => 16000,
        _ => 0,
    };
    let channels = if b & 0x0F == APTX_CH_STEREO { 2 } else { 0 };
    SinkFormat::of_channels(rate, channels)
}

/// Only stereo is sent: mono-only sinks are skipped
pub(crate) fn accept(offer: &Offer) -> Accept {
    if offer.info.len() >= 7 && offer.byte(6) & APTX_CH_STEREO == 0 {
        return Accept::Ignored("no stereo");
    }
    Accept::Taken
}

/// aptX and aptX HD: the last SEP listed. aptX LL: the first, if listed
/// under both vendor IDs.
pub(crate) fn prefer(kind: CodecKind) -> bool {
    kind != CodecKind::AptxLl
}

/// Byte 6 (0 = not reported: assume 44.1k + 48k)
fn caps(offer: &Offer) -> u8 {
    offer.byte(6)
}

pub(crate) fn listed(offer: &Offer) -> Listed {
    let rates = match caps(offer) & APTX_FREQ_MASK {
        0 => vec![44100, 48000],
        f => [(APTX_FREQ_44100, 44100), (APTX_FREQ_48000, 48000)]
            .into_iter()
            .filter(|&(bit, _)| f & bit != 0)
            .map(|(_, rate)| rate)
            .collect(),
    };
    Listed { rates, ..Listed::default() }
}

/// Both rates
pub(crate) fn widen(offer: &mut Offer) {
    if let Some(caps) = offer.info.get_mut(6) {
        *caps |= APTX_FREQ_44100 | APTX_FREQ_48000;
    }
}

/// Capture rate: 44.1 or 48 kHz as the remote lists them, preferring
/// `wanted` (other rates: 48k, then 44.1k)
pub(crate) fn pick_rate(kind: CodecKind, offer: &Offer, wanted: u32) -> u32 {
    let caps = caps(offer);
    let freqs = caps & APTX_FREQ_MASK;
    let has441 = freqs == 0 || freqs & APTX_FREQ_44100 != 0;
    let has48 = freqs == 0 || freqs & APTX_FREQ_48000 != 0;
    let rate = if wanted == 48000 && has48 {
        48000
    } else if wanted == 44100 && has441 {
        44100
    } else if has48 {
        48000
    } else if has441 {
        44100
    } else {
        wanted
    };
    tracing::debug!(target: LOG_TARGET, "caps: {kind} rate {wanted} -> {rate} (caps 0x{caps:02x})");
    rate
}

fn freq_bits(kind: CodecKind, remote_caps: u8, sample_rate: u32) -> Result<u8, ConfigError> {
    let freq = match sample_rate {
        44100 => APTX_FREQ_44100,
        48000 => APTX_FREQ_48000,
        _ => return Err(ConfigError::SampleRate(kind, sample_rate)),
    };
    let remote = remote_caps & APTX_FREQ_MASK;
    if remote != 0 && remote & freq == 0 {
        tracing::debug!(
            target: LOG_TARGET,
            "caps: {kind} {sample_rate} Hz not in the device's rates (caps 0x{remote_caps:02x})"
        );
        return Err(ConfigError::SampleRate(kind, sample_rate));
    }
    Ok(freq)
}

/// One rate, always stereo on the wire (the encoder duplicates mono
/// input). aptX LL under the vendor ID the sink used, without a
/// backchannel, and with the sink's extended capabilities echoed back.
pub(crate) fn configure(kind: CodecKind, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let freq = freq_bits(kind, caps(offer), setup.sample_rate)?;
    if kind != CodecKind::AptxLl {
        return Ok(ConfigRequest::Vendor(element(kind, freq | APTX_CH_STEREO)));
    }
    let vendor_id = read_vendor(&offer.info).map_or(0, |(vid, _)| vid);
    let mut info = vendor_header(vendor_id, APTXLL_CODEC_ID);
    info.push(freq | APTX_CH_STEREO);
    info.push(0); // no backchannel
    let rc = &offer.info;
    if rc.len() >= APTXLL_EXT_INFO_LEN && rc[7] & APTXLL_HAS_NEW_CAPS != 0 {
        // The sink sent the extended caps: echo them back like PipeWire,
        // with the buffer levels at least its defaults
        let le16 = |i: usize| u16::from_le_bytes([rc[i], rc[i + 1]]);
        let target = le16(9).max(APTXLL_TARGET_LEVEL);
        let initial = le16(11).max(APTXLL_INITIAL_LEVEL);
        let good = le16(15).max(APTXLL_GOOD_LEVEL);
        info[7] = APTXLL_HAS_NEW_CAPS;
        info.push(rc[8]);
        info.extend_from_slice(&target.to_le_bytes());
        info.extend_from_slice(&initial.to_le_bytes());
        info.push(if rc[13] != 0 { rc[13] } else { APTXLL_SRA_MAX_RATE });
        info.push(if rc[14] != 0 { rc[14] } else { APTXLL_SRA_AVG_TIME });
        info.extend_from_slice(&good.to_le_bytes());
    }
    Ok(ConfigRequest::Vendor(info))
}
