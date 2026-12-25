//! Attaches the virtual controller that BlueCaster shares its adapter
//! through, as the operating system does: a USB Bluetooth adapter over
//! USB/IP (the protocol is described in the Linux kernel's documentation,
//! the USB side in Core Vol 4 Part B).

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::hci::{h4, length_from_controller};
use crate::transport::{Sink, Source, Transport, connect};
use crate::wire::Reader;

/// Version 1.1.1
const VERSION: u16 = 0x0111;
const IMPORT_REQUEST: u16 = 0x8003;
const IMPORT_REPLY: u16 = 0x0003;
const SUBMIT: u32 = 1;
const SUBMIT_REPLY: u32 = 3;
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
/// Reads kept queued: endpoint, length, how many. An event read is one
/// interrupt packet long, so that longer events arrive in pieces, as on USB.
const READS: [(u32, u32, usize); 2] = [(EVENTS, 16, 2), (ACL, 1028, 2)];

const GET_DEVICE_DESCRIPTOR: [u8; 8] = [0x80, 6, 0, 1, 0, 0, 18, 0];
const SET_CONFIGURATION: [u8; 8] = [0x00, 9, 1, 0, 0, 0, 0, 0];
/// The voice interface, without bandwidth
const SET_INTERFACE: [u8; 8] = [0x01, 11, 0, 0, 1, 0, 0, 0];

fn configuration_descriptor(length: u16) -> [u8; 8] {
    let [low, high] = length.to_le_bytes();
    [0x80, 6, 0, 2, 0, 0, low, high]
}

/// Attaches the controller, once BlueCaster serves it
pub fn attach(address: &str) -> io::Result<Transport> {
    let stream = connect(address, Duration::from_secs(60))?;
    let reader = stream.try_clone()?;
    let requests = Requests { stream, sequence: 0, reads: BTreeMap::new() };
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
    /// Sequence number and endpoint of the reads that wait
    reads: BTreeMap<u32, u32>,
}

impl Requests {
    fn submit(&mut self, direction: u32, endpoint: u32, length: u32, setup: [u8; 8], data: &[u8]) -> io::Result<u32> {
        self.sequence = self.sequence.wrapping_add(1);
        let head = [SUBMIT, self.sequence, 0, direction, endpoint, 0, length, 0, 0, 0];
        let mut request: Vec<u8> = head.iter().flat_map(|n| n.to_be_bytes()).collect();
        request.extend(setup);
        request.extend_from_slice(data);
        self.stream.write_all(&request)?;
        Ok(self.sequence)
    }

    fn read(&mut self, endpoint: u32, length: u32) -> io::Result<()> {
        let sequence = self.submit(IN, endpoint, length, [0; 8], &[])?;
        self.reads.insert(sequence, endpoint);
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
                requests.submit(OUT, CONTROL, length, [0x20, 0, 0, 0, 0, 0, low, high], body)?;
            }
            h4::ACL => _ = requests.submit(OUT, ACL, length, [0; 8], body)?,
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
    sequence: u32,
    status: i32,
    length: usize,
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
            return Err(io::Error::other(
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
        self.control(SET_INTERFACE, 0)?;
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
        let sequence = self.requests().submit(direction, CONTROL, length, setup, &[])?;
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
        if command != SUBMIT_REPLY {
            return Err(io::Error::other(format!("an unexpected answer: {command}")));
        }
        Ok(Answer { sequence, status, length })
    }

    /// The first complete packet of an endpoint
    fn packet(&mut self, endpoint: u32) -> io::Result<Option<Vec<u8>>> {
        let kind = if endpoint == EVENTS { h4::EVENT } else { h4::ACL };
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
            for (endpoint, _, _) in READS {
                if let Some(packet) = self.packet(endpoint)? {
                    return Ok(packet);
                }
            }
            let answer = self.answer()?;
            // The length of a write says what was taken: no data follows
            let Some(endpoint) = self.requests().reads.remove(&answer.sequence) else { continue };
            if answer.status != 0 {
                return Err(io::Error::other(format!("the controller refused a transfer ({})", answer.status)));
            }
            let data = self.read(answer.length)?;
            self.partial.entry(endpoint).or_default().extend(data);
            let length = READS.iter().find(|r| r.0 == endpoint).map_or(0, |r| r.1);
            self.requests().read(endpoint, length)?;
        }
    }
}
