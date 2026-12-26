//! Pairing over LE with headphones that also have BR/EDR (issue #86).

use super::{Needs, Suite};
use crate::case::Count::{Present, Times};
use crate::case::{Case, Count, LogCheck, Steps};
use crate::le_pairing::LinkKey::{Derived, Dropped, Unchanged};
use crate::le_pairing::Run::{Classic, Le, Seed, SeedAuthenticated};
use crate::le_pairing::{LePairingCase, SEEDED};

/// Behind the ports of the other suites, as in `run_test.py`
const FIRST_PORT: u16 = 500;

/// They advertise LE Audio at the classic address
const SINK: &[&str] = &["--codecs", "sbc", "--dual-mode", "--le-audio-adv", "--check-link-key", "--log-level", "INFO"];
const WITH_LINK_KEY: &[&str] = &["--le-link-key", "on"];

const FIRST_LE: &str = "bluecaster-1-le.log";
const SECOND_LE: &str = "bluecaster-2-le.log";
const SECOND_CLASSIC: &str = "bluecaster-2-classic.log";
const THIRD_CLASSIC: &str = "bluecaster-3-classic.log";
const SINK_LOG: &str = "sink.log";

const STORED: &str = "LE pairing: BR/EDR link key derived and stored";
const CLASSIC_PAIRED: &str = "new link key from pairing with 00:A2:D0:00:00:02";
const AUTHENTICATED: &str = "link key: authenticated with the key the sink has";
const FAILED: &str = "authentication failed";
const STREAMING: &str = "streaming started";

const fn log(file: &'static str, text: &'static str, count: Count) -> LogCheck {
    LogCheck { file, text, count }
}

pub const CASES: &[(&str, LePairingCase)] = &[
    (
        "link-key",
        LePairingCase {
            sink: &[SINK, WITH_LINK_KEY],
            runs: &[Le, Classic],
            key: Derived,
            logs: &[
                log(FIRST_LE, STORED, Times(1)),
                log(FIRST_LE, "h6 key", Present),
                log(SECOND_CLASSIC, CLASSIC_PAIRED, Times(0)),
                log(SECOND_CLASSIC, STREAMING, Present),
                log(SINK_LOG, AUTHENTICATED, Times(1)),
                log(SINK_LOG, FAILED, Times(0)),
            ],
        },
    ),
    (
        "link-key-ct2",
        LePairingCase {
            sink: &[SINK, WITH_LINK_KEY, &["--le-ct2"]],
            runs: &[Le, Classic],
            key: Derived,
            logs: &[
                log(FIRST_LE, STORED, Times(1)),
                log(FIRST_LE, "h7 key", Present),
                log(SECOND_CLASSIC, CLASSIC_PAIRED, Times(0)),
                log(SECOND_CLASSIC, STREAMING, Present),
                log(SINK_LOG, AUTHENTICATED, Times(1)),
                log(SINK_LOG, FAILED, Times(0)),
            ],
        },
    ),
    (
        "no-link-key",
        LePairingCase {
            sink: &[SINK, &["--le-link-key", "off"]],
            runs: &[Le, Classic],
            key: Unchanged,
            logs: &[
                log(FIRST_LE, "LE pairing: BR/EDR link key not derived (the device does not distribute one)", Times(1)),
                log(FIRST_LE, "link keys: stored", Times(0)),
                log(SECOND_CLASSIC, CLASSIC_PAIRED, Times(1)),
                log(SECOND_CLASSIC, STREAMING, Present),
                log(SINK_LOG, "LE pairing: link key -", Times(1)),
                log(SINK_LOG, FAILED, Times(0)),
            ],
        },
    ),
    // The derived key takes the place of an older, unauthenticated one
    (
        "replaces-classic",
        LePairingCase {
            sink: &[SINK, WITH_LINK_KEY],
            runs: &[Seed, Le, Classic],
            key: Derived,
            logs: &[
                log(SECOND_LE, "LE pairing: BR/EDR link key derived and stored in place of the older one", Times(1)),
                log(THIRD_CLASSIC, CLASSIC_PAIRED, Times(0)),
                log(THIRD_CLASSIC, STREAMING, Present),
                log(SINK_LOG, AUTHENTICATED, Times(1)),
                log(SINK_LOG, FAILED, Times(0)),
            ],
        },
    ),
    // Headphones that agree to the derived key and go on using their classic
    // one (issue #671): the derived one fails once, and the older one, kept
    // aside, connects without another pairing
    (
        "keeps-classic",
        LePairingCase {
            sink: &[SINK, WITH_LINK_KEY, &["--keeps-classic-key", SEEDED]],
            runs: &[Seed, Le, Classic],
            key: Derived,
            logs: &[
                log(SECOND_LE, "link keys: kept the replaced key of", Times(1)),
                log(THIRD_CLASSIC, "trying the older one again", Times(1)),
                log(THIRD_CLASSIC, CLASSIC_PAIRED, Times(0)),
                log(THIRD_CLASSIC, STREAMING, Present),
                log(SINK_LOG, AUTHENTICATED, Times(1)),
            ],
        },
    ),
    // An authenticated key is dropped, not replaced, by a derived one that is
    // not: the classic side pairs again
    (
        "drops-authenticated",
        LePairingCase {
            sink: &[SINK, WITH_LINK_KEY, &["--no-smp-br-edr"]],
            runs: &[SeedAuthenticated, Le, Classic],
            key: Dropped,
            logs: &[
                log(SECOND_LE, "the older authenticated one dropped, the classic side pairs again", Times(1)),
                log(THIRD_CLASSIC, CLASSIC_PAIRED, Times(1)),
                log(THIRD_CLASSIC, STREAMING, Present),
                log(SINK_LOG, FAILED, Times(0)),
            ],
        },
    ),
];

pub fn suite() -> Suite {
    let case = |(&(name, case), index): (&(&'static str, LePairingCase), u16)| Case {
        name,
        folder: format!("lepair-{name}"),
        port: FIRST_PORT + index,
        skip: None,
        steps: Steps::LePairing(case),
    };
    Suite {
        name: "le-pairing",
        title: "LE pairing cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, headset: true, ..Needs::default() },
        cases: CASES.iter().zip(0..).map(case).collect(),
    }
}
