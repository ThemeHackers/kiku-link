//! BlueCaster's driver in memory (tests): a [`DriverPort`] that answers the
//! driver-proto IOCTLs the way the kernel driver does, checks every request
//! with driver-proto's own rules, and plays the adapters of
//! [`super::fake`] with the same [`FakeState`], so the transport scenarios
//! write the same log through either link.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use driver_logic::isoch::{ReadEnd, packet_result, read_end};
use driver_logic::stats::{Kind, Stats};
use driver_logic::status::{self, usbd};
use driver_proto::status::win32;
use driver_proto::{
    ConfigRequest, ControlRequest, DeviceInfo, InterfaceRequest, IsochRegister, IsochStream, IsochTransfer, PipeEntry,
    PipeRequest, VersionInfo, Wire, check, ioctl,
};
use nusb::descriptors::{ConfigurationDescriptor, TransferType};
use win_sys::usb_isoch::Event;

use super::driver::{DriverPort, PortDevice, PortFile, PortIo};
use super::fake::{EVENT_IN, FakeSpec, FakeState, HCI_RESET, IsochTransferIn};
use super::{WaitHandle, Win32Error};

/// What the fake driver's GET_VERSION answers, and whether it is installed
#[derive(Clone)]
pub(crate) struct FakeDriverPort {
    pub(crate) state: Arc<FakeState>,
    specs: Vec<Arc<FakeSpec>>,
    pub(crate) version: VersionInfo,
    pub(crate) installed: bool,
    /// What [`DriverPort::may_open`] answers; Some(false) refuses opens too,
    /// with the error the device's security gives
    pub(crate) may_open: Option<bool>,
    /// How many configurations GET_DEVICE_INFO reports
    pub(crate) configs_reported: u8,
    /// How many GET_CONFIG_DESCRIPTOR has, all with the adapter's descriptor
    pub(crate) configs_readable: u8,
    /// The driver's counters: they outlive each open
    stats: Arc<Stats>,
    ports: Arc<Ports>,
}

/// The adapters' USB ports: who is open, and who left after CYCLE_PORT
#[derive(Default)]
pub(crate) struct Ports {
    /// By adapter: open now (the driver takes one open at a time)
    open: Mutex<HashSet<usize>>,
    /// By adapter: how many looks at the device list it is still away
    away: Mutex<HashMap<usize, usize>>,
    /// How many looks a reset adapter stays away
    pub(crate) looks_away: AtomicUsize,
    /// CYCLE_PORT fails with this instead
    pub(crate) refuses: Mutex<Option<Win32Error>>,
}

impl FakeDriverPort {
    /// Adapters whose `driver` is the device's service (the driver's own:
    /// [`driver_proto::SERVICE_NAME`])
    pub(crate) fn new(specs: Vec<FakeSpec>) -> FakeDriverPort {
        let stats = Arc::new(Stats::default());
        stats.d0_entry();
        FakeDriverPort {
            stats,
            state: Arc::default(),
            specs: specs.into_iter().map(Arc::new).collect(),
            version: VersionInfo::current([0, 1, 0, 0]),
            installed: true,
            may_open: Some(true),
            configs_reported: 1,
            configs_readable: 1,
            ports: Arc::default(),
        }
    }

    pub(crate) fn ports(&self) -> Arc<Ports> {
        self.ports.clone()
    }
}

impl DriverPort for FakeDriverPort {
    type File = FakeFile;

    fn installed(&self) -> Result<bool, String> {
        Ok(self.installed)
    }

    fn devices(&self) -> Result<Vec<PortDevice>, String> {
        if !self.installed {
            return Ok(Vec::new());
        }
        let mut away = self.ports.away.lock().unwrap();
        away.retain(|_, looks| *looks > 0);
        let listed = self.specs.iter().enumerate().filter(|(i, _)| !away.contains_key(i));
        let listed = listed
            .map(|(i, s)| PortDevice {
                path: format!(r"\\?\fake#{i}"),
                instance_id: format!(r"USB\VID_{:04X}&PID_{:04X}\{i}", s.vid, s.pid),
                service: Some(s.driver.into()),
                name: None,
                compatible_ids: vec![r"USB\Class_E0&SubClass_01&Prot_01".into()],
            })
            .collect();
        away.values_mut().for_each(|looks| *looks -= 1);
        Ok(listed)
    }

    fn may_open(&self) -> Option<bool> {
        self.may_open
    }

    fn open(&self, path: &str) -> Result<FakeFile, Win32Error> {
        if self.may_open == Some(false) {
            return Err(win32::ACCESS_DENIED);
        }
        let index: usize = path.rsplit('#').next().and_then(|i| i.parse().ok()).ok_or(win32::FILE_NOT_FOUND)?;
        let spec = self.specs.get(index).ok_or(win32::FILE_NOT_FOUND)?.clone();
        if self.ports.away.lock().unwrap().contains_key(&index) {
            return Err(win32::FILE_NOT_FOUND);
        }
        if !self.ports.open.lock().unwrap().insert(index) {
            return Err(win32::ACCESS_DENIED);
        }
        self.state.note(format!("open {:04X}:{:04X}", spec.vid, spec.pid));
        self.stats.opened();
        let mut file =
            FakeFile::new(spec, self.state.clone(), self.version, self.stats.clone(), (index, self.ports.clone()));
        (file.configs_reported, file.configs_readable) = (self.configs_reported, self.configs_readable);
        Ok(file)
    }
}

/// A started request: done at once, or when the "device" answers
pub(crate) struct FakeIo(Arc<IoCell>);

struct IoCell {
    done: Event,
    result: Mutex<Option<Result<u32, Win32Error>>>,
    buffer: Mutex<Vec<u8>>,
}

impl IoCell {
    fn new(buffer: Vec<u8>) -> Arc<IoCell> {
        Arc::new(IoCell {
            done: Event::new(true).expect("event"),
            result: Mutex::new(None),
            buffer: Mutex::new(buffer),
        })
    }

    /// Completes it, once
    fn finish(&self, result: Result<u32, Win32Error>) {
        let mut r = self.result.lock().unwrap();
        if r.is_none() {
            *r = Some(result);
            self.done.set();
        }
    }
}

impl PortIo for FakeIo {
    fn wait_handle(&self) -> WaitHandle<'_> {
        self.0.done.wait_handle()
    }

    fn poll(&mut self) -> Option<Result<u32, Win32Error>> {
        *self.0.result.lock().unwrap()
    }

    fn cancel(&self) {
        self.0.finish(Err(win32::OPERATION_ABORTED));
    }

    fn take_buffer(&mut self) -> Vec<u8> {
        if self.0.result.lock().unwrap().is_none() {
            return Vec::new();
        }
        std::mem::take(&mut *self.0.buffer.lock().unwrap())
    }
}

/// Requests the device has not answered yet, by endpoint
#[derive(Default)]
struct Waiting {
    /// Reads, the bytes of data each takes, and whether it is timed
    /// (driver_proto::PIPE_READ_TIME: the time goes after the data)
    reads: HashMap<u8, Vec<(Arc<IoCell>, usize, bool)>>,
    /// Isochronous transfers and their packets and packet length: reads
    /// get what the test pushes on the pipe, writes are never answered
    isoch: HashMap<u8, Vec<(Arc<IoCell>, u32, u32)>>,
}

struct Registered {
    pipe: u8,
    slots: u32,
    packets: u32,
    packet_len: u32,
}

#[derive(Default)]
struct FileState {
    /// Claimed interfaces and their alternate settings
    claimed: HashMap<u8, u8>,
    streams: HashMap<u32, Registered>,
    next_stream: u32,
}

/// An open device of the fake driver
pub(crate) struct FakeFile {
    spec: Arc<FakeSpec>,
    state: Arc<FakeState>,
    version: VersionInfo,
    file: Mutex<FileState>,
    waiting: Arc<Mutex<Waiting>>,
    stats: Arc<Stats>,
    /// The adapter's place in the list
    port: (usize, Arc<Ports>),
    /// Its adapter left: every request fails
    gone: AtomicBool,
    /// Of [`FakeDriverPort`]
    configs_reported: u8,
    configs_readable: u8,
}

impl Drop for FakeFile {
    fn drop(&mut self) {
        self.port.1.open.lock().unwrap().remove(&self.port.0);
    }
}

impl FakeFile {
    fn new(
        spec: Arc<FakeSpec>,
        state: Arc<FakeState>,
        version: VersionInfo,
        stats: Arc<Stats>,
        port: (usize, Arc<Ports>),
    ) -> FakeFile {
        let waiting: Arc<Mutex<Waiting>> = Arc::default();
        // The "device": answers pending reads, oldest first, with what the
        // test pushed
        let (weak, fake, counted) = (Arc::downgrade(&waiting), state.clone(), stats.clone());
        std::thread::spawn(move || answer_reads(&weak, &fake, &counted));
        FakeFile {
            spec,
            state,
            version,
            file: Mutex::default(),
            waiting,
            stats,
            port,
            gone: AtomicBool::new(false),
            configs_reported: 1,
            configs_readable: 1,
        }
    }

    /// The adapter leaves: pending transfers end cancelled (as seen on the
    /// driver), the handle is dead, and the list has it again later
    fn cycle_port(&self) -> Result<u32, Win32Error> {
        let (index, ports) = &self.port;
        if let Some(e) = *ports.refuses.lock().unwrap() {
            return Err(e);
        }
        self.state.note("cycle port".into());
        ports.away.lock().unwrap().insert(*index, ports.looks_away.load(Ordering::SeqCst));
        self.gone.store(true, Ordering::SeqCst);
        let waiting = std::mem::take(&mut *self.waiting.lock().unwrap());
        let reads = waiting.reads.into_values().flatten().map(|(c, ..)| c);
        for cell in reads.chain(waiting.isoch.into_values().flatten().map(|(c, ..)| c)) {
            cell.finish(Err(win32::OPERATION_ABORTED));
        }
        Ok(0)
    }

    fn config(&self) -> ConfigurationDescriptor<'_> {
        ConfigurationDescriptor::new(&self.spec.config).expect("configuration")
    }

    /// The endpoint `address` of a claimed interface's current setting:
    /// (transfer type, max packet size, bInterval)
    fn endpoint(&self, address: u8) -> Option<(TransferType, usize, u8)> {
        let file = self.file.lock().unwrap();
        self.config()
            .interface_alt_settings()
            .filter(|a| file.claimed.get(&a.interface_number()) == Some(&a.alternate_setting()))
            .flat_map(|a| a.endpoints().collect::<Vec<_>>())
            .find(|e| e.address() == address)
            .map(|e| (e.transfer_type(), e.max_packet_size(), e.interval()))
    }

    fn has_interface(&self, number: u8, alt: u8) -> bool {
        self.config().interface_alt_settings().any(|a| a.interface_number() == number && a.alternate_setting() == alt)
    }

    /// Answers a request at once: Ok(bytes written into `buffer`)
    fn answer(&self, code: u32, input: &[u8], buffer: &mut [u8]) -> Result<u32, Win32Error> {
        let bad = win32::INVALID_PARAMETER;
        match code {
            ioctl::GET_VERSION => {
                expect_empty(input)?;
                put(buffer, &self.version.to_bytes())
            }
            ioctl::GET_DEVICE_INFO => {
                expect_empty(input)?;
                let mut device_descriptor = [0u8; 18];
                device_descriptor.copy_from_slice(&self.spec.device[..18]);
                let info = DeviceInfo {
                    speed: driver_proto::Speed::Full as u8,
                    num_configurations: self.configs_reported,
                    device_descriptor,
                    ..Default::default()
                };
                put(buffer, &info.to_bytes())
            }
            ioctl::GET_CONFIG_DESCRIPTOR => {
                let r = ConfigRequest::decode(input).ok_or(bad)?;
                let len = check::config_buffer(buffer.len()).map_err(|_| win32::INSUFFICIENT_BUFFER)?;
                if r.index >= self.configs_readable {
                    return Err(bad);
                }
                let n = len.min(self.spec.config.len());
                buffer[..n].copy_from_slice(&self.spec.config[..n]);
                Ok(n as u32)
            }
            ioctl::CLAIM_INTERFACE => {
                let r = InterfaceRequest::decode(input).ok_or(bad)?;
                if !self.has_interface(r.interface, 0) {
                    return Err(bad);
                }
                self.state.note(format!("claim {}", r.interface));
                self.file.lock().unwrap().claimed.entry(r.interface).or_insert(0);
                Ok(0)
            }
            ioctl::RELEASE_INTERFACE => {
                let r = InterfaceRequest::decode(input).ok_or(bad)?;
                self.file.lock().unwrap().claimed.remove(&r.interface).map(|_| 0).ok_or(bad)
            }
            ioctl::GET_ALT_SETTING => {
                let r = InterfaceRequest::decode(input).ok_or(bad)?;
                let alt = *self.file.lock().unwrap().claimed.get(&r.interface).ok_or(bad)?;
                put(buffer, &InterfaceRequest { alt, ..r }.to_bytes())
            }
            ioctl::SET_ALT_SETTING => {
                let r = InterfaceRequest::decode(input).ok_or(bad)?;
                if !self.has_interface(r.interface, r.alt) {
                    return Err(bad);
                }
                let mut file = self.file.lock().unwrap();
                let alt = file.claimed.get_mut(&r.interface).ok_or(bad)?;
                *alt = r.alt;
                self.state.note(format!("alt {}={}", r.interface, r.alt));
                Ok(0)
            }
            ioctl::QUERY_PIPES => {
                let r = InterfaceRequest::decode(input).ok_or(bad)?;
                let entries: Vec<u8> = self
                    .config()
                    .interface_alt_settings()
                    .filter(|a| a.interface_number() == r.interface && a.alternate_setting() == r.alt)
                    .flat_map(|a| a.endpoints().collect::<Vec<_>>())
                    .flat_map(|e| {
                        PipeEntry {
                            address: e.address(),
                            kind: e.transfer_type() as u8,
                            interval: e.interval(),
                            max_packet_size: e.max_packet_size() as u16,
                            max_bytes_per_interval: (e.max_packet_size() * e.packets_per_microframe() as usize) as u32,
                            ..Default::default()
                        }
                        .to_bytes()
                    })
                    .collect();
                put(buffer, &entries)
            }
            ioctl::CONTROL_IN | ioctl::CONTROL_OUT => {
                let result = self.control(code == ioctl::CONTROL_IN, input, buffer);
                // A stall was sent too; what the checks refuse was not
                match result {
                    Ok(n) => self.stats.transfer(Kind::Control, status::SUCCESS, n as usize, 1),
                    Err(win32::GEN_FAILURE) => self.stats.transfer(Kind::Control, status::UNSUCCESSFUL, 0, 1),
                    Err(_) => {}
                }
                result
            }
            ioctl::WRITE_PIPE => {
                let r = PipeRequest::decode(input).ok_or(bad)?;
                let n = check::pipe_transfer(false, buffer.len(), r.flags).map_err(|_| bad)?;
                match self.endpoint(r.pipe) {
                    Some((TransferType::Bulk | TransferType::Interrupt, ..)) if r.pipe & 0x80 == 0 => {}
                    _ => return Err(bad),
                }
                self.state.note(format!("out 0x{:02x} {:02x?}", r.pipe, &buffer[..n]));
                self.stats.transfer(Kind::PipeOut, status::SUCCESS, n, 1);
                Ok(n as u32)
            }
            ioctl::ABORT_PIPE => {
                let r = PipeRequest::decode(input).ok_or(bad)?;
                let mut w = self.waiting.lock().unwrap();
                let isoch_kind = if r.pipe & 0x80 != 0 { Kind::IsochIn } else { Kind::IsochOut };
                let isoch = w.isoch.remove(&r.pipe).unwrap_or_default().into_iter().map(|(c, ..)| (c, isoch_kind));
                let reads = w.reads.remove(&r.pipe).unwrap_or_default().into_iter().map(|(c, ..)| (c, Kind::PipeIn));
                for (cell, kind) in reads.chain(isoch) {
                    self.stats.transfer(kind, status::CANCELLED, 0, 1);
                    cell.finish(Err(win32::OPERATION_ABORTED));
                }
                Ok(0)
            }
            ioctl::RESET_PIPE => {
                let r = PipeRequest::decode(input).ok_or(bad)?;
                self.endpoint(r.pipe).ok_or(bad)?;
                self.state.note(format!("clear 0x{:02x}", r.pipe));
                Ok(0)
            }
            ioctl::ISOCH_REGISTER => {
                let r = IsochRegister::decode(input).ok_or(bad)?;
                let Some((TransferType::Isochronous, max_packet, interval)) = self.endpoint(r.pipe) else {
                    return Err(bad);
                };
                let pipe = check::IsochPipe {
                    is_in: r.pipe & 0x80 != 0,
                    bytes_per_interval: max_packet as u32,
                    high_speed: false,
                    interval,
                };
                let packet_len = check::isoch_register(&r, &pipe).map_err(|_| bad)?;
                if pipe.is_in {
                    self.state.note(format!("isoch_in 0x{:02x} {}x{}x{}", r.pipe, r.slots, r.packets, r.packet_len));
                } else {
                    self.state.note(format!("isoch_out 0x{:02x} {}x{}", r.pipe, r.slots, r.packet_len));
                }
                let mut file = self.file.lock().unwrap();
                file.next_stream += 1;
                let stream = file.next_stream;
                file.streams.insert(
                    stream,
                    Registered { pipe: r.pipe, slots: r.slots, packets: r.packets, packet_len: r.packet_len },
                );
                put(buffer, &IsochStream { stream, packet_len, ..Default::default() }.to_bytes())
            }
            ioctl::ISOCH_UNREGISTER => {
                let r = IsochStream::decode(input).ok_or(bad)?;
                self.file.lock().unwrap().streams.remove(&r.stream).map(|_| 0).ok_or(bad)
            }
            ioctl::CYCLE_PORT => {
                expect_empty(input)?;
                self.cycle_port()
            }
            ioctl::GET_STATS if self.version.capabilities & driver_proto::CAP_STATS != 0 => {
                check::stats(input.len(), buffer.len()).map_err(|e| match e {
                    check::Invalid::BufferTooSmall => win32::INSUFFICIENT_BUFFER,
                    _ => bad,
                })?;
                put(buffer, &self.stats.answer().to_bytes())
            }
            _ => Err(win32::INVALID_FUNCTION),
        }
    }

    fn control(&self, ioctl_in: bool, input: &[u8], buffer: &mut [u8]) -> Result<u32, Win32Error> {
        let r = ControlRequest::decode(input).ok_or(win32::INVALID_PARAMETER)?;
        check::control(ioctl_in, &r, buffer.len()).map_err(|_| win32::INVALID_PARAMETER)?;
        let s = r.setup;
        if r.flags & driver_proto::CONTROL_RAW != 0 {
            self.state.note(format!("raw {s:02x?} {:02x?}", &buffer[..]));
            return Ok(buffer.len() as u32);
        }
        // GET_STATUS of an endpoint
        if s[0] == 0x82 && s[1] == 0 {
            let address = s[4];
            self.state.note(format!("get_status 0x{address:02x}"));
            let halted = self.state.halted.lock().unwrap().contains(&address);
            buffer[..2].copy_from_slice(&[u8::from(halted), 0]);
            return Ok(2);
        }
        // An HCI command: class request 0 to the device
        if s[0] == 0x20 && s[1] == 0 {
            self.state.note(format!("command {:02x?}", &buffer[..]));
            if buffer == &HCI_RESET[..] {
                self.state.push_in(EVENT_IN, &[0x0E, 0x04, 0x01, 0x03, 0x0C, 0x00]);
            }
            return Ok(buffer.len() as u32);
        }
        Err(win32::GEN_FAILURE)
    }

    /// A request that waits for the device: a read, or an isochronous
    /// transfer (never answered, as the WinUSB fake's streams)
    fn wait(&self, code: u32, input: &[u8], cell: &Arc<IoCell>) -> Result<(), Win32Error> {
        let bad = win32::INVALID_PARAMETER;
        match code {
            ioctl::READ_PIPE => {
                let r = PipeRequest::decode(input).ok_or(bad)?;
                let len = check::pipe_transfer(true, cell.buffer.lock().unwrap().len(), r.flags).map_err(|_| bad)?;
                if r.flags != 0 && self.version.capabilities & driver_proto::CAP_READ_TIME == 0 {
                    // A 1.0 driver knows no flag
                    return Err(bad);
                }
                match self.endpoint(r.pipe) {
                    Some((TransferType::Bulk | TransferType::Interrupt, ..)) if r.pipe & 0x80 != 0 => {}
                    _ => return Err(bad),
                }
                let timed = r.flags & driver_proto::PIPE_READ_TIME != 0;
                self.waiting.lock().unwrap().reads.entry(r.pipe).or_default().push((cell.clone(), len, timed));
                Ok(())
            }
            ioctl::ISOCH_READ | ioctl::ISOCH_WRITE => {
                let r = IsochTransfer::decode(input).ok_or(bad)?;
                let file = self.file.lock().unwrap();
                let stream = file.streams.get(&r.stream).ok_or(bad)?;
                check::isoch_transfer(r.slot, stream.slots, r.flags, r.reserved).map_err(|_| bad)?;
                if (stream.pipe & 0x80 != 0) != (code == ioctl::ISOCH_READ) {
                    return Err(bad);
                }
                let entry = (cell.clone(), stream.packets, stream.packet_len);
                self.waiting.lock().unwrap().isoch.entry(stream.pipe).or_default().push(entry);
                Ok(())
            }
            _ => unreachable!(),
        }
    }
}

fn expect_empty(input: &[u8]) -> Result<(), Win32Error> {
    if input.is_empty() { Ok(()) } else { Err(win32::INVALID_PARAMETER) }
}

fn put(buffer: &mut [u8], answer: &[u8]) -> Result<u32, Win32Error> {
    let out = buffer.get_mut(..answer.len()).ok_or(win32::INSUFFICIENT_BUFFER)?;
    out.copy_from_slice(answer);
    Ok(answer.len() as u32)
}

/// Pending reads get the data the test pushed, in order
fn answer_reads(waiting: &Weak<Mutex<Waiting>>, state: &FakeState, stats: &Stats) {
    while let Some(waiting) = waiting.upgrade() {
        {
            let mut w = waiting.lock().unwrap();
            for (address, cells) in w.reads.iter_mut() {
                cells.retain(|(c, ..)| c.result.lock().unwrap().is_none());
                if cells.is_empty() {
                    continue;
                }
                if let Some(data) = state.take_in(*address, Duration::ZERO) {
                    let (cell, len, timed) = cells.remove(0);
                    let n = {
                        let mut buffer = cell.buffer.lock().unwrap();
                        let n = data.len().min(len);
                        buffer[..n].copy_from_slice(&data[..n]);
                        if timed {
                            let at = buffer.len() - driver_proto::READ_TIME_LEN;
                            let now = win_sys::driver_port::interrupt_time_precise();
                            buffer[at..].copy_from_slice(&now.to_le_bytes());
                        }
                        n
                    };
                    stats.transfer(Kind::PipeIn, status::SUCCESS, n, 1);
                    cell.finish(Ok(n as u32));
                }
            }
            for (address, cells) in w.isoch.iter_mut() {
                cells.retain(|(c, ..)| c.result.lock().unwrap().is_none());
                if address & 0x80 == 0 || cells.is_empty() {
                    continue;
                }
                if let Some(received) = state.take_isoch(*address) {
                    let (cell, packets, packet_len) = cells.remove(0);
                    let received_failed = received.iter().filter(|p| p.is_err()).count() as u32;
                    let received_bytes = received.iter().flatten().map(Vec::len).sum();
                    let end = end_isoch_read(&mut cell.buffer.lock().unwrap(), packets, packet_len, received);
                    stats.packets(true, end.status, received_failed, packets);
                    stats.transfer(Kind::IsochIn, end.status, received_bytes, 1);
                    let all_failed_error = *state.all_failed_error.lock().unwrap();
                    cell.finish(match (end, all_failed_error) {
                        (ReadEnd { failed: Some(_), .. }, Some(e)) => Err(e),
                        (ReadEnd { status: status::SUCCESS, .. }, _) => Ok(0),
                        (end, _) => panic!("a read the tests do not play: {end:?}"),
                    });
                }
            }
        }
        drop(waiting);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Ends an ISOCH_READ as the driver does: `received` as the USB stack's
/// packet descriptors (packets left out are empty), with the URB status
/// Microsoft documents for them, through the driver's own logic
fn end_isoch_read(buffer: &mut [u8], packets: u32, packet_len: u32, mut received: IsochTransferIn) -> ReadEnd {
    let (results, _) = driver_proto::isoch_read_len(packets, packet_len).expect("sizes");
    received.resize(packets as usize, Ok(Vec::new()));
    let (nt, urb) = if received.iter().all(Result::is_err) {
        (status::UNSUCCESSFUL, usbd::ISOCH_REQUEST_FAILED)
    } else {
        (status::SUCCESS, usbd::SUCCESS)
    };
    let statuses = received.iter().map(|p| p.as_ref().err().copied().unwrap_or(usbd::SUCCESS));
    let end = read_end(status::transfer(nt, urb, false), urb, statuses.clone());
    for (i, (packet, status)) in received.iter().zip(statuses).enumerate() {
        let data = packet.as_deref().unwrap_or(&[]);
        let result = packet_result(i as u32, packet_len, data.len() as u32, status, end.failed);
        result.encode_into(&mut buffer[i * driver_proto::IsochPacket::SIZE..]);
        let at = results + result.offset as usize;
        buffer[at..at + data.len()].copy_from_slice(data);
    }
    end
}

impl PortFile for FakeFile {
    type Io = FakeIo;

    fn start(&self, code: u32, input: &[u8], buffer: Vec<u8>) -> Result<FakeIo, Win32Error> {
        if self.gone.load(Ordering::SeqCst) {
            return Err(win32::DEVICE_NOT_CONNECTED);
        }
        if matches!(code, ioctl::READ_PIPE | ioctl::ISOCH_READ | ioctl::ISOCH_WRITE) {
            let cell = IoCell::new(buffer);
            self.wait(code, input, &cell)?;
            return Ok(FakeIo(cell));
        }
        let mut buffer = buffer;
        // Completed at once; a refusal is DeviceIoControl's own error
        let n = self.answer(code, input, &mut buffer)?;
        let cell = IoCell::new(buffer);
        cell.finish(Ok(n));
        Ok(FakeIo(cell))
    }
}
