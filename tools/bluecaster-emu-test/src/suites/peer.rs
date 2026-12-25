//! The debug peer against BlueCaster, and two debug peers against each other
//! (docs/debug-peer.md). Most cases need a debug build of `bluecaster-core`.

use super::{Needs, Suite, needs_windows};
use crate::case::{Case, Steps};
use crate::peer::cases::PeerCase::{self, DryRun, Input, Push, Share, Unit};

/// Behind the ports of the other suites
const FIRST_PORT: u16 = 800;

const CASES: &[(&str, PeerCase)] = &[
    ("peer-unit", Unit),
    ("peer-push", Push),
    ("peer-typing", Input { scenario: "typing", seconds: 14, device: "--hid-device", recorded: true }),
    ("peer-typing-le", Input { scenario: "typing-le", seconds: 16, device: "--hid-le-device", recorded: true }),
    ("peer-lights", Input { scenario: "lights", seconds: 12, device: "--hid-device", recorded: false }),
    ("peer-dry-run", DryRun),
    ("share-typing", Share { scenario: "share-typing", audio: false }),
    ("share-reconnect", Share { scenario: "share-reconnect", audio: false }),
    ("share-audio", Share { scenario: "share-typing", audio: true }),
    ("share-gaps", Share { scenario: "share-gaps", audio: false }),
];

pub fn suite() -> Suite {
    let case = |(&(name, case), index): (&(&'static str, PeerCase), u16)| {
        let recorded = matches!(case, Input { recorded: true, .. });
        Case {
            name,
            folder: name.to_string(),
            port: FIRST_PORT + 2 * index,
            skip: needs_windows(recorded.then_some("--hid-helper-record").into_iter()),
            steps: Steps::Peer(case),
        }
    };
    Suite {
        name: "peer",
        title: "debug peer cases",
        // Their input has the timing of a person
        one_at_a_time: true,
        needs: Needs { python: true, ..Needs::default() },
        cases: CASES.iter().zip(0..).map(case).collect(),
    }
}
