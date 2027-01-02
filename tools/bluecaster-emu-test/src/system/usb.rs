//! A virtual USB Bluetooth adapter in front of a virtual controller. It is
//! plugged into the kernel's virtual USB port (module vhci-hcd, the USB/IP
//! interface), so the kernel's own Bluetooth driver takes it as it takes a
//! real one. The packets go to a controller served as H4 over TCP.
//!
//! The interface is the one the kernel's documentation describes
//! (Documentation/usb/usbip_protocol.rst): a header of 48 bytes for each
//! request, highest byte first, then the data, and for an isochronous request
//! 16 bytes for each of its packets. Only what a Bluetooth adapter needs is
//! here (Core Vol 4 Part B, 2.1.1): control, events (interrupt IN 1), ACL data
//! (bulk IN 2, OUT 2; LE Audio streams share them, as on most real
//! adapters), and with voice interface 1 for SCO data (isochronous
//! IN 3, OUT 3).

use std::collections::{BTreeSet, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::controllers;
use crate::process::wait_for;

/// A test ID of pid.codes
pub const ID: &str = "1209:0001";
const TEST_ID: (u16, u16) = (0x1209, 0x0001);
pub const PORT_FOLDER: &str = "/sys/devices/platform/vhci_hcd.0";
const DEVICES: &str = "/sys/bus/usb/devices";
/// The kernel's number for full speed
const FULL_SPEED: u32 = 2;
const LISTED_WITHIN: Duration = Duration::from_secs(15);

const SUBMIT: u32 = 1;
const UNLINK: u32 = 2;
const SUBMITTED: u32 = 3;
const UNLINKED: u32 = 4;
const EPIPE: i32 = 32;
const EILSEQ: i32 = 84;
const ECONNRESET: i32 = 104;

const COMMAND: u8 = 1;
const ACL: u8 = 2;
const SCO: u8 = 3;
const EVENT: u8 = 4;
const ISO: u8 = 5;

/// Endpoints
const EVENTS: usize = 1;
const DATA: usize = 2;
const VOICE: usize = 3;
/// The largest packet by endpoint
const PACKET_SIZE: [u16; 3] = [64, 16, 64];

/// Interface 1's packet size by alternate setting...
const VOICE_PACKET_SIZE: [u16; 6] = [0, 9, 17, 25, 33, 49];
/// ...and the sound in one SCO packet of each, which takes a transfer of 3 ms
const VOICE_BYTES: [usize; 6] = [0, 24, 48, 0, 0, 0];
const TRANSFER: Duration = Duration::from_millis(3);
/// Sound kept for the system at most, in transfers
const TRANSFERS_KEPT: usize = 20;

fn device((vendor, product): (u16, u16)) -> Vec<u8> {
    let [ids, version] = [[vendor.to_le_bytes(), product.to_le_bytes()].concat(), 0x0100u16.to_le_bytes().to_vec()];
    [&[18, 1, 0, 2, 0xE0, 1, 1, 64][..], &ids, &version, &[0, 0, 0, 1]].concat()
}

fn configuration(voice: bool) -> Vec<u8> {
    let endpoint = |address: u8, kind: u8, size: u16, interval: u8| {
        let [low, high] = size.to_le_bytes();
        [7, 5, address, kind, low, high, interval]
    };
    let mut body = vec![9, 4, 0, 0, 3, 0xE0, 1, 1, 0];
    for (address, kind, size, interval) in [(0x81, 3, 16, 1), (0x02, 2, 64, 0), (0x82, 2, 64, 0)] {
        body.extend(endpoint(address, kind, size, interval));
    }
    for (setting, size) in VOICE_PACKET_SIZE.into_iter().enumerate().filter(|_| voice) {
        body.extend([9, 4, 1, setting as u8, 2, 0xE0, 1, 1, 0]);
        body.extend(endpoint(0x83, 1, size, 1));
        body.extend(endpoint(0x03, 1, size, 1));
    }
    let [low, high] = (9 + body.len() as u16).to_le_bytes();
    [&[9, 2, low, high, 1 + u8::from(voice), 1, 0, 0xE0, 50][..], &body].concat()
}

/// The length of the H4 packet at the start of `bytes`; None: not known yet
fn h4_length(bytes: &[u8]) -> io::Result<Option<usize>> {
    let [kind, _, a, b, c, ..] = *bytes else { return Ok(None) };
    match kind {
        ACL => Ok(Some(5 + usize::from(u16::from_le_bytes([b, c])))),
        // Two bits of the length are for other things
        ISO => Ok(Some(5 + usize::from(u16::from_le_bytes([b, c]) & 0x3FFF))),
        EVENT => Ok(Some(3 + usize::from(a))),
        SCO => Ok(Some(4 + usize::from(b))),
        _ => Err(io::Error::other(format!("H4 packet type {kind}"))),
    }
}

/// How many voice transfers there were
#[derive(Debug, Clone, Copy, Default)]
pub struct Transfers {
    pub to_system: u32,
    pub empty: u32,
    pub from_system: u32,
    /// Times at which the system had no request waiting
    pub none_waiting: u32,
    pub lost: u32,
}

/// An isochronous request: its number, the length of each packet, data
struct Isochronous {
    number: u32,
    lengths: Vec<usize>,
    data: Vec<u8>,
}

#[derive(Default)]
struct State {
    /// By endpoint: requests of the kernel for data to come, and USB packets
    /// that no request has taken yet
    waiting: [VecDeque<u32>; 3],
    ready: [VecDeque<Vec<u8>>; 3],
    /// The setting of interface 1, and all that were selected
    setting: u16,
    settings: Vec<u16>,
    voice_in: VecDeque<Isochronous>,
    voice_out: VecDeque<Isochronous>,
    /// From the controller, not in a USB transfer yet
    sound: Vec<u8>,
    link: [u8; 2],
    /// The handles of the LE Audio streams that are up
    streams: BTreeSet<u16>,
    transfers: Transfers,
    unplugged: bool,
}

struct Shared {
    /// Written with the state locked, so that answers stay whole
    usb: UnixStream,
    controller: TcpStream,
    id: (u16, u16),
    configuration: Vec<u8>,
    /// Two in a row of every this many voice transfers to the system get lost
    lose: Option<u32>,
    state: Mutex<State>,
}

/// Plugged in until it is unplugged or dropped
pub struct UsbAdapter {
    port: u8,
    shared: Arc<Shared>,
    /// The name of the controller in the system, or without the system's
    /// driver that of the USB device
    pub name: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Kind {
    /// The virtual USB port it is plugged into
    pub port: u8,
    /// Vendor and product, if not [`ID`]
    pub id: Option<(u16, u16)>,
    pub voice: bool,
    /// The system's Bluetooth driver is not loaded
    pub no_driver: bool,
    pub lose: Option<u32>,
}

impl UsbAdapter {
    /// `controller`: the TCP port of its controller
    pub fn plug_in(controller: u16, kind: Kind) -> Result<UsbAdapter, String> {
        let failed = |e: io::Error| format!("the virtual USB adapter: {e}");
        let controller = TcpStream::connect(("127.0.0.1", controller)).map_err(failed)?;
        controller.set_nodelay(true).map_err(failed)?;
        let (usb, kernel) = UnixStream::pair().map_err(failed)?;
        let id = kind.id.unwrap_or(TEST_ID);
        let shared = Arc::new(Shared {
            usb,
            controller,
            id,
            configuration: configuration(kind.voice),
            lose: kind.lose,
            state: Mutex::default(),
        });
        let listed = || if kind.no_driver { usb_devices(id) } else { controllers() };
        let before = listed();
        // They end with an error once it is unplugged, or the controller gone
        let copy = shared.clone();
        std::thread::spawn(move || copy.serve_system());
        let copy = shared.clone();
        std::thread::spawn(move || copy.serve_controller());
        if kind.voice {
            let copy = shared.clone();
            std::thread::spawn(move || copy.serve_voice());
        }
        const DEVICE: u32 = 1;
        let attach = format!("{} {} {DEVICE} {FULL_SPEED}", kind.port, kernel.as_raw_fd());
        std::fs::write(format!("{PORT_FOLDER}/attach"), attach).map_err(failed)?;
        let mut adapter = UsbAdapter { port: kind.port, shared, name: String::new() };
        adapter.name = wait_for(LISTED_WITHIN, || listed().difference(&before).next().cloned())
            .ok_or("the kernel made no Bluetooth controller of the virtual adapter (module btusb?)")?;
        Ok(adapter)
    }

    /// As pulled out
    pub fn unplug(&self) {
        if std::mem::replace(&mut self.shared.state().unplugged, true) {
            return;
        }
        let _ = std::fs::write(format!("{PORT_FOLDER}/detach"), self.port.to_string());
        let _ = self.shared.usb.shutdown(Shutdown::Both);
        let _ = self.shared.controller.shutdown(Shutdown::Both);
    }

    /// The settings of the voice interface that were selected
    pub fn settings(&self) -> Vec<u16> {
        self.shared.state().settings.clone()
    }

    pub fn transfers(&self) -> Transfers {
        self.shared.state().transfers
    }
}

impl Drop for UsbAdapter {
    fn drop(&mut self) {
        self.unplug();
    }
}

/// The virtual adapters in the system's list of USB devices
fn usb_devices(id: (u16, u16)) -> BTreeSet<String> {
    let number = |folder: &std::path::Path, file: &str| {
        u16::from_str_radix(std::fs::read_to_string(folder.join(file)).ok()?.trim(), 16).ok()
    };
    let entries = std::fs::read_dir(DEVICES).into_iter().flatten().flatten();
    let ours = entries.filter(|e| {
        let folder = e.path();
        number(&folder, "idVendor").zip(number(&folder, "idProduct")) == Some(id)
    });
    ours.map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

fn header(numbers: [u32; 10]) -> Vec<u8> {
    let mut header: Vec<u8> = numbers.iter().flat_map(|n| n.to_be_bytes()).collect();
    header.resize(48, 0);
    header
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self, _whole: &mut State, bytes: &[u8]) -> io::Result<()> {
        (&self.usb).write_all(bytes)
    }

    /// Answers a request; `length`: what was sent or taken
    fn answer(&self, state: &mut State, number: u32, status: i32, length: usize, data: &[u8]) -> io::Result<()> {
        let head = header([SUBMITTED, number, 0, 0, 0, status as u32, length as u32, 0, 0, 0]);
        self.write(state, &[&head, data].concat())
    }

    fn send(&self, kind: u8, packet: &[u8]) -> io::Result<()> {
        (&self.controller).write_all(&[&[kind], packet].concat())
    }

    // Controller to system

    fn serve_controller(&self) -> io::Result<()> {
        let (mut bytes, mut chunk) = (Vec::new(), [0; 4096]);
        loop {
            let count = (&self.controller).read(&mut chunk)?;
            if count == 0 {
                return Ok(());
            }
            bytes.extend_from_slice(&chunk[..count]);
            while let Some(length) = h4_length(&bytes)?.filter(|n| *n <= bytes.len()) {
                let packet: Vec<u8> = bytes.drain(..length).collect();
                self.pass_to_system(packet[0], &packet[1..])?;
            }
        }
    }

    fn pass_to_system(&self, kind: u8, packet: &[u8]) -> io::Result<()> {
        let mut state = self.state();
        if kind == SCO {
            state.link = [packet[0], packet[1]];
            state.sound.extend_from_slice(&packet[3..]);
            return Ok(());
        }
        match *packet {
            // CIS Established, Disconnection Complete
            [0x3E, _, 0x19, 0, low, high, ..] if kind == EVENT => {
                state.streams.insert(u16::from_le_bytes([low, high]));
            }
            [0x05, _, 0, low, high, ..] if kind == EVENT => {
                state.streams.remove(&u16::from_le_bytes([low, high]));
            }
            _ => {}
        }
        let endpoint = if kind == EVENT { EVENTS } else { DATA };
        let size = usize::from(PACKET_SIZE[endpoint]);
        state.ready[endpoint].extend(packet.chunks(size).map(<[u8]>::to_vec));
        self.deliver(&mut state, endpoint)
    }

    fn deliver(&self, state: &mut State, endpoint: usize) -> io::Result<()> {
        while !state.ready[endpoint].is_empty()
            && let Some(number) = state.waiting[endpoint].pop_front()
        {
            let data = state.ready[endpoint].pop_front().unwrap_or_default();
            self.answer(state, number, 0, data.len(), &data)?;
        }
        Ok(())
    }

    // Voice, both ways: one request each in every 3 ms of the bus

    fn serve_voice(&self) -> io::Result<()> {
        let mut due = Instant::now();
        loop {
            due += TRANSFER;
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let mut state = self.state();
            if state.unplugged {
                return Ok(());
            }
            let bytes = VOICE_BYTES.get(usize::from(state.setting)).copied().unwrap_or_default();
            if bytes == 0 {
                state.sound.clear();
                continue;
            }
            let too_old = state.sound.len().saturating_sub(TRANSFERS_KEPT * bytes);
            state.sound.drain(..too_old);
            self.voice_to_system(&mut state, bytes)?;
            self.voice_from_system(&mut state)?;
        }
    }

    fn voice_to_system(&self, state: &mut State, bytes: usize) -> io::Result<()> {
        let Some(request) = state.voice_in.pop_front() else {
            state.transfers.none_waiting += 1;
            return Ok(());
        };
        let mut packet = Vec::new();
        if state.sound.len() >= bytes {
            packet.extend(state.link);
            packet.push(bytes as u8);
            packet.extend(state.sound.drain(..bytes));
            state.transfers.to_system += 1;
        } else {
            state.transfers.empty += 1;
        }
        if !packet.is_empty() && self.lose.is_some_and(|every| state.transfers.to_system % every < 2) {
            state.transfers.lost += 1;
            let none = vec![0; request.lengths.len()];
            return self.answer_isochronous(state, &request, &none, &[], -EILSEQ);
        }
        let mut left = packet.len();
        let taken = request.lengths.iter().map(|length| {
            let part = left.min(*length);
            left -= part;
            part
        });
        let taken: Vec<usize> = taken.collect();
        packet.truncate(packet.len() - left);
        self.answer_isochronous(state, &request, &taken, &packet, 0)
    }

    fn voice_from_system(&self, state: &mut State) -> io::Result<()> {
        let Some(request) = state.voice_out.pop_front() else { return Ok(()) };
        state.transfers.from_system += 1;
        self.answer_isochronous(state, &request, &request.lengths, &[], 0)?;
        // A transfer is one packet here; a whole stream need not be
        match request.data[..] {
            [_, _, length, ref sound @ ..] if sound.len() == usize::from(length) => self.send(SCO, &request.data),
            _ => Ok(()),
        }
    }

    fn answer_isochronous(
        &self,
        state: &mut State,
        request: &Isochronous,
        taken: &[usize],
        data: &[u8],
        status: i32,
    ) -> io::Result<()> {
        let count = request.lengths.len() as u32;
        let errors = if status == 0 { 0 } else { count };
        let total: usize = taken.iter().sum();
        let mut answer = header([SUBMITTED, request.number, 0, 0, 0, 0, total as u32, 0, count, errors]);
        answer.extend_from_slice(data);
        let mut offset = 0;
        for (length, taken) in request.lengths.iter().zip(taken) {
            for number in [offset, *length as u32, *taken as u32, status as u32] {
                answer.extend(number.to_be_bytes());
            }
            offset += *length as u32;
        }
        self.write(state, &answer)
    }

    // System to controller

    fn read(&self, length: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];
        (&self.usb).read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn serve_system(&self) -> io::Result<()> {
        let mut acl = Vec::new();
        loop {
            let head = self.read(48)?;
            let number =
                |i: usize| u32::from_be_bytes([head[4 * i], head[4 * i + 1], head[4 * i + 2], head[4 * i + 3]]);
            let (sequence, is_in, endpoint) = (number(1), number(3) != 0, number(4) as usize);
            match number(0) {
                SUBMIT => {}
                UNLINK => {
                    self.unlink(sequence, number(5))?;
                    continue;
                }
                other => return Err(io::Error::other(format!("USB/IP request {other}"))),
            }
            let data = if is_in { Vec::new() } else { self.read(number(6) as usize)? };
            match endpoint {
                VOICE => {
                    let packets = self.read(16 * number(8) as usize)?;
                    let length = |p: &[u8; 16]| u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
                    let lengths = packets.as_chunks::<16>().0.iter().map(length).collect();
                    let request = Isochronous { number: sequence, lengths, data };
                    let mut state = self.state();
                    if is_in { state.voice_in.push_back(request) } else { state.voice_out.push_back(request) }
                }
                0 => self.control(sequence, [40, 41, 42, 43, 44, 45, 46, 47].map(|i| head[i]), &data)?,
                EVENTS | DATA if is_in => {
                    let mut state = self.state();
                    state.waiting[endpoint].push_back(sequence);
                    self.deliver(&mut state, endpoint)?;
                }
                DATA => {
                    self.answer(&mut self.state(), sequence, 0, data.len(), &[])?;
                    acl.extend(data);
                    while let [first, second, low, high, ..] = acl[..]
                        && let length = 4 + usize::from(u16::from_le_bytes([low, high]))
                        && acl.len() >= length
                    {
                        let packet: Vec<u8> = acl.drain(..length).collect();
                        let handle = u16::from_le_bytes([first, second]) & 0x0FFF;
                        let kind = if self.state().streams.contains(&handle) { ISO } else { ACL };
                        self.send(kind, &packet)?;
                    }
                }
                _ => self.answer(&mut self.state(), sequence, -EPIPE, 0, &[])?,
            }
        }
    }

    fn unlink(&self, sequence: u32, request: u32) -> io::Result<()> {
        let mut state = self.state();
        let waits =
            |s: &State| s.waiting.iter().map(VecDeque::len).sum::<usize>() + s.voice_in.len() + s.voice_out.len();
        let before = waits(&state);
        state.waiting.iter_mut().for_each(|w| w.retain(|r| *r != request));
        state.voice_in.retain(|r| r.number != request);
        state.voice_out.retain(|r| r.number != request);
        let status = if waits(&state) < before { -ECONNRESET } else { 0 };
        self.write(&mut state, &header([UNLINKED, sequence, 0, 0, 0, status as u32, 0, 0, 0, 0]))
    }

    fn control(&self, sequence: u32, setup: [u8; 8], data: &[u8]) -> io::Result<()> {
        let [kind, request, ..] = setup;
        let [value, index, length] = [2, 4, 6].map(|i| u16::from_le_bytes([setup[i], setup[i + 1]]));
        let mut state = self.state();
        let mut told = |bytes: &[u8]| {
            let bytes = &bytes[..bytes.len().min(length.into())];
            self.answer(&mut state, sequence, 0, bytes.len(), bytes)
        };
        match (kind, request) {
            // A class request: a command
            (0x20..0x40, _) => {
                self.answer(&mut state, sequence, 0, data.len(), &[])?;
                self.send(COMMAND, data)
            }
            // GET_DESCRIPTOR
            (0x80, 6) if value >> 8 == 1 => told(&device(self.id)),
            (0x80, 6) if value >> 8 == 2 => told(&self.configuration),
            // GET_STATUS
            (0x80, 0) => told(&[0, 0]),
            // Features, address, configuration, interface
            (0..0x20, 1 | 3 | 5 | 9 | 11) => {
                if (kind, request, index) == (1, 11, 1) {
                    state.setting = value;
                    state.settings.push(value);
                }
                self.answer(&mut state, sequence, 0, 0, &[])
            }
            _ => self.answer(&mut state, sequence, -EPIPE, 0, &[]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_have_the_length_they_tell() {
        assert_eq!(device(TEST_ID).len(), 18);
        for voice in [false, true] {
            let bytes = configuration(voice);
            assert_eq!(usize::from(u16::from_le_bytes([bytes[2], bytes[3]])), bytes.len());
            // Each part begins with its own length
            let mut left = &bytes[..];
            let mut interfaces = 0;
            while let [length, kind, ..] = *left {
                interfaces += usize::from(kind == 4);
                left = &left[usize::from(length)..];
            }
            assert_eq!(interfaces, if voice { 7 } else { 1 });
        }
    }

    #[test]
    fn lengths_of_packets() {
        assert_eq!(h4_length(&[EVENT, 0x0E, 4, 1]).unwrap(), None);
        assert_eq!(h4_length(&[EVENT, 0x0E, 4, 1, 3]).unwrap(), Some(7));
        assert_eq!(h4_length(&[ACL, 1, 0x20, 2, 1]).unwrap(), Some(5 + 258));
        assert_eq!(h4_length(&[SCO, 1, 0, 24, 0]).unwrap(), Some(28));
        assert_eq!(h4_length(&[ISO, 1, 0x20, 2, 0x41]).unwrap(), Some(5 + 258));
        assert!(h4_length(&[9, 0, 0, 0, 0]).is_err());
    }
}
