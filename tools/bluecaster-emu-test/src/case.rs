//! What a case is, as data: the devices it needs, the cores it starts, what
//! it waits for and what must be true afterwards.
//!
//! In arguments, `{out}` stands for the case's output folder, `{duration}`
//! for `--duration`, and `{port}` and `{port2}` for the TCP ports of the
//! first and second virtual adapter.

use std::time::Duration;

use bluecaster_emu_headset::description::Description;

use crate::auracast::AuracastCase;
use crate::clients;
use crate::hearing_aid::HearingAidCase;
use crate::hid::HidCase;
use crate::le_audio::LeAudioCase;
use crate::le_pairing::LePairingCase;
use crate::le_probe::LeProbeCase;
use crate::pairing::Look;
use crate::peer::cases::PeerCase;
use crate::receiver::ReceiverCase;
use crate::sink::SinkCase;
use crate::suites::multi_table::Row;
use crate::suites::stack;
use crate::system::SystemCase;
use crate::tone::EqPoint;
use crate::voice::VoiceCase;
use crate::window::WindowCase;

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

/// A pattern a log must have, or must not have. In it `.` is any character,
/// also the end of a line. If it has a group `this`, only matches with that
/// group count
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatternCheck {
    pub file: &'static str,
    pub pattern: &'static str,
    pub present: bool,
}

/// Emulated headphones and the adapters of a case
#[derive(Debug, Clone)]
pub struct Headset {
    pub what: Description,
    pub address: &'static str,
    /// More options of `bluecaster-emu` for BlueCaster's adapter
    pub adapter: &'static str,
    /// The same for the headphones' adapter
    pub own_adapter: &'static str,
}

impl Headset {
    /// At the usual address, with ordinary adapters
    pub fn new(what: Description) -> Headset {
        Headset { what, address: crate::SINK_ADDRESS, adapter: "", own_adapter: "" }
    }
}

#[derive(Debug, Clone)]
pub enum Counterpart {
    /// `bluecaster-emu` with an adapter for each address (and its options
    /// behind it)
    Controllers(&'static [&'static str]),
    /// `bluecaster-emu-headset`: emulated headphones that are and do this, on
    /// an adapter in reach of BlueCaster's. Log `sink.log`, capture
    /// `sink.pklg`
    Headset(Box<Headset>),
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
    /// It logs all it does
    pub debug_log: bool,
    /// Another program, connected to its IPC while it runs
    pub client: Option<clients::Kind>,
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
    /// Endpoints of BlueCaster that other devices configured: its capture has
    /// them as streams without packets, after its own
    pub configured_by_others: usize,
    /// How long the core ran, if not `--duration`
    pub seconds: Option<u32>,
    pub heard: Heard,
}

impl StreamCheck {
    /// One stream of the test tone in this configuration
    pub fn of(config: &'static str) -> StreamCheck {
        StreamCheck {
            config,
            streams: 1,
            decoded: true,
            eq: &[],
            may_lose_s: 0.0,
            configured_by_others: 0,
            seconds: None,
            heard: Heard::InTheMiddle,
        }
    }
}

/// Where a stream must have the test tone
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Heard {
    InTheMiddle,
    /// From its start to its end
    Throughout,
    /// Without a gap for as long as it was sent, in seconds; silence before
    /// and after that
    While(f64),
    Unchecked,
}

/// The headphones are listed once, with their name and as an audio device
#[derive(Debug, Clone, Copy)]
pub struct ScanCheck {
    /// Where the name comes from: the inquiry, or a question after it
    pub name_asked_for: bool,
    /// Also once as an LE Audio device
    pub le_audio: bool,
}

#[derive(Debug, Clone)]
pub enum Check {
    Log(LogCheck),
    Pattern(PatternCheck),
    /// What a scan found, and when
    Scan(ScanCheck),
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
    /// The same over LE Audio, received by the LE Audio sink tool
    LeCoreToCore,
}

/// A case that needs no code of its own
#[derive(Debug, Clone)]
pub struct Plan {
    pub counterpart: Counterpart,
    /// Files written before the start: path under the output folder, content
    pub files: Vec<(&'static str, String)>,
    /// Started in this order; the last one's end is the end of the case
    pub cores: Vec<Core>,
    pub agent_kill: Option<AgentKill>,
    /// The cores run in a PipeWire session in which another program plays the
    /// test tone
    pub system_sound: bool,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone)]
pub enum Steps {
    Plan(Box<Plan>),
    /// Driven by commands to a debug peer (`crate::peer::cases`)
    Peer(PeerCase),
    /// A keyboard and mouse against BlueCaster's own support for them
    Hid(HidCase),
    /// Several headphones at once (`crate::multi`)
    Multi(&'static Row),
    /// BlueCaster's A2DP sink tool (`crate::sink`)
    Sink(SinkCase),
    /// The receiver that measures the stream (`crate::receiver`)
    Receiver(ReceiverCase),
    LeProbe(LeProbeCase),
    /// The headset microphone (`crate::voice`)
    Voice(VoiceCase),
    /// Pairing over LE and what it leaves for BR/EDR
    LePairing(LePairingCase),
    /// Audio to LE Audio headphones
    LeAudio(LeAudioCase),
    /// Broadcasts to Auracast receivers
    Auracast(AuracastCase),
    /// Audio to hearing aids over ASHA
    HearingAid(HearingAidCase),
    /// BlueCaster's own Bluetooth stack without the core
    /// This system's own Bluetooth
    System(SystemCase),
    /// BlueCaster's window
    Window(WindowCase),
    Stack(&'static stack::Row),
}

#[derive(Debug, Clone)]
pub struct Case {
    pub name: &'static str,
    /// Its output folder under `--out`
    pub folder: String,
    /// Why it cannot run here
    pub skip: Option<&'static str>,
    pub steps: Steps,
}
