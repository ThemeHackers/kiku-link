//! BlueCaster streams to `bluecaster-sink` and reads its statistics
//! ([`crate::receiver`]).

use super::{Needs, Suite};
use crate::case::{Case, Steps};
use crate::receiver::How::{self, Asked, Configured, Found, Twice};
use crate::receiver::ReceiverCase;

const CASES: &[(&str, &str, &str, How)] = &[
    ("receiver-sbc", "sbc", "SBC", Asked),
    ("receiver-sbcxq", "sbcxq", "SBC XQ", Asked),
    ("receiver-aac", "aac", "AAC", Asked),
    ("receiver-aptx", "aptx", "aptX", Asked),
    ("receiver-aptxhd", "aptxhd", "aptX HD", Asked),
    ("receiver-aptxll", "aptxll", "aptX LL", Asked),
    ("receiver-ldac", "ldac", "LDAC", Asked),
    ("receiver-opus", "opus", "Opus", Asked),
    ("receiver-faststream", "faststream", "FastStream", Asked),
    ("receiver-auto", "sbc", "SBC", Found),
    ("receiver-configured", "aac", "AAC", Configured),
    ("receiver-again", "sbc", "SBC", Twice),
];

pub fn suite() -> Suite {
    let case = |&(name, codec, said, how): &(&'static str, _, _, _)| {
        let firewall = cfg!(windows) && how == Found;
        Case {
            name,
            folder: name.to_string(),
            skip: firewall.then_some("Windows would ask whether the receiver may use the network"),
            steps: Steps::Receiver(ReceiverCase { codec, said, how }),
        }
    };
    Suite {
        name: "receiver",
        title: "cases with the measuring receiver",
        one_at_a_time: false,
        needs: Needs { controllers: true, receiver: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
