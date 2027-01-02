//! `bluecaster-lea-probe`: a Bluetooth adapter poses as LE Audio headphones
//! and records what a source (a phone, a PC, a USB dongle) sets up and sends.
//! See README.md.
//!
//! - `args.rs`: the command line; `log.rs`: the log, on screen and in a file
//! - `profile.rs`: the headphones it poses as
//! - `probe.rs`: its services, and what happens to them
//! - `ascs.rs`: the stream endpoints; `describe.rs`: what is written to them,
//!   in words
//! - `recorder.rs`: the audio of one stream, counted and in a file
//! - `keys.rs`, `layout.rs`: what is kept of paired sources
//! - `player.rs`, `output/`: the audio to hear

#![deny(unsafe_code)]

mod args;
mod ascs;
mod describe;
mod keys;
mod layout;
mod log;
mod output;
mod player;
mod probe;
mod profile;
mod recorder;

use std::process::ExitCode;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::transport::{self, Transport};
use bluecaster_emu_host::{Failure, Host, Reply};
use bluecaster_emu_usb::StreamSetup;

use crate::args::{Args, Link, Task};
use crate::keys::KeyFile;
use crate::layout::LayoutFile;
use crate::log::log;
use crate::player::Player;
use crate::probe::{Later, Probe};

/// How long the controller may take to answer
const ANSWER: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let done = match args::parse(std::env::args().skip(1)) {
        Ok(Task::Help) => {
            println!("{}", args::USAGE);
            Ok(())
        }
        Ok(Task::ListAudio) => output::list().map(|devices| {
            if devices.is_empty() {
                println!("This PC has no audio output.");
            }
            for (i, name) in devices.iter().enumerate() {
                println!("{i:3}  {name}");
            }
        }),
        Ok(Task::Probe(args)) => run(&args),
        Err(e) => {
            eprintln!("{e}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

enum Next {
    Do(Later),
    Stop,
}

fn run(args: &Args) -> Result<(), String> {
    let (next, waiting) = channel();
    let stop = next.clone();
    ctrlc::set_handler(move || _ = stop.send(Next::Stop)).map_err(|e| e.to_string())?;
    // All that can be refused comes before the adapter is taken
    let player = args.play.as_ref().map(Player::start).transpose()?;
    let folder_of_keys = args.keys.parent().filter(|p| !p.as_os_str().is_empty());
    for folder in [Some(args.out.as_path()), folder_of_keys].into_iter().flatten() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    log::to_file(&args.out.join("probe.log"))?;
    let keys = KeyFile::open(args.keys.clone())?;
    let layouts = LayoutFile::beside(&args.keys, &args.profile, args.microphone);
    let capture = args.out.join("hci.pklg");
    let capture = Capture::create(&capture).map_err(|e| format!("{}: {e}", capture.display()))?;

    log(&format!("opening {}", args.link));
    let transport = open(args)?;
    let probe = Probe::new(
        args,
        keys,
        layouts,
        player,
        Box::new(move |after, later| {
            // Whoever waits for these ends with the program
            let next = next.clone();
            std::thread::spawn(move || {
                std::thread::sleep(after);
                let _ = next.send(Next::Do(later));
            });
        }),
    );
    let runtime = Runtime::start(transport, Host::new(probe.config(), probe.key_store()?), probe, Some(capture))?;
    let ended = prepare(&runtime, args).and_then(|()| {
        runtime.with(|probe, host| probe.turn_on(host));
        serve(&runtime, args, &waiting)
    });
    runtime.with(|probe, _| probe.close());
    // The controller forgets its links, and advertises no more
    let _ = runtime.ask(ANSWER, |host| host.raw_command(&[0x03, 0x0C, 0]));
    runtime.close();
    ended
}

/// Learns what the controller is, and whether it can take LE Audio
fn prepare(runtime: &Runtime<Probe>, args: &Args) -> Result<(), String> {
    const READ_LOCAL_VERSION: [u8; 3] = [0x01, 0x10, 0];
    const LE_READ_LOCAL_FEATURES: [u8; 3] = [0x03, 0x20, 0];
    const LE_READ_BUFFER_SIZE_V2: [u8; 3] = [0x60, 0x20, 0];
    /// Core Vol 6 Part B, 4.6: isochronous streams as the peripheral
    const STREAMS: u32 = 29;
    let ask = |command: &[u8]| returned(runtime.ask(ANSWER, |host| host.raw_command(command)));
    let version = ask(&READ_LOCAL_VERSION).unwrap_or_default();
    // HCI version and revision, LMP version, company, LMP subversion
    let number = |at: usize| version.get(at..at + 2).map_or(0, |n| u16::from_le_bytes([n[0], n[1]]));
    let (company, subversion) = (number(4), number(6));
    let address = runtime.with(|_, host| host.address());
    log(&format!(
        "controller: company 0x{company:04X}, LMP subversion 0x{subversion:04X}, public address {}",
        keys::name_of(address)
    ));

    let features = ask(&LE_READ_LOCAL_FEATURES).unwrap_or_default();
    let features = features.get(..4).map_or(0, |f| u32::from_le_bytes([f[0], f[1], f[2], f[3]]));
    if features >> STREAMS & 1 == 0 {
        return Err("This Bluetooth adapter does not support LE Audio.".into());
    }
    let setup = StreamSetup::of(company);
    if let Some(setup) = setup {
        ask(setup.command).map_err(|e| format!("The adapter did not turn on LE Audio: {e}"))?;
    }
    // After those of LE: length and number of the buffers for ISO data
    let buffers = ask(&LE_READ_BUFFER_SIZE_V2).unwrap_or_default();
    let (length, count) = match buffers[..] {
        [_, _, _, low, high, count] => (u16::from_le_bytes([low, high]), usize::from(count)),
        _ => (0, 0),
    };
    if args.mic_fill.is_some() && (length <= 4 || count == 0) {
        return Err("This Bluetooth adapter cannot send LE Audio, so --mic-fill does not work with it.".into());
    }
    runtime.with(|probe, host| {
        if length > 4 {
            host.set_iso_packet_length(length);
        }
        probe.set_iso_buffers(length, count, setup.map_or(1, |s| s.queued));
    });
    Ok(())
}

/// What a command returned, after its status
fn returned(reply: Result<Reply, Failure>) -> Result<Vec<u8>, Failure> {
    match reply? {
        // Command Complete: its code and length, credits, the opcode, the
        // status
        Reply::Bytes(event) => match event[..] {
            [0x0E, _, _, _, _, 0, ref returned @ ..] => Ok(returned.to_vec()),
            [0x0E, _, _, _, _, status, ..] | [0x0F, _, status, ..] => Err(Failure::Status(status)),
            _ => Err(Failure::Other("invalid response".into())),
        },
        _ => Err(Failure::Other("no response".into())),
    }
}

fn open(args: &Args) -> Result<Transport, String> {
    let transport = match &args.link {
        Link::Tcp(address) => transport::tcp(address).map_err(|e| e.to_string()),
        // The system may take ISO data for ACL data, too
        Link::System(number) => open_system_adapter(*number).map(bluecaster_emu_usb::tell_streams_apart),
        Link::Usb(choice, _) => {
            let folder = args.firmware_dir.clone().or_else(bluecaster_emu_usb::default_folder).unwrap_or_default();
            bluecaster_emu_usb::open_for_streams(*choice, &folder, &mut |step| log(&format!("adapter: {step}")))
        }
    };
    transport.map_err(|e| format!("{}: {e}", args.link))
}

#[cfg(target_os = "linux")]
fn open_system_adapter(number: u16) -> Result<Transport, String> {
    use bluecaster_emu_host::user_channel::{self, Error};
    user_channel::open(number).map_err(|e| match e {
        Error::Permission => "Using this Bluetooth adapter requires root. Run the probe with sudo.".into(),
        Error::Missing => "There is no such adapter.".into(),
        Error::Busy => "The adapter is in use by another program. Close that program, then try again.".into(),
        Error::Blocked => "Bluetooth is blocked. Run \"rfkill unblock bluetooth\", then try again.".into(),
        e => e.to_string(),
    })
}

#[cfg(not(target_os = "linux"))]
fn open_system_adapter(_: u16) -> Result<Transport, String> {
    Err("hciN adapters are available only on Linux. Use --transport usb:VENDOR:PRODUCT.".into())
}

/// Does what is put off, and reports, until the user stops it or the adapter
/// is gone
fn serve(runtime: &Runtime<Probe>, args: &Args, waiting: &std::sync::mpsc::Receiver<Next>) -> Result<(), String> {
    /// How soon a lost adapter is noticed
    const LOOK: Duration = Duration::from_millis(500);
    let mut report = Instant::now() + args.stats_every;
    loop {
        let now = Instant::now();
        if now >= report {
            report = (report + args.stats_every).max(now);
            runtime.with(|probe, _| probe.report());
        }
        match waiting.recv_timeout(report.saturating_duration_since(now).min(LOOK)) {
            Ok(Next::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(Next::Do(Later::Feed(stream, interval))) => {
                let runtime = runtime.clone();
                // Its own thread: SDUs are due to the millisecond
                std::thread::spawn(move || {
                    let mut due = Instant::now();
                    while runtime.with(|probe, host| probe.feed(host, stream)) {
                        due += interval;
                        std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    }
                });
            }
            Ok(Next::Do(later)) => runtime.with(|probe, host| probe.act(host, later)),
            Err(RecvTimeoutError::Timeout) => {}
        }
        runtime.with(|probe, host| probe.look_at_link(host));
        if runtime.lost().is_some() {
            // The log says why
            return Err("The probe stopped because it lost the connection to the Bluetooth adapter.".into());
        }
    }
}
