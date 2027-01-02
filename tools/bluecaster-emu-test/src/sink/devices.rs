//! The emulated devices around BlueCaster: headphones, a second pair, a
//! phone, and the adapters of all of them.

use std::path::PathBuf;
use std::time::Duration;

use bluecaster_emu_headset::description::Description;

use crate::args::Options;
use crate::auracast::Listener;
use crate::process::{Command, Running};
use crate::stage::{self, DEVICE_START, Stage};
use crate::suites::codecs;
use crate::{BLUECASTER_ADDRESS, SINK_ADDRESS, replay};

/// BlueCaster's second adapter
pub const SECOND_ADDRESS: &str = "00:A2:D0:00:00:04";
const PHONE_ADDRESS: &str = "00:A2:D0:00:00:03";
const RECEIVER_ADDRESS: &str = "00:A2:D0:00:00:20";
pub const SECOND_HEADSET_ADDRESS: &str = "00:A2:D0:00:00:05";

/// A stream for the phone to play
#[derive(Debug, Clone)]
pub struct Recorded {
    file: PathBuf,
    pub seconds: f64,
    pub packets: usize,
}

/// Runs a case of the suite `codecs` and takes the stream out of what its
/// headphones captured. It must pass: nothing after it would tell more
pub fn record(stage: &Stage, source: &str, duration: u32) -> Result<Recorded, String> {
    let out = stage.out.join("source");
    let options = Options { out: out.clone(), duration, ..stage.options.clone() };
    let suite = codecs::suite(&options);
    let case = suite.cases.iter().find(|c| c.name == source).ok_or_else(|| format!("{source}: no such codec case"))?;
    let made = stage::run(&options, case);
    if let Some(failure) = made.failures.first() {
        return Err(format!("the codec case {source}, which makes the phone's stream, failed: {failure}"));
    }
    let mut stream = replay::read(&out.join(source).join("sink.pklg"))?;
    replay::even_out(&mut stream);
    let file = stage.out.join(format!("{source}.replay.json"));
    let text = serde_json::to_string(&stream).map_err(|e| e.to_string())?;
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    if stream.packets.is_empty() {
        return Err(format!("the codec case {source} made a stream without packets"));
    }
    Ok(Recorded { file, seconds: stream.seconds(), packets: stream.packets.len() })
}

#[derive(Debug, Clone, Default)]
pub struct Phone {
    /// In the order it prefers them
    pub streams: Vec<Recorded>,
    pub delay_s: f64,
    pub volume_at: Option<f64>,
    pub lead_byte: bool,
    pub clock_ppm: f64,
}

impl Phone {
    pub fn plays(streams: &[Recorded]) -> Phone {
        Phone { streams: streams.to_vec(), ..Phone::default() }
    }

    fn args(&self, target: &str) -> Vec<String> {
        let mut args = vec!["--target".to_string(), target.to_string()];
        args.extend(self.streams.iter().flat_map(|s| ["--replay".into(), s.file.to_string_lossy().into_owned()]));
        args.extend(["--delay".into(), self.delay_s.to_string()]);
        args.extend(self.volume_at.into_iter().flat_map(|at| ["--volume-at".into(), at.to_string()]));
        args.extend(self.lead_byte.then(|| "--lead-byte".into()));
        args.extend(["--clock-ppm".into(), self.clock_ppm.to_string()]);
        args
    }
}

/// Who is there. The headphones' logs are `sink.log` and `sink2.log`, the
/// phone's is `phone.log`; the captures are named the same
#[derive(Debug, Clone, Default)]
pub struct Around {
    pub headset: Option<Description>,
    pub second_headset: Option<Description>,
    pub phone: Option<Phone>,
    /// An Auracast receiver, whose log is `receiver.log`: the number of the
    /// SDU it tells a digest of
    pub receiver: Option<u32>,
    /// BlueCaster has a second adapter, which the phone plays to
    pub second_adapter: bool,
}

pub struct Devices {
    running: Vec<Running>,
    /// The address of the adapters' control channel
    pub control: String,
    port: u16,
    second_port: Option<u16>,
}

impl Devices {
    pub fn only(phone: Phone) -> Around {
        Around { phone: Some(phone), ..Around::default() }
    }

    pub fn with_headphones(phone: Option<Phone>) -> Around {
        Around { headset: Some(Description::default()), phone, ..Around::default() }
    }

    pub fn start(stage: &Stage, around: &Around) -> Result<Devices, String> {
        let mut addresses = vec![BLUECASTER_ADDRESS];
        addresses.extend(around.second_adapter.then_some(SECOND_ADDRESS));
        let first_device = addresses.len();
        addresses.extend(around.headset.as_ref().map(|_| SINK_ADDRESS));
        addresses.extend(around.second_headset.as_ref().map(|_| SECOND_HEADSET_ADDRESS));
        addresses.extend(around.phone.as_ref().map(|_| PHONE_ADDRESS));
        addresses.extend(around.receiver.map(|_| RECEIVER_ADDRESS));
        let adapters: Vec<String> = addresses.iter().map(|a| format!("{a} {}", stage::LE_AUDIO_ADAPTER)).collect();
        let adapters: Vec<&str> = adapters.iter().map(String::as_str).collect();
        let (controllers, ports, control) = stage.controlled(&adapters)?;
        let mut links = ports[first_device..].iter().map(|port| format!("tcp:127.0.0.1:{port}"));
        let mut next = || links.next().unwrap_or_default();
        let mut running = Vec::new();
        if let Some(headset) = &around.headset {
            running.push(stage.headset("sink", &next(), &control, headset)?);
        }
        if let Some(headset) = &around.second_headset {
            running.push(stage.headset("sink2", &next(), &control, headset)?);
        }
        if let Some(phone) = &around.phone {
            let target = if around.second_adapter { SECOND_ADDRESS } else { BLUECASTER_ADDRESS };
            let command = Command::new(&stage.options.phone)
                .args(["--transport", &next(), "--capture"])
                .args([stage.out.join("phone.pklg")])
                .args(phone.args(target));
            running.push(stage.programs.start_ready(&command, &stage.out.join("phone.log"), DEVICE_START)?.0);
        }
        if let Some(digest_of) = around.receiver {
            let port = *ports.last().ok_or("no adapter for the receiver")?;
            let listener =
                Listener { file: "receiver".into(), port, digest_of, follows: "", code: None, assisted: false };
            running.push(listener.start(stage)?.0);
        }
        running.push(controllers);
        Ok(Devices { running, control, port: ports[0], second_port: around.second_adapter.then(|| ports[1]) })
    }

    /// BlueCaster's adapter
    pub fn port(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn second_port(&self) -> String {
        format!("127.0.0.1:{}", self.second_port.unwrap_or_default())
    }

    /// Something of this run only, for names
    pub fn number(&self) -> u16 {
        self.port
    }

    pub fn stop(&mut self) {
        // What is on its way still arrives
        std::thread::sleep(Duration::from_millis(500));
        self.running.iter_mut().for_each(Running::stop);
    }
}
