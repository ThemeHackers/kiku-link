//! A stream's codec configuration and QoS settings ([`StreamPreset`]), and
//! Game Mode's presets. The table of the BAP / GMAP presets and the order
//! they are tried in are in le-audio's `presets`.

use crate::defs::TARGET_LATENCY_LOW;

/// One preset (v1 struct StreamPreset)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamPreset {
    /// e.g. "48_2_2"
    pub name: String,
    pub sampling_hz: u32,
    /// 10000 or 7500
    pub frame_us: u16,
    /// Per codec frame and channel
    pub octets: u16,
    /// TARGET_LATENCY_* (Config Codec)
    pub target_latency: u8,
    /// 0 unframed
    pub framing: u8,
    /// Retransmission number
    pub rtn: u8,
    pub max_transport_latency_ms: u16,
    pub presentation_delay_us: u32,
    /// A vendor codec in place of LC3; None: LC3
    pub vendor: Option<VendorCodec>,
}

/// A vendor codec of a preset: its Codec_ID and the vendor LTV types its
/// Codec Specific Configuration uses for the sampling frequency and the
/// channel allocation (octets per frame keep the standard type)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorCodec {
    /// Coding format 0xFF, company (LE), vendor codec (LE)
    pub codec_id: [u8; 5],
    pub sampling_ltv: u8,
    pub allocation_ltv: u8,
    /// The short name for the log, e.g. "Game Mode"
    pub name: &'static str,
    /// One codec frame carries both channels: a stereo device gets one
    /// ASE with both locations and one frame per SDU (the game codec as
    /// the reference dongle streams it since its firmware update)
    pub joint_stereo: bool,
}

/// Game Mode (vendor codec, experimental): the game codec of
/// LE Audio gaming dongles, as the reference dongle configures it
/// (captured with tools/emu/lea_probe.py): company 0x000A codec 0x0002,
/// vendor LTVs 0x81 (sampling frequency, BAP codes) and 0x83 (channel
/// allocation)
pub const GAME_CODEC: VendorCodec = VendorCodec {
    codec_id: [0xFF, 0x0A, 0x00, 0x02, 0x00],
    sampling_ltv: 0x81,
    allocation_ltv: 0x83,
    name: "Game Mode",
    joint_stereo: true,
};

/// Game Mode's one-channel frames, for earbuds that list the codec with
/// one channel per ASE (true wireless, e.g. Aurvana Ace 3)
pub const GAME_CODEC_TWS: VendorCodec = VendorCodec { joint_stereo: false, ..GAME_CODEC };

/// Game Mode's preset name, either form (the UI and a device's profile
/// name this one)
pub const GAME: &str = "game_48";
/// Game Mode's one-channel form: planned in place of [`GAME`] for earbuds
/// that take one channel per ASE, never listed on its own
pub const GAME_TWS: &str = "game_48_tws";

impl VendorCodec {
    /// Game Mode, either form
    pub fn is_game(&self) -> bool {
        self.codec_id == GAME_CODEC.codec_id
    }
}

/// The game codec preset of the reference dongle (firmware updated 2026-12-07; for
/// earbuds of one channel per ASE it sends [`game_tws_preset`]): 48 kHz, 5 ms SDUs of 205 octets
/// carrying both channels (five 41-byte blocks), low latency, RTN 2, 5 ms,
/// presentation delay 10 ms. Not in le-audio's `PresetTable::new` list and never
/// planned on its own: asked for by name (a device's own preset, or
/// `--le-preset`), encoded by the le-game-codec crate's encoder (a build with the
/// le-game-codec feature) or sent
/// from a developer replay of captured frames.
pub fn game_preset() -> StreamPreset {
    StreamPreset {
        presentation_delay_us: 10000,
        vendor: Some(GAME_CODEC),
        ..make(GAME, 48000, 5000, 205, 2, 5, TARGET_LATENCY_LOW)
    }
}

/// Game Mode for earbuds of one channel per ASE, as the reference dongle streams it
/// to them: one 108-octet frame per earbud and 6.25 ms (138 kbit/s each),
/// RTN 2, 7 ms, presentation delay 13 ms (the dongle's setting for true
/// wireless earbuds; with its usual 10 ms they distort)
pub fn game_tws_preset() -> StreamPreset {
    StreamPreset {
        presentation_delay_us: 13000,
        vendor: Some(GAME_CODEC_TWS),
        ..make(GAME_TWS, 48000, 6250, 108, 2, 7, TARGET_LATENCY_LOW)
    }
}

impl StreamPreset {
    /// One frame per SDU: the SDU interval is the frame duration
    pub fn sdu_interval_us(&self) -> u32 {
        self.frame_us as u32
    }

    /// The codec for the log, e.g. "LC3" or "Game Mode"
    pub fn codec_name(&self) -> &'static str {
        self.vendor.map_or("LC3", |v| v.name)
    }

    /// Codec_ID of Config Codec
    pub fn codec_id(&self) -> [u8; 5] {
        self.vendor.map_or([crate::defs::CODING_FORMAT_LC3, 0, 0, 0, 0], |v| v.codec_id)
    }

    /// The frame duration for the log, e.g. "7.5" or "10" (ms)
    pub fn frame_ms(&self) -> String {
        let us = u32::from(self.frame_us);
        if us.is_multiple_of(1000) { (us / 1000).to_string() } else { format!("{}", f64::from(us) / 1000.0) }
    }

    /// Bit rate of one channel
    pub fn kbps_per_channel(&self) -> u32 {
        self.octets as u32 * 8 * 1000 / self.frame_us as u32
    }
}

/// A BAP preset: unframed, presentation delay 40 ms
pub fn make(
    name: &str,
    hz: u32,
    frame_us: u16,
    octets: u16,
    rtn: u8,
    latency_ms: u16,
    target_latency: u8,
) -> StreamPreset {
    StreamPreset {
        name: name.to_string(),
        sampling_hz: hz,
        frame_us,
        octets,
        target_latency,
        framing: 0,
        rtn,
        max_transport_latency_ms: latency_ms,
        presentation_delay_us: 40000,
        vendor: None,
    }
}
