//! The link to adapters on BlueCaster's own driver (`BlueCasterUsb`): the
//! IOCTLs of the driver-proto crate (its docs map each method here to its
//! IOCTL) through a [`DriverPort`], Windows' [`SystemPort`] by default.
//!
//! - open: the version handshake first ([`driver_proto::VersionInfo`]); a
//!   driver this app cannot work with is refused with
//!   [`LinkError::mismatch`]. Then the device and configuration
//!   descriptors are read once and cached, as nusb has them cached.
//! - bulk and interrupt pipes: one overlapped IOCTL per transfer, started
//!   and collected in order by a thread per pipe, which also wakes a
//!   [`LinkPipe::poll_next_complete`] waiter (nusb completes on its own
//!   threads the same way)
//! - isochronous streams: registered with the driver once, each slot one
//!   overlapped IOCTL whose event is the slot's wait handle
//!
//! Errors keep WinUSB's codes (driver_proto::status), so the transport
//! reads a stall, a cancel or a gone adapter the same on both links.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use driver_proto::status::win32;
use driver_proto::{
    ConfigRequest, ControlRequest, DeviceInfo, InterfaceRequest, IsochRegister, IsochStream, IsochTransfer, PipeEntry,
    PipeRequest, VersionInfo, Wire, ioctl,
};
use nusb::Speed;
use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, InterfaceDescriptor, TransferType};
use nusb::transfer::{Buffer, Completion, ControlIn, ControlOut, TransferError};
use win_sys::usb_isoch::{Event, wait_any};

use self::port::{CANCEL_WAIT, call, finish};
pub use self::port::{DriverPort, PortDevice, PortFile, PortIo, SystemPort};
use super::{
    FoundDevice, IsochInStream, IsochOutStream, LinkDevice, LinkError, LinkInterface, LinkMethod, LinkPipe, PipeInfo,
    Unavailable, UsbLink, WaitHandle, Win32Error,
};
use crate::usb::{OpenRefusal, UsbCandidate};

pub mod port;

/// The handshake and other requests that only read the driver's state
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
/// Claim, release, alternate settings, reset and abort: the driver does
/// them at once, or within a control transfer's time
const STATE_TIMEOUT: Duration = Duration::from_secs(10);
/// A control transfer's own timeout is the driver's; the app waits this much
/// longer for its answer
const CONTROL_GRACE: Duration = Duration::from_secs(1);
/// First read of a configuration descriptor
const CONFIG_FIRST_READ: usize = 1024;
/// How often a pipe thread looks at its queue while nothing completes
const PIPE_POLL: Duration = Duration::from_millis(100);
/// How long a closing pipe waits for its cancelled transfers
const PIPE_STOP_WAIT: Duration = Duration::from_secs(2);

/// Adapters on BlueCaster's own driver, through port `P`
#[derive(Debug, Clone, Default)]
pub struct DriverLink<P: DriverPort = SystemPort> {
    port: Arc<P>,
}

impl<P: DriverPort> DriverLink<P> {
    pub fn with_port(port: P) -> DriverLink<P> {
        DriverLink { port: Arc::new(port) }
    }
}

/// The Win32 error of a transfer as the transport reads it: WinUSB's
/// meaning (nusb's own table)
fn transfer_error(code: Win32Error) -> TransferError {
    match code {
        win32::GEN_FAILURE => TransferError::Stall,
        win32::REQUEST_ABORTED | win32::TIMEOUT | win32::SEM_TIMEOUT | win32::OPERATION_ABORTED => {
            TransferError::Cancelled
        }
        win32::FILE_NOT_FOUND | win32::DEVICE_NOT_CONNECTED | win32::NO_SUCH_DEVICE => TransferError::Disconnected,
        e => TransferError::Unknown(e),
    }
}

fn refusal(code: Win32Error) -> OpenRefusal {
    match code {
        win32::ACCESS_DENIED | win32::SHARING_VIOLATION | win32::BUSY => OpenRefusal::Busy,
        win32::FILE_NOT_FOUND | win32::DEVICE_NOT_CONNECTED | win32::NO_SUCH_DEVICE => OpenRefusal::Disconnected,
        _ => OpenRefusal::Other,
    }
}

fn link_error(what: &str, code: Win32Error) -> LinkError {
    LinkError::new(refusal(code), Some(code), format!("{what}: error {code}"))
}

/// A compatible ID's class triple (`USB\Class_E0&SubClass_01&Prot_01`)
fn class_of(ids: &[String]) -> (u8, u8, u8) {
    ids.iter()
        .find_map(|id| win_sys::usb_adapters::parse_usb_class_id(id))
        .map(|c| (c.class, c.subclass, c.protocol))
        .unwrap_or((0, 0, 0))
}

impl<P: DriverPort> UsbLink for DriverLink<P> {
    /// The device interface path
    type Token = String;
    type Device = DriverDevice<P::File>;

    fn method(&self) -> LinkMethod {
        LinkMethod::Driver
    }

    fn driver_name(&self) -> &'static str {
        "BlueCaster driver"
    }

    fn available(&self) -> Result<(), Unavailable> {
        // A device on the driver answers for it; otherwise the service
        match self.port.devices() {
            Ok(d) if !d.is_empty() => return Ok(()),
            Ok(_) => {}
            Err(e) => tracing::debug!("USB: listing the BlueCaster driver's devices failed: {e}"),
        }
        match self.port.installed() {
            Ok(true) => Ok(()),
            Ok(false) => Err(Unavailable::NotInstalled),
            Err(e) => Err(Unavailable::Unknown(e)),
        }
    }

    fn accepts(&self, candidate: &UsbCandidate) -> bool {
        candidate.driver.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(driver_proto::SERVICE_NAME))
    }

    fn list(&self) -> Result<Vec<FoundDevice<String>>, String> {
        let devices = self.port.devices()?;
        Ok(devices
            .into_iter()
            .filter_map(|d| {
                let (vid, pid) = win_sys::usb_adapters::parse_vid_pid(&d.instance_id)?;
                Some(FoundDevice {
                    vid,
                    pid,
                    class: class_of(&d.compatible_ids),
                    interfaces: Vec::new(),
                    driver: d.service,
                    product: d.name,
                    location: "driver interface".into(),
                    instance_id: d.instance_id,
                    token: d.path,
                })
            })
            .collect())
    }

    fn open(&self, device: &FoundDevice<String>) -> Result<DriverDevice<P::File>, LinkError> {
        let file = self.port.open(&device.token).map_err(|e| link_error("cannot open the driver's device", e))?;
        DriverDevice::new(Arc::new(file))
    }
}

/// An adapter opened through the driver: its descriptors, read at open
pub struct DriverDevice<F: PortFile> {
    file: Arc<F>,
    info: DeviceInfo,
    /// Each configuration's descriptor by index
    configs: Vec<Arc<Vec<u8>>>,
}

impl<F: PortFile> DriverDevice<F> {
    fn new(file: Arc<F>) -> Result<DriverDevice<F>, LinkError> {
        let version = call(&*file, ioctl::GET_VERSION, &[], vec![0; VersionInfo::SIZE], QUERY_TIMEOUT)
            .map_err(|e| link_error("the driver did not answer the version request", e))?;
        let version = VersionInfo::decode(&version).ok_or(LinkError::mismatch(driver_proto::Mismatch::NotOurs))?;
        version.compatible().map_err(LinkError::mismatch)?;
        tracing::debug!(
            "USB: BlueCaster driver {}.{}.{}.{}, protocol {}.{}, capabilities 0x{:x}",
            version.driver_version[0],
            version.driver_version[1],
            version.driver_version[2],
            version.driver_version[3],
            version.protocol_major,
            version.protocol_minor,
            version.capabilities
        );
        let info = call(&*file, ioctl::GET_DEVICE_INFO, &[], vec![0; DeviceInfo::SIZE], QUERY_TIMEOUT)
            .map_err(|e| link_error("cannot read the device information", e))?;
        let info = DeviceInfo::decode(&info)
            .ok_or_else(|| LinkError::new(OpenRefusal::Other, None, "the device information is malformed"))?;
        if DeviceDescriptor::new(&info.device_descriptor).is_none() {
            return Err(LinkError::new(OpenRefusal::Other, None, "the device descriptor is malformed"));
        }
        let mut configs = Vec::new();
        for index in 0..info.num_configurations.max(1) {
            configs.push(Arc::new(config_descriptor(&*file, index)?));
        }
        Ok(DriverDevice { file, info, configs })
    }

    fn active(&self) -> Option<&Arc<Vec<u8>>> {
        self.configs.get(self.info.active_configuration as usize)
    }
}

/// Configuration descriptor `index`, read again whole when the first read
/// was cut short
fn config_descriptor<F: PortFile>(file: &F, index: u8) -> Result<Vec<u8>, LinkError> {
    let request = ConfigRequest { index, ..Default::default() }.to_bytes();
    let mut len = CONFIG_FIRST_READ;
    loop {
        let data = call(file, ioctl::GET_CONFIG_DESCRIPTOR, &request, vec![0; len], QUERY_TIMEOUT)
            .map_err(|e| link_error("cannot read the configuration descriptor", e))?;
        let total = data.get(2..4).map_or(0, |t| u16::from_le_bytes([t[0], t[1]]) as usize);
        if total > data.len() && len < total {
            len = total;
            continue;
        }
        if ConfigurationDescriptor::new(&data).is_none() {
            return Err(LinkError::new(OpenRefusal::Other, None, "the configuration descriptor is malformed"));
        }
        return Ok(data);
    }
}

impl<F: PortFile> LinkDevice for DriverDevice<F> {
    type Interface = DriverInterface<F>;

    fn device_descriptor(&self) -> DeviceDescriptor {
        // Checked in new
        DeviceDescriptor::new(&self.info.device_descriptor).expect("device descriptor")
    }

    fn speed(&self) -> Option<Speed> {
        match driver_proto::Speed::from_u8(self.info.speed) {
            driver_proto::Speed::Low => Some(Speed::Low),
            driver_proto::Speed::Full => Some(Speed::Full),
            driver_proto::Speed::High => Some(Speed::High),
            driver_proto::Speed::Super => Some(Speed::Super),
            driver_proto::Speed::SuperPlus => Some(Speed::SuperPlus),
            driver_proto::Speed::Unknown => None,
        }
    }

    fn active_configuration(&self) -> Result<ConfigurationDescriptor<'_>, String> {
        self.active().and_then(|c| ConfigurationDescriptor::new(c)).ok_or_else(|| "no active configuration".to_owned())
    }

    fn configurations(&self) -> Vec<ConfigurationDescriptor<'_>> {
        self.configs.iter().filter_map(|c| ConfigurationDescriptor::new(c)).collect()
    }

    fn claim_interface(&self, number: u8) -> Result<DriverInterface<F>, LinkError> {
        let config =
            self.active().cloned().ok_or_else(|| LinkError::new(OpenRefusal::Other, None, "no configuration"))?;
        let request = InterfaceRequest { interface: number, ..Default::default() }.to_bytes();
        call(&*self.file, ioctl::CLAIM_INTERFACE, &request, Vec::new(), STATE_TIMEOUT)
            .map_err(|e| link_error(&format!("cannot claim interface {number}"), e))?;
        let inner = Arc::new(InterfaceInner { file: self.file.clone(), number, alt: AtomicU8::new(0), config });
        let alt = call(&*self.file, ioctl::GET_ALT_SETTING, &request, vec![0; InterfaceRequest::SIZE], STATE_TIMEOUT)
            .ok()
            .and_then(|b| InterfaceRequest::decode(&b))
            .map_or(0, |r| r.alt);
        inner.alt.store(alt, Ordering::Release);
        Ok(DriverInterface(inner))
    }
}

/// What every clone of an interface, and its pipes and streams, share;
/// released when the last of them goes
struct InterfaceInner<F: PortFile> {
    file: Arc<F>,
    number: u8,
    alt: AtomicU8,
    config: Arc<Vec<u8>>,
}

impl<F: PortFile> InterfaceInner<F> {
    fn request(&self, alt: u8) -> [u8; InterfaceRequest::SIZE] {
        InterfaceRequest { interface: self.number, alt, ..Default::default() }.to_bytes()
    }
}

fn pipe_request(pipe: u8) -> [u8; PipeRequest::SIZE] {
    PipeRequest { pipe, ..Default::default() }.to_bytes()
}

impl<F: PortFile> Drop for InterfaceInner<F> {
    fn drop(&mut self) {
        let request = self.request(0);
        if let Err(e) = call(&*self.file, ioctl::RELEASE_INTERFACE, &request, Vec::new(), STATE_TIMEOUT) {
            tracing::debug!("USB: releasing interface {}: error {e}", self.number);
        }
    }
}

/// A claimed interface (clones share it)
pub struct DriverInterface<F: PortFile>(Arc<InterfaceInner<F>>);

impl<F: PortFile> Clone for DriverInterface<F> {
    fn clone(&self) -> Self {
        DriverInterface(self.0.clone())
    }
}

impl<F: PortFile> DriverInterface<F> {
    /// A bulk / interrupt pipe of the current alternate setting
    fn pipe(&self, address: u8, kind: TransferType) -> Result<DriverPipe<F>, LinkError> {
        let endpoint = super::current_descriptor(self).and_then(|a| {
            a.endpoints().find(|e| e.address() == address).map(|e| (e.transfer_type(), e.max_packet_size()))
        });
        match endpoint {
            Some((t, max_packet)) if t == kind => Ok(DriverPipe::new(self.0.clone(), address, max_packet)),
            _ => Err(LinkError::new(
                OpenRefusal::Other,
                Some(win32::INVALID_PARAMETER),
                format!("no {kind:?} endpoint 0x{address:02x} in interface {} now", self.0.number),
            )),
        }
    }

    fn control(&self, ioctl: u32, setup: [u8; 8], data: Vec<u8>, flags: u32, timeout: Duration) -> Result<u32, u32> {
        let timeout_ms = timeout.as_millis().clamp(1, driver_proto::MAX_CONTROL_TIMEOUT_MS as u128) as u32;
        let request = ControlRequest { setup, timeout_ms, flags }.to_bytes();
        let wait = Duration::from_millis(timeout_ms as u64) + CONTROL_GRACE;
        let mut io = self.0.file.start(ioctl, &request, data)?;
        finish(&mut io, wait)
    }

    fn control_data(&self, setup: [u8; 8], length: u16, timeout: Duration) -> Result<Vec<u8>, u32> {
        let timeout_ms = timeout.as_millis().clamp(1, driver_proto::MAX_CONTROL_TIMEOUT_MS as u128) as u32;
        let request = ControlRequest { setup, timeout_ms, flags: 0 }.to_bytes();
        let wait = Duration::from_millis(timeout_ms as u64) + CONTROL_GRACE;
        call(&*self.0.file, ioctl::CONTROL_IN, &request, vec![0; length as usize], wait)
    }

    fn register(&self, register: IsochRegister) -> Result<IsochStream, Win32Error> {
        let answer = call(
            &*self.0.file,
            ioctl::ISOCH_REGISTER,
            &register.to_bytes(),
            vec![0; IsochStream::SIZE],
            STATE_TIMEOUT,
        )?;
        IsochStream::decode(&answer).ok_or(win32::INVALID_PARAMETER)
    }
}

/// The SETUP packet of a request (nusb's own layout)
fn setup(
    direction_in: bool,
    control_type: u8,
    recipient: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
) -> [u8; 8] {
    let [vl, vh] = value.to_le_bytes();
    let [il, ih] = index.to_le_bytes();
    let [ll, lh] = length.to_le_bytes();
    [(u8::from(direction_in) << 7) | (control_type << 5) | recipient, request, vl, vh, il, ih, ll, lh]
}

fn count(v: usize) -> Result<u32, Win32Error> {
    u32::try_from(v).map_err(|_| win32::INVALID_PARAMETER)
}

impl<F: PortFile> LinkInterface for DriverInterface<F> {
    type InterruptIn = DriverPipe<F>;
    type InterruptOut = DriverPipe<F>;
    type BulkIn = DriverPipe<F>;
    type BulkOut = DriverPipe<F>;
    type IsochIn = DriverIsochIn<F>;
    type IsochOut = DriverIsochOut<F>;

    fn descriptors(&self) -> Vec<InterfaceDescriptor<'_>> {
        ConfigurationDescriptor::new(&self.0.config)
            .into_iter()
            .flat_map(|c| c.interface_alt_settings())
            .filter(|a| a.interface_number() == self.0.number)
            .collect()
    }

    fn alt_setting(&self) -> u8 {
        self.0.alt.load(Ordering::Acquire)
    }

    fn set_alt_setting(&self, alt: u8) -> Result<(), LinkError> {
        call(&*self.0.file, ioctl::SET_ALT_SETTING, &self.0.request(alt), Vec::new(), STATE_TIMEOUT)
            .map_err(|e| link_error(&format!("cannot select alt {alt} of interface {}", self.0.number), e))?;
        self.0.alt.store(alt, Ordering::Release);
        Ok(())
    }

    fn interrupt_in(&self, address: u8) -> Result<DriverPipe<F>, LinkError> {
        self.pipe(address, TransferType::Interrupt)
    }

    fn interrupt_out(&self, address: u8) -> Result<DriverPipe<F>, LinkError> {
        self.pipe(address, TransferType::Interrupt)
    }

    fn bulk_in(&self, address: u8) -> Result<DriverPipe<F>, LinkError> {
        self.pipe(address, TransferType::Bulk)
    }

    fn bulk_out(&self, address: u8) -> Result<DriverPipe<F>, LinkError> {
        self.pipe(address, TransferType::Bulk)
    }

    fn control_in(&self, request: ControlIn, timeout: Duration) -> Result<Vec<u8>, TransferError> {
        let setup = setup(
            true,
            request.control_type as u8,
            request.recipient as u8,
            request.request,
            request.value,
            request.index,
            request.length,
        );
        self.control_data(setup, request.length, timeout).map_err(transfer_error)
    }

    fn control_out(&self, request: ControlOut<'_>, timeout: Duration) -> Result<(), TransferError> {
        let Ok(length) = u16::try_from(request.data.len()) else { return Err(TransferError::InvalidArgument) };
        let setup = setup(
            false,
            request.control_type as u8,
            request.recipient as u8,
            request.request,
            request.value,
            request.index,
            length,
        );
        self.control(ioctl::CONTROL_OUT, setup, request.data.to_vec(), 0, timeout).map(|_| ()).map_err(transfer_error)
    }

    fn control_out_raw(&self, setup: [u8; 8], data: &[u8], timeout: Duration) -> Result<u32, Win32Error> {
        let flags = driver_proto::CONTROL_RAW;
        self.control(ioctl::CONTROL_OUT, setup, data.to_vec(), flags, timeout).map(|_| data.len() as u32)
    }

    fn isoch_pipes(&self, alt: u8) -> Result<Vec<PipeInfo>, Win32Error> {
        let answer = call(
            &*self.0.file,
            ioctl::QUERY_PIPES,
            &self.0.request(alt),
            vec![0; driver_proto::MAX_PIPES * PipeEntry::SIZE],
            STATE_TIMEOUT,
        )?;
        Ok(answer
            .as_chunks::<{ PipeEntry::SIZE }>()
            .0
            .iter()
            .filter_map(|e| PipeEntry::decode(e))
            .map(|p| PipeInfo {
                id: p.address,
                isochronous: p.kind == driver_proto::PIPE_ISOCHRONOUS,
                max_packet_size: p.max_packet_size,
                interval: p.interval,
                max_bytes_per_interval: p.max_bytes_per_interval,
            })
            .collect())
    }

    fn isoch_in(
        &self,
        pipe: u8,
        transfers: usize,
        packets: usize,
        packet_len: usize,
    ) -> Result<DriverIsochIn<F>, Win32Error> {
        let (transfers, packets, packet_len) =
            (count(transfers.max(1))?, count(packets.max(1))?, count(packet_len.max(1))?);
        let stream =
            self.register(IsochRegister { pipe, slots: transfers, packets, packet_len, ..Default::default() })?;
        let (_, total) = driver_proto::isoch_read_len(packets, packet_len).ok_or(win32::INVALID_PARAMETER)?;
        Ok(DriverIsochIn {
            slots: Slots::new(self.0.clone(), pipe, stream.stream, transfers as usize, total)?,
            packets,
        })
    }

    fn isoch_out(&self, pipe: u8, slots: usize, slot_len: usize) -> Result<DriverIsochOut<F>, Win32Error> {
        let (n, len) = (count(slots.max(1))?, count(slot_len.max(1))?);
        let stream =
            self.register(IsochRegister { pipe, slots: n, packets: 0, packet_len: len, ..Default::default() })?;
        Ok(DriverIsochOut {
            slots: Slots::new(self.0.clone(), pipe, stream.stream, n as usize, len as usize)?,
            slot_len: len as usize,
        })
    }
}

// ---- Bulk and interrupt pipes ----

/// A transfer the pipe thread has, oldest first
enum InFlight<I> {
    Started {
        io: I,
        requested: usize,
    },
    /// The driver refused it at once (kept in order)
    Refused {
        requested: usize,
        code: Win32Error,
    },
}

#[derive(Default)]
struct PipeQueue {
    /// Submitted, not yet started
    start: VecDeque<Buffer>,
    done: VecDeque<Completion>,
    waker: Option<Waker>,
    cancel: bool,
    stop: bool,
}

struct PipeShared {
    queue: Mutex<PipeQueue>,
    completed: Condvar,
    /// Wakes the pipe thread: something submitted, cancel or stop
    kick: Event,
}

impl PipeShared {
    fn lock(&self) -> MutexGuard<'_, PipeQueue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A bulk or interrupt pipe on the driver
pub struct DriverPipe<F: PortFile> {
    interface: Arc<InterfaceInner<F>>,
    address: u8,
    max_packet: usize,
    /// Submitted and not yet returned by a completion
    pending: usize,
    shared: Arc<PipeShared>,
    thread: Option<JoinHandle<()>>,
}

impl<F: PortFile> DriverPipe<F> {
    fn new(interface: Arc<InterfaceInner<F>>, address: u8, max_packet: usize) -> DriverPipe<F> {
        let shared = Arc::new(PipeShared {
            queue: Mutex::new(PipeQueue::default()),
            completed: Condvar::new(),
            kick: Event::new(false).expect("an event for a USB pipe"),
        });
        let thread = {
            let (file, shared) = (interface.file.clone(), shared.clone());
            std::thread::Builder::new()
                .name(format!("usb-drv-0x{address:02x}"))
                .spawn(move || pipe_loop(&*file, address, &shared))
                .map_err(|e| tracing::error!("USB: no thread for pipe 0x{address:02x}: {e}"))
                .ok()
        };
        DriverPipe { interface, address, max_packet, pending: 0, shared, thread }
    }
}

impl<F: PortFile> Drop for DriverPipe<F> {
    fn drop(&mut self) {
        {
            let mut q = self.shared.lock();
            q.stop = true;
            q.cancel = true;
        }
        self.shared.kick.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A completed request as the transport's completion
fn completion<I: PortIo>(io: &mut I, result: Result<u32, Win32Error>, is_in: bool, requested: usize) -> Completion {
    let mut data = io.take_buffer();
    let n = result.map_or(0, |n| (n as usize).min(data.len()));
    if is_in {
        data.truncate(n);
    }
    let mut buffer = Buffer::from(data);
    if is_in && buffer.capacity() >= requested {
        buffer.set_requested_len(requested);
    }
    Completion { buffer, actual_len: n, status: result.map(|_| ()).map_err(transfer_error) }
}

/// The pipe thread: starts what was submitted, in order, and hands back
/// completions in the same order
fn pipe_loop<F: PortFile>(file: &F, address: u8, shared: &PipeShared) {
    let is_in = address & 0x80 != 0;
    let code = if is_in { ioctl::READ_PIPE } else { ioctl::WRITE_PIPE };
    let request = pipe_request(address);
    let mut in_flight: VecDeque<InFlight<F::Io>> = VecDeque::new();
    let mut stopping: Option<Instant> = None;
    loop {
        let (start, cancel, stop) = {
            let mut q = shared.lock();
            (std::mem::take(&mut q.start), std::mem::take(&mut q.cancel), q.stop)
        };
        for buffer in start {
            let requested = buffer.requested_len();
            let mut data = buffer.into_vec();
            if is_in {
                data.clear();
                data.resize(requested, 0);
            }
            match file.start(code, &request, data) {
                Ok(io) => in_flight.push_back(InFlight::Started { io, requested }),
                Err(code) => in_flight.push_back(InFlight::Refused { requested, code }),
            }
        }
        if cancel {
            // ABORT_PIPE ends what the driver has queued, CancelIoEx the rest
            if let Err(e) = call(file, ioctl::ABORT_PIPE, &request, Vec::new(), CANCEL_WAIT) {
                tracing::debug!("USB: abort of pipe 0x{address:02x}: error {e}");
            }
            for f in &in_flight {
                if let InFlight::Started { io, .. } = f {
                    io.cancel();
                }
            }
        }
        if stop && stopping.is_none() {
            stopping = Some(Instant::now());
        }
        // Hand back what completed, oldest first
        let mut returned = Vec::new();
        loop {
            let c = match in_flight.front_mut() {
                None => break,
                Some(InFlight::Refused { requested, code }) => {
                    let (requested, code) = (*requested, *code);
                    Completion { buffer: Buffer::new(requested), actual_len: 0, status: Err(transfer_error(code)) }
                }
                Some(InFlight::Started { io, requested }) => {
                    let Some(result) = io.poll() else { break };
                    let requested = *requested;
                    completion(io, result, is_in, requested)
                }
            };
            in_flight.pop_front();
            returned.push(c);
        }
        if !returned.is_empty() {
            let waker = {
                let mut q = shared.lock();
                q.done.extend(returned);
                q.waker.take()
            };
            shared.completed.notify_all();
            if let Some(w) = waker {
                w.wake();
            }
        }
        if let Some(at) = stopping {
            if in_flight.is_empty() {
                break;
            }
            if at.elapsed() > PIPE_STOP_WAIT {
                // The port keeps the buffers of requests that never return
                tracing::warn!(target: "hci", "USB: {} transfer(s) on pipe 0x{address:02x} did not return", in_flight.len());
                break;
            }
        }
        match in_flight.front() {
            Some(InFlight::Started { io, .. }) => {
                wait_any(&[shared.kick.wait_handle(), io.wait_handle()], PIPE_POLL);
            }
            _ => {
                wait_any(&[shared.kick.wait_handle()], PIPE_POLL);
            }
        }
    }
}

impl<F: PortFile> LinkPipe for DriverPipe<F> {
    fn address(&self) -> u8 {
        self.address
    }

    fn max_packet_size(&self) -> usize {
        self.max_packet
    }

    fn pending(&self) -> usize {
        self.pending
    }

    fn submit(&mut self, buffer: Buffer) {
        self.pending += 1;
        self.shared.lock().start.push_back(buffer);
        self.shared.kick.set();
    }

    fn cancel_all(&mut self) {
        self.shared.lock().cancel = true;
        self.shared.kick.set();
    }

    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion> {
        if self.pending == 0 {
            return None;
        }
        let deadline = Instant::now() + timeout;
        let mut q = self.shared.lock();
        loop {
            if let Some(c) = q.done.pop_front() {
                drop(q);
                self.pending -= 1;
                return Some(c);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            q = self.shared.completed.wait_timeout(q, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn poll_next_complete(&mut self, cx: &mut Context<'_>) -> Poll<Completion> {
        let mut q = self.shared.lock();
        match q.done.pop_front() {
            Some(c) => {
                drop(q);
                self.pending -= 1;
                Poll::Ready(c)
            }
            None => {
                q.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    fn clear_halt(&mut self) -> Result<(), LinkError> {
        call(&*self.interface.file, ioctl::RESET_PIPE, &pipe_request(self.address), Vec::new(), STATE_TIMEOUT)
            .map(|_| ())
            .map_err(|e| link_error(&format!("cannot clear pipe 0x{:02x}", self.address), e))
    }
}

// ---- Isochronous streams ----

/// A registered stream's slots: each idle (its buffer here) or one pending
/// IOCTL
struct Slots<F: PortFile> {
    interface: Arc<InterfaceInner<F>>,
    pipe: u8,
    stream: u32,
    ios: Vec<Option<F::Io>>,
    buffers: Vec<Vec<u8>>,
    /// Bytes of a slot's buffer
    len: usize,
    /// The wait handle of an idle slot: never signalled
    idle: Event,
}

impl<F: PortFile> Slots<F> {
    fn new(
        interface: Arc<InterfaceInner<F>>,
        pipe: u8,
        stream: u32,
        n: usize,
        len: usize,
    ) -> Result<Slots<F>, Win32Error> {
        let idle = Event::new(true)?;
        Ok(Slots {
            interface,
            pipe,
            stream,
            ios: (0..n).map(|_| None).collect(),
            buffers: (0..n).map(|_| vec![0; len]).collect(),
            len,
            idle,
        })
    }

    fn submit(&mut self, ioctl: u32, slot: usize, data: Vec<u8>, continue_stream: bool) -> Result<(), Win32Error> {
        let Some(io) = self.ios.get_mut(slot) else { return Err(win32::INVALID_PARAMETER) };
        if io.is_some() {
            return Err(win32::BUSY);
        }
        let request = IsochTransfer {
            stream: self.stream,
            slot: slot as u32,
            flags: if continue_stream { driver_proto::ISOCH_CONTINUE } else { 0 },
            reserved: 0,
        };
        *io = Some(self.interface.file.start(ioctl, &request.to_bytes(), data)?);
        Ok(())
    }

    fn wait_handle(&self, slot: usize) -> WaitHandle<'_> {
        match self.ios.get(slot).and_then(Option::as_ref) {
            Some(io) => io.wait_handle(),
            None => self.idle.wait_handle(),
        }
    }

    /// Slot `slot`'s result once its IOCTL completed; its buffer is idle
    /// again then
    fn complete(&mut self, slot: usize) -> Option<Result<u32, Win32Error>> {
        let io = self.ios.get_mut(slot)?.as_mut()?;
        let result = io.poll()?;
        self.buffers[slot] = io.take_buffer();
        self.ios[slot] = None;
        Some(result)
    }

    fn abort(&mut self) -> bool {
        if self.ios.iter().all(Option::is_none) {
            return true;
        }
        if let Err(e) =
            call(&*self.interface.file, ioctl::ABORT_PIPE, &pipe_request(self.pipe), Vec::new(), CANCEL_WAIT)
        {
            tracing::debug!("USB: abort of pipe 0x{:02x}: error {e}", self.pipe);
        }
        let mut all = true;
        for slot in 0..self.ios.len() {
            let Some(io) = self.ios[slot].as_mut() else { continue };
            let _ = finish(io, CANCEL_WAIT);
            if self.complete(slot).is_none() {
                all = false;
            }
        }
        all
    }
}

impl<F: PortFile> Drop for Slots<F> {
    fn drop(&mut self) {
        if !self.abort() {
            tracing::error!("USB: an isochronous transfer on pipe 0x{:02x} did not return", self.pipe);
        }
        let request = IsochStream { stream: self.stream, ..Default::default() }.to_bytes();
        if let Err(e) = call(&*self.interface.file, ioctl::ISOCH_UNREGISTER, &request, Vec::new(), STATE_TIMEOUT) {
            tracing::debug!("USB: unregistering the stream of pipe 0x{:02x}: error {e}", self.pipe);
        }
    }
}

/// Isochronous IN transfers in fixed slots
pub struct DriverIsochIn<F: PortFile> {
    slots: Slots<F>,
    packets: u32,
}

impl<F: PortFile> IsochInStream for DriverIsochIn<F> {
    fn transfers(&self) -> usize {
        self.slots.ios.len()
    }

    fn submit(&mut self, slot: usize, continue_stream: bool) -> Result<(), Win32Error> {
        let len = self.slots.len;
        let Some(buffer) = self.slots.buffers.get_mut(slot) else { return Err(win32::INVALID_PARAMETER) };
        let mut data = std::mem::take(buffer);
        data.resize(len, 0);
        self.slots.submit(ioctl::ISOCH_READ, slot, data, continue_stream).inspect_err(|_| {
            // The buffer went with the refused request
            self.slots.buffers[slot] = vec![0; len];
        })
    }

    fn wait_handle(&self, slot: usize) -> WaitHandle<'_> {
        self.slots.wait_handle(slot)
    }

    fn complete(&mut self, slot: usize) -> Option<Result<(), Win32Error>> {
        self.slots.complete(slot).map(|r| r.map(|_| ()))
    }

    fn packets(&self, slot: usize) -> Vec<Result<&[u8], i32>> {
        if self.slots.ios.get(slot).is_none_or(Option::is_some) {
            return Vec::new();
        }
        driver_proto::isoch_read_packets(&self.slots.buffers[slot], self.packets).collect()
    }

    fn abort(&mut self) -> bool {
        self.slots.abort()
    }
}

/// Isochronous OUT transfers in fixed slots
pub struct DriverIsochOut<F: PortFile> {
    slots: Slots<F>,
    slot_len: usize,
}

impl<F: PortFile> IsochOutStream for DriverIsochOut<F> {
    fn slots(&self) -> usize {
        self.slots.ios.len()
    }

    fn submit(&mut self, slot: usize, data: &[u8], continue_stream: bool) -> Result<(), Win32Error> {
        if data.is_empty() || data.len() > self.slot_len {
            return Err(win32::INVALID_PARAMETER);
        }
        let Some(buffer) = self.slots.buffers.get_mut(slot) else { return Err(win32::INVALID_PARAMETER) };
        let mut bytes = std::mem::take(buffer);
        bytes.clear();
        bytes.extend_from_slice(data);
        let slot_len = self.slot_len;
        self.slots.submit(ioctl::ISOCH_WRITE, slot, bytes, continue_stream).inspect_err(|_| {
            self.slots.buffers[slot] = Vec::with_capacity(slot_len);
        })
    }

    fn wait_handle(&self, slot: usize) -> WaitHandle<'_> {
        self.slots.wait_handle(slot)
    }

    fn complete(&mut self, slot: usize) -> Option<Result<u32, Win32Error>> {
        self.slots.complete(slot)
    }

    fn abort(&mut self) -> bool {
        self.slots.abort()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_packets_match_nusb() {
        // GET_STATUS of endpoint 0x81
        assert_eq!(setup(true, 0, 2, 0, 0, 0x81, 2), [0x82, 0, 0, 0, 0x81, 0, 2, 0]);
        // An HCI command: class, device, OUT
        assert_eq!(setup(false, 1, 0, 0, 0, 0, 3), [0x20, 0, 0, 0, 0, 0, 3, 0]);
    }

    #[test]
    fn errors_read_as_winusb_ones() {
        assert_eq!(transfer_error(31), TransferError::Stall);
        assert_eq!(transfer_error(995), TransferError::Cancelled);
        assert_eq!(transfer_error(121), TransferError::Cancelled);
        assert_eq!(transfer_error(1167), TransferError::Disconnected);
        assert_eq!(transfer_error(433), TransferError::Disconnected);
        assert_eq!(transfer_error(57), TransferError::Unknown(57));
        // A second open: "in use", as the WinUSB link's error 5
        assert_eq!(refusal(5), OpenRefusal::Busy);
        assert_eq!(refusal(1167), OpenRefusal::Disconnected);
        assert_eq!(class_of(&[r"USB\Class_E0&SubClass_01&Prot_01".into()]), (0xE0, 1, 1));
        assert_eq!(class_of(&[]), (0, 0, 0));
    }
}
