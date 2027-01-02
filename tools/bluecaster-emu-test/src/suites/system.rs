//! The cases that use this Linux system's own Bluetooth ([`crate::system`]).

use super::{Needs, Suite};
use crate::args::Options;
use crate::case::{Case, Steps};
use crate::system::Helper::{None as Missing, With, WithoutRights};
use crate::system::{HciCase, Helper, ShareCase, SystemCase};
use crate::voice::VoiceCase;

/// The helper may use the system's controllers
const USES: Helper = With("cap_net_admin+ep");
/// And make virtual ones
const SHARES: Helper = With("cap_net_admin,cap_dac_override+ep");

/// Every this many voice transfers two get lost. 6 ms at a time are nine
/// periods of the tone, so it stays in phase for the check
const LOSE: u32 = 100;

/// Name, the case of the suite "voice", driver, loss
const VOICE: &[(&str, &str, bool, Option<u32>)] = &[
    ("usb-cvsd", "cvsd", false, None),
    ("usb-msbc", "msbc", false, None),
    ("usb-lc3swb", "lc3swb", false, None),
    // Two calls
    ("usb-msbc-reopen", "msbc-reopen", false, None),
    ("usb-cvsd-lost", "cvsd", false, Some(LOSE)),
    // Last: the driver stays loaded
    ("usb-msbc-driver", "msbc", true, None),
];

const HCI: &[(&str, HciCase, Helper)] = &[
    ("hci-stream", HciCase::Stream, USES),
    ("hci-powered-on", HciCase::PoweredOn, USES),
    ("hci-busy", HciCase::Busy, USES),
    ("hci-blocked", HciCase::Blocked, USES),
    ("hci-missing", HciCase::Missing, USES),
    ("hci-unplug", HciCase::Unplug, USES),
    ("hci-replug", HciCase::Replug, USES),
    ("hci-killed", HciCase::Killed, USES),
    ("hci-resident", HciCase::Resident, USES),
    ("hci-resident-late", HciCase::ResidentLate, USES),
    ("hci-resident-taken", HciCase::ResidentTaken, USES),
    ("hci-resident-renumbered", HciCase::ResidentRenumbered, USES),
    ("hci-resident-direct", HciCase::ResidentDirect, USES),
    ("hci-resident-chosen-way", HciCase::ResidentChosenWay, USES),
    // Only where no helper is installed
    ("hci-no-capability", HciCase::NoCapability, WithoutRights),
    ("hci-no-helper", HciCase::NoHelper, Missing),
    ("hci-resident-no-capability", HciCase::ResidentNoCapability, WithoutRights),
    ("hci-resident-no-helper", HciCase::ResidentNoHelper, Missing),
    // Only where one is
    ("hci-installed", HciCase::Installed, Missing),
];

const SHARE: &[(&str, ShareCase, Helper)] = &[
    ("system-typing", ShareCase::Typing, SHARES),
    ("system-driver", ShareCase::System, SHARES),
    ("system-direct", ShareCase::Direct, SHARES),
    ("system-classic", ShareCase::Classic, SHARES),
    ("system-reconnect", ShareCase::Reconnect, SHARES),
    ("system-killed", ShareCase::Killed, SHARES),
    ("system-no-service", ShareCase::NoService, SHARES),
    ("system-no-node", ShareCase::NoNode, SHARES),
    // It may use controllers, but not make them
    ("system-no-permission", ShareCase::NoPermission, USES),
    ("system-no-helper", ShareCase::NoHelper, Missing),
];

fn call(name: &str) -> VoiceCase {
    let found = super::voice::CASES.iter().find(|(n, _)| *n == name);
    found.unwrap_or_else(|| panic!("{name}: no such voice case")).1
}

pub fn suites(options: &Options) -> [Suite; 3] {
    let skip = if !cfg!(target_os = "linux") {
        Some("needs Linux")
    } else if !options.system {
        Some("takes over this system's Bluetooth: runs with --system only")
    } else {
        None
    };
    let case = |name: &'static str, case| Case { name, folder: name.to_string(), skip, steps: Steps::System(case) };
    let suite = |name, title, peer, cases| Suite {
        name,
        title,
        one_at_a_time: true,
        needs: if skip.is_some() {
            Needs::default()
        } else {
            Needs {
                controllers: true,
                headset: true,
                decoder: true,
                peer,
                hci_open: true,
                receiver: true,
                le_probe: true,
                ..Needs::default()
            }
        },
        cases,
    };
    let voice =
        VOICE.iter().map(|&(name, of, driver, lose)| case(name, SystemCase::Voice { call: call(of), driver, lose }));
    // First: the system's driver, once it is loaded, would take this adapter
    let mut usb = vec![case("usb-peer-firmware", SystemCase::PeerFirmware)];
    usb.extend(voice);
    usb.push(case("usb-peer", SystemCase::Peer));
    usb.push(case("usb-probe", SystemCase::LeProbe { driver: false }));
    let hci = HCI.iter().map(|&(name, what, helper)| case(name, SystemCase::Hci(what, helper)));
    let mut hci: Vec<Case> = hci.collect();
    hci.push(case("hci-receiver", SystemCase::Receiver));
    hci.push(case("hci-probe", SystemCase::LeProbe { driver: true }));
    let share = SHARE.iter().map(|&(name, what, helper)| case(name, SystemCase::Share(what, helper)));
    [
        suite("usb", "cases over USB", true, usb),
        suite("hci-socket", "cases through the system's driver", false, hci),
        suite("share-linux", "cases of sharing with Linux", true, share.collect()),
    ]
}
