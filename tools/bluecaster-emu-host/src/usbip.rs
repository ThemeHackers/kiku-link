//! Attaches the virtual controller that BlueCaster shares its adapter
//! through, as the operating system does: a USB Bluetooth adapter over
//! USB/IP (the protocol is described in the Linux kernel's documentation,
//! the USB side in Core Vol 4 Part B). Voice links go over its isochronous
//! interface ([`voice`]).

mod voice;

use std::collections::BTreeMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::hci::{h4, length_from_controller};
use crate::transport::{Sink, Source, Transport, connect};
use crate::wire::Reader;
use voice::Voice;

/// Version 1.1.1
const VERSION: u16 = 0x0111;
const IMPORT_REQUEST: u16 = 0x8003;
const IMPORT_REPLY: u16 = 0x0003;
const SUBMIT: u32 = 1;
const UNLINK: u32 = 2;
const SUBMIT_REPLY: u32 = 3;
const UNLINK_REPLY: u32 = 4;
/// The status of a request that was cancelled
const CANCELLED: i32 = -104;
/// An isochronous request starts as soon as it can
const AS_SOON_AS_POSSIBLE: u32 = 2;
const BUS_ID: &[u8] = b"1-1";
const BUS_ID_LENGTH: usize = 32;
const DEVICE_RECORD_LENGTH: usize = 312;
const HEADER: usize = 48;
/// Vendor and product of BlueCaster's virtual controller
const VIRTUAL_CONTROLLER: (u16, u16) = (0x1209, 0xBC03);

const OUT: u32 = 0;
const IN: u32 = 1;
/// Endpoints
const CONTROL: u32 = 0;
const EVENTS: u32 = 1;
const ACL: u32 = 2;
const VOICE: u32 = 3;
/// Reads kept queued: endpoint, length, how many. An event read is one
/// interrupt packet long, so that longer events arrive in pieces, as on USB.
const READS: [(u32, u32, usize); 2] = [(EVENTS, 16, 2), (ACL, 1028, 2)];

const GET_DEVICE_DESCRIPTOR: [u8; 8] = [0x80, 6, 0, 1, 0, 0, 18, 0];
const SET_CONFIGURATION: [u8; 8] = [0x00, 9, 1, 0, 0, 0, 0, 0];

/// The voice interface: without bandwidth, or an alternate setting with it
fn set_interface(alternate: u8) -> [u8; 8] {
    [0x01, 11, alternate, 0, 1, 0, 0, 0]
}

fn configuration_descriptor(length: u16) -> [u8; 8] {
    let [low, high] = length.to_le_bytes();
    [0x80, 6, 0, 2, 0, 0, low, high]
}

/// BlueCaster may offer the controller only this long after it was given back
const OFFER_LIMIT: Duration = Duration::from_secs(30);

/// Attaches the controller, once BlueCaster serves and offers it
pub fn attach(address: &str) -> io::Result<Transport> {
    let until = Instant::now() + OFFER_LIMIT;
    loop {
        match attach_now(address) {
            Err(e) if e.kind() == ErrorKind::ConnectionRefused && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

fn attach_now(address: &str) -> io::Result<Transport> {
    let stream = connect(address, Duration::from_secs(60))?;
    let reader = stream.try_clone()?;
    let requests = Requests::new(stream);
    let mut source = UsbSource { reader, requests: Arc::new(Mutex::new(requests)), partial: BTreeMap::new() };
    source.reader.set_read_timeout(Some(Duration::from_secs(10)))?;
    source.import()?;
    source.enumerate()?;
    source.reader.set_read_timeout(None)?;
    let sink = UsbSink(source.requests.clone());
    Ok(Transport { sink: Box::new(sink), source: Box::new(source) })
}

/// The side that sends, used by both halves
struct Requests {
    stream: TcpStream,
    sequence: u32,
    /// The requests whose answers matter, by sequence number
    pending: BTreeMap<u32, Pending>,
    /// Those that were cancelled, by the sequence number of that request
    cancelled: BTreeMap<u32, u32>,
    voice: Voice,
}

struct Pending {
    endpoint: u32,
    direction: u32,
    /// The lengths of an isochronous request's packets
    packets: Vec<u32>,
}

impl Requests {
    fn new(stream: TcpStream) -> Requests {
        let (pending, cancelled) = (BTreeMap::new(), BTreeMap::new());
        Requests { stream, sequence: 0, pending, cancelled, voice: Voice::default() }
    }

    /// `packets`: the lengths of an isochronous request's, one after another
    fn submit(
        &mut self,
        direction: u32,
        endpoint: u32,
        length: u32,
        setup: [u8; 8],
        packets: &[u32],
        data: &[u8],
    ) -> io::Result<u32> {
        self.sequence = self.sequence.wrapping_add(1);
        let flags = if packets.is_empty() { 0 } else { AS_SOON_AS_POSSIBLE };
        let count = packets.len() as u32;
        let head = [SUBMIT, self.sequence, 0, direction, endpoint, flags, length, 0, count, 0];
        let mut request: Vec<u8> = head.iter().flat_map(|n| n.to_be_bytes()).collect();
        request.extend(setup);
        request.extend_from_slice(data);
        let mut place = 0;
        for &length in packets {
            request.extend([place, length, 0, 0].iter().flat_map(|n: &u32| n.to_be_bytes()));
            place += length;
        }
        self.stream.write_all(&request)?;
        Ok(self.sequence)
    }

    /// Cancels a request
    fn unlink(&mut self, target: u32) -> io::Result<()> {
        self.sequence = self.sequence.wrapping_add(1);
        let head = [UNLINK, self.sequence, 0, 0, 0, target, 0, 0, 0, 0, 0, 0];
        let request: Vec<u8> = head.iter().flat_map(|n| n.to_be_bytes()).collect();
        self.cancelled.insert(self.sequence, target);
        self.stream.write_all(&request)
    }

    fn read(&mut self, endpoint: u32, length: u32) -> io::Result<()> {
        let sequence = self.submit(IN, endpoint, length, [0; 8], &[], &[])?;
        self.pending.insert(sequence, Pending { endpoint, direction: IN, packets: Vec::new() });
        Ok(())
    }
}

struct UsbSink(Arc<Mutex<Requests>>);

impl Sink for UsbSink {
    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        let Some((&kind, body)) = packet.split_first() else { return Ok(()) };
        let mut requests = self.0.lock().expect("no thread panicked with it");
        let length = body.len() as u32;
        match kind {
            h4::COMMAND => {
                let [low, high] = (body.len() as u16).to_le_bytes();
                requests.submit(OUT, CONTROL, length, [0x20, 0, 0, 0, 0, 0, low, high], &[], body)?;
            }
            h4::ACL => _ = requests.submit(OUT, ACL, length, [0; 8], &[], body)?,
            h4::SCO => requests.write_voice(body)?,
            _ => {}
        }
        Ok(())
    }
}

impl Drop for UsbSink {
    fn drop(&mut self) {
        if let Ok(requests) = self.0.lock() {
            let _ = requests.stream.shutdown(Shutdown::Both);
        }
    }
}

struct UsbSource {
    reader: TcpStream,
    requests: Arc<Mutex<Requests>>,
    /// The start of a packet on an endpoint
    partial: BTreeMap<u32, Vec<u8>>,
}

struct Answer {
    /// To a request to cancel another one
    unlinked: bool,
    sequence: u32,
    status: i32,
    length: usize,
    packets: usize,
}

impl UsbSource {
    fn read(&mut self, length: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];
        self.reader.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn requests(&self) -> std::sync::MutexGuard<'_, Requests> {
        self.requests.lock().expect("no thread panicked with it")
    }

    fn import(&mut self) -> io::Result<()> {
        let mut request = [VERSION.to_be_bytes(), IMPORT_REQUEST.to_be_bytes(), [0; 2], [0; 2]].concat();
        request.extend_from_slice(BUS_ID);
        request.resize(8 + BUS_ID_LENGTH, 0);
        self.requests().stream.write_all(&request)?;
        let reply = self.read(8)?;
        let expected = [VERSION.to_be_bytes(), IMPORT_REPLY.to_be_bytes(), [0; 2], [0; 2]].concat();
        if reply != expected {
            return Err(io::Error::new(
                ErrorKind::ConnectionRefused,
                "the virtual controller was refused: another client has it, or this is not BlueCaster",
            ));
        }
        self.read(DEVICE_RECORD_LENGTH).map(drop)
    }

    /// Asks and sets what an operating system does with a new USB device
    fn enumerate(&mut self) -> io::Result<()> {
        let device = self.control(GET_DEVICE_DESCRIPTOR, 18)?;
        let mut r = Reader(device.get(8..).unwrap_or_default());
        if r.u16().zip(r.u16()) != Some(VIRTUAL_CONTROLLER) {
            return Err(io::Error::other("this is not BlueCaster's virtual controller"));
        }
        let start = self.control(configuration_descriptor(9), 9)?;
        let total = Reader(start.get(2..).unwrap_or_default()).u16().unwrap_or(9);
        self.control(configuration_descriptor(total), total.into())?;
        self.control(SET_CONFIGURATION, 0)?;
        self.control(set_interface(0), 0)?;
        for (endpoint, length, count) in READS {
            for _ in 0..count {
                self.requests().read(endpoint, length)?;
            }
        }
        Ok(())
    }

    /// A request on the control endpoint, before anything else runs
    fn control(&mut self, setup: [u8; 8], length: u32) -> io::Result<Vec<u8>> {
        let direction = if length == 0 { OUT } else { IN };
        let sequence = self.requests().submit(direction, CONTROL, length, setup, &[], &[])?;
        let answer = self.answer()?;
        if answer.sequence != sequence || answer.status != 0 {
            return Err(io::Error::other(format!("a control request failed ({})", answer.status)));
        }
        if direction == IN { self.read(answer.length) } else { Ok(Vec::new()) }
    }

    fn answer(&mut self) -> io::Result<Answer> {
        let head = self.read(HEADER)?;
        let mut r = Reader(&head);
        let mut next = || r.u32_be().unwrap_or(0);
        let (command, sequence, _device, _direction, _endpoint) = (next(), next(), next(), next(), next());
        let (status, length) = (next() as i32, next() as usize);
        let (_start_frame, packets) = (next(), next() as usize);
        if !matches!(command, SUBMIT_REPLY | UNLINK_REPLY) {
            return Err(io::Error::other(format!("an unexpected answer: {command}")));
        }
        Ok(Answer { unlinked: command == UNLINK_REPLY, sequence, status, length, packets })
    }

    /// The first complete packet of an endpoint
    fn packet(&mut self, endpoint: u32) -> io::Result<Option<Vec<u8>>> {
        let kind = match endpoint {
            EVENTS => h4::EVENT,
            VOICE => h4::SCO,
            _ => h4::ACL,
        };
        let buffer = self.partial.entry(endpoint).or_default();
        let length = length_from_controller(kind, buffer).map_err(io::Error::other)?;
        Ok(length.filter(|n| *n <= buffer.len()).map(|n| {
            let after = buffer.split_off(n);
            [vec![kind], std::mem::replace(buffer, after)].concat()
        }))
    }
}

impl Source for UsbSource {
    fn receive(&mut self) -> io::Result<Vec<u8>> {
        loop {
            for endpoint in [EVENTS, ACL, VOICE] {
                if let Some(packet) = self.packet(endpoint)? {
                    self.requests().on_event(&packet)?;
                    return Ok(packet);
                }
            }
            let answer = self.answer()?;
            if answer.unlinked {
                let mut requests = self.requests();
                let target = requests.cancelled.remove(&answer.sequence);
                if let Some(target) = target.filter(|_| answer.status == CANCELLED) {
                    requests.pending.remove(&target);
                    // The rest of a packet it had the start of is lost
                    drop(requests);
                    self.partial.remove(&VOICE);
                }
                continue;
            }
            // The length of a write says what was taken: no data follows
            let Some(pending) = self.requests().pending.remove(&answer.sequence) else { continue };
            let Pending { endpoint, direction, packets } = pending;
            if answer.packets != packets.len() {
                return Err(io::Error::other(format!("an answer with {} packets", answer.packets)));
            }
            let data = if direction == IN { self.read(answer.length)? } else { Vec::new() };
            let descriptors = self.read(packets.len() * voice::DESCRIPTOR)?;
            if answer.status != 0 {
                return Err(io::Error::other(format!("the controller refused a transfer ({})", answer.status)));
            }
            voice::check_packets(&packets, &descriptors, if packets.is_empty() { 0 } else { answer.length })?;
            if direction == OUT {
                continue;
            }
            self.partial.entry(endpoint).or_default().extend(data);
            if endpoint == VOICE {
                self.requests().read_voice()?;
                continue;
            }
            let length = READS.iter().find(|r| r.0 == endpoint).map_or(0, |r| r.1);
            self.requests().read(endpoint, length)?;
        }
    }
}
