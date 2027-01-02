//! The cases with several headphones.

#[derive(Debug)]
pub struct Row {
    pub name: &'static str,
    /// Of `bluecaster-core`
    pub core: &'static [&'static str],
    /// What the first headphones report, in ms
    pub first_delay: Option<f32>,
    /// The only codecs the second ones list
    pub second_codecs: &'static [&'static str],
    pub second_delay: Option<f32>,
    /// The configurations of the two streams, by name in [`CONFIGS`]
    pub first: &'static str,
    pub second: &'static str,
    /// What BlueCaster's log must have, and what not
    pub logs: &'static [&'static str],
    pub never: &'static [&'static str],
}

/// How long the stream lasts, in seconds, where no phone plays
pub const DURATION: u32 = 8;
/// The second stream before the switch
pub const SWITCHES_FROM: &str = "aac";

#[rustfmt::skip]
pub const CONFIGS: &[(&str, &str)] = &[
    ("sbc", "SBC 48000 Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53$"),
    ("sbc-44k", "SBC 44100 Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53$"),
    // Auto takes it where the headphones list dual channel
    ("sbcxq", "SBC 48000 Hz, dual channel, 16 blocks, 8 subbands, loudness, bitpool 2-43$"),
    ("aac", "AAC .*48000 Hz"),
    ("opus", "Opus .*48000 Hz"),
    ("aptx", r"aptX \d"),
    ("aptxhd", r"aptX HD \d"),
];

const AAC_BY_AUTO: &str = "more headphones: AAC (Auto, Modest budget)";
const SBC_BY_AUTO: &str = "more headphones: SBC (Auto, Modest budget)";
const PLAIN: Row = Row {
    name: "",
    core: &["-c", "sbcxq"],
    first_delay: None,
    second_codecs: &["sbc"],
    second_delay: None,
    first: "sbcxq",
    second: "sbc",
    logs: &[],
    never: &[],
};

pub const ROWS: &[Row] = &[
    // The same kind of endpoint on both connections
    Row {
        name: "multi-same",
        core: &["-c", "sbcxq", "--also-codec", "sbcxq"],
        second: "sbcxq",
        logs: &["more headphones: SBC XQ (chosen)"],
        ..PLAIN
    },
    Row { name: "multi-codecs", second_codecs: &["aac"], second: "aac", logs: &[AAC_BY_AUTO], ..PLAIN },
    // Opus knows 48 kHz only: the second stream is resampled
    Row {
        name: "multi-rates",
        core: &["-c", "sbc", "--rate", "44100", "--also-codec", "opus"],
        second_codecs: &["opus"],
        first: "sbc-44k",
        second: "opus",
        logs: &["more headphones: Opus (chosen)"],
        ..PLAIN
    },
    // Auto takes the stream's codec, at a modest bit rate
    Row {
        name: "multi-auto-modest",
        core: &["-c", "aac"],
        second_codecs: &["aptxhd", "aac"],
        first: "aac",
        second: "aac",
        logs: &[AAC_BY_AUTO, "AAC: bit rate limited to 192000 bps"],
        ..PLAIN
    },
    Row {
        name: "multi-auto-no-hd",
        second_codecs: &["ldac", "aptxhd", "aptx"],
        second: "aptx",
        logs: &["more headphones: aptX (Auto, Modest budget)"],
        ..PLAIN
    },
    Row {
        name: "multi-manual",
        core: &["-c", "sbcxq", "--also-codec", "aptxhd"],
        second_codecs: &["aptxhd", "aac"],
        second: "aptxhd",
        logs: &["more headphones: aptX HD (chosen)"],
        ..PLAIN
    },
    // The second ones connect again with another codec, the first ones play on
    Row {
        name: "multi-switch",
        core: &["-c", "sbcxq", "--also-codec", "aptxhd", "--also-codec-at", "3"],
        second_codecs: &["aptxhd", "aac"],
        second: "aptxhd",
        logs: &[
            AAC_BY_AUTO,
            "output 1: another codec chosen",
            "output 1 connecting again for its codec",
            "more headphones: aptX HD (chosen)",
        ],
        ..PLAIN
    },
    // The second ones are added 2 s into the stream, and removed 4 s later
    Row {
        name: "multi-join-leave",
        core: &["-c", "sbcxq", "--also-at", "2", "--also-for", "4"],
        logs: &[SBC_BY_AUTO, "More headphones: 00:A2:D0:00:00:05 removed"],
        ..PLAIN
    },
    // Whoever plays sooner gets the sound later
    Row {
        name: "multi-align",
        first_delay: Some(150.0),
        second_delay: Some(50.0),
        logs: &["more headphones: output 1 gets the audio 100 ms later"],
        never: &["the stream's headphones get the audio"],
        ..PLAIN
    },
    // Added 2 s into the stream: added at once, they would play before or
    // after the first audio, by chance, and there would be a pause or none
    Row {
        name: "multi-align-first",
        core: &["-c", "sbcxq", "--also-at", "2"],
        first_delay: Some(50.0),
        second_delay: Some(150.0),
        logs: &["the stream's headphones get the audio 100 ms later"],
        ..PLAIN
    },
    // A phone plays AAC to the A2DP sink tool meanwhile
    Row { name: "multi-sink-tool", ..PLAIN },
    // Both headphones play what the phone sends to the tool
    Row { name: "multi-relay", ..PLAIN },
    // The headphones of the stream itself are to be added, too
    Row {
        name: "multi-own",
        logs: &[SBC_BY_AUTO, "More headphones: 00:A2:D0:00:00:02 not added (the stream's own headphones)"],
        never: &["More headphones: 00:A2:D0:00:00:02 added"],
        ..PLAIN
    },
];
