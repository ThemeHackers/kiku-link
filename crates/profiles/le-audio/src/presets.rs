//! LC3 / QoS presets (v1 le_audio_presets.{h,cpp}).
//!
//! The table holds the BAP 1.0 configurations BlueCaster can use: codec
//! configuration settings (BAP Table 3.12, e.g. "48_2" = 48 kHz, 10 ms, 100
//! octets) combined with a unicast QoS setting (BAP Table 5.2: "_1" low
//! latency, "_2" high reliability), plus GMAP's low-latency settings for a
//! Unicast Game Terminal ("32_1_gr" ... "48_4_gr", GMAP 1.0 Table 3.16:
//! RTN 1, max transport latency 15 ms (7.5 ms frames) / 20 ms (10 ms),
//! presentation delay 10 ms). Every built-in preset is unframed with a
//! presentation delay of 40 ms unless it is a "_gr" one. GMAP's "_gs"
//! settings ("32_1_gs" ... "48_2_gs") are for the microphone direction of a
//! gaming headset (presentation delay 60 ms).
//!
//! v1's table (name, Hz, frame us, octets, RTN, max latency ms, target
//! latency):
//! low latency 16_1_1 .. 48_6_1 (RTN 2 below 48 kHz, 5 at 48 kHz),
//! high reliability 16_2_2, 24_2_2, 32_2_2, 48_2_2 (RTN 13, 95 ms),
//! 48_4_2, 48_6_2 (RTN 13, 100 ms), and the six "_gr" presets.

use le_stream::presets::make;
pub use le_stream::presets::{
    GAME, GAME_CODEC, GAME_CODEC_TWS, GAME_TWS, StreamPreset, VendorCodec, game_preset, game_tws_preset,
};

use crate::defs::{TARGET_LATENCY_BALANCED, TARGET_LATENCY_HIGH_RELIABILITY, TARGET_LATENCY_LOW};

/// Both forms of Game Mode, for a preset table that may plan it
pub fn game_presets() -> [StreamPreset; 2] {
    [game_preset(), game_tws_preset()]
}

/// Game Mode's microphone (developer test, the headset's game codec
/// source record: 16 kHz, one channel): planned next to a Game Mode sink
/// whose SDU interval it shares (one ISO interval for both directions,
/// LE Set CIG Parameters Test), named by [`game_mic_name`]
pub const GAME_MIC: &str = "game_mic_16";

/// The Game Mode microphone preset for a sink SDU interval
pub fn game_mic_name(sink_frame_us: u16) -> String {
    format!("{GAME_MIC}_{sink_frame_us}")
}

/// The Game Mode microphone presets: 16 kHz, one channel, the sink's SDU
/// interval, `octets` per SDU (0: the reference dongle's own), RTN 2,
/// presentation delay 10 ms. 5 ms: 40 octets, 9 ms (the dongle's updated
/// firmware next to its joint-stereo sink, captured 2026-12-11); 6.25 ms:
/// 50 octets, 12 ms (its earlier firmware)
pub fn game_mic_presets(octets: u16) -> [StreamPreset; 2] {
    [(6250u16, 50u16, 12u16), (5000, 40, 9)].map(|(us, default, latency)| StreamPreset {
        presentation_delay_us: 10000,
        vendor: Some(GAME_CODEC_TWS),
        ..make(
            &game_mic_name(us),
            16000,
            us,
            if octets == 0 { default } else { octets },
            2,
            latency,
            TARGET_LATENCY_LOW,
        )
    })
}

/// A manual LC3 preset built field by field (the codec tester's "build any
/// variant" panel): the full QoS under a reserved name, unframed LC3, with the
/// given presentation delay. Added to a plan's table from
/// `bt_api::tuning::custom_presets`.
pub fn custom(
    name: &str,
    rate_hz: u32,
    frame_us: u16,
    octets: u16,
    rtn: u8,
    max_latency_ms: u16,
    presentation_delay_us: u32,
) -> StreamPreset {
    StreamPreset {
        presentation_delay_us,
        ..make(name, rate_hz, frame_us, octets, rtn, max_latency_ms, TARGET_LATENCY_LOW)
    }
}

/// The presets the stream may use, by name: the built-in ones, plus what
/// modules add (v1 stream_presets() / add_stream_preset() /
/// find_stream_preset(), a process-wide table there; one per LE core
/// session here)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetTable {
    presets: Vec<StreamPreset>,
}

impl PresetTable {
    /// The built-in presets (BAP Table 5.2, GMAP Table 3.16)
    pub fn new() -> PresetTable {
        const LL: u8 = TARGET_LATENCY_LOW;
        const HR: u8 = TARGET_LATENCY_HIGH_RELIABILITY;
        const BAL: u8 = TARGET_LATENCY_BALANCED;
        let presets = vec![
            // BAP 1.0 Table 5.2, low latency
            make("16_1_1", 16000, 7500, 30, 2, 8, LL),
            make("16_2_1", 16000, 10000, 40, 2, 10, LL),
            make("24_1_1", 24000, 7500, 45, 2, 8, LL),
            make("24_2_1", 24000, 10000, 60, 2, 10, LL),
            make("32_1_1", 32000, 7500, 60, 2, 8, LL),
            make("32_2_1", 32000, 10000, 80, 2, 10, LL),
            make("48_1_1", 48000, 7500, 75, 5, 15, LL),
            make("48_2_1", 48000, 10000, 100, 5, 20, LL),
            make("48_3_1", 48000, 7500, 90, 5, 15, LL),
            make("48_4_1", 48000, 10000, 120, 5, 20, LL),
            make("48_5_1", 48000, 7500, 117, 5, 15, LL),
            make("48_6_1", 48000, 10000, 155, 5, 20, LL),
            // high reliability (media)
            make("16_2_2", 16000, 10000, 40, 13, 95, HR),
            make("24_2_2", 24000, 10000, 60, 13, 95, HR),
            make("32_2_2", 32000, 10000, 80, 13, 95, HR),
            make("48_2_2", 48000, 10000, 100, 13, 95, HR),
            make("48_4_2", 48000, 10000, 120, 13, 100, HR),
            make("48_6_2", 48000, 10000, 155, 13, 100, HR),
            // GMAP 1.0 Table 3.16, UGG -> UGT (game audio to a gaming
            // headset): RTN 1, max transport latency 15 ms (7.5 ms frames) /
            // 20 ms (10 ms), presentation delay 10 ms. Used by TMAP / GMAP.
            make_gr("32_1_gr", 32000, 7500, 60, 15),
            make_gr("32_2_gr", 32000, 10000, 80, 20),
            make_gr("48_1_gr", 48000, 7500, 75, 15),
            make_gr("48_2_gr", 48000, 10000, 100, 20),
            make_gr("48_3_gr", 48000, 7500, 90, 15),
            make_gr("48_4_gr", 48000, 10000, 120, 20),
            // High-bitrate gaming (vendor dongles extend gaming past the GMAP
            // table's 48_4): same LC3 as 48_5_1 / 48_6_1 but with the GMAP
            // game presentation delay (10 ms) and Game context.
            make_gr("48_5_gr", 48000, 7500, 117, 15),
            make_gr("48_6_gr", 48000, 10000, 155, 20),
            // GMAP 1.0, UGT -> UGG (the gaming headset's microphone): RTN 1,
            // max transport latency 15 ms (7.5 ms frames) / 20 ms (10 ms),
            // presentation delay 60 ms. Written from memory of the GMAP
            // table and Zephyr's gmap_lc3_preset.h (the spec could not be
            // fetched): the 60 ms presentation delay is the least sure value.
            make_gs("16_1_gs", 16000, 7500, 30, 15),
            make_gs("16_2_gs", 16000, 10000, 40, 20),
            make_gs("32_1_gs", 32000, 7500, 60, 15),
            make_gs("32_2_gs", 32000, 10000, 80, 20),
            make_gs("48_1_gs", 48000, 7500, 75, 15),
            make_gs("48_2_gs", 48000, 10000, 100, 20),
            // The rest of the standard BAP catalogue, added for the codec
            // tester (BAP 1.0 Table 5.2). 44.1 kHz ("441_*") is not here: the
            // LC3 encoder takes no 44.1 kHz yet, and those presets need framed
            // ISO PDUs with an SDU interval of 8.163 / 10.884 ms.
            // BAP low latency, 8 kHz (telephony).
            make("8_1_1", 8000, 7500, 26, 2, 8, LL),
            make("8_2_1", 8000, 10000, 30, 2, 10, LL),
            // BAP high reliability, the rest of the set (its 7.5 ms frames and
            // 8 kHz): RTN 13, max transport latency 75 ms (7.5 ms) / 95 ms
            // (10 ms).
            make("8_1_2", 8000, 7500, 26, 13, 75, HR),
            make("8_2_2", 8000, 10000, 30, 13, 95, HR),
            make("16_1_2", 16000, 7500, 30, 13, 75, HR),
            make("24_1_2", 24000, 7500, 45, 13, 75, HR),
            make("32_1_2", 32000, 7500, 60, 13, 75, HR),
            make("48_1_2", 48000, 7500, 75, 13, 75, HR),
            make("48_3_2", 48000, 7500, 90, 13, 75, HR),
            make("48_5_2", 48000, 7500, 117, 13, 75, HR),
            // BAP Balanced ("_3", BAP Table 5.2): RTN 3, max transport latency
            // 15 ms (7.5 ms) / 20 ms (10 ms), CIS only.
            make("16_1_3", 16000, 7500, 30, 3, 15, BAL),
            make("16_2_3", 16000, 10000, 40, 3, 20, BAL),
            make("24_1_3", 24000, 7500, 45, 3, 15, BAL),
            make("24_2_3", 24000, 10000, 60, 3, 20, BAL),
            make("32_1_3", 32000, 7500, 60, 3, 15, BAL),
            make("32_2_3", 32000, 10000, 80, 3, 20, BAL),
        ];
        PresetTable { presets }
    }

    pub fn presets(&self) -> &[StreamPreset] {
        &self.presets
    }

    /// Adds a preset, or replaces the one with the same name
    pub fn add(&mut self, preset: StreamPreset) {
        match self.presets.iter_mut().find(|p| p.name == preset.name) {
            Some(p) => *p = preset,
            None => self.presets.push(preset),
        }
    }

    pub fn find(&self, name: &str) -> Option<&StreamPreset> {
        self.presets.iter().find(|p| p.name == name)
    }
}

impl Default for PresetTable {
    fn default() -> Self {
        PresetTable::new()
    }
}

/// What a stream tries when nothing else is asked for, best first (v1
/// StreamRequest::preset_order)
pub const DEFAULT_PRESET_ORDER: [&str; 6] = ["48_6_2", "48_4_2", "48_2_2", "32_2_2", "24_2_2", "16_2_2"];

/// `order` with the BAP low-latency twin ("_1": 20 ms at most on the
/// radio) of each high-reliability preset ("_2") ahead of the whole list,
/// in the same order; the rest stays behind them as the fallback (issue
/// #86: a MediaTek controller took 48_6_2's 100 ms as a 30 ms ISO interval
/// with three SDUs per burst, which stalled most streams and added ~100 ms)
pub fn low_latency_first(order: &[String]) -> Vec<String> {
    let table = PresetTable::new();
    let mut out: Vec<String> = order
        .iter()
        .filter_map(|n| n.strip_suffix("_2").map(|base| format!("{base}_1")))
        .filter(|n| table.find(n).is_some())
        .collect();
    for n in order {
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// The 48 kHz BAP low-latency presets with 7.5 ms frames, best first
/// ([`short_frames_first`])
pub const SHORT_FRAME_LL_ORDER: [&str; 3] = ["48_5_1", "48_3_1", "48_1_1"];

/// `order` with [`SHORT_FRAME_LL_ORDER`] ahead of its first 48 kHz preset
/// (LC3 LL without a GMAP role: 48_5_1 before 48_6_1). The jitter buffer
/// counts in frames, so 7.5 ms frames play about one frame earlier: issue
/// #828's earbuds played 48_3_gr 6 ms earlier than the 10 ms GMAP presets
/// at the same buffer setting, and 48_3_gr differs from 48_3_1 only in
/// RTN under LC3 LL. Two 117-octet channels also fit one CIS where two of
/// 155 do not (a 251-byte ISO buffer, issue #799). plan_stream skips what
/// the sink PAC records do not allow. Without a 48 kHz preset in `order`:
/// `order` as it is.
pub fn short_frames_first(order: &[String]) -> Vec<String> {
    let Some(at) = order.iter().position(|n| n.starts_with("48_")) else {
        return order.to_vec();
    };
    let mut out: Vec<String> = order[..at].to_vec();
    out.extend(SHORT_FRAME_LL_ORDER.iter().map(|s| s.to_string()));
    for n in &order[at..] {
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// The microphone of a conversational stream, best first: low latency, at
/// most 32 kHz (plan_stream tries those with the sink preset's frame
/// duration first)
pub const DEFAULT_SOURCE_PRESET_ORDER: [&str; 6] = ["32_2_1", "32_1_1", "24_2_1", "24_1_1", "16_2_1", "16_1_1"];

/// The GMAP game microphone (`_gs`) preset name for a live source link's rate
/// (Hz) and frame duration (µs): `16_2_gs` for 16 kHz / 10 ms, `48_1_gs` for
/// 48 kHz / 7.5 ms. `None` when they do not match a `_gs` setting. The inverse
/// of reading a `_gs` preset — used to name the microphone pairing a duplex
/// actually negotiated, from the voice link's rate and frame.
pub fn gs_name(rate_hz: u32, frame_us: u32) -> Option<String> {
    let khz = match rate_hz {
        16000 => 16,
        32000 => 32,
        48000 => 48,
        _ => return None,
    };
    let form = match frame_us {
        7500 => 1,
        10000 => 2,
        _ => return None,
    };
    Some(format!("{khz}_{form}_gs"))
}

/// The GMAP game microphone (`_gs`) to pair with a game sink (`_gr`) in a
/// duplex: one CIG shares the SDU interval, so the microphone takes the
/// sink's frame duration (odd frame number = 7.5 ms -> `_gs` form 1, even =
/// 10 ms -> form 2), at the sink's rate where the `_gs` table has it (32 or
/// 48 kHz), else 48 kHz. `None` when `sink` is not a `_gr` preset.
pub fn game_mic_for(sink: &str) -> Option<&'static str> {
    let sink = sink.strip_suffix("_gr")?;
    let mut it = sink.split('_');
    let rate: u32 = it.next()?.parse().ok()?;
    let frame: u32 = it.next()?.parse().ok()?;
    let short = frame % 2 == 1;
    match (rate, short) {
        (32, true) => Some("32_1_gs"),
        (32, false) => Some("32_2_gs"),
        (_, true) => Some("48_1_gs"),
        (_, false) => Some("48_2_gs"),
    }
}

/// A GMAP low-latency setting: unframed, RTN 1, presentation delay 10 ms
fn make_gr(name: &str, hz: u32, frame_us: u16, octets: u16, latency_ms: u16) -> StreamPreset {
    StreamPreset { presentation_delay_us: 10000, ..make(name, hz, frame_us, octets, 1, latency_ms, TARGET_LATENCY_LOW) }
}

/// A GMAP game-source setting (the headset's microphone): unframed, RTN 1,
/// presentation delay 60 ms
fn make_gs(name: &str, hz: u32, frame_us: u16, octets: u16, latency_ms: u16) -> StreamPreset {
    StreamPreset { presentation_delay_us: 60000, ..make(name, hz, frame_us, octets, 1, latency_ms, TARGET_LATENCY_LOW) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defs::TARGET_LATENCY_BALANCED;

    #[test]
    fn low_latency_first_puts_the_bap_twins_ahead() {
        let default: Vec<String> = DEFAULT_PRESET_ORDER.iter().map(|s| s.to_string()).collect();
        let order = low_latency_first(&default);
        assert_eq!(
            order,
            [
                "48_6_1", "48_4_1", "48_2_1", "32_2_1", "24_2_1", "16_2_1", "48_6_2", "48_4_2", "48_2_2", "32_2_2",
                "24_2_2", "16_2_2"
            ]
        );
        let table = PresetTable::new();
        for n in &order[..6] {
            let p = table.find(n).unwrap();
            assert!(p.max_transport_latency_ms <= 20, "{n}");
        }
        // Applied twice: the same; names without a twin stay where they are
        assert_eq!(low_latency_first(&order), order);
        let gr = vec!["48_3_gr".to_string(), "48_2_2".to_string()];
        assert_eq!(low_latency_first(&gr), ["48_2_1", "48_3_gr", "48_2_2"]);
    }

    #[test]
    fn short_frames_first_puts_7_5_ms_ahead_of_48_6_1() {
        let v = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // LC3 LL's order without a GMAP role (issue #828)
        let ll = low_latency_first(&v(&DEFAULT_PRESET_ORDER));
        let order = short_frames_first(&ll);
        assert_eq!(order[..6], v(&["48_5_1", "48_3_1", "48_1_1", "48_6_1", "48_4_1", "48_2_1"])[..]);
        // Nothing lost, nothing twice
        assert!(ll.iter().all(|n| order.contains(n)));
        assert_eq!(order.len(), ll.len() + 3);
        // Applied twice: the same
        assert_eq!(short_frames_first(&order), order);
        // Each one 48 kHz, 7.5 ms, BAP low latency (RTN 5, 15 ms)
        let table = PresetTable::new();
        for n in SHORT_FRAME_LL_ORDER {
            let p = table.find(n).unwrap();
            assert_eq!((p.sampling_hz, p.frame_us, p.rtn, p.max_transport_latency_ms), (48000, 7500, 5, 15), "{n}");
        }
        // Ahead of the first 48 kHz one, after anything before it
        assert_eq!(
            short_frames_first(&v(&["48_3_gr", "48_6_1"])),
            v(&["48_5_1", "48_3_1", "48_1_1", "48_3_gr", "48_6_1"])
        );
        assert_eq!(
            short_frames_first(&v(&["32_2_1", "48_6_1"])),
            v(&["32_2_1", "48_5_1", "48_3_1", "48_1_1", "48_6_1"])
        );
        // No 48 kHz preset: unchanged
        assert_eq!(short_frames_first(&v(&["32_2_1", "16_2_1"])), v(&["32_2_1", "16_2_1"]));
    }

    /// v1's table (le_audio_presets.cpp at b819893), written out field by
    /// field: name, Hz, frame us, octets, target latency, framing, RTN,
    /// max transport latency ms, presentation delay us
    type Row = (&'static str, u32, u16, u16, u8, u8, u8, u16, u32);
    const V1: [Row; 24] = [
        ("16_1_1", 16000, 7500, 30, 1, 0, 2, 8, 40000),
        ("16_2_1", 16000, 10000, 40, 1, 0, 2, 10, 40000),
        ("24_1_1", 24000, 7500, 45, 1, 0, 2, 8, 40000),
        ("24_2_1", 24000, 10000, 60, 1, 0, 2, 10, 40000),
        ("32_1_1", 32000, 7500, 60, 1, 0, 2, 8, 40000),
        ("32_2_1", 32000, 10000, 80, 1, 0, 2, 10, 40000),
        ("48_1_1", 48000, 7500, 75, 1, 0, 5, 15, 40000),
        ("48_2_1", 48000, 10000, 100, 1, 0, 5, 20, 40000),
        ("48_3_1", 48000, 7500, 90, 1, 0, 5, 15, 40000),
        ("48_4_1", 48000, 10000, 120, 1, 0, 5, 20, 40000),
        ("48_5_1", 48000, 7500, 117, 1, 0, 5, 15, 40000),
        ("48_6_1", 48000, 10000, 155, 1, 0, 5, 20, 40000),
        ("16_2_2", 16000, 10000, 40, 3, 0, 13, 95, 40000),
        ("24_2_2", 24000, 10000, 60, 3, 0, 13, 95, 40000),
        ("32_2_2", 32000, 10000, 80, 3, 0, 13, 95, 40000),
        ("48_2_2", 48000, 10000, 100, 3, 0, 13, 95, 40000),
        ("48_4_2", 48000, 10000, 120, 3, 0, 13, 100, 40000),
        ("48_6_2", 48000, 10000, 155, 3, 0, 13, 100, 40000),
        ("32_1_gr", 32000, 7500, 60, 1, 0, 1, 15, 10000),
        ("32_2_gr", 32000, 10000, 80, 1, 0, 1, 20, 10000),
        ("48_1_gr", 48000, 7500, 75, 1, 0, 1, 15, 10000),
        ("48_2_gr", 48000, 10000, 100, 1, 0, 1, 20, 10000),
        ("48_3_gr", 48000, 7500, 90, 1, 0, 1, 15, 10000),
        ("48_4_gr", 48000, 10000, 120, 1, 0, 1, 20, 10000),
    ];
    /// High-bitrate gaming presets added past the GMAP table (not in v1),
    /// placed right after the v1 `_gr` block
    const GR_EXTRA: [Row; 2] =
        [("48_5_gr", 48000, 7500, 117, 1, 0, 1, 15, 10000), ("48_6_gr", 48000, 10000, 155, 1, 0, 1, 20, 10000)];
    /// Added for the microphone (not in v1)
    const GS: [Row; 6] = [
        ("16_1_gs", 16000, 7500, 30, 1, 0, 1, 15, 60000),
        ("16_2_gs", 16000, 10000, 40, 1, 0, 1, 20, 60000),
        ("32_1_gs", 32000, 7500, 60, 1, 0, 1, 15, 60000),
        ("32_2_gs", 32000, 10000, 80, 1, 0, 1, 20, 60000),
        ("48_1_gs", 48000, 7500, 75, 1, 0, 1, 15, 60000),
        ("48_2_gs", 48000, 10000, 100, 1, 0, 1, 20, 60000),
    ];
    /// BAP low latency 8 kHz, added for the codec tester (not in v1).
    const LL_EXTRA: [Row; 2] =
        [("8_1_1", 8000, 7500, 26, 1, 0, 2, 8, 40000), ("8_2_1", 8000, 10000, 30, 1, 0, 2, 10, 40000)];
    /// BAP high reliability, the rest of the set, added for the tester.
    const HR_EXTRA: [Row; 8] = [
        ("8_1_2", 8000, 7500, 26, 3, 0, 13, 75, 40000),
        ("8_2_2", 8000, 10000, 30, 3, 0, 13, 95, 40000),
        ("16_1_2", 16000, 7500, 30, 3, 0, 13, 75, 40000),
        ("24_1_2", 24000, 7500, 45, 3, 0, 13, 75, 40000),
        ("32_1_2", 32000, 7500, 60, 3, 0, 13, 75, 40000),
        ("48_1_2", 48000, 7500, 75, 3, 0, 13, 75, 40000),
        ("48_3_2", 48000, 7500, 90, 3, 0, 13, 75, 40000),
        ("48_5_2", 48000, 7500, 117, 3, 0, 13, 75, 40000),
    ];
    /// BAP Balanced ("_3"), added for the tester.
    const BALANCED: [Row; 6] = [
        ("16_1_3", 16000, 7500, 30, 2, 0, 3, 15, 40000),
        ("16_2_3", 16000, 10000, 40, 2, 0, 3, 20, 40000),
        ("24_1_3", 24000, 7500, 45, 2, 0, 3, 15, 40000),
        ("24_2_3", 24000, 10000, 60, 2, 0, 3, 20, 40000),
        ("32_1_3", 32000, 7500, 60, 2, 0, 3, 15, 40000),
        ("32_2_3", 32000, 10000, 80, 2, 0, 3, 20, 40000),
    ];

    #[test]
    fn table_equals_v1() {
        let t = PresetTable::new();
        assert_eq!(
            t.presets().len(),
            V1.len() + GR_EXTRA.len() + GS.len() + LL_EXTRA.len() + HR_EXTRA.len() + BALANCED.len()
        );
        for (p, &(name, hz, frame_us, octets, tl, framing, rtn, latency, pd)) in t.presets()[V1.len()..]
            .iter()
            .zip(GR_EXTRA.iter().chain(GS.iter()).chain(LL_EXTRA.iter()).chain(HR_EXTRA.iter()).chain(BALANCED.iter()))
        {
            assert_eq!(
                (p.name.as_str(), p.sampling_hz, p.frame_us, p.octets, p.target_latency, p.framing, p.rtn),
                (name, hz, frame_us, octets, tl, framing, rtn)
            );
            assert_eq!((p.max_transport_latency_ms, p.presentation_delay_us), (latency, pd));
        }
        for name in DEFAULT_SOURCE_PRESET_ORDER {
            assert!(t.find(name).is_some_and(|p| p.sampling_hz <= 32000), "{name}");
        }
        for (p, &(name, hz, frame_us, octets, tl, framing, rtn, latency, pd)) in t.presets().iter().zip(V1.iter()) {
            assert_eq!(
                (p.name.as_str(), p.sampling_hz, p.frame_us, p.octets, p.target_latency),
                (name, hz, frame_us, octets, tl)
            );
            assert_eq!(
                (p.framing, p.rtn, p.max_transport_latency_ms, p.presentation_delay_us),
                (framing, rtn, latency, pd)
            );
        }
        for name in DEFAULT_PRESET_ORDER {
            assert!(t.find(name).is_some(), "{name}");
        }
        assert_eq!(PresetTable::default(), t);
    }

    #[test]
    fn game_mic_pairs_a_frame_matched_source() {
        let t = PresetTable::new();
        // Every _gr sink pairs with a _gs the table has, of the same frame
        // duration (so sink and microphone fit one CIG).
        for sink in ["48_6_gr", "48_5_gr", "48_4_gr", "48_3_gr", "48_2_gr", "48_1_gr", "32_2_gr", "32_1_gr"] {
            let mic = game_mic_for(sink).unwrap_or_else(|| panic!("no mic for {sink}"));
            let (s, m) = (t.find(sink).unwrap(), t.find(mic).unwrap());
            assert_eq!(s.frame_us, m.frame_us, "{sink} -> {mic}");
        }
        assert_eq!(game_mic_for("48_6_gr"), Some("48_2_gs"));
        assert_eq!(game_mic_for("48_5_gr"), Some("48_1_gs"));
        assert_eq!(game_mic_for("32_1_gr"), Some("32_1_gs"));
        // Not a game sink: no pairing.
        assert_eq!(game_mic_for("48_4_1"), None);
        assert_eq!(game_mic_for("48_2_gs"), None);
    }

    #[test]
    fn derived_values() {
        let t = PresetTable::new();
        let p = t.find("48_6_2").unwrap();
        assert_eq!((p.sdu_interval_us(), p.kbps_per_channel()), (10000, 124));
        let p = t.find("48_3_gr").unwrap();
        assert_eq!((p.sdu_interval_us(), p.kbps_per_channel()), (7500, 96));
        assert_eq!(t.find("16_2_1").unwrap().kbps_per_channel(), 32);
        assert!(t.find("48_6_3").is_none());
    }

    #[test]
    fn add_or_replace() {
        let mut t = PresetTable::new();
        let n = t.presets().len();
        let mut p = t.find("48_2_2").unwrap().clone();
        p.rtn = 7;
        t.add(p);
        assert_eq!(t.presets().len(), n);
        assert_eq!(t.find("48_2_2").unwrap().rtn, 7);
        p = make("48_2_x", 48000, 10000, 100, 4, 50, TARGET_LATENCY_BALANCED);
        t.add(p.clone());
        assert_eq!(t.presets().len(), n + 1);
        assert_eq!(t.find("48_2_x"), Some(&p));
    }
}
