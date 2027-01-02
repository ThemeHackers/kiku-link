//! Broadcasts to Auracast receivers (`crate::auracast`).

use super::{Needs, Suite};
use crate::auracast::{AuracastCase, BL, BR, Broadcast, FL, FR, Stream};
use crate::case::{Case, Steps};

const fn broadcast(suffix: &'static str, streams: &'static [Stream]) -> Broadcast {
    Broadcast { suffix, rate: 48000, octets: 120, streams, labels: &[], sizes: &[] }
}

const fn stereo(suffix: &'static str) -> Broadcast {
    broadcast(suffix, &[(FL, "L"), (FR, "R")])
}

const fn left(suffix: &'static str) -> Broadcast {
    broadcast(suffix, &[(0, "L")])
}

const fn right(suffix: &'static str) -> Broadcast {
    broadcast(suffix, &[(0, "R")])
}

/// The preset's own retransmissions
pub const STEREO: AuracastCase = AuracastCase {
    broadcasts: &[stereo("")],
    retransmissions: 4,
    args: &[],
    code: None,
    logs: &[],
    assisted: &[],
    seconds: 5,
    digest_of: 300,
};

/// With more than two streams there is time for only two. The tone is stereo,
/// so the mixer plays the front on the rear outputs, too
const MATRIX: AuracastCase = AuracastCase { retransmissions: 2, ..STEREO };
/// Four outputs in one broadcast, for an assistant to give each receiver its
/// own
const SINGLE: AuracastCase = AuracastCase {
    broadcasts: &[broadcast("", &[(FL, "L"), (FR, "R"), (0, "L"), (0, "R")])],
    args: &["--auracast-layout", "single"],
    ..MATRIX
};
const FRONT_AND_REAR: &[Broadcast] = &[stereo(" Front"), stereo(" Rear")];
const SUBWOOFER: &[&str] = &["Subwoofer", "Front"];

pub const CASES: &[(&str, AuracastCase)] = &[
    ("auracast-stereo", STEREO),
    (
        "auracast-mono-24k",
        AuracastCase {
            broadcasts: &[Broadcast { rate: 24000, octets: 60, ..broadcast("", &[(0, "M")]) }],
            args: &["--auracast-mono", "--le-preset", "24_2_2"],
            ..STEREO
        },
    ),
    ("auracast-encrypted", AuracastCase { code: Some("secret"), ..STEREO }),
    ("auracast-split", AuracastCase { broadcasts: &[left(" L"), right(" R")], args: &["--auracast-split"], ..STEREO }),
    (
        "auracast-matrix-pairs",
        AuracastCase { broadcasts: FRONT_AND_REAR, args: &["--auracast-layout", "pairs"], ..MATRIX },
    ),
    ("auracast-matrix-single", SINGLE),
    (
        "auracast-matrix-single-located",
        AuracastCase {
            broadcasts: &[broadcast("", &[(FL, "L"), (FR, "R"), (BL, "L"), (BR, "R")])],
            args: &["--auracast-layout", "single-located"],
            ..MATRIX
        },
    ),
    (
        "auracast-matrix-quad",
        AuracastCase {
            broadcasts: &[left(" FL"), right(" FR"), left(" RL"), right(" RR")],
            args: &["--auracast-layout", "quad"],
            ..MATRIX
        },
    ),
    (
        "auracast-matrix-front-rear",
        AuracastCase {
            broadcasts: &[stereo(" Front"), left(" RL"), right(" RR")],
            args: &["--auracast-layout", "front-rear"],
            ..MATRIX
        },
    ),
    (
        "auracast-matrix-rear-subgroups",
        AuracastCase {
            broadcasts: &[
                stereo(" Front"),
                Broadcast { labels: &["Rear left", "Rear right"], ..broadcast(" Rear", &[(0, "L"), (0, "R")]) },
            ],
            args: &["--auracast-layout", "rear-subgroups"],
            ..MATRIX
        },
    ),
    // Little of the tone is left for a subwoofer: its streams are compared
    // with those of the front, not taken for the same
    (
        "auracast-matrix-single-2-1",
        AuracastCase {
            broadcasts: &[Broadcast {
                labels: SUBWOOFER,
                ..broadcast("", &[(FL, "SL"), (FR, "SR"), (FL, "L"), (FR, "R")])
            }],
            args: &["--auracast-layout", "single-2-1"],
            ..MATRIX
        },
    ),
    (
        "auracast-matrix-single-2-1-mono",
        AuracastCase {
            broadcasts: &[Broadcast {
                labels: SUBWOOFER,
                sizes: &[1, 2],
                ..broadcast("", &[(0, "S"), (FL, "L"), (FR, "R")])
            }],
            args: &["--auracast-layout", "single-2-1-mono"],
            ..MATRIX
        },
    ),
    // The centre has half of each side
    (
        "auracast-matrix-single-3-1",
        AuracastCase {
            broadcasts: &[Broadcast {
                labels: SUBWOOFER,
                sizes: &[1, 3],
                ..broadcast("", &[(0, "S"), (FL, "L"), (FR, "R"), (0, "C")])
            }],
            args: &["--auracast-layout", "single-3-1"],
            ..MATRIX
        },
    ),
    (
        "auracast-matrix-rear-only",
        AuracastCase {
            broadcasts: &[left(" RL"), right(" RR")],
            args: &["--auracast-layout", "matrix-off-separate"],
            ..STEREO
        },
    ),
    // One stream of audio feeds both, so the rear takes the front's quality
    (
        "auracast-matrix-mixed-rates",
        AuracastCase {
            broadcasts: FRONT_AND_REAR,
            args: &["--auracast-layout", "pairs", "--auracast-rear-preset", "24_2_2"],
            logs: &["at another sample rate than the front's"],
            ..MATRIX
        },
    ),
    // Two receivers get one of the four streams each. They are found, paired
    // and told one after the other, so a later SDU is compared
    (
        "auracast-assist-adapter2",
        AuracastCase {
            assisted: &[1, 4],
            seconds: 12,
            digest_of: 900,
            logs: &[
                "Auracast assistant: on its own adapter",
                "Auracast assistant: on, on the second adapter",
                "assist adapter: Auracast assistant: 2 receiver(s) on this adapter",
            ],
            ..SINGLE
        },
    ),
];

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, AuracastCase)| Case {
        name,
        folder: name.to_string(),
        // Its programs choose their own
        skip: None,
        steps: Steps::Auracast(case),
    };
    Suite {
        name: "auracast",
        title: "Auracast cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, broadcast_sink: true, decoder: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
