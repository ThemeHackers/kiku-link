//! An emulated hearing aid (ASHA) on a virtual adapter of `bluecaster-emu`.
//! What it does is in `aid.rs`; docs/emu-test-dev.md says how it is used.

#![forbid(unsafe_code)]

mod aid;

use std::fs::File;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::control::Control;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Host, transport};
use serde_json::json;

use aid::{Aid, Description, Leave, Side};

const USAGE: &str = "\
bluecaster-emu-hearing-aid --transport tcp:HOST:PORT [options]

  --transport tcp:HOST:PORT  a virtual adapter of bluecaster-emu
  --control HOST:PORT        the control channel of bluecaster-emu, for the two options that need it
  --side left|right          which ear it is for (default: left)
  --pair                     there is one for the other ear, too
  --appears-after SECONDS    how long after READY it starts to advertise (not with --privacy)
  --privacy                  advertises with private addresses
  --new-address              takes a new private address when the PC's first scan ends (needs --control and --privacy)
  --late-new-address         the same soon after the PC's second scan started, which heard the old address by then
  --drop-first N             the PC's first N links end while they are being encrypted (needs --control)
  --leave-after SECONDS      how long after its start it goes away, once
  --away SECONDS             how long it cannot be found then (default: 3)
  --off-after-stop           it cannot be found any more after it played once
  --render-delay MS          how late it plays, as it says (default: 160)
  --out FILE                 writes the audio it gets, as G.722 without the sequence counters
  --capture FILE             writes its HCI traffic to a .pklg file, including addresses and keys

Prints READY and its address once it can be connected to, then one line per event.";

/// "Connection failed to be established": how a link ends that never worked
const NEVER_WORKED: u8 = 0x3E;
/// Longer than the 30 ms between two advertisements, and shorter than
/// BlueCaster takes to look at what its scan heard (100 ms)
const HEARD_ONCE: Duration = Duration::from_millis(40);
/// How often it looks whether something is due
const TICK: Duration = Duration::from_millis(20);
/// The PC's adapter is the first one of `bluecaster-emu`
const PC: u64 = 0;

#[derive(Debug, PartialEq, Eq)]
struct Args {
    transport: String,
    control: Option<String>,
    description: Description,
    new_address: bool,
    late_new_address: bool,
    drop_first: u32,
    appears_after: Option<u64>,
    leave_after: Option<u64>,
    away: u64,
    off_after_stop: bool,
    out: Option<PathBuf>,
    capture: Option<PathBuf>,
}

/// None: the usage was asked for
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let description = Description { side: Side::Left, pair: false, privacy: false, render_delay_ms: 160 };
    let mut parsed = Args {
        transport: String::new(),
        control: None,
        description,
        new_address: false,
        late_new_address: false,
        drop_first: 0,
        appears_after: None,
        leave_after: None,
        away: 3,
        off_after_stop: false,
        out: None,
        capture: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--transport" => {
                let transport = value()?;
                let address = transport.strip_prefix("tcp:");
                parsed.transport = address.ok_or_else(|| format!("{transport}: expected tcp:HOST:PORT"))?.into();
            }
            "--control" => parsed.control = Some(value()?),
            "--side" => {
                parsed.description.side = match value()?.as_str() {
                    "left" => Side::Left,
                    "right" => Side::Right,
                    other => return Err(format!("{other}: expected left or right")),
                }
            }
            "--pair" => parsed.description.pair = true,
            "--privacy" => parsed.description.privacy = true,
            "--new-address" => parsed.new_address = true,
            "--late-new-address" => parsed.late_new_address = true,
            "--drop-first" => parsed.drop_first = number(&value()?)?,
            "--appears-after" => parsed.appears_after = Some(number(&value()?)?),
            "--leave-after" => parsed.leave_after = Some(number(&value()?)?),
            "--away" => parsed.away = number(&value()?)?,
            "--off-after-stop" => parsed.off_after_stop = true,
            "--render-delay" => parsed.description.render_delay_ms = number(&value()?)?,
            "--out" => parsed.out = Some(value()?.into()),
            "--capture" => parsed.capture = Some(value()?.into()),
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    if parsed.transport.is_empty() {
        return Err("no --transport given".into());
    }
    let moves = parsed.new_address || parsed.late_new_address;
    if (moves || parsed.drop_first != 0) && parsed.control.is_none() {
        return Err("--new-address, --late-new-address and --drop-first need --control".into());
    }
    if moves && !parsed.description.privacy {
        return Err("--new-address and --late-new-address need --privacy".into());
    }
    if parsed.appears_after.is_some() && parsed.description.privacy {
        return Err("--appears-after: a private address is not known before".into());
    }
    Ok(Some(parsed))
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{text}: not a number it takes"))
}

fn run(args: Args) -> Result<(), String> {
    let failed = |path: &PathBuf, e: std::io::Error| format!("{}: {e}", path.display());
    let audio = args.out.as_ref().map(|path| File::create(path).map_err(|e| failed(path, e))).transpose()?;
    let capture = args.capture.as_ref().map(|path| Capture::create(path).map_err(|e| failed(path, e))).transpose()?;
    let link = transport::tcp(&args.transport).map_err(|e| format!("{}: {e}", args.transport))?;
    let host = Host::new(aid::config(&args.description), KeyStore::in_memory());
    let leave =
        args.leave_after.map(|after| Leave { after: Duration::from_secs(after), away: Duration::from_secs(args.away) });
    let runtime = Runtime::start(link, host, Aid::new(args.description, audio, leave, args.off_after_stop), capture)?;
    // Kept: the control channel ends with it
    let mut _control = None;
    if let Some(address) = &args.control {
        let told = runtime.clone();
        let mut new_address = args.new_address;
        let mut late_new_address = args.late_new_address;
        let mut scans = 0;
        let control = Control::connect(address, move |event| match event["event"].as_str() {
            Some("fault") if event["kind"] == "le_encryption_fails" => told.with(|aid, _| aid.dropped()),
            Some("le_scanning")
                if event["controller"] == PC && event["on"] == false && std::mem::take(&mut new_address) =>
            {
                told.with(|aid, host| aid.take_new_address(host));
            }
            Some("le_scanning") if event["controller"] == PC && event["on"] == true => {
                scans += 1;
                if scans == 2 && std::mem::take(&mut late_new_address) {
                    std::thread::sleep(HEARD_ONCE);
                    told.with(|aid, host| aid.take_new_address(host));
                }
            }
            _ => {}
        })?;
        if args.drop_first != 0 {
            // The central's adapter starts the encryption
            control.ask(&json!({
                "cmd": "install", "controller": PC, "kind": "le_encryption_fails",
                "reason": NEVER_WORKED, "ends_link": true, "times": args.drop_first,
            }))?;
        }
        _control = Some(control);
    }
    runtime.with(Aid::turn_on);
    let ready = |address| println!("READY tcp:{} address={address}", args.transport);
    if let Some(after) = args.appears_after {
        ready(runtime.with(|_, host| host.address()));
        std::thread::sleep(Duration::from_secs(after));
        runtime.with(Aid::appear);
    } else {
        ready(runtime.with(Aid::appear));
    }
    loop {
        // Its threads do the rest, until it is stopped
        std::thread::sleep(TICK);
        runtime.with(Aid::on_time);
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
        let of = |text: &str| parse(text.split_whitespace().map(str::to_owned));
        let text = "--transport tcp:127.0.0.1:1 --side right --pair --drop-first 2 --control c --leave-after 4";
        let args = of(text).unwrap().unwrap();
        assert_eq!((args.leave_after, args.away), (Some(4), 3));
        assert_eq!((args.transport.as_str(), args.drop_first), ("127.0.0.1:1", 2));
        assert_eq!((args.description.side, args.description.pair), (Side::Right, true));
        assert_eq!(of("--help"), Ok(None));
        for wrong in [
            "",
            "--transport usb:0",
            "--transport tcp:x --side both",
            "--transport tcp:x --drop-first 1",
            "--transport tcp:x --control c --new-address",
            "--transport tcp:x --control c --late-new-address",
            "--transport tcp:x --privacy --appears-after 1",
        ] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }
}
