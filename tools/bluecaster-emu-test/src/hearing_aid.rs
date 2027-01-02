//! The test tone to emulated hearing aids over ASHA
//! (`bluecaster-emu-hearing-aid`), alone or beside headphones.
//!
//! - this file: what a case is, and how it runs
//! - `judge.rs`: what must be true afterwards
//! - `judge/pair.rs`: the same for one of a pair that goes away and returns

mod judge;

use std::time::Duration;

use bluecaster_emu_headset::description::{Button, Buttons, Description};

use crate::pipewire::Session;
use crate::process::{Command, Running};
use crate::stage::{DEVICE_START, LE_AUDIO_ADAPTER, Outcome, Stage};
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, read_text, text_of};

pub const LEFT: &str = "00:A2:D0:00:00:22";
pub const RIGHT: &str = "00:A2:D0:00:00:23";
/// The executable of BlueCaster's core, for [`Change::App`]
const BLUECASTER: &str = if cfg!(windows) { "bluecaster-core.exe" } else { "bluecaster-core" };
/// How long a case streams, and how long one with headphones does: the hearing
/// aid joins them later
const SECONDS: u32 = 6;
const BESIDE_SECONDS: u32 = 12;
/// How long a case streams in which one of a pair goes away, when that one
/// leaves, and how long it stays away
const RETURN_SECONDS: u32 = 16;
const LEAVES_AFTER: &str = "3";
const STAYS_AWAY: &str = "3";
/// How long the second run of a case streams, and with a pair
const AGAIN_SECONDS: u32 = 2;
const PAIR_AGAIN_SECONDS: u32 = 5;
const BESIDE_AGAIN_SECONDS: u32 = 8;
/// The volume of `--asha-volume`
pub const VOLUME: i8 = -30;
/// The volume without it
const USUAL_VOLUME: i8 = -20;
/// A run may take this much longer than it streams
const MORE: Duration = Duration::from_secs(90);

/// The hearing aids of a case
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Pair,
    Left,
    /// A right one beside headphones
    BesideHeadphones,
}

/// What a hearing aid does beyond playing
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behavior {
    Usual,
    /// The first link fails to be established
    DropsFirst,
    /// The same, and it comes back with a new private address
    DropsFirstPrivately,
    /// It takes a new private address after the scan that found it
    NewAddress,
    /// The same while BlueCaster looks for it to connect: the address found
    /// is gone already
    LateNewAddress,
    /// The right one of a pair goes away while both play, and returns
    Returns,
    /// The same with private addresses: it returns with a new one
    ReturnsPrivately,
    /// The left one of a pair, the one BlueCaster is given, is off in the
    /// second run
    LeftOffThen,
    /// The right one is
    RightOffThen,
    /// Private addresses, for a pair that connects twice
    Private,
}

impl Behavior {
    fn drops_first(self) -> bool {
        matches!(self, Behavior::DropsFirst | Behavior::DropsFirstPrivately)
    }

    fn private(self) -> bool {
        matches!(
            self,
            Behavior::DropsFirstPrivately
                | Behavior::NewAddress
                | Behavior::LateNewAddress
                | Behavior::ReturnsPrivately
                | Behavior::Private
        )
    }

    fn returns(self) -> bool {
        matches!(self, Behavior::Returns | Behavior::ReturnsPrivately)
    }
}

/// What the user does while the hearing aids play, [`CHANGE_AT`] seconds
/// after the stream started
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// Moves the volume slider to its end
    Volume,
    /// Chooses the test tone in place of a source that is silent
    Source,
    /// Chooses an application in place of the test tone: BlueCaster itself,
    /// which plays nothing
    App,
}

const CHANGE_AT: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HearingAidCase {
    pub layout: Layout,
    pub behavior: Behavior,
    /// BlueCaster is given [`VOLUME`]
    pub volume: bool,
    /// It runs a second time without a volume: the hearing aid starts at the
    /// one from before. Beside headphones it gets the same one, and still
    /// follows the headphones from where they were when it was new
    pub again: bool,
    pub change: Change,
}

/// One hearing aid that plays
pub const LEFT_ALONE: HearingAidCase = HearingAidCase {
    layout: Layout::Left,
    behavior: Behavior::Usual,
    volume: false,
    again: false,
    change: Change::Nothing,
};

/// One ear: the frequencies (Hz) it hears, and those it must not hear
struct Ear {
    side: &'static str,
    address: &'static str,
    heard: &'static [f64],
    silent: &'static [f64],
}

const LEFT_EAR: Ear = Ear { side: "left", address: LEFT, heard: &[1000.0], silent: &[1500.0] };
const RIGHT_EAR: Ear = Ear { side: "right", address: RIGHT, heard: &[1500.0], silent: &[1000.0] };
/// A hearing aid alone gets both sides mixed
const ONE_FOR_BOTH: Ear = Ear { heard: &[1000.0, 1500.0], silent: &[], ..LEFT_EAR };

impl HearingAidCase {
    fn ears(&self) -> &'static [Ear] {
        match self.layout {
            Layout::Pair => &[LEFT_EAR, RIGHT_EAR],
            Layout::Left => &[ONE_FOR_BOTH],
            Layout::BesideHeadphones => &[RIGHT_EAR],
        }
    }

    fn beside(&self) -> bool {
        self.layout == Layout::BesideHeadphones
    }

    fn seconds(&self) -> u32 {
        match self.layout {
            Layout::BesideHeadphones => BESIDE_SECONDS,
            _ if self.behavior.returns() => RETURN_SECONDS,
            _ => SECONDS,
        }
    }

    /// BlueCaster's arguments for the hearing aids, `{aid}` for the address
    /// that the first one advertises with
    pub fn args(&self) -> Vec<String> {
        let mut args: Vec<&str> = Vec::new();
        if self.beside() {
            args.extend(["-d", SINK_ADDRESS, "-c", "sbc"]);
        }
        let both = [LEFT, RIGHT].join(",");
        args.push("--asha");
        args.push(match self.layout {
            _ if self.behavior.private() => "{aid}",
            Layout::Pair => &both,
            Layout::Left => LEFT,
            Layout::BesideHeadphones => RIGHT,
        });
        if self.beside() {
            args.extend(["--asha-delay", "40"]);
        }
        let volume = VOLUME.to_string();
        if self.volume {
            args.extend(["--asha-volume", &volume]);
        }
        if self.behavior.private() {
            args.extend(["--scan", "3"]);
        }
        let (loudest, tone) = (format!("{CHANGE_AT}:127"), format!("{CHANGE_AT}:tone"));
        let app = format!("{CHANGE_AT}:app");
        match self.change {
            Change::Nothing => {}
            // Once before the hearing aid joins, and half of it afterwards
            Change::Volume if self.beside() => args.extend(["--volume-at", "2:100", "--volume-at", "9:50"]),
            Change::Volume => args.extend(["--volume-at", &loudest]),
            // Nothing plays to the PC over Bluetooth
            Change::Source => args.extend(["-m", "bluetooth", "--source-at", &tone]),
            Change::App => args.extend(["--app", BLUECASTER, "--source-at", &app]),
        }
        args.into_iter().map(String::from).collect()
    }

    /// Those of the second run
    fn args_again(&self) -> Vec<String> {
        if !self.beside() {
            return HearingAidCase { volume: false, ..*self }.args();
        }
        let mut args = HearingAidCase { change: Change::Nothing, ..*self }.args();
        // Where the headphones were at the end of the first
        args.extend(["--volume-at", "1:50"].map(String::from));
        args
    }

    /// The options of the emulated hearing aid
    fn device_args(&self, ear: &Ear) -> Vec<&'static str> {
        let mut args = vec!["--side", ear.side];
        if self.layout == Layout::Pair {
            args.push("--pair");
        }
        if self.behavior.private() {
            args.push("--privacy");
        }
        if self.behavior.drops_first() {
            args.extend(["--drop-first", "1"]);
        }
        if self.beside() {
            // Turned on once the headphones stream: BlueCaster looks for it a
            // while, and says so
            args.extend(["--appears-after", "3"]);
        }
        if self.behavior.returns() && ear.side == RIGHT_EAR.side {
            args.extend(["--leave-after", LEAVES_AFTER, "--away", STAYS_AWAY]);
        }
        let off_then = match self.behavior {
            Behavior::LeftOffThen => Some(LEFT_EAR.side),
            Behavior::RightOffThen => Some(RIGHT_EAR.side),
            _ => None,
        };
        if off_then == Some(ear.side) {
            args.push("--off-after-stop");
        }
        if self.behavior == Behavior::NewAddress {
            args.push("--new-address");
        }
        if self.behavior == Behavior::LateNewAddress {
            args.push("--late-new-address");
        }
        args
    }
}

/// What a case left behind
struct Left {
    /// The logs of the hearing aids, one after the other
    aids: String,
    /// BlueCaster's log: both runs of a case that has two
    bluecaster: String,
    /// That of the second run alone
    second: String,
    /// BlueCaster's capture of the first run
    capture: Vec<u8>,
    /// The G.722 each ear got
    audio: Vec<Vec<u8>>,
    /// The address the first hearing aid advertised with
    address: String,
}

pub fn run(stage: &Stage, case: &HearingAidCase) -> Result<Outcome, String> {
    let ears = case.ears();
    let beside = case.beside().then_some(SINK_ADDRESS);
    let addresses = [BLUECASTER_ADDRESS].into_iter().chain(beside).chain(ears.iter().map(|e| e.address));
    let adapters: Vec<String> = addresses.map(|a| format!("{a} {LE_AUDIO_ADAPTER}")).collect();
    let (mut controllers, ports, control) =
        stage.controlled(&adapters.iter().map(String::as_str).collect::<Vec<_>>())?;
    let place = |port: u16| format!("tcp:127.0.0.1:{port}");
    let mut devices = Vec::new();
    if case.beside() {
        // Those with buttons take a volume, too
        let buttons = (case.change == Change::Volume).then_some(Buttons { button: Button::Play, presses: 0 });
        let sink = Description { buttons, ..Description::default() };
        devices.push(stage.headset("sink", &place(ports[1]), &control, &sink)?);
    }
    let mut address = None;
    let own_ports = &ports[ports.len() - ears.len()..];
    for (ear, port) in ears.iter().zip(own_ports) {
        let file = |ending: &str| stage.out.join(format!("aid-{}.{ending}", ear.side));
        let command = Command::new(&stage.options.hearing_aid)
            .args(["--transport", &place(*port), "--control", &control])
            .args(case.device_args(ear))
            .args(["--out".into(), file("g722")])
            .args(["--capture".into(), file("pklg")]);
        let (aid, ready) = stage.programs.start_ready(&command, &file("log"), DEVICE_START)?;
        devices.push(aid);
        let own = ready.split_once("address=").ok_or(format!("the hearing aid said \"{ready}\""))?.1;
        address.get_or_insert_with(|| own.to_string());
    }
    let address = address.unwrap_or_default();

    let config = stage.out.join("config");
    let capture = stage.out.join("bluecaster.pklg");
    // Linux has the applications' sound in PipeWire
    let captures = case.change == Change::App && cfg!(target_os = "linux");
    let session = captures.then(|| Session::start(&stage.out)).transpose()?;
    let start = |name: &str, seconds: u32, more: &[String]| {
        let adapter = format!("127.0.0.1:{}", ports[0]);
        let seconds_text = seconds.to_string();
        let args = ["--cli", "--hci-tcp", &adapter, "--test-tone", "--duration", &seconds_text];
        let args: Vec<String> = args.into_iter().map(String::from).chain(more.iter().cloned()).collect();
        let command = stage.core_command(&config, &args, &[("BLUECASTER_LOG", "debug")]);
        let command = match &session {
            Some(session) => session.command(command),
            None => command,
        };
        let mut core = stage.programs.start(&command, &stage.out.join(format!("{name}.log")))?;
        Ok::<_, String>(core.finish(Duration::from_secs(seconds.into()) + MORE))
    };
    let args: Vec<String> = case.args().iter().map(|a| a.replace("{aid}", &address)).collect();
    let captured = ["--hci-capture-keep", "audio", "--hci-capture", &capture.to_string_lossy()].map(String::from);
    let mut exit = start("bluecaster", case.seconds(), &[&captured[..], &args].concat())?;
    let mut bluecaster = read_text(&stage.out.join("bluecaster.log"));
    let mut second = String::new();
    if case.again && exit.ok() {
        let args: Vec<String> = case.args_again().iter().map(|a| a.replace("{aid}", &address)).collect();
        let seconds = match case.layout {
            Layout::Pair => PAIR_AGAIN_SECONDS,
            Layout::Left => AGAIN_SECONDS,
            Layout::BesideHeadphones => BESIDE_AGAIN_SECONDS,
        };
        exit = start("bluecaster-again", seconds, &args)?;
        second = read_text(&stage.out.join("bluecaster-again.log"));
        bluecaster += &second;
    }
    devices.iter_mut().for_each(Running::stop);
    controllers.stop();

    let file = |ear: &Ear, ending: &str| {
        std::fs::read(stage.out.join(format!("aid-{}.{ending}", ear.side))).unwrap_or_default()
    };
    let left = Left {
        aids: ears.iter().map(|ear| text_of(&file(ear, "log"))).collect(),
        bluecaster,
        second,
        capture: std::fs::read(&capture).unwrap_or_default(),
        audio: ears.iter().map(|ear| file(ear, "g722")).collect(),
        address,
    };
    let mut outcome = judge::judge(case, &left);
    if !exit.ok() {
        outcome.failures.insert(0, format!("BlueCaster exited with {exit}"));
    }
    Ok(outcome)
}
