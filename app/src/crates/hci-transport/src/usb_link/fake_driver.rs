//! BlueCaster's driver in memory (tests): a [`DriverPort`] that answers the
//! driver-proto IOCTLs the way the kernel driver does, checks every request
//! with driver-proto's own rules, and plays the adapters of
//! [`super::fake`] with the same [`FakeState`], so the transport scenarios
//! write the same log through either link.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use driver_proto::status::win32;
use driver_proto::{
    ConfigRequest, ControlRequest, DeviceInfo, InterfaceRequest, IsochRegister, IsochStream, IsochTransfer, PipeEntry,
    PipeRequest, VersionInfo, Wire, check, ioctl,
};
use nusb::descriptors::{ConfigurationDescriptor, TransferType};
use win_sys::usb_isoch::Event;

use super::driver::{DriverPort, PortDevice, PortFile, PortIo};
use super::fake::{EVENT_IN, FakeSpec, FakeState, HCI_RESET};
use super::{WaitHandle, Win32Error};

/// What the fake driver's GET_VERSION answers, and whether it is installed
pub(crate) struct FakeDriverPort {
    pub(crate) state: Arc<FakeState>,
    specs: Vec<Arc<FakeSpec>>,
    pub(crate) version: VersionInfo,
    pub(crate) installed: bool,
    /// What [`DriverPort::may_open`] answers; Some(false) refuses opens too,
    /// with the error the device's security gives
    pub(crate) may_open: Option<bool>,
}

impl FakeDriverPort {
    /// Adapters whose `driver` is the device's service (the driver's own:
    /// [`driver_proto::SERVICE_NAME`])
    pub(crate) fn new(specs: Vec<FakeSpec>) -> FakeDriverPort {
        FakeDriverPort {
            state: Arc::default(),
            specs: specs.into_iter().map(Arc::new).collect(),
            version: VersionInfo::current([0, 1, 0, 0]),
            installed: true,
            may_open: Some(true),
        }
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
        Ok(self
            .specs
            .iter()
            .enumerate()
            .map(|(i, s)| PortDevice {
                path: format!(r"\\?\fake#{i}"),
                instance_id: format!(r"USB\VID_{:04X}&PID_{:04X}\{i}", s.vid, s.pid),
                service: Some(s.driver.into()),
                name: None,
                compatible_ids: vec![r"USB\Class_E0&SubClass_01&Prot_01".into()],
            })
            .collect())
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
        self.state.note(format!("open {:04X}:{:04X}", spec.vid, spec.pid));
        Ok(FakeFile::new(spec, self.state.clone(), self.version))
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
}

impl FakeFile {
    fn new(spec: Arc<FakeSpec>, state: Arc<FakeState>, version: VersionInfo) -> FakeFile {
        let waiting: Arc<Mutex<Waiting>> = Arc::default();
        // The "device": answers pending reads, oldest first, with what the
        // test pushed
        let (weak, fake) = (Arc::downgrade(&waiting), state.clone());
        std::thread::spawn(move || answer_reads(&weak, &fake));
        FakeFile { spec, state, version, file: Mutex::default(), waiting }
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
                    num_configurations: 1,
                    device_descriptor,
                    ..Default::default()
                };
                put(buffer, &info.to_bytes())
            }
            ioctl::GET_CONFIG_DESCRIPTOR => {
                let r = ConfigRequest::decode(input).ok_or(bad)?;
                let len = check::config_buffer(buffer.len()).map_err(|_| win32::INSUFFICIENT_BUFFER)?;
                if r.index != 0 {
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
            ioctl::CONTROL_IN | ioctl::CONTROL_OUT => self.control(code == ioctl::CONTROL_IN, input, buffer),
            ioctl::WRITE_PIPE => {
                let r = PipeRequest::decode(input).ok_or(bad)?;
                let n = check::pipe_transfer(false, buffer.len(), r.flags).map_err(|_| bad)?;
                match self.endpoint(r.pipe) {
                    Some((TransferType::Bulk | TransferType::Interrupt, ..)) if r.pipe & 0x80 == 0 => {}
                    _ => return Err(bad),
                }
                self.state.note(format!("out 0x{:02x} {:02x?}", r.pipe, &buffer[..n]));
                Ok(n as u32)
            }
            ioctl::ABORT_PIPE => {
                let r = PipeRequest::decode(input).ok_or(bad)?;
                let mut w = self.waiting.lock().unwrap();
                let isoch = w.isoch.remove(&r.pipe).unwrap_or_default().into_iter().map(|(c, ..)| c);
                let reads = w.reads.remove(&r.pipe).unwrap_or_default().into_iter().map(|(c, ..)| c);
                for cell in reads.chain(isoch) {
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
            ioctl::CYCLE_PORT => Ok(0),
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
fn answer_reads(waiting: &Weak<Mutex<Waiting>>, state: &FakeState) {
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
                    cell.finish(Ok(n as u32));
                }
            }
            for (address, cells) in w.isoch.iter_mut() {
                cells.retain(|(c, ..)| c.result.lock().unwrap().is_none());
                if address & 0x80 == 0 || cells.is_empty() {
                    continue;
                }
                if let Some(data) = state.take_in(*address, Duration::ZERO) {
                    let (cell, packets, packet_len) = cells.remove(0);
                    fill_isoch_read(&mut cell.buffer.lock().unwrap(), packets, packet_len, &data);
                    cell.finish(Ok(0));
                }
            }
        }
        drop(waiting);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// An ISOCH_READ answer: `data` cut into the transfer's packets, the rest
/// of the packets empty
fn fill_isoch_read(buffer: &mut [u8], packets: u32, packet_len: u32, data: &[u8]) {
    let (results, _) = driver_proto::isoch_read_len(packets, packet_len).expect("sizes");
    let mut chunks = data.chunks(packet_len as usize);
    for i in 0..packets as usize {
        let offset = i * packet_len as usize;
        let chunk = chunks.next().unwrap_or(&[]);
        buffer[results + offset..results + offset + chunk.len()].copy_from_slice(chunk);
        let result =
            driver_proto::IsochPacket { offset: offset as u32, length: chunk.len() as u32, status: 0, reserved: 0 };
        result.encode_into(&mut buffer[i * driver_proto::IsochPacket::SIZE..]);
    }
}

impl PortFile for FakeFile {
    type Io = FakeIo;

    fn start(&self, code: u32, input: &[u8], buffer: Vec<u8>) -> Result<FakeIo, Win32Error> {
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
