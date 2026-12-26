//! The debug peer against BlueCaster, and two debug peers against each other
//! (docs/debug-peer.md). Most cases need a debug build of `bluecaster-core`.

use super::{Needs, Suite, needs_windows};
use crate::args::Options;
use crate::case::{Case, Steps};
use crate::peer::cases::Listed::{All, Another, PrivateAddress};
use crate::peer::cases::PeerCase::{self, DryRun, Gamepad, Input, Push, Share, Unit};
use crate::peer::cases::ShareCase;
use crate::peer::cases::Shared::{Files, FilesToWindows, Keyboard, Nothing};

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
    ("share-typing", Share(ShareCase::new("share-typing", Keyboard))),
    ("share-reconnect", Share(ShareCase::new("share-reconnect", Keyboard))),
    ("share-private", Share(ShareCase::new("share-private", Keyboard).listed(PrivateAddress))),
    ("share-audio", Share(ShareCase::new("share-typing", Keyboard).beside_audio())),
    ("share-classic-keyboard", Share(ShareCase::new("share-classic-keyboard", Keyboard))),
    ("share-classic-push", Share(ShareCase::new("share-classic-push", Files))),
    ("share-classic-audio", Share(ShareCase::new("share-classic-audio", Keyboard).beside_audio())),
    ("share-incoming", Share(ShareCase::new("share-incoming", Keyboard).listed(Another).pairs())),
    ("share-incoming-push", Share(ShareCase::new("share-incoming-push", FilesToWindows).listed(Another).pairs())),
    ("share-incoming-audio", Share(ShareCase::new("share-incoming-audio", Keyboard).listed(Another).pairs().beside_audio())),
    ("share-incoming-headset", Share(ShareCase::new("share-incoming-headset", Nothing).listed(Another).headset_connects())),
    ("share-unlisted", Share(ShareCase::new("share-unlisted", Nothing).listed(Another))),
    ("share-discover", Share(ShareCase::new("share-discover", Keyboard).listed(All))),
    ("share-discover-audio", Share(ShareCase::new("share-discover-audio", Keyboard).listed(All).beside_audio())),
    ("share-gaps", Share(ShareCase::new("share-gaps", Nothing))),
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
        needs: Needs {
            python,
            controllers: !python,
            peer: !python,
            headset: !python && !options.python_headset,
            ..Needs::default()
        },
        cases: CASES.iter().zip(0..).map(case).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new scenario is run here
    #[test]
    fn every_scenario_has_a_case() {
        let folder = Options::default().python_folder.join("peer").join("scenarios");
        let files = std::fs::read_dir(folder).expect("the folder of the scenarios");
        for file in files {
            let path = file.expect("a file").path();
            let name = path.file_stem().expect("a name").to_string_lossy().into_owned();
            let has_it = |(_, what): &(&str, PeerCase)| match what {
                Input { scenario, .. } => *scenario == name,
                Share(case) => case.scenario == name,
                Push => name == "push",
                Gamepad => name == "gamepad",
                Unit | DryRun => false,
            };
            assert!(CASES.iter().any(has_it), "{name}");
        }
    }
}
