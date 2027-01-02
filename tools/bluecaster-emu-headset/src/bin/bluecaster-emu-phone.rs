//! An emulated phone on a virtual adapter of `bluecaster-emu`, which plays a
//! recorded stream to BlueCaster. docs/emu-test-dev.md has more.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use bluecaster_emu_headset::headset::say;
use bluecaster_emu_headset::phone::{self, Phone, Plan, Replay};
use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Address, Host, transport};

const USAGE: &str = "\
bluecaster-emu-phone --transport tcp:HOST:PORT --target ADDRESS --replay FILE [options]

  --transport tcp:HOST:PORT  a virtual adapter of bluecaster-emu
  --target ADDRESS           BlueCaster's address
  --replay FILE              the stream to play, as bluecaster-emu-test records it. Several, in the
                             phone's order: the first one that BlueCaster has a sink for is played
  --delay SECONDS            starts to look for BlueCaster after this time (default: 0)
  --volume-at SECONDS        sets the volume to 64 of 127 at this time of the stream
  --lead-byte                puts a zero byte before the frames of each packet
  --clock-ppm N              the phone's clock is this much too fast (negative: too slow)
  --capture FILE             writes the phone's HCI traffic to a .pklg file, including addresses and keys

Prints READY, then one line per event. The last one is \"phone: done\" or \"phone: failed\".
It then stays connected until it is stopped.";

const VOLUME: u8 = 64;

struct Args {
    transport: String,
    capture: Option<PathBuf>,
    replays: Vec<PathBuf>,
    plan: Plan,
}

/// None: the usage was asked for
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let (mut transport, mut target, mut capture, mut replays) = (None, None, None, Vec::new());
    let (mut delay, mut volume, mut lead_byte, mut clock_ppm) = (Duration::ZERO, None, false, 0.0);
    let seconds = |text: &str| {
        let time = text.parse().ok().and_then(|s| Duration::try_from_secs_f64(s).ok());
        time.ok_or_else(|| format!("{text}: not a time in seconds"))
    };
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "--help" | "-h") {
            return Ok(None);
        }
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--transport" => {
                let given = value()?;
                let address = given.strip_prefix("tcp:").map(str::to_owned);
                transport = Some(address.ok_or_else(|| format!("{given}: expected tcp:HOST:PORT"))?);
            }
            "--target" => target = Some(value()?.parse::<Address>()?),
            "--replay" => replays.push(value()?.into()),
            "--delay" => delay = seconds(&value()?)?,
            "--volume-at" => volume = Some((seconds(&value()?)?, VOLUME)),
            "--lead-byte" => lead_byte = true,
            "--clock-ppm" => {
                let given = value()?;
                let ppm = given.parse().ok().filter(|ppm: &f64| ppm.abs() <= 1e5);
                clock_ppm = ppm.ok_or_else(|| format!("{given}: expected a number up to 100000"))?;
            }
            "--capture" => capture = Some(value()?.into()),
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    let transport = transport.ok_or("no --transport given")?;
    let target = target.ok_or("no --target given")?;
    if replays.is_empty() {
        return Err("no --replay given".into());
    }
    let plan = Plan { target, delay, replays: Vec::new(), volume, lead_byte, clock_ppm };
    Ok(Some(Args { transport, capture, replays, plan }))
}

fn read(path: &Path) -> Result<Replay, String> {
    let failed = |e: String| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(path).map_err(|e| failed(e.to_string()))?;
    serde_json::from_str(&text).map_err(|e| failed(e.to_string()))
}

fn run(args: Args) -> Result<(), String> {
    let mut plan = args.plan;
    plan.replays = args.replays.iter().map(|path| read(path)).collect::<Result<_, _>>()?;
    let capture = args.capture.map(|path| Capture::create(&path).map_err(|e| format!("{}: {e}", path.display())));
    let link = transport::tcp(&args.transport).map_err(|e| format!("{}: {e}", args.transport))?;
    let host = Host::new(phone::config(), KeyStore::in_memory());
    let runtime = Runtime::start(link, host, Phone::default(), capture.transpose()?)?;
    let address = runtime.with(|_, host| host.address());
    say(&format!("READY tcp:{} address={address}", args.transport));
    match phone::run(&runtime, &plan) {
        Ok(true) => say("phone: done"),
        Ok(false) => say("phone: failed"),
        Err(e) => say(&format!("phone: failed {e}")),
    }
    // The PC ends the link, or whoever started the phone ends it
    while runtime.lost().is_none() {
        std::thread::sleep(Duration::from_millis(200));
    }
    runtime.end_capture();
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read() {
        let of = |text: &str| parse(text.split_whitespace().map(str::to_owned));
        let least = "--transport tcp:127.0.0.1:1 --target 00:A2:D0:00:00:01 --replay a.json";
        let args = of(&format!("{least} --replay b.json --volume-at 2.5 --clock-ppm -500")).unwrap().unwrap();
        assert_eq!(args.replays, [PathBuf::from("a.json"), PathBuf::from("b.json")]);
        assert_eq!(args.plan.volume, Some((Duration::from_millis(2500), 64)));
        assert_eq!((args.plan.clock_ppm, args.plan.lead_byte), (-500.0, false));
        assert!(of("--help").unwrap().is_none());
        for more in ["--delay -1", "--delay", "--clock-ppm NaN", "--volume 3", "--target phone"] {
            assert!(of(&format!("{least} {more}")).is_err(), "{more}");
        }
        assert!(of("--transport tcp:127.0.0.1:1 --target 00:A2:D0:00:00:01").is_err());
    }
}
