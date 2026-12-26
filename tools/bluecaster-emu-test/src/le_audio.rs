//! The test tone to emulated LE Audio headphones or earbuds
//! (`bluecaster-emu-le-headset`).
//!
//! - this file: what a case is, and how it runs
//! - `devices.rs`: the devices, from the arguments of `emu_le_audio_sink.py`
//! - `judge.rs`: what must be true of every stream
//! - `special.rs`: what only some cases look at

mod devices;
mod judge;
mod special;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bluecaster_emu_host::control::Control;

use crate::process::{Command, Exit, Running};
use crate::stage::{DEVICE_START, Outcome, Stage};
use crate::suites::codecs::strings;
use crate::tone::Tones;
use crate::{BLUECASTER_ADDRESS, read_text};

pub use special::Special;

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
    /// The devices, as arguments of `emu_le_audio_sink.py`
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
    pub special: &'static [Special],
}

/// What was left behind by a case
struct Left {
    /// BlueCaster's log
    bluecaster: String,
    /// The log of each device
    sinks: Vec<String>,
    /// The address each device advertised with first
    addresses: Vec<String>,
    /// The streams with SDUs that came too late: how many, and by how much at
    /// most
    late: Late,
}

/// By connection handle: how many SDUs, and the seconds of the worst
type Late = BTreeMap<u64, (u64, f64)>;

pub fn run(stage: &Stage, case: &LeAudioCase) -> Result<Outcome, String> {
    let first = once(stage, case)?;
    if stage.options.jobs > 1 || !judge::only_late(&first.failures) {
        return Ok(first);
    }
    // The machine held BlueCaster up for a few milliseconds. With more than
    // one job, every failed case runs again anyway
    let folder = stage.out.file_name().unwrap_or_default().to_string_lossy().into_owned();
    crate::runner::keep_first_try(&stage.options.out, &folder);
    std::fs::create_dir_all(&stage.out).map_err(|e| format!("{}: {e}", stage.out.display()))?;
    let mut again = once(stage, case)?;
    again.detail.push_str(" | second try, the first one had only late SDUs");
    Ok(again)
}

fn once(stage: &Stage, case: &LeAudioCase) -> Result<Outcome, String> {
    let setup = devices::setup(case.layout, case.sink)?;
    let own = format!("{BLUECASTER_ADDRESS} {}", setup.adapter);
    let adapters = [own].into_iter().chain(setup.devices.iter().map(|d| format!("{} {}", d.address, devices::ADAPTER)));
    let (mut controllers, ports, control) =
        stage.controlled(&adapters.collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>())?;
    let late = Arc::new(Mutex::new(Late::new()));
    let told = late.clone();
    let control = Control::connect(&control, move |event| {
        // Those of BlueCaster's adapter
        if event["event"] == "le_sdu_late" && event["controller"] == 0 {
            let mut late = told.lock().unwrap_or_else(|e| e.into_inner());
            let (count, worst) = late.entry(event["handle"].as_u64().unwrap_or_default()).or_default();
            *count += 1;
            *worst = worst.max(event["by"].as_f64().unwrap_or_default());
        }
    })?;
    for fault in &setup.faults {
        control.ask(fault)?;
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

    let start = |name: &str, seconds: u32, more: &[String]| {
        let adapter = format!("127.0.0.1:{}", ports[0]);
        let mut args = strings(&[&["--cli", "--hci-tcp", &adapter, "--le-audio", "-d", &addresses[0]]]);
        args.extend(addresses[1..].iter().flat_map(|a| ["--le-device".to_string(), a.clone()]));
        args.extend(["--test-tone".to_string(), "--duration".into(), seconds.to_string()]);
        args.extend_from_slice(more);
        // An agent finds its core by the instance
        let instance = format!("emu-le-{}", ports[0]);
        let agent = more.iter().any(|a| a == "--session-agent" || a == "--capture-agent");
        let env: &[(&str, &str)] = if agent { &[("BLUECASTER_INSTANCE", &instance)] } else { &[] };
        let mut core = stage.core(name, &stage.out.join("config"), &args, env)?;
        Ok::<Exit, String>(core.finish(Duration::from_secs(seconds.into()) + MORE))
    };
    let mut failures = Vec::new();
    if case.bond_first {
        let exit = start("first", BOND_SECONDS, &[])?;
        if !exit.ok() {
            failures.push(format!("the bonding run exited with {exit} (see first.log)"));
        }
    }
    let seconds = case.seconds.unwrap_or(stage.options.duration);
    let capture = stage.out.join("bluecaster.pklg");
    let mut more = strings(&[&["--hci-capture-keep", "audio", "--hci-capture", &capture.to_string_lossy()]]);
    more.extend(strings(&[case.args]));
    let exit = start("bluecaster", seconds, &more)?;
    sinks.iter_mut().for_each(Running::stop);
    controllers.stop();

    let late = late.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let left = Left {
        bluecaster: read_text(&stage.out.join("bluecaster.log")),
        sinks: (0..sinks.len()).map(|i| read_text(&file(i, "log"))).collect(),
        addresses,
        late,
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
    for special in case.special {
        special.check(&left, received.as_ref(), &mut outcome);
    }
    outcome.failures.splice(0..0, failures);
    Ok(outcome)
}
