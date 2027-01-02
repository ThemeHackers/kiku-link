//! The codec tester's tree: the catalogue of codecs and LC3 presets a device
//! can be tested against, grouped by type (classic A2DP, voice/call, LE Audio),
//! each node coloured by its rollup verdict and flagged *known* (has a recorded
//! result) for the Declared|All filter. Pure over `ipc` types; see
//! `app/src/crates/core/src/codec-tester-design.md`.
//!
//! The catalogue mirrors `codec::CodecKind::ALL` (classic + voice keys) and
//! `le_audio::presets::PresetTable` (LC3 presets by branch). ui-model depends
//! only on `ipc`, so those lists are kept here by hand — keep them in step with
//! those crates when a codec or preset is added.

use ipc::CodecTestStore;

use crate::view::codec_test::{RollupColor, classic_rollup, lc3_mic_rollup, lc3_rollup, voice_rollup};

/// What a leaf tests: a specific classic codec, voice codec, or LC3 preset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestTarget {
    /// Classic A2DP codec, by its `codec::CodecKind` key.
    Classic(String),
    /// Classic voice/call codec, by key (`cvsd`, `msbc`, `lc3_swb`).
    Voice(String),
    /// LE Audio LC3 preset, by name; `mic` marks the microphone (source) side,
    /// `game` the GMAP game-mode branch. `mic_preset` names the source
    /// (microphone) preset paired with the sink in a duplex cell of the sink×mic
    /// matrix; `None` keeps the automatic pairing.
    Lc3 { preset: String, mic: bool, game: bool, mic_preset: Option<String> },
    /// A profile listed for completeness but not testable yet (no force path):
    /// the 44.1 kHz BAP presets, which the LC3 encoder cannot encode yet. The
    /// leaf shows but cannot be forced.
    Stub,
}

/// Decode an LC3 preset name (`rate_frame[_class]`) into a short human line
/// with the latency broken into its three parts and their sum, e.g. `48_6_2`
/// -> "48 kHz · 10 ms · 124 kbps · 150 ms (10+100+40)": the codec frame, the
/// max transport latency and the presentation delay add up to the figure
/// before the brackets. `None` for an unknown shape.
pub fn preset_detail(preset: &str) -> Option<String> {
    let (rate, _) = preset_rate_frame(preset)?;
    Some(match (preset_parts(preset), preset_qos(preset)) {
        (Some((r, dur, kbps)), Some((mtl, pd))) => {
            let total = dur.parse::<f64>().unwrap_or(0.0) + f64::from(mtl + pd);
            format!("{r} kHz · {dur} ms · {kbps} kbps · {} ms ({dur}+{mtl}+{pd})", fmt_ms(total))
        }
        (Some((r, dur, kbps)), None) => format!("{r} kHz · {dur} ms · {kbps} kbps"),
        // A rate that parses but no known frame shape: the rate alone.
        _ => format!("{rate} kHz"),
    })
}

/// An LC3 preset's `(rate kHz, frame-duration label, kbps)` from the BAP/GMAP
/// preset table (octets by rate and frame number; the frame number's parity
/// gives the duration). `None` for an unknown shape. Shared by `preset_detail`
/// and `duplex_detail` so a sink and its microphone format from one source.
fn preset_parts(preset: &str) -> Option<(u32, &'static str, u32)> {
    let (rate, frame) = preset_rate_frame(preset)?;
    let octets: u32 = match (rate, frame) {
        (8, 1) => 26,
        (8, 2) => 30,
        (16, 1) => 30,
        (16, 2) => 40,
        (24, 1) => 45,
        (24, 2) => 60,
        (32, 1) => 60,
        (32, 2) => 80,
        (48, 1) => 75,
        (48, 2) => 100,
        (48, 3) => 90,
        (48, 4) => 120,
        (48, 5) => 117,
        (48, 6) => 155,
        _ => return None,
    };
    let (dur, dur_tenths) = if frame % 2 == 1 { ("7.5", 75) } else { ("10", 100) };
    // kbps = octets * 8 bits / frame-ms; integer-exact with ms in tenths.
    Some((rate, dur, octets * 8 * 10 / dur_tenths))
}

/// A preset's QoS latency in ms: `(max transport latency, presentation delay)`,
/// hand-mirrored from the BAP/GMAP tables (like the octet map above). With the
/// codec frame duration these are the three parts of the latency shown in a
/// preset's detail. `None` for an unknown shape. CIS values are used (the
/// tester streams unicast).
fn preset_qos(preset: &str) -> Option<(u32, u32)> {
    let (rate, frame) = preset_rate_frame(preset)?;
    let short = frame % 2 == 1; // odd frame number = 7.5 ms, even = 10 ms
    let (mtl, pd) = match preset.rsplit('_').next()? {
        // BAP low latency: 8 / 10 ms below 48 kHz, 15 / 20 ms at 48 kHz.
        "1" => (if rate >= 48 { max_tl(short, 15, 20) } else { max_tl(short, 8, 10) }, 40),
        // BAP high reliability (RTN 13): 75 ms at 7.5 ms; 95 ms at 10 ms, but
        // 100 ms for the 48 kHz high-octet members (48_4 / 48_6).
        "2" => (
            if short {
                75
            } else if rate >= 48 && frame != 2 {
                100
            } else {
                95
            },
            40,
        ),
        // BAP Balanced: 15 / 20 ms, presentation delay 40 ms.
        "3" => (max_tl(short, 15, 20), 40),
        // GMAP render (_gr): 15 / 20 ms, presentation delay 10 ms.
        "gr" => (max_tl(short, 15, 20), 10),
        // GMAP microphone (_gs): 15 / 20 ms, presentation delay 60 ms.
        "gs" => (max_tl(short, 15, 20), 60),
        _ => return None,
    };
    Some((mtl, pd))
}

/// `short_ms` for a 7.5 ms frame, `long_ms` for a 10 ms frame.
fn max_tl(short: bool, short_ms: u32, long_ms: u32) -> u32 {
    if short { short_ms } else { long_ms }
}

/// A millisecond count without a trailing `.0` ("40", "62.5").
fn fmt_ms(x: f64) -> String {
    if x.fract() == 0.0 { format!("{}", x as u64) } else { format!("{x}") }
}

/// One row of the tester tree, flattened with `depth` for indentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecNode {
    /// Stable id, e.g. `classic`, `classic/ldac`, `le/media`, `le/media/48_6_2`.
    pub id: String,
    /// Display label.
    pub label: String,
    /// 0 = type, 1 = leaf or LE sub-branch, 2 = LE leaf.
    pub depth: u8,
    /// A branch header (a future Sweep target) rather than an actionable leaf.
    pub branch: bool,
    /// The rollup colour across the device's scans (the sink direction).
    pub color: RollupColor,
    /// For a game-duplex leaf (microphone active), the microphone (source)
    /// direction's own rollup colour, beside `color` (the sink). `None` for
    /// every other node — only the duplex leaves carry a second direction.
    pub mic_color: Option<RollupColor>,
    /// Has a recorded result (colour is not grey): what the Declared filter keeps.
    pub known: bool,
    /// A short characteristics line shown dimmed after the label (LC3 presets);
    /// empty when there is none.
    pub detail: String,
    /// For a leaf: what pressing Test checks. `None` for a branch.
    pub target: Option<TestTarget>,
}

/// Classic A2DP codecs: (key, display name, developer-only). Order is highest
/// sound quality first, then the manual-only codecs. Mirror of
/// `codec::CodecKind` (`key()` / `name()` / `developer_only()`).
const CLASSIC: &[(&str, &str, bool)] = &[
    ("ldac", "LDAC", false),
    ("lhdcv5", "LHDC V5", false),
    ("aptxad", "aptX Adaptive", false),
    ("opus", "Opus", false),
    ("aptxhd", "aptX HD", false),
    ("aptx", "aptX", false),
    ("aptxll", "aptX Low Latency", false),
    ("aac", "AAC", false),
    ("sbcxq", "SBC XQ", false),
    ("sbc", "SBC", false),
    ("faststream", "FastStream", false),
    ("opus05", "Opus 05", true),
    ("ssc", "SSC", true),
];

/// The display name of a classic A2DP codec by its key (mirrors
/// `codec::CodecKind::name`), for matching a live stream's reported codec
/// against a test target. `None` for an unknown key.
pub fn classic_codec_name(key: &str) -> Option<&'static str> {
    CLASSIC.iter().find(|(k, _, _)| *k == key).map(|(_, name, _)| *name)
}

/// Classic voice/call codecs: (key, display name). No tunable options.
const VOICE: &[(&str, &str)] = &[("cvsd", "CVSD"), ("msbc", "mSBC"), ("lc3_swb", "LC3-SWB")];

/// LE Audio LC3 high-reliability presets (BAP "_2"), best first. The full
/// BAP Table 5.2 HR set: 48/32/24/16/8 kHz at 10 ms and 7.5 ms.
const LE_MEDIA: &[&str] = &[
    "48_6_2", "48_5_2", "48_4_2", "48_3_2", "48_2_2", "48_1_2", "32_2_2", "32_1_2", "24_2_2", "24_1_2", "16_2_2",
    "16_1_2", "8_2_2", "8_1_2",
];
/// LE Audio LC3 low-latency presets (BAP "_1"), best first.
const LE_LOWLAT: &[&str] = &[
    "48_6_1", "48_5_1", "48_4_1", "48_3_1", "48_2_1", "48_1_1", "32_2_1", "32_1_1", "24_2_1", "24_1_1", "16_2_1",
    "16_1_1", "8_2_1", "8_1_1",
];
/// LE Audio LC3 Balanced presets (BAP "_3": RTN 3, CIS only), best first.
const LE_BALANCED: &[&str] = &["32_2_3", "32_1_3", "24_2_3", "24_1_3", "16_2_3", "16_1_3"];
/// LE Audio game-mode presets (GMAP): to the headset (`_gr`) and its mic (`_gs`).
const LE_GAME: &[&str] = &[
    "48_6_gr", "48_5_gr", "48_4_gr", "48_3_gr", "48_2_gr", "48_1_gr", "32_2_gr", "32_1_gr", "48_2_gs", "48_1_gs",
    "32_2_gs", "32_1_gs",
];
/// LE Audio microphone (source) presets.
const LE_MIC: &[&str] = &["32_2_1", "32_1_1", "24_2_1", "24_1_1", "16_2_1", "16_1_1"];
/// LE Audio game sinks (`_gr`) tested in duplex, with a game microphone active.
const LE_GAME_DUPLEX_SINKS: &[&str] =
    &["48_6_gr", "48_5_gr", "48_4_gr", "48_3_gr", "48_2_gr", "48_1_gr", "32_2_gr", "32_1_gr"];
/// GMAP game microphone (`_gs`) presets a duplex sink can be paired with.
const LE_GAME_MICS: &[&str] = &["16_1_gs", "16_2_gs", "32_1_gs", "32_2_gs", "48_1_gs", "48_2_gs"];
/// BAP Low Latency (`_1`) conversational duplex pairs `(sink, mic)`, taken
/// verbatim from the reference (not a frame rule — the set is irregular, e.g.
/// the 16 kHz sink with a 32 kHz microphone). The 48 kHz sinks render Media
/// alongside the Conversational call; the rest are Conversational.
const LE_LOWLAT_DUPLEX: &[(&str, &str)] = &[
    ("16_1_1", "16_1_1"),
    ("16_2_1", "16_2_1"),
    ("16_1_1", "32_1_1"),
    ("16_2_1", "32_2_1"),
    ("24_1_1", "16_1_1"),
    ("24_2_1", "16_2_1"),
    ("24_1_1", "24_1_1"),
    ("24_2_1", "24_2_1"),
    ("32_1_1", "16_1_1"),
    ("32_2_1", "16_2_1"),
    ("32_1_1", "24_1_1"),
    ("32_2_1", "24_2_1"),
    ("32_1_1", "32_1_1"),
    ("32_2_1", "32_2_1"),
    ("48_1_1", "16_1_1"),
    ("48_2_1", "16_2_1"),
    ("48_1_1", "24_1_1"),
    ("48_2_1", "24_2_1"),
    ("48_1_1", "32_1_1"),
    ("48_2_1", "32_2_1"),
    ("48_1_1", "48_1_1"),
    ("48_2_1", "48_2_1"),
    ("48_3_1", "16_1_1"),
    ("48_4_1", "16_2_1"),
    ("48_3_1", "24_1_1"),
    ("48_4_1", "24_2_1"),
    ("48_3_1", "32_1_1"),
    ("48_4_1", "32_2_1"),
    ("48_3_1", "48_1_1"),
    ("48_4_1", "48_2_1"),
    ("48_5_1", "16_1_1"),
    ("48_6_1", "16_2_1"),
    ("48_5_1", "24_1_1"),
    ("48_6_1", "24_2_1"),
    ("48_5_1", "32_1_1"),
    ("48_6_1", "32_2_1"),
    ("48_5_1", "48_1_1"),
    ("48_6_1", "48_2_1"),
];
/// BAP Balanced (`_3`) conversational duplex pairs `(sink, mic)`, verbatim from
/// the reference: each `_3` sink with every same-frame `_3` microphone of no
/// higher rate. Conversational.
const LE_BALANCED_DUPLEX: &[(&str, &str)] = &[
    ("16_1_3", "16_1_3"),
    ("16_2_3", "16_2_3"),
    ("24_1_3", "16_1_3"),
    ("24_2_3", "16_2_3"),
    ("24_1_3", "24_1_3"),
    ("24_2_3", "24_2_3"),
    ("32_1_3", "16_1_3"),
    ("32_2_3", "16_2_3"),
    ("32_1_3", "24_1_3"),
    ("32_2_3", "24_2_3"),
    ("32_1_3", "32_1_3"),
    ("32_2_3", "32_2_3"),
];

/// Parse an LC3 preset name into `(rate kHz, frame number)`; `None` for an
/// unknown shape.
fn preset_rate_frame(name: &str) -> Option<(u32, u32)> {
    let mut it = name.split('_');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// The GMAP sink×mic duplex pairs: each `_gr` sink paired with every `_gs`
/// microphone that shares its frame duration (odd frame number = 7.5 ms = `_gs`
/// form 1, even = 10 ms = form 2) and whose rate does not exceed the sink's.
/// One CIG shares the SDU interval, so the frame durations must match; the rate
/// of each direction is independent (BAP/GMAP tables), which gives the matrix
/// 48/48, 48/32, 48/16, 32/32, 32/16, … This mirrors the engine's pairing and
/// extends `game_mic_for` (one default mic) to the full set.
fn game_duplex_pairs() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for &sink in LE_GAME_DUPLEX_SINKS {
        let Some((s_rate, s_frame)) = preset_rate_frame(sink) else { continue };
        let s_short = s_frame % 2 == 1;
        for &mic in LE_GAME_MICS {
            let Some((m_rate, m_frame)) = preset_rate_frame(mic) else { continue };
            if (m_frame % 2 == 1) == s_short && m_rate <= s_rate {
                out.push((sink, mic));
            }
        }
    }
    sort_pairs_desc(&mut out);
    out
}

/// Order duplex `(sink, mic)` pairs biggest-first, in place: by sink rate, then
/// sink config index, then mic rate, then mic config — all descending, so the
/// list reads 48/48 … 16/16 and matches the best-first order of the sink-only
/// branches. The config index is the middle number (`48_6` > `48_1`).
fn sort_pairs_desc(pairs: &mut [(&str, &str)]) {
    pairs.sort_by_key(|p| {
        let (sr, sc) = preset_rate_frame(p.0).unwrap_or((0, 0));
        let (mr, mc) = preset_rate_frame(p.1).unwrap_or((0, 0));
        std::cmp::Reverse((sr, sc, mr, mc))
    });
}

/// The characteristics line of a duplex leaf, compact: the sink and its
/// microphone share one CIG (so one frame duration), so the two rates and the
/// two bitrates are shown side by side, sink first, e.g. `32_2_gr` + `16_2_gs`
/// -> "32|16 kHz · 10 ms · 64|32 kbps". Falls back to the sink's own line when
/// the microphone shape is unknown.
fn duplex_detail(sink: &str, mic: &str) -> String {
    match (preset_parts(sink), preset_parts(mic)) {
        (Some((s_rate, dur, s_kbps)), Some((m_rate, _, m_kbps))) => {
            let mut line = format!("{s_rate}|{m_rate} kHz · {dur} ms · {s_kbps}|{m_kbps} kbps");
            // The sink (playback, ↓) direction's own latency, as the reference
            // tables give MTL + PD for the headphones' direction.
            if let Some((mtl, pd)) = preset_qos(sink) {
                let total = dur.parse::<f64>().unwrap_or(0.0) + f64::from(mtl + pd);
                line.push_str(&format!(" · {} ms ({dur}+{mtl}+{pd})", fmt_ms(total)));
            }
            line
        }
        _ => preset_detail(sink).unwrap_or_default(),
    }
}

/// The aggregate colour of a branch from its leaves' colours: green only when
/// every known leaf is green, yellow when some work, red when some were tried
/// and none work, declared when only declared, grey when nothing is known.
fn fold<I: IntoIterator<Item = RollupColor>>(colors: I) -> RollupColor {
    let (mut any, mut all_green, mut any_work, mut any_red, mut any_unstable) = (false, true, false, false, false);
    for c in colors {
        match c {
            RollupColor::Grey => {}
            RollupColor::Green => {
                any = true;
                any_work = true;
            }
            RollupColor::Orange => {
                any = true;
                any_unstable = true;
                all_green = false;
            }
            RollupColor::Yellow => {
                any = true;
                any_work = true;
                all_green = false;
            }
            RollupColor::Red => {
                any = true;
                any_red = true;
                all_green = false;
            }
            RollupColor::Declared => {
                any = true;
                all_green = false;
            }
        }
    }
    if !any {
        RollupColor::Grey
    } else if any_unstable {
        // Any unstable leaf surfaces the whole branch as orange.
        RollupColor::Orange
    } else if all_green && any_work {
        RollupColor::Green
    } else if any_work {
        RollupColor::Yellow
    } else if any_red {
        RollupColor::Red
    } else {
        RollupColor::Declared
    }
}

/// The whole tester tree for a device (by store identity, upper-cased as the
/// store keys it): the type branches and their leaves, each coloured by its
/// rollup across the device's scans. Developer-only codecs appear only when
/// `dev_mode`. Branch headers are always present (so the structure shows even
/// before a scan); the screen hides leaves that are not `known` when the filter
/// is Declared rather than All. A device with no scans yields an all-grey tree.
/// `game_mode` (Developer > LC3 > Game Mode) adds the vendor game codec leaf
/// `game_48` under Game, but only together with `dev_mode` — its encoder runs
/// only then, so testing it otherwise is meaningless.
pub fn codec_tree(store: &CodecTestStore, identity: &str, dev_mode: bool, game_mode: bool) -> Vec<CodecNode> {
    let device = store.devices.get(&identity.trim().to_uppercase());
    let classic_color = |key: &str| device.map_or(RollupColor::Grey, |d| classic_rollup(d, key));
    let voice_color = |key: &str| device.map_or(RollupColor::Grey, |d| voice_rollup(d, key));
    let lc3_color = |preset: &str, mic: bool, game: bool, mic_preset: Option<&str>| {
        device.map_or(RollupColor::Grey, |d| lc3_rollup(d, preset, mic, game, mic_preset))
    };
    let lc3_mic_color = |preset: &str, game: bool, mic_preset: Option<&str>| {
        device.map_or(RollupColor::Grey, |d| lc3_mic_rollup(d, preset, game, mic_preset))
    };

    let mut out: Vec<CodecNode> = Vec::new();
    let leaf =
        |id: String, label: String, depth: u8, color: RollupColor, detail: String, target: TestTarget| CodecNode {
            id,
            label,
            depth,
            branch: false,
            color,
            mic_color: None,
            known: color != RollupColor::Grey,
            detail,
            target: Some(target),
        };
    let branch = |id: &str, label: &str, depth: u8, color: RollupColor| CodecNode {
        id: id.to_string(),
        label: label.to_string(),
        depth,
        branch: true,
        color,
        mic_color: None,
        known: color != RollupColor::Grey,
        detail: String::new(),
        target: None,
    };

    // Classic A2DP.
    let classic: Vec<CodecNode> = CLASSIC
        .iter()
        .filter(|(_, _, dev)| dev_mode || !dev)
        .map(|(key, name, _)| {
            leaf(
                format!("classic/{key}"),
                (*name).into(),
                1,
                classic_color(key),
                String::new(),
                TestTarget::Classic((*key).into()),
            )
        })
        .collect();
    out.push(branch("classic", "Classic (A2DP)", 0, fold(classic.iter().map(|n| n.color))));
    out.extend(classic);

    // Voice / call codecs (classic HFP CVSD / mSBC, LE telephony LC3-SWB). The
    // test brings up the call link with the codec and plays the signal on the
    // downlink; the microphone is opened but not judged.
    let voice: Vec<CodecNode> = VOICE
        .iter()
        .map(|(key, name)| {
            leaf(
                format!("voice/{key}"),
                (*name).into(),
                1,
                voice_color(key),
                "call codec — downlink only".into(),
                TestTarget::Voice((*key).into()),
            )
        })
        .collect();
    out.push(branch("voice", "Voice / call", 0, fold(voice.iter().map(|n| n.color))));
    out.extend(voice);

    // LE Audio (LC3): media / low latency / game / microphone.
    let le_leaves = |ids: &[&str], sub: &str, mic: bool, game: bool| -> Vec<CodecNode> {
        ids.iter()
            .map(|p| {
                leaf(
                    format!("le/{sub}/{p}"),
                    (*p).into(),
                    2,
                    lc3_color(p, mic, game, None),
                    preset_detail(p).unwrap_or_default(),
                    TestTarget::Lc3 { preset: (*p).into(), mic, game, mic_preset: None },
                )
            })
            .collect()
    };
    // 44.1 kHz BAP presets: listed for completeness but not testable yet, as
    // the LC3 encoder takes no 44.1 kHz. Display-only stubs (grey, never
    // forced), appended after the real presets of their profile.
    let le_stub = |ids: &[&str], sub: &str| -> Vec<CodecNode> {
        ids.iter()
            .map(|p| {
                leaf(
                    format!("le/{sub}/{p}"),
                    (*p).into(),
                    2,
                    RollupColor::Grey,
                    "44.1 kHz — not working yet".into(),
                    TestTarget::Stub,
                )
            })
            .collect()
    };
    let mut media = le_leaves(LE_MEDIA, "media", false, false);
    media.extend(le_stub(&["441_1_2", "441_2_2"], "media"));
    let mut lowlat = le_leaves(LE_LOWLAT, "lowlat", false, false);
    lowlat.extend(le_stub(&["441_1_1", "441_2_1"], "lowlat"));
    let balanced = le_leaves(LE_BALANCED, "balanced", false, false);
    let mut game = le_leaves(LE_GAME, "game", false, true);
    // The vendor game codec (experimental): its own preset "game_48", not a GMAP
    // cell. Its encoder is active only while Developer > LC3 > Game Mode is on,
    // so it is testable — and listed — only then (mirrors `le_presets`).
    if dev_mode && game_mode {
        game.push(leaf(
            "le/game/game_48".to_string(),
            "game_48".to_string(),
            2,
            lc3_color("game_48", false, true, None),
            "vendor game codec".to_string(),
            TestTarget::Lc3 { preset: "game_48".into(), mic: false, game: true, mic_preset: None },
        ));
    }
    let mic = le_leaves(LE_MIC, "mic", true, false);
    // Game sinks with the microphone active (duplex): the sink×mic matrix. Each
    // GMAP `_gr` sink is paired with every frame-matched `_gs` microphone whose
    // rate does not exceed the sink's ([`game_duplex_pairs`]), so one sink holds
    // several pairings as distinct leaves (e.g. 48/48, 48/32, 48/16). The sink
    // carries `color`, the microphone its own `mic_color` beside it.
    let mut game_mic: Vec<CodecNode> = game_duplex_pairs()
        .iter()
        .map(|&(sink, mic_p)| {
            let mut n = leaf(
                format!("le/game_mic/{sink}__{mic_p}"),
                format!("{sink} + {mic_p}"),
                2,
                lc3_color(sink, true, true, Some(mic_p)),
                duplex_detail(sink, mic_p),
                TestTarget::Lc3 { preset: sink.into(), mic: true, game: true, mic_preset: Some(mic_p.into()) },
            );
            n.mic_color = Some(lc3_mic_color(sink, true, Some(mic_p)));
            n
        })
        .collect();
    // The vendor game codec in duplex: its native Game Mode with the microphone
    // (the vendor's own game mic, not a GMAP `_gs`, so `mic_preset` None). Listed
    // on the same developer + Game Mode gate as the sink-only `game_48` leaf.
    if dev_mode && game_mode {
        let mut n = leaf(
            "le/game_mic/game_48".to_string(),
            "game_48".to_string(),
            2,
            lc3_color("game_48", true, true, None),
            "vendor game codec".to_string(),
            TestTarget::Lc3 { preset: "game_48".into(), mic: true, game: true, mic_preset: None },
        );
        n.mic_color = Some(lc3_mic_color("game_48", true, None));
        game_mic.push(n);
    }
    // BAP conversational duplex: a sink preset rendered while a separate
    // microphone (source) preset captures — plain bidirectional LC3, not game.
    // The pairs are the reference's own ([`LE_LOWLAT_DUPLEX`] /
    // [`LE_BALANCED_DUPLEX`]); each leaf is a distinct cell keyed by
    // (sink, mic:true, game:false, mic_preset), so it never collides with the
    // source-only microphone leaves (mic_preset None). The sink carries
    // `color`, the microphone its own `mic_color`.
    let bap_duplex = |pairs: &[(&'static str, &'static str)], sub: &str| -> Vec<CodecNode> {
        let mut pairs = pairs.to_vec();
        sort_pairs_desc(&mut pairs);
        pairs
            .iter()
            .map(|&(sink, mic_p)| {
                let mut n = leaf(
                    format!("le/{sub}/{sink}__{mic_p}"),
                    format!("{sink} + {mic_p}"),
                    2,
                    lc3_color(sink, true, false, Some(mic_p)),
                    duplex_detail(sink, mic_p),
                    TestTarget::Lc3 { preset: sink.into(), mic: true, game: false, mic_preset: Some(mic_p.into()) },
                );
                n.mic_color = Some(lc3_mic_color(sink, false, Some(mic_p)));
                n
            })
            .collect()
    };
    let lowlat_mic = bap_duplex(LE_LOWLAT_DUPLEX, "lowlat_mic");
    let balanced_mic = bap_duplex(LE_BALANCED_DUPLEX, "balanced_mic");
    let le_color = fold(
        lowlat
            .iter()
            .chain(&media)
            .chain(&balanced)
            .chain(&lowlat_mic)
            .chain(&balanced_mic)
            .chain(&game)
            .chain(&game_mic)
            .chain(&mic)
            .map(|n| n.color),
    );
    out.push(branch("le", "LE Audio (LC3)", 0, le_color));

    // One branch per profile (BAP Low Latency / High Reliability / Balanced,
    // then the BAP conversational duplex, then GMAP), kept separate; the GMAP
    // duplex and microphone (source) branches follow.
    for (id, label, leaves) in [
        ("le/lowlat", "BAP Low Latency", lowlat),
        ("le/media", "BAP High Reliability", media),
        ("le/balanced", "BAP Balanced", balanced),
        ("le/lowlat_mic", "BAP Low Latency + mic (duplex)", lowlat_mic),
        ("le/balanced_mic", "BAP Balanced + mic (duplex)", balanced_mic),
        ("le/game", "GMAP", game),
        ("le/game_mic", "GMAP + mic (duplex)", game_mic),
        ("le/mic", "Microphone (source)", mic),
    ] {
        out.push(branch(id, label, 1, fold(leaves.iter().map(|n| n.color))));
        out.extend(leaves);
    }

    out
}

#[cfg(test)]
mod tests {
    use ipc::{CodecClassicCell, CodecMatrixCell, CodecScan, CodecVerdict, DeviceScans, ScanAdapter};

    use super::*;

    fn store_with(lc3: Vec<(&str, bool, bool, CodecVerdict)>, classic: Vec<(&str, CodecVerdict)>) -> CodecTestStore {
        let scan = CodecScan {
            adapter: ScanAdapter { vid: 1, pid: 2, chip: "c".into(), instance_id: "u1".into() },
            fingerprint: "fp".into(),
            label: None,
            timestamp_ms: 0,
            lc3: lc3
                .into_iter()
                .map(|(preset, mic, game, verdict)| CodecMatrixCell {
                    preset: preset.into(),
                    mic,
                    game,
                    verdict,
                    mic_verdict: None,
                    mic_preset: None,
                    played: None,
                })
                .collect(),
            classic: classic
                .into_iter()
                .map(|(codec, verdict)| CodecClassicCell { codec: codec.into(), verdict })
                .collect(),
            voice: Vec::new(),
            declared_sink_presets: Vec::new(),
            declared_source_presets: Vec::new(),
        };
        let mut store = CodecTestStore::default();
        store.devices.insert("AA".into(), DeviceScans { identity: "AA".into(), name: "n".into(), scans: vec![scan] });
        store
    }

    fn find<'a>(tree: &'a [CodecNode], id: &str) -> &'a CodecNode {
        tree.iter().find(|n| n.id == id).unwrap_or_else(|| panic!("no node {id}"))
    }

    #[test]
    fn has_the_three_type_branches_and_le_subbranches() {
        let tree = codec_tree(&CodecTestStore::default(), "AA", false, false);
        for id in [
            "classic",
            "voice",
            "le",
            "le/lowlat",
            "le/media",
            "le/balanced",
            "le/lowlat_mic",
            "le/balanced_mic",
            "le/game",
            "le/game_mic",
            "le/mic",
        ] {
            assert!(find(&tree, id).branch, "{id} should be a branch");
        }
        // BAP conversational duplex leaves: a sink preset paired with a separate
        // microphone preset, game off, keyed by mic_preset so they never clash
        // with the source-only microphone leaves. Includes the irregular
        // 16 kHz-sink / 32 kHz-mic low-latency pair from the reference.
        for (id, sink, mic_p) in [
            ("le/lowlat_mic/48_1_1__16_1_1", "48_1_1", "16_1_1"),
            ("le/lowlat_mic/16_1_1__32_1_1", "16_1_1", "32_1_1"),
            ("le/balanced_mic/32_2_3__24_2_3", "32_2_3", "24_2_3"),
        ] {
            let n = find(&tree, id);
            assert!(!n.branch, "{id} should be a leaf");
            assert_eq!(
                n.target,
                Some(TestTarget::Lc3 { preset: sink.into(), mic: true, game: false, mic_preset: Some(mic_p.into()) }),
                "{id} target"
            );
            assert!(n.mic_color.is_some(), "{id} should carry a mic colour");
        }
        // The added catalogue: BAP Balanced, the full HR set (its 7.5 ms and
        // 8 kHz members), and 8 kHz low latency — each an actionable leaf.
        for id in ["le/balanced/16_1_3", "le/media/16_1_2", "le/media/8_2_2", "le/lowlat/8_1_1"] {
            assert!(!find(&tree, id).branch, "{id} should be a leaf");
        }
        // 44.1 kHz presets are listed for completeness as not-yet-testable
        // stubs under BAP Low Latency / High Reliability.
        for id in ["le/lowlat/441_1_1", "le/lowlat/441_2_1", "le/media/441_1_2", "le/media/441_2_2"] {
            let n = find(&tree, id);
            assert!(!n.branch, "{id} should be a leaf");
            assert_eq!(n.target, Some(TestTarget::Stub), "{id} should be a stub");
        }
        // The game-duplex leaves carry a with-microphone game target naming the
        // paired `_gs` microphone, and a microphone colour beside the sink's; no
        // other leaf has a mic colour.
        let dup = find(&tree, "le/game_mic/48_4_gr__48_2_gs");
        assert_eq!(
            dup.target,
            Some(TestTarget::Lc3 {
                preset: "48_4_gr".into(),
                mic: true,
                game: true,
                mic_preset: Some("48_2_gs".into())
            })
        );
        assert!(dup.mic_color.is_some());
        // 48_4_gr (48 kHz, 10 ms) also pairs with the lower-rate microphones.
        assert!(!find(&tree, "le/game_mic/48_4_gr__32_2_gs").branch);
        assert!(!find(&tree, "le/game_mic/48_4_gr__16_2_gs").branch);
        assert!(find(&tree, "le/media/48_6_2").mic_color.is_none());
        assert!(find(&tree, "le/game/48_4_gr").mic_color.is_none());
        // Every leaf carries a test target; every branch carries none.
        for n in &tree {
            assert_eq!(n.branch, n.target.is_none());
        }
    }

    #[test]
    fn game_duplex_leaf_mic_colour_follows_the_mic_verdict() {
        // A duplex cell: sink negotiated, microphone unstable. The leaf's own
        // colour (sink) is green; its mic colour is orange — the two directions
        // read apart.
        let mut store = store_with(vec![("48_4_gr", true, true, CodecVerdict::Negotiated)], vec![]);
        {
            let cell = &mut store.devices.get_mut("AA").unwrap().scans[0].lc3[0];
            cell.mic_verdict = Some(CodecVerdict::Unstable);
            // The cell belongs to a specific sink×mic pairing.
            cell.mic_preset = Some("48_2_gs".into());
        }
        let tree = codec_tree(&store, "AA", false, false);
        let dup = find(&tree, "le/game_mic/48_4_gr__48_2_gs");
        assert_eq!(dup.color, RollupColor::Green);
        assert_eq!(dup.mic_color, Some(RollupColor::Orange));
    }

    #[test]
    fn developer_only_codecs_appear_only_in_developer_mode() {
        let plain = codec_tree(&CodecTestStore::default(), "AA", false, false);
        assert!(!plain.iter().any(|n| n.id == "classic/opus05" || n.id == "classic/ssc"));
        let dev = codec_tree(&CodecTestStore::default(), "AA", true, false);
        assert!(dev.iter().any(|n| n.id == "classic/opus05"));
        assert!(dev.iter().any(|n| n.id == "classic/ssc"));
    }

    #[test]
    fn vendor_game_leaf_only_with_dev_mode_and_game_mode() {
        // game_48 is the vendor game codec: present only when both developer mode
        // and Game Mode are on; it carries a testable LC3 game target.
        let find_game = |dev, game| {
            codec_tree(&CodecTestStore::default(), "AA", dev, game).into_iter().find(|n| n.id == "le/game/game_48")
        };
        assert!(find_game(false, false).is_none());
        assert!(find_game(true, false).is_none()); // Game Mode off
        assert!(find_game(false, true).is_none()); // developer mode off
        let leaf = find_game(true, true).expect("game_48 leaf");
        assert_eq!(
            leaf.target,
            Some(TestTarget::Lc3 { preset: "game_48".into(), mic: false, game: true, mic_preset: None })
        );
        assert!(!leaf.branch);
    }

    #[test]
    fn vendor_game_duplex_leaf_only_with_dev_mode_and_game_mode() {
        // The vendor game codec in duplex (game_48 + its mic) is listed on the
        // same gate as the sink-only vendor leaf, under Game + mic (duplex), and
        // carries a with-microphone game target plus a mic colour.
        let find_dup = |dev, game| {
            codec_tree(&CodecTestStore::default(), "AA", dev, game).into_iter().find(|n| n.id == "le/game_mic/game_48")
        };
        assert!(find_dup(false, false).is_none());
        assert!(find_dup(true, false).is_none());
        assert!(find_dup(false, true).is_none());
        let leaf = find_dup(true, true).expect("game_48 duplex leaf");
        assert_eq!(
            leaf.target,
            Some(TestTarget::Lc3 { preset: "game_48".into(), mic: true, game: true, mic_preset: None })
        );
        assert!(leaf.mic_color.is_some());
        assert!(!leaf.branch);
    }

    #[test]
    fn leaf_colour_and_known_flag_follow_the_store() {
        let store = store_with(
            vec![("48_6_2", false, false, CodecVerdict::Negotiated)],
            vec![("ldac", CodecVerdict::Declared)],
        );
        let tree = codec_tree(&store, "aa", false, false); // identity lookup is case-insensitive
        let media = find(&tree, "le/media/48_6_2");
        assert_eq!(media.color, RollupColor::Green);
        assert!(media.known);
        assert_eq!(
            media.target,
            Some(TestTarget::Lc3 { preset: "48_6_2".into(), mic: false, game: false, mic_preset: None })
        );
        assert_eq!(media.detail, "48 kHz · 10 ms · 124 kbps · 150 ms (10+100+40)");
        let ldac = find(&tree, "classic/ldac");
        assert_eq!(ldac.color, RollupColor::Declared);
        assert!(ldac.known);
        // An untouched preset is grey / not known (hidden under the Declared filter).
        let other = find(&tree, "le/media/16_2_2");
        assert_eq!(other.color, RollupColor::Grey);
        assert!(!other.known);
    }

    #[test]
    fn branch_colour_aggregates_its_leaves() {
        // One green media preset, the rest untested -> the Media branch is green
        // (every *known* leaf works); the LE branch likewise rolls up green.
        let store = store_with(vec![("48_6_2", false, false, CodecVerdict::Negotiated)], vec![]);
        let tree = codec_tree(&store, "AA", false, false);
        assert_eq!(find(&tree, "le/media").color, RollupColor::Green);
        assert_eq!(find(&tree, "le").color, RollupColor::Green);
        // A failed classic codec next to a declared one -> yellow is not reached
        // (no work), red wins over declared at the branch.
        let store2 = store_with(vec![], vec![("sbc", CodecVerdict::Failed), ("aac", CodecVerdict::Declared)]);
        let tree2 = codec_tree(&store2, "AA", false, false);
        assert_eq!(find(&tree2, "classic").color, RollupColor::Red);
    }

    #[test]
    fn unknown_device_is_all_grey() {
        let tree = codec_tree(&CodecTestStore::default(), "ZZ", false, false);
        assert!(tree.iter().all(|n| n.color == RollupColor::Grey && !n.known));
    }

    #[test]
    fn preset_detail_decodes_rate_duration_bitrate() {
        // 10 ms (even frame) and 7.5 ms (odd frame), with the three-part
        // latency (frame + max transport latency + presentation delay = sum).
        assert_eq!(preset_detail("48_6_2").as_deref(), Some("48 kHz · 10 ms · 124 kbps · 150 ms (10+100+40)"));
        assert_eq!(preset_detail("48_1_1").as_deref(), Some("48 kHz · 7.5 ms · 80 kbps · 62.5 ms (7.5+15+40)"));
        assert_eq!(preset_detail("16_2_2").as_deref(), Some("16 kHz · 10 ms · 32 kbps · 145 ms (10+95+40)"));
        // Game presets carry the class suffix after the frame number; the
        // microphone (_gs) direction's presentation delay is 60 ms.
        assert_eq!(preset_detail("32_2_gs").as_deref(), Some("32 kHz · 10 ms · 64 kbps · 90 ms (10+20+60)"));
        // An unknown shape falls back to the rate, or None when unparseable.
        assert_eq!(preset_detail("96_9_1").as_deref(), Some("96 kHz"));
        assert_eq!(preset_detail("nonsense"), None);
    }

    #[test]
    fn duplex_detail_shows_both_rates_and_bitrates_compactly() {
        // The sink and mic share the frame duration; rates and bitrates are
        // shown side by side, sink first.
        // The sink (↓) latency follows: frame + MTL + PD (GMAP render PD 10 ms).
        assert_eq!(duplex_detail("32_2_gr", "16_2_gs"), "32|16 kHz · 10 ms · 64|32 kbps · 40 ms (10+20+10)");
        assert_eq!(duplex_detail("48_5_gr", "16_1_gs"), "48|16 kHz · 7.5 ms · 124|32 kbps · 32.5 ms (7.5+15+10)");
        assert_eq!(duplex_detail("48_6_gr", "48_2_gs"), "48|48 kHz · 10 ms · 124|80 kbps · 40 ms (10+20+10)");
        // An unknown microphone shape falls back to the sink's own line.
        assert_eq!(duplex_detail("48_6_gr", "nonsense"), "48 kHz · 10 ms · 124 kbps · 40 ms (10+20+10)");
    }
}
