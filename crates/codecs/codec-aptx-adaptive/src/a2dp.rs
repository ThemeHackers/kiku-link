//! How aptX Adaptive reads a device's codec information and builds its
//! configuration (the negotiation half of its descriptor,
//! [`crate::AptxAdaptiveCodec`])

use a2dp_caps::caps::{
    APTXAD_CODEC_ID, APTXAD_VENDOR_ID, CODEC_TYPE_VENDOR, ConfigError, ConfigRequest, LocalEndpoint, vendor_header,
};
use codec_api::{Accept, CodecKind, Listed, Offer, Quality, Setup};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

// aptX Adaptive (AKS-Logic/aptx-adaptive-linux spec/a2dp-integration.md §1,
// §7G-§7J; the public CodeAurora / LineageOS headers): 40 bytes, the vendor
// header then
//   6: bits 7..3 rates, bits 2..0 the source type (0x02: a host encoder,
//      the sink times playback itself; 0x01 is the sink's own flag, never
//      sent). The rates as Qualcomm's Android stack defines them
//      (a2dp_vendor_aptx_adaptive_constants.h): 0x40 44.1k (0x08 in older
//      headers), 0x10 48k, 0xA0 96k (0x80 | 0x20; 0x80 alone is "reserved").
//      Android takes a sink with any bit of 0xA0 for 96 kHz and configures
//      0xA0: an EarFun Air Pro 4+ lists 0xD1 (0x80, no 0x20), a Sennheiser
//      MOMENTUM 5 0x71 (0x20, no 0x80), a Bose QC Ultra 0x51 (neither, and
//      it refuses 96 kHz). Issue #86.
//   7: channel modes (0x01 mono, 0x02 stereo, 0x04 TWS stereo, 0x08 joint
//      stereo, 0x10 TWS mono, 0x20 TWS+)
//   8..13: target latencies (LL0, LL1 in ms; HQ, TWS in 2 ms units)
//   14: reserved; R1: 15 0x00, 16 0xAA (end marker); R2: 15 the capability
//      extension version 1, 16..19 the features word (LE), 20..23 setup
//      preferences, 24..25 the end marker 00 AA, then in a configuration
//      26 the bits per sample (0x02: 24)
// BTstack reports at most 30 bytes of a remote's codec information, enough
// for all of it (bytes 27..39 are reserved).
const APTXAD_INFO_LEN: usize = 40;
/// The R1 layout's end (its end marker), the least a usable SEP reports
const APTXAD_R1_LEN: usize = 17;
pub const APTXAD_RATE_48000: u8 = 0x10;
/// 96 kHz as configured (both bits, as a Snapdragon phone sends it)
const APTXAD_RATE_96000: u8 = 0xA0;
const APTXAD_SOURCE_TYPE_HOST: u8 = 0x02;
/// Where the configured rate and source type are (after the vendor header)
pub const APTXAD_RATE: usize = 6;
const APTXAD_CH_STEREO: u8 = 0x02;
const APTXAD_CH_JOINT_STEREO: u8 = 0x08;
const APTXAD_DATA: usize = 8;
const APTXAD_EXT_VERSION: usize = 15;
const APTXAD_R2_DATA_END: usize = 26;
/// The target latencies a host source sends where the sink's are 0 (a 0 ms
/// HQ target makes the sink stutter after a minute or two, §7G): LL0 80 ms,
/// LL1 100 ms, HQ 200 ms, TWS 200 ms; LL0 at least 80 ms for host jitter
const APTXAD_TTP_DEFAULTS: [u8; 4] = [0x50, 0x64, 0x64, 0x64];
const APTXAD_LL0_MIN: u8 = 0x50;
/// The R1 block a source advertises: target latencies, reserved, then R1's
/// end marker
const APTXAD_R1_DATA: [u8; 9] = [0x50, 0x64, 0x64, 0x64, 0xFF, 0xFF, 0x00, 0x00, 0xAA];
/// What a source sends to an R2 sink from byte 8 on: its own target
/// latencies, extension version 1, features 0x0F000092 (R2.0's word with the
/// low byte a Snapdragon phone sends: a zero low byte makes a Bose QC Ultra 2
/// restart), setup preferences 02 03 03 03, the end marker, 24 bits per
/// sample (left at 0, a Bose QC Ultra decoder clips)
pub const APTXAD_R2_DATA: [u8; 19] =
    [0x50, 0x64, 0x64, 0x64, 0xFF, 0xFF, 0x00, 0x01, 0x92, 0x00, 0x00, 0x0F, 0x02, 0x03, 0x03, 0x03, 0x00, 0xAA, 0x02];

/// aptX Adaptive codec information: the vendor header, `rate`,
/// `channel_mode`, then `data` from byte 8 on
fn aptxad_element(rate: u8, channel_mode: u8, data: &[u8]) -> Vec<u8> {
    let mut info = vendor_header(APTXAD_VENDOR_ID, APTXAD_CODEC_ID);
    info.extend_from_slice(&[rate, channel_mode]);
    info.extend_from_slice(data);
    info.resize(APTXAD_INFO_LEN, 0);
    info
}

/// 48 kHz from a host encoder, stereo / joint stereo, the R1 block (as
/// upstream's plugin; whether a source should advertise the R2 extension
/// is open there)
pub(crate) fn local_endpoint() -> LocalEndpoint {
    let rate = APTXAD_RATE_48000 | APTXAD_SOURCE_TYPE_HOST;
    LocalEndpoint {
        kind: CodecKind::AptxAdaptive,
        codec_type: CODEC_TYPE_VENDOR,
        caps: aptxad_element(rate, APTXAD_CH_STEREO | APTXAD_CH_JOINT_STEREO, &APTXAD_R1_DATA),
        config: aptxad_element(rate, APTXAD_CH_STEREO, &APTXAD_R1_DATA),
    }
}

/// 48 kHz (every sink's rate) in stereo or joint stereo; at least the R1
/// layout. Not built in: not read at all.
pub(crate) fn accept(offer: &Offer) -> Accept {
    if !CodecKind::AptxAdaptive.available() {
        return Accept::NotBuilt;
    }
    let usable = offer.info.len() >= APTXAD_R1_LEN
        && offer.byte(6) & APTXAD_RATE_48000 != 0
        && offer.byte(7) & (APTXAD_CH_STEREO | APTXAD_CH_JOINT_STEREO) != 0;
    if !usable {
        return Accept::Ignored("no 48 kHz stereo");
    }
    Accept::Taken
}

/// The sink is R2 (capability extension version 1), which decides the
/// bitstream; else R1 (§1.3)
pub fn r2(offer: &Offer) -> bool {
    offer.info.get(APTXAD_EXT_VERSION) == Some(&1)
}

/// 96 kHz: an R2 sink that lists the rate, by either of its bits as
/// Android checks it (upstream offers 96 kHz to R2 sinks only; an R1 sink
/// is always 48 kHz)
pub fn lists_96k(offer: &Offer) -> bool {
    r2(offer) && offer.info.get(6).is_some_and(|&b| b & APTXAD_RATE_96000 != 0)
}

/// 48 kHz, and 96 kHz when the sink can take it ([`lists_96k`])
pub(crate) fn listed(offer: &Offer) -> Listed {
    let rates = if lists_96k(offer) { vec![48000, 96000] } else { vec![48000] };
    Listed { rates, ..Listed::default() }
}

/// Why the stream cannot run at 96 kHz in `quality`; None when it can
pub fn no_96k(offer: &Offer, quality: Quality) -> Option<&'static str> {
    if quality == Quality::LowLatency {
        Some("low latency has no 96 kHz bitstream")
    } else if !r2(offer) {
        Some("the audio device is aptX Adaptive R1 (upstream streams 96 kHz to R2 only)")
    } else if !lists_96k(offer) {
        Some("the audio device does not list 96 kHz")
    } else {
        None
    }
}

/// Capture rate: 96 kHz when the profile asks for it (`wanted`), the
/// stream is high quality (96 kHz has no low latency bitstream) and the
/// sink can take it ([`lists_96k`]); else 48 kHz, the rate every sink takes
pub(crate) fn pick_rate(offer: &Offer, wanted: u32, quality: Quality) -> u32 {
    let no_96k = no_96k(offer, quality);
    let rate = if wanted == 96000 && no_96k.is_none() { 96000 } else { 48000 };
    let (r2, rates) = (r2(offer), offer.info.get(6).copied().unwrap_or(0) & 0xF8);
    match no_96k {
        // Asked for and refused: why, with the sink's bytes (issue #86: an
        // EarFun Air Pro 4+ said to take 96 kHz stayed at 48 kHz)
        Some(why) if wanted == 96000 => tracing::info!(
            target: LOG_TARGET,
            "caps: aptX Adaptive at 48 kHz, not 96 kHz: {why} (r2 {r2}, rates 0x{rates:02x}, extension {:?})",
            offer.info.get(APTXAD_EXT_VERSION)
        ),
        _ => tracing::debug!(
            target: LOG_TARGET,
            "caps: aptX Adaptive rate {wanted} -> {rate} ({quality:?}, r2 {r2}, rates 0x{rates:02x})"
        ),
    }
    rate
}

/// As upstream's select_config: 48 (or 96) kHz from a host encoder, stereo
/// (joint stereo if the sink lists only that; the encoder runs stereo
/// either way). An R2 sink gets the source's own R2 block, an R1 sink its
/// own bytes 8..25 back with zero target latencies replaced and LL0 at
/// least 80 ms (§7G, §7H, §7J).
pub(crate) fn configure(offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let freq = match setup.sample_rate {
        48000 => APTXAD_RATE_48000,
        96000 if lists_96k(offer) => APTXAD_RATE_96000,
        _ => return Err(ConfigError::SampleRate(CodecKind::AptxAdaptive, setup.sample_rate)),
    };
    let mode = if offer.byte(7) & APTXAD_CH_STEREO != 0 { APTXAD_CH_STEREO } else { APTXAD_CH_JOINT_STEREO };
    // Source-timed (the profile's choice): no host source type, the packets
    // carry their time to play on the piconet clock
    let rate = if setup.asks.aptxad_source_timed { freq } else { freq | APTXAD_SOURCE_TYPE_HOST };
    let info = if r2(offer) {
        aptxad_element(rate, mode, &APTXAD_R2_DATA)
    } else {
        let mut data: Vec<u8> = (APTXAD_DATA..APTXAD_R2_DATA_END).map(|i| offer.byte(i)).collect();
        for (b, default) in data.iter_mut().zip(APTXAD_TTP_DEFAULTS) {
            if *b == 0 {
                *b = default;
            }
        }
        data[0] = data[0].max(APTXAD_LL0_MIN);
        aptxad_element(rate, mode, &data)
    };
    Ok(ConfigRequest::Vendor(info))
}
