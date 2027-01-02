//! An emulated Auracast receiver on a virtual adapter of `bluecaster-emu`.
//! What it does is in `receiver.rs`; docs/emu-test-dev.md says how it is used.

#![forbid(unsafe_code)]

mod announcement;
mod receiver;
mod scan_service;

use std::path::PathBuf;
use std::process::ExitCode;

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Config, Host, Identity, IoCapability, PairingRules, transport};

use receiver::{Description, Receiver};

const USAGE: &str = "\
bluecaster-emu-broadcast-sink --transport tcp:HOST:PORT [options]

  --transport tcp:HOST:PORT  a virtual adapter of bluecaster-emu, with isochronous buffers
  --name NAME                (default: Auracast sink)
  --follow ENDING            takes only a broadcast whose name ends so
  --code CODE                the Broadcast_Code of an encrypted broadcast
  --assisted                 plays what an assistant tells it to
  --digest-of N              tells a digest of the SDU with this sequence number (default: 300)
  --capture FILE             writes its HCI traffic to a .pklg file, including addresses and keys

Prints READY and its address once it listens, then one line per event.";

#[derive(Debug, PartialEq, Eq)]
struct Args {
    transport: String,
    description: Description,
    capture: Option<PathBuf>,
}

/// The characters, then zeros (Core Vol 3 Part C, 3.2.6)
fn code(text: &str) -> Result<[u8; 16], String> {
    let mut code = [0; 16];
    let place = code.get_mut(..text.len()).filter(|p| !p.is_empty());
    place.ok_or("--code: expected 1 to 16 bytes")?.copy_from_slice(text.as_bytes());
    Ok(code)
}

/// None: the usage was asked for
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let (mut transport, mut capture) = (None, None);
    let mut d = Description { name: "Auracast sink".into(), digest_of: 300, ..Description::default() };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--transport" => {
                let given = value()?;
                let address = given.strip_prefix("tcp:");
                transport = Some(address.ok_or_else(|| format!("{given}: expected tcp:HOST:PORT"))?.to_string());
            }
            "--name" => d.name = value()?,
            "--follow" => d.follows = Some(value()?),
            "--code" => d.code = Some(code(&value()?)?),
            "--assisted" => d.assisted = true,
            "--digest-of" => {
                let given = value()?;
                d.digest_of = given.parse().map_err(|_| format!("{given}: expected a sequence number"))?;
            }
            "--capture" => capture = Some(value()?.into()),
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    let transport = transport.ok_or("no --transport given")?;
    Ok(Some(Args { transport, description: d, capture }))
}

fn run(args: Args) -> Result<(), String> {
    let create = |path: &PathBuf| Capture::create(path).map_err(|e| format!("{}: {e}", path.display()));
    let capture = args.capture.as_ref().map(create).transpose()?;
    let link = transport::tcp(&args.transport).map_err(|e| format!("{}: {e}", args.transport))?;
    let config = Config {
        name: args.description.name.clone(),
        class_of_device: 0,
        pairing: PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true },
        identity: Identity::default(),
    };
    let host = Host::new(config, KeyStore::in_memory());
    let runtime = Runtime::start(link, host, Receiver::new(args.description), capture)?;
    let address = runtime.with(|receiver, host| {
        receiver.turn_on(host);
        host.address()
    });
    println!("READY tcp:{} address={address}", args.transport);
    // Its threads do the rest, until it is stopped
    loop {
        std::thread::park();
    }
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
    let Err(e) = run(args) else { return ExitCode::SUCCESS };
    eprintln!("{e}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read() {
        let of = |args: &[&str]| parse(args.iter().map(|a| a.to_string()));
        let args = of(&["--transport", "tcp:x", "--follow", " Front", "--code", "secret", "--digest-of", "900"]);
        let Args { transport, description: d, capture } = args.unwrap().unwrap();
        assert_eq!((transport.as_str(), d.follows.as_deref(), d.digest_of), ("x", Some(" Front"), 900));
        assert_eq!((d.code, d.assisted, capture), (Some(*b"secret\0\0\0\0\0\0\0\0\0\0"), false, None));
        assert!(of(&["--help"]).unwrap().is_none());
        for wrong in [
            &["--assisted"][..],
            &["--transport", "usb:0"],
            &["--transport", "tcp:x", "--code", "12345678901234567"],
            &["--transport", "tcp:x", "--code", ""],
            &["--transport", "tcp:x", "--digest-of", "-1"],
            &["--transport", "tcp:x", "--teleport"],
        ] {
            assert!(of(wrong).is_err(), "{wrong:?}");
        }
    }
}
