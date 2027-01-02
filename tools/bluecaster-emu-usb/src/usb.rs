//! A real Bluetooth adapter on USB (Core Vol 4 Part B): commands on the
//! control pipe, events on the interrupt pipe, data on the bulk pipes.
//! No voice: that would take isochronous pipes. `streams.rs` has the pipes of
//! LE Audio.

use std::io::{self, ErrorKind};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bluecaster_emu_host::hci::length_from_controller;
use bluecaster_emu_host::transport::{Sink, Source, Transport};
use bt_chips::bringup::{ControlData, ControlKind, ControlRecipient, ControlRequest};
use bt_chips::chips::{ChipVendor, vendor_for_usb};
use nusb::transfer::{
    Buffer, Bulk, BulkOrInterrupt, ControlIn, ControlOut, ControlType, Direction, EndpointDirection, In, Interrupt,
    Out, Recipient, TransferError,
};
use nusb::{Device, DeviceInfo, Endpoint, Interface, MaybeFuture};

use crate::bring_up::{Adapter, Bus, GONE};
use crate::streams::{ISO, Pipes, tell_streams_apart};

/// Wireless controller, radio frequency, Bluetooth
const BLUETOOTH: (u8, u8, u8) = (0xE0, 1, 1);
const HCI_INTERFACE: u8 = 0;
const COMMAND: u8 = 1;
const ACL: u8 = 2;
const EVENT: u8 = 4;
const SEND_LIMIT: Duration = Duration::from_secs(2);
/// How soon a reader notices that it is over
const LOOK_UP: Duration = Duration::from_millis(200);
const TRANSFERS: usize = 16;
/// Failed reads in a row that do not end a pipe
const FAILURES: usize = 5;
/// Packets that wait for the host
const WAITING: usize = 256;

/// Which adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// By its place among the Bluetooth adapters, from 0
    Number(usize),
    /// Vendor and product
    Id(u16, u16),
}

impl FromStr for Choice {
    type Err = String;

    fn from_str(text: &str) -> Result<Choice, String> {
        let hex = |digits: &str| u16::from_str_radix(digits, 16).ok().filter(|_| digits.len() == 4);
        let id = text.split_once(':').and_then(|(vendor, product)| Some(Choice::Id(hex(vendor)?, hex(product)?)));
        let choice = id.or_else(|| text.parse().ok().map(Choice::Number));
        choice.ok_or_else(|| format!("usb:{text}: expected a number, or VENDOR:PRODUCT such as 0a12:0001"))
    }
}

fn is_bluetooth(device: &DeviceInfo) -> bool {
    let own = (device.class(), device.subclass(), device.protocol());
    own == BLUETOOTH || device.interfaces().any(|i| (i.class(), i.subclass(), i.protocol()) == BLUETOOTH)
}

/// The adapter chosen on the command line
pub struct Usb {
    choice: Choice,
    /// Where it was found: what tells it from others of its kind
    place: Option<Place>,
}

/// A USB port, and what was plugged in there
struct Place {
    bus: String,
    ports: Vec<u8>,
    id: (u16, u16),
}

impl Place {
    fn of(device: &DeviceInfo) -> Place {
        Place { bus: device.bus_id().into(), ports: device.port_chain().into(), id: id(device) }
    }

    /// Firmware can bring an ID of its own
    fn has(&self, device: &DeviceInfo) -> bool {
        self.bus == device.bus_id()
            && self.ports == device.port_chain()
            && (is_bluetooth(device) || self.id == id(device))
    }
}

fn id(device: &DeviceInfo) -> (u16, u16) {
    (device.vendor_id(), device.product_id())
}

impl Usb {
    pub fn new(choice: Choice) -> Usb {
        Usb { choice, place: None }
    }
}

impl Bus for Usb {
    type Adapter = UsbAdapter;

    fn open(&mut self) -> io::Result<UsbAdapter> {
        let mut devices = nusb::list_devices().wait()?;
        let found = match (&self.place, self.choice) {
            (Some(place), _) => devices.find(|d| place.has(d)),
            (None, Choice::Number(number)) => devices.filter(is_bluetooth).nth(number),
            (None, Choice::Id(vendor, product)) => devices.find(|d| id(d) == (vendor, product)),
        };
        let device = found.ok_or_else(|| io::Error::new(ErrorKind::NotFound, "no such Bluetooth adapter"))?;
        let adapter = UsbAdapter::open(&device)?;
        self.place = Some(Place::of(&device));
        Ok(adapter)
    }
}

/// An open adapter, whose packets come in already
pub struct UsbAdapter {
    id: (u16, u16),
    device: Device,
    interface: Interface,
    data: Endpoint<Bulk, Out>,
    bootloader: Arc<AtomicBool>,
    // Before the readers, which would wait for room in it
    packets: Receiver<io::Result<Vec<u8>>>,
    to_packets: SyncSender<io::Result<Vec<u8>>>,
    readers: Readers,
}

impl UsbAdapter {
    fn open(device: &DeviceInfo) -> io::Result<UsbAdapter> {
        let id = id(device);
        let device = device.open().wait()?;
        let interface = device.detach_and_claim_interface(HCI_INTERFACE).wait()?;
        let missing = || io::Error::other("the adapter lacks a USB endpoint");
        let (mut events, mut received, mut sent) = (None, None, None);
        for endpoint in interface.descriptor().ok_or_else(missing)?.endpoints() {
            use nusb::descriptors::TransferType;
            let place = match (endpoint.transfer_type(), endpoint.direction()) {
                (TransferType::Interrupt, Direction::In) => &mut events,
                (TransferType::Bulk, Direction::In) => &mut received,
                (TransferType::Bulk, Direction::Out) => &mut sent,
                _ => continue,
            };
            place.get_or_insert(endpoint.address());
        }
        let mut events = interface.endpoint::<Interrupt, In>(events.ok_or_else(missing)?)?;
        let mut received = interface.endpoint::<Bulk, In>(received.ok_or_else(missing)?)?;
        let mut data = interface.endpoint::<Bulk, Out>(sent.ok_or_else(missing)?)?;
        // An earlier program can leave a pipe halted, or in the middle of
        // its data toggle: the first packet is lost then. An adapter that
        // does not take this works without
        let halted_only = is_mediatek(id);
        resume(&interface, &mut events, halted_only);
        resume(&interface, &mut received, halted_only);
        resume(&interface, &mut data, halted_only);

        let (over, bootloader) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (packets, waiting) = sync_channel(WAITING);
        let threads = vec![
            read(events, Carries::Events, packets.clone(), over.clone()),
            read(received, Carries::Data { bootloader: bootloader.clone() }, packets.clone(), over.clone()),
        ];
        let readers = Readers { over, threads };
        Ok(UsbAdapter { id, device, interface, data, bootloader, packets: waiting, to_packets: packets, readers })
    }

    pub fn into_transport(self) -> Transport {
        self.over(None)
    }

    /// The same for a host that takes LE Audio streams
    pub fn into_stream_transport(mut self) -> io::Result<Transport> {
        // The others have no pipes of their own for it
        let pipes = if is_mediatek(self.id) {
            let (pipes, incoming) = Pipes::open(&self.device)?;
            self.readers.threads.push(read(
                incoming,
                Carries::Streams,
                self.to_packets.clone(),
                self.readers.over.clone(),
            ));
            Some(pipes)
        } else {
            None
        };
        Ok(tell_streams_apart(self.over(pipes)))
    }

    fn over(self, pipes: Option<Pipes>) -> Transport {
        // Without `to_packets`, the source ends with the readers
        let UsbAdapter { interface, data, packets, readers, .. } = self;
        Transport {
            sink: Box::new(UsbSink { interface, data, _readers: readers, pipes }),
            source: Box::new(UsbSource(packets)),
        }
    }
}

fn is_mediatek((vendor, product): (u16, u16)) -> bool {
    vendor_for_usb(vendor, product, None) == ChipVendor::MediaTek
}

/// Clears the pipe's halt. A MediaTek chip seems to keep its data toggle
/// then, which costs a packet: `halted_only`.
fn resume<T: BulkOrInterrupt, D: EndpointDirection>(
    interface: &Interface,
    endpoint: &mut Endpoint<T, D>,
    halted_only: bool,
) {
    let status = || {
        let request = ControlIn {
            control_type: ControlType::Standard,
            recipient: Recipient::Endpoint,
            request: 0, // GET_STATUS
            value: 0,
            index: endpoint.endpoint_address().into(),
            length: 2,
        };
        interface.control_in(request, SEND_LIMIT).wait()
    };
    if halted_only && status().is_ok_and(|s| s.first().is_some_and(|flags| flags & 1 == 0)) {
        return;
    }
    let _ = endpoint.clear_halt().wait();
}

/// An error of a transfer, [`GONE`] if there is no adapter any more
fn failed(e: TransferError) -> io::Error {
    // Windows: ERROR_BAD_COMMAND and ERROR_INVALID_HANDLE, too
    let gone = e == TransferError::Disconnected || cfg!(windows) && matches!(e, TransferError::Unknown(22 | 6));
    if gone { io::Error::new(GONE, e) } else { e.into() }
}

fn send_command(interface: &Interface, command: &[u8]) -> io::Result<()> {
    let transfer = ControlOut {
        control_type: ControlType::Class,
        recipient: Recipient::Device,
        request: 0,
        value: 0,
        index: 0,
        data: command,
    };
    interface.control_out(transfer, SEND_LIMIT).wait().map_err(failed)
}

fn send_data(endpoint: &mut Endpoint<Bulk, Out>, data: &[u8]) -> io::Result<()> {
    endpoint.transfer_blocking(data.to_vec().into(), SEND_LIMIT).status.map_err(failed)
}

impl Adapter for UsbAdapter {
    fn id(&self) -> (u16, u16) {
        self.id
    }

    fn command(&mut self, command: &[u8]) -> io::Result<()> {
        send_command(&self.interface, command)
    }

    fn data(&mut self, data: &[u8]) -> io::Result<()> {
        send_data(&mut self.data, data)
    }

    fn control(&mut self, request: &ControlRequest) -> io::Result<Vec<u8>> {
        let control_type = match request.kind {
            ControlKind::Standard => ControlType::Standard,
            ControlKind::Class => ControlType::Class,
            ControlKind::Vendor => ControlType::Vendor,
        };
        let recipient = match request.recipient {
            ControlRecipient::Device => Recipient::Device,
            ControlRecipient::Interface => Recipient::Interface,
            ControlRecipient::Endpoint => Recipient::Endpoint,
            ControlRecipient::Other => Recipient::Other,
            // No loader does; only BlueCaster's developer tools
            ControlRecipient::Reserved(_) => return Err(ErrorKind::Unsupported.into()),
        };
        let ControlRequest { request, value, index, ref data, .. } = *request;
        match data {
            &ControlData::In(length) => {
                let transfer = ControlIn { control_type, recipient, request, value, index, length };
                self.interface.control_in(transfer, SEND_LIMIT).wait().map_err(failed)
            }
            ControlData::Out(data) => {
                let transfer = ControlOut { control_type, recipient, request, value, index, data };
                self.interface.control_out(transfer, SEND_LIMIT).wait().map_err(failed)?;
                Ok(Vec::new())
            }
        }
    }

    fn event(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.packets.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Ok(packet)) if packet[0] == EVENT => return Ok(Some(packet[1..].to_vec())),
                // Data, of a link of an earlier host
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(e),
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => return Err(GONE.into()),
            }
        }
    }

    fn set_bootloader(&mut self, on: bool) {
        self.bootloader.store(on, Ordering::Relaxed);
    }
}

struct UsbSink {
    interface: Interface,
    data: Endpoint<Bulk, Out>,
    /// The source stops waiting with the sink
    _readers: Readers,
    /// None: streams share the pipes of ACL data
    pipes: Option<Pipes>,
}

impl Sink for UsbSink {
    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        match packet.split_first() {
            Some((&COMMAND, command)) => send_command(&self.interface, command),
            Some((&ACL, data)) => send_data(&mut self.data, data),
            Some((&ISO, data)) => match &mut self.pipes {
                Some(pipes) => {
                    pipes.send(data);
                    Ok(())
                }
                None => send_data(&mut self.data, data),
            },
            _ => Err(io::Error::new(ErrorKind::Unsupported, "only commands, ACL and ISO data go over USB")),
        }
    }
}

/// The threads that read; they end with this
struct Readers {
    over: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Drop for Readers {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

struct UsbSource(Receiver<io::Result<Vec<u8>>>);

impl Source for UsbSource {
    fn receive(&mut self) -> io::Result<Vec<u8>> {
        self.0.recv().unwrap_or_else(|_| Err(ErrorKind::UnexpectedEof.into()))
    }
}

/// What comes in on a pipe
enum Carries {
    Events,
    /// ACL data, or events while the chip runs its bootloader
    Data {
        bootloader: Arc<AtomicBool>,
    },
    /// LE Audio, on pipes of its own
    Streams,
}

impl Carries {
    fn kind(&self) -> u8 {
        match self {
            Carries::Data { bootloader } if !bootloader.load(Ordering::Relaxed) => ACL,
            Carries::Streams => ISO,
            _ => EVENT,
        }
    }
}

/// Passes on the packets of an endpoint, H4 type first, until it is over
fn read<T: BulkOrInterrupt + Send + 'static>(
    mut endpoint: Endpoint<T, In>,
    carries: Carries,
    packets: SyncSender<io::Result<Vec<u8>>>,
    over: Arc<AtomicBool>,
) -> JoinHandle<()> {
    // One USB packet per transfer: nothing tells the end of a longer transfer
    // if the last USB packet is a full one
    let size = endpoint.max_packet_size();
    std::thread::spawn(move || {
        let mut parts = Parts { kind: carries.kind(), bytes: Vec::new() };
        let mut failures = 0;
        while !over.load(Ordering::Relaxed) {
            while endpoint.pending() < TRANSFERS {
                endpoint.submit(Buffer::new(size));
            }
            let Some(done) = endpoint.wait_next_complete(LOOK_UP) else { continue };
            let read = match done.status {
                Ok(()) => {
                    failures = 0;
                    parts.add(carries.kind(), &done.buffer[..done.actual_len])
                }
                // A chip that starts its firmware may miss a transfer
                Err(e) if failed(e).kind() != GONE && failures < FAILURES => {
                    failures += 1;
                    parts.bytes.clear();
                    endpoint.cancel_all();
                    while endpoint.pending() > 0 && endpoint.wait_next_complete(SEND_LIMIT).is_some() {}
                    if endpoint.pending() == 0 {
                        let _ = endpoint.clear_halt().wait();
                    }
                    continue;
                }
                Err(e) => Err(failed(e)),
            };
            let failed = read.is_err();
            let mut results = read.map_or_else(|e| vec![Err(e)], |all| all.into_iter().map(Ok).collect()).into_iter();
            if results.any(|result| packets.send(result).is_err()) || failed {
                return;
            }
        }
    })
}

/// Puts packets together
struct Parts {
    kind: u8,
    bytes: Vec<u8>,
}

impl Parts {
    /// `kind`: what the pipe carries now
    fn add(&mut self, kind: u8, bytes: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        if kind != self.kind {
            *self = Parts { kind, bytes: Vec::new() };
        }
        self.bytes.extend_from_slice(bytes);
        let mut whole = Vec::new();
        while let Some(length) = length_from_controller(self.kind, &self.bytes).map_err(io::Error::other)?
            && length <= self.bytes.len()
        {
            let packet: Vec<u8> = self.bytes.drain(..length).collect();
            // Zeros fill up the pipe of streams
            if self.kind != ISO || packet[..4] != [0; 4] {
                whole.push([&[self.kind][..], &packet].concat());
            }
        }
        if self.kind == ISO && self.bytes.iter().all(|b| *b == 0) {
            self.bytes.clear();
        }
        Ok(whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_are_chosen() {
        assert_eq!("0".parse(), Ok(Choice::Number(0)));
        assert_eq!("0A12:0001".parse(), Ok(Choice::Id(0x0A12, 1)));
        for wrong in ["", "x", "0a12", "0a12:1", "0a12:0001:2"] {
            assert!(wrong.parse::<Choice>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn packets_are_put_together() {
        let mut parts = Parts { kind: EVENT, bytes: Vec::new() };
        assert_eq!(parts.add(EVENT, &[0x0E, 4, 1]).unwrap(), Vec::<Vec<u8>>::new());
        let whole = parts.add(EVENT, &[3, 12, 0, 0x13, 1, 0, 5]).unwrap();
        assert_eq!(whole, [vec![4, 0x0E, 4, 1, 3, 12, 0], vec![4, 0x13, 1, 0]]);
        assert_eq!(parts.bytes, [5]);
        // The bootloader is over: the rest of its events is no data
        assert_eq!(parts.add(ACL, &[1, 0x20, 1, 0, 9]).unwrap(), [vec![2, 1, 0x20, 1, 0, 9]]);
    }

    #[test]
    fn zeros_between_iso_packets_are_dropped() {
        let mut parts = Parts { kind: ISO, bytes: Vec::new() };
        let packet = [0x60, 0x20, 5, 0, 1, 0, 1, 0, 9];
        // Over two USB packets, the second filled up
        assert_eq!(parts.add(ISO, &packet[..6]).unwrap(), Vec::<Vec<u8>>::new());
        let whole = [&[ISO][..], &packet].concat();
        assert_eq!(parts.add(ISO, &[&packet[6..], &[0; 7]].concat()).unwrap(), std::slice::from_ref(&whole));
        assert_eq!(parts.add(ISO, &packet).unwrap(), [whole]);
    }

    #[test]
    fn the_bulk_pipe_carries_events_of_a_bootloader() {
        let bootloader = Arc::new(AtomicBool::new(false));
        let data = Carries::Data { bootloader: bootloader.clone() };
        assert_eq!((Carries::Events.kind(), data.kind()), (EVENT, ACL));
        bootloader.store(true, Ordering::Relaxed);
        assert_eq!((Carries::Events.kind(), data.kind()), (EVENT, EVENT));
    }

    #[test]
    fn only_an_adapter_that_is_gone_is_opened_again() {
        assert_eq!(failed(TransferError::Disconnected).kind(), GONE);
        for e in [TransferError::Stall, TransferError::Cancelled, TransferError::Fault, TransferError::Unknown(5)] {
            assert_ne!(failed(e).kind(), GONE, "{e}");
        }
    }
}
