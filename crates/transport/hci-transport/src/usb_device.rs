//! USB devices Windows gets over USB/IP (usbip-win2): a HID device with any
//! report descriptor, or a wired Xbox 360 controller. An input device of
//! KikuLink's HID host stands behind each (developer mode).
//!
//! Each has a server of its own on a loopback port. What Windows sends is
//! told to [`OnHost`]; input reports come from [`UsbDevice::push`]. A HID
//! feature report Windows asks for is asked of the real device, and Windows
//! waits for it.
//!
//! The HID device has one endpoint, for input: without one for output,
//! Windows sends output reports as control requests, of any length. The
//! Xbox 360 controller's descriptors are those Windows' own driver binds to.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::shared::{IMPORTERS, attach_bus, client_owner, may_import, usbip_exe};
use crate::usb_hid::{
    CMD_UNLINK, OP_REQ_DEVLIST, OP_REQ_IMPORT, RET_SUBMIT, RET_UNLINK, STALL, UNLINKED, Urb, VERSION, read_urb,
    string_descriptor,
};

/// Input reports that wait for Windows; the oldest goes first
const REPORTS_MAX: usize = 64;
const READS_MAX: usize = 64;
/// USB/IP connections served at once: usbip-win2 needs one
const CONNECTIONS_MAX: usize = 2;
/// Windows gives a request up after 5 s
const FEATURE_TIMEOUT: Duration = Duration::from_millis(3500);
/// The first bus number after the virtual keyboard's
const FIRST_BUS: u32 = 3;
static NEXT_BUS: AtomicU32 = AtomicU32::new(FIRST_BUS);

/// Report types of GET_REPORT and SET_REPORT
const INPUT: u8 = 1;
const FEATURE: u8 = 3;

const XBOX_360: (u16, u16, u16) = (0x045E, 0x028E, 0x0114);
/// One interface of Microsoft's own class, with an endpoint each way
const XBOX_360_CONFIG: [u8; 48] = [
    9, 2, 48, 0, 1, 1, 0, 0x80, 250, // 500 mA
    9, 4, 0, 0, 2, 0xFF, 0x5D, 0x01, 0, //
    16, 0x21, 0x10, 0x01, 0x01, 0x24, 0x81, 0x14, 3, 0, 3, 0x13, 0x01, 0, 3, 0, //
    7, 5, 0x81, 3, 32, 0, 4, //
    7, 5, 0x01, 3, 32, 0, 8,
];

/// What Windows sees
#[derive(Debug, Clone)]
pub enum Shape {
    Hid { vendor: u16, product: u16, version: u16, descriptor: Vec<u8> },
    Xbox360,
}

/// What Windows sends; HID reports have their ID first if there are IDs
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromHost {
    Output(Vec<u8>),
    SetFeature(Vec<u8>),
    /// Answered with [`UsbDevice::feature`]
    GetFeature(u8),
}

/// Told what Windows sends, on a thread of the device's, without its lock
pub type OnHost = Box<dyn Fn(FromHost) + Send + Sync>;

/// Dropping it ends the USB/IP connection, which Windows sees as the device
/// unplugged; dropping never blocks
pub struct UsbDevice {
    shared: Arc<Shared>,
}

struct Shared {
    shape: Shape,
    bus: u32,
    on_host: OnHost,
    stop: AtomicBool,
    attached: AtomicBool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    out: Option<TcpStream>,
    configured: bool,
    /// Windows reads the reports (also while none of its reads waits)
    live: bool,
    /// Reads that wait for a report: their number and room
    reads: VecDeque<(u32, usize)>,
    reports: VecDeque<Vec<u8>>,
    /// The last report of each ID
    last: HashMap<u8, Vec<u8>>,
    asked: Option<Asked>,
    protocol: u8,
}

/// The feature report Windows waits for
struct Asked {
    seq: u32,
    id: u8,
    room: usize,
    since: Instant,
}

impl State {
    fn close(&mut self) {
        if let Some(out) = self.out.take() {
            let _ = out.shutdown(Shutdown::Both);
        }
        *self = State { last: std::mem::take(&mut self.last), ..State::default() };
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.as_mut().map_or(Ok(()), |out| out.write_all(bytes))
    }

    /// The answer to a request; `taken`: how much of its data was
    fn reply(&mut self, seq: u32, status: i32, data: &[u8], taken: usize) -> io::Result<()> {
        let length = if data.is_empty() { taken } else { data.len() };
        let mut r: Vec<u8> = [RET_SUBMIT, seq, 0, 0, 0, status as u32, length as u32, 0, 0, 0]
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect();
        r.extend([0; 8]);
        r.extend(data);
        self.write(&r)
    }

    fn flush(&mut self) -> io::Result<()> {
        while !self.reads.is_empty() && !self.reports.is_empty() {
            let (Some((seq, room)), Some(mut report)) = (self.reads.pop_front(), self.reports.pop_front()) else {
                break;
            };
            report.truncate(room);
            self.reply(seq, 0, &report, 0)?;
        }
        Ok(())
    }

    fn unlink(&mut self, seq: u32, of: u32) -> io::Result<()> {
        let before = self.reads.len();
        self.reads.retain(|r| r.0 != of);
        let mut cancelled = self.reads.len() != before;
        if cancelled && self.reads.is_empty() {
            self.live = false;
        }
        cancelled |= self.asked.take_if(|a| a.seq == of).is_some();
        let status = if cancelled { UNLINKED } else { 0 };
        let mut r: Vec<u8> = [RET_UNLINK, seq, 0, 0, 0, status as u32].iter().flat_map(|v| v.to_be_bytes()).collect();
        r.extend([0; 24]);
        self.write(&r)
    }

    /// The feature report asked for came, or did not
    fn feature(&mut self, report: Option<&[u8]>) -> io::Result<()> {
        let Some(asked) = self.asked.take() else { return Ok(()) };
        match report {
            Some(r) => self.reply(asked.seq, 0, &r[..r.len().min(asked.room)], 0),
            None => self.reply(asked.seq, STALL, &[], 0),
        }
    }
}

impl UsbDevice {
    /// Starts its server and has usbip-win2 attach it. None: usbip-win2 is
    /// not installed (the log says so).
    pub fn start(shape: Shape, on_host: OnHost) -> Option<UsbDevice> {
        let exe = usbip_exe()
            .inspect_err(|e| tracing::warn!("hid: {e}; input devices shown as USB devices need usbip-win2"))
            .ok()?;
        let (device, port) = UsbDevice::serve(shape, on_host, IMPORTERS).ok()?;
        let shared = device.shared.clone();
        thread::spawn(move || {
            let attaching = AtomicBool::new(false);
            match attach_bus(exe, port, &shared.bus_id(), || true, &shared.stop, &attaching) {
                Ok(()) => tracing::info!("hid: a virtual USB device is attached for Windows"),
                Err(e) => tracing::warn!("hid: a virtual USB device could not be attached: {e}"),
            }
        });
        Some(device)
    }

    fn serve(shape: Shape, on_host: OnHost, importers: &'static [u32]) -> io::Result<(UsbDevice, u16)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            shape,
            bus: NEXT_BUS.fetch_add(1, Ordering::Relaxed),
            on_host,
            stop: AtomicBool::new(false),
            attached: AtomicBool::new(false),
            state: Mutex::default(),
        });
        let s = shared.clone();
        thread::spawn(move || s.accept(&listener, importers));
        Ok((UsbDevice { shared }, port))
    }

    pub fn live(&self) -> bool {
        self.shared.lock().live
    }

    /// One input report. Before Windows reads them only the last one waits.
    pub fn push(&self, report: &[u8]) {
        let Some(&first) = report.first() else { return };
        let mut s = self.shared.lock();
        s.last.insert(first, report.to_vec());
        if !s.live {
            s.reports.clear();
        } else if s.reports.len() >= REPORTS_MAX {
            s.reports.pop_front();
        }
        s.reports.push_back(report.to_vec());
        if s.flush().is_err() {
            s.close();
        }
    }

    /// The feature report Windows asked for, its ID first if it has one;
    /// None: the device did not give it
    pub fn feature(&self, id: u8, report: Option<&[u8]>) {
        let mut s = self.shared.lock();
        if s.asked.as_ref().is_some_and(|a| a.id == id) && s.feature(report).is_err() {
            s.close();
        }
    }
}

impl Drop for UsbDevice {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.lock().close();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bus_id(&self) -> String {
        format!("1-{}", self.bus)
    }

    fn accept(self: &Arc<Self>, listener: &TcpListener, importers: &'static [u32]) {
        let open = Arc::new(AtomicUsize::new(0));
        while !self.stop.load(Ordering::Acquire) {
            {
                let mut s = self.lock();
                if s.asked.as_ref().is_some_and(|a| a.since.elapsed() > FEATURE_TIMEOUT) && s.feature(None).is_err() {
                    s.close();
                }
            }
            let Ok((stream, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            if open.load(Ordering::Acquire) >= CONNECTIONS_MAX {
                continue;
            }
            open.fetch_add(1, Ordering::AcqRel);
            let (shared, open) = (self.clone(), open.clone());
            thread::spawn(move || {
                let owner = client_owner(&stream);
                if let Err(e) = shared.connection(stream, may_import(owner, importers)) {
                    tracing::debug!("hid: USB/IP connection of a virtual device: {e}");
                }
                open.fetch_sub(1, Ordering::AcqRel);
            });
        }
    }

    /// One USB/IP connection. Only usbip-win2's driver may import the
    /// device (`trusted`): any other program would get its input.
    fn connection(&self, mut s: TcpStream, trusted: bool) -> io::Result<()> {
        s.set_nonblocking(false)?;
        s.set_nodelay(true)?;
        s.set_write_timeout(Some(Duration::from_secs(1)))?;
        let mut h = [0; 8];
        s.read_exact(&mut h)?;
        if h[..2] != VERSION.to_be_bytes() || h[4..] != [0; 4] {
            return Ok(());
        }
        let reply =
            |op: u16, status: u32| [&VERSION.to_be_bytes()[..], &op.to_be_bytes(), &status.to_be_bytes()].concat();
        match u16::from_be_bytes([h[2], h[3]]) {
            OP_REQ_DEVLIST => {
                let [class, subclass, protocol] = self.interface_class();
                let interface = [class, subclass, protocol, 0];
                s.write_all(&[&reply(5, 0)[..], &1u32.to_be_bytes(), &self.record(), &interface].concat())
            }
            OP_REQ_IMPORT => {
                let mut bus = [0; 32];
                s.read_exact(&mut bus)?;
                let ours = bus.split(|b| *b == 0).next() == Some(self.bus_id().as_bytes());
                if !ours || !trusted || self.attached.swap(true, Ordering::AcqRel) {
                    if !trusted {
                        tracing::warn!("hid: refused an import of a virtual USB device by another program");
                    }
                    return s.write_all(&reply(3, 1));
                }
                let result = s.write_all(&[&reply(3, 0)[..], &self.record()].concat()).and_then(|()| {
                    let mut state = self.lock();
                    state.close();
                    state.out = Some(s.try_clone()?);
                    drop(state);
                    while !self.stop.load(Ordering::Acquire) {
                        let urb = read_urb(&mut s)?;
                        let told = self.on_urb(&mut self.lock(), urb)?;
                        // Without the lock: what it is told to may push
                        told.into_iter().for_each(|t| (self.on_host)(t));
                    }
                    Ok(())
                });
                self.lock().close();
                self.attached.store(false, Ordering::Release);
                result
            }
            _ => Ok(()),
        }
    }

    fn on_urb(&self, s: &mut State, u: Urb) -> io::Result<Option<FromHost>> {
        if u.command == CMD_UNLINK {
            return s.unlink(u.seq, u.unlink).map(|()| None);
        }
        match (u.direction, u.ep) {
            (_, 0) => self.control(s, u),
            (1, 1) => {
                if s.reads.len() >= READS_MAX {
                    return Err(io::Error::other("too many reads wait"));
                }
                s.reads.push_back((u.seq, u.length));
                s.live = true;
                s.flush().map(|()| None)
            }
            (0, 1) if matches!(self.shape, Shape::Xbox360) => {
                s.reply(u.seq, 0, &[], u.payload.len())?;
                Ok(Some(FromHost::Output(u.payload)))
            }
            _ => s.reply(u.seq, STALL, &[], 0).map(|()| None),
        }
    }

    fn control(&self, s: &mut State, u: Urb) -> io::Result<Option<FromHost>> {
        let [kind, request, v0, v1, _, _, l0, l1] = u.setup;
        let room = usize::from(u16::from_le_bytes([l0, l1]));
        let report_descriptor = match &self.shape {
            Shape::Hid { descriptor, .. } => Some(&descriptor[..]),
            Shape::Xbox360 => None,
        };
        let mut told = None;
        let answer = match (kind, request) {
            (0x80, 6) => match v1 {
                1 => Some(self.device_descriptor()),
                2 => Some(self.config_descriptor()),
                3 => text(v0),
                _ => None,
            },
            (0x00, 9) => {
                s.configured = v0 != 0;
                Some(vec![])
            }
            // Clear Halt, Set Interface, Set Address, device features
            (0x02 | 0x00, 1) | (0x01, 11) | (0x00, 3 | 5) => Some(vec![]),
            (0x80..=0x82, 0) => Some(vec![0, 0]),
            (0x80, 8) => Some(vec![u8::from(s.configured)]),
            (0x81, 10) => Some(vec![0]),
            _ => match (report_descriptor, kind, request) {
                (Some(d), 0x81, 6) => match v1 {
                    0x21 => Some(hid_descriptor(d)),
                    0x22 => Some(d.to_vec()),
                    _ => None,
                },
                (Some(_), 0xA1, 1) if v1 == FEATURE && s.asked.is_none() => {
                    s.asked = Some(Asked { seq: u.seq, id: v0, room, since: Instant::now() });
                    return Ok(Some(FromHost::GetFeature(v0)));
                }
                (Some(_), 0xA1, 1) if v1 == INPUT => s.last.get(&v0).cloned(),
                (Some(_), 0x21, 9) => {
                    let taken = u.payload.len();
                    told = Some(if v1 == FEATURE { FromHost::SetFeature } else { FromHost::Output }(u.payload));
                    s.reply(u.seq, 0, &[], taken)?;
                    return Ok(told);
                }
                (Some(_), 0xA1, 2) => Some(vec![0]),
                (Some(_), 0xA1, 3) => Some(vec![s.protocol]),
                (Some(_), 0x21, 10) => Some(vec![]),
                (Some(_), 0x21, 11) => {
                    s.protocol = v0;
                    Some(vec![])
                }
                _ => None,
            },
        };
        match answer {
            Some(mut d) => {
                d.truncate(room);
                s.reply(u.seq, 0, &d, 0)?;
            }
            None => s.reply(u.seq, STALL, &[], 0)?,
        }
        Ok(told)
    }

    fn ids(&self) -> (u16, u16, u16) {
        match self.shape {
            Shape::Hid { vendor, product, version, .. } => (vendor, product, version),
            Shape::Xbox360 => XBOX_360,
        }
    }

    fn interface_class(&self) -> [u8; 3] {
        match self.shape {
            Shape::Hid { .. } => [3, 0, 0],
            Shape::Xbox360 => [0xFF, 0x5D, 0x01],
        }
    }

    fn device_class(&self) -> u8 {
        if matches!(self.shape, Shape::Xbox360) { 0xFF } else { 0 }
    }

    fn device_descriptor(&self) -> Vec<u8> {
        let (vendor, product, version) = self.ids();
        let c = self.device_class();
        let ids = [vendor, product, version].map(u16::to_le_bytes).concat();
        [&[18, 1, 0, 2, c, c, c, 64], &ids[..], &[1, 2, 0, 1]].concat()
    }

    fn config_descriptor(&self) -> Vec<u8> {
        let Shape::Hid { descriptor, .. } = &self.shape else { return XBOX_360_CONFIG.to_vec() };
        [
            &[9, 2, 34, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 0, 0, 0][..],
            &hid_descriptor(descriptor),
            // Reports of up to 1024 bytes, one each millisecond
            &[7, 5, 0x81, 3, 0, 4, 4],
        ]
        .concat()
    }

    /// What USB/IP lists of it
    fn record(&self) -> Vec<u8> {
        let mut r = vec![0; 256 + 32];
        r[..17].copy_from_slice(b"/local/kikulink");
        let id = self.bus_id();
        r[256..256 + id.len()].copy_from_slice(id.as_bytes());
        // High speed for HID; the controller is a full-speed one
        let speed = if matches!(self.shape, Shape::Xbox360) { 2 } else { 3 };
        r.extend([1, self.bus, speed].iter().flat_map(|v: &u32| v.to_be_bytes()));
        let (vendor, product, version) = self.ids();
        r.extend([vendor, product, version].iter().flat_map(|v| v.to_be_bytes()));
        let c = self.device_class();
        r.extend([c, c, c, 1, 1, 1]);
        r
    }
}

fn hid_descriptor(report: &[u8]) -> Vec<u8> {
    let [low, high] = (report.len() as u16).to_le_bytes();
    vec![9, 0x21, 0x11, 0x01, 0, 1, 0x22, low, high]
}

/// The string descriptors: the languages, the maker and the product
fn text(index: u8) -> Option<Vec<u8>> {
    const MICROSOFT: u8 = 0xEE;
    if index == MICROSOFT {
        return None;
    }
    string_descriptor(&["", "KikuLink", "KikuLink input device"], index.into())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    /// Windows' side: a USB/IP client in this process
    struct Windows {
        s: TcpStream,
        seq: u32,
        told: Receiver<FromHost>,
        device: UsbDevice,
    }

    fn import(shape: Shape) -> Windows {
        let (tell, told) = mpsc::channel();
        let on_host = Box::new(move |t| {
            let _ = tell.send(t);
        });
        let me: &'static [u32] = Box::leak(Box::new([std::process::id()]));
        let (device, port) = UsbDevice::serve(shape, on_host, me).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        let mut bus = [0; 32];
        let id = device.shared.bus_id();
        bus[..id.len()].copy_from_slice(id.as_bytes());
        s.write_all(&[&[0x01, 0x11, 0x80, 0x03, 0, 0, 0, 0][..], &bus].concat()).unwrap();
        let mut answer = [0; 8 + 312];
        s.read_exact(&mut answer).unwrap();
        assert_eq!(answer[4..8], [0; 4]);
        Windows { s, seq: 0, told, device }
    }

    impl Windows {
        fn submit(&mut self, ep: u32, input: bool, setup: [u8; 8], length: usize, data: &[u8]) -> u32 {
            self.seq += 1;
            let head = [1, self.seq, 0, u32::from(input), ep, 0, length as u32, 0, 0, 0];
            let head: Vec<u8> = head.iter().flat_map(|v| v.to_be_bytes()).collect();
            self.s.write_all(&[&head[..], &setup, data].concat()).unwrap();
            self.seq
        }

        /// The next answer: to which, its status, its data
        fn answer(&mut self, has_data: bool) -> (u32, i32, Vec<u8>) {
            let mut h = [0; 48];
            self.s.read_exact(&mut h).unwrap();
            let at = |i: usize| u32::from_be_bytes(h[i..i + 4].try_into().unwrap());
            let mut data = vec![0; if has_data { at(24) as usize } else { 0 }];
            self.s.read_exact(&mut data).unwrap();
            (at(4), at(20) as i32, data)
        }

        fn get(&mut self, setup: [u8; 8]) -> (i32, Vec<u8>) {
            let length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
            self.submit(0, true, setup, length, &[]);
            let (_, status, data) = self.answer(true);
            (status, data)
        }
    }

    fn hid() -> Shape {
        Shape::Hid { vendor: 0x054C, product: 0x09CC, version: 0x0100, descriptor: vec![7; 300] }
    }

    #[test]
    fn a_hid_device() {
        let mut w = import(hid());
        let (_, d) = w.get([0x80, 6, 0, 1, 0, 0, 64, 0]);
        assert_eq!((d.len(), &d[8..12]), (18, &[0x4C, 0x05, 0xCC, 0x09][..]));
        let (_, d) = w.get([0x80, 6, 0, 2, 0, 0, 0xFF, 0]);
        assert_eq!((d.len(), d[2], &d[25..27]), (34, 34, &300u16.to_le_bytes()[..]));
        assert_eq!(w.get([0x81, 6, 0, 0x22, 0, 0, 0xFF, 1]).1, [7; 300]);
        // Not read yet: only the last report waits
        w.device.push(&[1, 1]);
        w.device.push(&[1, 2]);
        assert!(!w.device.live());
        let first = w.submit(1, true, [0; 8], 64, &[]);
        assert_eq!(w.answer(true), (first, 0, vec![1, 2]));
        // Between two reads nothing is lost
        assert!(w.device.live());
        w.device.push(&[1, 3]);
        w.device.push(&[1, 4]);
        let next = w.submit(1, true, [0; 8], 64, &[]);
        assert_eq!(w.answer(true), (next, 0, vec![1, 3]));
        let next = w.submit(1, true, [0; 8], 64, &[]);
        assert_eq!(w.answer(true), (next, 0, vec![1, 4]));
        // An output report
        w.submit(0, false, [0x21, 9, 5, 2, 0, 0, 3, 0], 3, &[5, 6, 7]);
        assert_eq!(w.answer(false).1, 0);
        assert_eq!(w.told.recv_timeout(WAIT), Ok(FromHost::Output(vec![5, 6, 7])));
    }

    #[test]
    fn feature_reports_come_from_the_device() {
        let mut w = import(hid());
        let asked = w.submit(0, true, [0xA1, 1, 9, 3, 0, 0, 4, 0], 4, &[]);
        assert_eq!(w.told.recv_timeout(WAIT), Ok(FromHost::GetFeature(9)));
        w.device.feature(8, Some(&[8, 1]));
        w.device.feature(9, Some(&[9, 1, 2, 3, 4]));
        assert_eq!(w.answer(true), (asked, 0, vec![9, 1, 2, 3]));
        w.submit(0, true, [0xA1, 1, 9, 3, 0, 0, 4, 0], 4, &[]);
        w.told.recv_timeout(WAIT).unwrap();
        w.device.feature(9, None);
        assert_eq!(w.answer(true).1, STALL);
        w.submit(0, false, [0x21, 9, 9, 3, 0, 0, 2, 0], 2, &[9, 1]);
        assert_eq!(w.told.recv_timeout(WAIT), Ok(FromHost::SetFeature(vec![9, 1])));
    }

    #[test]
    fn an_xbox_360_controller() {
        let mut w = import(Shape::Xbox360);
        let (_, d) = w.get([0x80, 6, 0, 1, 0, 0, 64, 0]);
        assert_eq!(d[4..12], [0xFF, 0xFF, 0xFF, 64, 0x5E, 0x04, 0x8E, 0x02]);
        assert_eq!(w.get([0x80, 6, 0, 2, 0, 0, 0xFF, 0]).1, XBOX_360_CONFIG);
        // The driver's own requests, and HID's
        assert_eq!(w.get([0xC1, 1, 0, 1, 0, 0, 20, 0]).0, STALL);
        assert_eq!(w.get([0xA1, 1, 1, 3, 0, 0, 20, 0]).0, STALL);
        w.submit(1, false, [0; 8], 8, &[0, 8, 0, 1, 2, 0, 0, 0]);
        assert_eq!(w.answer(false).1, 0);
        assert_eq!(w.told.recv_timeout(WAIT), Ok(FromHost::Output(vec![0, 8, 0, 1, 2, 0, 0, 0])));
    }

    /// Reads taken back: the device is not read any more. Dropping it
    /// unplugs it.
    #[test]
    fn the_end() {
        let mut w = import(hid());
        let read = w.submit(1, true, [0; 8], 64, &[]);
        let end = Instant::now() + WAIT;
        while !w.device.live() {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(1));
        }
        let unlink = [CMD_UNLINK, 99, 0, 1, 1, read, 0, 0, 0, 0, 0, 0];
        let unlink: Vec<u8> = unlink.iter().flat_map(|v| v.to_be_bytes()).collect();
        w.s.write_all(&unlink).unwrap();
        assert_eq!(w.answer(false), (99, UNLINKED, vec![]));
        assert!(!w.device.live());
        drop(w.device);
        assert_eq!(w.s.read(&mut [0; 1]).unwrap_or(0), 0);
    }
}
