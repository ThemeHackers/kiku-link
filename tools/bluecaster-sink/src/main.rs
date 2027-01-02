//! `bluecaster-sink`: see the library, and README.md

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver as Waiting, RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::transport::{self, Transport};
use bluecaster_emu_host::{Failure, Host, Reply};
use bluecaster_sink::args::{self, Args};
use bluecaster_sink::codecs::{Codec, LDAC_LEAST_MTU};
use bluecaster_sink::decode;
use bluecaster_sink::keys::KeyFile;
use bluecaster_sink::report::{self, CsvFile, log};
use bluecaster_sink::server::{self, Receiver, Server};
use bluecaster_sink::sink::{self, Radio, Sink};
use serde_json::Value;

/// How long the controller may take to say something of the link
const ANSWER: Duration = Duration::from_secs(2);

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
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &Args) -> Result<(), String> {
    let (stop, stopped) = channel();
    ctrlc::set_handler(move || _ = stop.send(())).map_err(|e| e.to_string())?;
    // All that can be refused comes before the adapter is taken
    let keys = KeyFile::open(key_file(args)?)?;
    let failed = |path: &PathBuf, e: std::io::Error| format!("{}: {e}", path.display());
    let mut csv = args.csv.as_ref().map(|p| CsvFile::open(p).map_err(|e| failed(p, e))).transpose()?;
    let sockets = server::listen(&args.bind, args.port).map_err(|e| format!("{}:{}: {e}", args.bind, args.port))?;
    let port = sockets.0.local_addr().map_err(|e| e.to_string())?.port();
    let capture = args.capture.as_ref().map(|p| Capture::create(p).map_err(|e| failed(p, e))).transpose()?;

    let (adapter, transport) = open(args)?;
    let host_name = host_name();
    let name = args.name.clone().unwrap_or_else(|| format!("BlueCaster Sink ({host_name})"));
    let host = Host::new(sink::config(&name), KeyStore::in_memory()).without_le();
    let sink = Sink::new(args, name.clone(), host_name, adapter.clone(), keys);
    let runtime = Runtime::start(transport, host, sink, capture)?;
    runtime.with(|sink, host| sink.turn_on(host, port));
    let address = runtime.with(|sink, _| sink.address());
    let server = Server::start(sockets, Arc::new(OverNetwork(runtime.clone())));
    runtime.with(|_, host| host.set_scan(true, args.discoverable));

    let system = args.transport.is_none();
    log(&format!(
        "adapter {adapter} {address} \"{name}\"{}",
        if system { " (taken from the system until exit)" } else { "" }
    ));
    say_codecs(args);
    log(&format!(
        "statistics: TCP {}:{port}, discovery: UDP {port} (BlueCaster finds this PC on the local network)",
        args.bind
    ));
    log("waiting for BlueCaster to connect... (Ctrl+C to stop)");
    let ended = measure(&runtime, &server, &mut csv, &stopped);
    runtime.with(|sink, _| sink.close());
    runtime.close();
    if system {
        log(&format!("{adapter} returned to the system"));
    }
    ended
}

fn say_codecs(args: &Args) {
    let names: Vec<&str> = args.codecs.iter().map(|c| c.name()).collect();
    log(&format!("A2DP sink: {}; L2CAP MTU {}", names.join(", "), args.mtu));
    let how = |c: &Codec| format!("{} {}", c.name(), if decode::is_available(*c) { "decoded" } else { "headers only" });
    log(&format!("analysis: {}", args.codecs.iter().map(how).collect::<Vec<_>>().join(", ")));
    if args.codecs.contains(&Codec::Ldac) && args.mtu < LDAC_LEAST_MTU {
        log(&format!(
            "warning: LDAC needs an MTU of at least {LDAC_LEAST_MTU}; BlueCaster cannot stream LDAC with {}",
            args.mtu
        ));
    }
}

/// The adapter's name and the way to it
fn open(args: &Args) -> Result<(String, Transport), String> {
    match &args.transport {
        Some(address) => {
            let transport = transport::tcp(address).map_err(|e| format!("{address}: {e}"))?;
            Ok((format!("tcp:{address}"), transport))
        }
        None => open_adapter(args.adapter.as_deref()),
    }
}

/// The number of hciN
#[cfg(any(target_os = "linux", test))]
fn adapter_number(name: &str) -> Option<u16> {
    name.strip_prefix("hci").filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
}

#[cfg(target_os = "linux")]
fn open_adapter(name: Option<&str>) -> Result<(String, Transport), String> {
    use bluecaster_emu_host::user_channel::{self, Error};
    let number = match name {
        Some(name) => adapter_number(name).ok_or_else(|| format!("--adapter: expected hciN, got {name}"))?,
        None => {
            let entries = std::fs::read_dir("/sys/class/bluetooth").into_iter().flatten().flatten();
            let numbers = entries.filter_map(|e| adapter_number(e.file_name().to_str()?));
            numbers.min().ok_or("No Bluetooth adapter found.")?
        }
    };
    let transport = user_channel::open(number).map_err(|e| match e {
        Error::Permission => "Using the Bluetooth adapter needs root: run the receiver with sudo.".to_string(),
        Error::Missing => format!("There is no adapter hci{number}."),
        Error::Busy => format!("hci{number} is in use by another program. Close that program, then try again."),
        Error::Blocked => "Bluetooth is blocked. Run \"rfkill unblock bluetooth\", then try again.".to_string(),
        e => format!("hci{number}: {e}"),
    })?;
    Ok((format!("hci{number}"), transport))
}

#[cfg(not(target_os = "linux"))]
fn open_adapter(_: Option<&str>) -> Result<(String, Transport), String> {
    Err("Real Bluetooth adapters work on Linux only. On other systems, use a virtual adapter with --transport.".into())
}

/// By default next to the program. The file had another name once
fn key_file(args: &Args) -> Result<PathBuf, String> {
    if let Some(path) = &args.keys {
        return Ok(path.clone());
    }
    let program = std::env::current_exe().map_err(|e| format!("Could not find the folder of this program: {e}"))?;
    let path = program.with_file_name("bluecaster_sink_keys.json");
    let old = program.with_file_name("a2dpwb_sink_keys.json");
    Ok(if !path.exists() && old.exists() && std::fs::rename(&old, &path).is_err() { old } else { path })
}

fn host_name() -> String {
    #[cfg(unix)]
    let name = rustix::system::uname().nodename().to_string_lossy().into_owned();
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    name
}

struct OverNetwork(Runtime<Sink>);

impl Receiver for OverNetwork {
    fn about(&self) -> Value {
        self.0.with(|sink, _| sink.about())
    }

    fn on_message(&self, message: &Value) {
        self.0.with(|sink, host| sink.on_message(host, message));
    }
}

/// Reports every second until the user stops it, or the adapter is gone
fn measure(
    runtime: &Runtime<Sink>,
    server: &Server,
    csv: &mut Option<CsvFile>,
    stopped: &Waiting<()>,
) -> Result<(), String> {
    let second = Duration::from_secs(1);
    let mut next = Instant::now() + second;
    loop {
        match stopped.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return Ok(()),
        }
        if let Some(why) = runtime.lost() {
            return Err(why);
        }
        next = (next + second).max(Instant::now());
        if let Some(link) = runtime.with(|sink, _| sink.first_link()) {
            let radio = ask_radio(runtime, link);
            // It may be gone by now
            runtime.with(|sink, _| {
                if sink.first_link() == Some(link) {
                    sink.radio = radio;
                }
            });
        }
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        let (report, radio) = runtime.with(|sink, host| (sink.second(host, time), sink.radio.clone()));
        server.send(&report.message);
        let Some(stream) = report.stream else { continue };
        log(&report::line(&stream, radio.rssi, radio.afh_channels));
        if let Some(Err(e)) = csv.as_mut().map(|c| c.write(&stream, radio.rssi)) {
            log(&format!("warning: could not write the CSV file: {e}"));
        }
    }
}

fn ask_radio(runtime: &Runtime<Sink>, link: u16) -> Radio {
    // Read RSSI and Read AFH Channel Map (Core Vol 4 Part E, 7.5.4, 7.5.3)
    const RSSI: u16 = 0x1405;
    const AFH: u16 = 0x1406;
    let ask = |opcode: u16| {
        let command = [&opcode.to_le_bytes()[..], &[2], &link.to_le_bytes()].concat();
        returned(runtime.ask(ANSWER, |host| host.raw_command(&command)))
    };
    let mut radio = Radio::default();
    match ask(RSSI).map(|r| r.get(2).map(|rssi| *rssi as i8)) {
        Ok(rssi) => radio.rssi = rssi,
        Err(e) => radio.rssi_note = Some(format!("Read RSSI failed: {e}")),
    }
    radio.afh_channels = ask(AFH).ok().and_then(|r| hopping_channels(&r));
    radio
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

/// From the link's handle, the mode, and a map of 79 channels
fn hopping_channels(returned: &[u8]) -> Option<u32> {
    let (mode, map) = (*returned.get(2)?, returned.get(3..13)?);
    if mode != 1 {
        return Some(79);
    }
    // The last bit stands for no channel
    Some(map.iter().map(|b| b.count_ones()).sum::<u32>() - u32::from(map[9] >> 7))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_counted() {
        let map = |mode: u8, last: u8| [&[1, 0, mode][..], &[0xFF; 9], &[last]].concat();
        assert_eq!(hopping_channels(&map(1, 0x7F)), Some(79));
        assert_eq!(hopping_channels(&map(1, 0xFF)), Some(79));
        assert_eq!(hopping_channels(&map(1, 0)), Some(72));
        assert_eq!(hopping_channels(&map(0, 0)), Some(79));
        assert_eq!(hopping_channels(&[1, 0]), None);
    }

    #[test]
    fn answers_are_told_from_refusals() {
        let of = |event: &[u8]| returned(Ok(Reply::Bytes(event.to_vec())));
        assert_eq!(of(&[0x0E, 7, 1, 5, 0x14, 0, 1, 0, 0xF6]), Ok(vec![1, 0, 0xF6]));
        assert_eq!(of(&[0x0E, 4, 1, 5, 0x14, 2]), Err(Failure::Status(2)));
        assert_eq!(of(&[0x0F, 4, 1, 1, 5, 0x14]), Err(Failure::Status(1)));
    }

    #[test]
    fn adapters_have_numbers() {
        assert_eq!(
            ["hci0", "hci12", "hci", "hci0:1", "usb0"].map(adapter_number),
            [Some(0), Some(12), None, None, None]
        );
    }
}
