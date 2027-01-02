//! The test tone to emulated LE Audio headphones or earbuds
//! (`bluecaster-emu-le-headset`).
//!
//! - this file: what a case is, and how it runs
//! - `devices.rs`: the devices, from their options in the table of cases
//! - `judge.rs`: what must be true of every stream
//! - `microphone.rs`: the way back, from the headphones to BlueCaster
//! - `special.rs`: what only some cases look at
//! - `cache.rs`, `services.rs`, `set.rs` and `volume.rs`: the same for one
//!   service each
//! - `scripts.rs`: what the headphones ask of BlueCaster's own services

mod cache;
mod devices;
mod judge;
mod microphone;
mod scripts;
mod services;
mod set;
mod special;
mod volume;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::clients;
use crate::process::{Command, Exit, Running};
use crate::stage::{DEVICE_START, Outcome, SocketFolder, Stage};
use crate::suites::codecs::strings;
use crate::tone::Tones;
use crate::watch::{Late, Watch, again_if_late};
use crate::{BLUECASTER_ADDRESS, read_text};

pub use cache::Cache;
pub use microphone::Microphone;
pub use services::{Calls, Media};
pub use set::{Change as SetChange, Set};
pub use special::{Pace, Special};
pub use volume::Volume;

/// The left tone and the right one
pub const STEREO: Tones = [&[(1000.0, 0.5)], &[(1500.0, 0.5)]];
/// Both sides of a mono headset: the two mixed
pub const MONO: Tones = [&[(1000.0, 0.25), (1500.0, 0.25)]; 2];

/// A run may take this much longer than it streams
const MORE: Duration = Duration::from_secs(120);
/// How long the run streams that leaves only its bonds
const BOND_SECONDS: u32 = 4;

/// The emulated devices
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// One headset whose streams may have two channels
    Stereo,
    /// ... only one
    TwoAse,
    /// Two devices, left and right
    Earbuds,
    /// One device without a location
    Mono,
}

#[derive(Debug, Clone, Copy)]
pub struct LeAudioCase {
    pub layout: Layout,
    /// The pattern of the decoder's "Configuration" line
    pub config: &'static str,
    /// None: not looked at
    pub tones: Option<Tones<'static>>,
    /// Options of the devices (`devices.rs`)
    pub sink: &'static [&'static str],
    /// More arguments for BlueCaster
    pub args: &'static [&'static str],
    /// Silence allowed at the start of a stream, in seconds
    pub start_gap: f64,
    /// How many times the stream is set up
    pub streams: usize,
    /// A link ends on purpose: some SDUs get lost with it
    pub lossy: bool,
    /// None: as long as `--duration` says
    pub seconds: Option<u32>,
    /// The audio BlueCaster must have sent, as a share of the duration
    pub least_audio: Option<f64>,
    /// BlueCaster must not stream but end with an error of this pattern
    pub error: Option<&'static str>,
    /// A run before it leaves the bonds
    pub bond_first: bool,
    /// BlueCaster is told of the first device only
    pub first_only: bool,
    /// How long a stream may go on, in seconds, after the tone stopped on one
    /// of its two devices
    pub plays_on: f64,
    /// BlueCaster takes the microphone, too
    pub microphone: Option<Microphone>,
    pub special: &'static [Special],
    /// A program that uses the core's IPC meanwhile; developer mode is on then
    pub client: Option<clients::Kind>,
}

/// What was left behind by a case
struct Left {
    /// BlueCaster's log
    bluecaster: String,
    /// The log of each device
    sinks: Vec<String>,
    /// The address each device advertised with first
    addresses: Vec<String>,
    late: Late,
}

pub fn run(stage: &Stage, case: &LeAudioCase) -> Result<Outcome, String> {
    again_if_late(stage, || once(stage, case))
}

fn once(stage: &Stage, case: &LeAudioCase) -> Result<Outcome, String> {
    let setup = devices::setup(case.layout, case.sink)?;
    let own = format!("{BLUECASTER_ADDRESS} {}", setup.adapter);
    let adapters = [own].into_iter().chain(setup.devices.iter().map(|d| format!("{} {}", d.address, devices::ADAPTER)));
    let (mut controllers, ports, control) =
        stage.controlled(&adapters.collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>())?;
    let watch = Watch::start(&control)?;
    for fault in &setup.faults {
        watch.control.ask(fault)?;
    }

    let file = |number: usize, ending: &str| {
        let number = if number == 0 { String::new() } else { format!("-{}", number + 1) };
        stage.out.join(format!("sink{number}.{ending}"))
    };
    let (mut sinks, mut addresses) = (Vec::new(), Vec::new());
    for (i, device) in setup.devices.iter().enumerate() {
        let command = Command::new(&stage.options.le_headset)
            .args(["--transport", &format!("tcp:127.0.0.1:{}", ports[i + 1])])
            .args(&device.args)
            .args(["--capture-after-links", if case.bond_first { "1" } else { "0" }, "--capture"])
            .args([file(i, "pklg")]);
        let (sink, ready) = stage.programs.start_ready(&command, &file(i, "log"), DEVICE_START)?;
        sinks.push(sink);
        let address = ready.split_once("address=").ok_or(format!("the headphones said \"{ready}\""))?.1;
        addresses.push(address.to_string());
    }

    let start = |name: &str, seconds: u32, told: &[String], more: &[String]| {
        let adapter = format!("127.0.0.1:{}", ports[0]);
        let mut args = strings(&[&["--cli", "--hci-tcp", &adapter, "--le-audio", "-d", &addresses[0]]]);
        args.extend(told.iter().flat_map(|a| ["--le-device".to_string(), a.clone()]));
        args.extend(["--test-tone".to_string(), "--duration".into(), seconds.to_string()]);
        args.extend_from_slice(more);
        // An agent finds its core by the instance
        let instance = format!("emu-le-{}", ports[0]);
        let agent = more.iter().any(|a| a == "--session-agent" || a == "--capture-agent");
        let client = case.client.filter(|_| name == "bluecaster");
        let mut env: Vec<(&str, &str)> = Vec::new();
        if agent || client.is_some() {
            env.push(("BLUECASTER_INSTANCE", &instance));
        }
        let config = stage.out.join("config");
        let sockets = client.map(|_| SocketFolder::new(&instance, &config)).transpose()?;
        let runtime = sockets.as_ref().map(SocketFolder::runtime);
        env.extend(runtime.as_deref().map(|folder| ("XDG_RUNTIME_DIR", folder)));
        if client.is_some() {
            std::fs::create_dir_all(&config).map_err(|e| format!("{}: {e}", config.display()))?;
            let settings = config.join("settings.json");
            std::fs::write(&settings, r#"{"debug_mode": true}"#).map_err(|e| format!("{}: {e}", settings.display()))?;
        }
        let config = sockets.as_ref().map_or(config.as_path(), SocketFolder::settings);
        let mut core = stage.core(name, config, &args, &env)?;
        let limit = Duration::from_secs(seconds.into()) + MORE;
        let Some((kind, sockets)) = client.zip(sockets.as_ref()) else {
            return Ok::<(Exit, Vec<String>), String>((core.finish(limit), Vec::new()));
        };
        let over = AtomicBool::new(false);
        Ok(std::thread::scope(|scope| {
            let core_of = clients::Core { instance: &instance, socket: &sockets.socket, out: &stage.out, over: &over };
            let client = scope.spawn(move || clients::run(kind, &core_of));
            let exit = core.finish(limit);
            over.store(true, Ordering::Relaxed);
            (exit, client.join().unwrap_or_else(|_| vec!["the IPC client panicked".to_string()]))
        }))
    };
    let mut failures = Vec::new();
    if case.bond_first {
        let (exit, _) = start("first", BOND_SECONDS, &addresses[1..], &[])?;
        if !exit.ok() {
            failures.push(format!("the bonding run exited with {exit} (see first.log)"));
        }
    }
    let seconds = case.seconds.unwrap_or(stage.options.duration);
    let capture = stage.out.join("bluecaster.pklg");
    let mut more = strings(&[&["--hci-capture-keep", "audio", "--hci-capture", &capture.to_string_lossy()]]);
    more.extend(strings(&[case.args]));
    let recording = stage.out.join("mic.wav");
    if case.microphone.is_some() {
        more.extend(strings(&[&["--headset-mic", "--mic-output", &recording.to_string_lossy()]]));
    }
    let others = if case.first_only { &[] } else { &addresses[1..] };
    let (exit, client) = start("bluecaster", seconds, others, &more)?;
    failures.extend(client);
    sinks.iter_mut().for_each(Running::stop);
    controllers.stop();

    let left = Left {
        bluecaster: read_text(&stage.out.join("bluecaster.log")),
        sinks: (0..sinks.len()).map(|i| read_text(&file(i, "log"))).collect(),
        addresses,
        late: watch.noted().late,
    };
    if let Some(error) = case.error {
        failures.extend(judge::refused(exit, error, &left.bluecaster));
        return Ok(Outcome { failures, detail: format!("exit {exit}"), skipped: None });
    }
    if !exit.ok() {
        failures.push(format!("BlueCaster exited with {exit} (see bluecaster.log)"));
    }
    let sent = judge::decode(stage, case, "sent", &[capture], &mut failures);
    let captures: Vec<_> = (0..sinks.len()).map(|i| file(i, "pklg")).collect();
    let received = judge::decode(stage, case, "received", &captures, &mut failures);
    let mut outcome = judge::judge(case, seconds, &left, sent.as_ref(), received.as_ref());
    if let Some(received) = &received {
        outcome.failures.extend(judge::locations(received, &setup.devices));
    }
    let sides = [sent.as_ref(), received.as_ref()];
    for special in case.special {
        special.check(&left, sides, &mut outcome);
    }
    if let Some(microphone) = &case.microphone {
        let (wrong, detail) = microphone.check(&left, sides, &recording);
        outcome.failures.extend(wrong);
        outcome.detail.extend(detail.map(|d| format!(" | {d}")));
    }
    outcome.failures.splice(0..0, failures);
    Ok(outcome)
}
