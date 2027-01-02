//! The headset microphone ([`crate::voice`]): a voice link of the Hands-Free
//! Profile beside A2DP.

use bluecaster_emu_headset::description::VoiceCodec::{self, Cvsd, Lc3Swb, Msbc};

use super::{Needs, Suite, needs_windows};
use crate::case::{Case, Steps};
use crate::pipewire;
use crate::voice::{ADAPTER, Agent, FAST_ADAPTER, Mode, SLOW_ADAPTER, VoiceCase};

/// Headset mode on and off, in seconds of the stream
const ONCE: Mode = Mode::Toggled(&[3, 6]);
/// The second voice link opens without a negotiation of the codec, which was
/// done for the first one (#944)
const TWICE: Mode = Mode::Toggled(&[3, 6, 9, 12]);

/// The microphone during a whole stream
const fn on(codec: VoiceCodec) -> VoiceCase {
    VoiceCase {
        offered: codec,
        chosen: None,
        mode: Mode::On,
        gain_db: 0,
        speech: false,
        agent: None,
        pc_link: false,
        link_policy_late: None,
        own_microphone: false,
        clock_ppm: None,
        adapter: ADAPTER,
    }
}

/// BlueCaster is told to take another codec than the best one
const fn chosen(offered: VoiceCodec, codec: VoiceCodec) -> VoiceCase {
    VoiceCase { chosen: Some(codec), ..on(offered) }
}

pub const CASES: &[(&str, VoiceCase)] = &[
    ("cvsd", on(Cvsd)),
    ("msbc", on(Msbc)),
    ("lc3swb", on(Lc3Swb)),
    ("cvsd-roundtrip", VoiceCase { mode: ONCE, ..on(Cvsd) }),
    ("msbc-reopen", VoiceCase { mode: TWICE, link_policy_late: Some(0.05), ..on(Msbc) }),
    ("cvsd-auto", VoiceCase { mode: Mode::Auto, ..on(Cvsd) }),
    ("msbc-own-microphone", VoiceCase { mode: Mode::Auto, own_microphone: true, ..on(Msbc) }),
    ("msbc-clock-fast", VoiceCase { clock_ppm: Some(2000), ..on(Msbc) }),
    ("msbc-clock-slow", VoiceCase { clock_ppm: Some(-2000), ..on(Msbc) }),
    ("cvsd-clock-slow", VoiceCase { clock_ppm: Some(-2000), ..on(Cvsd) }),
    ("cvsd-link-fast", VoiceCase { adapter: FAST_ADAPTER, ..on(Cvsd) }),
    ("cvsd-link-slow", VoiceCase { adapter: SLOW_ADAPTER, ..on(Cvsd) }),
    ("lc3swb-msbc", chosen(Lc3Swb, Msbc)),
    ("lc3swb-cvsd", chosen(Lc3Swb, Cvsd)),
    ("msbc-gain", VoiceCase { gain_db: 6, ..on(Msbc) }),
    ("cvsd-noise-suppression", VoiceCase { speech: true, ..on(Cvsd) }),
    ("msbc-agent", VoiceCase { agent: Some(Agent::Stays), ..on(Msbc) }),
    ("cvsd-agent-killed", VoiceCase { agent: Some(Agent::KilledAfter(1.5)), ..on(Cvsd) }),
    ("msbc-pc-link", VoiceCase { pc_link: true, ..on(Msbc) }),
    ("msbc-pc-link-agent", VoiceCase { pc_link: true, agent: Some(Agent::Stays), ..on(Msbc) }),
];

pub fn suite() -> Suite {
    let case = |(name, case): &'static (&'static str, VoiceCase)| Case {
        name,
        folder: format!("voice-{name}"),
        // Its ports are free ones, which bluecaster-emu picks
        skip: if case.own_microphone {
            pipewire::missing()
        } else {
            needs_windows(case.arguments().iter().map(String::as_str))
        },
        steps: Steps::Voice(*case),
    };
    Suite {
        name: "voice",
        title: "voice cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, headset: true, decoder: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
