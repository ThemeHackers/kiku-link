//! The cases of [`super::codecs`] as a table, the same as `CODECS` and
//! `NEGOTIATION` in `tools/emu/run_test.py`. While both exist,
//! `tests/python_table.rs` compares them.

use crate::case::Count::{self, Absent, Present, Times};
use crate::case::LogCheck;
use crate::pairing::Look;
use crate::tone::EqPoint;

/// Lists of arguments, one after the other
pub type Args = &'static [&'static [&'static str]];

/// One stream
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub name: &'static str,
    /// Asked for with `-c`
    pub codec: &'static str,
    /// The options of `emu_sink.py`
    pub sink: Args,
    /// The configuration that must come of it: a name of [`CONFIGS`]
    pub expected: &'static str,
    /// Further options of `bluecaster-core`
    pub core: Args,
    /// The settings it starts with
    pub settings: Option<&'static str>,
    /// What it already knows of the headphones (`device_codecs.json`)
    pub device_codecs: Option<&'static str>,
    pub logs: &'static [&'static [LogCheck]],
    /// It must stop with this error instead of streaming
    pub error: Option<&'static str>,
    /// The equalizer's points
    pub eq: &'static [EqPoint],
    /// The LE keys it keeps must be the headphones'
    pub le_keys: bool,
    /// Whether the headphones' LE side is saved afterwards, and the record of
    /// the look at it
    pub le_side: Option<(bool, Look)>,
    /// An agent is started by hand before the core
    pub agent_first: bool,
    /// The agent is killed after this share of `--duration`: past the middle
    /// of the stream, where the tone is looked for
    pub agent_killed: Option<f64>,
    /// Plays the system's sound instead of the test tone
    pub system_sound: bool,
}

const fn row(name: &'static str, codec: &'static str, sink: Args, expected: &'static str, core: Args) -> Row {
    Row {
        name,
        codec,
        sink,
        expected,
        core,
        settings: None,
        device_codecs: None,
        logs: &[],
        error: None,
        eq: &[],
        le_keys: false,
        le_side: None,
        agent_first: false,
        agent_killed: None,
        system_sound: false,
    }
}

/// A chosen codec that cannot be had: BlueCaster stops with an error
const fn refused(name: &'static str, codec: &'static str, sink: Args, error: &'static str) -> Row {
    Row { error: Some(error), ..row(name, codec, sink, "", &[]) }
}

impl Row {
    const fn settings(self, json: &'static str) -> Row {
        Row { settings: Some(json), ..self }
    }
    const fn device_codecs(self, json: &'static str) -> Row {
        Row { device_codecs: Some(json), ..self }
    }
    const fn logs(self, logs: &'static [&'static [LogCheck]]) -> Row {
        Row { logs, ..self }
    }
    const fn eq(self, eq: &'static [EqPoint]) -> Row {
        Row { eq, ..self }
    }
    const fn le_keys(self) -> Row {
        Row { le_keys: true, ..self }
    }
    const fn le_side(self, saved: bool, look: Look) -> Row {
        Row { le_side: Some((saved, look)), ..self }
    }
    const fn agent_first(self) -> Row {
        Row { agent_first: true, ..self }
    }
    const fn agent_killed(self, share: f64) -> Row {
        Row { agent_killed: Some(share), ..self }
    }
    const fn system_sound(self) -> Row {
        Row { system_sound: true, ..self }
    }
}

const fn core(text: &'static str, count: Count) -> LogCheck {
    LogCheck { file: "bluecaster.log", text, count }
}
const fn sink(text: &'static str, count: Count) -> LogCheck {
    LogCheck { file: "sink.log", text, count }
}
const fn agent(text: &'static str, count: Count) -> LogCheck {
    LogCheck { file: "agent.log", text, count }
}

const DEVELOPER: &str = r#"{"debug_mode": true}"#;
const LE_AUDIO: &str = r#"{"le_audio_experimental": true}"#;
const DEVELOPER_LE_AUDIO: &str = r#"{"debug_mode": true, "le_audio_experimental": true}"#;

const APTXAD_SINK: &[&str] = &["--codecs", "sbc", "aac", "aptx", "aptxad"];
const SSC_SINK: &[&str] = &["--codecs", "sbc", "aac", "ssc"];
// The name they give tells the vendor (issue #237)
const HUAWEI_SINK: &[&str] = &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "HUAWEI FreeBuds Pro 4"];
const HUAWEI_NAME: &[&str] = &["--device-name", "HUAWEI FreeBuds Pro 4"];
const OPPO_SINK: &[&str] = &["--codecs", "sbc", "aac", "lhdcv5", "--log-level", "INFO", "--name", "OPPO Enco Free4"];
// A device that gives another name, whatever it is saved as
const OTHER_NAME: &[&str] = &["--name", "Other Buds"];
// Another maker's Device ID (Qualcomm's company id): the vendor's name alone never counts
const OTHER_VENDOR: &[&str] = &["--device-id", "1:000A:0001"];
// LE keys from the classic pairing (the game-mode step goes with the look at
// the services, issue #814), and over LE services without LE Audio
const VIVO_SINK: &[&str] = &[
    "--codecs",
    "sbc",
    "aac",
    "--log-level",
    "INFO",
    "--name",
    "vivo TWS 5 Pro",
    "--ctkd",
    "--ctkd-public-identity",
    "--dual-mode",
    "--le-audio-gatt",
    "no-ascs",
];
// The same without LE keys from the pairing (Secure Connections off)
const VIVO_NO_KEYS: &[&str] = &[
    "--codecs",
    "sbc",
    "aac",
    "--log-level",
    "INFO",
    "--name",
    "vivo TWS 5 Pro",
    "--dual-mode",
    "--le-audio-gatt",
    "no-ascs",
];
const VIVO_NAME: &[&str] = &["--device-name", "vivo TWS 5 Pro"];
const SONY_SINK: &[&str] = &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "WH-1000XM5"];
const SONY_NAME: &[&str] = &["--device-name", "WH-1000XM5", "--fallback"];
const NOTHING_SINK: &[&str] = &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "Nothing Ear"];
const NOTHING_NAME: &[&str] = &["--device-name", "Nothing Ear", "--fallback"];
const SOUNDCORE_SINK: &[&str] = &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "Liberty 4 NC"];
const SOUNDCORE_NAME: &[&str] = &["--device-name", "Liberty 4 NC", "--fallback"];
const EARFUN_SINK: &[&str] = &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "EarFun Air Pro 4"];
const EARFUN_NAME: &[&str] = &["--device-name", "EarFun Air Pro 4", "--fallback"];
const OPPO_NAME: &[&str] = &["--device-name", "OPPO Enco Free4"];
const OPPO_TWICE: &[&str] = &["--device-name", "OPPO Enco Free4", "--sessions", "2"];
// AirPods' control channel (issue #595; emu_sink.py AirPodsEarbuds): the
// battery of each bud and the case, noise control, where the buds are
const AIRPODS_SINK: &[&str] = &["--codecs", "sbc", "aac", "--log-level", "INFO", "--name", "AirPods Pro"];
const AIRPODS_NAME: &[&str] = &["--device-name", "AirPods Pro"];
const AIRPODS_BATTERY: &str = "Buds: left 75% (charging), right 80%, case 30%";
const AIRPODS_BATTERY_2: &str = "Buds: left 75% (charging), right 79%, case -";
const AIRPODS_UP: &[LogCheck] = &[
    sink("AirPods: connect 01000200", Times(1)),
    sink("AirPods: host features ff00000000000000", Times(1)),
    sink("AirPods: notifications ffffffff", Times(1)),
    sink("AirPods: reported", Times(1)),
    core(AIRPODS_BATTERY, Present),
    core(AIRPODS_BATTERY_2, Present),
    core("ear InEar/InEar", Present),
];
const CTKD_SINK: &[&str] = &["--codecs", "sbc", "--ctkd", "--log-level", "INFO"];
// CTKD keys with the classic address as identity, LE Audio in GATT only
const LE_GATT_SINK: &[&str] =
    &["--codecs", "sbc", "--ctkd", "--ctkd-public-identity", "--dual-mode", "--log-level", "INFO", "--le-audio-gatt"];
const LE_GATT_KEYS: &[&str] =
    &["--ctkd", "--ctkd-public-identity", "--dual-mode", "--log-level", "INFO", "--le-audio-gatt"];
const AGENT_ON: &[LogCheck] = &[
    core("audio capture: through a capture agent", Times(1)),
    core("session agent: started (process", Times(1)),
    core("session agent: connected (process", Times(1)),
    core("capture agent: capturing", Times(1)),
    // The agent's own lines, in the core's log
    core("[agent] capture agent: channel opened (1 open)", Present),
    core("capture agent: the agent exited", Absent),
];
const SONY_V2_SQ: &str = "Sony control: 0C e80200";
const SONY_V2_STABLE: &str = "Sony control: 0C e80201";
const SONY_V1_SQ: &str = "Sony control: 0C e8010000";
const EARFUN_LDAC: &str = "EarFun control: 000A/032E 08";
const EARFUN_APTX: &str = "EarFun control: 000A/032E 01";
const EARFUN_HINT: &str = "To use LDAC, turn it on in the EarFun app.";
const SONY_HINT: &str = "To use LDAC, turn it on in the Sony app.";
// Headphones that restart for a setting (emu_sink.py restart_headphones):
// BlueCaster's pages failed meanwhile, all its own attempts of a connection
// included, and the codec switch's wait connected later (the case's codec
// streamed); no error reached the UI meanwhile
const RESTARTED: &[LogCheck] = &[
    sink("restarting: page 3 not answered", Present),
    core("vendor: no connection yet after the setting changed, trying again", Present),
    core("[Error]", Absent),
];
// Every exchange well formed: the host acknowledged each notification with
// the right bit and kept its own sequence
const SONY_CLEAN: &[LogCheck] = &[
    sink("Sony control: bad ACK", Absent),
    sink("Sony control: host sequence wrong", Absent),
    sink("Sony control: broken frame", Absent),
];
const NOTHING_LDAC: &str = "Nothing control: F01C 02";
const NOTHING_LHDC: &str = "Nothing control: F01C 01";
const NOTHING_STANDARD: &str = "Nothing control: F01C 00";
const NOTHING_HINT: &str = "To use LDAC, turn it on in the Nothing app.";
// Every frame from the host carried a valid CRC
const NOTHING_CLEAN: &[LogCheck] =
    &[sink("Nothing control: frame without CRC", Absent), sink("Nothing control: bad CRC", Absent)];
const SOUNDCORE_ON: &str = "Soundcore control: 01ff 01";
const SOUNDCORE_OFF: &str = "Soundcore control: 01ff 00";
const SOUNDCORE_HINT: &str = "To use LDAC, turn it on in the Soundcore app.";
const SOUNDCORE_CLEAN: &[LogCheck] = &[sink("Soundcore control: broken packet", Absent)];
const QUALITY_ON: &str = "Huawei control: 2BA2 010101";
const QUALITY_OFF: &str = "Huawei control: 2BA2 010100";
const LOW_LATENCY_ON: &str = "Huawei control: 2B6C 010101";
const HI_RES_ON: &str = "OPPO control: 0403 1801";
const HI_RES_CODEC: &str = "OPPO control: 041A 080100";
const HI_RES_OFF: &str = "OPPO control: 0403 1800";
const LL_ASKED: &str = "LHDC V5: asking for low latency";
const GAME_ON: &str = "vivo control: 001B/0151 01";
const GAME_OFF: &str = "vivo control: 001B/0151 00";
const LE_GATT_LINK: &str = "LE GATT: LE connection";
const LE_SIDE_SAVED: &str = "LE Audio check: its LE Audio side saved with it, classic first";
const LE_CUT_RETRIED: &str =
    "LE Audio check: no LE link (the link went down while it was being secured (0x08)), connecting again (1 of 3)";
// An LE pairing (never by the look at the services)
const LE_PAIRED: &str = "paired and bonded";
const ENCODED_400: &str = "encoder ready: LHDC V5 400 kbps";
const ENCODED_1000: &str = "encoder ready: LHDC V5 1000 kbps";
const CTKD_GIVEN: &str = "CTKD: 00:A2:D0:00:00:02 gave its LE keys";
const CTKD_ASKING: &str = "CTKD: asking 00:A2:D0:00:00:02 for its LE keys";
const PAIRED: &str = "new link key from pairing with 00:A2:D0:00:00:02";

/// What the decoder must say of the configuration: patterns, from its start
pub const CONFIGS: &[(&str, &str)] = &[
    ("sbc", r"SBC \d+ Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53$"),
    // SBC XQ: dual channel up to bitpool 47 (44.1 kHz) / 43 (48 kHz)
    ("sbcxq", "SBC (44100 Hz, dual channel, .*bitpool 2-47|48000 Hz, dual channel, .*bitpool 2-43)$"),
    // Sinks with a low max bitpool: the configuration (and every frame,
    // bluecaster_decode checks) stays within it
    ("sbc-bp35", r"SBC \d+ Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-35$"),
    ("sbcxq-bp45", "SBC 44100 Hz, dual channel, 16 blocks, 8 subbands, loudness, bitpool 2-45$"),
    ("sbcxq-bp39", r"SBC \d+ Hz, dual channel, 16 blocks, 8 subbands, loudness, bitpool 2-39$"),
    // SBC XQ not held to the sink's list (issue #86): up to SBC's 53
    ("sbcxq-bp53", r"SBC \d+ Hz, dual channel, 16 blocks, 8 subbands, loudness, bitpool 2-53$"),
    ("sbc-bp28", r"SBC \d+ Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-28$"),
    // Not held to the sink's list, a bitpool above 53 (issue #839)
    ("sbc-bp200", r"SBC \d+ Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-200$"),
    ("sbcxq-bp120", r"SBC \d+ Hz, dual channel, 16 blocks, 8 subbands, loudness, bitpool 2-120$"),
    // A profile's SBC frame setup (--sbc-*), in the configuration and every frame
    ("sbc-8b-4sb-snr", r"SBC \d+ Hz, joint stereo, 8 blocks, 4 subbands, SNR, bitpool 2-53$"),
    ("sbc-stereo-12b", "SBC 44100 Hz, stereo, 12 blocks, 8 subbands, loudness, bitpool 2-53$"),
    ("aac", "AAC "),
    ("aptx", r"aptX \d"),
    ("aptxhd", r"aptX HD \d"),
    ("aptxll", r"aptX LL \d"),
    ("ldac", r"LDAC \d"),
    ("lhdcv5", r"LHDC V5 \d"),
    ("ldac-96k", "LDAC 96000"),
    ("ldac-48k", "LDAC 48000"),
    // No voice backchannel
    ("faststream", r"FastStream \d+ Hz, direction 0x01 \(music\)"),
    ("opus", "Opus 48000 Hz, stereo, 20 ms"),
    // PipeWire's choice: 10 ms, one coupled stream, no return channel
    ("opus05", "Opus 05 48000 Hz, stereo, 10 ms frames, location 0x00000003, max 312 x 1024 bps, no return channel$"),
    // SSC: one mode per configuration, the sink's unlimited flag echoed
    ("ssc-hifi", "SSC 48000 Hz, 24-bit, stereo, unlimited bit rate$"),
    ("ssc-48k", "SSC 48000 Hz, 16-bit, stereo, unlimited bit rate$"),
    ("ssc-44k", "SSC 44100 Hz, 16-bit, stereo, unlimited bit rate$"),
    ("ssc-uhq", "SSC 96000 Hz, 24-bit, stereo, unlimited bit rate$"),
    ("ssc-limited", "SSC 44100 Hz, 16-bit, stereo, limited bit rate$"),
    // The configuration of a real pair of headphones (Px7 S2e), with its latency LL0
    // raised to 80 ms and HQ to 200 ms. An R2 sink gets the source's own
    (
        "aptxad",
        "aptX Adaptive 48000 Hz, stereo, R1, source type 2, target latency LL0 80 ms, LL1 106 ms, HQ 200 ms, TWS 350 ms$",
    ),
    (
        "aptxad-r2",
        "aptX Adaptive 48000 Hz, stereo, R2, source type 2, target latency LL0 80 ms, LL1 100 ms, HQ 200 ms, TWS 200 ms$",
    ),
    (
        "aptxad-r2-96k",
        "aptX Adaptive 96000 Hz, stereo, R2, source type 2, target latency LL0 80 ms, LL1 100 ms, HQ 200 ms, TWS 200 ms$",
    ),
];

pub const ROWS: &[Row] = &[
    // Every codec, with the default of everything else
    row("sbc", "sbc", &[], "sbc", &[]),
    row("sbcxq", "sbcxq", &[], "sbcxq", &[]),
    row("aac", "aac", &[], "aac", &[]),
    row("aptx", "aptx", &[], "aptx", &[]),
    row("aptxhd", "aptxhd", &[], "aptxhd", &[]),
    row("aptxll", "aptxll", &[], "aptxll", &[]),
    row("ldac", "ldac", &[], "ldac", &[]),
    row("lhdcv5", "lhdcv5", &[], "lhdcv5", &[])
        // Issue #543: low latency only when asked for; then 10 ms encoding, the
        // 100 ms send queue limit and the queue guard (ABR off)
        .logs(&[&[core(LL_ASKED, Absent), core("LHDC V5: encode interval 20 ms", Present)]]),
    row("faststream", "faststream", &[], "faststream", &[]),
    row("opus", "opus", &[], "opus", &[]),
    row("opus05", "opus05", &[], "opus05", &[]),
    // Developer > Tools > Bit rate test (issue #897): each codec's own steps,
    // 10 s each (the first 5 s counted as startup), the best two again (LHDC
    // V5), and the stream's own encoder back at the end. The test ends the
    // run; --duration is only a limit.
    row("rate-lhdcv5", "lhdcv5", &[], "lhdcv5", &[&["--rate-test", "10:10:400,500,530,540", "--duration", "200"]])
        // The bit rate test: every step ran to its end, the stream's own encoder
        // came back, and the steps it went through are in the log
        .logs(&[&[
            core("Bit rate test: Done", Present),
            core("the stream's own settings are back", Present),
            core("(cut short)", Absent),
            core("LHDC V5: 530 kbps set in developer mode", Present),
            core("LHDC V5: 540 kbps set in developer mode", Present),
            core("(long)", Times(2)),
        ]]),
    row("rate-sbc", "sbc", &[], "sbc", &[&["--rate-test", "10", "--duration", "200"]]).logs(&[&[
        core("Bit rate test: Done", Present),
        core("the stream's own settings are back", Present),
        core("(cut short)", Absent),
    ]]),
    row("rate-ldac", "ldac", &[], "ldac", &[&["--rate-test", "10", "--duration", "200"]]).logs(&[&[
        core("Bit rate test: Done", Present),
        core("the stream's own settings are back", Present),
        core("(cut short)", Absent),
    ]]),
    row("rate-aac", "aac", &[], "aac", &[&["--rate-test", "10:0:128,256", "--duration", "200"]]).logs(&[&[
        core("Bit rate test: Done", Present),
        core("the stream's own settings are back", Present),
        core("(cut short)", Absent),
    ]]),
    row("rate-opus", "opus", &[], "opus", &[&["--rate-test", "10:0:128,320", "--duration", "200"]]).logs(&[&[
        core("Bit rate test: Done", Present),
        core("the stream's own settings are back", Present),
        core("Opus: 320 kbps set in developer mode", Present),
        core("(cut short)", Absent),
    ]]),
    // aptX: a fixed rate, nothing to step; the stream plays on
    row("rate-aptx", "aptx", &[], "aptx", &[&["--rate-test", "10"]])
        .logs(&[&[core("Bit rate test: refused (rate_test.unsupported)", Present)]]),
    // The playback EQ on (--eq): a cut leaves the level alone, a
    // boost is taken off again by the preamp
    row("sbc-eq", "sbc", &[], "sbc", &[&["--eq", "1500:-6:2"]]).eq(&[(1500.0, -6.0, 2.0)]),
    row("aac-eq", "aac", &[], "aac", &[&["--eq", "1000:6:4"]]).eq(&[(1000.0, 6.0, 4.0)]),
    // 24-bit
    row("aptxhd-eq", "aptxhd", &[], "aptxhd", &[&["--eq", "1000:6:4"]]).eq(&[(1000.0, 6.0, 4.0)]),
    // bitpool 47
    row("sbcxq-44k", "sbcxq", &[], "sbcxq", &[&["--rate", "44100"]]),
    // What another program plays, instead of --test-tone
    row("sbc-system-sound", "sbc", &[], "sbc", &[]).system_sound(),
    row("sbc-own-device", "sbc", &[], "sbc", &[&["-m", "virtual"]]).system_sound(),
    // A codec chosen on its card that the sink does not list (the profile's
    // codec_forced, issue #86): LDAC to a sink that lists SBC only
    row("force-ldac", "ldac", &[&["--codecs", "sbc"]], "ldac", &[&["--force-codec"]]),
    // Auto takes SBC XQ over SBC
    row("auto-sbcxq", "auto", &[&["--codecs", "sbc"]], "sbcxq", &[]),
    // no dual channel: SBC
    row("auto-sbc-no-xq", "auto", &[&["--codecs", "sbc", "--sbc-no-dual"]], "sbc", &[]),
    // Dual channel listed but refused: SBC XQ falls back to SBC
    row("auto-sbcxq-refused", "auto", &[&["--codecs", "sbc", "--sbc-reject-dual"]], "sbc", &[]),
    // Max bitpool 35: SBC capped there
    row("sbc-bp35", "sbc", &[&["--codecs", "sbc", "--sbc-max-bitpool", "35"]], "sbc-bp35", &[]),
    // ... unless its card shows more than the sink lists (the profile's
    // unlisted_options, issue #86): BlueCaster's own range
    row(
        "sbc-bp35-unlisted",
        "sbc",
        &[&["--codecs", "sbc", "--sbc-max-bitpool", "35"]],
        "sbc",
        &[&["--unlisted-options"]],
    ),
    // Stops the codec causes (issue #86): a chosen codec the
    // sink does not list, one it holds for another source, a configuration
    // it refuses (SBC XQ's dual channel, chosen, so no SBC instead)
    refused("ldac-not-offered", "ldac", &[&["--codecs", "sbc"]], "Codec stop: ldac Unsupported"),
    refused("ldac-in-use", "ldac", &[&["--in-use", "ldac"]], "Codec stop: ldac InUse"),
    refused("sbcxq-chosen-refused", "sbcxq", &[&["--codecs", "sbc", "--sbc-reject-dual"]], "Codec stop: sbcxq Refused"),
    // Max bitpool 39 with dual channel (Moto buds+, issue #86): Auto takes
    // SBC XQ capped at 39, as PipeWire; below 29 it does not (plain SBC)
    row("auto-sbcxq-bp39", "auto", &[&["--codecs", "sbc", "--sbc-max-bitpool", "39"]], "sbcxq-bp39", &[]),
    row("auto-sbc-bp28", "auto", &[&["--codecs", "sbc", "--sbc-max-bitpool", "28"]], "sbc-bp28", &[]),
    row("sbcxq-bp45", "sbcxq", &[&["--sbc-max-bitpool", "45"]], "sbcxq-bp45", &[&["--rate", "44100"]]),
    // Its card's "Show only options it supports" off: bitpool 53 (issue #86)
    row("sbcxq-unlisted-53", "sbcxq", &[], "sbcxq-bp53", &[&["--unlisted-options", "--sbc-bitpool", "53"]]),
    // A sink that lists bitpool 250 (AirPods): 53 as usual; above 53 with
    // its card's "Show only supported options" off, the configuration up to
    // the bitpool asked for (issue #839)
    row("sbc-sink-bp250", "sbc", &[&["--codecs", "sbc", "--sbc-max-bitpool", "250"]], "sbc", &[]),
    row(
        "sbc-unlisted-200",
        "sbc",
        &[&["--codecs", "sbc"]],
        "sbc-bp200",
        &[&["--unlisted-options", "--sbc-bitpool", "200"]],
    ),
    row(
        "sbcxq-unlisted-120",
        "sbcxq",
        &[&["--codecs", "sbc"]],
        "sbcxq-bp120",
        &[&["--unlisted-options", "--sbc-bitpool", "120"]],
    ),
    // SBC frame setups other than the default (a profile's SBC settings)
    row(
        "sbc-8b-4sb-snr",
        "sbc",
        &[],
        "sbc-8b-4sb-snr",
        &[&["--sbc-blocks", "8", "--sbc-subbands", "4", "--sbc-alloc", "snr"]],
    ),
    row(
        "sbc-stereo-12b",
        "sbc",
        &[],
        "sbc-stereo-12b",
        &[&["--rate", "44100", "--sbc-mode", "stereo", "--sbc-blocks", "12", "--sbc-bitpool", "40"]],
    ),
    // SBC / SBC XQ with ABR (the adaptive bitpool): the emulated link keeps
    // up, so the bitpool stays at the ceiling; every frame within the range
    row("sbc-abr", "sbc", &[], "sbc", &[&["-a"]]),
    row("sbcxq-abr", "sbcxq", &[], "sbcxq", &[&["-a", "--rate", "44100"]]),
    // Developer mode's encode at send time, with ABR and without
    row("sbcxq-abr-hold", "sbcxq", &[], "sbcxq", &[&["-a", "--rate", "44100"]])
        .settings(r#"{"debug_mode": true, "dev_overrides": {"encode_at_send": true}}"#)
        .logs(&[&[core("encode at send time", Present)]]),
    row("ldac-hold", "ldac", &[], "ldac", &[])
        .settings(r#"{"debug_mode": true, "dev_overrides": {"encode_at_send": true}}"#)
        .logs(&[&[core("encode at send time", Present)]]),
    row("faststream-44k", "faststream", &[], "faststream", &[&["--rate", "44100"]]),
    // Auto never takes FastStream, even over SBC
    row("auto-not-faststream", "auto", &[&["--codecs", "sbc", "faststream", "--sbc-no-dual"]], "sbc", &[]),
    // Opus: 48 kHz whatever the capture rate asked for; Auto takes it over
    // AAC and SBC, and LHDC V5 over it (and over LDAC: issue #86's order)
    row("opus-from-44k", "opus", &[], "opus", &[&["--rate", "44100"]]),
    row("auto-opus", "auto", &[&["--codecs", "sbc", "aac", "opus"]], "opus", &[]),
    row("auto-lhdcv5-over-opus", "auto", &[&["--codecs", "sbc", "aac", "opus", "lhdcv5"]], "lhdcv5", &[]),
    row("auto-lhdcv5-over-ldac", "auto", &[&["--codecs", "sbc", "aac", "ldac", "lhdcv5"]], "lhdcv5", &[]),
    // A codec the sink does not offer, with a profile's fallback: the best
    // one it offers, not the next one below it (issue #86 round 8: Opus
    // asked of an EarFun gave aptX, not aptX Adaptive); aptX HD missing:
    // LDAC above it, not AAC below
    row("fallback-lhdcv5-to-ldac", "lhdcv5", &[&["--codecs", "sbc", "aac", "ldac"]], "ldac", &[&["--fallback"]]),
    // LHDC V5 low latency asked for (issue #543): the sink lists it (P9 0x40)
    row("lhdcv5-ll", "lhdcv5", &[], "lhdcv5", &[&["--lhdcv5-ll"]]).logs(&[&[
        core(LL_ASKED, Present),
        core("LHDC V5: encode interval 10 ms", Present),
        core("packets dropped after 100 ms (LHDC V5 low latency)", Present),
        core("LHDC V5: queue guard on", Present),
    ]]),
    row("fallback-aptxhd-to-ldac", "aptxhd", &[&["--codecs", "sbc", "aac", "ldac"]], "ldac", &[&["--fallback"]]),
    row("fallback-opus-to-aptxad", "opus", &[APTXAD_SINK], "aptxad", &[&["--fallback"]]),
    // Opus 05: 48 kHz from a 44.1 kHz request; Auto never takes it (AAC here)
    row("opus05-from-44k", "opus05", &[], "opus05", &[&["--rate", "44100"]]),
    row("auto-not-opus05", "auto", &[&["--codecs", "sbc", "aac", "opus05"]], "aac", &[]),
    // SSC (issue #700): HiFi (48 kHz, 24-bit) on Auto, 16-bit when asked for,
    // 44.1 kHz and UHQ (96 kHz) by the rate; a sink with 44.1 kHz only and no
    // unlimited flag gets that at 128 kbps; ABR; Auto never takes it
    row("ssc", "ssc", &[SSC_SINK], "ssc-hifi", &[])
        // SSC: the bit rate of each mode, 128 kbps without the unlimited flag
        .logs(&[&[core("encoder ready: SSC 192 kbps", Present)]]),
    row("ssc-48k-16bit", "ssc", &[SSC_SINK], "ssc-48k", &[&["--bits", "16"]]),
    row("ssc-44k", "ssc", &[SSC_SINK], "ssc-44k", &[&["--rate", "44100"]]),
    row("ssc-uhq", "ssc", &[SSC_SINK], "ssc-uhq", &[&["--rate", "96000"]])
        .logs(&[&[core("encoder ready: SSC 584 kbps", Present)]]),
    row("ssc-limited", "ssc", &[SSC_SINK, &["--ssc-flags", "0x20"]], "ssc-limited", &[])
        .logs(&[&[core("encoder ready: SSC 128 kbps", Present)]]),
    row("ssc-abr", "ssc", &[SSC_SINK], "ssc-hifi", &[&["-a"]]),
    row("auto-not-ssc", "auto", &[SSC_SINK], "aac", &[]),
    // aptX Adaptive (offered by the sink only when named, with SBC, AAC and
    // aptX as aptX Adaptive headsets list them: emu_sink.py): HQ, low latency
    // (SSRC 0xA1, 348-byte packets), an R2 sink in HQ and LL (frame types 3 /
    // 4), ABR, 48 kHz from a 44.1 kHz request; 96 kHz when asked for, in HQ
    // to an R2 sink that lists it (emu_sink.py's R2 caps do), else 48 kHz (an
    // R1 sink, low latency); Auto takes it over aptX and AAC (issue #86)
    row("aptxad", "aptxad", &[APTXAD_SINK], "aptxad", &[]),
    // aptX LL to a sink with the extended capabilities, which also offers
    // aptX Adaptive (a FiiO BTR13): a 17-byte configuration (issue #520)
    row(
        "aptxll-ext",
        "aptxll",
        &[&["--codecs", "sbc", "aac", "aptx", "aptxll", "aptxad", "--aptxll-ext"]],
        "aptxll",
        &[],
    ),
    row("aptxad-ll", "aptxad", &[APTXAD_SINK], "aptxad", &[&["-q", "ll"]]),
    row("aptxad-r2", "aptxad", &[APTXAD_SINK, &["--aptxad-r2"]], "aptxad-r2", &[]),
    row("aptxad-r2-ll", "aptxad", &[APTXAD_SINK, &["--aptxad-r2"]], "aptxad-r2", &[&["-q", "ll"]]),
    row("aptxad-abr", "aptxad", &[APTXAD_SINK], "aptxad", &[&["-a"]]),
    row("aptxad-from-44k", "aptxad", &[APTXAD_SINK], "aptxad", &[&["--rate", "44100"]]),
    row("aptxad-r2-96k", "aptxad", &[APTXAD_SINK, &["--aptxad-r2"]], "aptxad-r2-96k", &[&["--rate", "96000"]]),
    row(
        "aptxad-r2-96k-abr",
        "aptxad",
        &[APTXAD_SINK, &["--aptxad-r2"]],
        "aptxad-r2-96k",
        &[&["--rate", "96000", "-a"]],
    ),
    // Real sinks' rate bytes (issue #86): an EarFun Air Pro 4+ lists 0xD1
    // (96 kHz by Android's 0x80 bit, no 0x20), a Bose QC Ultra 0x51 (44.1
    // and 48 kHz only)
    row(
        "aptxad-r2-96k-earfun",
        "aptxad",
        &[APTXAD_SINK, &["--aptxad-r2", "--aptxad-rates", "0xD1"]],
        "aptxad-r2-96k",
        &[&["--rate", "96000"]],
    ),
    row(
        "aptxad-r2-96k-bose",
        "aptxad",
        &[APTXAD_SINK, &["--aptxad-r2", "--aptxad-rates", "0x51"]],
        "aptxad-r2",
        &[&["--rate", "96000"]],
    ),
    row("aptxad-r1-from-96k", "aptxad", &[APTXAD_SINK], "aptxad", &[&["--rate", "96000"]]),
    row(
        "aptxad-r2-ll-from-96k",
        "aptxad",
        &[APTXAD_SINK, &["--aptxad-r2"]],
        "aptxad-r2",
        &[&["--rate", "96000", "-q", "ll"]],
    ),
    row("auto-aptxad", "auto", &[APTXAD_SINK], "aptxad", &[]),
    // The rate on Auto: 48 kHz where the sink lists it, not its highest
    // (issue #86: 96 kHz only when chosen), to an R2 aptX Adaptive sink
    // that takes 96 kHz and an LDAC one; LDAC 96 kHz when chosen
    row("auto-aptxad-r2-48k", "auto", &[APTXAD_SINK, &["--aptxad-r2"]], "aptxad-r2", &[]),
    row("auto-ldac-48k", "auto", &[&["--codecs", "sbc", "aac", "ldac"]], "ldac-48k", &[]),
    row("ldac-chosen-96k", "ldac", &[&["--codecs", "sbc", "aac", "ldac"]], "ldac-96k", &[&["--rate", "96000"]]),
    // 18 free sink SEPs, LDAC the 14th: BTstack 1.8.1 overflowed its 10-entry
    // SEP discovery array (crash); none may be dropped either
    row("many-seps-ldac", "ldac", &[&["--extra-seps", "8"]], "ldac", &[]),
    // Huawei earbuds that list LDAC once told "sound quality first" on their
    // control channel (issue #30): LDAC chosen connects again and gets it,
    // with the mode off or on already, or when they end the link at the
    // write; earbuds without the mode, or another name, are left alone (a
    // write would give them LDAC here)
    row("huawei-ldac", "ldac", &[HUAWEI_SINK, &["--huawei", "off"]], "ldac", &[HUAWEI_NAME]).logs(&[&[
        sink(QUALITY_ON, Present),
        sink(QUALITY_OFF, Absent),
        core("Emulated phone", Absent),
    ]]),
    row("huawei-ldac-mode-on", "ldac", &[HUAWEI_SINK, &["--huawei", "on"]], "ldac", &[HUAWEI_NAME]),
    row("huawei-ldac-drop", "ldac", &[HUAWEI_SINK, &["--huawei", "off", "--huawei-drop"]], "ldac", &[HUAWEI_NAME]),
    row(
        "huawei-no-mode",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off", "--huawei-silent"]],
        "aac",
        &[HUAWEI_NAME, &["--fallback"]],
    )
    .logs(&[&[sink("Huawei control: 2BA2", Absent)]]),
    row(
        "huawei-other-vendor",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off"], OTHER_VENDOR],
        "aac",
        &[HUAWEI_NAME, &["--fallback"]],
    )
    .logs(&[&[sink("Huawei control", Absent)]]),
    // The write taken and still no LDAC: AAC, the mode back off when it was off
    row(
        "huawei-no-ldac",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off", "--huawei-no-ldac"]],
        "aac",
        &[HUAWEI_NAME, &["--fallback"]],
    )
    .logs(&[&[sink(QUALITY_ON, Present), sink(QUALITY_OFF, Present)]]),
    row(
        "huawei-no-ldac-drop",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off", "--huawei-no-ldac", "--huawei-drop"]],
        "aac",
        &[HUAWEI_NAME, &["--fallback"]],
    )
    .logs(&[&[sink(QUALITY_ON, Present), sink(QUALITY_OFF, Present)]]),
    row(
        "huawei-no-ldac-mode-on",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "on", "--huawei-no-ldac"]],
        "aac",
        &[HUAWEI_NAME, &["--fallback"]],
    )
    .logs(&[&[sink(QUALITY_ON, Present), sink(QUALITY_OFF, Absent)]]),
    // The serial port on a channel of its own, which SDP does not list
    row(
        "huawei-channel-1",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off", "--huawei-channel", "1"]],
        "ldac",
        &[HUAWEI_NAME],
    ),
    row(
        "huawei-channel-16",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off", "--huawei-channel", "16"]],
        "ldac",
        &[HUAWEI_NAME],
    ),
    // Their low latency (issue #842; developer mode only for now): turned on
    // when asked for, read and left alone when not, unused with developer
    // mode off
    row("huawei-low-latency", "aac", &[HUAWEI_SINK, &["--huawei", "off"]], "aac", &[HUAWEI_NAME, &["--earbuds-ll"]])
        .settings(DEVELOPER)
        .logs(&[&[sink(LOW_LATENCY_ON, Times(1)), core("Huawei: low latency set on", Times(1))]]),
    row("huawei-low-latency-kept", "aac", &[HUAWEI_SINK, &["--huawei", "off"]], "aac", &[HUAWEI_NAME])
        .settings(DEVELOPER)
        // The control session reads low latency again on its own channel
        .logs(&[&[
            sink("Huawei control: 2B6C 0200", Present),
            sink(LOW_LATENCY_ON, Absent),
            core("Huawei: low latency is off", Times(1)),
        ]]),
    row(
        "huawei-low-latency-developer-off",
        "aac",
        &[HUAWEI_SINK, &["--huawei", "off"]],
        "aac",
        &[HUAWEI_NAME, &["--earbuds-ll"]],
    )
    .logs(&[&[sink("Huawei control", Absent)]]),
    // Their other settings over the same channel (developer mode): read once
    // the stream runs, after the connection's low latency read closed its
    // channel; noise cancelling asked for
    row(
        "huawei-control",
        "aac",
        &[HUAWEI_SINK, &["--huawei", "off", "--huawei-control"]],
        "aac",
        &[HUAWEI_NAME, &["--noise-control", "anc"]],
    )
    .settings(DEVELOPER)
    .logs(&[&[
        sink("Huawei control: 0107 02000a000f00", Times(1)),
        sink("Huawei control: noise control mode 1 level 0", Times(1)),
        sink("Huawei control: 2B6C 01", Absent),
        core("Huawei: control channel open for noise control", Present),
        core("Buds: left 80%, right 60% (charging), case 40%", Present),
        core("Huawei: NoiseCancellation in force", Times(1)),
        core("multipoint on", Present),
    ]]),
    // Enco Free4 earbuds that cap LHDC V5 until asked for Hi-Res (issue #237):
    // one new connection for the write gives the first stream 1000 kbps, the
    // second goes by what they list, with no write; with the mode off or on
    // already, by the feature write (after the codec write when they list it,
    // issue #663), or ending the link for it
    row("oppo-hi-res", "lhdcv5", &[OPPO_SINK, &["--oppo", "off"]], "lhdcv5", &[OPPO_TWICE]).logs(&[&[
        sink(HI_RES_ON, Times(1)),
        core(ENCODED_400, Absent),
        core(ENCODED_1000, Times(2)),
        sink("AVDTP connection", Times(3)),
    ]]),
    row("oppo-hi-res-on", "lhdcv5", &[OPPO_SINK, &["--oppo", "on"]], "lhdcv5", &[OPPO_TWICE]).logs(&[&[
        sink(HI_RES_ON, Times(1)),
        core(ENCODED_400, Absent),
        core(ENCODED_1000, Times(2)),
    ]]),
    row("oppo-codec-write", "lhdcv5", &[OPPO_SINK, &["--oppo", "off", "--oppo-codec-write"]], "lhdcv5", &[OPPO_TWICE])
        .logs(&[&[
            sink(HI_RES_CODEC, Times(1)),
            sink(HI_RES_ON, Times(1)),
            core(ENCODED_400, Absent),
            core(ENCODED_1000, Times(2)),
        ]]),
    row("oppo-drop", "lhdcv5", &[OPPO_SINK, &["--oppo", "off", "--oppo-drop"]], "lhdcv5", &[OPPO_NAME]).logs(&[&[
        sink(HI_RES_ON, Present),
        core(ENCODED_1000, Present),
        core(ENCODED_400, Absent),
    ]]),
    // Asked once: three streams, one read of the earbuds
    row("oppo-once", "lhdcv5", &[OPPO_SINK, &["--oppo", "off"]], "lhdcv5", &[OPPO_NAME, &["--sessions", "3"]])
        .logs(&[&[sink("OPPO control: 0100", Times(1)), core(ENCODED_1000, Times(3))]]),
    // Nothing gained, seen after the new connection: Hi-Res back off when it
    // was off, as it was when it was on
    row("oppo-no-change", "lhdcv5", &[OPPO_SINK, &["--oppo", "off", "--oppo-no-change"]], "lhdcv5", &[OPPO_TWICE])
        .logs(&[&[
            sink(HI_RES_ON, Times(1)),
            sink(HI_RES_OFF, Times(1)),
            core(ENCODED_400, Times(2)),
            sink("AVDTP connection", Times(3)),
        ]]),
    row("oppo-no-change-on", "lhdcv5", &[OPPO_SINK, &["--oppo", "on", "--oppo-no-change"]], "lhdcv5", &[OPPO_TWICE])
        .logs(&[&[sink(HI_RES_ON, Times(1)), sink(HI_RES_OFF, Absent), core(ENCODED_400, Times(2))]]),
    // Another model (an Enco X4) asked the same way
    row(
        "oppo-other-product",
        "lhdcv5",
        &[OPPO_SINK, &["--oppo", "off", "--oppo-product", "06EC10"]],
        "lhdcv5",
        &[OPPO_TWICE],
    )
    .logs(&[&[sink(HI_RES_ON, Times(1)), core(ENCODED_400, Absent), core(ENCODED_1000, Times(2))]]),
    // Left alone: no feature write listed, spatial audio on, another name
    row("oppo-no-write", "lhdcv5", &[OPPO_SINK, &["--oppo", "off", "--oppo-no-write"]], "lhdcv5", &[OPPO_NAME])
        .logs(&[&[sink("OPPO control: 0403", Absent), core(ENCODED_400, Present)]]),
    row("oppo-spatial", "lhdcv5", &[OPPO_SINK, &["--oppo", "off", "--oppo-spatial"]], "lhdcv5", &[OPPO_NAME])
        .logs(&[&[sink("OPPO control: 0403", Absent), core(ENCODED_400, Present)]]),
    row(
        "oppo-x3",
        "lhdcv5",
        &[OPPO_SINK, &["--oppo", "off", "--oppo-product", "067410", "--device-id", "1:02B0:0000"], OTHER_NAME],
        "lhdcv5",
        &[&["--device-name", "test"]],
    )
    .logs(&[&[sink(HI_RES_ON, Times(1)), core(ENCODED_1000, Present)]]),
    row(
        "oppo-shared-chip",
        "lhdcv5",
        &[OPPO_SINK, &["--oppo", "off", "--oppo-product", "064C12", "--device-id", "1:02B0:0000"]],
        "lhdcv5",
        &[OPPO_TWICE],
    )
    .logs(&[&[
        sink("OPPO control: 0103", Times(1)),
        sink("OPPO control: 0403", Absent),
        sink("OPPO control: 041A", Absent),
        core(ENCODED_400, Times(2)),
    ]]),
    row("oppo-other-vendor", "lhdcv5", &[OPPO_SINK, &["--oppo", "off"], OTHER_VENDOR], "lhdcv5", &[OPPO_NAME])
        .logs(&[&[sink("OPPO control", Absent), core(ENCODED_400, Present)]]),
    // OPPO's noise control, batteries and presets while the stream runs
    // (developer mode only for now): read after Hi-Res, nothing written
    row("oppo-control", "lhdcv5", &[OPPO_SINK, &["--oppo", "on", "--oppo-control"]], "lhdcv5", &[OPPO_TWICE])
        .settings(DEVELOPER)
        .logs(&[&[
            sink(HI_RES_ON, Times(1)),
            core(ENCODED_1000, Times(2)),
            sink("OPPO control: 010C 0101", Present),
            sink("OPPO control: 0106", Present),
            sink("OPPO control: 010F", Present),
            sink("OPPO control: 010D 0111", Present),
            sink("OPPO control: 0404", Absent),
            sink("OPPO control: 0406", Absent),
            sink("OPPO control: 0403 11", Absent),
            core("OPPO: product 068C10 (OPPO's or OnePlus')", Present),
            core("OPPO: noise mode Off", Present),
            core("OPPO: equalizer preset Some(0)", Present),
        ]]),
    // Auto picks LHDC V5: asked the same way
    row("oppo-auto", "auto", &[OPPO_SINK, &["--oppo", "off"]], "lhdcv5", &[OPPO_NAME]).logs(&[&[
        sink(HI_RES_ON, Times(1)),
        core(ENCODED_1000, Times(1)),
        core(ENCODED_400, Absent),
    ]]),
    // vivo earbuds that advertise no LE Audio (issue #814): game mode turned
    // on, LE Audio looked for (none in their services here), game mode back
    // off when it was off, left on when it was on; once per earbuds; the
    // stream unchanged, also when they end the link at the write
    row("vivo-game-mode", "sbc", &[VIVO_SINK, &["--vivo", "off"]], "sbc", &[VIVO_NAME, &["--sessions", "2"]]).logs(&[
        &[
            sink(GAME_ON, Times(1)),
            sink(GAME_OFF, Times(1)),
            sink("vivo control: 000A/0300", Times(2)),
            core("vivo: game mode is 0", Times(1)),
        ],
    ]),
    row("vivo-game-mode-on", "sbc", &[VIVO_SINK, &["--vivo", "on"]], "sbc", &[VIVO_NAME])
        .logs(&[&[sink("vivo control: 001B/0151", Absent), core("vivo: game mode is 1", Times(1))]]),
    // Their noise control, batteries and presets while the stream runs
    // (developer mode only for now): read on the channel game mode used
    // before, nothing written, game mode as above
    row("vivo-control", "sbc", &[VIVO_SINK, &["--vivo", "off"]], "sbc", &[VIVO_NAME]).settings(DEVELOPER).logs(&[&[
        sink(GAME_ON, Times(1)),
        sink(GAME_OFF, Times(1)),
        core("vivo: game mode is 0", Times(1)),
        sink("vivo control: 001B/021B", Present),
        sink("vivo control: 001B/0230", Present),
        sink("vivo control: 001B/0207", Present),
        sink("vivo control: 001B/0218", Present),
        sink("vivo control: 001B/0130", Absent),
        sink("vivo control: 001B/0118", Absent),
        core("vivo: model DPD2327A, noise control", Present),
        core("vivo: noise mode Some(NoiseCancellation)", Present),
        core("vivo: equalizer preset Some(2)", Present),
    ]]),
    row("vivo-drop", "sbc", &[VIVO_SINK, &["--vivo", "off", "--vivo-drop"]], "sbc", &[VIVO_NAME]).logs(&[&[
        sink(GAME_ON, Times(1)),
        sink(GAME_OFF, Times(1)),
        core("vivo: connecting again", Times(2)),
    ]]),
    // The TWS 5 Pro's Device ID names their chip's maker (Bestechnic):
    // vivo's own service tells them
    row(
        "vivo-chip-device-id",
        "sbc",
        &[VIVO_SINK, &["--vivo", "off", "--device-id", "1:02B0:0000"]],
        "sbc",
        &[VIVO_NAME],
    )
    .logs(&[&[
        sink(GAME_ON, Times(1)),
        sink(GAME_OFF, Times(1)),
        core("vivo: Device ID 1:02B0:0000 (another maker's, their own service listed)", Times(1)),
    ]]),
    // Another maker's Device ID and no vivo service: left alone
    row(
        "vivo-not-theirs",
        "sbc",
        &[
            &[
                "--codecs",
                "sbc",
                "--log-level",
                "INFO",
                "--ctkd",
                "--ctkd-public-identity",
                "--dual-mode",
                "--le-audio-gatt",
                "no-ascs",
            ],
            OTHER_VENDOR,
        ],
        "sbc",
        &[],
    )
    .logs(&[&[core("vivo: Device ID 1:000A:0001 (not theirs)", Times(1))]]),
    // Sony headphones that list LDAC only in their sound quality mode (the
    // generic codec switch, vendor::CodecSwitch; developer mode only for now):
    // LDAC chosen sets it and connects again, on either generation (the
    // first one told by its control service, without a Device ID, or beside
    // a chip maker's), also when they ask to confirm and restart for it; left
    // alone with the mode on, or when they answer nothing; set back
    // when LDAC still does not come, and not asked again once the mode was
    // on already. The hint names Sony's app whenever LDAC falls back on them,
    // also with developer mode off (protocol unused)
    row("sony-ldac", "ldac", &[SONY_SINK, &["--sony", "off"]], "ldac", &[SONY_NAME]).settings(DEVELOPER).logs(&[
        SONY_CLEAN,
        &[
            sink(SONY_V2_SQ, Times(1)),
            sink(SONY_V2_STABLE, Absent),
            sink("Sony control: alerts on", Times(1)),
            sink("Sony control: ACK", Present),
            core("Sony: connection mode set to sound quality", Times(1)),
            sink("Sony control: 0C 98", Absent),
            core(SONY_HINT, Absent),
        ],
    ]),
    row(
        "sony-ldac-v1",
        "ldac",
        &[SONY_SINK, &["--sony", "off", "--sony-generation", "v1", "--device-id", "none"]],
        "ldac",
        &[SONY_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SONY_CLEAN,
        &[
            sink(SONY_V1_SQ, Times(1)),
            sink("Sony control: 0C 940100", Times(1)),
            core("Sony: no Device ID from the device, their own service listed", Times(1)),
            core("Sony: protocol V1 0x4010", Times(1)),
        ],
    ]),
    row("sony-ldac-mode-on", "ldac", &[SONY_SINK, &["--sony", "on"]], "ldac", &[SONY_NAME])
        .settings(DEVELOPER)
        // The mode is set already: nothing written (the noise control session
        // opens the service all the same)
        .logs(&[&[sink("Sony control: 0C e8", Absent), core(SONY_HINT, Absent)]]),
    row("sony-restart", "ldac", &[SONY_SINK, &["--sony", "off", "--sony-restart"]], "ldac", &[SONY_NAME])
        .settings(DEVELOPER)
        .logs(&[
            SONY_CLEAN,
            RESTARTED,
            &[
                sink(SONY_V2_SQ, Times(1)),
                sink("Sony control: 0C 98000001", Times(1)),
                sink("Sony control: restarting for connection mode 0", Times(1)),
                core("Sony: the headphones ask to confirm the change (alert 00): yes", Times(1)),
            ],
        ]),
    row("sony-no-mode", "ldac", &[SONY_SINK, &["--sony", "off", "--sony-silent"]], "aac", &[SONY_NAME])
        .settings(DEVELOPER)
        .logs(&[&[
            sink("Sony control: 0C e8", Absent),
            core("Sony: no answer to the protocol request", Times(1)),
            core(SONY_HINT, Present),
        ]]),
    row("sony-no-ldac", "ldac", &[SONY_SINK, &["--sony", "off", "--sony-no-ldac"]], "aac", &[SONY_NAME])
        .settings(DEVELOPER)
        .logs(&[SONY_CLEAN, &[sink(SONY_V2_SQ, Times(1)), sink(SONY_V2_STABLE, Times(1)), core(SONY_HINT, Present)]]),
    row(
        "sony-already-set",
        "ldac",
        &[SONY_SINK, &["--sony", "on", "--sony-no-ldac"]],
        "aac",
        &[SONY_NAME, &["--sessions", "2"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        SONY_CLEAN,
        &[sink("Sony control: 0C e602", Times(1)), sink("Sony control: 0C e8", Absent), core(SONY_HINT, Times(4))],
    ]),
    row("sony-chip-device-id", "ldac", &[SONY_SINK, &["--sony", "off"], OTHER_VENDOR], "ldac", &[SONY_NAME])
        .settings(DEVELOPER)
        .logs(&[
            SONY_CLEAN,
            &[
                sink(SONY_V2_SQ, Times(1)),
                sink(SONY_V2_STABLE, Absent),
                core("Sony: Device ID 1:000A:0001 (another maker's, their own service listed)", Times(1)),
            ],
        ]),
    row("sony-developer-off", "ldac", &[SONY_SINK, &["--sony", "off"]], "aac", &[SONY_NAME]).logs(&[&[
        sink("Sony control", Absent),
        core(SONY_HINT, Present),
        core("Sony: its protocol is used only in developer mode", Times(1)),
    ]]),
    // Nothing earbuds that list LDAC or LHDC V5 only while their hi-res codec
    // setting selects it (developer mode only for now): the codec chosen sets
    // it and connects again, also when they restart for it or list no Device
    // ID or a chip maker's (their control service tells them); left alone
    // with the setting on, when they answer nothing, or when their model
    // lacks the codec; set back when the codec still does not
    // come. The hint names Nothing's app, also with developer mode off
    row("nothing-ldac", "ldac", &[NOTHING_SINK, &["--nothing", "standard"]], "ldac", &[NOTHING_NAME])
        .settings(DEVELOPER)
        .logs(&[
            NOTHING_CLEAN,
            &[
                sink(NOTHING_LDAC, Times(1)),
                sink(NOTHING_STANDARD, Absent),
                sink("Nothing control: F001 ", Present),
                core("Nothing: model B171, hi-res codec standard (0)", Times(1)),
                core("Nothing: hi-res codec set to LDAC", Times(1)),
                core(NOTHING_HINT, Absent),
            ],
        ]),
    row("nothing-lhdc", "lhdcv5", &[NOTHING_SINK, &["--nothing", "standard"]], "lhdcv5", &[NOTHING_NAME])
        .settings(DEVELOPER)
        .logs(&[
            NOTHING_CLEAN,
            &[
                sink(NOTHING_LHDC, Times(1)),
                sink(NOTHING_STANDARD, Absent),
                core("Nothing: hi-res codec set to LHDC", Times(1)),
            ],
        ]),
    row(
        "nothing-ldac-no-device-id",
        "ldac",
        &[NOTHING_SINK, &["--nothing", "lhdc", "--device-id", "none"]],
        "ldac",
        &[NOTHING_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        NOTHING_CLEAN,
        &[
            sink(NOTHING_LDAC, Times(1)),
            sink(NOTHING_LHDC, Absent),
            core("Nothing: no Device ID from the device, their own service listed", Times(1)),
        ],
    ]),
    row("nothing-ldac-mode-on", "ldac", &[NOTHING_SINK, &["--nothing", "ldac"]], "ldac", &[NOTHING_NAME])
        .settings(DEVELOPER)
        .logs(&[&[sink(NOTHING_LDAC, Absent), sink(NOTHING_STANDARD, Absent), core(NOTHING_HINT, Absent)]]),
    row(
        "nothing-restart",
        "ldac",
        &[NOTHING_SINK, &["--nothing", "standard", "--nothing-restart"]],
        "ldac",
        &[NOTHING_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        NOTHING_CLEAN,
        RESTARTED,
        &[
            sink(NOTHING_LDAC, Times(1)),
            sink("Nothing control: accepting connections again", Times(1)),
            core("Nothing: connecting again for LDAC", Times(1)),
        ],
    ]),
    row(
        "nothing-no-mode",
        "ldac",
        &[NOTHING_SINK, &["--nothing", "standard", "--nothing-silent"]],
        "aac",
        &[NOTHING_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[&[
        sink("Nothing control: F01C", Absent),
        sink("Nothing control: C029", Times(1)),
        core("Nothing: no hi-res codec setting reported", Times(1)),
        core(NOTHING_HINT, Present),
    ]]),
    row(
        "nothing-no-ldac",
        "ldac",
        &[NOTHING_SINK, &["--nothing", "standard", "--nothing-no-codec"]],
        "aac",
        &[NOTHING_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        NOTHING_CLEAN,
        &[
            sink(NOTHING_LDAC, Times(1)),
            sink(NOTHING_STANDARD, Times(1)),
            core("Nothing: LDAC still not offered, setting the headphones back", Times(1)),
            core(NOTHING_HINT, Present),
        ],
    ]),
    row(
        "nothing-model-lacks",
        "ldac",
        &[NOTHING_SINK, &["--nothing", "standard", "--nothing-model", "B155"]],
        "aac",
        &[NOTHING_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        NOTHING_CLEAN,
        &[
            sink("Nothing control: F01C", Absent),
            core("Nothing: model B155 has no LDAC", Times(1)),
            core(NOTHING_HINT, Present),
        ],
    ]),
    row(
        "nothing-chip-device-id",
        "ldac",
        &[NOTHING_SINK, &["--nothing", "standard"], OTHER_VENDOR],
        "ldac",
        &[NOTHING_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        NOTHING_CLEAN,
        &[
            sink(NOTHING_LDAC, Times(1)),
            sink(NOTHING_STANDARD, Absent),
            core("Nothing: Device ID 1:000A:0001 (another maker's, their own service listed)", Times(1)),
        ],
    ]),
    row("nothing-developer-off", "ldac", &[NOTHING_SINK, &["--nothing", "standard"]], "aac", &[NOTHING_NAME]).logs(&[
        &[
            sink("Nothing control", Absent),
            core(NOTHING_HINT, Present),
            core("Nothing: its protocol is used only in developer mode", Times(1)),
        ],
    ]),
    // Soundcore earbuds that list LDAC only while it is turned on (the
    // generic codec switch; developer mode only for now): LDAC chosen turns
    // it on and connects again, whether the setting is read on its own, from
    // the state, or not at all (taken as off), also when they restart for it,
    // and when only their service's UUID prefix tells them (no Device ID, or
    // a chip maker's); left alone with LDAC on, or when they answer nothing;
    // set back off when LDAC still does not come
    row("soundcore-ldac", "ldac", &[SOUNDCORE_SINK, &["--soundcore", "off"]], "ldac", &[SOUNDCORE_NAME])
        .settings(DEVELOPER)
        .logs(&[
            SOUNDCORE_CLEAN,
            &[
                sink(SOUNDCORE_ON, Times(1)),
                sink(SOUNDCORE_OFF, Absent),
                sink("Soundcore control: 017f", Times(1)),
                core("Soundcore: LDAC set on", Times(1)),
                core(SOUNDCORE_HINT, Absent),
            ],
        ]),
    row(
        "soundcore-ldac-state",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-model", "b3035"]],
        "ldac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        &[
            sink(SOUNDCORE_ON, Times(1)),
            sink("Soundcore control: 017f", Absent),
            core("Soundcore: LDAC is off (state of 95 bytes)", Times(1)),
        ],
    ]),
    row(
        "soundcore-ldac-unread",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-model", "b3999"]],
        "ldac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        &[sink(SOUNDCORE_ON, Times(1)), sink(SOUNDCORE_OFF, Absent), core("Soundcore: LDAC taken as off", Times(1))],
    ]),
    row(
        "soundcore-ldac-no-device-id",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--device-id", "none"]],
        "ldac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        &[
            sink(SOUNDCORE_ON, Times(1)),
            core("Soundcore: no Device ID from the device, their own service listed", Times(1)),
            core("Soundcore: their own service, model digits B3947", Present),
        ],
    ]),
    // A model without LDAC, and earbuds that refuse the setting's own read:
    // nothing written, so LDAC never comes
    row(
        "soundcore-model-without-ldac",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-model", "b3959"]],
        "aac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[&[sink("Soundcore control: 01ff", Absent), core("Soundcore: this model has no LDAC", Times(1))]]),
    row(
        "soundcore-refused",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-refuse"]],
        "aac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[&[
        sink("Soundcore control: 01ff", Absent),
        sink("Soundcore control: 017f", Times(1)),
        core("Soundcore: the LDAC read refused, no such setting", Times(1)),
    ]]),
    row("soundcore-ldac-mode-on", "ldac", &[SOUNDCORE_SINK, &["--soundcore", "on"]], "ldac", &[SOUNDCORE_NAME])
        .settings(DEVELOPER)
        .logs(&[&[sink(SOUNDCORE_ON, Absent), sink(SOUNDCORE_OFF, Absent), core(SOUNDCORE_HINT, Absent)]]),
    row(
        "soundcore-restart",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-restart"]],
        "ldac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        RESTARTED,
        &[
            sink(SOUNDCORE_ON, Times(1)),
            sink(SOUNDCORE_OFF, Absent),
            sink("Soundcore control: restarting for LDAC 1", Times(1)),
            core("Soundcore: the control channel closed at the write", Times(1)),
        ],
    ]),
    row(
        "soundcore-no-mode",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-silent"]],
        "aac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[&[
        sink("Soundcore control: 01ff", Absent),
        core("Soundcore: no answer to the state request", Times(1)),
        core(SOUNDCORE_HINT, Present),
    ]]),
    row(
        "soundcore-no-ldac",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off", "--soundcore-no-ldac"]],
        "aac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        &[sink(SOUNDCORE_ON, Times(1)), sink(SOUNDCORE_OFF, Times(1)), core(SOUNDCORE_HINT, Present)],
    ]),
    row(
        "soundcore-chip-device-id",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "off"], OTHER_VENDOR],
        "ldac",
        &[SOUNDCORE_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        &[
            sink(SOUNDCORE_ON, Times(1)),
            sink(SOUNDCORE_OFF, Absent),
            core("Soundcore: Device ID 1:000A:0001 (another maker's, their own service listed)", Times(1)),
        ],
    ]),
    row(
        "soundcore-already-set",
        "ldac",
        &[SOUNDCORE_SINK, &["--soundcore", "on", "--soundcore-no-ldac"]],
        "aac",
        &[SOUNDCORE_NAME, &["--sessions", "2"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        SOUNDCORE_CLEAN,
        &[
            sink("Soundcore control: 017f", Times(1)),
            sink("Soundcore control: 01ff", Absent),
            core(SOUNDCORE_HINT, Present),
        ],
    ]),
    row("soundcore-developer-off", "ldac", &[SOUNDCORE_SINK, &["--soundcore", "off"]], "aac", &[SOUNDCORE_NAME]).logs(
        &[&[
            sink("Soundcore control", Absent),
            core(SOUNDCORE_HINT, Present),
            core("Soundcore: its protocol is used only in developer mode", Times(1)),
        ]],
    ),
    // EarFun earbuds that list LDAC or the aptX family, as their codec
    // setting chooses (the generic codec switch; developer mode only for
    // now): LDAC or aptX chosen sets it and connects again, also when they
    // restart for it; left alone with the setting as wanted, when they answer
    // nothing, or with another maker's Device ID; set back when LDAC still
    // does not come, and not asked again once the setting was as wanted. The
    // hint names EarFun's app whenever LDAC falls back on them, also with
    // developer mode off (protocol unused)
    row("earfun-ldac", "ldac", &[EARFUN_SINK, &["--earfun", "aptx"]], "ldac", &[EARFUN_NAME]).settings(DEVELOPER).logs(
        &[&[
            sink(EARFUN_LDAC, Times(1)),
            sink(EARFUN_APTX, Absent),
            core("EarFun: codec setting is aptX", Times(1)),
            core("EarFun: codec setting LDAC written (answered)", Times(1)),
            core(EARFUN_HINT, Absent),
        ]],
    ),
    row("earfun-aptx", "aptx", &[EARFUN_SINK, &["--earfun", "ldac"]], "aptx", &[EARFUN_NAME]).settings(DEVELOPER).logs(
        &[&[sink(EARFUN_APTX, Times(1)), sink(EARFUN_LDAC, Absent), core("EarFun: codec setting is LDAC", Times(1))]],
    ),
    row("earfun-ldac-mode-on", "ldac", &[EARFUN_SINK, &["--earfun", "ldac"]], "ldac", &[EARFUN_NAME])
        .settings(DEVELOPER)
        .logs(&[&[sink(EARFUN_LDAC, Absent), sink(EARFUN_APTX, Absent), core(EARFUN_HINT, Absent)]]),
    row("earfun-restart", "ldac", &[EARFUN_SINK, &["--earfun", "aptx", "--earfun-restart"]], "ldac", &[EARFUN_NAME])
        .settings(DEVELOPER)
        .logs(&[
            RESTARTED,
            &[
                sink(EARFUN_LDAC, Times(1)),
                sink("EarFun control: restarting for codec setting 08", Times(1)),
                core("EarFun: codec setting LDAC written, the earbuds restart", Times(1)),
            ],
        ]),
    row("earfun-no-mode", "ldac", &[EARFUN_SINK, &["--earfun", "aptx", "--earfun-silent"]], "aptxhd", &[EARFUN_NAME])
        .settings(DEVELOPER)
        .logs(&[&[
            sink("EarFun control: 000A/032F", Times(1)),
            sink("EarFun control: 000A/032E", Absent),
            core("EarFun: no answer to the codec read", Times(1)),
            core(EARFUN_HINT, Present),
        ]]),
    row("earfun-no-ldac", "ldac", &[EARFUN_SINK, &["--earfun", "aptx", "--earfun-no-ldac"]], "aptxhd", &[EARFUN_NAME])
        .settings(DEVELOPER)
        .logs(&[&[sink(EARFUN_LDAC, Times(1)), sink(EARFUN_APTX, Times(1)), core(EARFUN_HINT, Present)]]),
    row(
        "earfun-already-set",
        "ldac",
        &[EARFUN_SINK, &["--earfun", "ldac", "--earfun-no-ldac"]],
        "aac",
        &[EARFUN_NAME, &["--sessions", "2"]],
    )
    .settings(DEVELOPER)
    .logs(&[&[
        sink("EarFun control: 000A/032F", Times(1)),
        sink("EarFun control: 000A/032E", Absent),
        core(EARFUN_HINT, Present),
    ]]),
    row("earfun-other-vendor", "ldac", &[EARFUN_SINK, &["--earfun", "aptx"], OTHER_VENDOR], "aptxhd", &[EARFUN_NAME])
        .settings(DEVELOPER)
        // The codec switch leaves them alone; noise control's probe (Qualcomm's
        // Device ID names no maker) sends the firmware read and nothing else
        .logs(&[&[
            sink("EarFun control: 000A/032", Absent),
            sink("EarFun control: 000A/031", Absent),
            sink("EarFun control: 000A/0309", Present),
            core(EARFUN_HINT, Absent),
        ]]),
    row("earfun-developer-off", "ldac", &[EARFUN_SINK, &["--earfun", "aptx"]], "aptxhd", &[EARFUN_NAME]).logs(&[&[
        sink("EarFun control", Absent),
        core(EARFUN_HINT, Present),
        core("EarFun: its protocol is used only in developer mode", Times(1)),
    ]]),
    // Another maker's Device ID and no maker's service: every codec switch
    // leaves the device alone (developer mode on)
    row(
        "switch-not-theirs",
        "ldac",
        &[&["--codecs", "sbc", "aac", "--log-level", "INFO"], OTHER_VENDOR],
        "aac",
        &[&["--fallback"]],
    )
    .settings(DEVELOPER)
    .logs(&[&[
        core("Sony: Device ID 1:000A:0001 (not theirs)", Times(1)),
        core("Nothing: Device ID 1:000A:0001 (not theirs)", Times(1)),
        core("Soundcore: Device ID 1:000A:0001 (not theirs)", Times(1)),
        core("EarFun: Device ID 1:000A:0001 (not theirs)", Times(1)),
    ]]),
    // "Always" on another maker's serial port service: one read, nothing written
    row("earfun-always-not-earfun", "ldac", &[HUAWEI_SINK, &["--huawei", "off"], OTHER_VENDOR], "aac", &[EARFUN_NAME])
        .settings(r#"{"debug_mode": true, "dev_vendors": {"earfun": {"mode": "always"}}}"#)
        .logs(&[&[sink("Huawei control: ", Present), core("EarFun: no answer to the codec read", Times(1))]]),
    // Renamed, by the user or in the earbuds: the Device ID tells them, never
    // the name
    row(
        "oppo-renamed",
        "lhdcv5",
        &[OPPO_SINK, &["--oppo", "off"], OTHER_NAME],
        "lhdcv5",
        &[&["--device-name", "test", "--sessions", "2"]],
    )
    .logs(&[&[
        sink(HI_RES_ON, Times(1)),
        core(ENCODED_400, Absent),
        core(ENCODED_1000, Times(2)),
        core("OPPO: Device ID 1:079A:0001 (theirs)", Times(1)),
    ]]),
    row(
        "huawei-renamed",
        "ldac",
        &[HUAWEI_SINK, &["--huawei", "off"], OTHER_NAME],
        "ldac",
        &[&["--device-name", "test"]],
    )
    .logs(&[&[sink(QUALITY_ON, Present), core("Huawei: Device ID 1:027D:0001 (theirs)", Present)]]),
    // AirPods (issue #595): the control channel opened after the stream
    // starts, each bud's battery, a listening mode set and confirmed; Adaptive
    // taken or echoed as the mode in force; the earbuds opening the channel
    // themselves, or not answering the connect; a model without noise
    // control; another name is left alone
    row(
        "airpods",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2"]],
        "aac",
        &[AIRPODS_NAME, &["--noise-control", "transparency"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        AIRPODS_UP,
        &[
            sink("AirPods: listening mode set to 3", Times(1)),
            core("noise control Transparency of Off/NoiseCancellation/Transparency/Adaptive", Present),
            core("AirPods: asking for Transparency", Times(1)),
            core("AirPods: no answer to", Absent),
        ],
    ]),
    row(
        "airpods-adaptive",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2"]],
        "aac",
        &[AIRPODS_NAME, &["--noise-control", "adaptive"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        AIRPODS_UP,
        &[sink("AirPods: listening mode set to 4", Times(1)), core("noise control Adaptive of", Present)],
    ]),
    row(
        "airpods-no-adaptive",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2", "--airpods-no-adaptive"]],
        "aac",
        &[AIRPODS_NAME, &["--noise-control", "adaptive"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        AIRPODS_UP,
        &[
            sink("AirPods: listening mode 4 refused", Times(1)),
            core("AirPods: asked for Adaptive, they keep Off", Times(1)),
            core("noise control Off of Off/NoiseCancellation/Transparency,", Present),
        ],
    ]),
    row("airpods-pro1", "aac", &[AIRPODS_SINK, &["--airpods", "pro"]], "aac", &[AIRPODS_NAME])
        .settings(DEVELOPER)
        // The model number tells a first-generation Pro: no Adaptive
        .logs(&[
            AIRPODS_UP,
            &[
                core("AirPods: model A2084 (known)", Times(1)),
                core("noise control Off of Off/NoiseCancellation/Transparency,", Present),
            ],
        ]),
    row(
        "airpods-they-open",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2", "--airpods-opens"]],
        "aac",
        &[AIRPODS_NAME, &["--noise-control", "anc"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        AIRPODS_UP,
        &[
            sink("AirPods: opened the channel", Times(1)),
            core("AirPods: they opened the control channel", Times(1)),
            sink("AirPods: listening mode set to 2", Times(1)),
        ],
    ]),
    row(
        "airpods-silent-connect",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2", "--airpods-silent-connect"]],
        "aac",
        &[AIRPODS_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[
        &[
            sink("AirPods: host features ff00000000000000", Times(1)),
            sink("AirPods: notifications ffffffff", Times(1)),
            sink("AirPods: reported", Times(1)),
            core("Buds: left 75% (charging), right 80%, case 30%", Present),
            core("Buds: left 75% (charging), right 79%, case -", Present),
            core("ear InEar/InEar", Present),
        ],
        &[sink("AirPods: connect 01000200", Times(1)), core("AirPods: connected (status", Absent)],
    ]),
    row(
        "airpods-plain",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "plain", "--name", "AirPods"]],
        "aac",
        &[&["--device-name", "AirPods", "--noise-control", "anc"]],
    )
    .settings(DEVELOPER)
    // A model in no table: every mode offered, then what the earbuds answer
    // (#595); no answer at all hides noise control
    .logs(&[
        AIRPODS_UP,
        &[
            core("AirPods: model A0000 (not known", Times(1)),
            sink("AirPods: listening mode 2 ignored", Times(1)),
            core("AirPods: no answer to NoiseCancellation", Times(1)),
        ],
    ]),
    row(
        "airpods-new",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "new"]],
        "aac",
        &[AIRPODS_NAME, &["--noise-control", "adaptive"]],
    )
    .settings(DEVELOPER)
    .logs(&[
        AIRPODS_UP,
        &[
            core("AirPods: model A0001 (not known", Times(1)),
            sink("AirPods: listening mode 4 refused", Times(1)),
            core("AirPods: asked for Adaptive, they keep Off", Times(1)),
            core("noise control Off of Off/NoiseCancellation/Transparency,", Present),
        ],
    ]),
    // ("(?m)^Buds:" is searched as plain text, here and below, so it never
    // fails. Kept as in run_test.py)
    row("airpods-other-vendor", "aac", &[AIRPODS_SINK, &["--airpods", "pro2"], OTHER_VENDOR], "aac", &[AIRPODS_NAME])
        .settings(DEVELOPER)
        .logs(&[&[sink("AirPods:", Absent), core("(?m)^Buds:", Absent)]]),
    row(
        "airpods-renamed",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2"], OTHER_NAME],
        "aac",
        &[&["--device-name", "Other Buds"]],
    )
    .settings(DEVELOPER)
    .logs(&[AIRPODS_UP]),
    // A Device ID record without L2CAP in it, as AirPods 4 list it (#595)
    row(
        "airpods-pnp-only",
        "aac",
        &[AIRPODS_SINK, &["--airpods", "pro2", "--device-id-without-protocols"]],
        "aac",
        &[AIRPODS_NAME],
    )
    .settings(DEVELOPER)
    .logs(&[AIRPODS_UP, &[core("AirPods: Device ID 1:004C:2014 (theirs)", Times(1))]]),
    // Developer mode only for now: off, the earbuds are left alone
    row("airpods-developer-off", "aac", &[AIRPODS_SINK, &["--airpods", "pro2"]], "aac", &[AIRPODS_NAME])
        .logs(&[&[sink("AirPods:", Absent), core("(?m)^Buds:", Absent)]]),
    // Developer mode's vendor settings: OPPO's protocol for
    // earbuds of any name, for none, and Hi-Res asked on every connection
    row("oppo-always", "lhdcv5", &[OPPO_SINK, &["--oppo", "off", "--device-id", "none"], OTHER_NAME], "lhdcv5", &[])
        .settings(r#"{"debug_mode": true, "dev_vendors": {"oppo": {"mode": "always"}}}"#)
        .logs(&[&[sink(HI_RES_ON, Times(1)), core(ENCODED_1000, Times(1)), core("remote name of", Absent)]]),
    row("oppo-never", "lhdcv5", &[OPPO_SINK, &["--oppo", "off"]], "lhdcv5", &[OPPO_NAME])
        .settings(r#"{"debug_mode": true, "dev_vendors": {"oppo": {"mode": "never"}}}"#)
        .logs(&[&[sink("OPPO control", Absent), core(ENCODED_400, Present)]]),
    // (earbuds that keep their limit: each stream asks, gains nothing, undoes it)
    row(
        "oppo-every-connection",
        "lhdcv5",
        &[OPPO_SINK, &["--oppo", "off", "--oppo-no-change"]],
        "lhdcv5",
        &[OPPO_TWICE],
    )
    .settings(r#"{"debug_mode": true, "dev_vendors": {"oppo": {"options": ["every_connection"]}}}"#)
    .logs(&[&[
        sink(HI_RES_ON, Times(2)),
        sink(HI_RES_OFF, Times(2)),
        core(ENCODED_400, Times(2)),
        sink("AVDTP connection", Times(4)),
    ]]),
    // LE keys derived from the link key (issue #86): asked
    // after pairing, and the sink's LTK, IRK and
    // identity address kept; the next connection, from a sink
    // that lists SMP over BR/EDR only from then on; none from a sink without
    // it, one that refuses or one that never answers; with developer mode
    // off too (LE Audio runs for everyone); the stream as always
    row("ctkd", "sbc", &[CTKD_SINK], "sbc", &[&["--sessions", "2"]])
        .settings(DEVELOPER_LE_AUDIO)
        .le_keys()
        // Paired once: the link key stays valid after the keys (a later
        // connection authenticates with it), and they are asked for only once
        .logs(&[&[
            core(CTKD_GIVEN, Times(1)),
            sink("CTKD: keys LTK", Times(1)),
            core(PAIRED, Times(1)),
            core(CTKD_ASKING, Absent),
        ]]),
    row(
        "ctkd-next-connection",
        "sbc",
        &[CTKD_SINK, &["--ctkd-from", "2", "--ctkd-public-identity"]],
        "sbc",
        &[&["--sessions", "3"]],
    )
    .settings(DEVELOPER_LE_AUDIO)
    .le_keys()
    .logs(&[&[
        sink("SMP over BR/EDR not listed (connection 1)", Times(1)),
        sink("SMP over BR/EDR listed (connection 2)", Times(1)),
        core(CTKD_ASKING, Times(1)),
        core(CTKD_GIVEN, Times(1)),
        sink("CTKD: keys LTK", Times(1)),
        core(PAIRED, Times(1)),
    ]]),
    row("ctkd-unlisted", "sbc", &[CTKD_SINK, &["--ctkd-from", "99"]], "sbc", &[]).settings(DEVELOPER_LE_AUDIO).logs(&[
        &[
            sink("SMP over BR/EDR not listed", Present),
            core(CTKD_GIVEN, Absent),
            sink("CTKD:", Absent),
            core("CTKD: 00:A2:D0:00:00:02 does not take SMP over BR/EDR", Present),
        ],
    ]),
    row("ctkd-refused", "sbc", &[CTKD_SINK, &["--ctkd-refuse"]], "sbc", &[]).settings(DEVELOPER_LE_AUDIO).logs(&[&[
        sink("CTKD: refusing", Times(1)),
        core(CTKD_GIVEN, Absent),
        sink("CTKD: keys LTK", Absent),
        core("CTKD: no LE keys from 00:A2:D0:00:00:02 (Refused", Times(1)),
    ]]),
    row("ctkd-silent", "sbc", &[CTKD_SINK, &["--ctkd-silent"]], "sbc", &[]).settings(DEVELOPER_LE_AUDIO).logs(&[&[
        sink("CTKD: ignoring SMP PDU", Present),
        core(CTKD_GIVEN, Absent),
        // NoAnswer after SM's 30 s (--duration 35), else the link ends
        // first and the next connection asks again (NotAsked)
        core("CTKD: no LE keys from 00:A2:D0:00:00:02 (", Times(1)),
    ]]),
    row("ctkd-developer-off", "sbc", &[CTKD_SINK], "sbc", &[])
        .settings(r#"{"debug_mode": false, "le_audio_experimental": true}"#)
        .le_keys()
        .logs(&[&[
            core(CTKD_GIVEN, Times(1)),
            sink("CTKD: keys LTK", Times(1)),
            core("LE Audio: initializing", Present),
        ]]),
    // A classic device whose LE side has LE Audio in its GATT services only,
    // advertised without it (issue #814): with LE keys from its pairing, its
    // services are read over LE with those keys (never a pairing), once; PACS
    // and ASCS found save its LE Audio side, classic first; none found ends
    // the looks; no keys, no look. vivo earbuds get the same look after game
    // mode, not a second one.
    row("le-gatt-found", "sbc", &[LE_GATT_SINK, &["on"]], "sbc", &[&["--sessions", "2"]])
        .settings(LE_AUDIO)
        .le_side(true, Look::Done)
        .logs(&[&[
            core(CTKD_GIVEN, Times(1)),
            sink(LE_GATT_LINK, Times(1)),
            core("ms: LeAudio", Times(1)),
            core(LE_SIDE_SAVED, Times(1)),
            core(LE_PAIRED, Absent),
            core("wanted to pair", Absent),
        ]]),
    row("le-gatt-no-ascs", "sbc", &[LE_GATT_SINK, &["no-ascs"]], "sbc", &[&["--sessions", "2"]])
        .settings(LE_AUDIO)
        .le_side(false, Look::Done)
        .logs(&[&[
            core(CTKD_GIVEN, Times(1)),
            sink(LE_GATT_LINK, Times(1)),
            core("ms: NoLeAudio", Times(1)),
            core(LE_SIDE_SAVED, Absent),
            core(LE_PAIRED, Absent),
        ]]),
    row("le-gatt-no-keys", "sbc", &[LE_GATT_SINK, &["on", "--ctkd-from", "99"]], "sbc", &[])
        .settings(LE_AUDIO)
        .le_side(false, Look::Done)
        .logs(&[&[
            sink(LE_GATT_LINK, Absent),
            core("Checking the earbuds for LE Audio", Absent),
            core(LE_PAIRED, Absent),
        ]]),
    row(
        "le-gatt-vivo",
        "sbc",
        &[VIVO_SINK, &["--vivo", "off"], LE_GATT_KEYS, &["on"]],
        "sbc",
        &[VIVO_NAME, &["--sessions", "2"]],
    )
    .settings(LE_AUDIO)
    .le_side(true, Look::Done)
    .logs(&[&[
        sink(GAME_ON, Times(1)),
        sink(GAME_OFF, Absent),
        sink(LE_GATT_LINK, Times(1)),
        core("vivo: LE Audio found with game mode on (Services)", Times(1)),
        core(LE_SIDE_SAVED, Times(1)),
        core(LE_PAIRED, Absent),
        core("vivo: game mode is on, for their LE Audio side", Times(1)),
    ]]),
    // vivo earbuds 3.1.7-beta.1 marked as looked at (vivo_checked) after a
    // look that failed, with no record of the look: game mode and the look
    // again; a first LE link that goes down as it is set up
    // is connected again: after 0x08 by the look, after 0x3E (failed to be
    // established) by the LE connect itself
    row(
        "le-gatt-vivo-beta1",
        "sbc",
        &[VIVO_SINK, &["--vivo", "off"], LE_GATT_KEYS, &["on"]],
        "sbc",
        &[VIVO_NAME, &["--sessions", "2"]],
    )
    .settings(LE_AUDIO)
    .device_codecs(r#"{"00:A2:D0:00:00:02": {"keys": ["sbc", "aac"], "vivo_checked": true}}"#)
    .le_side(true, Look::Done)
    .logs(&[&[
        sink(GAME_ON, Times(1)),
        sink(GAME_OFF, Absent),
        sink(LE_GATT_LINK, Times(1)),
        core("vivo: LE Audio found with game mode on (Services)", Times(1)),
        core(LE_SIDE_SAVED, Times(1)),
    ]]),
    // vivo earbuds whose LE Audio side is saved and whose game mode went off
    // since (issue #947): the next classic connection turns it on again
    row(
        "le-gatt-vivo-game-lost",
        "sbc",
        &[VIVO_SINK, &["--vivo", "off", "--vivo-game-lost"], LE_GATT_KEYS, &["on"]],
        "sbc",
        &[VIVO_NAME, &["--sessions", "2"]],
    )
    .settings(LE_AUDIO)
    .le_side(true, Look::Done)
    .logs(&[&[
        sink(GAME_ON, Times(2)),
        sink(GAME_OFF, Absent),
        sink("game mode lost with the link", Times(2)),
        sink(LE_GATT_LINK, Times(1)),
        core(LE_SIDE_SAVED, Times(1)),
        core("vivo: game mode is off, turning it on for their LE Audio side", Times(1)),
    ]]),
    row("le-gatt-retry", "sbc", &[LE_GATT_SINK, &["on", "--le-drop-first", "08"]], "sbc", &[&["--sessions", "2"]])
        .settings(LE_AUDIO)
        .le_side(true, Look::Done)
        .logs(&[&[
            sink("LE GATT: dropping the first LE link (0x08)", Times(1)),
            sink(LE_GATT_LINK, Times(2)),
            core(LE_CUT_RETRIED, Times(1)),
            core("ms: LeAudio", Times(1)),
            core(LE_SIDE_SAVED, Times(1)),
            core("the link went down while it was being secured (0x13)", Absent),
            core(LE_PAIRED, Absent),
        ]]),
    // vivo earbuds that gave no LE keys: game mode on, their adverts looked
    // at (never an LE connection); back off when they show no LE Audio, left
    // on when they do; a failed try each time
    row("vivo-adverts-only", "sbc", &[VIVO_NO_KEYS, &["--vivo", "off"]], "sbc", &[VIVO_NAME])
        .settings(LE_AUDIO)
        .le_side(false, Look::Tried)
        .logs(&[&[
            sink(GAME_ON, Times(1)),
            sink(GAME_OFF, Times(1)),
            sink(LE_GATT_LINK, Absent),
            core("vivo: no LE keys from their pairing", Times(1)),
            core("LE Audio check: 1 of 3 tries failed", Times(1)),
        ]]),
    row(
        "vivo-adverts-le-audio",
        "sbc",
        &[VIVO_NO_KEYS, &["--vivo", "off", "--vivo-le-audio-adv"]],
        "sbc",
        &[VIVO_NAME],
    )
    .settings(LE_AUDIO)
    .le_side(false, Look::Tried)
    .logs(&[&[
        sink(GAME_ON, Times(1)),
        sink(GAME_OFF, Absent),
        sink("advertising LE Audio (CAS)", Times(1)),
        sink(LE_GATT_LINK, Absent),
        core("vivo: LE Audio found with game mode on (Advertised)", Times(1)),
        core("LE Audio check: 1 of 3 tries failed", Times(1)),
    ]]),
    row("le-gatt-retry-3e", "sbc", &[LE_GATT_SINK, &["on", "--le-drop-first", "3e"]], "sbc", &[&["--sessions", "2"]])
        .settings(LE_AUDIO)
        .le_side(true, Look::Done)
        .logs(&[&[
            sink("LE GATT: dropping the first LE link (0x3E)", Times(1)),
            sink(LE_GATT_LINK, Times(2)),
            core("the link failed to be established, connecting again (1 of", Times(1)),
            core("ms: LeAudio", Times(1)),
            core(LE_SIDE_SAVED, Times(1)),
            core(LE_PAIRED, Absent),
        ]]),
    // The capture in the session agent (--session-agent, or its first name
    // --capture-agent: the test tone made there, its PCM through shared
    // memory, requests over the agent pipe): the decoded tone shows it
    // arrives intact; a 44.1 kHz source reaches the encoder as it is; an
    // agent killed mid-stream ends the capture as a lost device
    // does, and the core starts a new one. Two cases have an agent started by
    // hand before the core serves it (the core starts none): it goes back to
    // waiting when the core exits, or is killed mid-stream and the core starts
    // its own
    row("sbc-agent", "sbc", &[], "sbc", &[&["--session-agent"]]).logs(&[AGENT_ON]),
    row("aac-agent", "aac", &[], "aac", &[&["--capture-agent"]]).logs(&[AGENT_ON]),
    row("sbcxq-44k-agent", "sbcxq", &[], "sbcxq", &[&["--rate", "44100", "--session-agent"]])
        .logs(&[AGENT_ON, &[core("capture: 44100 Hz, 2 channel(s), F32", Present)]]),
    row("sbc-agent-killed", "sbc", &[], "sbc", &[&["--session-agent"]]).agent_killed(0.7).logs(&[&[
        core("capture agent: the agent exited, capture lost", Times(1)),
        core("audio capture ended (Some(AgentLost))", Times(1)),
        core("audio capture: device opened again, capturing", Times(1)),
        core("session agent: started (process", Times(2)),
        core("session agent: connected (process", Times(2)),
        core("capture agent: capturing", Times(2)),
    ]]),
    row("sbc-agent-first", "sbc", &[], "sbc", &[&["--session-agent"]]).agent_first().logs(&[&[
        core("session agent: started (process", Absent),
        core("session agent: connected (process", Times(1)),
        core("capture agent: capturing", Times(1)),
        core("[agent] capture agent: channel opened (1 open)", Present),
        core("capture agent: the agent exited", Absent),
        agent("session agent: waiting for a core", Times(2)),
        agent("session agent: the core went away, waiting for the next one", Times(1)),
    ]]),
    row("sbc-agent-replaced", "sbc", &[], "sbc", &[&["--session-agent"]]).agent_first().agent_killed(0.7).logs(&[&[
        core("session agent: started (process", Times(1)),
        core("session agent: connected (process", Times(2)),
        core("capture agent: the agent exited, capture lost", Times(1)),
        core("audio capture ended (Some(AgentLost))", Times(1)),
        core("audio capture: device opened again, capturing", Times(1)),
        core("capture agent: capturing", Times(2)),
    ]]),
];
