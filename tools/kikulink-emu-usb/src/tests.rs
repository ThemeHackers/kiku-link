//! The loaders of bt-chips on a scripted adapter that can leave USB. The
//! chips answer as those in bt-chips' own tests; the firmware is made up.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind};
use std::rc::Rc;
use std::time::Duration;

use bt_chips::bringup::sim::{SimController, command_complete, opcode, params, vendor_event};
use bt_chips::bringup::{ControlRequest, FileReader};
use bt_chips::{intel, qualcomm, realtek_common};

use crate::bring_up::{Adapter, Bus, GONE, Need, Waits, bring_up};

const READ_LOCAL_VERSION: u16 = 0x1001;

/// The adapter and what became of it
struct Port {
    chip: Box<dyn SimController>,
    /// This command is the last it gets before it leaves USB. It still
    /// carries it out.
    leaves_at: Option<u16>,
    /// It does so again after it came back
    leaves_again: bool,
    /// Leaving, it fails the transfer like any other error
    leaves_in_silence: bool,
    /// How often it cannot be opened after it left
    away: usize,
    /// Fails this command
    fails_at: Option<u16>,
    opened: usize,
    left: usize,
    bootloader: bool,
    commands: Vec<u16>,
    controls: usize,
}

impl Port {
    fn with(chip: impl SimController + 'static) -> Rc<RefCell<Port>> {
        Rc::new(RefCell::new(Port {
            chip: Box::new(chip),
            leaves_at: None,
            leaves_again: false,
            leaves_in_silence: false,
            away: 0,
            fails_at: None,
            opened: 0,
            left: 0,
            bootloader: false,
            commands: Vec::new(),
            controls: 0,
        }))
    }
}

struct FakeBus(Rc<RefCell<Port>>);

struct FakeAdapter {
    port: Rc<RefCell<Port>>,
    /// Which one it is, of those that came back
    number: usize,
    events: VecDeque<Vec<u8>>,
}

impl Bus for FakeBus {
    type Adapter = FakeAdapter;

    fn open(&mut self) -> io::Result<FakeAdapter> {
        let mut port = self.0.borrow_mut();
        if port.left > 0 && port.away > 0 {
            port.away -= 1;
            return Err(io::Error::new(ErrorKind::NotFound, "no such Bluetooth adapter"));
        }
        port.opened += 1;
        port.bootloader = false;
        Ok(FakeAdapter { port: self.0.clone(), number: port.left, events: VecDeque::new() })
    }
}

impl FakeAdapter {
    fn there(&self) -> io::Result<()> {
        if self.port.borrow().left == self.number { Ok(()) } else { Err(GONE.into()) }
    }

    fn send(&mut self, bytes: &[u8], bulk: bool) -> io::Result<()> {
        self.there()?;
        let mut port = self.port.borrow_mut();
        let op = opcode(bytes);
        port.commands.push(op);
        if port.fails_at == Some(op) {
            return Err(io::Error::other("stalled"));
        }
        let events = if bulk { port.chip.bulk_command(bytes) } else { port.chip.command(bytes) };
        if port.leaves_at == Some(op) {
            port.left += 1;
            if !port.leaves_again {
                port.leaves_at = None;
            }
            return if port.leaves_in_silence { Err(io::Error::other("a device failure")) } else { Ok(()) };
        }
        // The bulk pipe's answers would be taken for data
        assert!(!bulk || port.bootloader || events.is_empty());
        self.events.extend(events);
        Ok(())
    }
}

impl Adapter for FakeAdapter {
    fn id(&self) -> (u16, u16) {
        (0x1209, 0x0001)
    }

    fn command(&mut self, command: &[u8]) -> io::Result<()> {
        self.send(command, false)
    }

    fn data(&mut self, data: &[u8]) -> io::Result<()> {
        self.send(data, true)
    }

    fn control(&mut self, request: &ControlRequest) -> io::Result<Vec<u8>> {
        self.there()?;
        let mut port = self.port.borrow_mut();
        port.controls += 1;
        port.chip.control(request).map_err(io::Error::other)
    }

    fn event(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        self.there()?;
        let event = self.events.pop_front();
        if event.is_none() {
            std::thread::sleep(timeout);
        }
        Ok(event)
    }

    fn set_bootloader(&mut self, on: bool) {
        self.port.borrow_mut().bootloader = on;
    }
}

type Files = HashMap<&'static str, Vec<u8>>;

fn reader(files: &Files) -> FileReader {
    let files = files.clone();
    Box::new(move |name| files.get(name).cloned())
}

fn realtek(files: &Files) -> Need {
    Need::Loader(Box::new(realtek_common::Loader::new(reader(files), Default::default())))
}

fn intel(files: &Files) -> Need {
    Need::Loader(Box::new(intel::Loader::new(reader(files))))
}

const WAITS: Waits = Waits {
    load: Duration::from_secs(30),
    back: Duration::from_millis(1500),
    leave: Duration::from_millis(1),
    answer: Duration::from_millis(1),
};

/// Brings the adapter up: whether it is open now, and what was told
fn start(port: &Rc<RefCell<Port>>, need: impl Fn() -> Need) -> (Result<(), String>, Vec<String>) {
    let mut told = Vec::new();
    let result = bring_up(&mut FakeBus(port.clone()), &mut |_| need(), WAITS, &mut |line| told.push(line.to_owned()));
    (result.map(|adapter| adapter.there().unwrap()), told)
}

// ---- Realtek: everything on the control pipe ----

const READ_ROM_VERSION: u16 = 0xFC6D;
const DOWNLOAD: u16 = 0xFC20;

/// An RTL8761BU
#[derive(Default)]
struct Rtl8761bu {
    running: bool,
    /// Does not answer this command
    silent_at: Option<u16>,
}

impl SimController for Rtl8761bu {
    fn command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        let op = opcode(command);
        if self.silent_at == Some(op) {
            return Vec::new();
        }
        let answer = match op {
            READ_LOCAL_VERSION => {
                let [revision, subversion]: [u16; 2] = if self.running { [0xDFC6, 0xD922] } else { [0x000B, 0x8761] };
                let ([a, b], [c, d]) = (revision.to_le_bytes(), subversion.to_le_bytes());
                vec![0x0A, a, b, 0x0A, 0x5D, 0, c, d]
            }
            READ_ROM_VERSION => vec![1],
            // The key ID
            0xFC61 => vec![0, 0],
            DOWNLOAD => {
                let index = params(command)[0];
                self.running = index & 0x80 != 0;
                vec![index]
            }
            other => panic!("command {other:04X}"),
        };
        vec![command_complete(op, 0, &answer)]
    }
}

/// One patch, for ROM version 1 of project 14
fn rtl8761bu_files() -> Files {
    let patch = [0xA5; 700];
    let mut file = b"Realtech".to_vec();
    file.extend([0x22, 0xD9, 0xC6, 0xDF]);
    file.extend(1u16.to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend((patch.len() as u16).to_le_bytes());
    file.extend(22u32.to_le_bytes());
    file.extend(patch);
    // The project, and the end; both are read backwards
    file.extend([0xFF, 14, 1, 0, 0x51, 0x04, 0xFD, 0x77]);
    [("rtl8761bu_fw.bin", file)].into()
}

#[test]
fn realtek_firmware_is_loaded_once() {
    let port = Port::with(Rtl8761bu::default());
    let files = rtl8761bu_files();
    let (result, told) = start(&port, || realtek(&files));
    assert_eq!(result, Ok(()));
    assert_eq!(told.last().unwrap(), "Realtek firmware: rtl8761bu_fw.bin loaded");
    assert!(told.contains(&"Realtek firmware: download".to_owned()), "{told:?}");
    let downloads = |port: &Port| port.commands.iter().filter(|op| **op == DOWNLOAD).count();
    assert_eq!(downloads(&port.borrow()), 3);

    // The next program that opens it: even without the file
    port.borrow_mut().commands.clear();
    let (result, told) = start(&port, || realtek(&Files::new()));
    assert_eq!(result, Ok(()));
    assert_eq!(told.last().unwrap(), "Realtek firmware: already running");
    assert_eq!(port.borrow().commands, [READ_LOCAL_VERSION]);
}

#[test]
fn a_missing_file_is_named() {
    let port = Port::with(Rtl8761bu::default());
    let (result, _) = start(&port, || realtek(&Files::new()));
    let why = result.unwrap_err();
    assert!(why.contains("rtl8761bu_fw.bin is missing"), "{why}");
    assert!(why.contains("--firmware-dir"), "{why}");
    assert!(!port.borrow().commands.contains(&DOWNLOAD));

    let port = Port::with(Ax210::default());
    let why = start(&port, || intel(&Files::new())).0.unwrap_err();
    assert!(why.contains("ibt-0040-0041.sfi") && why.contains("ibt-0040-0041.ddc"), "{why}");
    assert_eq!(port.borrow().left, 0);
}

#[test]
fn an_adapter_that_leaves_usb_is_opened_again() {
    for (silent, away) in [(false, 0), (true, 0), (false, 2)] {
        let port = Port::with(Rtl8761bu::default());
        // On the way: the firmware is loaded again, as the chip still has none
        {
            let mut port = port.borrow_mut();
            (port.leaves_at, port.leaves_in_silence, port.away) = (Some(DOWNLOAD), silent, away);
        }
        let files = rtl8761bu_files();
        let (result, told) = start(&port, || realtek(&files));
        assert_eq!(result, Ok(()), "{told:?}");
        assert_eq!(told.last().unwrap(), "Realtek firmware: rtl8761bu_fw.bin loaded");
        assert_eq!((port.borrow().opened, port.borrow().left), (2, 1));
    }
}

#[test]
fn an_adapter_that_does_not_stay_is_given_up() {
    let port = Port::with(Rtl8761bu::default());
    (port.borrow_mut().leaves_at, port.borrow_mut().away) = (Some(DOWNLOAD), usize::MAX);
    let files = rtl8761bu_files();
    let why = start(&port, || realtek(&files)).0.unwrap_err();
    assert!(why.contains("could not be reopened"), "{why}");
    assert_eq!(port.borrow().opened, 1);

    let port = Port::with(Rtl8761bu::default());
    (port.borrow_mut().leaves_at, port.borrow_mut().leaves_again) = (Some(DOWNLOAD), true);
    let why = start(&port, || realtek(&files)).0.unwrap_err();
    assert!(why.contains("keeps disconnecting from USB"), "{why}");
    assert_eq!(port.borrow().left, 3);
}

#[test]
fn a_download_that_fails_tells_where() {
    let files = rtl8761bu_files();
    let port = Port::with(Rtl8761bu::default());
    port.borrow_mut().fails_at = Some(DOWNLOAD);
    let why = start(&port, || realtek(&files)).0.unwrap_err();
    assert!(why.contains("stalled"), "{why}");

    // The loader's own timer: 2 s
    let port = Port::with(Rtl8761bu { silent_at: Some(READ_ROM_VERSION), ..Default::default() });
    let why = start(&port, || realtek(&files)).0.unwrap_err();
    assert!(why.contains("\"version\"") && why.contains("no answer"), "{why}");
    assert_eq!(port.borrow().opened, 1);

    // A loader that would take for ever
    let port = Port::with(Rtl8761bu { silent_at: Some(DOWNLOAD), ..Default::default() });
    let waits = Waits { load: Duration::from_millis(50), ..WAITS };
    let result = bring_up(&mut FakeBus(port), &mut |_| realtek(&files), waits, &mut |_| {});
    assert!(result.err().unwrap().contains("timed out while loading"));
}

// ---- Intel: the download on the bulk pipe ----

const SECURE_SEND: u16 = 0xFC09;
const INTEL_RESET: u16 = 0xFC01;
const WRITE_DDC: u16 = 0xFC8B;

/// An AX210: a bootloader until its firmware is started
#[derive(Default)]
struct Ax210 {
    running: bool,
    sent: usize,
    /// The result of the bootloader's check of the image
    result: u8,
}

impl SimController for Ax210 {
    fn command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        let op = opcode(command);
        match op {
            0xFC05 => {
                let image = if self.running { intel::IMG_OPERATIONAL } else { intel::IMG_BOOTLOADER };
                let fields: [(u8, &[u8]); 5] = [
                    (0x10, &0x400u32.to_le_bytes()),
                    (0x11, &0x410u32.to_le_bytes()),
                    (0x12, &0x0017_3700u32.to_le_bytes()),
                    (0x1C, &[image]),
                    (0x2F, &[1]),
                ];
                let answer = fields.iter().flat_map(|(kind, value)| [&[*kind, value.len() as u8], *value].concat());
                vec![command_complete(op, 0, &answer.collect::<Vec<u8>>())]
            }
            INTEL_RESET => {
                self.running = true;
                vec![vendor_event(&[0x02, 0, 1, 0, 0, 0, 0])]
            }
            _ => vec![command_complete(op, 0, &[])],
        }
    }

    fn bulk_command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!(opcode(command), SECURE_SEND);
        self.sent += 1;
        let mut events = vec![command_complete(SECURE_SEND, 0, &[])];
        if self.sent == image().commands.len() {
            events.push(vendor_event(&[0x06, self.result, 0x09, 0xFC, 0]));
        }
        events
    }
}

/// Two headers, then the commands that name the boot address
fn sfi() -> Vec<u8> {
    let mut file = vec![0; 964];
    file[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    file[644] = 0x06;
    file[652..656].copy_from_slice(&0x0002_0000u32.to_le_bytes());
    file.extend([0x0E, 0xFC, 7, 0, 8, 4, 0, 0x0A, 0x22, 0x15]);
    file.extend([0x02, 0xFC, 3, 0, 0, 0]);
    file
}

fn image() -> intel::Image {
    intel::parse_sfi(&sfi(), 0x17, 1).unwrap()
}

fn ax210_files() -> Files {
    [("ibt-0040-0041.sfi", sfi()), ("ibt-0040-0041.ddc", vec![3, 1, 0, 0xAA])].into()
}

#[test]
fn intel_firmware_goes_over_the_bulk_pipe() {
    let port = Port::with(Ax210::default());
    let files = ax210_files();
    let (result, told) = start(&port, || intel(&files));
    assert_eq!(result, Ok(()), "{told:?}");
    assert!(told.last().unwrap().ends_with("loaded"), "{told:?}");
    let port = port.borrow();
    assert!(!port.bootloader);
    assert_eq!(port.commands.iter().filter(|op| **op == SECURE_SEND).count(), image().commands.len());
    assert!(port.commands.contains(&WRITE_DDC));
}

#[test]
fn intel_firmware_that_starts_on_a_new_device_is_kept() {
    let port = Port::with(Ax210::default());
    port.borrow_mut().leaves_at = Some(INTEL_RESET);
    let files = ax210_files();
    let (result, told) = start(&port, || intel(&files));
    assert_eq!(result, Ok(()));
    assert_eq!(told.last().unwrap(), "Intel firmware: already running");
    let port = port.borrow();
    assert_eq!(port.opened, 2);
    assert_eq!(port.commands.iter().filter(|op| **op == INTEL_RESET).count(), 1);
}

#[test]
fn firmware_the_chip_refuses_is_an_error() {
    let port = Port::with(Ax210 { result: 1, ..Default::default() });
    let files = ax210_files();
    let why = start(&port, || intel(&files)).0.unwrap_err();
    assert!(why.contains("rejected the firmware"), "{why}");
    // The bootloader still runs: a second try is possible
    assert!(port.borrow().bootloader);
}

// ---- Qualcomm: control transfers ----

struct Loaded;

impl SimController for Loaded {
    fn command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        panic!("command {command:02X?}")
    }

    fn control(&mut self, request: &ControlRequest) -> Result<Vec<u8>, String> {
        match request.request {
            // The status: both files are in
            5 => Ok(vec![0xC0]),
            // The version: ROM 0x00130200, 20 bytes in all
            9 => Ok([&0x0013_0200u32.to_le_bytes()[..], &[0; 16]].concat()),
            _ => Err("stalled".into()),
        }
    }
}

#[test]
fn control_transfers_are_answered() {
    let port = Port::with(Loaded);
    let qualcomm = || Need::Loader(Box::new(qualcomm::Loader::new(reader(&Files::new()))));
    let (result, told) = start(&port, qualcomm);
    assert_eq!(result, Ok(()));
    assert_eq!(told.last().unwrap(), "Qualcomm firmware: already running");
    // Status, version and the device descriptor
    assert_eq!(port.borrow().controls, 3);
}

// ---- without a loader ----

#[test]
fn other_adapters_are_left_alone() {
    let port = Port::with(Loaded);
    assert_eq!(start(&port, || Need::Nothing), (Ok(()), vec![]));
    let (result, told) = start(&port, || Need::NoLoader("RTL8922D"));
    assert_eq!(result, Ok(()));
    assert!(told[0].contains("RTL8922D"), "{told:?}");
    assert!(port.borrow().commands.is_empty());
}
