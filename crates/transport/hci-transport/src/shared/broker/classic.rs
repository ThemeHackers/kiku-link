//! Classic (BR/EDR) links of Windows'.
//!
//! A classic device has one link to the adapter's address and one link key
//! for it, so a device belongs to this host or to Windows as a whole. This
//! host's are those it is connected or connecting to, and the audio devices
//! saved in BlueCaster ([`Classic::devices`]): Windows cannot connect to
//! them. Windows gets any other device. A device this host pages is this
//! host's from then on: Windows loses its link to it.
//!
//! What Windows wants on the air (inquiry, page, name request) is accepted
//! at once and sent to the adapter one at a time, when it disturbs this
//! host's audio least ([`Broker::classic_step`]). Each of them ends within a
//! bounded time, with the event Windows waits for.
//!
//! Events go to the owner of their handle or address. A connection a device
//! starts gets its owner before either host hears of it ([`super::incoming`]).
//! A voice link has the owner of its device ([`super::voice`]).

use std::time::{Duration, Instant};

use super::incoming::{ACCEPT_TIMEOUT, Incoming, OP_ACCEPT_CONNECTION, OP_REJECT_CONNECTION, failed};
use super::{
    Broker, EVENT, Io, MAX_LINKS, OP_CREATE_CONNECTION, OP_DISCONNECT, Origin, cmd, complete, complete_with,
    status_event, u16_at,
};

pub(super) type Address = [u8; 6];

const OP_INQUIRY: u16 = 0x0401;
const OP_INQUIRY_CANCEL: u16 = 0x0402;
const OP_CREATE_CANCEL: u16 = 0x0408;
const OP_LINK_KEY_NEGATIVE: u16 = 0x040C;
const OP_REMOTE_NAME: u16 = 0x0419;
const OP_REMOTE_NAME_CANCEL: u16 = 0x041A;
const OP_SWITCH_ROLE: u16 = 0x080B;
const OP_SET_EVENT_MASK: u16 = 0x0C01;
const OP_WRITE_INQUIRY_MODE: u16 = 0x0C45;
const OP_WRITE_SECURE_CONNECTIONS: u16 = 0x0C7A;

/// Commands whose first argument is the address of a connected (or
/// connecting) device: the pairing answers, and Switch Role
pub(super) const ADDRESS_COMMANDS: [u16; 12] =
    [0x040B, 0x040C, 0x040D, 0x040E, 0x042B, 0x042C, 0x042D, 0x042E, 0x042F, 0x0433, 0x0434, OP_SWITCH_ROLE];

/// The events Windows' classic links need, as Set Event Mask has them
const EVENTS: u64 = events(&[
    0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x0B, 0x0C, 0x0D, 0x11, 0x12, 0x13, 0x14, 0x16, 0x17, 0x18, 0x1B,
    0x1C, 0x1D, 0x20, 0x22, 0x23, 0x2C, 0x2D, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x38, 0x3B, 0x3C, 0x3D,
]);

const fn events(codes: &[u8]) -> u64 {
    let (mut mask, mut i) = (0, 0);
    while i < codes.len() {
        mask |= 1 << (codes[i] - 1);
        i += 1;
    }
    mask
}

const LINK_KEY_NOTIFICATION: u8 = 0x18;

// Statuses
pub(super) const UNKNOWN_CONNECTION: u8 = 0x02;
const PAGE_TIMEOUT: u8 = 0x04;
const LIMIT_EXCEEDED: u8 = 0x09;
const ALREADY_EXISTS: u8 = 0x0B;
pub(super) const DISALLOWED: u8 = 0x0C;
pub(super) const LIMITED_RESOURCES: u8 = 0x0D;
/// "Connection Rejected due to Unacceptable BD_ADDR": a refusal of this one
/// device. "Command Disallowed" would read as "busy, try again", and
/// "Connection Already Exists" would have Windows look for a link it does
/// not have
const NOT_YOURS: u8 = 0x0F;
pub(super) const INVALID_PARAMETERS: u8 = 0x12;
const LOCAL_HOST_TERMINATED: u8 = 0x16;
const CONTROLLER_BUSY: u8 = 0x3A;

/// Windows' page or name request ends after this at the adapter (the Core
/// Specification's default page timeout). This host's own is far longer, and
/// the adapter has one setting for both
const PAGE_MAX: Duration = Duration::from_millis(5120);
/// Something Windows wants that could not start within this has failed
const WAIT_MAX: Duration = Duration::from_secs(10);
/// The adapter refused to start it now: again after this
const RETRY: Duration = Duration::from_millis(500);
/// How long the adapter may take beyond the time it was given
pub(super) const OVERDUE: Duration = Duration::from_secs(3);
/// A page of Windows' that gave way to this host's once runs at least this
/// long the next time (two page scan intervals): while this host looks for
/// headphones that are off, a keyboard still connects
const SLICE: Duration = Duration::from_millis(2560);
/// This host's command waits for the end of Windows' at most this long
const HOLD_MAX: Duration = Duration::from_secs(4);

/// The steps of this host's connection to its first audio, at most
const SETUP: Duration = Duration::from_secs(8);
/// A stream that stopped may start again at once (another codec, a new
/// configuration): this long
const RESTART: Duration = Duration::from_secs(3);
/// No audio packet for this long: the stream stopped
const STREAM_GAP: Duration = Duration::from_millis(250);
/// Audio has flowed this long: the stream runs
const STREAM_STEADY: Duration = Duration::from_secs(1);
/// ...with this many packets, of at least this length (signalling's are
/// fewer or shorter)
const STREAM_PACKETS: u32 = 20;
const STREAM_LENGTH: usize = 100;

/// Beside a running stream, an inquiry of Windows' is this long at most (2 x
/// 1.28 s), and the next one starts this long after it: Windows inquires
/// about once a minute by itself
const INQUIRY_BESIDE_AUDIO: u8 = 2;
const INQUIRY_EVERY: Duration = Duration::from_secs(20);

fn units(n: u8) -> Duration {
    Duration::from_millis(1280 * u64::from(n))
}

pub(super) fn address(p: &[u8], at: usize) -> Option<Address> {
    p.get(at..at + 6)?.try_into().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    /// This host
    BlueCaster,
    Windows,
    /// Windows' controller was reset or detached: the link is being ended,
    /// and nobody hears of it
    Nobody,
}

/// A classic link. (Windows' LE links are in [`super::Peer`].)
#[derive(Debug, Clone)]
struct Link {
    handle: u16,
    addr: Address,
    owner: Owner,
}

/// Why an operation of Windows' was stopped at the adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// This host needed the radio: it starts again later
    Again,
    /// Windows hears this status
    Fail(u8),
    /// Windows' controller was reset: nobody waits for it
    Forget,
}

/// An operation on the air that Windows waits for
#[derive(Debug, Clone)]
struct Air {
    /// Inquiry, Create Connection or Remote Name Request
    op: u16,
    params: Vec<u8>,
    /// Its device (Inquiry: none)
    addr: Address,
    asked: Instant,
    /// Sent to the adapter then
    sent: Option<Instant>,
    not_before: Instant,
    stop: Option<Stop>,
    gave_way: bool,
}

impl Air {
    fn lap(&self) -> &[u8] {
        &self.params[..3]
    }

    /// How long the adapter may work on it
    fn limit(&self) -> Duration {
        if self.op == OP_INQUIRY { units(self.params[3]) } else { PAGE_MAX }
    }
}

/// This host's stream, as its packets show it: when may Windows' operations
/// not start
#[derive(Debug, Default)]
struct Stream {
    first: Option<Instant>,
    last: Option<Instant>,
    packets: u32,
    /// This host is connecting or restarting its stream, at most until then
    setup_until: Option<Instant>,
}

impl Stream {
    fn steady(&self) -> bool {
        self.packets >= STREAM_PACKETS
            && matches!((self.first, self.last), (Some(a), Some(b)) if b.saturating_duration_since(a) >= STREAM_STEADY)
    }

    fn quiet(&self, now: Instant) -> bool {
        self.last.is_none_or(|t| now.saturating_duration_since(t) > STREAM_GAP)
    }

    fn packet(&mut self, now: Instant) {
        if self.quiet(now) {
            if self.steady() {
                self.setup_until = Some(now + RESTART);
            }
            (self.first, self.packets) = (Some(now), 0);
        }
        self.last = Some(now);
        self.packets = self.packets.saturating_add(1);
        if self.setup_until.is_some() && self.steady() {
            self.setup_until = None;
        }
    }

    fn running(&self, now: Instant) -> bool {
        self.steady() && !self.quiet(now)
    }

    fn starting(&self, now: Instant) -> bool {
        self.setup_until.is_some_and(|t| now < t)
            || (self.steady()
                && self.quiet(now)
                && self.last.is_some_and(|t| now.saturating_duration_since(t) < RESTART))
    }
}

#[derive(Debug, Default)]
pub(super) struct Classic {
    links: Vec<Link>,
    /// What Windows waits for; at most one is at the adapter
    air: Vec<Air>,
    /// BlueCaster's audio devices: never Windows'
    devices: Vec<Address>,
    /// This host pages, accepts or asks the name of this device
    page: Option<Address>,
    accept: Option<Address>,
    name: Option<Address>,
    /// This host inquires: the access code, and whether the adapter started
    inquiry: Option<([u8; 3], bool)>,
    /// This host's command that waits for the end of Windows' page, and
    /// until when
    held: Option<(Vec<u8>, Instant)>,
    /// Inquiry modes: this host's, Windows', and what the adapter has
    modes: [u8; 3],
    /// Windows supports Secure Connections
    secure: bool,
    /// Windows' last inquiry ended then
    inquired: Option<Instant>,
    stream: Stream,
    /// Connections that devices start
    pub(super) incoming: Incoming,
}

const MODE_HOST: usize = 0;
const MODE_WINDOWS: usize = 1;
const MODE_ADAPTER: usize = 2;

impl Classic {
    pub(super) fn owner(&self, handle: u16) -> Option<Owner> {
        self.links.iter().find(|l| l.handle == handle & 0x0FFF).map(|l| l.owner)
    }

    /// The device `handle` is the data link of
    pub(super) fn address_of(&self, handle: u16) -> Option<Address> {
        self.links.iter().find(|l| l.handle == handle & 0x0FFF).map(|l| l.addr)
    }

    /// Whose device it is, as its data link has it
    pub(super) fn owner_of(&self, addr: Address) -> Owner {
        match self.links.iter().find(|l| l.addr == addr) {
            Some(link) => link.owner,
            None if self.windows_device(addr) => Owner::Windows,
            None => Owner::BlueCaster,
        }
    }

    fn link_to(&self, addr: Address, owner: Owner) -> Option<u16> {
        self.links.iter().find(|l| l.addr == addr && l.owner == owner).map(|l| l.handle)
    }

    /// Windows' links
    pub(super) fn links(&self) -> usize {
        self.links.iter().filter(|l| l.owner == Owner::Windows).count()
    }

    /// Connections Windows waits for
    pub(super) fn pages(&self) -> usize {
        self.air.iter().filter(|a| a.op == OP_CREATE_CONNECTION).count()
    }

    pub(super) fn set_devices(&mut self, devices: &[String]) {
        self.devices = super::addresses(devices);
    }

    /// This host streams, or is about to
    pub(super) fn stream_busy(&self, now: Instant) -> bool {
        self.stream.running(now) || self.stream.starting(now)
    }

    /// The device is this host's
    pub(super) fn ours(&self, addr: Address) -> bool {
        self.page == Some(addr)
            || self.accept == Some(addr)
            || self.incoming.owner(addr) == Some(Owner::BlueCaster)
            || self.devices.contains(&addr)
            || self.link_to(addr, Owner::BlueCaster).is_some()
    }

    /// Events about this device are Windows'
    pub(super) fn windows_device(&self, addr: Address) -> bool {
        self.link_to(addr, Owner::Windows).is_some()
            || self.incoming.owner(addr) == Some(Owner::Windows)
            || self.air.iter().any(|a| a.op == OP_CREATE_CONNECTION && a.addr == addr && a.sent.is_some())
    }

    /// Windows waits for a connection to the device
    pub(super) fn windows_wants(&self, addr: Address) -> bool {
        self.air.iter().any(|a| a.op == OP_CREATE_CONNECTION && a.addr == addr)
    }

    fn sent(&self) -> Option<usize> {
        self.air.iter().position(|a| a.sent.is_some())
    }

    /// An audio packet of this host's went out
    pub(super) fn audio(&mut self, now: Instant, length: usize) {
        if length >= STREAM_LENGTH {
            self.stream.packet(now);
        }
    }
}

/// An address command's Command Complete (Switch Role: Command Status)
pub(super) fn address_answer(op: u16, status: u8, addr: Address) -> Vec<u8> {
    if op == OP_SWITCH_ROLE {
        return status_event(op, status);
    }
    let mut ret = vec![status];
    ret.extend_from_slice(&addr);
    complete_with(op, &ret)
}

/// The event that ends an operation Windows waits for
fn ended(air: &Air, status: u8) -> Vec<u8> {
    match air.op {
        OP_INQUIRY => vec![EVENT, 0x01, 1, 0],
        OP_CREATE_CONNECTION => failed(air.addr, status),
        _ => {
            let mut p = vec![EVENT, 0x07, 255, status];
            p.extend_from_slice(&air.addr);
            p.resize(3 + 255, 0);
            p
        }
    }
}

/// An inquiry result in the format a lower inquiry mode has: the results
/// have the format of the host whose inquiry it is
fn result_for(mode: u8, p: &[u8]) -> Vec<u8> {
    let one = p.len() >= 18 && p[3] == 1;
    match (p[1], mode) {
        // Extended to RSSI: the EIR goes
        (0x2F, 1) if one => [&[EVENT, 0x22, 15], &p[3..18]].concat(),
        // To the standard one: the RSSI goes too, one more reserved octet
        (0x2F | 0x22, 0) if one => [&[EVENT, 0x02, 15], &p[3..12], &[0], &p[12..17]].concat(),
        _ => p.to_vec(),
    }
}

impl Broker {
    // ---- from Windows ----------------------------------------------------

    /// A classic command of Windows'. True: taken; false: the virtual
    /// controller answers it
    pub(super) fn classic_command(&mut self, io: &mut dyn Io, op: u16, packet: &[u8]) -> bool {
        let p = &packet[4..];
        let now = (self.clock)();
        match op {
            OP_INQUIRY => {
                if p.len() != 5 || !(1..=0x30).contains(&p[3]) {
                    io.guest(&status_event(op, INVALID_PARAMETERS));
                } else if self.classic.air.iter().any(|a| a.op == op) {
                    io.guest(&status_event(op, DISALLOWED));
                } else if !self.audio_ready {
                    // This host starts: nothing is found
                    return false;
                } else {
                    self.want(io, op, p, [0; 6], now);
                }
            }
            OP_INQUIRY_CANCEL => {
                let at = self.classic.air.iter().position(|a| a.op == OP_INQUIRY);
                io.guest(&complete(op, if at.is_some() { 0 } else { DISALLOWED }));
                if let Some(i) = at {
                    self.end_inquiry(io, i, now, false);
                }
            }
            OP_CREATE_CONNECTION => match address(p, 0).filter(|_| p.len() == 13) {
                None => io.guest(&status_event(op, INVALID_PARAMETERS)),
                Some(addr) => match self.classic_refusal(addr) {
                    Some(status) => {
                        if status == NOT_YOURS {
                            io.decided("windows page refused: BlueCaster's device");
                        }
                        tracing::info!(target: "shared_radio", "Windows classic connection refused with 0x{status:02x}");
                        io.guest(&status_event(op, status));
                    }
                    None => {
                        let mut params = p.to_vec();
                        // This adapter stays the central: a device that took
                        // the role over at once would put its link in a
                        // piconet of its own, beside the audio's
                        params[12] = 0;
                        self.want(io, op, &params, addr, now);
                    }
                },
            },
            OP_REMOTE_NAME => match address(p, 0).filter(|_| p.len() == 10) {
                None => io.guest(&status_event(op, INVALID_PARAMETERS)),
                Some(_) if !self.audio_ready || self.classic.air.iter().any(|a| a.op == op) => {
                    io.guest(&status_event(op, DISALLOWED));
                }
                Some(addr) => self.want(io, op, p, addr, now),
            },
            OP_CREATE_CANCEL | OP_REMOTE_NAME_CANCEL => {
                let Some(addr) = address(p, 0) else {
                    io.guest(&complete(op, INVALID_PARAMETERS));
                    return true;
                };
                let of = if op == OP_CREATE_CANCEL { OP_CREATE_CONNECTION } else { OP_REMOTE_NAME };
                let at = self.classic.air.iter().position(|a| a.op == of && a.addr == addr);
                let status = match at {
                    Some(_) => 0,
                    None if self.classic.link_to(addr, Owner::Windows).is_some() => ALREADY_EXISTS,
                    None => UNKNOWN_CONNECTION,
                };
                io.guest(&address_answer(op, status, addr));
                if let Some(i) = at {
                    self.stop(io, i, Stop::Fail(UNKNOWN_CONNECTION));
                }
            }
            OP_ACCEPT_CONNECTION | OP_REJECT_CONNECTION => self.windows_answers(io, op, packet),
            _ if ADDRESS_COMMANDS.contains(&op) => match address(p, 0) {
                None => io.guest(&address_answer(op, INVALID_PARAMETERS, [0; 6])),
                Some(addr) if self.classic.windows_device(addr) => {
                    if op == OP_LINK_KEY_NEGATIVE {
                        self.windows_forgot(io, addr);
                    }
                    self.queue(io, Origin::Guest, packet.to_vec());
                }
                Some(addr) => io.guest(&address_answer(op, UNKNOWN_CONNECTION, addr)),
            },
            // The adapter's buffers, once this host has read them
            super::OP_READ_BUFFER_SIZE => match self.credits.for_windows() {
                Some((length, count)) => {
                    let ([l0, l1], [c0, c1]) = (length.to_le_bytes(), count.to_le_bytes());
                    let (voice_length, voice_count) = self.voice_buffers();
                    let [v0, v1] = voice_count.to_le_bytes();
                    io.guest(&complete_with(op, &[0, l0, l1, voice_length, c0, c1, v0, v1]));
                }
                None => return false,
            },
            // Settings of Windows' that change what it is sent; the virtual
            // controller answers them
            OP_WRITE_INQUIRY_MODE => {
                self.classic.modes[MODE_WINDOWS] = p.first().copied().unwrap_or(0);
                return false;
            }
            OP_WRITE_SECURE_CONNECTIONS => {
                self.classic.secure = p.first() == Some(&1);
                return false;
            }
            _ => return false,
        }
        true
    }

    /// Why Windows may not page this device now
    fn classic_refusal(&self, addr: Address) -> Option<u8> {
        let c = &self.classic;
        if !self.audio_ready {
            Some(DISALLOWED)
        } else if c.ours(addr) {
            Some(NOT_YOURS)
        } else if c.links.iter().any(|l| l.addr == addr) || c.incoming.waits_for(addr) || c.windows_wants(addr) {
            Some(ALREADY_EXISTS)
        } else if self.taken() + usize::from(self.attempt.is_some()) >= MAX_LINKS {
            Some(LIMIT_EXCEEDED)
        } else if !self.credits.room(false) {
            Some(LIMITED_RESOURCES)
        } else {
            None
        }
    }

    /// Windows' operation is accepted; it starts as soon as it may
    fn want(&mut self, io: &mut dyn Io, op: u16, params: &[u8], addr: Address, now: Instant) {
        io.guest(&status_event(op, 0));
        self.classic.air.push(Air {
            op,
            params: params.to_vec(),
            addr,
            asked: now,
            sent: None,
            not_before: now,
            stop: None,
            gave_way: false,
        });
        // A page goes before an inquiry of Windows' own
        if op == OP_CREATE_CONNECTION
            && let Some(i) = self.classic.sent().filter(|&i| self.classic.air[i].op == OP_INQUIRY)
        {
            self.end_inquiry(io, i, now, true);
        }
        self.classic_step(io);
        if self.classic.air.iter().any(|a| a.sent.is_none() && a.op == op && a.addr == addr) {
            io.decided("windows operation waits");
        }
    }

    /// Windows' inquiry `i` ends now, `tell`: with its Inquiry Complete
    fn end_inquiry(&mut self, io: &mut dyn Io, i: usize, now: Instant, tell: bool) {
        let air = self.classic.air.remove(i);
        if air.sent.is_some() {
            self.classic.inquired = Some(now);
            self.queue(io, Origin::Internal, cmd(OP_INQUIRY_CANCEL, &[]));
        }
        if tell {
            io.decided("windows inquiry shortened");
            io.guest(&ended(&air, 0));
        }
    }

    /// Stops Windows' page or name request `i`: cancelled at the adapter,
    /// whose completion then ends it as `why` says; ended at once when it
    /// had not started
    fn stop(&mut self, io: &mut dyn Io, i: usize, why: Stop) {
        let air = &mut self.classic.air[i];
        if air.sent.is_none() {
            let air = self.classic.air.remove(i);
            if let Stop::Fail(status) = why {
                io.guest(&ended(&air, status));
            }
            return;
        }
        let first = air.stop.is_none();
        air.stop = Some(why);
        if first {
            let op = if air.op == OP_CREATE_CONNECTION { OP_CREATE_CANCEL } else { OP_REMOTE_NAME_CANCEL };
            let addr = air.addr;
            self.queue(io, Origin::Internal, cmd(op, &addr));
        }
    }

    /// Windows let the virtual controller go, or reset it: its operations
    /// and classic links end, and it hears nothing of that
    pub(super) fn classic_guest_closed(&mut self, io: &mut dyn Io) {
        let now = (self.clock)();
        for i in (0..self.classic.air.len()).rev() {
            if self.classic.air[i].op == OP_INQUIRY {
                self.end_inquiry(io, i, now, false);
            } else {
                self.stop(io, i, Stop::Forget);
            }
        }
        let c = &mut self.classic;
        (c.modes[MODE_WINDOWS], c.secure) = (0, false);
        let mut handles = Vec::new();
        for l in c.links.iter_mut().filter(|l| l.owner == Owner::Windows) {
            l.owner = Owner::Nobody;
            handles.push(l.handle);
        }
        for h in handles {
            self.end_link(io, h);
        }
        self.incoming_guest_closed(io);
    }

    pub(super) fn end_link(&mut self, io: &mut dyn Io, handle: u16) {
        let [lo, hi] = handle.to_le_bytes();
        self.queue(io, Origin::Internal, cmd(OP_DISCONNECT, &[lo, hi, 0x13]));
    }

    // ---- from this host --------------------------------------------------

    /// This host's command, before it goes to the adapter. None: it was
    /// answered, or it waits
    pub(super) fn classic_primary(&mut self, io: &mut dyn Io, op: u16, packet: &[u8]) -> Option<Vec<u8>> {
        let p = &packet[4..];
        let addr = address(p, 0).unwrap_or_default();
        let now = (self.clock)();
        // This host sent its next command: the one before waits no longer
        if let Some((held, _)) = self.classic.held.take() {
            self.queue(io, Origin::Primary, held);
        }
        match op {
            OP_SET_EVENT_MASK => {
                // Both hosts' events: this host leaves alone what it did not
                // ask for
                if let Ok(mask) = <[u8; 8]>::try_from(p) {
                    return Some(cmd(op, &(u64::from_le_bytes(mask) | EVENTS).to_le_bytes()));
                }
            }
            OP_WRITE_INQUIRY_MODE => {
                let mode = p.first().copied().unwrap_or(0);
                (self.classic.modes[MODE_HOST], self.classic.modes[MODE_ADAPTER]) = (mode, mode);
            }
            OP_INQUIRY if p.len() == 5 => {
                self.classic.inquiry = Some(([p[0], p[1], p[2]], false));
                if let Some(i) = self.classic.sent().filter(|&i| self.classic.air[i].op == OP_INQUIRY) {
                    // One inquiry at a time. Windows' goes on as this host's
                    self.queue(io, Origin::Internal, cmd(OP_INQUIRY_CANCEL, &[]));
                    self.classic.air[i].sent = None;
                    io.decided("windows inquiry joins BlueCaster's");
                }
                self.inquiry_mode(io, MODE_HOST);
            }
            OP_ACCEPT_CONNECTION => {
                self.classic.accept = Some(addr);
                self.host_answers(addr);
            }
            OP_REJECT_CONNECTION => self.host_answers(addr),
            OP_CREATE_CONNECTION => {
                self.classic.page = Some(addr);
                return self.classic_page_first(io, packet, addr, now);
            }
            OP_REMOTE_NAME => {
                self.classic.name = Some(addr);
                if self.classic.sent().is_some_and(|i| self.classic.air[i].op != OP_INQUIRY) {
                    self.classic.held = Some((packet.to_vec(), now + HOLD_MAX));
                    return None;
                }
            }
            _ if ADDRESS_COMMANDS.contains(&op) && self.classic.windows_device(addr) => {
                io.primary(&address_answer(op, UNKNOWN_CONNECTION, addr));
                return None;
            }
            _ => {}
        }
        Some(packet.to_vec())
    }

    /// This host pages: Windows' operations on the air make room, and
    /// Windows' link to that device ends. The page waits while they do
    fn classic_page_first(&mut self, io: &mut dyn Io, packet: &[u8], addr: Address, now: Instant) -> Option<Vec<u8>> {
        // Windows no longer gets this device
        while let Some(i) = self.classic.air.iter().position(|a| a.addr == addr && a.sent.is_none()) {
            self.stop(io, i, Stop::Fail(NOT_YOURS));
        }
        let mut wait = self.page_ends_request(io, addr, NOT_YOURS);
        if let Some(handle) = self.classic.link_to(addr, Owner::Windows) {
            io.decided("windows link ended: BlueCaster pages the device");
            self.end_link(io, handle);
            wait = true;
        }
        if let Some(i) = self.classic.sent() {
            let air = &self.classic.air[i];
            if air.op == OP_INQUIRY {
                self.end_inquiry(io, i, now, true);
            } else {
                wait = true;
                if air.addr == addr && air.op == OP_CREATE_CONNECTION {
                    self.stop(io, i, Stop::Fail(NOT_YOURS));
                } else if !air.gave_way && air.stop.is_none() {
                    io.decided("windows operation gives way to BlueCaster's page");
                    self.stop(io, i, Stop::Again);
                }
            }
        }
        if !wait {
            return Some(packet.to_vec());
        }
        self.classic.held = Some((packet.to_vec(), now + HOLD_MAX));
        None
    }

    /// This host reset the adapter: every link and operation is gone, and
    /// Windows hears so
    pub(super) fn classic_reset(&mut self, io: &mut dyn Io) {
        let old = std::mem::take(&mut self.classic);
        self.classic.devices = old.devices;
        self.classic.modes[MODE_WINDOWS] = old.modes[MODE_WINDOWS];
        self.classic.secure = old.secure;
        self.classic.incoming = old.incoming;
        for addr in self.classic.incoming.reset() {
            io.guest(&failed(addr, ACCEPT_TIMEOUT));
        }
        for l in &old.links {
            if l.owner == Owner::Windows {
                let [lo, hi] = l.handle.to_le_bytes();
                io.guest(&[EVENT, 0x05, 4, 0, lo, hi, LOCAL_HOST_TERMINATED]);
            }
            self.credits.link_down(l.handle);
        }
        for a in old.air.iter().filter(|a| a.stop != Some(Stop::Forget)) {
            let status = if let Some(Stop::Fail(status)) = a.stop { status } else { PAGE_TIMEOUT };
            io.guest(&ended(a, status));
        }
    }

    /// The adapter takes the inquiry mode of the host that inquires
    fn inquiry_mode(&mut self, io: &mut dyn Io, whose: usize) {
        let mode = self.classic.modes[whose];
        if self.classic.modes[MODE_ADAPTER] != mode {
            self.classic.modes[MODE_ADAPTER] = mode;
            self.queue(io, Origin::Internal, cmd(OP_WRITE_INQUIRY_MODE, &[mode]));
        }
    }

    // ---- when ------------------------------------------------------------

    /// Starts, stops and gives up what Windows wants on the air. Called
    /// after every command and event, and once a second
    pub(crate) fn classic_step(&mut self, io: &mut dyn Io) {
        let now = (self.clock)();
        self.on_air_step(io, now);
        if self.classic.air.is_empty() && self.classic.held.is_none() && self.classic.incoming.is_empty() {
            return;
        }
        self.incoming_step(io, now);
        let since = |t: Instant| now.saturating_duration_since(t);
        // What is at the adapter
        if let Some(i) = self.classic.sent() {
            let air = &self.classic.air[i];
            let running = air.sent.map_or(Duration::ZERO, since);
            if running >= air.limit() + OVERDUE {
                // The adapter never told of its end
                io.decided("windows operation given up");
                self.air_ended(io, i, PAGE_TIMEOUT, None);
            } else if air.op != OP_INQUIRY && air.stop.is_none() {
                if self.classic.held.is_some() && self.classic.page.is_some() && running >= SLICE {
                    self.stop(io, i, Stop::Again);
                } else if running >= PAGE_MAX {
                    self.stop(io, i, Stop::Fail(PAGE_TIMEOUT));
                }
            }
        }
        // This host's command that waited for it, or for a link's end
        if let Some((packet, until)) = self.classic.held.take() {
            let taken = address(&packet, 4).is_some_and(|a| {
                self.classic.link_to(a, Owner::Windows).is_some() || self.classic.incoming.waits_for(a)
            });
            if now >= until || (self.classic.sent().is_none() && !taken) {
                self.queue(io, Origin::Primary, packet);
            } else {
                self.classic.held = Some((packet, until));
            }
        }
        // What waits
        let mut i = 0;
        while i < self.classic.air.len() {
            let air = &self.classic.air[i];
            if air.sent.is_some() {
                i += 1;
                continue;
            }
            let joined = self.joined(air);
            if joined && since(air.asked) >= air.limit() || !joined && since(air.asked) >= WAIT_MAX {
                io.decided(if joined { "windows inquiry ended" } else { "windows operation waited too long" });
                self.air_ended(io, i, PAGE_TIMEOUT, None);
                continue;
            }
            if air.op == OP_CREATE_CONNECTION && self.classic.ours(air.addr) {
                self.stop(io, i, Stop::Fail(NOT_YOURS));
                continue;
            }
            if air.op == OP_CREATE_CONNECTION && self.classic.link_to(air.addr, Owner::Windows).is_some() {
                // The device connected by itself meanwhile
                self.stop(io, i, Stop::Fail(ALREADY_EXISTS));
                continue;
            }
            if self.may_start(air, now) {
                self.start(io, i, now);
            }
            i += 1;
        }
    }

    /// Windows' inquiry gets the results of this host's
    fn joined(&self, air: &Air) -> bool {
        air.op == OP_INQUIRY && self.classic.inquiry.is_some_and(|(lap, _)| lap == air.lap())
    }

    fn may_start(&self, air: &Air, now: Instant) -> bool {
        let c = &self.classic;
        // One at a time, this host's page and name request first, and none
        // while its stream starts
        if c.sent().is_some()
            || c.held.is_some()
            || c.page.is_some()
            || c.accept.is_some()
            || c.name.is_some()
            || !c.incoming.is_empty()
            || c.stream.starting(now)
            || now < air.not_before
        {
            return false;
        }
        air.op != OP_INQUIRY
            || (c.inquiry.is_none()
                && !(c.stream.running(now)
                    && c.inquired.is_some_and(|t| now.saturating_duration_since(t) < INQUIRY_EVERY)))
    }

    fn start(&mut self, io: &mut dyn Io, i: usize, now: Instant) {
        let beside_audio = self.classic.stream.running(now);
        let air = &mut self.classic.air[i];
        if air.op == OP_INQUIRY && beside_audio && air.params[3] > INQUIRY_BESIDE_AUDIO {
            air.params[3] = INQUIRY_BESIDE_AUDIO;
            io.decided("windows inquiry shortened");
        }
        (air.sent, air.stop) = (Some(now), None);
        let packet = cmd(air.op, &air.params);
        if air.op == OP_INQUIRY {
            self.inquiry_mode(io, MODE_WINDOWS);
        }
        self.queue(io, Origin::Air, packet);
    }

    // ---- from the adapter --------------------------------------------------

    /// The adapter's answer to a command of this host's, or to one of
    /// [`Broker::start`]
    pub(super) fn classic_answer(&mut self, io: &mut dyn Io, origin: Origin, op: u16, status: u8) {
        if origin == Origin::Primary {
            let c = &mut self.classic;
            match op {
                OP_CREATE_CONNECTION if status != 0 => c.page = None,
                OP_ACCEPT_CONNECTION if status != 0 => c.accept = None,
                OP_REMOTE_NAME if status != 0 => c.name = None,
                OP_INQUIRY if status != 0 => c.inquiry = None,
                OP_INQUIRY => {
                    if let Some((_, started)) = &mut c.inquiry {
                        *started = true;
                    }
                }
                OP_INQUIRY_CANCEL if status == 0 => c.inquiry = None,
                _ => {}
            }
        } else if origin == Origin::Air
            && status != 0
            && let Some(i) = self.classic.sent().filter(|&i| self.classic.air[i].op == op)
        {
            tracing::info!(target: "shared_radio", "Windows operation {op:04x} refused with 0x{status:02x}");
            let air = &mut self.classic.air[i];
            if air.stop.is_none() && matches!(status, DISALLOWED | CONTROLLER_BUSY) {
                // Busy with something else, this host's inquiry for example
                (air.sent, air.not_before) = (None, (self.clock)() + RETRY);
            } else {
                self.air_ended(io, i, status, None);
            }
        }
    }

    /// Windows' operation `i` ended at the adapter with `status`, or it will
    /// not start any more: Windows hears so, by the adapter's `event` or one
    /// made for it. One that gave way waits again
    fn air_ended(&mut self, io: &mut dyn Io, i: usize, status: u8, event: Option<&[u8]>) {
        let air = &mut self.classic.air[i];
        let stop = air.stop.filter(|_| status != 0);
        if stop == Some(Stop::Again) {
            (air.sent, air.stop, air.gave_way) = (None, None, true);
            return;
        }
        let air = self.classic.air.remove(i);
        if air.op == OP_INQUIRY && air.sent.is_some() {
            self.classic.inquired = Some((self.clock)());
        }
        match (stop, event) {
            (Some(Stop::Forget), _) => {}
            (Some(Stop::Fail(status)), _) => io.guest(&ended(&air, status)),
            (_, Some(event)) => io.guest(event),
            (_, None) => io.guest(&ended(&air, status)),
        }
    }

    /// An event about classic connections: true when it was not this host's
    pub(super) fn classic_event(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        let ev = packet[1];
        if let Some(taken) = self.voice_event(io, packet) {
            return taken;
        }
        match ev {
            0x01 => return self.inquiry_complete(io, packet),
            0x02 | 0x22 | 0x2F => {
                let sent = self.classic.sent().is_some_and(|i| self.classic.air[i].op == OP_INQUIRY);
                if sent {
                    io.guest(packet);
                } else if self.classic.air.iter().any(|a| self.joined(a)) {
                    io.guest(&result_for(self.classic.modes[MODE_WINDOWS], packet));
                }
                return sent;
            }
            0x03 if packet.len() >= 14 => return self.connection_complete(io, packet),
            0x07 if packet.len() >= 10 => {
                let addr = address(packet, 4).unwrap_or_default();
                let at = self.classic.sent();
                if let Some(i) =
                    at.filter(|&i| self.classic.air[i].op == OP_REMOTE_NAME && self.classic.air[i].addr == addr)
                {
                    self.air_ended(io, i, packet[3], Some(packet));
                    return true;
                }
                if self.classic.name == Some(addr) {
                    self.classic.name = None;
                }
                return false;
            }
            _ => {}
        }
        // By address
        let at = match ev {
            0x04 | 0x16..=0x18 | 0x20 | 0x31..=0x35 | 0x3B..=0x3D => 3,
            0x12 | 0x36 => 4,
            _ => return self.classic_link_event(io, packet),
        };
        let Some(addr) = address(packet, at) else { return false };
        if ev == 0x04 {
            if packet.get(12) == Some(&1) {
                return self.connection_request(io, packet, addr);
            }
            return self.voice_request(io, packet, addr);
        }
        let asked_name = |a: &Air| a.op == OP_REMOTE_NAME && a.addr == addr && a.sent.is_some();
        if self.classic.windows_device(addr) || (ev == 0x3D && self.classic.air.iter().any(asked_name)) {
            if ev == LINK_KEY_NOTIFICATION {
                self.windows_paired(io, addr);
            }
            let mut p = packet.to_vec();
            // Windows' controller has no Secure Connections unless Windows
            // turned them on: the key's type as without them
            if ev == LINK_KEY_NOTIFICATION
                && !self.classic.secure
                && let Some(kind @ (7 | 8)) = p.get_mut(25)
            {
                *kind -= 3;
            }
            io.guest(&p);
            return true;
        }
        if ev == LINK_KEY_NOTIFICATION {
            // The key replaced the one Windows had
            self.windows_forgot(io, addr);
        }
        self.classic.links.iter().any(|l| l.addr == addr && l.owner == Owner::Nobody)
    }

    /// An event with a handle: true when the link is not this host's
    fn classic_link_event(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        // Most have their status first
        let at = match packet[1] {
            0x05 | 0x06 | 0x08 | 0x0B | 0x0C | 0x0D | 0x14 | 0x1C | 0x1D | 0x21 | 0x23 | 0x2E | 0x30 | 0x59 => 4,
            0x11 | 0x1B | 0x1E | 0x38 | 0x39 | 0x57 => 3,
            _ => return false,
        };
        if packet.len() < at + 2 {
            return false;
        }
        let handle = u16_at(packet, at) & 0x0FFF;
        let Some(owner) = self.classic.owner(handle) else { return false };
        let ended = packet[1] == 0x05 && packet[3] == 0;
        if ended {
            if let Some(addr) = self.classic.address_of(handle) {
                self.voice_link_lost(addr);
            }
            self.classic.links.retain(|l| l.handle != handle);
        }
        if owner == Owner::BlueCaster {
            if ended && !self.classic.links.iter().any(|l| l.owner == Owner::BlueCaster) {
                self.classic.stream = Stream::default();
            }
            return false;
        }
        if owner == Owner::Windows {
            if matches!(packet[1], 0x08 | 0x59) && packet.len() >= 7 {
                // Encryption Change v2 as v1; AES-CCM (2) only for a host
                // that turned Secure Connections on
                let on = if self.classic.secure { packet[6] } else { packet[6].min(1) };
                io.guest(&[EVENT, 0x08, 4, packet[3], packet[4], packet[5], on]);
            } else {
                io.guest(packet);
            }
        }
        if ended {
            self.credits.link_down(handle);
            self.send_guest_data(io);
            if owner == Owner::Windows {
                tracing::info!(
                    target: "shared_radio",
                    "Windows classic connection ended, reason 0x{:02x}",
                    packet.get(6).copied().unwrap_or(0)
                );
                io.links_changed(self.any_link());
            }
        }
        true
    }

    fn connection_complete(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        let (status, handle) = (packet[3], u16_at(packet, 4) & 0x0FFF);
        let addr = address(packet, 6).unwrap_or_default();
        if packet[12] != 1 {
            return false;
        }
        // The end of a request, of a connection the device started
        match self.request_complete(addr) {
            Some((Owner::BlueCaster, Some(turned_away))) => {
                io.primary(&failed(addr, turned_away));
                return true;
            }
            Some((Owner::Windows, turned_away)) if status != 0 => {
                tracing::info!(target: "shared_radio", "a classic device's connection failed with 0x{status:02x}");
                io.guest(&failed(addr, turned_away.unwrap_or(status)));
                return true;
            }
            Some((owner @ (Owner::Windows | Owner::Nobody), _)) => {
                if status == 0 {
                    self.windows_link_up(io, packet, handle, addr, owner);
                }
                return true;
            }
            Some((Owner::BlueCaster, None)) | None => {}
        }
        let at = self.classic.sent();
        let Some(i) =
            at.filter(|&i| self.classic.air[i].op == OP_CREATE_CONNECTION && self.classic.air[i].addr == addr)
        else {
            let c = &mut self.classic;
            for pending in [&mut c.page, &mut c.accept] {
                if *pending == Some(addr) {
                    *pending = None;
                }
            }
            if status == 0 {
                c.links.push(Link { handle, addr, owner: Owner::BlueCaster });
                c.stream = Stream { setup_until: Some((self.clock)() + SETUP), ..Stream::default() };
            }
            return false;
        };
        if status != 0 {
            tracing::info!(target: "shared_radio", "Windows classic connection failed with status 0x{status:02x}");
            self.air_ended(io, i, status, Some(packet));
            return true;
        }
        // Connected, even when a cancel is on its way
        let air = self.classic.air.remove(i);
        let owner = if air.stop == Some(Stop::Forget) { Owner::Nobody } else { Owner::Windows };
        self.windows_link_up(io, packet, handle, addr, owner);
        true
    }

    /// A link of Windows' is up; Nobody's: Windows left while it was made
    fn windows_link_up(&mut self, io: &mut dyn Io, packet: &[u8], handle: u16, addr: Address, owner: Owner) {
        self.classic.links.push(Link { handle, addr, owner });
        if owner == Owner::Nobody {
            self.end_link(io, handle);
            return;
        }
        tracing::info!(target: "shared_radio", "Windows classic connection established");
        io.guest(packet);
        io.links_changed(true);
        // This host paged the device meanwhile: it is this host's
        if self.classic.page == Some(addr) {
            self.end_link(io, handle);
        }
    }

    fn inquiry_complete(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        if let Some(i) = self.classic.sent().filter(|&i| self.classic.air[i].op == OP_INQUIRY) {
            self.air_ended(io, i, 0, Some(packet));
            return true;
        }
        // Windows' ended just before its cancel, and this host's has not
        // started yet
        if matches!(self.classic.inquiry, Some((_, false))) {
            return true;
        }
        if let Some(i) = self.classic.air.iter().position(|a| self.joined(a)) {
            self.air_ended(io, i, 0, Some(packet));
        }
        self.classic.inquiry = None;
        false
    }
}

#[cfg(test)]
mod tests;
