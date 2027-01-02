//! Windows' virtual controller over USB/IP: a USB Bluetooth controller
//! (VID:PID 1209:BC03) served on a loopback port, which usbip-win2's client
//! attaches for Windows' inbox BTHUSB driver.
//!
//! HCI over USB: commands on the default pipe (class requests), events on
//! interrupt IN 0x81, ACL on bulk OUT 0x02 / IN 0x82. The isochronous
//! interface carries voice data ([`iso`]) if the shared radio has voice links
//! for Windows. Without them it is still there, because BTHUSB selects one of
//! its alternates even for LE, but its requests are refused.
//!
//! With a real adapter, only usbip-win2's driver may import the device
//! (`presenter::windows`): it connects from kernel mode, so its socket
//! belongs to System. A program of any user that connects to the port itself
//! is refused, so it never becomes Windows' controller and never sees
//! Windows' HCI traffic.

mod iso;

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use super::VIRTUAL_CONTROLLER_USB_ID;
use super::vhci::VirtualController;
use iso::{Packets, Voice};

pub(super) const BUSID: &str = "1-1";
const VERSION: u16 = 0x0111;
const OP_REQ_DEVLIST: u16 = 0x8005;
const OP_REQ_IMPORT: u16 = 0x8003;
const CMD_SUBMIT: u32 = 1;
const CMD_UNLINK: u32 = 2;
const RET_SUBMIT: u32 = 3;
const RET_UNLINK: u32 = 4;
/// Not one of USB/IP's: a whole packet ([`Urb::whole`])
const WHOLE_PACKET: u32 = 0;
/// -EPIPE (stall), -ECONNRESET (unlinked)
const STALL: i32 = -32;
const UNLINKED: i32 = -104;
/// Reads Windows keeps queued, packets waiting for its reads, at most
const QUEUE_MAX: usize = 128;

const STRINGS: [&str; 4] = ["", "KikuLink local development", "KikuLink Shared Bluetooth", "BCST0001"];

fn device_descriptor() -> Vec<u8> {
    let (vid, pid) = VIRTUAL_CONTROLLER_USB_ID;
    let mut d = vec![18, 1, 0x00, 0x02, 0xE0, 1, 1, 64];
    d.extend_from_slice(&vid.to_le_bytes());
    d.extend_from_slice(&pid.to_le_bytes());
    d.extend_from_slice(&[0x00, 0x01, 1, 2, 3, 1]);
    d
}

/// Interface 0 (events, ACL), interface 1 (SCO, alternates 0-6)
fn config_descriptor() -> Vec<u8> {
    let mut interfaces = vec![
        9, 4, 0, 0, 3, 0xE0, 1, 1, 0, // interface 0
        7, 5, 0x81, 3, 0x10, 0, 1, // interrupt IN, events
        7, 5, 0x02, 2, 0x40, 0, 0, // bulk OUT, ACL
        7, 5, 0x82, 2, 0x40, 0, 0, // bulk IN, ACL
    ];
    for (alt, size) in iso::PACKET_SIZES.into_iter().enumerate() {
        interfaces.extend_from_slice(&[9, 4, 1, alt as u8, 2, 0xE0, 1, 1, 0]);
        for ep in [0x03u8, 0x83] {
            interfaces.extend_from_slice(&[7, 5, ep, 1]);
            interfaces.extend_from_slice(&size.to_le_bytes());
            interfaces.push(1);
        }
    }
    let total = (9 + interfaces.len()) as u16;
    let mut c = vec![9, 2];
    c.extend_from_slice(&total.to_le_bytes());
    c.extend_from_slice(&[2, 1, 0, 0xA0, 50]);
    c.extend_from_slice(&interfaces);
    c
}

fn string_descriptor(n: usize) -> Option<Vec<u8>> {
    let body: Vec<u8> =
        if n == 0 { vec![0x09, 0x04] } else { STRINGS.get(n)?.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut d = vec![(body.len() + 2) as u8, 3];
    d.extend_from_slice(&body);
    Some(d)
}

/// The exported device as USB/IP lists it (big endian)
fn device_record() -> Vec<u8> {
    let (vid, pid) = VIRTUAL_CONTROLLER_USB_ID;
    let path = b"/local/kikulink";
    let mut r = vec![0u8; 256];
    r[..path.len()].copy_from_slice(path);
    let mut bus = [0u8; 32];
    bus[..BUSID.len()].copy_from_slice(BUSID.as_bytes());
    r.extend_from_slice(&bus);
    for v in [1u32, 1, 2] {
        r.extend_from_slice(&v.to_be_bytes());
    }
    for v in [vid, pid, 0x0100] {
        r.extend_from_slice(&v.to_be_bytes());
    }
    r.extend_from_slice(&[0xE0, 1, 1, 1, 1, 2]);
    r
}

/// A request of Windows' on the attached device
#[derive(Debug, Clone)]
pub(crate) struct Urb {
    command: u32,
    seq: u32,
    direction: u32,
    ep: u32,
    length: usize,
    setup: [u8; 8],
    /// CMD_UNLINK: the request to cancel
    unlink: u32,
    /// The packets of an isochronous request
    packets: Option<Packets>,
    payload: Vec<u8>,
    /// When it arrived (transit times)
    pub received: Instant,
}

impl Urb {
    /// A whole H4 packet of the system's, from a presenter without USB
    #[cfg_attr(not(any(target_os = "linux", debug_assertions)), allow(dead_code))]
    pub(crate) fn whole(h4: &[u8]) -> Self {
        Self {
            command: WHOLE_PACKET,
            seq: 0,
            direction: 0,
            ep: 0,
            length: 0,
            setup: [0; 8],
            unlink: 0,
            packets: None,
            payload: h4.to_vec(),
            received: Instant::now(),
        }
    }
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The next request, with its OUT data
fn read_urb(r: &mut impl Read) -> io::Result<Urb> {
    let mut h = [0u8; 48];
    r.read_exact(&mut h)?;
    let received = Instant::now();
    let (command, seq, direction, ep) = (be32(&h, 0), be32(&h, 4), be32(&h, 12), be32(&h, 16));
    let bad = |what: &str| io::Error::new(ErrorKind::InvalidData, what.to_owned());
    let mut urb = Urb {
        command,
        seq,
        direction,
        ep,
        length: 0,
        setup: [0; 8],
        unlink: 0,
        packets: None,
        payload: Vec::new(),
        received,
    };
    match command {
        CMD_UNLINK => urb.unlink = be32(&h, 20),
        CMD_SUBMIT => {
            // Descriptors of the packets follow an isochronous request, and
            // only that: what the field holds on another endpoint means
            // nothing
            let count = be32(&h, 32);
            let isochronous = ep == iso::ENDPOINT && iso::has_packets(count);
            // An isochronous request that asks too much is read, for the
            // next one to be found, and refused
            let most = if isochronous { iso::LENGTH_SKIPPED_MAX } else { 65536 };
            urb.length = be32(&h, 24) as usize;
            if urb.length > most || direction > 1 {
                return Err(bad("invalid USB/IP submit"));
            }
            urb.setup.copy_from_slice(&h[40..48]);
            if direction == 0 {
                urb.payload = vec![0; urb.length];
                r.read_exact(&mut urb.payload)?;
            }
            if isochronous {
                urb.packets = Some(iso::read_packets(r, be32(&h, 28), count, urb.length)?);
            }
        }
        _ => return Err(bad("unknown USB/IP operation")),
    }
    Ok(urb)
}

/// Where the device's answers go: the connection Windows imported it on
pub(crate) trait Conn: Write {
    fn close(&mut self);
}

impl Conn for TcpStream {
    fn close(&mut self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}

/// Where whole H4 packets go: a system that takes the controller without USB
pub(crate) trait PacketLink: Send {
    fn send(&mut self, h4: &[u8]) -> io::Result<()>;
}

/// The attached device: Windows' queued reads, the packets waiting for
/// them, and the controller that answers Windows itself
pub(crate) struct Radio<W: Conn> {
    out: Option<W>,
    /// In place of `out`, for a system without USB
    link: Option<Box<dyn PacketLink>>,
    /// Reads of the interrupt (events) and bulk (ACL) IN endpoints: (seq,
    /// length)
    pending: [VecDeque<(u32, usize)>; 2],
    packets: [VecDeque<Vec<u8>>; 2],
    /// The isochronous interface
    voice: Voice,
    pub vc: VirtualController,
}

impl<W: Conn> Default for Radio<W> {
    fn default() -> Self {
        Self {
            out: None,
            link: None,
            pending: Default::default(),
            packets: Default::default(),
            voice: Voice::default(),
            vc: VirtualController::default(),
        }
    }
}

fn slot(ep: u32) -> Option<usize> {
    match ep {
        1 => Some(0),
        2 => Some(1),
        _ => None,
    }
}

impl<W: Conn> Radio<W> {
    /// Windows imported the device: a controller as after power-up
    pub(crate) fn attach(&mut self, out: W) {
        self.close();
        let bd_addr = self.vc.bd_addr;
        *self = Self { out: Some(out), ..Self::default() };
        self.vc.bd_addr = bd_addr;
    }

    /// [`Radio::attach`] for a system without USB
    pub(crate) fn attach_link(&mut self, link: Box<dyn PacketLink>) {
        self.close();
        let bd_addr = self.vc.bd_addr;
        *self = Self { link: Some(link), ..Self::default() };
        self.vc.bd_addr = bd_addr;
        // The only system taken without USB
        self.vc.linux = true;
    }

    /// The system takes whole packets, voice data like any other
    pub(crate) fn takes_packets(&self) -> bool {
        self.link.is_some()
    }

    /// When [`Self::frames`] has something to do; None: no voice data moves
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.voice.deadline()
    }

    /// Moves the voice data of the USB frames that have passed, and gives
    /// Windows' voice packets. `queued`: how many of them wait at the adapter
    pub(crate) fn frames(&mut self, now: Instant, queued: Option<usize>) -> io::Result<Vec<Vec<u8>>> {
        let passed = self.voice.pass(now, queued);
        if !passed.answers.is_empty() {
            self.write(&passed.answers)?;
        }
        Ok(passed.voice)
    }

    pub(crate) fn attached(&self) -> bool {
        self.out.is_some() || self.link.is_some()
    }

    /// Lets the connection go (Windows sees the device unplugged)
    pub(crate) fn close(&mut self) {
        if let Some(mut out) = self.out.take() {
            out.close();
        }
        self.link = None;
        self.pending = Default::default();
        self.packets = Default::default();
        self.voice = Voice::default();
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match &mut self.out {
            Some(out) => out.write_all(bytes),
            None => Ok(()),
        }
    }

    fn reply(&mut self, seq: u32, data: &[u8], status: i32, out_length: usize) -> io::Result<()> {
        let mut r = Vec::with_capacity(48 + data.len());
        for v in [RET_SUBMIT, seq, 0, 0, 0] {
            r.extend_from_slice(&v.to_be_bytes());
        }
        let actual = if data.is_empty() { out_length } else { data.len() } as i32;
        for v in [status, actual, 0, 0, 0] {
            r.extend_from_slice(&v.to_be_bytes());
        }
        r.extend_from_slice(&[0; 8]);
        r.extend_from_slice(data);
        self.write(&r)
    }

    /// An H4 packet for Windows (an event, ACL or voice data)
    pub(crate) fn deliver(&mut self, h4: &[u8]) -> io::Result<()> {
        if let Some(link) = &mut self.link {
            return link.send(h4);
        }
        if self.out.is_none() || h4.len() < 2 {
            return Ok(());
        }
        let i = match h4[0] {
            4 => 0,
            2 => 1,
            3 => {
                self.voice.deliver(&h4[1..], Instant::now());
                return Ok(());
            }
            _ => return Ok(()),
        };
        // Only what a search finds (inquiry results, advertising reports) can
        // be dropped when Windows is busy: early, so other events have room
        let found =
            h4[0] == 4 && (matches!(h4[1], 0x02 | 0x22 | 0x2F) || h4[1] == 0x3E && matches!(h4.get(3), Some(2 | 13)));
        if found && self.packets[i].len() >= QUEUE_MAX / 2 {
            return Ok(());
        }
        if self.packets[i].len() >= QUEUE_MAX {
            return Err(io::Error::other("Windows stopped reading the controller"));
        }
        self.packets[i].push_back(h4[1..].to_vec());
        self.flush(i)
    }

    fn flush(&mut self, i: usize) -> io::Result<()> {
        while !self.pending[i].is_empty() && !self.packets[i].is_empty() {
            let (seq, size) = self.pending[i].pop_front().unwrap_or_default();
            let mut data = self.packets[i].pop_front().unwrap_or_default();
            if data.len() > size {
                self.packets[i].push_front(data.split_off(size));
            }
            self.reply(seq, &data, 0, 0)?;
        }
        Ok(())
    }

    /// A request of Windows': Some(an H4 command or ACL packet) for the
    /// controller
    pub(crate) fn urb(&mut self, u: &Urb) -> io::Result<Option<Vec<u8>>> {
        if u.command == WHOLE_PACKET {
            return Ok(Some(u.payload.clone()));
        }
        if u.command == CMD_UNLINK {
            let mut cancelled = self.voice.unlink(u.unlink);
            for q in &mut self.pending {
                let before = q.len();
                q.retain(|&(seq, _)| seq != u.unlink);
                cancelled |= q.len() != before;
            }
            let mut r = Vec::with_capacity(48);
            for v in [RET_UNLINK, u.seq, 0, 0, 0] {
                r.extend_from_slice(&v.to_be_bytes());
            }
            r.extend_from_slice(&(if cancelled { UNLINKED } else { 0 }).to_be_bytes());
            r.extend_from_slice(&[0; 24]);
            self.write(&r)?;
            return Ok(None);
        }
        if u.ep == 0 {
            return self.control(u);
        }
        if let Some(packets) = &u.packets {
            let refused = if self.vc.voice {
                self.voice.submit(u.seq, u.direction == 1, packets, &u.payload, u.received)
            } else {
                Some(iso::refusal(u.seq, packets))
            };
            if let Some(answer) = refused {
                self.write(&answer)?;
            }
            return Ok(None);
        }
        match (u.direction, slot(u.ep)) {
            (1, Some(i)) if u.length > 0 => {
                if self.pending[i].len() >= QUEUE_MAX {
                    return Err(io::Error::other("excess queued reads"));
                }
                self.pending[i].push_back((u.seq, u.length));
                self.flush(i)?;
                Ok(None)
            }
            (0, Some(1)) => {
                self.reply(u.seq, &[], 0, u.length)?;
                let mut p = Vec::with_capacity(1 + u.payload.len());
                p.push(2);
                p.extend_from_slice(&u.payload);
                Ok(Some(p))
            }
            _ => {
                self.reply(u.seq, &[], STALL, 0)?;
                Ok(None)
            }
        }
    }

    fn control(&mut self, u: &Urb) -> io::Result<Option<Vec<u8>>> {
        let s = &u.setup;
        let (typ, req) = (s[0], s[1]);
        let value = u16::from_le_bytes([s[2], s[3]]);
        let size = u16::from_le_bytes([s[6], s[7]]) as usize;
        let cut = |d: &[u8]| d[..d.len().min(size)].to_vec();
        let p = &u.payload;
        match (typ, req) {
            // HCI command
            (0x20 | 0x21, 0) => {
                if p.len() < 3 || p.len() != 3 + p[2] as usize {
                    self.reply(u.seq, &[], STALL, 0)?;
                    return Ok(None);
                }
                self.reply(u.seq, &[], 0, p.len())?;
                let mut c = Vec::with_capacity(1 + p.len());
                c.push(1);
                c.extend_from_slice(p);
                return Ok(Some(c));
            }
            // GET_DESCRIPTOR
            (0x80, 6) => {
                let (kind, n) = ((value >> 8) as u8, (value & 0xFF) as usize);
                let d = match kind {
                    1 => Some(device_descriptor()),
                    2 => Some(config_descriptor()),
                    3 => string_descriptor(n),
                    _ => None,
                };
                if let Some(d) = d {
                    self.reply(u.seq, &cut(&d), 0, 0)?;
                    return Ok(None);
                }
            }
            // SET_INTERFACE of the isochronous one
            (1, 11) if s[4] == 1 => {
                if let Some(ended) = self.voice.select(value) {
                    self.write(&ended)?;
                    self.reply(u.seq, &[], 0, 0)?;
                    return Ok(None);
                }
            }
            // SET_CONFIGURATION, SET_INTERFACE, CLEAR_FEATURE
            (0, 9) | (1, 11) | (2, 1) => {
                self.reply(u.seq, &[], 0, 0)?;
                return Ok(None);
            }
            // GET_STATUS
            (0x80..=0x82, 0) => {
                self.reply(u.seq, &cut(&[0, 0]), 0, 0)?;
                return Ok(None);
            }
            // GET_CONFIGURATION, GET_INTERFACE
            (0x80, 8) => {
                self.reply(u.seq, &cut(&[1]), 0, 0)?;
                return Ok(None);
            }
            (0x81, 10) => {
                let alternate = if s[4] == 1 { self.voice.alternate() } else { 0 };
                self.reply(u.seq, &cut(&[alternate]), 0, 0)?;
                return Ok(None);
            }
            _ => {}
        }
        self.reply(u.seq, &[], STALL, 0)?;
        Ok(None)
    }
}

/// What the radio thread is told
pub(crate) enum ToRadio {
    /// Windows imported the device: the connection, for the answers
    Attached(TcpStream),
    /// A system without USB took the device: whole packets go there
    #[cfg_attr(not(any(target_os = "linux", debug_assertions)), allow(dead_code))]
    Taken(Box<dyn PacketLink>),
    /// The connection ended
    Detached,
    Urb(Urb),
    /// An H4 packet from the controller for Windows
    Guest(Vec<u8>),
    /// A selected peripheral's advertising report (BTstack's discovery
    /// format), for Windows' scan
    Advertisement(Vec<u8>),
    BdAddr([u8; 6]),
    /// The classic devices Windows is paired with, to be saved
    WindowsDevices(Vec<String>),
    Stop,
}


/// The server's socket on this loopback port (0: a free one), and its port
pub(crate) fn listen(port: u16) -> Result<(TcpListener, u16), String> {
    let failed = |e: io::Error| format!("USB/IP server: {e}");
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(failed)?;
    let port = listener.local_addr().map_err(failed)?.port();
    listener.set_nonblocking(true).map_err(failed)?;
    Ok((listener, port))
}

/// Maximum concurrent loopback connections served by the virtual controller
const CONNECTIONS_MAX: usize = 4;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(2000);
const URB_READ_TIMEOUT: Duration = Duration::from_millis(500);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Accepts usbip-win2's connections until `stop`: the device list, and
/// one import at a time, whose requests go to the radio thread. `attached`
/// tells whether there is one. `importers`: whether the program at the other
/// end may import the device, asked when it wants to
pub(crate) fn serve(
    listener: TcpListener,
    radio: Sender<ToRadio>,
    stop: Arc<AtomicBool>,
    attached: Arc<AtomicBool>,
    importers: impl Fn(&TcpStream) -> bool + Send + Sync + 'static,
) {
    let refused = Arc::new(AtomicU32::new(0));
    let open = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                // Evaluate import ownership immediately after accept() to minimize the TOCTOU window.
                let may_import = importers(&stream);
                if open.load(Ordering::Acquire) >= CONNECTIONS_MAX {
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                open.fetch_add(1, Ordering::AcqRel);
                let (radio, attached, refused, stop, open) =
                    (radio.clone(), attached.clone(), refused.clone(), stop.clone(), open.clone());
                thread::spawn(move || {
                    if let Err(e) = connection(stream, &radio, &attached, may_import, &refused, &stop) {
                        tracing::debug!(target: "shared_radio", "USB/IP connection: {e}");
                    }
                    open.fetch_sub(1, Ordering::AcqRel);
                });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                tracing::warn!(target: "shared_radio", "USB/IP accept: {e}");
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// One connection: `may_import` tells whether the process that opened it may
/// import, `refused` counts the imports refused
fn connection(
    mut s: TcpStream,
    radio: &Sender<ToRadio>,
    attached: &AtomicBool,
    may_import: bool,
    refused: &AtomicU32,
    stop: &AtomicBool,
) -> io::Result<()> {
    s.set_nonblocking(false)?;
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    s.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut h = [0u8; 8];
    s.read_exact(&mut h)?;
    let (version, op, status) = (u16::from_be_bytes([h[0], h[1]]), u16::from_be_bytes([h[2], h[3]]), be32(&h, 4));
    if version != VERSION || status != 0 {
        return Ok(());
    }
    match op {
        OP_REQ_DEVLIST => {
            let mut r = Vec::new();
            r.extend_from_slice(&VERSION.to_be_bytes());
            r.extend_from_slice(&5u16.to_be_bytes());
            r.extend_from_slice(&0u32.to_be_bytes());
            r.extend_from_slice(&1u32.to_be_bytes());
            r.extend_from_slice(&device_record());
            r.extend_from_slice(&[0xE0, 1, 1, 0, 0xE0, 1, 1, 0]);
            s.write_all(&r)
        }
        OP_REQ_IMPORT => {
            let mut bus = [0u8; 32];
            s.read_exact(&mut bus)?;
            let end = bus.iter().position(|&b| b == 0).unwrap_or(32);
            let mut r = Vec::new();
            r.extend_from_slice(&VERSION.to_be_bytes());
            r.extend_from_slice(&3u16.to_be_bytes());
            if &bus[..end] == BUSID.as_bytes() && !may_import {
                let n = refused.fetch_add(1, Ordering::Relaxed) + 1;
                tracing::warn!(target: "shared_radio", "Refused an import of the virtual controller by another program ({n} so far)");
                r.extend_from_slice(&1u32.to_be_bytes());
                return s.write_all(&r);
            }
            if &bus[..end] != BUSID.as_bytes() || attached.swap(true, Ordering::AcqRel) {
                r.extend_from_slice(&1u32.to_be_bytes());
                return s.write_all(&r);
            }
            r.extend_from_slice(&0u32.to_be_bytes());
            r.extend_from_slice(&device_record());
            let result = s.write_all(&r).and_then(|()| {
                if stop.load(Ordering::Acquire) {
                    let _ = s.shutdown(Shutdown::Both);
                    return Ok(());
                }
                tracing::info!(target: "shared_radio", "Windows imported the virtual controller");
                let out = s.try_clone()?;
                let _ = out.set_write_timeout(Some(WRITE_TIMEOUT));
                if radio.send(ToRadio::Attached(out)).is_err() {
                    let _ = s.shutdown(Shutdown::Both);
                    return Ok(());
                }
                s.set_read_timeout(Some(URB_READ_TIMEOUT))?;
                loop {
                    if stop.load(Ordering::Acquire) {
                        let _ = s.shutdown(Shutdown::Both);
                        return Ok(());
                    }
                    let urb = match read_urb(&mut s) {
                        Ok(u) => u,
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
                        Err(e) => return Err(e),
                    };
                    if radio.send(ToRadio::Urb(urb)).is_err() {
                        return Ok(());
                    }
                }
            });
            // Before the next import can be told
            let _ = radio.send(ToRadio::Detached);
            attached.store(false, Ordering::Release);
            result
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Wire(Vec<u8>, bool);

    impl Write for Wire {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Conn for Wire {
        fn close(&mut self) {
            self.1 = true;
        }
    }

    fn submit(seq: u32, direction: u32, ep: u32, length: u32, setup: [u8; 8], payload: &[u8]) -> Vec<u8> {
        let mut h = Vec::new();
        for v in [CMD_SUBMIT, seq, 0, direction, ep, 0, length, 0, 0, 0] {
            h.extend_from_slice(&v.to_be_bytes());
        }
        h.extend_from_slice(&setup);
        h.extend_from_slice(payload);
        h
    }

    fn urb(bytes: &[u8]) -> Urb {
        read_urb(&mut &bytes[..]).unwrap()
    }

    fn radio() -> Radio<Wire> {
        let mut r = Radio::default();
        r.attach(Wire::default());
        r
    }

    fn sent(r: &mut Radio<Wire>) -> Vec<u8> {
        std::mem::take(&mut r.out.as_mut().unwrap().0)
    }

    /// RET_SUBMIT: (seq, status, actual length, data)
    fn parse_ret(b: &[u8]) -> (u32, i32, u32, Vec<u8>) {
        assert_eq!(be32(b, 0), RET_SUBMIT);
        (be32(b, 4), be32(b, 20) as i32, be32(b, 24), b[48..].to_vec())
    }

    #[test]
    fn descriptors() {
        assert_eq!(
            device_descriptor(),
            [
                0x12, 0x01, 0x00, 0x02, 0xE0, 0x01, 0x01, 0x40, 0x09, 0x12, 0x03, 0xBC, 0x00, 0x01, 0x01, 0x02, 0x03,
                0x01
            ]
        );
        let c = config_descriptor();
        assert_eq!(c.len(), 9 + 30 + 7 * 23);
        assert_eq!(&c[..9], &[9, 2, c.len() as u8, (c.len() >> 8) as u8, 2, 1, 0, 0xA0, 50]);
        assert_eq!(&c[c.len() - 23..c.len() - 14], &[9, 4, 1, 6, 2, 0xE0, 1, 1, 0]);
        assert_eq!(&c[c.len() - 7..], &[7, 5, 0x83, 1, 63, 0, 1]);
        assert_eq!(string_descriptor(0), Some(vec![4, 3, 9, 4]));
        assert_eq!(string_descriptor(3).unwrap()[..4], [18, 3, b'B', 0]);
        assert_eq!(string_descriptor(4), None);
        assert_eq!(device_record().len(), 312);
    }

    #[test]
    fn commands_and_events() {
        let mut r = radio();
        // Windows reads events before it sends anything
        assert_eq!(r.urb(&urb(&submit(7, 1, 1, 16, [0; 8], &[]))).unwrap(), None);
        assert!(sent(&mut r).is_empty());
        // HCI Reset
        let setup = [0x20, 0, 0, 0, 0, 0, 3, 0];
        let c = r.urb(&urb(&submit(8, 0, 0, 3, setup, &[0x03, 0x0C, 0]))).unwrap();
        assert_eq!(c, Some(vec![1, 0x03, 0x0C, 0]));
        assert_eq!(parse_ret(&sent(&mut r)), (8, 0, 3, vec![]));
        // Its answer goes to the read queued, cut to its length
        let event = [4, 0x0E, 4, 1, 0x03, 0x0C, 0];
        r.deliver(&event).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)), (7, 0, 6, event[1..].to_vec()));
        // A bad length stalls
        assert_eq!(r.urb(&urb(&submit(9, 0, 0, 3, setup, &[0x03, 0x0C, 5]))).unwrap(), None);
        assert_eq!(parse_ret(&sent(&mut r)).1, STALL);
    }

    #[test]
    fn long_packets_are_cut_to_the_reads() {
        let mut r = radio();
        r.deliver(&[2, 0x40, 0x20, 4, 0, 1, 2, 3, 4]).unwrap();
        r.urb(&urb(&submit(1, 1, 2, 5, [0; 8], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).3, vec![0x40, 0x20, 4, 0, 1]);
        r.urb(&urb(&submit(2, 1, 2, 64, [0; 8], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).3, vec![2, 3, 4]);
    }

    #[test]
    fn acl_out_and_unlink() {
        let mut r = radio();
        let acl = r.urb(&urb(&submit(3, 0, 2, 5, [0; 8], &[0x40, 0x20, 1, 0, 9]))).unwrap();
        assert_eq!(acl, Some(vec![2, 0x40, 0x20, 1, 0, 9]));
        assert_eq!(parse_ret(&sent(&mut r)), (3, 0, 5, vec![]));
        r.urb(&urb(&submit(4, 1, 1, 16, [0; 8], &[]))).unwrap();
        let mut u = Vec::new();
        for v in [CMD_UNLINK, 5, 0, 0, 0, 4] {
            u.extend_from_slice(&v.to_be_bytes());
        }
        u.extend_from_slice(&[0; 24]);
        r.urb(&urb(&u)).unwrap();
        let b = sent(&mut r);
        assert_eq!((be32(&b, 0), be32(&b, 4), be32(&b, 20) as i32), (RET_UNLINK, 5, UNLINKED));
        // A request without packets on the isochronous endpoint stalls
        r.urb(&urb(&submit(6, 1, 3, 9, [0; 8], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).1, STALL);
    }

    #[test]
    fn only_isochronous_requests_have_packets() {
        let mut request = submit(1, 1, 3, 27, [0; 8], &[]);
        for packets in [0, u32::MAX] {
            request[32..36].copy_from_slice(&packets.to_be_bytes());
            assert_eq!(urb(&request).packets, None);
        }
        // The field on another endpoint is not looked at
        let mut bulk = submit(1, 0, 2, 0, [0; 8], &[]);
        bulk[32..36].copy_from_slice(&3u32.to_be_bytes());
        assert_eq!(urb(&bulk).ep, 2);
    }

    #[test]
    fn get_descriptor_and_standard_requests() {
        let mut r = radio();
        r.urb(&urb(&submit(1, 1, 0, 9, [0x80, 6, 0, 2, 0, 0, 9, 0], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).3, config_descriptor()[..9].to_vec());
        r.urb(&urb(&submit(2, 1, 0, 2, [0x80, 8, 0, 0, 0, 0, 1, 0], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).3, vec![1]);
        r.urb(&urb(&submit(3, 0, 0, 0, [0, 9, 1, 0, 0, 0, 0, 0], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).1, 0);
        r.urb(&urb(&submit(4, 1, 0, 4, [0xC0, 1, 0, 0, 0, 0, 4, 0], &[]))).unwrap();
        assert_eq!(parse_ret(&sent(&mut r)).1, STALL);
    }

    #[test]
    fn a_full_event_queue() {
        let mut r = radio();
        // Advertising reports and inquiry results are dropped, and leave
        // room for other events
        for _ in 0..QUEUE_MAX {
            r.deliver(&[4, 0x3E, 2, 2, 0]).unwrap();
            r.deliver(&[4, 0x2F, 2, 1, 0]).unwrap();
        }
        assert_eq!(r.packets[0].len(), QUEUE_MAX / 2);
        for _ in QUEUE_MAX / 2..QUEUE_MAX {
            r.deliver(&[4, 0x0E, 4, 1, 0, 0, 0]).unwrap();
        }
        // Too many of those end the connection
        assert!(r.deliver(&[4, 0x0E, 4, 1, 0, 0, 0]).is_err());
        r.close();
        assert!(!r.attached());
    }

    /// An import of `bus` on a loopback connection of this process's own,
    /// by a program that may do so or not: the reply's status, and what the
    /// radio thread was told first
    fn import_with(bus: &str, may_import: bool, refused: &AtomicU32, _attaching_now: bool) -> (u32, Option<ToRadio>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let attached = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        let status = thread::scope(|scope| {
            let served = scope.spawn(|| connection(server, &tx, &attached, may_import, refused, &stop));
            let mut request = Vec::new();
            request.extend_from_slice(&VERSION.to_be_bytes());
            request.extend_from_slice(&OP_REQ_IMPORT.to_be_bytes());
            request.extend_from_slice(&0u32.to_be_bytes());
            let mut b = [0u8; 32];
            b[..bus.len()].copy_from_slice(bus.as_bytes());
            request.extend_from_slice(&b);
            client.write_all(&request).unwrap();
            let mut reply = [0u8; 8];
            client.read_exact(&mut reply).unwrap();
            // The connection ends (an imported one: when Windows lets go)
            drop(client);
            let _ = served.join().unwrap();
            be32(&reply, 4)
        });
        assert!(!attached.load(Ordering::Acquire));
        (status, rx.try_recv().ok())
    }

    fn import(bus: &str, may_import: bool, refused: &AtomicU32) -> (u32, Option<ToRadio>) {
        import_with(bus, may_import, refused, true)
    }

    #[test]
    fn imports_outside_attach_window_are_refused() {
        let refused = AtomicU32::new(0);
        let (status, told) = import_with(BUSID, false, &refused, false);
        assert_eq!(status, 1);
        assert!(told.is_none());
        assert_eq!(refused.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn imports_by_other_programs_are_refused() {
        let refused = AtomicU32::new(0);
        for _ in 0..2 {
            let (status, told) = import(BUSID, false, &refused);
            assert_eq!((status, told.is_none()), (1, true));
        }
        assert_eq!(refused.load(Ordering::Relaxed), 2);
        // Another bus is no import of the controller: refused as before,
        // not counted
        let (status, _) = import("2-1", false, &refused);
        assert_eq!((status, refused.load(Ordering::Relaxed)), (1, 2));
    }

    #[test]
    fn a_program_that_may_import() {
        let refused = AtomicU32::new(0);
        let (status, told) = import(BUSID, true, &refused);
        assert_eq!(status, 0);
        assert!(matches!(told, Some(ToRadio::Attached(_))));
        assert_eq!(refused.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn invalid_requests() {
        assert!(read_urb(&mut &submit(1, 2, 0, 0, [0; 8], &[])[..]).is_err());
        let mut h = submit(1, 0, 2, 4, [0; 8], &[]);
        h[0..4].copy_from_slice(&9u32.to_be_bytes());
        assert!(read_urb(&mut &h[..]).is_err());
        // Cut OUT data
        assert!(read_urb(&mut &submit(1, 0, 2, 4, [0; 8], &[1, 2])[..]).is_err());
    }
}
