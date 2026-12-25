//! BlueCaster's own keyboard and mouse support against an emulated device
//! (`crate::hid`).

use super::{Needs, Suite, needs_windows};
use crate::case::{Case, Steps};
use crate::hid::{Drop, HidCase, Special};

const CLASSIC: HidCase = HidCase::CLASSIC;
const LE: HidCase = HidCase::LE;

const CASES: &[(&str, HidCase)] = &[
    ("hid-connect", HidCase { by_bluecaster: true, inject: true, ..CLASSIC }),
    ("hid-incoming", CLASSIC),
    ("hid-refused", HidCase { special: Special::NotListed, ..CLASSIC }),
    ("hid-release", HidCase { drop: Drop::ForGood, ..CLASSIC }),
    ("hid-off", HidCase { special: Special::Off, ..CLASSIC }),
    ("hid-kept-descriptor", HidCase { special: Special::KeptDescriptor, ..CLASSIC }),
    ("hid-leds", HidCase { lights: true, ..CLASSIC }),
    ("hid-incoming-helper", HidCase { helper: true, ..CLASSIC }),
    ("hid-release-helper", HidCase { helper: true, drop: Drop::ForGood, ..CLASSIC }),
    ("hid-passkey", HidCase { by_bluecaster: true, special: Special::Passkey, ..CLASSIC }),
    ("hid-le-connect", HidCase { by_bluecaster: true, inject: true, ..LE }),
    ("hid-le-reconnect", HidCase { drop: Drop::AndReturns, ..LE }),
    ("hid-le-release", HidCase { drop: Drop::ForGood, ..LE }),
    ("hid-le-not-listed", HidCase { special: Special::NotListed, ..LE }),
    ("hid-le-scan", HidCase { special: Special::Scan, ..LE }),
    ("hid-le-audio-untouched", HidCase { by_bluecaster: true, special: Special::NoLeAudio, ..LE }),
    ("hid-le-leds", HidCase { lights: true, ..LE }),
    ("hid-le-privacy", HidCase { drop: Drop::AndReturns, special: Special::Privacy, ..LE }),
    ("hid-le-early-report", HidCase { drop: Drop::AndReturns, special: Special::EarlyReport, ..LE }),
    ("hid-le-release-helper", HidCase { helper: true, drop: Drop::ForGood, ..LE }),
    ("hid-le-passkey", HidCase { by_bluecaster: true, special: Special::Passkey, ..LE }),
    ("hid-confirm", HidCase { by_bluecaster: true, special: Special::Confirmed, ..CLASSIC }),
    ("hid-confirm-silent", HidCase { by_bluecaster: true, special: Special::Silent, ..CLASSIC }),
    ("hid-le-confirm", HidCase { by_bluecaster: true, special: Special::Confirmed, ..LE }),
    ("hid-le-confirm-silent", HidCase { by_bluecaster: true, special: Special::Silent, ..LE }),
];

/// Why no case of a keyboard can run on this system, or None
pub fn needs_btstack() -> Option<&'static str> {
    (!cfg!(windows)).then_some("needs Windows: BlueCaster's own stack, used elsewhere, has no keyboards and mice yet")
}

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, HidCase)| Case {
        name,
        folder: name.to_string(),
        // Its programs choose their own
        port: 0,
        skip: needs_windows(case.helper.then_some("--hid-helper-record").into_iter()).or(needs_btstack()),
        steps: Steps::Hid(case),
    };
    Suite {
        name: "hid",
        title: "keyboard and mouse cases",
        // Their input has the timing of a person
        one_at_a_time: true,
        needs: Needs { controllers: true, peer: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
