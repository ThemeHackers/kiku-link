//! Audio to hearing aids over ASHA (`crate::hearing_aid`).

use super::{Needs, Suite};
use crate::case::{Case, Steps};
use crate::hearing_aid::{Behavior, HearingAidCase, Layout};

const LEFT: HearingAidCase =
    HearingAidCase { layout: Layout::Left, behavior: Behavior::Usual, volume: false, again: false };

pub const CASES: &[(&str, HearingAidCase)] = &[
    ("asha-pair", HearingAidCase { layout: Layout::Pair, ..LEFT }),
    ("asha-left", HearingAidCase { volume: true, ..LEFT }),
    ("asha-bimodal", HearingAidCase { layout: Layout::BesideHeadphones, volume: true, ..LEFT }),
    ("asha-retry", HearingAidCase { behavior: Behavior::DropsFirst, ..LEFT }),
    ("asha-retry-new-address", HearingAidCase { behavior: Behavior::DropsFirstPrivately, ..LEFT }),
    ("asha-new-address", HearingAidCase { behavior: Behavior::NewAddress, ..LEFT }),
    ("asha-volume-kept", HearingAidCase { volume: true, again: true, ..LEFT }),
];

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, HearingAidCase)| Case {
        name,
        folder: name.to_string(),
        // Its programs choose their own
        port: 0,
        skip: None,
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
