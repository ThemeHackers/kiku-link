//! What a case is, as data: the devices it needs, the cores it starts, what
//! it waits for and what must be true afterwards.
//!
//! In arguments, `{out}` stands for the case's output folder, `{duration}`
//! for `--duration`, and `{port}` and `{port2}` for the TCP ports of the
//! first and second virtual adapter.

use std::time::Duration;

use bluecaster_emu_headset::description::Description;

use crate::hearing_aid::HearingAidCase;
use crate::hid::HidCase;
use crate::le_audio::LeAudioCase;
use crate::le_pairing::LePairingCase;
use crate::pairing::Look;
use crate::peer::cases::PeerCase;
use crate::tone::EqPoint;

/// How often a log must have a text
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Present,
    Absent,
    Times(usize),
}

/// A text a log must have, or must not have. The text is searched as it is:
/// no pattern
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogCheck {
    pub file: &'static str,
    pub text: &'static str,
    pub count: Count,
}

#[derive(Debug, Clone)]
pub enum Counterpart {
    /// `bluecaster-emu` with an adapter for each address (and its options
    /// behind it)
    Controllers(&'static [&'static str]),
    /// `bluecaster-emu-headset`: emulated headphones that are and do this, on
    /// an adapter in reach of BlueCaster's. Log `sink.log`, capture
    /// `sink.pklg`
    Headset(Box<Description>),
    /// `tools/emu/emu_sink.py` with these options: the same, but it brings the
    /// adapters itself
    PythonSink(Vec<String>),
}

/// What a started core has to reach before the case goes on
#[derive(Debug, Clone)]
pub enum Until {
    /// This text in its log. It goes on without it after a while: the core
    /// that needs it then fails, and says more
    Says(&'static str, Duration),
    /// Its end. It is killed after this time
    Ends(Duration),
}

/// What becomes of a core that ran beside another one, once that one ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// It ends by itself, too
    Ends(Duration),
    /// It is stopped, but must not have ended before
    Stays,
    /// It is stopped
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCheck {
    Success,
    /// Any exit code but 0, and not a timeout
    Failure,
}

/// A `bluecaster-core` of the case. Its log is `<name>.log`
#[derive(Debug, Clone)]
pub struct Core {
    pub name: &'static str,
    /// How failures call it
    pub title: &'static str,
    pub args: Vec<String>,
    /// Its settings folder under the output folder
    pub config: &'static str,
    /// An instance of its own, for its agent's pipe
    pub own_instance: bool,
    pub until: Until,
    pub after: After,
    pub exit: ExitCheck,
}

/// The session agent is killed during the stream
#[derive(Debug, Clone, Copy)]
pub struct AgentKill {
    /// When, after it started to capture
    pub after: Duration,
    /// The agent is this core, not the one the streaming core started
    pub core: Option<&'static str>,
}

/// The checks of a stream that the headphones and BlueCaster both captured
#[derive(Debug, Clone)]
pub struct StreamCheck {
    /// The pattern of the decoder's "Configuration" line
    pub config: &'static str,
    pub streams: usize,
    /// Whether there is a decoder for the codec's audio
    pub decoded: bool,
    pub eq: &'static [EqPoint],
    /// Audio the case may lose on top of the usual 10 %
    pub may_lose_s: f64,
    /// The headphones say what they counted, which must be what they captured
    pub counted: bool,
}

#[derive(Debug, Clone)]
pub enum Check {
    Log(LogCheck),
    /// The core stopped with an error of this pattern and never streamed
    Refused(&'static str),
    /// The LE keys BlueCaster keeps are the headphones'
    LeKeys,
    /// What is saved after the look at the LE side
    LeSide {
        saved: bool,
        look: Look,
    },
    Stream(StreamCheck),
    /// One core streamed to another (`sender.log`, `receiver.log`,
    /// `sink-out.wav`): the start of the codec's name as the receiver gives it
    CoreToCore {
        codec: &'static str,
    },
}

/// A case that needs no code of its own
#[derive(Debug, Clone)]
pub struct Plan {
    pub counterpart: Counterpart,
    /// Files written before the start: path under the output folder, content
    pub files: Vec<(&'static str, &'static str)>,
    /// Started in this order; the last one's end is the end of the case
    pub cores: Vec<Core>,
    pub agent_kill: Option<AgentKill>,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone)]
pub enum Steps {
    Plan(Box<Plan>),
    /// Driven by commands to a debug peer (`crate::peer::cases`)
    Peer(PeerCase),
    /// A keyboard and mouse against BlueCaster's own support for them
    Hid(HidCase),
    /// Pairing over LE and what it leaves for BR/EDR
    LePairing(LePairingCase),
    /// Audio to LE Audio headphones
    LeAudio(LeAudioCase),
    /// Audio to hearing aids over ASHA
    HearingAid(HearingAidCase),
}

#[derive(Debug, Clone)]
pub struct Case {
    pub name: &'static str,
    /// Its output folder under `--out`
    pub folder: String,
    /// The first TCP port to try, counted from `--base-port`
    pub port: u16,
    /// Why it cannot run here
    pub skip: Option<&'static str>,
    pub steps: Steps,
}
