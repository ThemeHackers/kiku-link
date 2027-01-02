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
//!   overlapped IOCTL whose event is the slot's wait handle. A read that
//!   lost every packet succeeds, with each packet's USBD status in
//!   [`IsochInStream::packets`]; a driver built before 2026-12-24 fails it
//!   with error 57 instead (same protocol: the transport handles both).
//!
//! Errors keep WinUSB's codes (driver_proto::status), so the transport
//! reads a stall, a cancel or a gone adapter the same on both links.
//!
//! Timing, for the lowest delay the driver allows:
//! - the pipe threads run at the priority of the transport threads they
//!   serve (`crate::thread_priority`: MMCSS "Pro Audio" in the service).
//!   An event read the pipe thread picks up late delays Number Of
//!   Completed Packets, and with it the next media packet.
//! - with a driver of protocol 1.1 ([`driver_proto::CAP_READ_TIME`]),
//!   interface 0's reads carry the time the driver completed them, so the
//!   link measures how late the app picked each one up ([`take_read_timing`],
//!   the stream health log)
//!
//! With a driver of protocol 1.2 ([`driver_proto::CAP_STATS`]), the link
//! reads the driver's own counters when the stream health log asks for them
//! ([`take_driver_stats`]) and once more when the adapter is closed.
//! [`driver_facts`] gives the last answer since the open to the Diagnostics
//! page and report, without asking the driver.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use driver_proto::status::win32;
use driver_proto::{
    ConfigRequest, ControlRequest, DeviceInfo, InterfaceRequest, IsochRegister, IsochStream, IsochTransfer, PipeEntry,
    PipeRequest, VersionInfo, Wire, ioctl,
};
pub use driver_proto::{DriverStats, TransferStats};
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
/// GET_STATS: the driver answers it at once
const STATS_TIMEOUT: Duration = Duration::from_millis(100);
/// Claim, release, alternate settings, reset and abort: the driver does
/// them at once, or within a control transfer's time
const STATE_TIMEOUT: Duration = Duration::from_secs(10);
/// CYCLE_PORT: the driver returns once the hub has the request
const CYCLE_TIMEOUT: Duration = Duration::from_secs(10);
/// A control transfer's own timeout is the driver's; the app waits this much
/// longer for its answer
const CONTROL_GRACE: Duration = Duration::from_secs(1);
/// First read of a configuration descriptor
const CONFIG_FIRST_READ: usize = 1024;
/// How often a pipe thread looks at its queue while nothing completes
const PIPE_POLL: Duration = Duration::from_millis(100);
/// How long a closing pipe waits for its cancelled transfers
const PIPE_STOP_WAIT: Duration = Duration::from_secs(2);
/// A read's lateness above this is a clock that does not match (ignored)
const READ_LATE_MAX_US: u64 = 10_000_000;

/// How late reads of one kind were picked up: counters since the last
/// [`take_read_timing`]
struct Lateness {
    reads: AtomicU64,
    sum_us: AtomicU64,
    max_us: AtomicU64,
    /// The pipe thread's part: from the driver's completion to the pipe
    /// thread seeing it
    pipe_max_us: AtomicU64,
}

impl Lateness {
    const fn new() -> Lateness {
        Lateness {
            reads: AtomicU64::new(0),
            sum_us: AtomicU64::new(0),
            max_us: AtomicU64::new(0),
            pipe_max_us: AtomicU64::new(0),
        }
    }

    fn each(&self, read: impl Fn(&AtomicU64) -> u64) -> LateReads {
        LateReads {
            reads: read(&self.reads),
            sum_us: read(&self.sum_us),
            max_us: read(&self.max_us),
            pipe_max_us: read(&self.pipe_max_us),
        }
    }

    /// The counters, starting them again
    fn take(&self) -> LateReads {
        self.each(|c| c.swap(0, Ordering::Relaxed))
    }

    fn peek(&self) -> LateReads {
        self.each(|c| c.load(Ordering::Relaxed))
    }
}

/// [`Lateness`] read out
#[derive(Debug, Clone, Copy, Default)]
struct LateReads {
    reads: u64,
    sum_us: u64,
    max_us: u64,
    pipe_max_us: u64,
}

impl LateReads {
    const NONE: LateReads = LateReads { reads: 0, sum_us: 0, max_us: 0, pipe_max_us: 0 };

    fn plus(self, o: LateReads) -> LateReads {
        LateReads {
            reads: self.reads + o.reads,
            sum_us: self.sum_us + o.sum_us,
            max_us: self.max_us.max(o.max_us),
            pipe_max_us: self.pipe_max_us.max(o.pipe_max_us),
        }
    }

    fn timing(self) -> Option<ReadTiming> {
        (self.reads > 0).then(|| ReadTiming {
            reads: self.reads,
            avg: Duration::from_micros(self.sum_us / self.reads),
            max: Duration::from_micros(self.max_us),
            pipe_max: Duration::from_micros(self.pipe_max_us),
        })
    }
}

/// Interface 0's event reads (Number Of Completed Packets among them) and
/// ACL / ISO data reads
static EVENT_READS: Lateness = Lateness::new();
static ACL_READS: Lateness = Lateness::new();

/// How late the app picked up reads the driver had completed: from the
/// driver's completion time ([`driver_proto::PIPE_READ_TIME`]) to the
/// transport's reader taking the data
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadTiming {
    pub reads: u64,
    pub avg: Duration,
    pub max: Duration,
    /// The longest part of that the link's own pipe thread took
    pub pipe_max: Duration,
}

/// Event reads and ACL reads since the last call; None: no timed read (a
/// driver before protocol 1.1, the WinUSB link, or nothing read)
pub fn take_read_timing() -> (Option<ReadTiming>, Option<ReadTiming>) {
    let mut known = known();
    let (events, acl) = (EVENT_READS.take(), ACL_READS.take());
    known.events = known.events.plus(events);
    known.acl = known.acl.plus(acl);
    (events.timing(), acl.timing())
}

/// What is known of the driver under an open adapter, since the open.
/// Numbers only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverFacts {
    /// The driver's answer to the handshake
    pub version: VersionInfo,
    /// As [`take_read_timing`]
    pub events: Option<ReadTiming>,
    pub acl: Option<ReadTiming>,
    /// As of the last [`take_driver_stats`]; None before the first, and with
    /// a driver before protocol 1.2
    pub stats: Option<DriverStats>,
}

/// Behind [`driver_facts`]
struct Known {
    open: Vec<KnownDriver>,
    /// Reads taken by [`take_read_timing`] since the open
    events: LateReads,
    acl: LateReads,
}

struct KnownDriver {
    /// Of [`DriverDevice`]
    id: u64,
    instance_id: String,
    version: VersionInfo,
    stats: Option<DriverStats>,
}

/// Never held over a request to the driver. Locked after [`COUNTING`].
static KNOWN: Mutex<Known> = Mutex::new(Known { open: Vec::new(), events: LateReads::NONE, acl: LateReads::NONE });

fn known() -> MutexGuard<'static, Known> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The driver of the open adapter `instance_id`; None: not open, or not on
/// BlueCaster driver. Sends the driver nothing: the counters are those the
/// stream health log read last.
pub fn driver_facts(instance_id: &str) -> Option<DriverFacts> {
    let known = known();
    let d = known.open.iter().find(|d| d.instance_id.eq_ignore_ascii_case(instance_id))?;
    Some(DriverFacts {
        version: d.version,
        events: known.events.plus(EVENT_READS.peek()).timing(),
        acl: known.acl.plus(ACL_READS.peek()).timing(),
        stats: d.stats,
    })
}

/// An adapter was opened: [`driver_facts`] knows it from here on
fn remember(id: u64, instance_id: &str, version: VersionInfo) {
    let mut known = known();
    // A second adapter opened for a moment (a probe) leaves the reads of
    // the first alone
    if known.open.is_empty() {
        (known.events, known.acl) = (LateReads::NONE, LateReads::NONE);
        EVENT_READS.take();
        ACL_READS.take();
    }
    known.open.push(KnownDriver { id, instance_id: instance_id.to_owned(), version, stats: None });
}

/// The driver's counters of the adapters this process has open, and what
/// closed ones counted since the last [`take_driver_stats`]
#[derive(Default)]
struct Counting {
    open: Vec<Counted>,
    closed: Option<DriverStats>,
}

/// An open adapter's counters
struct Counted {
    /// Of [`DriverDevice`]
    id: u64,
    /// GET_STATS; None: it failed (the adapter is gone)
    read: Box<dyn Fn() -> Option<DriverStats> + Send>,
    /// The answer at the open, and the last one
    first: DriverStats,
    last: DriverStats,
    /// The longest completion since the open
    completion_max: u64,
}

impl Counted {
    /// What the driver counted since the last call
    fn take(&mut self) -> Option<DriverStats> {
        let now = (self.read)()?;
        let counted = now.since(&self.last);
        self.last = now;
        self.completion_max = self.completion_max.max(now.completion_max);
        if let Some(d) = known().open.iter_mut().find(|d| d.id == self.id) {
            d.stats = Some(self.total());
        }
        Some(counted)
    }

    /// What the driver counted from the open to the last answer
    fn total(&self) -> DriverStats {
        DriverStats { completion_max: self.completion_max, ..self.last.since(&self.first) }
    }
}

static COUNTING: Mutex<Counting> = Mutex::new(Counting { open: Vec::new(), closed: None });

fn counting() -> MutexGuard<'static, Counting> {
    COUNTING.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the driver counted since the last call, or since the adapter was
/// opened; None: no adapter on a driver of protocol 1.2 or later. Asks the
/// driver (one short IOCTL), so not for a thread that carries packets.
pub fn take_driver_stats() -> Option<DriverStats> {
    let mut c = counting();
    let closed = c.closed.take();
    let open = c.open.iter_mut().filter_map(Counted::take);
    closed.into_iter().chain(open).reduce(|a, b| a.plus(&b))
}

fn read_stats<F: PortFile>(file: &F) -> Option<DriverStats> {
    match call(file, ioctl::GET_STATS, &[], vec![0; DriverStats::SIZE], STATS_TIMEOUT) {
        Ok(b) => DriverStats::decode(&b),
        Err(e) => {
            tracing::debug!("USB: the driver's counters could not be read: error {e}");
            None
        }
    }
}

/// The counters of an open adapter, one line for the log
fn stats_text(s: &DriverStats) -> String {
    let kind = |t: &driver_proto::TransferStats| {
        format!(
            "{} ({} B, failed {}, timed out {}, cancelled {})",
            t.completed, t.bytes, t.failed, t.timed_out, t.cancelled
        )
    };
    format!(
        "control {}, bulk/interrupt in {}, out {}, isochronous in {}, out {}; isochronous packets failed in {} out {}, \
         reads without one good packet {}, gaps {}; completions <= {:.1} us; power up {} down {}",
        kind(&s.control),
        kind(&s.pipe_in),
        kind(&s.pipe_out),
        kind(&s.isoch_in),
        kind(&s.isoch_out),
        s.isoch_in_packets_failed,
        s.isoch_out_packets_failed,
        s.isoch_reads_lost,
        s.isoch_gaps,
        s.completion_max as f64 / 10.0,
        s.d0_entries,
        s.d0_exits
    )
}

/// µs from `completed` (the driver's interrupt time) to now; None for a
/// time that cannot be right
fn late_us(completed: u64) -> Option<u64> {
    let now = win_sys::driver_port::interrupt_time_precise();
    let us = now.checked_sub(completed)? / 10;
    (completed != 0 && us <= READ_LATE_MAX_US).then_some(us)
}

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

/// ERROR_ACCESS_DENIED is a second open of the device (in use): a process
/// the device's security keeps out never gets here (`available`)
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
        let installed = match self.port.devices() {
            Ok(d) if !d.is_empty() => true,
            Ok(_) => false,
            Err(e) => {
                tracing::debug!("USB: listing the BlueCaster driver's devices failed: {e}");
                false
            }
        };
        if !installed {
            match self.port.installed() {
                Ok(true) => {}
                Ok(false) => return Err(Unavailable::NotInstalled),
                Err(e) => return Err(Unavailable::Unknown(e)),
            }
        }
        // Decided here, not from the open's error 5: the driver answers a
        // second open of a device with that too (in use, OpenRefusal::Busy)
        match self.port.may_open() {
            Some(false) => Err(Unavailable::NeedsService),
            Some(true) => Ok(()),
            None => {
                tracing::debug!("USB: cannot tell whether this process may open the BlueCaster driver's devices");
                Ok(())
            }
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
        DriverDevice::new(Arc::new(file), &device.instance_id)
    }
}

/// An adapter opened through the driver: its descriptors, read at open
pub struct DriverDevice<F: PortFile> {
    file: Arc<F>,
    info: DeviceInfo,
    /// Each configuration's descriptor by index, up to the first that could
    /// not be read
    configs: Vec<Arc<Vec<u8>>>,
    /// The driver offers [`driver_proto::PIPE_READ_TIME`]
    read_time: bool,
    /// The driver offers [`ioctl::CYCLE_PORT`]
    cycle_port: bool,
    /// Its entry in [`KNOWN`], and in [`COUNTING`] with a driver that has
    /// [`driver_proto::CAP_STATS`]
    id: u64,
}

/// The last look at the counters. The file stays open until the interfaces
/// are gone too, but nothing reads the counters after this, so
/// [`take_driver_stats`] never keeps a closed adapter open.
impl<F: PortFile> Drop for DriverDevice<F> {
    fn drop(&mut self) {
        known().open.retain(|d| d.id != self.id);
        let mut c = counting();
        let Some(at) = c.open.iter().position(|o| o.id == self.id) else { return };
        let mut counted = c.open.swap_remove(at);
        if let Some(rest) = counted.take() {
            c.closed = Some(c.closed.map_or(rest, |closed| closed.plus(&rest)));
        }
        drop(c);
        tracing::debug!("USB: the driver counted since the open: {}", stats_text(&counted.total()));
    }
}

/// Counts from here on what the driver does for `file`, of the device `id`
fn start_counting<F: PortFile>(file: &Arc<F>, id: u64) {
    let Some(first) = read_stats(&**file) else { return };
    let file = file.clone();
    let read = Box::new(move || read_stats(&*file));
    counting().open.push(Counted { id, read, first, last: first, completion_max: 0 });
}

impl<F: PortFile> DriverDevice<F> {
    fn new(file: Arc<F>, instance_id: &str) -> Result<DriverDevice<F>, LinkError> {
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
        if info.interfaces_left_out > 0 {
            tracing::warn!(
                "USB: the driver has no room for {} of the adapter's interfaces; they cannot be used",
                info.interfaces_left_out
            );
        }
        let configs = config_descriptors(&*file, info.num_configurations)?;
        let read_time = version.capabilities & driver_proto::CAP_READ_TIME != 0;
        tracing::debug!("USB: read completion times {}", if read_time { "on" } else { "not offered by the driver" });
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        remember(id, instance_id, version);
        if version.capabilities & driver_proto::CAP_STATS != 0 {
            start_counting(&file, id);
        } else {
            tracing::debug!("USB: the driver offers no counters");
        }
        let cycle_port = version.capabilities & driver_proto::CAP_CYCLE_PORT != 0;
        Ok(DriverDevice { file, info, configs, read_time, cycle_port, id })
    }

    fn active(&self) -> Option<&Arc<Vec<u8>>> {
        self.configs.get(self.info.active_configuration as usize)
    }
}

/// The descriptors of `count` configurations by index. The adapter runs on
/// configuration 0, so only that one must be readable. The list ends at the
/// first other one that is not: early drivers report the device descriptor's
/// count, but have at most 4 configurations.
fn config_descriptors<F: PortFile>(file: &F, count: u8) -> Result<Vec<Arc<Vec<u8>>>, LinkError> {
    let mut configs = vec![Arc::new(config_descriptor(file, 0)?)];
    for index in 1..count {
        match config_descriptor(file, index) {
            Ok(c) => configs.push(Arc::new(c)),
            Err(e) => {
                tracing::debug!("USB: {index} of {count} configurations read, the next one not: {e}");
                break;
            }
        }
    }
    Ok(configs)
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
        let inner = Arc::new(InterfaceInner {
            file: self.file.clone(),
            number,
            alt: AtomicU8::new(0),
            config,
            read_time: self.read_time,
        });
        let alt = call(&*self.file, ioctl::GET_ALT_SETTING, &request, vec![0; InterfaceRequest::SIZE], STATE_TIMEOUT)
            .ok()
            .and_then(|b| InterfaceRequest::decode(&b))
            .map_or(0, |r| r.alt);
        inner.alt.store(alt, Ordering::Release);
        Ok(DriverInterface(inner))
    }

    fn cycle_port(&self) -> Result<(), LinkError> {
        if !self.cycle_port {
            return Err(LinkError::new(OpenRefusal::Other, None, "the driver cannot reset the adapter's USB port"));
        }
        match call(&*self.file, ioctl::CYCLE_PORT, &[], Vec::new(), CYCLE_TIMEOUT) {
            Ok(_) => Ok(()),
            Err(e) => Err(link_error("the USB port was not reset", e)),
        }
    }
}

/// What every clone of an interface, and its pipes and streams, share;
/// released when the last of them goes
struct InterfaceInner<F: PortFile> {
    file: Arc<F>,
    number: u8,
    alt: AtomicU8,
    config: Arc<Vec<u8>>,
    /// The driver offers [`driver_proto::PIPE_READ_TIME`]
    read_time: bool,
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
            Some((t, max_packet)) if t == kind => Ok(DriverPipe::new(self.0.clone(), address, max_packet, kind)),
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

/// How a pipe's transfers go to the driver: fixed when it is made
#[derive(Debug, Clone, Copy)]
struct PipeSetup {
    address: u8,
    /// Reads carry their completion time ([`driver_proto::PIPE_READ_TIME`])
    timed: bool,
}

impl PipeSetup {
    fn is_in(self) -> bool {
        self.address & 0x80 != 0
    }

    /// Starts one transfer of `buffer` (a read: its requested length)
    fn start<F: PortFile>(self, file: &F, buffer: Buffer) -> InFlight<F::Io> {
        let requested = buffer.requested_len();
        let mut data = buffer.into_vec();
        let (code, flags) = if self.is_in() {
            data.clear();
            // The driver writes the completion time after the data
            let time = if self.timed { driver_proto::READ_TIME_LEN } else { 0 };
            data.resize(requested + time, 0);
            (ioctl::READ_PIPE, if self.timed { driver_proto::PIPE_READ_TIME } else { 0 })
        } else {
            (ioctl::WRITE_PIPE, 0)
        };
        let request = PipeRequest { pipe: self.address, flags, ..Default::default() }.to_bytes();
        match file.start(code, &request, data) {
            Ok(io) => InFlight::Started { io, requested },
            Err(code) => InFlight::Refused { requested, code },
        }
    }
}

/// A completion and, for a timed read, the driver's completion time
type Done = (Completion, Option<u64>);

#[derive(Default)]
struct PipeQueue {
    /// Submitted, not yet started
    start: VecDeque<Buffer>,
    done: VecDeque<Done>,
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
    setup: PipeSetup,
    max_packet: usize,
    /// Submitted and not yet returned by a completion
    pending: usize,
    /// Where its timed reads are counted
    lateness: Option<&'static Lateness>,
    shared: Arc<PipeShared>,
    thread: Option<JoinHandle<()>>,
}

impl<F: PortFile> DriverPipe<F> {
    fn new(interface: Arc<InterfaceInner<F>>, address: u8, max_packet: usize, kind: TransferType) -> DriverPipe<F> {
        // Interface 0's reads: HCI events and ACL / ISO data
        let lateness = match (interface.number, address & 0x80 != 0, kind) {
            (0, true, TransferType::Interrupt) => Some(&EVENT_READS),
            (0, true, TransferType::Bulk) => Some(&ACL_READS),
            _ => None,
        };
        let setup = PipeSetup { address, timed: lateness.is_some() && interface.read_time };
        let shared = Arc::new(PipeShared {
            queue: Mutex::new(PipeQueue::default()),
            completed: Condvar::new(),
            kick: Event::new(false).expect("an event for a USB pipe"),
        });
        let thread = {
            let (file, shared) = (interface.file.clone(), shared.clone());
            std::thread::Builder::new()
                .name(format!("usb-drv-0x{address:02x}"))
                .spawn(move || {
                    // It hands the transport its completions: as urgent as
                    // the thread waiting for them
                    let _priority = crate::thread_priority("USB driver pipe");
                    pipe_loop(&*file, setup, lateness, &shared)
                })
                .map_err(|e| tracing::error!("USB: no thread for pipe 0x{address:02x}: {e}"))
                .ok()
        };
        DriverPipe { interface, setup, max_packet, pending: 0, lateness, shared, thread }
    }

    /// A completion taken from the queue: counts a timed read's lateness
    fn take(&mut self, (c, time): Done) -> Completion {
        self.pending -= 1;
        if let (Some(lateness), Some(us)) = (self.lateness, time.and_then(late_us)) {
            lateness.reads.fetch_add(1, Ordering::Relaxed);
            lateness.sum_us.fetch_add(us, Ordering::Relaxed);
            lateness.max_us.fetch_max(us, Ordering::Relaxed);
        }
        c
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

/// A completed request as the transport's completion, and a timed read's
/// completion time
fn completion<I: PortIo>(io: &mut I, result: Result<u32, Win32Error>, setup: PipeSetup, requested: usize) -> Done {
    let mut data = io.take_buffer();
    let is_in = setup.is_in();
    let time = (setup.timed && result.is_ok()).then(|| driver_proto::read_time(&data)).flatten();
    if setup.timed && is_in {
        // The bytes after the data are the time
        data.truncate(requested);
    }
    let n = result.map_or(0, |n| (n as usize).min(data.len()));
    if is_in {
        data.truncate(n);
    }
    let mut buffer = Buffer::from(data);
    if is_in && buffer.capacity() >= requested {
        buffer.set_requested_len(requested);
    }
    (Completion { buffer, actual_len: n, status: result.map(|_| ()).map_err(transfer_error) }, time)
}

/// The pipe thread: starts what was submitted, in order, and hands back
/// completions in the same order
fn pipe_loop<F: PortFile>(file: &F, setup: PipeSetup, lateness: Option<&'static Lateness>, shared: &PipeShared) {
    let address = setup.address;
    let request = pipe_request(address);
    let mut in_flight: VecDeque<InFlight<F::Io>> = VecDeque::new();
    let mut stopping: Option<Instant> = None;
    // Both empty between rounds; they keep their room
    let mut start: VecDeque<Buffer> = VecDeque::new();
    let mut returned: Vec<Done> = Vec::new();
    loop {
        let (cancel, stop) = {
            let mut q = shared.lock();
            std::mem::swap(&mut q.start, &mut start);
            (std::mem::take(&mut q.cancel), q.stop)
        };
        for buffer in start.drain(..) {
            in_flight.push_back(setup.start(file, buffer));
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
        loop {
            let c = match in_flight.front_mut() {
                None => break,
                Some(InFlight::Refused { requested, code }) => {
                    let (requested, code) = (*requested, *code);
                    (
                        Completion { buffer: Buffer::new(requested), actual_len: 0, status: Err(transfer_error(code)) },
                        None,
                    )
                }
                Some(InFlight::Started { io, requested }) => {
                    let Some(result) = io.poll() else { break };
                    let requested = *requested;
                    completion(io, result, setup, requested)
                }
            };
            if let (Some(lateness), Some(us)) = (lateness, c.1.and_then(late_us)) {
                lateness.pipe_max_us.fetch_max(us, Ordering::Relaxed);
            }
            in_flight.pop_front();
            returned.push(c);
        }
        if !returned.is_empty() {
            let waker = {
                let mut q = shared.lock();
                q.done.extend(returned.drain(..));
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
        self.setup.address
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
                return Some(self.take(c));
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
                Poll::Ready(self.take(c))
            }
            None => {
                q.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    fn clear_halt(&mut self) -> Result<(), LinkError> {
        call(&*self.interface.file, ioctl::RESET_PIPE, &pipe_request(self.setup.address), Vec::new(), STATE_TIMEOUT)
            .map(|_| ())
            .map_err(|e| link_error(&format!("cannot clear pipe 0x{:02x}", self.setup.address), e))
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
        // How the transfers pending at the abort ended (open point 10 in
        // drivers/bluecaster-usb/README.md: a write can end with 57)
        let (mut done, mut errors) = (0usize, Vec::new());
        for slot in 0..self.ios.len() {
            let Some(io) = self.ios[slot].as_mut() else { continue };
            let _ = finish(io, CANCEL_WAIT);
            match self.complete(slot) {
                Some(Ok(_)) => done += 1,
                Some(Err(e)) => errors.push(e),
                None => all = false,
            }
        }
        tracing::debug!(
            "USB: abort of pipe 0x{:02x}: {done} transfer(s) completed, {} ended with errors {errors:?}",
            self.pipe,
            errors.len()
        );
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

    #[test]
    fn a_process_the_devices_keep_out_needs_the_service() {
        use crate::usb_link::fake::FakeSpec;
        use crate::usb_link::fake_driver::FakeDriverPort;
        let spec = || FakeSpec { driver: driver_proto::SERVICE_NAME, ..FakeSpec::adapter(0x0A12, 0x0001, false) };
        let link = |specs: Vec<FakeSpec>, installed: bool, may_open: Option<bool>| {
            let mut port = FakeDriverPort::new(specs);
            port.installed = installed;
            port.may_open = may_open;
            DriverLink::with_port(port)
        };
        // The service (LocalSystem) or an elevated administrator
        assert_eq!(link(vec![spec()], true, Some(true)).available(), Ok(()));
        // Anyone else: with an adapter on the driver, or only the driver
        assert_eq!(link(vec![spec()], true, Some(false)).available(), Err(Unavailable::NeedsService));
        assert_eq!(link(Vec::new(), true, Some(false)).available(), Err(Unavailable::NeedsService));
        // No driver at all comes first
        assert_eq!(link(Vec::new(), false, Some(false)).available(), Err(Unavailable::NotInstalled));
        // Cannot be checked: the open tells
        assert_eq!(link(vec![spec()], true, None).available(), Ok(()));
    }
}
