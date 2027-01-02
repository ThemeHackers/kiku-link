//! BlueCaster's A2DP sink tool ([`crate::sink`]), with a phone that plays to
//! it. The suite `b2b` has another BlueCaster in the phone's place.

use super::{Needs, Suite};
use crate::case::{Case, Steps};
use crate::sink::SinkCase::{
    self, Broadcast, Clock, Codec, Concurrent, PcLink, PrefersOpus, Relay, SecondAdapter, Volume,
};
use crate::sink::What;

/// The phone plays the codec case of the same name
const fn codec(source: &'static str, said: &'static str) -> SinkCase {
    Codec { source, said, lead_byte: false }
}

const fn relay(source: &'static str, said: &'static str, rate: Option<u32>) -> SinkCase {
    Relay { source, said, rate }
}

pub const CASES: &[(&str, SinkCase)] = &[
    ("sink-sbc", codec("sbc", "SBC, ")),
    ("sink-sbcxq", codec("sbcxq", "SBC, ")),
    ("sink-aac", codec("aac", "AAC, ")),
    ("sink-aptx", codec("aptx", "aptX, ")),
    ("sink-aptxhd", codec("aptxhd", "aptX HD, ")),
    ("sink-aptxll", codec("aptxll", "aptX Low Latency, ")),
    ("sink-faststream", codec("faststream", "FastStream, ")),
    ("sink-opus", codec("opus", "Opus, ")),
    ("sink-opus05", codec("opus05", "Opus 05, ")),
    ("sink-ssc", codec("ssc", "SSC, 48 kHz, 24-bit")),
    ("sink-ssc-44k", codec("ssc-44k", "SSC, 44.1 kHz, 16-bit")),
    ("sink-aptxhd-lead", Codec { source: "aptxhd", said: "aptX HD, ", lead_byte: true }),
    ("sink-volume", Volume),
    ("sink-concurrent", Concurrent),
    ("sink-clock-fast", Clock(500.0)),
    ("sink-clock-slow", Clock(-500.0)),
    ("sink-adapter2", SecondAdapter(What::Plays)),
    ("sink-adapter2-cycles", SecondAdapter(What::Cycles)),
    ("sink-adapter2-kill", SecondAdapter(What::ChildKilled)),
    ("sink-adapter2-exit", SecondAdapter(What::CoreKilled)),
    ("sink-relay-adapter2", SecondAdapter(What::Relay)),
    ("sink-adapter2-diag", SecondAdapter(What::Diagnostics)),
    ("sink-diag", SecondAdapter(What::DiagnosticsOnFirst)),
    ("sink-relay", relay("sbc", "SBC, ", None)),
    ("sink-relay-codec", relay("aac", "AAC, ", None)),
    ("sink-relay-rate", relay("sbc", "SBC, ", Some(44100))),
    ("sink-relay-auracast", Broadcast { second_adapter: false }),
    ("sink-relay-auracast-adapter2", Broadcast { second_adapter: true }),
    ("sink-opus-not-default", PrefersOpus { offered: false }),
    ("sink-opus-chosen", PrefersOpus { offered: true }),
    ("sink-pc-link", PcLink { paired: false }),
    ("sink-pc-link-paired", PcLink { paired: true }),
];

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, SinkCase)| {
        // Its ports are free ones, which bluecaster-emu picks
        Case { name, folder: name.to_string(), skip: None, steps: Steps::Sink(case) }
    };
    Suite {
        name: "sink",
        title: "A2DP sink cases",
        one_at_a_time: false,
        needs: Needs {
            controllers: true,
            headset: true,
            phone: true,
            broadcast_sink: true,
            decoder: true,
            ..Needs::default()
        },
        cases: CASES.iter().map(case).collect(),
    }
}
