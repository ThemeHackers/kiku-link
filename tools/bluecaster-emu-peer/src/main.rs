//! The other side of BlueCaster's keyboard, mouse and file sharing: an
//! emulated device run by commands that reports exactly what it sent and
//! received, or the stand-in for the operating system on the shared adapter.
//!
//! - `args.rs`: the command line; `control.rs`: JSON lines over TCP
//! - `commands.rs`: the commands; `files.rs` has those that send and receive
//!   files, `central.rs` those of the PC's side
//! - `peer.rs`: the roles, and what happens to them
//! - `keys.rs`, `reports.rs`, `obex.rs`, `inbox.rs`, `broker.rs`: no Bluetooth
//! - `voice.rs`: the voice link and its tones
//!
//! A real adapter comes from `bluecaster-emu-usb`.
//!
//! docs/debug-peer.md describes how to use it.

#![forbid(unsafe_code)]

mod args;
mod arguments;
mod broker;
mod central;
mod commands;
mod control;
mod files;
mod inbox;
mod keys;
mod obex;
mod peer;
mod record;
mod reports;
mod voice;

use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Config, Host, Identity, transport, usbip};
use serde_json::{Map, Value};

use crate::args::{Args, Link};
use crate::commands::{Commands, Outcome, Runner};
use crate::control::Service;
use crate::peer::Peer;
use crate::voice::VoiceLink;

fn main() -> ExitCode {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{}", args::USAGE);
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

/// The runtime and the commands, as the control channel sees them
struct Served {
    runtime: Runtime<Peer>,
    runner: Runner,
}

impl Service for Served {
    fn run(&self, name: &str, arguments: Map<String, Value>, answer: Box<dyn FnOnce(Outcome) + Send>) {
        self.runner.run(name, arguments, answer);
    }

    fn listen(&self, client: Sender<String>) -> u64 {
        self.runtime.with(|peer, _| peer.record.listen(client))
    }

    fn stop_listening(&self, number: u64) {
        self.runtime.with(|peer, _| peer.record.stop_listening(number));
    }
}

fn run(args: Args) -> Result<(), String> {
    std::fs::create_dir_all(&args.files).map_err(|e| format!("{}: {e}", args.files.display()))?;
    let keys = args.keys.map_or(Ok(KeyStore::in_memory()), KeyStore::in_file)?;
    let capture = args.capture.map(|path| Capture::create(&path).map_err(|e| format!("{}: {e}", path.display())));
    // Before the adapter: a port that is taken should not cost it
    let listener = TcpListener::bind((args.listen.as_str(), args.control_port))
        .map_err(|e| format!("{}:{}: {e}", args.listen, args.control_port))?;

    let link = match &args.link {
        Link::Tcp(address) | Link::Packets(address) => transport::tcp(address).map_err(|e| e.to_string()),
        Link::UsbIp(address) => usbip::attach(address).map_err(|e| e.to_string()),
        Link::Usb(choice) => {
            let folder = args.firmware_dir.or_else(bluecaster_emu_usb::default_folder).unwrap_or_default();
            bluecaster_emu_usb::open(*choice, &folder, &mut |step| println!("adapter: {step}"))
        }
    };
    let link = link.map_err(|e| format!("{}: {e}", args.transport))?;
    let config = Config {
        name: args.name.clone(),
        class_of_device: peer::class_of_device(),
        pairing: args.pairing,
        identity: Identity::default(),
    };
    let mut peer = Peer::new(args.le_name, args.name);
    let (events, lines) = channel::<String>();
    peer.record.listen(events);
    let (speaker, voice_links) = channel::<u16>();
    peer.voice = VoiceLink::new(speaker);
    let runtime = Runtime::start(link, Host::new(config, keys), peer, capture.transpose()?)?;

    let speaking = runtime.clone();
    std::thread::spawn(move || voice::speak(&speaking, voice_links));
    let commands = Commands {
        runtime: runtime.clone(),
        pc_address: args.pc.map(|a| a.to_string()),
        files: args.files,
        trace: args.broker_trace,
        stand_in: matches!(args.link, Link::UsbIp(_) | Link::Packets(_)),
    };
    let (finished, wait) = channel();
    let service = Arc::new(Served { runtime: runtime.clone(), runner: Runner::new(commands, finished) });
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let address = runtime.with(|_, host| host.address());
    println!("READY {} control={}:{port} address={address}", args.transport, args.listen);
    std::thread::spawn(move || lines.into_iter().for_each(|line| println!("peer: {line}")));
    std::thread::spawn(move || control::serve(&listener, args.token.as_deref(), &service));

    let _ = wait.recv();
    // The answer to "quit" still has to go out
    std::thread::sleep(Duration::from_millis(100));
    runtime.close();
    Ok(())
}
