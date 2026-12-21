//! An in-memory USB adapter (tests): records what the transport asks of
//! the link, and lets a test feed the IN pipes.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use nusb::Speed;
use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor};
use nusb::transfer::{Buffer, Completion, ControlIn, ControlOut, ControlType, Recipient, TransferError};
use win_sys::usb_isoch::Event;

use super::{
    FoundDevice, IsochInStream, IsochOutStream, LinkDevice, LinkError, LinkInterface, LinkMethod, LinkPipe, PipeInfo,
    UsbLink, WaitHandle, Win32Error,
};
use crate::usb::UsbCandidate;

/// The event pipe of the adapters made here: a Command Complete for HCI
/// Reset is put there when the command goes out
pub(super) const EVENT_IN: u8 = 0x81;
pub(super) const HCI_RESET: [u8; 3] = [0x03, 0x0C, 0x00];

/// What the link was asked, and what the IN pipes have to give
#[derive(Default)]
pub(crate) struct FakeState {
    log: Mutex<Vec<String>>,
    inbound: Mutex<HashMap<u8, VecDeque<Vec<u8>>>>,
    arrived: Condvar,
    /// Endpoints GET_STATUS reports halted
    pub(super) halted: Mutex<Vec<u8>>,
}

impl FakeState {
    pub(super) fn note(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
    }

    pub(crate) fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    /// Data the adapter sends on IN endpoint `address` (one transfer)
    pub(crate) fn push_in(&self, address: u8, data: &[u8]) {
        self.inbound.lock().unwrap().entry(address).or_default().push_back(data.to_vec());
        self.arrived.notify_all();
    }

    pub(crate) fn set_halted(&self, addresses: &[u8]) {
        *self.halted.lock().unwrap() = addresses.to_vec();
    }

    pub(super) fn take_in(&self, address: u8, timeout: Duration) -> Option<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut inbound = self.inbound.lock().unwrap();
        loop {
            if let Some(data) = inbound.get_mut(&address).and_then(VecDeque::pop_front) {
                return Some(data);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            inbound = self.arrived.wait_timeout(inbound, left).unwrap().0;
        }
    }
}

/// An adapter the fake link lists
pub(crate) struct FakeSpec {
    pub vid: u16,
    pub pid: u16,
    pub driver: &'static str,
    pub device: Vec<u8>,
    pub config: Vec<u8>,
}

fn endpoint(address: u8, attributes: u8, max_packet: u16, interval: u8) -> Vec<u8> {
    let [lo, hi] = max_packet.to_le_bytes();
    vec![7, 5, address, attributes, lo, hi, interval]
}

fn interface(number: u8, alt: u8, endpoints: &[Vec<u8>]) -> Vec<u8> {
    let mut d = vec![9, 4, number, alt, endpoints.len() as u8, 0xE0, 0x01, 0x01, 0];
    endpoints.iter().for_each(|e| d.extend_from_slice(e));
    d
}

impl FakeSpec {
    /// A Bluetooth-class adapter: interface 0 (HCI) and 1 (SCO, alternate
    /// settings 0 to 5); `mediatek` adds interface 2 with interrupt
    /// endpoints (alternate settings 0 and 1)
    pub(crate) fn adapter(vid: u16, pid: u16, mediatek: bool) -> FakeSpec {
        let (interrupt, bulk, isochronous) = (3, 2, 1);
        let mut body = interface(
            0,
            0,
            &[endpoint(EVENT_IN, interrupt, 16, 1), endpoint(0x82, bulk, 64, 0), endpoint(0x02, bulk, 64, 0)],
        );
        for (alt, size) in [0u16, 9, 17, 25, 33, 49].into_iter().enumerate() {
            body.extend(interface(
                1,
                alt as u8,
                &[endpoint(0x83, isochronous, size, 1), endpoint(0x03, isochronous, size, 1)],
            ));
        }
        if mediatek {
            for (alt, size) in [(0u8, 64u16), (1, 512)] {
                body.extend(interface(
                    2,
                    alt,
                    &[endpoint(0x8A, interrupt, size, 1), endpoint(0x0A, interrupt, size, 1)],
                ));
            }
        }
        let total = (9 + body.len()) as u16;
        let [lo, hi] = total.to_le_bytes();
        let mut config = vec![9, 2, lo, hi, if mediatek { 3 } else { 2 }, 1, 0, 0x80, 50];
        config.extend(body);
        let ([vl, vh], [pl, ph]) = (vid.to_le_bytes(), pid.to_le_bytes());
        let device = vec![18, 1, 0x00, 0x02, 0xE0, 0x01, 0x01, 64, vl, vh, pl, ph, 0, 1, 0, 0, 0, 1];
        FakeSpec { vid, pid, driver: "Fake", device, config }
    }
}

pub(crate) struct FakeLink {
    pub(crate) state: Arc<FakeState>,
    specs: Vec<Arc<FakeSpec>>,
}

impl FakeLink {
    pub(crate) fn new(specs: Vec<FakeSpec>) -> FakeLink {
        FakeLink { state: Arc::default(), specs: specs.into_iter().map(Arc::new).collect() }
    }
}

impl UsbLink for FakeLink {
    type Token = Arc<FakeSpec>;
    type Device = FakeDevice;

    fn method(&self) -> LinkMethod {
        LinkMethod::WinUsb
    }

    fn driver_name(&self) -> &'static str {
        "Fake"
    }

    fn accepts(&self, candidate: &UsbCandidate) -> bool {
        candidate.driver.as_deref() == Some("Fake")
    }

    fn list(&self) -> Result<Vec<FoundDevice<Arc<FakeSpec>>>, String> {
        Ok(self
            .specs
            .iter()
            .enumerate()
            .map(|(i, s)| FoundDevice {
                vid: s.vid,
                pid: s.pid,
                instance_id: format!(r"USB\VID_{:04X}&PID_{:04X}\{i}", s.vid, s.pid),
                driver: Some(s.driver.into()),
                product: None,
                class: (0xE0, 0x01, 0x01),
                interfaces: vec![(0, 0xE0, 0x01, 0x01)],
                location: "fake".into(),
                token: s.clone(),
            })
            .collect())
    }

    fn open(&self, device: &FoundDevice<Arc<FakeSpec>>) -> Result<FakeDevice, LinkError> {
        self.state.note(format!("open {:04X}:{:04X}", device.vid, device.pid));
        Ok(FakeDevice { spec: device.token.clone(), state: self.state.clone() })
    }
}

pub(crate) struct FakeDevice {
    spec: Arc<FakeSpec>,
    state: Arc<FakeState>,
}

impl LinkDevice for FakeDevice {
    type Interface = FakeInterface;

    fn device_descriptor(&self) -> DeviceDescriptor {
        DeviceDescriptor::new(&self.spec.device).expect("device descriptor")
    }

    fn speed(&self) -> Option<Speed> {
        Some(Speed::Full)
    }

    fn active_configuration(&self) -> Result<ConfigurationDescriptor<'_>, String> {
        ConfigurationDescriptor::new(&self.spec.config).ok_or_else(|| "bad configuration".into())
    }

    fn configurations(&self) -> Vec<ConfigurationDescriptor<'_>> {
        ConfigurationDescriptor::new(&self.spec.config).into_iter().collect()
    }

    fn claim_interface(&self, number: u8) -> Result<FakeInterface, LinkError> {
        self.state.note(format!("claim {number}"));
        Ok(FakeInterface {
            number,
            alt: Arc::new(AtomicU8::new(0)),
            spec: self.spec.clone(),
            state: self.state.clone(),
        })
    }
}

#[derive(Clone)]
pub(crate) struct FakeInterface {
    number: u8,
    alt: Arc<AtomicU8>,
    spec: Arc<FakeSpec>,
    state: Arc<FakeState>,
}

impl FakeInterface {
    fn pipe(&self, address: u8) -> Result<FakePipe, LinkError> {
        let max_packet = super::current_descriptor(self)
            .and_then(|a| a.endpoints().find(|e| e.address() == address))
            .map(|e| e.max_packet_size())
            .ok_or_else(|| LinkError::new(crate::usb::OpenRefusal::Other, None, "no such endpoint"))?;
        Ok(FakePipe { address, max_packet, state: self.state.clone(), waiting: VecDeque::new(), done: VecDeque::new() })
    }
}

impl LinkInterface for FakeInterface {
    type InterruptIn = FakePipe;
    type InterruptOut = FakePipe;
    type BulkIn = FakePipe;
    type BulkOut = FakePipe;
    type IsochIn = FakeIsoch;
    type IsochOut = FakeIsoch;

    fn descriptors(&self) -> Vec<InterfaceDescriptor<'_>> {
        ConfigurationDescriptor::new(&self.spec.config)
            .into_iter()
            .flat_map(|c| c.interface_alt_settings())
            .filter(|a| a.interface_number() == self.number)
            .collect()
    }

    fn alt_setting(&self) -> u8 {
        self.alt.load(Ordering::Acquire)
    }

    fn set_alt_setting(&self, alt: u8) -> Result<(), LinkError> {
        self.state.note(format!("alt {}={alt}", self.number));
        self.alt.store(alt, Ordering::Release);
        Ok(())
    }

    fn interrupt_in(&self, address: u8) -> Result<FakePipe, LinkError> {
        self.pipe(address)
    }

    fn interrupt_out(&self, address: u8) -> Result<FakePipe, LinkError> {
        self.pipe(address)
    }

    fn bulk_in(&self, address: u8) -> Result<FakePipe, LinkError> {
        self.pipe(address)
    }

    fn bulk_out(&self, address: u8) -> Result<FakePipe, LinkError> {
        self.pipe(address)
    }

    fn control_in(&self, request: ControlIn, _: Duration) -> Result<Vec<u8>, TransferError> {
        if request.control_type == ControlType::Standard && request.recipient == Recipient::Endpoint {
            let address = request.index as u8;
            self.state.note(format!("get_status 0x{address:02x}"));
            let halted = self.state.halted.lock().unwrap().contains(&address);
            return Ok(vec![u8::from(halted), 0]);
        }
        Err(TransferError::Stall)
    }

    fn control_out(&self, request: ControlOut<'_>, _: Duration) -> Result<(), TransferError> {
        if request.control_type == ControlType::Class && request.recipient == Recipient::Device && request.request == 0
        {
            self.state.note(format!("command {:02x?}", request.data));
            if request.data == &HCI_RESET[..] {
                self.state.push_in(EVENT_IN, &[0x0E, 0x04, 0x01, 0x03, 0x0C, 0x00]);
            }
            return Ok(());
        }
        Err(TransferError::Stall)
    }

    fn control_out_raw(&self, setup: [u8; 8], data: &[u8], _: Duration) -> Result<u32, Win32Error> {
        self.state.note(format!("raw {setup:02x?} {data:02x?}"));
        Ok(data.len() as u32)
    }

    fn isoch_pipes(&self, _: u8) -> Result<Vec<PipeInfo>, Win32Error> {
        Ok(Vec::new())
    }

    fn isoch_in(&self, pipe: u8, transfers: usize, packets: usize, packet_len: usize) -> Result<FakeIsoch, Win32Error> {
        self.state.note(format!("isoch_in 0x{pipe:02x} {transfers}x{packets}x{packet_len}"));
        FakeIsoch::new(transfers)
    }

    fn isoch_out(&self, pipe: u8, slots: usize, slot_len: usize) -> Result<FakeIsoch, Win32Error> {
        self.state.note(format!("isoch_out 0x{pipe:02x} {slots}x{slot_len}"));
        FakeIsoch::new(slots)
    }
}

/// OUT transfers complete at once; IN transfers complete with what the
/// test pushed
pub(crate) struct FakePipe {
    address: u8,
    max_packet: usize,
    state: Arc<FakeState>,
    /// IN transfers waiting for data
    waiting: VecDeque<Buffer>,
    done: VecDeque<Completion>,
}

impl LinkPipe for FakePipe {
    fn address(&self) -> u8 {
        self.address
    }

    fn max_packet_size(&self) -> usize {
        self.max_packet
    }

    fn pending(&self) -> usize {
        self.waiting.len() + self.done.len()
    }

    fn submit(&mut self, buffer: Buffer) {
        if self.address & 0x80 != 0 {
            self.waiting.push_back(buffer);
        } else {
            self.state.note(format!("out 0x{:02x} {:02x?}", self.address, &buffer[..]));
            self.done.push_back(Completion { actual_len: buffer.len(), buffer, status: Ok(()) });
        }
    }

    fn cancel_all(&mut self) {
        for buffer in self.waiting.drain(..) {
            self.done.push_back(Completion { buffer, actual_len: 0, status: Err(TransferError::Cancelled) });
        }
    }

    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion> {
        if let Some(c) = self.done.pop_front() {
            return Some(c);
        }
        if self.waiting.is_empty() {
            return None;
        }
        let data = self.state.take_in(self.address, timeout)?;
        let mut buffer = self.waiting.pop_front()?;
        let n = data.len().min(buffer.requested_len());
        buffer.clear();
        buffer.extend_from_slice(&data[..n]);
        Some(Completion { buffer, actual_len: n, status: Ok(()) })
    }

    fn poll_next_complete(&mut self, _: &mut Context<'_>) -> Poll<Completion> {
        match self.done.pop_front() {
            Some(c) => Poll::Ready(c),
            None => Poll::Pending,
        }
    }

    fn clear_halt(&mut self) -> Result<(), LinkError> {
        self.state.note(format!("clear 0x{:02x}", self.address));
        Ok(())
    }
}

/// Isochronous streams that never complete a transfer
pub(crate) struct FakeIsoch {
    slots: usize,
    never: Event,
}

impl FakeIsoch {
    fn new(slots: usize) -> Result<FakeIsoch, Win32Error> {
        Ok(FakeIsoch { slots, never: Event::new(true)? })
    }
}

impl IsochInStream for FakeIsoch {
    fn transfers(&self) -> usize {
        self.slots
    }

    fn submit(&mut self, _: usize, _: bool) -> Result<(), Win32Error> {
        Ok(())
    }

    fn wait_handle(&self, _: usize) -> WaitHandle<'_> {
        self.never.wait_handle()
    }

    fn complete(&mut self, _: usize) -> Option<Result<(), Win32Error>> {
        None
    }

    fn packets(&self, _: usize) -> Vec<Result<&[u8], i32>> {
        Vec::new()
    }

    fn abort(&mut self) -> bool {
        true
    }
}

impl IsochOutStream for FakeIsoch {
    fn slots(&self) -> usize {
        self.slots
    }

    fn submit(&mut self, _: usize, _: &[u8], _: bool) -> Result<(), Win32Error> {
        Ok(())
    }

    fn wait_handle(&self, _: usize) -> WaitHandle<'_> {
        self.never.wait_handle()
    }

    fn complete(&mut self, _: usize) -> Option<Result<u32, Win32Error>> {
        None
    }

    fn abort(&mut self) -> bool {
        true
    }
}
