//! Emulated headphones on a virtual adapter of `bluecaster-emu`, which do what
//! a description file says. docs/emu-test-dev.md has more.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::channel;

use bluecaster_emu_headset::description::Description;
use bluecaster_emu_headset::headset::{self, Headset, say};
use bluecaster_emu_headset::jobs::{self, Adapters, Control};
use bluecaster_emu_headset::links;
use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Host, transport};

const USAGE: &str = "\
bluecaster-emu-headset --transport tcp:HOST:PORT [options]

  --transport tcp:HOST:PORT  a virtual adapter of bluecaster-emu
  --control HOST:PORT        the control channel of bluecaster-emu, for headphones that restart or drop an LE link
  --description FILE         what the headphones are and do, as JSON (default: every common codec, no faults)
  --keys FILE                where the headphones keep their pairings (default: in memory, until they are off)
  --capture FILE             writes the headphones' HCI traffic to a .pklg file, including addresses and keys

Prints READY once it can be connected to, then one line per event.";

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    transport: String,
    control: Option<String>,
    description: Option<PathBuf>,
    keys: Option<PathBuf>,
    capture: Option<PathBuf>,
}

/// None: the usage was asked for
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut parsed = Args::default();
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "--help" | "-h") {
            return Ok(None);
        }
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--transport" => {
                let transport = value()?;
                let address = transport.strip_prefix("tcp:");
                parsed.transport = address.ok_or_else(|| format!("{transport}: expected tcp:HOST:PORT"))?.into();
            }
            "--control" => parsed.control = Some(value()?),
            "--description" => parsed.description = Some(value()?.into()),
            "--keys" => parsed.keys = Some(value()?.into()),
            "--capture" => parsed.capture = Some(value()?.into()),
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    if parsed.transport.is_empty() { Err("no --transport given".into()) } else { Ok(Some(parsed)) }
}

fn run(args: Args) -> Result<(), String> {
    let description = match &args.description {
        Some(path) => {
            let failed = |e: String| format!("{}: {e}", path.display());
            let text = std::fs::read_to_string(path).map_err(|e| failed(e.to_string()))?;
            serde_json::from_str(&text).map_err(|e| failed(e.to_string()))?
        }
        None => Description::default(),
    };
    let capture = args.capture.map(|path| Capture::create(&path).map_err(|e| format!("{}: {e}", path.display())));
    let link = transport::tcp(&args.transport).map_err(|e| format!("{}: {e}", args.transport))?;
    let keys = args.keys.map_or_else(|| Ok(KeyStore::in_memory()), KeyStore::in_file)?;
    let host = Host::new(headset::config(&description), keys);
    let (sender, waiting) = channel();
    let runtime = Runtime::start(link, host, Headset::new(description, sender), capture.transpose()?)?;
    let faults = runtime.clone();
    let control = args.control.map(|address| {
        Control::connect(&address, move |kind, rule| faults.with(|headset, _| headset.on_fault(kind, rule)))
    });
    let adapters = Adapters::new(control.transpose()?);
    links::prepare(&runtime, &adapters)?;
    runtime.with(|headset, host| headset.turn_on(host));
    let address = runtime.with(|_, host| host.address());
    say(&format!("READY tcp:{} address={address}", args.transport));
    jobs::run(waiting, &runtime, &adapters);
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
        let args = of("--transport tcp:127.0.0.1:1 --control 127.0.0.1:2 --keys k.json").unwrap().unwrap();
        assert_eq!((args.transport.as_str(), args.control.as_deref()), ("127.0.0.1:1", Some("127.0.0.1:2")));
        assert_eq!(args.keys, Some("k.json".into()));
        assert_eq!(of("--help"), Ok(None));
        for wrong in ["", "--transport usb:0", "--transport", "--transport tcp:x --codecs sbc"] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }
}
