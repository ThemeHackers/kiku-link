//! Audio to hearing aids over ASHA (`crate::hearing_aid`).

use super::{Needs, Suite};
use crate::case::{Case, Steps};
use crate::hearing_aid::{Behavior, Change, HearingAidCase, LEFT_ALONE as LEFT, Layout};
use crate::pipewire;

pub const CASES: &[(&str, HearingAidCase)] = &[
    ("asha-pair", HearingAidCase { layout: Layout::Pair, ..LEFT }),
    ("asha-pair-slider", HearingAidCase { layout: Layout::Pair, change: Change::Volume, ..LEFT }),
    ("asha-pair-source", HearingAidCase { layout: Layout::Pair, change: Change::Source, ..LEFT }),
    ("asha-pair-app", HearingAidCase { layout: Layout::Pair, change: Change::App, ..LEFT }),
    ("asha-pair-returns", HearingAidCase { layout: Layout::Pair, behavior: Behavior::Returns, ..LEFT }),
    (
        "asha-pair-returns-new-address",
        HearingAidCase { layout: Layout::Pair, behavior: Behavior::ReturnsPrivately, ..LEFT },
    ),
    ("asha-pair-again", HearingAidCase { layout: Layout::Pair, again: true, ..LEFT }),
    (
        "asha-pair-again-private",
        HearingAidCase { layout: Layout::Pair, behavior: Behavior::Private, again: true, ..LEFT },
    ),
    (
        "asha-pair-again-right-off",
        HearingAidCase { layout: Layout::Pair, behavior: Behavior::RightOffThen, again: true, ..LEFT },
    ),
    (
        "asha-pair-again-left-off",
        HearingAidCase { layout: Layout::Pair, behavior: Behavior::LeftOffThen, again: true, ..LEFT },
    ),
    ("asha-left", HearingAidCase { volume: true, ..LEFT }),
    ("asha-bimodal", HearingAidCase { layout: Layout::BesideHeadphones, volume: true, ..LEFT }),
    (
        "asha-bimodal-slider",
        HearingAidCase { layout: Layout::BesideHeadphones, volume: true, change: Change::Volume, ..LEFT },
    ),
    // The setting still belongs to where the headphones were at first
    (
        "asha-bimodal-restart",
        HearingAidCase { layout: Layout::BesideHeadphones, volume: true, change: Change::Volume, again: true, ..LEFT },
    ),
    ("asha-retry", HearingAidCase { behavior: Behavior::DropsFirst, ..LEFT }),
    ("asha-retry-new-address", HearingAidCase { behavior: Behavior::DropsFirstPrivately, ..LEFT }),
    ("asha-new-address", HearingAidCase { behavior: Behavior::NewAddress, ..LEFT }),
    ("asha-late-new-address", HearingAidCase { behavior: Behavior::LateNewAddress, ..LEFT }),
    ("asha-volume-kept", HearingAidCase { volume: true, again: true, ..LEFT }),
];

pub fn suite() -> Suite {
    // An application is captured from the sound system
    let no_app = match std::env::consts::OS {
        "windows" => None,
        "macos" => Some("the capture of one application has not run on a Mac yet"),
        _ => pipewire::missing(),
    };
    let case = |&(name, case): &(&'static str, HearingAidCase)| Case {
        name,
        folder: name.to_string(),
        // Its programs choose their own
        skip: no_app.filter(|_| case.change == Change::App),
        steps: Steps::HearingAid(case),
    };
    Suite {
        name: "asha",
        title: "hearing aid cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, headset: true, hearing_aid: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
