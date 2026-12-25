//! The debug peer against BlueCaster, and two debug peers against each other
//! (docs/debug-peer.md). Most cases need a debug build of `bluecaster-core`.

use super::{Needs, Suite, needs_windows};
use crate::args::Options;
use crate::case::{Case, Steps};
use crate::peer::cases::PeerCase::{self, DryRun, Gamepad, Input, Push, Share, Unit};
use crate::peer::cases::Shared::{Files, Keyboard};

/// Behind the ports of the other suites
const FIRST_PORT: u16 = 800;

#[rustfmt::skip]
const CASES: &[(&str, PeerCase)] = &[
    ("peer-unit", Unit),
    ("peer-push", Push),
    ("peer-gamepad", Gamepad),
    ("peer-typing", Input { scenario: "typing", seconds: 14, device: "--hid-device", recorded: true }),
    ("peer-typing-le", Input { scenario: "typing-le", seconds: 16, device: "--hid-le-device", recorded: true }),
    ("peer-lights", Input { scenario: "lights", seconds: 12, device: "--hid-device", recorded: false }),
    ("peer-dry-run", DryRun),
    ("share-typing", Share { scenario: "share-typing", what: Keyboard, audio: false }),
    ("share-reconnect", Share { scenario: "share-reconnect", what: Keyboard, audio: false }),
    ("share-audio", Share { scenario: "share-typing", what: Keyboard, audio: true }),
    ("share-classic-keyboard", Share { scenario: "share-classic-keyboard", what: Keyboard, audio: false }),
    ("share-classic-push", Share { scenario: "share-classic-push", what: Files, audio: false }),
    ("share-classic-audio", Share { scenario: "share-classic-audio", what: Keyboard, audio: true }),
    ("share-gaps", Share { scenario: "share-gaps", what: Keyboard, audio: false }),
];

pub fn suite(options: &Options) -> Suite {
    let python = options.python_peer;
    let case = |(&(name, case), index): (&(&'static str, PeerCase), u16)| {
        let recorded = matches!(case, Input { recorded: true, .. });
        let windows = needs_windows(recorded.then_some("--hid-helper-record").into_iter());
        let skip = match case {
            Unit if !python => Some("tests of the Python peer; those of bluecaster-emu-peer run with cargo test"),
            Gamepad if python => Some("the Python peer is no gamepad"),
            Input { .. } | DryRun => windows.or(super::hid::needs_btstack()),
            _ => None,
        };
        Case { name, folder: name.to_string(), port: FIRST_PORT + 2 * index, skip, steps: Steps::Peer(case) }
    };
    Suite {
        name: "peer",
        title: "debug peer cases",
        // Their input has the timing of a person
        one_at_a_time: true,
        needs: Needs { python, controllers: !python, peer: !python, ..Needs::default() },
        cases: CASES.iter().zip(0..).map(case).collect(),
    }
}
