//! How LDAC reads a device's codec information and builds its
//! configuration (the negotiation half of its descriptor,
//! [`crate::LdacCodec`])

use a2dp_caps::caps::{CODEC_TYPE_VENDOR, LDAC_CODEC_ID, LDAC_VENDOR_ID, LocalEndpoint, vendor_header};
use codec_api::{CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

// LDAC byte 6: 0x20 44.1k, 0x10 48k, 0x08 88.2k, 0x04 96k; byte 7: 0x04 mono, 0x02 dual, 0x01 stereo
const LDAC_FREQ_ALL: u8 = 0x3C;
/// LDAC rates by byte 6 bit, highest first
const LDAC_RATES: [(u8, u32); 4] = [(0x04, 96000), (0x08, 88200), (0x10, 48000), (0x20, 44100)];
const LDAC_CH_ALL: u8 = 0x07;
/// Mono and stereo: dual channel (two mono blocks) is not decoded
const LDAC_CH_MONO_STEREO: u8 = 0x05;
const LDAC_INFO_LEN: usize = 8;

/// Every rate and channel mode; configured by default 48 kHz stereo
pub(crate) fn local_endpoint() -> LocalEndpoint {
    let element = |tail: &[u8]| {
        let mut info = vendor_header(LDAC_VENDOR_ID, LDAC_CODEC_ID);
        info.extend_from_slice(tail);
        info.resize(LDAC_INFO_LEN, 0);
        info
    };
    LocalEndpoint {
        kind: CodecKind::Ldac,
        codec_type: CODEC_TYPE_VENDOR,
        caps: element(&[LDAC_FREQ_ALL, LDAC_CH_ALL]),
        config: element(&[0x10, 0x01]),
    }
}

/// The A2DP sink tool's endpoint: every rate, mono or stereo. The source
/// sets the configuration, so `config` is empty.
pub(crate) fn sink_endpoint() -> LocalEndpoint {
    let mut info = vendor_header(LDAC_VENDOR_ID, LDAC_CODEC_ID);
    info.extend_from_slice(&[LDAC_FREQ_ALL, LDAC_CH_MONO_STEREO]);
    info.resize(LDAC_INFO_LEN, 0);
    LocalEndpoint { kind: CodecKind::Ldac, codec_type: CODEC_TYPE_VENDOR, caps: info, config: Vec::new() }
}

/// The stream a source configured on the sink endpoint: byte 6 one rate
/// bit, byte 7 the channel mode
pub(crate) fn sink_format(info: &[u8]) -> Result<SinkFormat, String> {
    if info.len() < LDAC_INFO_LEN {
        return Err("codec information too short".into());
    }
    let rate = match info[6] & LDAC_FREQ_ALL {
        0x20 => 44100,
        0x10 => 48000,
        0x08 => 88200,
        0x04 => 96000,
        _ => return Err("no sample rate".into()),
    };
    let channels = match info[7] & LDAC_CH_ALL {
        0x04 => 1,
        0x01 => 2,
        0x02 => return Err("dual channel is not decoded".into()),
        _ => return Err("no channel mode".into()),
    };
    Ok(SinkFormat::of_channels(rate, channels))
}

/// The rates the sink lists (byte 6); not reported: every one
fn rates(offer: &Offer) -> u8 {
    match offer.byte(6) & LDAC_FREQ_ALL {
        0 => LDAC_FREQ_ALL,
        r => r,
    }
}

/// The rates it lists, lowest first
pub(crate) fn listed(offer: &Offer) -> Listed {
    let rates = rates(offer);
    let mut listed: Vec<u32> = LDAC_RATES.iter().filter(|&&(bit, _)| rates & bit != 0).map(|&(_, r)| r).collect();
    listed.sort_unstable();
    Listed { rates: listed, ..Listed::default() }
}

/// Every rate (as when the sink does not say)
pub(crate) fn widen(offer: &mut Offer) {
    if let Some(rates) = offer.info.get_mut(6) {
        *rates &= !LDAC_FREQ_ALL;
    }
}

/// Capture rate: `wanted` when the sink lists it, else the highest listed
/// rate below it, else the lowest above it (88.2 / 96 kHz are optional
/// for a sink)
pub(crate) fn pick_rate(offer: &Offer, wanted: u32) -> u32 {
    let rates = rates(offer);
    let listed = || LDAC_RATES.into_iter().filter(|&(bit, _)| rates & bit != 0).map(|(_, r)| r);
    let rate = listed().find(|&r| r <= wanted).or_else(|| listed().next_back()).unwrap_or(wanted);
    tracing::debug!(target: LOG_TARGET, "caps: LDAC rate {wanted} -> {rate} (rates 0x{rates:02x})");
    rate
}

/// One rate (96 kHz for any other), mono or stereo
pub(crate) fn configure(setup: &Setup) -> Vec<u8> {
    let freq = match setup.sample_rate {
        44100 => 0x20,
        48000 => 0x10,
        88200 => 0x08,
        _ => 0x04,
    };
    let mut info = vendor_header(LDAC_VENDOR_ID, LDAC_CODEC_ID);
    info.extend_from_slice(&[freq, if setup.channels == 1 { 0x04 } else { 0x01 }]);
    info
}
