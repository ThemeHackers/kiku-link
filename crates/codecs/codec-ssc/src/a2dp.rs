//! How SSC reads a device's codec information and builds its configuration
//! (the negotiation half of its descriptor, [`crate::SscCodec`])
//!
//! SSC, the Samsung Scalable / Seamless Codec (the SSC decoder project's
//! docs/a2dp.md): one byte of flags after the vendor header. A capability
//! may set any of them; a configuration has HiFi, UHQ or exactly one of the
//! two rates, and the unlimited flag as the sink lists it.

use a2dp_caps::caps::{
    CODEC_TYPE_VENDOR, ConfigError, ConfigRequest, LocalEndpoint, SSC_CODEC_ID, SSC_VENDOR_ID, vendor_header,
};
use codec_api::{Accept, CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

const SSC_INFO_LEN: usize = 7;
/// 44.1 / 48 kHz, 16-bit
pub const SSC_SR_44100: u8 = 0x20;
pub const SSC_SR_48000: u8 = 0x10;
/// Up to 192 kbps at 44.1 / 48 kHz; without it 128 kbps
pub const SSC_UNLIMITED: u8 = 0x08;
/// "HiFi": 48 kHz, 24-bit
pub const SSC_HIFI: u8 = 0x04;
/// "UHQ": 96 kHz, 24-bit (0x80 is an older 96 kHz mode no phone configures)
pub const SSC_UHQ: u8 = 0x02;
/// The sink asks not to be sent UHQ
pub const SSC_NO_UHQ: u8 = 0x01;
/// We offer every mode
const SSC_CAPS: u8 = SSC_SR_44100 | SSC_SR_48000 | SSC_UNLIMITED | SSC_HIFI | SSC_UHQ;
const SSC_CONFIG_DEFAULT: u8 = SSC_SR_44100 | SSC_UNLIMITED;

/// SSC codec information with `flags`
fn element(flags: u8) -> Vec<u8> {
    let mut info = vendor_header(SSC_VENDOR_ID, SSC_CODEC_ID);
    info.push(flags);
    info.resize(SSC_INFO_LEN, 0);
    info
}

pub(crate) fn local_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::Ssc,
        codec_type: CODEC_TYPE_VENDOR,
        caps: element(SSC_CAPS),
        config: element(SSC_CONFIG_DEFAULT),
    }
}

pub(crate) fn sink_endpoint() -> LocalEndpoint {
    LocalEndpoint { config: Vec::new(), ..local_endpoint() }
}

/// The stream a source configured on the sink endpoint: one mode, the
/// unlimited flag aside
pub(crate) fn sink_format(info: &[u8]) -> SinkFormat {
    let (rate, bits) = match info.get(6).copied().unwrap_or(0) & !SSC_UNLIMITED {
        SSC_SR_44100 => (44100, 16),
        SSC_SR_48000 => (48000, 16),
        SSC_HIFI => (48000, 24),
        SSC_UHQ => (96000, 24),
        _ => (0, 0),
    };
    SinkFormat { rate, channels: 2, bits, detail: format!(", {bits}-bit") }
}

/// The modes and flags of an offer (byte 6, `SSC_*`)
fn flags(offer: &Offer) -> u8 {
    offer.byte(6)
}

/// The SSC modes among `caps` that BlueCaster streams: the two 16-bit
/// rates, HiFi, and UHQ unless the sink asks not to be sent it
fn modes(caps: u8) -> u8 {
    let uhq = if caps & SSC_NO_UHQ == 0 { SSC_UHQ } else { 0 };
    caps & (SSC_SR_44100 | SSC_SR_48000 | SSC_HIFI | uhq)
}

/// A mode BlueCaster streams, and the encoder built in
pub(crate) fn accept(offer: &Offer) -> Accept {
    let caps = flags(offer);
    if offer.info.len() < SSC_INFO_LEN || modes(caps) == 0 || !CodecKind::Ssc.available() {
        return Accept::Ignored("no 44.1 / 48 / 96 kHz mode");
    }
    tracing::debug!(target: LOG_TARGET, "caps: SSC SEID {}: flags 0x{caps:02x}", offer.seid);
    Accept::Taken
}

/// The rates of its modes (16-bit at 44.1 / 48 kHz, 24-bit at 48 / 96
/// kHz) and their bit depths
pub(crate) fn listed(offer: &Offer) -> Listed {
    let modes = modes(flags(offer));
    let pick = |table: &[(u8, u32)]| -> Vec<u32> {
        let mut v: Vec<u32> = table.iter().filter(|&&(b, _)| modes & b != 0).map(|&(_, r)| r).collect();
        v.sort_unstable();
        v
    };
    Listed {
        rates: pick(&[(SSC_SR_44100, 44100), (SSC_SR_48000 | SSC_HIFI, 48000), (SSC_UHQ, 96000)]),
        depths: [(SSC_SR_44100 | SSC_SR_48000, 16), (SSC_HIFI | SSC_UHQ, 24)]
            .into_iter()
            .filter(|&(b, _)| modes & b != 0)
            .map(|(_, d)| d)
            .collect(),
        max_bitrate: 0,
    }
}

/// Every mode, UHQ too
pub(crate) fn widen(offer: &mut Offer) {
    if let Some(caps) = offer.info.get_mut(6) {
        *caps = (*caps | SSC_CAPS) & !SSC_NO_UHQ;
    }
}

/// The mode flag of a stream at `sample_rate` and `bits_per_sample`
/// (16-bit at 44.1 / 48 kHz, 24-bit HiFi at 48 kHz, 24-bit UHQ at 96 kHz);
/// None when the sink does not list that mode
pub fn mode(offer: &Offer, sample_rate: u32, bits_per_sample: u8) -> Option<u8> {
    let mode = match (sample_rate, bits_per_sample) {
        (44100, 16) => SSC_SR_44100,
        (48000, 16) => SSC_SR_48000,
        (48000, 24) => SSC_HIFI,
        (96000, 24) => SSC_UHQ,
        _ => return None,
    };
    (modes(flags(offer)) & mode != 0).then_some(mode)
}

/// The bit depth of a stream at `sample_rate`: 24-bit at 96 kHz, 16-bit at
/// 44.1 kHz; at 48 kHz 24-bit (HiFi) when the sink lists it, unless 16-bit
/// is asked for (`want_16`) and listed too
pub fn bits(offer: &Offer, sample_rate: u32, want_16: bool) -> u8 {
    let modes = modes(flags(offer));
    match sample_rate {
        96000 => 24,
        48000 if modes & SSC_HIFI != 0 && !(want_16 && modes & SSC_SR_48000 != 0) => 24,
        _ => 16,
    }
}

/// The sink lists the unlimited-bit-rate flag, which the configuration
/// then has too
pub fn unlimited(offer: &Offer) -> bool {
    flags(offer) & SSC_UNLIMITED != 0
}

/// Capture rate: `wanted` when the sink lists a mode at it, else 48 kHz,
/// 44.1 kHz, 96 kHz, the first it lists
pub(crate) fn pick_rate(offer: &Offer, wanted: u32) -> u32 {
    let listed = listed(offer).rates;
    let rate = [wanted, 48000, 44100, 96000].into_iter().find(|r| listed.contains(r)).unwrap_or(wanted);
    tracing::debug!(target: LOG_TARGET, "caps: SSC rate {wanted} -> {rate} (flags 0x{:02x})", flags(offer));
    rate
}

/// One mode, and the unlimited flag as the sink lists it (as a Galaxy
/// phone); always stereo, the encoder duplicates mono input
pub(crate) fn configure(offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let kind = CodecKind::Ssc;
    let Some(mode) = mode(offer, setup.sample_rate, setup.bits) else {
        return Err(if listed(offer).rates.contains(&setup.sample_rate) {
            ConfigError::BitDepth(kind, setup.bits)
        } else {
            ConfigError::SampleRate(kind, setup.sample_rate)
        });
    };
    let mut info = vendor_header(SSC_VENDOR_ID, SSC_CODEC_ID);
    info.push(mode | (flags(offer) & SSC_UNLIMITED));
    Ok(ConfigRequest::Vendor(info))
}
