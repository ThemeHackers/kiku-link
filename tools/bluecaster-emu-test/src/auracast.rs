//! Auracast: BlueCaster broadcasts its test tone, and emulated receivers
//! (`bluecaster-emu-broadcast-sink`) listen, one to each broadcast.
//!
//! Every receiver's capture is decoded: each stream must have its part of the
//! tone. The receivers also tell a digest of one SDU of every stream: the same
//! side of the tone must be the same data everywhere, the two sides must
//! differ. A case with `assisted` has more receivers. BlueCaster's assistants,
//! on a second adapter, tell each of them which stream to play.
//!
//! - this file: what a case is, and how it runs
//! - `judge.rs`: what must be true afterwards
//! - `sound.rs`: the tone in what the receivers got

pub mod judge;
pub mod sound;

use std::time::Duration;

use serde_json::json;

use crate::peer::cases::write;
use crate::process::{Command, Running};
use crate::sink::devices::SECOND_ADDRESS;
use crate::stage::{DEVICE_START, LE_AUDIO_ADAPTER, Outcome, Stage};
use crate::suites::codecs::strings;
use crate::watch::{Watch, again_if_late};
use crate::{BLUECASTER_ADDRESS, read_text};

/// What BlueCaster is told to call its broadcast
pub const NAME: &str = "BlueCaster test";
/// Front left and right, back left and right (Assigned Numbers, 6.12.1)
pub const FL: u32 = 0x01;
pub const FR: u32 = 0x02;
pub const BL: u32 = 0x10;
pub const BR: u32 = 0x20;

/// A run may take this much longer than it streams
const MORE: Duration = Duration::from_secs(120);

/// A stream: its location (0: it tells none) and the part of the tone it
/// carries, "L", "R", "M" for both, "S" of a subwoofer, "C" of a centre
pub type Stream = (u32, &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Broadcast {
    /// What its name has after [`NAME`]
    pub suffix: &'static str,
    pub rate: u32,
    pub octets: u32,
    pub streams: &'static [Stream],
    /// Of its subgroups; none: there is one, without a label
    pub labels: &'static [&'static str],
    /// The streams of each subgroup; none: all have as many
    pub sizes: &'static [usize],
}

impl Broadcast {
    /// How many streams each subgroup has
    fn subgroups(&self) -> Vec<usize> {
        let count = self.labels.len().max(1);
        if self.sizes.is_empty() { vec![self.streams.len() / count; count] } else { self.sizes.to_vec() }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AuracastCase {
    pub broadcasts: &'static [Broadcast],
    /// How often each SDU may be sent again
    pub retransmissions: u32,
    /// More arguments for BlueCaster
    pub args: &'static [&'static str],
    /// The Broadcast_Code
    pub code: Option<&'static str>,
    /// What BlueCaster's log must have
    pub logs: &'static [&'static str],
    /// The stream of the first broadcast that each assisted receiver is to play
    pub assisted: &'static [u8],
    /// It streams at least this long
    pub seconds: u32,
    /// The number of the SDU that is compared
    pub digest_of: u32,
}

/// A receiver of a case
pub struct Listener<'a> {
    /// Of its log and its capture
    pub file: String,
    /// The port of its adapter
    pub port: u16,
    pub digest_of: u32,
    pub follows: &'a str,
    pub code: Option<&'a str>,
    pub assisted: bool,
}

impl Listener<'_> {
    /// Returns its address, too
    pub fn start(&self, stage: &Stage) -> Result<(Running, String), String> {
        let mut args = strings(&[&["--transport", &format!("tcp:127.0.0.1:{}", self.port)]]);
        args.extend(["--name".to_string(), self.file.clone(), "--digest-of".into(), self.digest_of.to_string()]);
        if !self.follows.is_empty() {
            args.extend(["--follow".into(), self.follows.into()]);
        }
        args.extend(self.code.into_iter().flat_map(|code| ["--code".into(), code.into()]));
        args.extend(self.assisted.then(|| "--assisted".into()));
        let command = Command::new(&stage.options.broadcast_sink)
            .args(args)
            .args(["--capture"])
            .args([stage.out.join(format!("{}.pklg", self.file))]);
        let log = stage.out.join(format!("{}.log", self.file));
        let (running, ready) = stage.programs.start_ready(&command, &log, DEVICE_START)?;
        let address = ready.split_once("address=").ok_or(format!("the receiver said \"{ready}\""))?.1;
        Ok((running, address.to_string()))
    }
}

/// A broadcast goes through BlueCaster's service, which asks these
pub fn settings(stage: &Stage) -> Result<(), String> {
    // The Auracast volume ceiling defaults to a 20 % safety cap, which would
    // attenuate the test tone below these cases' content check. They verify
    // the broadcast audio at full scale, so turn the ceiling off (null); every
    // other dev_debug field keeps its default (DevDebug is #[serde(default)]).
    let settings = json!({
        "debug_mode": true,
        "le_audio_experimental": true,
        "dev_debug": {"auracast_volume_limit": null},
    });
    write(&stage.out.join("config/settings.json"), &settings.to_string())
}

pub fn run(stage: &Stage, case: &AuracastCase) -> Result<Outcome, String> {
    again_if_late(stage, || once(stage, case))
}

fn once(stage: &Stage, case: &AuracastCase) -> Result<Outcome, String> {
    let sinks: Vec<String> = (1..=case.broadcasts.len()).map(|n| format!("sink{n}")).collect();
    let receivers: Vec<String> = (1..=case.assisted.len()).map(|n| format!("receiver{n}")).collect();
    let mut adapters = vec![BLUECASTER_ADDRESS.to_string()];
    adapters.extend((!receivers.is_empty()).then(|| SECOND_ADDRESS.to_string()));
    let first = adapters.len();
    adapters.extend((0..sinks.len() + receivers.len()).map(|n| format!("00:A2:D0:00:00:{:02X}", 0x20 + n)));
    adapters.iter_mut().for_each(|a| *a = format!("{a} {LE_AUDIO_ADAPTER}"));
    let (mut controllers, ports, control) =
        stage.controlled(&adapters.iter().map(String::as_str).collect::<Vec<_>>())?;
    let watch = Watch::start(&control)?;

    let mut running = Vec::new();
    let mut addresses = Vec::new();
    for (i, file) in sinks.iter().chain(&receivers).enumerate() {
        let broadcast = case.broadcasts.get(i);
        let listener = Listener {
            file: file.clone(),
            port: ports[first + i],
            digest_of: case.digest_of,
            follows: broadcast.map_or("", |b| b.suffix),
            code: case.code,
            assisted: broadcast.is_none(),
        };
        let (listener, address) = listener.start(stage)?;
        running.push(listener);
        addresses.push(address);
    }

    settings(stage)?;
    let seconds = stage.options.duration.max(case.seconds);
    let capture = stage.out.join("bluecaster.pklg");
    let adapter = format!("127.0.0.1:{}", ports[0]);
    let mut args = strings(&[
        &["--cli", "--hci-tcp", &adapter, "--auracast", NAME, "--test-tone", "--duration", &seconds.to_string()],
        &["--hci-capture-keep", "audio", "--hci-capture", &capture.to_string_lossy()],
        case.args,
    ]);
    args.extend(case.code.into_iter().flat_map(|code| ["--auracast-code".into(), code.into()]));
    if !receivers.is_empty() {
        args.extend(["--assist-hci-tcp".into(), format!("127.0.0.1:{}", ports[1])]);
    }
    let told = addresses[sinks.len()..].iter().zip(case.assisted);
    args.extend(told.flat_map(|(address, stream)| ["--assist".into(), format!("{address}={stream}")]));
    let mut core = stage.core("bluecaster", &stage.out.join("config"), &args, &[])?;
    let exit = core.finish(Duration::from_secs(seconds.into()) + MORE);
    // The receivers still notice the end
    std::thread::sleep(Duration::from_millis(500));
    running.iter_mut().for_each(Running::stop);
    controllers.stop();

    let logs = |files: &[String]| files.iter().map(|f| read_text(&stage.out.join(format!("{f}.log")))).collect();
    let left = judge::Left {
        sinks: logs(&sinks),
        receivers: logs(&receivers),
        bluecaster: read_text(&stage.out.join("bluecaster.log")),
        noted: watch.noted(),
    };
    let mut outcome = judge::judge(case, seconds, &left);
    sound::judge(stage, case, &mut outcome);
    if !exit.ok() {
        outcome.failures.insert(0, format!("BlueCaster exited with {exit} (see bluecaster.log)"));
    }
    Ok(outcome)
}
