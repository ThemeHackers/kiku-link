//! How Opus and Opus 05 read a device's codec information and build their
//! configuration (the negotiation half of their descriptors,
//! [`crate::OpusFamily`])

use a2dp_caps::caps::{
    CODEC_TYPE_VENDOR, ConfigError, ConfigRequest, LocalEndpoint, OPUS_CODEC_ID, OPUS_VENDOR_ID, OPUS05_CODEC_ID,
    OPUS05_VENDOR_ID, vendor_header,
};
use codec_api::{Accept, CodecKind, Listed, Offer, Setup, SinkFormat};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

// Opus (Android a2dp_vendor_opus_constants.h; PipeWire OPUS_G_*): one byte,
//   bits 2..0 channel mode 0x01 mono 0x02 stereo 0x04 dual mono,
//   bits 4..3 frame duration 0x08 10 ms 0x10 20 ms, bit 7 0x80 48 kHz
const OPUS_INFO_LEN: usize = 7;
pub const OPUS_CH_MONO: u8 = 0x01;
pub const OPUS_CH_STEREO: u8 = 0x02;
pub const OPUS_CH_DUAL_MONO: u8 = 0x04;
pub const OPUS_FRAME_10MS: u8 = 0x08;
pub const OPUS_FRAME_20MS: u8 = 0x10;
const OPUS_FRAME_MASK: u8 = 0x18;
pub const OPUS_FREQ_48000: u8 = 0x80;
/// We offer mono and stereo, 10 and 20 ms
const OPUS_CAPS: u8 = OPUS_FREQ_48000 | OPUS_FRAME_10MS | OPUS_FRAME_20MS | OPUS_CH_MONO | OPUS_CH_STEREO;
/// Android's default configuration: 48 kHz, 20 ms, stereo
const OPUS_CONFIG_DEFAULT: u8 = OPUS_FREQ_48000 | OPUS_FRAME_20MS | OPUS_CH_STEREO;

// Opus 05 (PipeWire a2dp-codec-caps.h, a2dp_opus_05_t): 24 bytes, the
// vendor header then two 9-byte directions, "main" (source to sink: the
// music) and "bidi" (the return channel; 0 channels = none), each
//   +0 channels (capabilities: the most), +1 coupled streams,
//   +2..+5 audio location (LE; Bluetooth audio location bits), +6 frame
//   durations (0x01 2.5 ms, 0x02 5, 0x04 10, 0x08 20, 0x10 40), +7..+8
//   bit rate (LE, units of 1024 bps; 0 = no limit)
// BlueCaster offers and configures the main direction only: stereo (2
// channels, 1 coupled stream, front left + right) or mono, 10 or 20 ms.
const OPUS05_INFO_LEN: usize = 24;
const OPUS05_MAIN: usize = 6;
const OPUS05_BIDI: usize = 15;
pub const OPUS05_FRAME_10MS: u8 = 0x04;
pub const OPUS05_FRAME_20MS: u8 = 0x08;
const OPUS05_LOCATION_STEREO: u32 = 0x0000_0003; // front left, front right
/// PipeWire's largest Opus 05 stereo bit rate (BITRATE_MAX), the
/// configuration's limit when the sink sets none: 320000 / 1024
pub const OPUS05_MAX_BITRATE_UNITS: u16 = 312;
/// The bit rate field's unit
pub const OPUS05_BITRATE_UNIT: u32 = 1024;

/// One Opus 05 direction (9 bytes)
pub fn opus05_direction(channels: u8, coupled: u8, location: u32, frames: u8, bitrate: u16) -> [u8; 9] {
    let l = location.to_le_bytes();
    let b = bitrate.to_le_bytes();
    [channels, coupled, l[0], l[1], l[2], l[3], frames, b[0], b[1]]
}

/// Vendor codec information of `kind`: the header, then `tail`, padded to
/// the codec's length
fn element(kind: CodecKind, tail: &[u8]) -> Vec<u8> {
    let (mut info, len) = match kind {
        CodecKind::Opus05 => (vendor_header(OPUS05_VENDOR_ID, OPUS05_CODEC_ID), OPUS05_INFO_LEN),
        _ => (vendor_header(OPUS_VENDOR_ID, OPUS_CODEC_ID), OPUS_INFO_LEN),
    };
    info.extend_from_slice(tail);
    info.resize(len, 0);
    info
}

/// Opus 05's main direction of the local endpoints: up to stereo (front
/// left + right), 10 / 20 ms, no bit rate limit
fn opus05_caps() -> [u8; 9] {
    opus05_direction(2, 0, OPUS05_LOCATION_STEREO, OPUS05_FRAME_10MS | OPUS05_FRAME_20MS, 0)
}

/// The local endpoint: Opus mono and stereo, 10 and 20 ms; Opus 05 with no
/// return channel, configured by default as PipeWire's stereo
pub(crate) fn local_endpoint(kind: CodecKind) -> LocalEndpoint {
    let config = match kind {
        CodecKind::Opus05 => {
            element(kind, &opus05_direction(2, 1, OPUS05_LOCATION_STEREO, OPUS05_FRAME_10MS, OPUS05_MAX_BITRATE_UNITS))
        }
        _ => element(kind, &[OPUS_CONFIG_DEFAULT]),
    };
    LocalEndpoint { config, ..sink_endpoint(kind) }
}

/// The A2DP sink tool's endpoint: the same capabilities
pub(crate) fn sink_endpoint(kind: CodecKind) -> LocalEndpoint {
    let caps = match kind {
        CodecKind::Opus05 => element(kind, &opus05_caps()),
        _ => element(kind, &[OPUS_CAPS]),
    };
    LocalEndpoint { kind, codec_type: CODEC_TYPE_VENDOR, caps, config: Vec::new() }
}

/// The stream a source configured on the Opus sink endpoint
pub(crate) fn opus_sink_format(info: &[u8]) -> SinkFormat {
    let b = info.get(6).copied().unwrap_or(0);
    let rate = if b & OPUS_FREQ_48000 != 0 { 48000 } else { 0 };
    let channels = match b & (OPUS_CH_MONO | OPUS_CH_STEREO | OPUS_CH_DUAL_MONO) {
        OPUS_CH_MONO => 1,
        OPUS_CH_STEREO | OPUS_CH_DUAL_MONO => 2,
        _ => 0,
    };
    let ms = if b & OPUS_FRAME_20MS != 0 { 20 } else { 10 };
    let mut format = SinkFormat::of_channels(rate, channels);
    format.detail += &format!(", {ms} ms");
    format
}

/// The stream a source configured on the Opus 05 sink endpoint: the main
/// direction's channels (one stream: mono, or stereo as one coupled stream)
pub(crate) fn opus05_sink_format(info: &[u8]) -> Result<SinkFormat, String> {
    match info.get(OPUS05_MAIN).copied().unwrap_or(0) {
        channels @ 3.. => Err(format!("{channels} channels")),
        channels => Ok(SinkFormat::of_channels(48000, channels)),
    }
}

/// Opus: 48 kHz, a frame duration, and mono or stereo (dual mono, two
/// independent channels, is not sent). Opus 05: the music direction with a
/// channel and 10 or 20 ms frames.
pub(crate) fn accept(kind: CodecKind, offer: &Offer) -> Accept {
    if kind == CodecKind::Opus05 {
        let (channels, frames) = (offer.byte(OPUS05_MAIN), offer.byte(OPUS05_MAIN + 6));
        if offer.info.len() < OPUS05_INFO_LEN || channels == 0 || frames & (OPUS05_FRAME_10MS | OPUS05_FRAME_20MS) == 0
        {
            return Accept::Ignored("no music direction with 10 / 20 ms frames");
        }
        tracing::debug!(
            target: LOG_TARGET,
            "caps: Opus 05 SEID {}: {channels} ch, frames 0x{frames:02x}, return channel {}",
            offer.seid,
            opus05_bidi(offer)
        );
        return Accept::Taken;
    }
    let caps = offer.byte(6);
    let usable = offer.info.len() >= OPUS_INFO_LEN
        && caps & OPUS_FREQ_48000 != 0
        && caps & OPUS_FRAME_MASK != 0
        && caps & (OPUS_CH_MONO | OPUS_CH_STEREO) != 0;
    if !usable {
        return Accept::Ignored("no 48 kHz / frame duration / mono or stereo");
    }
    Accept::Taken
}

/// Opus 05: the SEP has a return channel (a duplex SEP)
fn opus05_bidi(offer: &Offer) -> bool {
    offer.byte(OPUS05_BIDI) != 0
}

/// Opus 05: PipeWire offers stereo on its opus_05 SEP and a return channel
/// on its opus_05_duplex SEP: the one without is preferred. Opus: the
/// first.
pub(crate) fn prefer(kind: CodecKind, held: &Offer, new: &Offer) -> bool {
    kind == CodecKind::Opus05 && opus05_bidi(held) && !opus05_bidi(new)
}

/// 48 kHz, both
pub(crate) fn listed() -> Listed {
    Listed { rates: vec![48000], ..Listed::default() }
}

/// Opus 05: no bit rate limit
pub(crate) fn widen(kind: CodecKind, offer: &mut Offer) {
    if kind == CodecKind::Opus05 {
        for b in offer.info.iter_mut().skip(OPUS05_MAIN + 7).take(2) {
            *b = 0;
        }
    }
}

/// Opus: the frame duration (ms) and the channels on the wire for
/// `channels` of input. 20 ms when offered (the only duration Android has
/// a bit rate for; PipeWire prefers it too), else 10 ms. Mono only for mono
/// input to a sink that has it.
pub fn opus_stream(offer: &Offer, channels: u32) -> (u8, u8) {
    let caps = offer.byte(6);
    let frame_ms = if caps & OPUS_FRAME_10MS != 0 && caps & OPUS_FRAME_20MS == 0 { 10 } else { 20 };
    let wire = if channels == 1 && caps & OPUS_CH_MONO != 0 { 1 } else { 2 };
    (frame_ms, wire)
}

/// Opus 05: the frame duration (ms) and the channels on the wire. 10 ms
/// when offered (PipeWire's choice), else 20 ms; stereo unless the sink
/// takes one channel only (mono input is duplicated, as PipeWire's own
/// opus_05 sends stereo)
pub fn opus05_stream(offer: &Offer) -> (u8, u8) {
    let frame_ms = if offer.byte(OPUS05_MAIN + 6) & OPUS05_FRAME_10MS != 0 { 10 } else { 20 };
    (frame_ms, if offer.byte(OPUS05_MAIN) == 1 { 1 } else { 2 })
}

/// Opus 05: the bit rate limit of the configuration, units of 1024 bps:
/// the sink's limit, at most PipeWire's 312 (320 kbps)
pub fn opus05_bitrate_units(offer: &Offer) -> u16 {
    match u16::from_le_bytes([offer.byte(OPUS05_MAIN + 7), offer.byte(OPUS05_MAIN + 8)]) {
        0 => OPUS05_MAX_BITRATE_UNITS,
        b => b.min(OPUS05_MAX_BITRATE_UNITS),
    }
}

/// Opus / Opus 05 encoder parameters for `kind` and `channels` of input:
/// (frame duration in ms, channels on the wire, bit rate limit in bps or
/// 0); zeros for other codecs
pub fn params(kind: CodecKind, offer: &Offer, channels: u32) -> (u8, u8, u32) {
    match kind {
        CodecKind::Opus => {
            let (frame_ms, wire) = opus_stream(offer, channels);
            (frame_ms, wire, 0)
        }
        CodecKind::Opus05 => {
            let (frame_ms, wire) = opus05_stream(offer);
            (frame_ms, wire, u32::from(opus05_bitrate_units(offer)) * OPUS05_BITRATE_UNIT)
        }
        _ => (0, 0, 0),
    }
}

pub(crate) fn configure(kind: CodecKind, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
    if kind == CodecKind::Opus05 {
        // The rate is not in the configuration: 48 kHz is the one PipeWire
        // lists first and the only one BlueCaster encodes
        if setup.sample_rate != 48000 {
            return Err(ConfigError::SampleRate(kind, setup.sample_rate));
        }
        // As PipeWire's select_config / set_channel_conf for opus_05: one
        // frame duration, stereo as one coupled stream at front left +
        // right (mono: one stream, no location), the bit rate limit, no
        // return channel
        let (frame_ms, wire) = opus05_stream(offer);
        let frame = if frame_ms == 10 { OPUS05_FRAME_10MS } else { OPUS05_FRAME_20MS };
        let (coupled, location) = if wire == 2 { (1, OPUS05_LOCATION_STEREO) } else { (0, 0) };
        let direction = opus05_direction(wire, coupled, location, frame, opus05_bitrate_units(offer));
        return Ok(ConfigRequest::Vendor(element(kind, &direction)));
    }
    if setup.sample_rate != 48000 {
        return Err(ConfigError::SampleRate(kind, setup.sample_rate));
    }
    let (frame_ms, wire) = opus_stream(offer, setup.channels);
    let ch = if wire == 1 { OPUS_CH_MONO } else { OPUS_CH_STEREO };
    if offer.byte(6) & ch == 0 {
        return Err(ConfigError::Channels(kind, wire));
    }
    let frame = if frame_ms == 10 { OPUS_FRAME_10MS } else { OPUS_FRAME_20MS };
    let mut info = vendor_header(OPUS_VENDOR_ID, OPUS_CODEC_ID);
    info.push(OPUS_FREQ_48000 | frame | ch);
    Ok(ConfigRequest::Vendor(info))
}
