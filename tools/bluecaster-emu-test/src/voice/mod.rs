//! The headset microphone: BlueCaster opens a voice link to the emulated
//! headphones, sends them its test tone, and writes their microphone, a tone
//! of its own, to a file. `judge.rs` has what must be true afterwards.

pub mod judge;

use std::path::Path;
use std::time::Duration;

use bluecaster_emu_headset::description::{Description, HandsFree, Pc, VoiceCodec};

use crate::case::Headset;
use crate::pipewire::Session;
use crate::process::{Running, kill, wait_for};
use crate::sink::judge::exited;
use crate::sink::{pc_link, start_core, words};
use crate::stage::{AGENT_START, Outcome, Stage, started_agent};
use crate::{SINK_ADDRESS, read_text};

/// An adapter with voice: its buffers, in bytes and packets
pub const ADAPTER: &str = "--sco-buffers 60 8";
/// The same, and the voice passes faster or slower than by the PC's clock
pub const FAST_ADAPTER: &str = "--sco-buffers 60 8 --sco-clock-ppm 2000";
pub const SLOW_ADAPTER: &str = "--sco-buffers 60 8 --sco-clock-ppm -2000";
/// The core opened the microphone's output in the agent
const AGENT_RENDERS: &str = "[agent] render: channel opened";

/// When headset mode is on
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    On,
    /// Once a program records from the output
    Auto,
    /// On and off in turn at these seconds of the stream
    Toggled(&'static [u32]),
}

/// The session agent writes the microphone's sound
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Agent {
    Stays,
    /// It is killed this many seconds after it opened its output. The next
    /// one writes the file anew
    KilledAfter(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceCase {
    /// The best codec of the headphones
    pub offered: VoiceCodec,
    /// The one BlueCaster is told to take
    pub chosen: Option<VoiceCodec>,
    pub mode: Mode,
    pub gain_db: u32,
    /// The headphones have speech and a steady noise, and BlueCaster
    /// suppresses the noise
    pub speech: bool,
    pub agent: Option<Agent>,
    /// The sound comes from a second core over the PC audio link, which asks
    /// for the microphone
    pub pc_link: bool,
    /// BlueCaster's adapter answers a link policy this many seconds late, and
    /// takes no other command until then
    pub link_policy_late: Option<f32>,
    /// A program records from BlueCaster's own microphone (Linux), in a
    /// PipeWire session of the case's
    pub own_microphone: bool,
    /// The microphone's file is what an output device would play whose clock
    /// is this much faster than the headphones' (ppm)
    pub clock_ppm: Option<i32>,
    /// The options of both adapters
    pub adapter: &'static str,
}

/// The name of that microphone in PipeWire
const OWN_MICROPHONE: &str = "bluecaster-microphone";

impl VoiceCase {
    /// The codec of the voice link
    pub fn codec(&self) -> VoiceCodec {
        self.chosen.unwrap_or(self.offered)
    }

    /// The core's arguments that are about voice
    pub fn arguments(&self) -> Vec<String> {
        let mut args = match self.mode {
            Mode::On => words(&["--headset-mic"]),
            Mode::Auto => words(&["--headset-mic", "auto"]),
            Mode::Toggled(seconds) => {
                let seconds: Vec<String> = seconds.iter().map(u32::to_string).collect();
                words(&["--headset-mic-toggle", &seconds.join(",")])
            }
        };
        if let Some(codec) = self.chosen {
            args.extend(words(&["--voice-codec", codec.name()]));
        }
        if self.gain_db > 0 {
            args.extend(words(&["--mic-gain", &self.gain_db.to_string()]));
        }
        if self.speech {
            args.extend(words(&["--mic-noise-suppression"]));
        }
        if self.agent.is_some() {
            args.extend(words(&["--session-agent"]));
        }
        args
    }

    fn headphones(&self) -> Headset {
        let what = Description {
            hands_free: Some(HandsFree { codec: self.offered, speech: self.speech, ..HandsFree::default() }),
            pc: Pc { link_policy_late: self.link_policy_late, ..Pc::default() },
            ..Description::default()
        };
        Headset { what, address: SINK_ADDRESS, adapter: self.adapter, own_adapter: self.adapter }
    }

    /// A stream long enough for what happens in it
    fn seconds(&self) -> u32 {
        if self.speech {
            return 10;
        }
        match (self.mode, self.agent) {
            (Mode::Toggled(seconds), _) if seconds.len() > 2 => 15,
            (Mode::Toggled(_), _) | (_, Some(Agent::KilledAfter(_))) => 10,
            _ if self.own_microphone => 10,
            _ if self.clock_ppm.is_some() || self.adapter != ADAPTER => 12,
            _ => 6,
        }
    }
}

pub fn run(stage: &Stage, case: &VoiceCase) -> Result<Outcome, String> {
    run_over(stage, case, |port| Ok((words(&["--hci-tcp", &format!("127.0.0.1:{port}")]), "debug")))
}

/// `way`: called with the TCP port of BlueCaster's adapter, the core's
/// arguments for its way to that adapter, and what it logs
pub fn run_over(
    stage: &Stage,
    case: &VoiceCase,
    way: impl FnOnce(u16) -> Result<(Vec<String>, &'static str), String>,
) -> Result<Outcome, String> {
    let (mut devices, ports) = stage.headphones(&case.headphones())?;
    let port = ports[0];
    let seconds = case.seconds().max(stage.options.duration);
    let (way, logged) = way(port)?;
    let mut args = [words(&["--cli"]), way, words(&["-d", SINK_ADDRESS, "-c", "sbc"])].concat();
    let link = if case.pc_link { Some((pc_link::free_udp_port()?, pc_link::new_key())) } else { None };
    match &link {
        None => args.extend(words(&["--test-tone"])),
        Some((udp, key)) => args.extend(words(&["-m", "pc_link", "--pc-link-port", udp, "--pc-link-key", key])),
    }
    args.extend(words(&["--duration", &seconds.to_string(), "--hci-capture-keep", "audio"]));
    args.extend(words(&["--hci-capture", "{out}/bluecaster.pklg"]));
    if !case.own_microphone {
        args.extend(words(&["--mic-output", "{out}/mic.wav"]));
    }
    args.extend(case.arguments());
    let instance = format!("emu-voice-{port}");
    let mut env = vec![("BLUECASTER_LOG", logged)];
    if case.agent.is_some() || case.pc_link {
        // A pipe of its own for its agent
        env.push(("BLUECASTER_INSTANCE", &instance));
    }
    if case.pc_link {
        env.push(LOOPBACK);
    }
    let clock = case.clock_ppm.map(|ppm| ppm.to_string());
    if let Some(clock) = &clock {
        env.push(("BLUECASTER_WAV_CLOCK_PPM", clock));
    }
    let mut outcome = Outcome::default();
    let session = case.own_microphone.then(|| Session::start(&stage.out)).transpose()?;
    let mut core = match &session {
        None => start_core(stage, "bluecaster", "config", &args, &env)?,
        Some(session) => {
            let out = stage.out.to_string_lossy();
            let args: Vec<String> = args.iter().map(|a| a.replace("{out}", &out)).collect();
            let command = session.command(stage.core_command(&stage.out.join("config"), &args, &env));
            stage.programs.start(&command, &stage.out.join("bluecaster.log"))?
        }
    };
    let mut recorder = None;
    if let Some(session) = &session {
        // Auto: the microphone is there before the headphones' is on
        let there = || (session.has_node(OWN_MICROPHONE) || core.ended().is_some()).then_some(());
        wait_for(MICROPHONE_START, there);
        recorder = Some(session.record(OWN_MICROPHONE, &stage.out.join("mic.wav"))?);
    }
    let mut sender = None;
    if let Some((udp, key)) = &link {
        sender = start_sender(stage, case, &mut core, port, udp, key)?;
    }
    if let Some(Agent::KilledAfter(seconds)) = case.agent
        && !kill_agent(&stage.out.join("bluecaster.log"), &mut core, Duration::from_secs_f32(seconds))
    {
        outcome.failures.push("the session agent was not killed".into());
    }
    exited(core.finish(Duration::from_secs(u64::from(seconds) + 90)), &mut outcome);
    if let Some(recorder) = &mut recorder {
        recorder.stop();
    }
    if let Some(sender) = &mut sender {
        // The microphone's file is complete a second after its last packet
        const FILE_CLOSES: Duration = Duration::from_secs(3);
        std::thread::sleep(FILE_CLOSES);
        sender.kill();
    }
    devices.iter_mut().for_each(Running::stop);
    judge::run(stage, case, &mut outcome);
    Ok(outcome)
}

/// How long the headphones may take to connect
const MICROPHONE_START: Duration = Duration::from_secs(30);

/// A build that listens on the network gets a question of Windows' firewall
const LOOPBACK: (&str, &str) = ("BLUECASTER_PC_LINK_LOOPBACK", "1");

/// The other PC: it sends the test tone and writes the microphone to a file.
/// None: the first core never came as far as to read the link
fn start_sender(
    stage: &Stage,
    case: &VoiceCase,
    receiver: &mut Running,
    number: u16,
    port: &str,
    key: &str,
) -> Result<Option<Running>, String> {
    // It is stopped long before that
    const SECONDS: u32 = 300;
    if !pc_link::read_by(stage, receiver) {
        return Ok(None);
    }
    let mut more = vec!["--pc-link-key", key, "--pc-link-mic", "{out}/mic-sender.wav"];
    if case.agent.is_some() {
        more.push("--session-agent");
    }
    let env = [LOOPBACK, ("BLUECASTER_LOG", "debug")];
    pc_link::send(stage, "sender", port, number, SECONDS, &more, &env).map(Some)
}

/// Kills the agent some time after it opened the microphone's output; whether
/// it did
fn kill_agent(log: &Path, core: &mut Running, after: Duration) -> bool {
    let agent = wait_for(AGENT_START, || {
        let text = read_text(log);
        match started_agent(&text).filter(|_| text.contains(AGENT_RENDERS)) {
            Some(agent) => Some(Some(agent)),
            None => core.ended().is_some().then_some(None),
        }
    });
    let Some(agent) = agent.flatten() else { return false };
    std::thread::sleep(after);
    kill(agent).is_ok()
}
