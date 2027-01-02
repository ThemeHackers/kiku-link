//! How SBC, SBC XQ and FastStream read a device's codec information and
//! build their configuration (the negotiation half of their descriptors,
//! [`crate::SbcFamily`]). SBC XQ reads SBC's offer.

use a2dp_caps::caps::{
    CODEC_TYPE_SBC, CODEC_TYPE_VENDOR, ConfigError, ConfigRequest, FASTSTREAM_CODEC_ID, FASTSTREAM_VENDOR_ID,
    LocalEndpoint, SbcCapabilities, vendor_header,
};
use a2dp_caps::sbc::{self, ChannelMode, SbcParams};
use codec_api::{Accept, CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

// SBC codec information (A2DP 4.3.2), as BTstack's SBC capability event
// splits it: sampling frequency 0x08 16k 0x04 32k 0x02 44.1k 0x01 48k;
// channel mode 0x08 mono 0x04 dual 0x02 stereo 0x01 joint stereo; block
// length 0x08 4 .. 0x01 16; subbands 0x02 4 0x01 8; allocation 0x02 SNR
// 0x01 loudness ([`SbcCapabilities`])
const SBC_FREQ_44100: u8 = 0x02;
const SBC_FREQ_48000: u8 = 0x01;
const SBC_CH_DUAL: u8 = 0x04;
const SBC_BLOCKS_16: u8 = 0x01;
const SBC_SUBBANDS_8: u8 = 0x01;
const SBC_ALLOC_LOUDNESS: u8 = 0x01;
/// SBC XQ needs the sink to take at least this bitpool per channel: the
/// lowest XQ bitpool (Mobile at 48 kHz, PipeWire's dual channel default),
/// ~353 kbps at 44.1 kHz, still above the best plain SBC (bitpool 53 joint
/// stereo, ~328 kbps). Below it the sink gets plain SBC. PipeWire's SBC-XQ
/// has no floor at all: it caps its bitpool (43 / 39) at the sink's maximum,
/// so a sink taking up to 39 (Moto buds+, issue #86) streams XQ at 39.
pub const SBC_XQ_MIN_MAX_BITPOOL: u8 = 29;

/// 44.1+48k, all channel modes, block lengths, subbands and allocations (a
/// profile may ask for any), bitpool 2..53; configured 16 blocks, 8
/// subbands, loudness (SBC XQ streams from this SEP too, in dual channel)
pub(crate) fn sbc_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::Sbc,
        codec_type: CODEC_TYPE_SBC,
        caps: vec![0x3F, 0xFF, 2, 53],
        config: vec![0x11, 0x15, 2, 53],
    }
}

/// The A2DP sink tool's SBC endpoint: every rate, channel mode, block
/// length, subband count and allocation; bitpool 2..250 (SBC XQ sends dual
/// channel at high bitpools)
pub(crate) fn sbc_sink_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::Sbc,
        codec_type: CODEC_TYPE_SBC,
        caps: vec![0xFF, 0xFF, 2, 250],
        config: Vec::new(),
    }
}

/// The stream a source configured on the SBC sink endpoint (SBC XQ: SBC's)
pub(crate) fn sbc_sink_format(info: &[u8]) -> SinkFormat {
    let c = SbcCapabilities::from_info(info).unwrap_or_default();
    let rate = if let [rate] = c.sample_rates()[..] { rate } else { 0 };
    let channels = match c.channel_modes()[..] {
        [ChannelMode::Mono] => 1,
        [_] => 2,
        _ => 0,
    };
    SinkFormat::of_channels(rate, channels)
}

/// The capabilities of an SBC offer, when it reported them
pub fn sbc_caps(offer: &Offer) -> Option<SbcCapabilities> {
    SbcCapabilities::from_info(&offer.info)
}

/// Why these capabilities do not allow SBC XQ (English, for the log and
/// diagnostics); None when they do: dual channel with 16 blocks, 8
/// subbands, loudness, 44.1 or 48 kHz and a bitpool up to at least
/// [`SBC_XQ_MIN_MAX_BITPOOL`]
pub fn xq_refusal(c: &SbcCapabilities) -> Option<&'static str> {
    if c.channel_mode & SBC_CH_DUAL == 0 {
        Some("no dual channel")
    } else if c.block_length & SBC_BLOCKS_16 == 0 {
        Some("no 16 blocks")
    } else if c.subbands & SBC_SUBBANDS_8 == 0 {
        Some("no 8 subbands")
    } else if c.allocation_method & SBC_ALLOC_LOUDNESS == 0 {
        Some("no loudness allocation")
    } else if c.sampling_frequency & (SBC_FREQ_44100 | SBC_FREQ_48000) == 0 {
        Some("neither 44.1 nor 48 kHz")
    } else if c.max_bitpool < SBC_XQ_MIN_MAX_BITPOOL {
        Some("largest bitpool below 29")
    } else if c.min_bitpool > SBC_XQ_MIN_MAX_BITPOOL {
        Some("smallest bitpool above 29")
    } else {
        None
    }
}

/// The capabilities allow SBC XQ ([`xq_refusal`])
pub fn allows_xq(c: &SbcCapabilities) -> bool {
    xq_refusal(c).is_none()
}

/// SBC XQ streams to an SBC offer whose capabilities allow it; plain SBC
/// to any
pub(crate) fn sbc_usable(kind: CodecKind, offer: &Offer) -> bool {
    kind != CodecKind::SbcXq || sbc_caps(offer).is_some_and(|c| allows_xq(&c))
}

pub(crate) fn sbc_log_taken(offer: &Offer) {
    if let Some(c) = sbc_caps(offer) {
        tracing::debug!(target: LOG_TARGET, "caps: SBC from SEID {}, allows SBC XQ {}", offer.seid, allows_xq(&c));
    }
}

/// With several SBC SEPs the first that allows SBC XQ stays, else the
/// last; one whose capabilities are not known replaces any
pub(crate) fn sbc_prefer(held: &Offer, new: &Offer) -> bool {
    let (Some(held_caps), Some(new_caps)) = (sbc_caps(held), sbc_caps(new)) else { return true };
    if allows_xq(&held_caps) && !allows_xq(&new_caps) {
        tracing::debug!(
            target: LOG_TARGET,
            "caps: SBC SEID {} skipped, keeping SEID {} that allows SBC XQ",
            new.seid,
            held.seid
        );
        return false;
    }
    true
}

/// Every rate, channel mode, block length, subband count and allocation,
/// bitpool 2..255 (capabilities not known: as they are)
pub(crate) fn sbc_widen(offer: &mut Offer) {
    if let [b0, b1, min, max, ..] = offer.info.as_mut_slice() {
        *b0 |= ((SBC_FREQ_44100 | SBC_FREQ_48000) << 4) | 0x0F;
        *b1 = 0xFF;
        *min = 2;
        *max = u8::MAX;
    }
}

/// SBC XQ forced on a sink that does not allow it: what it lists, with
/// dual channel, 16 blocks, 8 subbands, loudness, 44.1 and 48 kHz and a
/// bitpool range that takes SBC XQ. Plain SBC: capabilities not known.
pub(crate) fn sbc_forced(kind: CodecKind, listed: Option<&Offer>) -> Vec<u8> {
    if kind != CodecKind::SbcXq {
        return Vec::new();
    }
    let listed = listed.and_then(sbc_caps).unwrap_or_default();
    SbcCapabilities {
        sampling_frequency: listed.sampling_frequency | SBC_FREQ_44100 | SBC_FREQ_48000,
        channel_mode: listed.channel_mode | SBC_CH_DUAL,
        block_length: listed.block_length | SBC_BLOCKS_16,
        subbands: listed.subbands | SBC_SUBBANDS_8,
        allocation_method: listed.allocation_method | SBC_ALLOC_LOUDNESS,
        min_bitpool: listed.min_bitpool.min(SBC_XQ_MIN_MAX_BITPOOL),
        max_bitpool: listed.max_bitpool.max(sbc::xq_max_bitpool(48000)),
    }
    .info()
}

pub(crate) fn sbc_listed(offer: &Offer) -> Listed {
    Listed { rates: sbc_caps(offer).map(|c| c.sample_rates()).unwrap_or_default(), ..Listed::default() }
}

/// The sink's largest SBC bitpool (0 = not known)
pub fn max_bitpool_listed(offer: &Offer) -> u8 {
    sbc_caps(offer).map_or(0, |c| c.max_bitpool)
}

/// The sink's smallest SBC bitpool (0 = not known)
pub fn min_bitpool_listed(offer: &Offer) -> u8 {
    sbc_caps(offer).map_or(0, |c| c.min_bitpool)
}

/// The bitpool range of an SBC / SBC XQ SET_CONFIGURATION: up to `cap`
/// within the sink's range (as PipeWire's select_config); 2..cap when the
/// sink's capabilities are not known
pub fn bitpool_range(offer: &Offer, cap: u8) -> (u8, u8) {
    let (min, max) = sbc_caps(offer).map_or((2, cap), |c| (c.min_bitpool, c.max_bitpool));
    let max = cap.min(max).max(2);
    (min.max(2).min(max), max)
}

/// The SBC setup of a `kind` stream (SBC or SBC XQ) from what the profile
/// asks for: a value the sink does not list falls back to the default (the
/// SET_CONFIGURATION would be refused), said in the notes returned
/// (English, for the log). Unknown capabilities take every value. SBC XQ
/// has no channel mode of its own choice (dual channel); plain SBC no dual
/// channel (that is SBC XQ, issue #86).
pub fn params(kind: CodecKind, offer: &Offer, wanted: SbcParams) -> (SbcParams, Vec<String>) {
    let mut p = wanted;
    let mut notes = Vec::new();
    if kind == CodecKind::SbcXq {
        p.channel_mode = None;
    } else if p.channel_mode == Some(ChannelMode::DualChannel) {
        notes.push("SBC: dual channel is SBC XQ's, using JointStereo".to_string());
        p.channel_mode = None;
    }
    if !matches!(p.blocks, 0 | 4 | 8 | 12 | 16) {
        p.blocks = 0;
    }
    if !matches!(p.subbands, 0 | 4 | 8) {
        p.subbands = 0;
    }
    let Some(c) = sbc_caps(offer) else { return (p, notes) };
    let name = kind.name();
    if p.blocks != 0 && !c.block_lengths().contains(&p.blocks) {
        notes.push(format!(
            "{name}: the device does not list {} blocks, using {}",
            p.blocks,
            SbcParams::default().blocks()
        ));
        p.blocks = 0;
    }
    if p.subbands != 0 && !c.subband_counts().contains(&p.subbands) {
        notes.push(format!(
            "{name}: the device does not list {} subbands, using {}",
            p.subbands,
            SbcParams::default().subbands()
        ));
        p.subbands = 0;
    }
    if let Some(a) = p.allocation
        && !c.allocations().contains(&a)
    {
        notes.push(format!("{name}: the device does not list {a:?} allocation, using Loudness"));
        p.allocation = None;
    }
    if let Some(m) = p.channel_mode
        && !c.channel_modes().contains(&m)
    {
        notes.push(format!("{name}: the device does not list {m:?}, using JointStereo"));
        p.channel_mode = None;
    }
    (p, notes)
}

/// SBC: up to 53 (the local SEP's maximum) within the sink's range; the
/// encoder's bitpool is capped the same way. SBC XQ: dual channel (mono for
/// one channel), the bitpool range as PipeWire's select_config: up to the
/// largest XQ bitpool of the rate, within the sink's range; the encoder's
/// bitpool (by quality) is never above it. Its settings not held to the
/// sink's list: up to 53 as SBC (issue #86), above 53 up to 250 when the
/// profile asks for it (issue #839). What the profile asks for and the sink
/// does not list falls back to the default, as [`params`] (the encoder
/// takes the same).
pub(crate) fn sbc_configure(kind: CodecKind, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let sample_rate = setup.sample_rate;
    if sample_rate != 44100 && sample_rate != 48000 {
        return Err(ConfigError::SampleRate(kind, sample_rate));
    }
    let cap = sbc::config_max_bitpool(kind, sample_rate, setup.unlisted, setup.sbc.max_bitpool);
    // The profile's minimum bitpool, when set, raises the minimum within
    // that range (the encoder never goes below it)
    let (min_bitpool, max_bitpool) = bitpool_range(offer, cap);
    let (p, _) = params(kind, offer, setup.sbc);
    let min_bitpool = p.config_min_bitpool(min_bitpool, max_bitpool);
    Ok(ConfigRequest::Sbc {
        sampling_frequency: sample_rate as u16,
        channel_mode: p.channel_mode(kind, setup.channels),
        blocks: p.blocks(),
        subbands: p.subbands(),
        allocation: p.allocation(),
        min_bitpool,
        max_bitpool,
    })
}

// FastStream (PipeWire a2dp-codec-caps.h, a2dp_faststream_t): 8 bytes, byte
// 6 direction (0x01 sink = music to the headset, 0x02 source = voice back),
// byte 7 low nibble the sink rates (0x02 44.1k, 0x01 48k), high nibble the
// source rate (0x2 16k). BlueCaster offers and configures the sink direction
// only.
const FASTSTREAM_INFO_LEN: usize = 8;
const FASTSTREAM_DIRECTION_SINK: u8 = 0x01;
const FASTSTREAM_SINK_44100: u8 = 0x02;
const FASTSTREAM_SINK_48000: u8 = 0x01;
const FASTSTREAM_SINK_MASK: u8 = 0x03;

/// FastStream codec information: the vendor header, then `tail` (8 bytes
/// in all)
fn faststream_element(tail: &[u8]) -> Vec<u8> {
    let mut info = vendor_header(FASTSTREAM_VENDOR_ID, FASTSTREAM_CODEC_ID);
    info.extend_from_slice(tail);
    info.resize(FASTSTREAM_INFO_LEN, 0);
    info
}

/// FastStream: music to the sink at 44.1 / 48 kHz, no voice backchannel
pub(crate) fn faststream_endpoint() -> LocalEndpoint {
    LocalEndpoint {
        kind: CodecKind::FastStream,
        codec_type: CODEC_TYPE_VENDOR,
        caps: faststream_element(&[FASTSTREAM_DIRECTION_SINK, FASTSTREAM_SINK_44100 | FASTSTREAM_SINK_48000]),
        config: faststream_element(&[FASTSTREAM_DIRECTION_SINK, FASTSTREAM_SINK_48000]),
    }
}

/// The A2DP sink tool's FastStream endpoint: the same capabilities
pub(crate) fn faststream_sink_endpoint() -> LocalEndpoint {
    LocalEndpoint { config: Vec::new(), ..faststream_endpoint() }
}

/// The stream a source configured on the FastStream sink endpoint
pub(crate) fn faststream_sink_format(info: &[u8]) -> SinkFormat {
    let rate = match info.get(7).map(|b| b & 0x0F) {
        Some(FASTSTREAM_SINK_48000) => 48000,
        Some(FASTSTREAM_SINK_44100) => 44100,
        _ => 0,
    };
    SinkFormat { rate, channels: 2, bits: 16, detail: String::new() }
}

/// FastStream sink (music) rates: 0x02 44.1k, 0x01 48k
fn faststream_rates(offer: &Offer) -> u8 {
    offer.byte(7) & FASTSTREAM_SINK_MASK
}

/// The music direction at 44.1 or 48 kHz
pub(crate) fn faststream_accept(offer: &Offer) -> Accept {
    let rates = faststream_rates(offer);
    if offer.info.len() < FASTSTREAM_INFO_LEN || offer.byte(6) & FASTSTREAM_DIRECTION_SINK == 0 || rates == 0 {
        return Accept::Ignored("no music direction at 44.1 / 48 kHz");
    }
    Accept::Taken
}

pub(crate) fn faststream_listed(offer: &Offer) -> Listed {
    let rates = faststream_rates(offer);
    let rates = [(FASTSTREAM_SINK_44100, 44100), (FASTSTREAM_SINK_48000, 48000)]
        .into_iter()
        .filter(|&(bit, _)| rates & bit != 0)
        .map(|(_, rate)| rate)
        .collect();
    Listed { rates, ..Listed::default() }
}

/// Every rate of the music direction
pub(crate) fn faststream_widen(offer: &mut Offer) {
    if let Some(rates) = offer.info.get_mut(7) {
        *rates |= FASTSTREAM_SINK_44100 | FASTSTREAM_SINK_48000;
    }
}

/// Capture rate for FastStream: 44.1 or 48 kHz as the sink lists them,
/// preferring `wanted` (other rates: 48k, then 44.1k)
pub(crate) fn faststream_pick_rate(offer: &Offer, wanted: u32) -> u32 {
    let rates = faststream_rates(offer);
    let has441 = rates & FASTSTREAM_SINK_44100 != 0;
    let has48 = rates & FASTSTREAM_SINK_48000 != 0;
    let rate = if (wanted == 44100 && has441) || !has48 { 44100 } else { 48000 };
    tracing::debug!(target: LOG_TARGET, "caps: FastStream rate {wanted} -> {rate} (rates 0x{rates:02x})");
    rate
}

/// The music direction at one rate; stereo on the wire (the encoder
/// duplicates mono input)
pub(crate) fn faststream_configure(offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    let freq = match setup.sample_rate {
        44100 => FASTSTREAM_SINK_44100,
        48000 => FASTSTREAM_SINK_48000,
        _ => 0,
    };
    if freq & faststream_rates(offer) == 0 {
        return Err(ConfigError::SampleRate(CodecKind::FastStream, setup.sample_rate));
    }
    let mut info = vendor_header(FASTSTREAM_VENDOR_ID, FASTSTREAM_CODEC_ID);
    info.extend_from_slice(&[FASTSTREAM_DIRECTION_SINK, freq]);
    Ok(ConfigRequest::Vendor(info))
}
