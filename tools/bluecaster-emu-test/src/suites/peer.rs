//! The debug peer against BlueCaster, and two debug peers against each other
//! (docs/debug-peer.md). Most cases need a debug build of `bluecaster-core`.

use super::{Needs, Suite, needs_windows};
use crate::case::{Case, Steps};
use crate::peer::cases::Listed::{All, Another, PrivateAddress};
use crate::peer::cases::PeerCase::{self, AsUsb, DryRun, Gamepad, Input, Push, Share};
use crate::peer::cases::ShareCase;
use crate::peer::cases::Shared::{Files, FilesToWindows, Keyboard, Nothing};

#[rustfmt::skip]
const CASES: &[(&str, PeerCase)] = &[
    ("peer-push", Push),
    ("peer-gamepad", Gamepad),
    ("peer-gamepad-usb", AsUsb { scenario: "gamepad-usb", device: "--hid-device" }),
    ("peer-gamepad-usb-le", AsUsb { scenario: "gamepad-usb-le", device: "--hid-le-device" }),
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
    ("share-voice", Share(ShareCase::new("share-voice", Nothing).voice())),
    ("share-voice-incoming", Share(ShareCase::new("share-voice-incoming", Nothing).listed(Another).pairs().voice())),
    ("share-voice-audio", Share(ShareCase::new("share-voice-audio", Nothing).voice().beside_audio())),
    ("share-voice-conflict", Share(ShareCase::new("share-voice-conflict", Nothing).both_want_voice())),
    ("share-voice-usb", Share(ShareCase::new("share-voice", Nothing).voice_over_usb())),
    ("share-voice-usb-incoming", Share(ShareCase::new("share-voice-incoming", Nothing).listed(Another).pairs().voice_over_usb())),
    ("share-voice-usb-audio", Share(ShareCase::new("share-voice-audio", Nothing).voice_over_usb().beside_audio())),
    ("share-voice-usb-conflict", Share(ShareCase::new("share-voice-conflict", Nothing).both_want_voice().voice_over_usb())),
    ("share-gaps", Share(ShareCase::new("share-gaps", Nothing))),
    ("share-attached-again", Share(ShareCase::new("share-typing", Keyboard).then_attached_again("share-attached-again").beside_audio())),
    ("share-windows-reset", Share(ShareCase::new("share-windows-reset", Keyboard))),
    ("share-reset-repeated", Share(ShareCase::new("share-typing", Keyboard).unanswered(0x0C03))),
    // The broker reads the RSSI of Windows' link itself
    ("share-command-unanswered", Share(ShareCase::new("share-reconnect", Keyboard).unanswered(0x1405))),
];

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, PeerCase)| {
        let recorded = matches!(case, Input { recorded: true, .. });
        let skip = needs_windows(recorded.then_some("--hid-helper-record").into_iter());
        Case { name, folder: name.to_string(), skip, steps: Steps::Peer(case) }
    };
    Suite {
        name: "peer",
        title: "debug peer cases",
        // Their input has the timing of a person
        one_at_a_time: true,
        needs: Needs { controllers: true, peer: true, headset: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new scenario is run here
    #[test]
    fn every_scenario_has_a_case() {
        let folder = crate::args::Options::default().scenarios;
        let files = std::fs::read_dir(folder).expect("the folder of the scenarios");
        for file in files {
            let path = file.expect("a file").path();
            let name = path.file_stem().expect("a name").to_string_lossy().into_owned();
            let has_it = |(_, what): &(&str, PeerCase)| match what {
                Input { scenario, .. } => *scenario == name,
                Share(case) => case.plays(&name),
                Push => name == "push",
                Gamepad => name == "gamepad",
                AsUsb { scenario, .. } => *scenario == name,
                DryRun => false,
            };
            assert!(CASES.iter().any(has_it), "{name}");
        }
    }
}
