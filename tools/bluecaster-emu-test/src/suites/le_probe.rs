//! BlueCaster streams to `bluecaster-lea-probe` ([`crate::le_probe`]).

use super::{Needs, Suite};
use crate::case::{Case, Steps};
use crate::le_probe::{LeProbeCase, Then};

const LC3: LeProbeCase = LeProbeCase {
    probe: &[],
    bluecaster: &[],
    said: &[
        "advertising as \"LEA Probe\" (00:A2:D0:00:00:02/P), profile earfun-air-pro-4",
        "ASE 2: Config Codec target latency 3 PHY 2 LC3; config (19 bytes) 02 01 08 02 02 01 05 03 02 00 00 00 03 04 9b 00 02 05 01 -> Sampling_Frequency=08, Frame_Duration=01, Audio_Channel_Allocation=02 00 00 00, Octets_Per_Codec_Frame=9b 00, Codec_Frame_Blocks_Per_SDU=01",
        "SDU interval 10000 us framing 0 PHY 2 max SDU 155 RTN 2 max latency 20 ms",
        "ASE 1 (SINK) -> STREAMING",
        "iso_interval 10.0",
        "ASE 1 (SINK) -> IDLE",
    ],
    length: 155,
    microphone: None,
    then: Then::Nothing,
};

const CASES: &[(&str, LeProbeCase)] = &[
    ("probe-lc3", LC3),
    (
        "probe-game",
        LeProbeCase {
            bluecaster: &["--le-game-mode"],
            said: &["vendor company 0x000A codec 0x0002; config (13 bytes) ", "SDU interval 6250 us"],
            length: 108,
            then: Then::Replay,
            ..LC3
        },
    ),
    ("probe-microphone", MICROPHONE),
    (
        "probe-preferred",
        LeProbeCase {
            probe: &["--preferred-framing", "1", "--preferred-rtn", "5", "--preferred-latency", "60", "--no-classic"],
            bluecaster: &["--le-preset", "48_2_2"],
            said: &["framing 1 PHY 2 max SDU 100 RTN 5 max latency 60 ms"],
            length: 100,
            ..LC3
        },
    ),
    ("probe-again", LeProbeCase { said: &["ASE 2 (SINK) -> STREAMING"], then: Then::WithoutMicrophone, ..LC3 }),
];

pub const MICROPHONE: LeProbeCase = LeProbeCase {
    probe: &["--mic-fill", "0"],
    said: &["ASE 5 (SOURCE) -> STREAMING", "sending 80-byte SDUs (0x00) every 10.00 ms on ASE 5"],
    length: 80,
    microphone: Some(80),
    ..LC3
};

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, _)| Case {
        name,
        folder: name.to_string(),
        skip: None,
        steps: Steps::LeProbe(case),
    };
    Suite {
        name: "le-probe",
        title: "cases with the LE Audio probe",
        one_at_a_time: false,
        needs: Needs { controllers: true, le_probe: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
