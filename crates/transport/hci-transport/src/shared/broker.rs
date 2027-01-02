//! One physical controller shared by this host (classic audio) and Windows
//! (through its virtual controller).
//!
//! The virtual controller answers Windows' initialization itself; the
//! broker gets the rest of Windows' commands and data. Windows connects to
//! the selected LE peripherals (or to all, [`nearby`]), and to any classic device that is not this
//! host's ([`classic`]), at most [`MAX_LINKS`] at a time. A classic device
//! that connects by itself goes to its owner ([`incoming`]). What both hosts
//! set of the adapter's own presence is merged ([`on_air`]). Physical ACL
//! handles never overlap because one controller allocates them; every event
//! and data packet is routed to this host or to Windows by its handle, or by
//! its address while there is no handle. Commands to the controller go one
//! at a time, whoever sent them. Its data buffers are split ([`credits`]).
//! One host at a time has voice links ([`voice`]).
//!
//! Packets are H4: the packet type first.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::{HostDevices, SharedPeerLink};
use classic::{ADDRESS_COMMANDS, Classic, Owner, address_answer};
use credits::Credits;
use identities::{Identities, LeAddress};
use le::{Attempt, Create};
use nearby::Nearby;
use on_air::OnAir;
use voice::Voice;
pub(crate) use voice::Way;

mod classic;
mod credits;
mod identities;
mod incoming;
mod le;
mod nearby;
mod on_air;
mod voice;

/// Windows' links at a time, LE and classic: each takes airtime from audio
pub(crate) const MAX_LINKS: usize = 3;
/// The RSSI of each Windows link is read this often
const RSSI_EVERY: Duration = Duration::from_secs(2);
/// "Unspecified Error": the adapter never carried out Windows' command
const UNSPECIFIED: u8 = 0x1F;
/// The adapter answers a command within milliseconds. One it leaves
/// unanswered must not hold up what waits behind it for longer than this
const ANSWER_MAX: Duration = Duration::from_secs(3);
/// This host gave up its command and sends the next one: KikuLink's own
/// stack does so after 1.5 s, for a command nothing depends on
const HOST_GAVE_UP: Duration = Duration::from_millis(1400);
/// Commands waiting for the controller at most
const QUEUE_MAX: usize = 128;

const CMD: u8 = 1;
const ACL: u8 = 2;
const SCO: u8 = 3;
const EVENT: u8 = 4;

const OP_DISCONNECT: u16 = 0x0406;
const OP_CREATE_CONNECTION: u16 = 0x0405;
const OP_RESET: u16 = 0x0C03;
const OP_READ_BUFFER_SIZE: u16 = 0x1005;
const OP_LE_READ_BUFFER_SIZE: u16 = 0x2002;
const OP_LE_READ_BUFFER_SIZE_V2: u16 = 0x2060;
const OP_READ_BD_ADDR: u16 = 0x1009;
const OP_READ_RSSI: u16 = 0x1405;
const OP_LE_SET_EVENT_MASK: u16 = 0x2001;
const OP_LE_SET_RANDOM_ADDRESS: u16 = 0x2005;
const OP_LE_SCAN_ENABLE: u16 = 0x200C;
const OP_LE_CREATE: u16 = 0x200D;
const OP_LE_CREATE_CANCEL: u16 = 0x200E;
const OP_LE_CLEAR_ACCEPT: u16 = 0x2010;
const OP_LE_ADD_ACCEPT: u16 = 0x2011;
const OP_LE_REMOVE_ACCEPT: u16 = 0x2012;
const OP_LE_EXT_SCAN_ENABLE: u16 = 0x2042;
const OP_LE_EXT_CREATE: u16 = 0x2043;

/// Commands whose first argument is a connection handle: this host's are
/// refused on Windows' links, Windows' are let through only on them
pub(crate) const LINK_COMMANDS: [u16; 32] = [
    0x0406, 0x040F, 0x0411, 0x0413, 0x041B, 0x041C, 0x041D, 0x041F, 0x0803, 0x0804, 0x0807, 0x0809, 0x080C, 0x080D,
    0x0C27, 0x0C28, 0x0C2D, 0x0C36, 0x0C37, 0x1403, 0x1405, 0x1408, 0x2013, 0x2016, 0x2019, 0x201A, 0x201B, 0x2020,
    0x2021, 0x2022, 0x2030, 0x2032,
];
/// Of those, the ones answered with Command Status
const ASYNC_COMMANDS: [u16; 15] = [
    0x0406, 0x040F, 0x0411, 0x0413, 0x041B, 0x041C, 0x041D, 0x041F, 0x0803, 0x0804, 0x0807, 0x2013, 0x2016, 0x2019,
    0x2032,
];

/// The other commands that go to the adapter for Windows and are answered
/// with Command Status: Inquiry, Create Connection, Accept and Reject
/// Connection Request, Remote Name Request, Setup, Accept and Reject
/// Synchronous Connection, Switch Role
const ANSWERED_BY_STATUS: [u16; 9] = [0x0401, 0x0405, 0x0409, 0x040A, 0x0419, 0x0428, 0x0429, 0x042A, 0x080B];

/// The LE events of Windows' links this host's stack may leave off: Read
/// Remote Features Complete, Data Length Change, PHY Update Complete
const WINDOWS_LE_EVENTS: u64 = 1 << 3 | 1 << 6 | 1 << 11;

/// What a command is about: its first arguments, a handle or an address
fn about(packet: &[u8]) -> [u8; 6] {
    let mut about = [0; 6];
    for (a, p) in about.iter_mut().zip(packet.iter().skip(4)) {
        *a = *p;
    }
    about
}

fn is_create(op: u16) -> bool {
    op == OP_LE_CREATE || op == OP_LE_EXT_CREATE
}

/// Whose device it is matters for this packet: a scan or connection of
/// Windows', or a device's own connection
pub(crate) fn asks_for_owner(packet: &[u8]) -> bool {
    match packet.first() {
        Some(&CMD) => {
            let op = u16_at(packet, 1);
            matches!(op, OP_CREATE_CONNECTION | OP_LE_ADD_ACCEPT | OP_LE_SCAN_ENABLE | OP_LE_EXT_SCAN_ENABLE)
                || is_create(op)
        }
        Some(&EVENT) => packet.get(1) == Some(&0x04),
        _ => false,
    }
}

/// Little-endian u16 at `pos`, 0 past the end
pub(crate) fn u16_at(p: &[u8], pos: usize) -> u16 {
    match p.get(pos..pos + 2) {
        Some(b) => u16::from_le_bytes([b[0], b[1]]),
        None => 0,
    }
}

pub(crate) fn complete(op: u16, status: u8) -> Vec<u8> {
    let [lo, hi] = op.to_le_bytes();
    vec![EVENT, 0x0E, 4, 1, lo, hi, status]
}

/// Command Complete with these return parameters
pub(crate) fn complete_with(op: u16, ret: &[u8]) -> Vec<u8> {
    let [lo, hi] = op.to_le_bytes();
    let mut p = vec![EVENT, 0x0E, (3 + ret.len()) as u8, 1, lo, hi];
    p.extend_from_slice(ret);
    p
}

/// The answer to a command that failed with `status`, in the format of its
/// success: with the handle or address it is about (the command's first
/// arguments, `about`), the rest zero. Windows drops a shorter answer and
/// logs "expected an HCI event with a certain size" (BTHUSB event 5, #983)
fn failure(op: u16, status: u8, about: &[u8]) -> Vec<u8> {
    if ADDRESS_COMMANDS.contains(&op) {
        return address_answer(op, status, about.try_into().unwrap_or_default());
    }
    if is_create(op) || ANSWERED_BY_STATUS.contains(&op) || ASYNC_COMMANDS.contains(&op) {
        return status_event(op, status);
    }
    if !LINK_COMMANDS.contains(&op) {
        return complete(op, status);
    }
    // What follows the handle
    let more = match op {
        // Role, transmit power, link quality, RSSI, encryption key size
        0x0809 | 0x0C2D | 0x1403 | 0x1405 | 0x1408 => 1,
        // Link policy, both timeouts, the PHYs
        0x080C | 0x0C27 | 0x0C36 | 0x2030 => 2,
        _ => 0,
    };
    let [lo, hi] = u16_at(about, 0).to_le_bytes();
    complete_with(op, &[status, lo, hi, 0, 0][..3 + more])
}

pub(crate) fn status_event(op: u16, status: u8) -> Vec<u8> {
    let [lo, hi] = op.to_le_bytes();
    vec![EVENT, 0x0F, 4, status, 1, lo, hi]
}

pub(crate) fn cmd(op: u16, params: &[u8]) -> Vec<u8> {
    let [lo, hi] = op.to_le_bytes();
    let mut p = vec![CMD, lo, hi, params.len() as u8];
    p.extend_from_slice(params);
    p
}

/// Number Of Completed Packets of these (handle, count)
pub(crate) fn completed(items: &[(u16, u16)]) -> Vec<u8> {
    let mut p = vec![EVENT, 0x13, (1 + items.len() * 4) as u8, items.len() as u8];
    for (h, n) in items {
        p.extend_from_slice(&h.to_le_bytes());
        p.extend_from_slice(&n.to_le_bytes());
    }
    p
}

/// "AA:BB:CC:DD:EE:FF" as HCI carries it (little endian)
pub(crate) fn address_bytes(text: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    let mut raw = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        if part.len() != 2 {
            return None;
        }
        raw[5 - i] = u8::from_str_radix(part, 16).ok()?;
    }
    Some(raw)
}

pub(crate) fn address_text(raw: &[u8; 6]) -> String {
    raw.iter().rev().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The addresses of a list, less what is none
fn addresses(list: &[String]) -> Vec<[u8; 6]> {
    list.iter().filter_map(|d| address_bytes(d)).collect()
}

/// Where the broker's packets go
pub(crate) trait Io {
    /// To the controller
    fn physical(&mut self, packet: &[u8]);
    /// To this host (BTstack)
    fn primary(&mut self, packet: &[u8]);
    /// To Windows (the virtual controller's host side)
    fn guest(&mut self, packet: &[u8]);
    /// An advertising report of a selected peripheral, in BTstack's
    /// discovery format (0xDA legacy / 0xDB extended), for Windows' scan
    fn advertisement(&mut self, _event: &[u8]) {}
    /// The controller's public address (Windows' controller has it too)
    fn bd_addr(&mut self, _addr: [u8; 6]) {}
    /// A Windows link came up (true), or the last one ended (false)
    fn links_changed(&mut self, _any: bool) {}
    /// The classic devices Windows is paired with changed
    fn windows_devices(&mut self, _addresses: Vec<String>) {}
    /// What the broker decided by itself, for the trace: never an address
    fn decided(&mut self, _what: &'static str) {}
}

/// A selected peripheral: what the radio saw of it, and its link to Windows
#[derive(Debug, Clone)]
pub(crate) struct Peer {
    /// On the user's list; else one Windows chose itself ([`nearby`])
    pub listed: bool,
    /// The address it was selected by
    pub raw: [u8; 6],
    /// The address it was heard from last (`raw` until then): another one
    /// each time for a device that changes it
    pub on_air: [u8; 6],
    /// Its identity address, once Windows has its key ([`identities`])
    pub identity: Option<[u8; 6]>,
    /// Of `on_air`: 0 public, 1 random; None: not heard yet
    pub address_type: Option<u8>,
    /// When it advertised last, and how strong
    pub seen: Option<Instant>,
    pub adv_rssi: Option<i8>,
    pub handle: Option<u16>,
    pub since: Option<Instant>,
    pub rssi: Option<i8>,
    /// Connection parameters: 1.25 ms units, events, 10 ms units
    pub interval: Option<u16>,
    pub latency: Option<u16>,
    pub timeout: Option<u16>,
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    rssi_asked: Option<Instant>,
}

impl Peer {
    fn new(raw: [u8; 6]) -> Self {
        Peer {
            listed: true,
            raw,
            on_air: raw,
            identity: None,
            address_type: None,
            seen: None,
            adv_rssi: None,
            handle: None,
            since: None,
            rssi: None,
            interval: None,
            latency: None,
            timeout: None,
            tx_packets: 0,
            rx_packets: 0,
            tx_bytes: 0,
            rx_bytes: 0,
            rssi_asked: None,
        }
    }

    fn has(&self, address: &[u8]) -> bool {
        self.raw == address || self.on_air == address || self.identity.is_some_and(|i| i == address)
    }

    fn link_down(&mut self) {
        self.handle = None;
        self.since = None;
        self.rssi = None;
        self.interval = None;
        self.latency = None;
        self.timeout = None;
    }
}

/// Who sent a command to the controller: its answer goes back there
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Primary,
    Guest,
    /// Windows, which has left or reset its controller since: it hears no
    /// answer
    Gone,
    /// The broker's own (scan pause, RSSI, cancel); answers are dropped
    Internal,
    /// An LE connection of Windows' that waited for its device: Windows had
    /// its Command Status then
    Waited,
    /// A classic operation Windows waits for: it had its Command Status
    /// when the broker took it
    Air,
}

pub(crate) type Clock = Box<dyn Fn() -> Instant + Send>;

pub(crate) struct Broker {
    pub peers: Vec<Peer>,
    /// LE links being ended because Windows left or reset its controller,
    /// and their peers: nobody hears of them any more
    leaving: Vec<(u16, usize)>,
    clock: Clock,
    cmdq: VecDeque<(Origin, Vec<u8>)>,
    inflight: Option<(Origin, u16)>,
    /// The handle or address it is about ([`failure`])
    inflight_about: [u8; 6],
    /// When the last command went to the controller
    sent: Instant,
    /// Windows' LE connection command was given up
    unanswered_create: bool,
    /// Commands given up, whose answers may still come
    given_up: Vec<(Origin, u16)>,
    /// Commands the controller takes now
    slots: u8,
    /// Windows' LE connection, and the adapter's attempt at it ([`le`])
    create: Option<Create>,
    attempt: Option<Attempt>,
    pub bd_addr: Option<[u8; 6]>,
    random_address: Option<Vec<u8>>,
    pub audio_ready: bool,
    pub scan_enable: Option<Vec<u8>>,
    resume_scan: Option<Vec<u8>>,
    /// Windows' create opcode, until the controller's Command Status
    create_alias: Option<u16>,
    guest_le_mask: u64,
    accept_list: HashSet<[u8; 6]>,
    identities: Identities,
    nearby: Nearby,
    classic: Classic,
    credits: Credits,
    on_air: OnAir,
    voice: Voice,
}

impl Broker {
    pub(crate) fn new(peers: &[String], clock: Clock) -> Self {
        let mut list: Vec<Peer> = Vec::new();
        for text in peers {
            match address_bytes(text) {
                Some(raw) if !list.iter().any(|p| p.raw == raw) => list.push(Peer::new(raw)),
                Some(_) => {}
                None => tracing::warn!(target: "shared_radio", "not a peripheral address: {text:?}"),
            }
        }
        Broker {
            peers: list,
            leaving: Vec::new(),
            sent: clock(),
            given_up: Vec::new(),
            unanswered_create: false,
            clock,
            cmdq: VecDeque::new(),
            inflight: None,
            inflight_about: [0; 6],
            slots: 1,
            create: None,
            attempt: None,
            bd_addr: None,
            random_address: None,
            audio_ready: false,
            scan_enable: None,
            resume_scan: None,
            create_alias: None,
            guest_le_mask: 0,
            accept_list: HashSet::new(),
            identities: Identities::default(),
            nearby: Nearby::default(),
            classic: Classic::default(),
            credits: Credits::default(),
            on_air: OnAir::default(),
            voice: Voice::default(),
        }
    }

    // ---- the Windows links -------------------------------------------

    /// This host's devices: Windows cannot connect to the audio ones, and
    /// the paired ones' own connections are this host's
    pub(crate) fn set_host_devices(&mut self, devices: &HostDevices) {
        self.classic.set_devices(&devices.audio);
        self.classic.incoming.set_paired(addresses(&devices.paired));
    }

    /// The classic devices Windows paired with before
    pub(crate) fn set_windows_devices(&mut self, devices: &[String]) {
        self.classic.incoming.set_windows(addresses(devices));
    }

    /// The peer whose Windows LE link `handle` is
    fn link(&self, handle: u16) -> Option<usize> {
        let handle = handle & 0x0FFF;
        self.peers.iter().position(|p| p.handle == Some(handle))
    }

    fn links(&self) -> usize {
        self.peers.iter().filter(|p| p.handle.is_some()).count() + self.leaving.len() + self.classic.links()
    }

    fn is_leaving(&self, handle: u16) -> bool {
        self.leaving.iter().any(|&(h, _)| h == handle & 0x0FFF)
    }

    /// The link to this peer is being ended
    fn peer_leaves(&self, peer: usize) -> bool {
        self.leaving.iter().any(|&(_, p)| p == peer)
    }

    /// Of [`MAX_LINKS`]: Windows' links, and the classic ones being made
    fn taken(&self) -> usize {
        self.links() + self.classic.pages() + self.classic.incoming.of_windows()
    }

    /// The data link is Windows'
    fn of_windows(&self, handle: u16) -> bool {
        self.link(handle).is_some() || self.classic.owner(handle) == Some(Owner::Windows)
    }

    /// The link is not this host's: Windows', or being ended after Windows
    /// left
    fn not_ours(&self, handle: u16) -> bool {
        let owner = self.classic.owner(handle).or_else(|| self.voice.owner(handle));
        self.link(handle).is_some() || self.is_leaving(handle) || matches!(owner, Some(Owner::Windows | Owner::Nobody))
    }

    pub(crate) fn any_link(&self) -> bool {
        self.links() > 0
    }

    fn queue(&mut self, io: &mut dyn Io, origin: Origin, packet: Vec<u8>) {
        if self.cmdq.len() >= QUEUE_MAX {
            tracing::warn!(target: "shared_radio", "command queue full: 0x{:04X} dropped", u16_at(&packet, 1));
            return;
        }
        self.cmdq.push_back((origin, packet));
        self.pump(io);
    }

    fn pump(&mut self, io: &mut dyn Io) {
        if self.inflight.is_some() || self.slots == 0 {
            return;
        }
        let Some((origin, packet)) = self.cmdq.pop_front() else { return };
        self.inflight = Some((origin, u16_at(&packet, 1)));
        self.inflight_about = about(&packet);
        self.sent = (self.clock)();
        self.slots -= 1;
        io.physical(&packet);
    }

    /// The commands of both hosts wait for one the adapter does not answer:
    /// they go on without its answer. `next`: this host sends a command now
    fn give_up_unanswered(&mut self, io: &mut dyn Io, next: bool) {
        let waited = (self.clock)().saturating_duration_since(self.sent);
        let Some((origin, op)) = self.inflight else {
            // It said that it takes no command, and not that it does again
            if self.slots == 0 && !self.cmdq.is_empty() && waited >= ANSWER_MAX {
                self.slots = 1;
                self.pump(io);
            }
            return;
        };
        let host = origin == Origin::Primary;
        let over = if host && next {
            waited >= HOST_GAVE_UP
        } else {
            // This host may load firmware until the adapter is ready
            waited >= ANSWER_MAX && (!host || self.audio_ready)
        };
        // A host repeats its reset itself
        if !over || op == OP_RESET {
            return;
        }
        tracing::warn!(target: "shared_radio", "the adapter left command {op:04x} unanswered");
        io.decided("command given up: no answer");
        self.given_up.retain(|g| g.1 != op);
        self.given_up.push((origin, op));
        self.slots = self.slots.max(1);
        if host {
            // It has a timeout of its own
            self.inflight = None;
            self.pump(io);
        } else {
            let answer = failure(op, UNSPECIFIED, &self.inflight_about);
            let attempt = self.attempt.filter(|_| is_create(op));
            if attempt.is_some() {
                // It may have started all the same: the cancel tells
                self.queue(io, Origin::Internal, cmd(OP_LE_CREATE_CANCEL, &[]));
            }
            self.answered(io, origin, &answer);
            if let Some(mut a) = attempt {
                a.abandoned = true;
                self.attempt = Some(a);
                self.unanswered_create = true;
            }
        }
    }

    /// The late answer of a command given up: true when nobody waits for it
    fn late_answer(&mut self, op: u16) -> bool {
        let Some(i) = self.given_up.iter().position(|g| g.1 == op) else { return false };
        self.given_up.remove(i).0 != Origin::Primary
    }

    /// This host resets the adapter: what waits for it is void, and Windows
    /// hears so. Returns whether the reset repeats one that has no answer yet
    fn void_commands(&mut self, io: &mut dyn Io) -> bool {
        let is_reset = |origin: Origin, op: u16| origin == Origin::Primary && op == OP_RESET;
        self.unanswered_create = false;
        let mut repeated = self.inflight.is_some_and(|(origin, op)| is_reset(origin, op));
        for (h, _) in self.leaving.drain(..) {
            self.credits.link_down(h);
        }
        for (origin, packet) in std::mem::take(&mut self.cmdq) {
            let op = u16_at(&packet, 1);
            repeated |= is_reset(origin, op);
            if origin == Origin::Guest {
                self.refuse_unsent(io, op, about(&packet));
            }
        }
        if !repeated {
            self.given_up.clear();
        }
        repeated
    }

    /// Windows' command never goes to the adapter
    fn refuse_unsent(&mut self, io: &mut dyn Io, op: u16, about: [u8; 6]) {
        if is_create(op) {
            // Its Command Status has the opcode Windows sent. No completion
            // follows a refusal
            let alias = self.create_alias.take().unwrap_or(op);
            (self.create, self.attempt) = (None, None);
            io.guest(&status_event(alias, UNSPECIFIED));
        } else {
            io.guest(&failure(op, UNSPECIFIED, &about));
        }
    }

    /// This host got no answer to its HCI Reset and sends it again, as a host
    /// does to an adapter that was not ready for the first one. It goes to
    /// the adapter at once: in the queue it would wait for the answer that
    /// does not come. An adapter that was only slow answers each of them.
    /// This host gets the first answer only: a late one can stop BTstack's
    /// start-up for good.
    fn repeat_reset(&mut self, io: &mut dyn Io, packet: &[u8]) {
        tracing::info!(target: "shared_radio", "no answer to HCI Reset: sent again");
        io.decided("reset repeated");
        match self.inflight {
            // The first one waited behind this command, whose answer is lost
            Some((Origin::Guest, op)) => self.refuse_unsent(io, op, self.inflight_about),
            // Its answer, if it still comes, is one too many
            Some((Origin::Primary, OP_RESET)) => self.given_up.push((Origin::Internal, OP_RESET)),
            _ => {}
        }
        self.inflight = Some((Origin::Primary, OP_RESET));
        self.sent = (self.clock)();
        self.slots = 0;
        io.physical(packet);
    }

    /// A packet of this host's. True: it went to the controller as it is
    /// (data: classic audio)
    pub(crate) fn primary_packet(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        match packet.first() {
            Some(&CMD) => {
                self.give_up_unanswered(io, true);
                let op = u16_at(packet, 1);
                if LINK_COMMANDS.contains(&op) && self.not_ours(u16_at(packet, 4)) {
                    io.primary(&failure(op, 0x02, &packet[4..]));
                    return false;
                }
                let Some(for_voice) = self.voice_primary(io, op, packet) else { return false };
                let packet = &for_voice[..];
                if op == OP_LE_SCAN_ENABLE || op == OP_LE_EXT_SCAN_ENABLE {
                    self.scan_enable = Some(packet.to_vec());
                    if self.resume_scan.is_some() {
                        // Paused for Windows' connection: what goes on after it
                        self.resume_scan = self.scan_enable.clone();
                    }
                }
                if op == OP_RESET {
                    let had_links = self.any_link();
                    let repeated = self.void_commands(io);
                    self.audio_ready = false;
                    for i in 0..self.peers.len() {
                        if let Some(h) = self.peers[i].handle {
                            let [lo, hi] = h.to_le_bytes();
                            io.guest(&[EVENT, 0x05, 4, 0, lo, hi, 0x16]);
                            self.peers[i].link_down();
                            self.credits.link_down(h);
                        }
                    }
                    self.voice_reset(io);
                    self.classic_reset(io);
                    self.on_air.reset();
                    if had_links {
                        io.links_changed(false);
                    }
                    self.resume_scan = None;
                    if self.create.is_some() {
                        self.connection_failed(io, 0x02);
                    }
                    self.attempt = None;
                    if repeated {
                        self.repeat_reset(io, packet);
                    } else {
                        self.queue(io, Origin::Primary, packet.to_vec());
                    }
                    return false;
                }
                if packet.len() < 4 {
                    self.queue(io, Origin::Primary, packet.to_vec());
                } else if let Some(packet) = self.on_air.host_writes(op, &packet[4..]) {
                    self.queue(io, Origin::Primary, packet);
                } else if op == OP_LE_SET_EVENT_MASK && packet.len() == 12 {
                    // Both hosts' events, as Set Event Mask
                    let mut packet = packet.to_vec();
                    for (b, more) in packet[4..].iter_mut().zip(WINDOWS_LE_EVENTS.to_le_bytes()) {
                        *b |= more;
                    }
                    self.queue(io, Origin::Primary, packet);
                } else if let Some(packet) = self.classic_primary(io, op, packet) {
                    self.queue(io, Origin::Primary, packet);
                }
                self.classic_step(io);
                false
            }
            Some(2 | 3 | 5) => {
                if self.not_ours(u16_at(packet, 1)) {
                    return false;
                }
                io.physical(packet);
                if packet[0] == ACL {
                    self.classic.audio((self.clock)(), packet.len());
                }
                true
            }
            _ => false,
        }
    }

    /// A packet of Windows'. True: the broker took it; false: the virtual
    /// controller answers it
    pub(crate) fn guest_packet(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        if packet.first() == Some(&ACL) {
            let handle = u16_at(packet, 1) & 0x0FFF;
            let peer = self.link(handle);
            if let Some(i) = peer {
                let p = &mut self.peers[i];
                p.tx_packets += 1;
                p.tx_bytes += packet.len().saturating_sub(5) as u64;
            }
            if self.of_windows(handle) {
                self.credits.push(peer.is_some(), handle, packet);
                self.send_guest_data(io);
            }
            return true;
        }
        if packet.first() == Some(&SCO) {
            return self.windows_voice_data(io, packet);
        }
        if packet.first() != Some(&CMD) || packet.len() < 4 {
            return false;
        }
        let op = u16_at(packet, 1);
        let p = &packet[4..];
        // Answered by the virtual controller; the adapter gets both hosts'
        self.on_air.windows_writes(op, p);
        match op {
            OP_RESET => {
                self.guest_closed(io);
                // As a controller after a reset: Windows sets these again
                self.accept_list.clear();
                self.random_address = None;
                self.guest_le_mask = 0;
                self.identities.reset();
                self.nearby.scan(false);
                return false;
            }
            OP_LE_SET_RANDOM_ADDRESS => {
                self.random_address = Some(p.to_vec());
                return false;
            }
            OP_LE_SET_EVENT_MASK => {
                let mut b = [0u8; 8];
                let n = p.len().min(8);
                b[..n].copy_from_slice(&p[..n]);
                self.guest_le_mask = u64::from_le_bytes(b);
            }
            OP_LE_SCAN_ENABLE | OP_LE_EXT_SCAN_ENABLE => self.nearby.scan(p.first() == Some(&1)),
            OP_LE_CLEAR_ACCEPT => self.accept_list.clear(),
            OP_LE_ADD_ACCEPT | OP_LE_REMOVE_ACCEPT if p.len() == 7 => {
                let mut raw = [0u8; 6];
                raw.copy_from_slice(&p[1..7]);
                if op == OP_LE_ADD_ACCEPT {
                    self.accept_list.insert(raw);
                    if self.nearby.all && self.peer(&raw).is_none() && !self.hidden(raw) {
                        self.adopt(LeAddress { kind: p[0] & 1, addr: raw });
                    }
                } else {
                    self.accept_list.remove(&raw);
                }
            }
            _ => {}
        }
        if is_create(op) {
            self.guest_create(io, op, p);
            return true;
        }
        if op == OP_LE_CREATE_CANCEL && self.guest_cancels(io, packet) {
            return true;
        }
        if let Some(answer) = self.identities.command(op, p) {
            self.learn_identities();
            io.guest(&complete_with(op, &answer));
            return true;
        }
        if self.voice_command(io, op, packet) {
            return true;
        }
        if LINK_COMMANDS.contains(&op) {
            tracing::debug!(target: "shared_radio", "Windows link command {op:04x}");
            if p.len() < 2 || !self.of_windows(u16_at(p, 0)) {
                io.guest(&failure(op, 0x02, p));
            } else {
                self.queue(io, Origin::Guest, packet.to_vec());
            }
            return true;
        }
        let taken = self.classic_command(io, op, packet);
        self.classic_step(io);
        taken
    }

    /// Windows' data goes to the controller as far as its share of the
    /// buffers allows
    fn send_guest_data(&mut self, io: &mut dyn Io) {
        while let Some(packet) = self.credits.next() {
            io.physical(&packet);
        }
    }

    fn restore_scan(&mut self, io: &mut dyn Io) {
        if let Some(packet) = self.resume_scan.take() {
            self.queue(io, Origin::Internal, packet);
        }
    }

    /// Windows let the virtual controller go (or reset it): its connection
    /// attempt and links end
    pub(crate) fn guest_closed(&mut self, io: &mut dyn Io) {
        let origins = self.inflight.iter_mut().map(|i| &mut i.0);
        for origin in origins.chain(self.cmdq.iter_mut().map(|c| &mut c.0)) {
            if matches!(origin, Origin::Guest | Origin::Waited) {
                *origin = Origin::Gone;
            }
        }
        self.create_alias = None;
        self.le_guest_closed(io);
        for i in 0..self.peers.len() {
            if let Some(h) = self.peers[i].handle {
                self.peers[i].link_down();
                self.end_le_link(io, h, i);
            }
        }
        self.on_air.windows_gone();
        self.voice_guest_closed();
        self.classic_guest_closed(io);
        self.classic_step(io);
    }

    /// Windows' LE link ends without Windows
    fn end_le_link(&mut self, io: &mut dyn Io, handle: u16, peer: usize) {
        self.leaving.push((handle, peer));
        let [lo, hi] = handle.to_le_bytes();
        self.queue(io, Origin::Internal, cmd(OP_DISCONNECT, &[lo, hi, 0x13]));
    }

    // ---- what Diagnostics shows ----------------------------------------

    /// Now and then (once a second): read the links' RSSI
    pub(crate) fn tick(&mut self, io: &mut dyn Io) {
        let now = (self.clock)();
        self.give_up_unanswered(io, false);
        self.classic_step(io);
        self.le_step(io, now);
        for i in 0..self.peers.len() {
            let Some(h) = self.peers[i].handle else { continue };
            let due = self.peers[i].rssi_asked.is_none_or(|t| now.saturating_duration_since(t) >= RSSI_EVERY);
            if due && self.cmdq.len() < 8 {
                self.peers[i].rssi_asked = Some(now);
                self.queue(io, Origin::Internal, cmd(OP_READ_RSSI, &h.to_le_bytes()));
            }
        }
    }

    /// Each selected peripheral as Diagnostics shows it, and the other ones
    /// while they are connected
    pub(crate) fn snapshot(&self) -> Vec<SharedPeerLink> {
        let now = (self.clock)();
        self.peers
            .iter()
            .filter(|p| p.listed || p.handle.is_some())
            .map(|p| {
                let connected = p.handle.is_some();
                SharedPeerLink {
                    address: address_text(&p.raw),
                    connected,
                    rssi: if connected { p.rssi } else { p.adv_rssi }.map(i32::from),
                    interval: p.interval.map(u32::from),
                    latency: p.latency.map(u32::from),
                    timeout: p.timeout.map(u32::from),
                    tx_packets: p.tx_packets,
                    rx_packets: p.rx_packets,
                    tx_bytes: p.tx_bytes,
                    rx_bytes: p.rx_bytes,
                    seconds: match (connected, p.since) {
                        (true, Some(t)) => now.saturating_duration_since(t).as_secs(),
                        _ => 0,
                    },
                    seen: p.seen.map(|t| now.saturating_duration_since(t).as_secs()),
                }
            })
            .collect()
    }

    // ---- from the controller ---------------------------------------------

    fn link_up(&mut self, peer: usize, packet: &[u8], pos: usize) {
        let now = (self.clock)();
        let p = &mut self.peers[peer];
        p.handle = Some(u16_at(packet, 5) & 0x0FFF);
        p.since = Some(now);
        p.rssi_asked = None;
        if packet.len() >= pos + 6 {
            p.interval = Some(u16_at(packet, pos));
            p.latency = Some(u16_at(packet, pos + 2));
            p.timeout = Some(u16_at(packet, pos + 4));
        }
    }

    /// A packet from the controller
    pub(crate) fn on_packet(&mut self, io: &mut dyn Io, packet: &[u8]) {
        self.route(io, packet);
        if packet.first() == Some(&EVENT) {
            self.classic_step(io);
        }
    }

    fn route(&mut self, io: &mut dyn Io, packet: &[u8]) {
        if packet.first() == Some(&ACL) {
            if self.is_leaving(u16_at(packet, 1)) {
                return;
            }
            match self.link(u16_at(packet, 1)) {
                Some(i) => {
                    let p = &mut self.peers[i];
                    p.rx_packets += 1;
                    p.rx_bytes += packet.len().saturating_sub(5) as u64;
                    io.guest(packet);
                }
                None => match self.classic.owner(u16_at(packet, 1)) {
                    Some(Owner::Windows) => io.guest(packet),
                    Some(Owner::Nobody) => {}
                    Some(Owner::KikuLink) | None => io.primary(packet),
                },
            }
            return;
        }
        if packet.first() == Some(&SCO) && self.voice_data(io, packet) {
            return;
        }
        if packet.first() != Some(&EVENT) || packet.len() < 3 {
            io.primary(packet);
            return;
        }
        let ev = packet[1];
        // An answer to no command has no status
        let no_command = ev == 0x0E && packet.len() == 6 && u16_at(packet, 4) == 0;
        if (((ev == 0x0E || ev == 0x0F) && packet.len() >= 7) || no_command) && self.command_answer(io, packet) {
            return;
        }
        if ev == 0x13 && packet.len() >= 4 && packet.len() == 4 + packet[3] as usize * 4 {
            let (mut guest, mut primary) = (Vec::new(), Vec::new());
            for (h, n) in packet[4..].as_chunks::<4>().0.iter().map(|c| (u16_at(c, 0), u16_at(c, 2))) {
                match self.voice_completed(h, n) {
                    Some((Owner::Windows, true)) => guest.push((h, n)),
                    Some((Owner::KikuLink, true)) => primary.push((h, n)),
                    Some(_) => {}
                    None if self.not_ours(h) => {
                        self.credits.completed(h & 0x0FFF, n);
                        if self.of_windows(h) {
                            guest.push((h, n));
                        }
                    }
                    None => primary.push((h, n)),
                }
            }
            self.send_guest_data(io);
            if !guest.is_empty() {
                io.guest(&completed(&guest));
            }
            if !primary.is_empty() {
                io.primary(&completed(&primary));
            }
            return;
        }
        if ev == 0x3E && packet.len() >= 5 && self.le_meta(io, packet) {
            return;
        }
        if matches!(ev, 0x05 | 0x08 | 0x0C | 0x30 | 0x59) && packet.len() >= 6 && self.is_leaving(u16_at(packet, 4)) {
            if ev == 0x05 && packet[3] == 0 {
                let handle = u16_at(packet, 4) & 0x0FFF;
                self.leaving.retain(|&(h, _)| h != handle);
                self.credits.link_down(handle);
                self.send_guest_data(io);
                io.links_changed(self.any_link());
            }
            return;
        }
        if matches!(ev, 0x05 | 0x08 | 0x0C | 0x30 | 0x59)
            && packet.len() >= 6
            && let Some(i) = self.link(u16_at(packet, 4))
        {
            if ev == 0x59 && packet.len() == 8 {
                // Windows set up the emulated HCI 5.0 interface; Intel
                // sends Encryption Change v2 (5.3) on its own mask
                io.guest(&[EVENT, 0x08, 4, packet[3], packet[4], packet[5], packet[6]]);
            } else {
                io.guest(packet);
            }
            if ev == 0x05 {
                let reason = packet.get(6).copied().unwrap_or(0);
                tracing::info!(
                    target: "shared_radio",
                    "Windows LE connection ended, reason 0x{:02x}",
                    // None in an event cut short
                    reason
                );
                self.peers[i].link_down();
                self.credits.link_down(u16_at(packet, 4) & 0x0FFF);
                self.send_guest_data(io);
                io.links_changed(self.any_link());
            }
            return;
        }
        if self.classic_event(io, packet) {
            return;
        }
        io.primary(packet);
    }

    /// Command Complete / Status: true when it answered the command in
    /// flight (and went to its sender)
    fn command_answer(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        let complete_ev = packet[1] == 0x0E;
        let op = u16_at(packet, if complete_ev { 4 } else { 5 });
        self.slots = packet[if complete_ev { 3 } else { 4 }];
        match self.inflight {
            Some((origin, sent)) if sent == op => self.answered(io, origin, packet),
            _ => {
                // Of a command given up, or of none: the adapter says how
                // many it takes now
                let late = self.late_answer(op);
                self.pump(io);
                return late;
            }
        }
        true
    }

    /// The command in flight, of `origin`, has its answer
    fn answered(&mut self, io: &mut dyn Io, origin: Origin, packet: &[u8]) {
        let complete_ev = packet[1] == 0x0E;
        let op = u16_at(packet, if complete_ev { 4 } else { 5 });
        self.inflight = None;
        let status = packet[if complete_ev { 6 } else { 3 }];
        let mut out = std::borrow::Cow::Borrowed(packet);
        if origin == Origin::Guest
            && is_create(op)
            && let Some(alias) = self.create_alias.take()
        {
            out = status_event(alias, status).into();
        }
        if origin == Origin::Guest {
            tracing::debug!(target: "shared_radio", "controller response {op:04x} status={status:02x}");
            // An adapter may leave out the rest of an answer without success
            if complete_ev && status != 0 {
                let whole = failure(op, status, &self.inflight_about);
                if whole.len() > packet.len() {
                    out = whole.into();
                }
            }
        }
        if origin == Origin::Internal && op == OP_READ_RSSI && packet.len() >= 10 {
            if let Some(i) = self.link(u16_at(packet, 7))
                && status == 0
            {
                self.peers[i].rssi = Some(packet[9] as i8);
            }
        } else if origin == Origin::Internal && status != 0 {
            tracing::warn!(target: "shared_radio", "controller management command {op:04x} returned {status:02x}");
        }
        self.classic_answer(io, origin, op, status);
        self.voice_answer(origin, op, status);
        if status != 0 {
            self.classic.incoming.answer_refused(op, origin);
        }
        if origin == Origin::Guest && is_create(op) && status != 0 {
            tracing::info!(target: "shared_radio", "LE connection command refused with 0x{status:02x}");
            self.attempt = None;
            self.create = None;
            self.restore_scan(io);
        }
        // The connection of the Windows that left never started, or was over
        // when its cancel came
        if self.attempt.is_some_and(|a| a.abandoned)
            && status != 0
            && (origin == Origin::Gone && is_create(op) || self.unanswered_create && op == OP_LE_CREATE_CANCEL)
        {
            self.attempt = None;
            self.unanswered_create = false;
            self.restore_scan(io);
        }
        if origin == Origin::Waited && status != 0 {
            tracing::info!(target: "shared_radio", "LE connection command refused with 0x{status:02x}");
            self.connection_failed(io, status);
        }
        if op == OP_READ_BD_ADDR && status == 0 && packet.len() >= 13 {
            let mut addr = [0u8; 6];
            addr.copy_from_slice(&packet[7..13]);
            self.bd_addr = Some(addr);
            self.audio_ready = true;
            io.bd_addr(addr);
        }
        if origin == Origin::Primary && op == OP_READ_BUFFER_SIZE && status == 0 && packet.len() >= 14 {
            // Windows' share of the ACL buffers is kept for it (Intel shares
            // its BR/EDR pool with LE when LE buffers = 0)
            let count = self.credits.adapter(u16_at(packet, 7), u16_at(packet, 10));
            let mut p = out.into_owned();
            p[10..12].copy_from_slice(&count.to_le_bytes());
            let (_, count) = self.voice_adapter(io, packet[9], u16_at(packet, 12));
            p[12..14].copy_from_slice(&count.to_le_bytes());
            out = p.into();
        }
        if origin == Origin::Primary
            && (op == OP_LE_READ_BUFFER_SIZE || op == OP_LE_READ_BUFFER_SIZE_V2)
            && status == 0
            && packet.len() >= 10
        {
            // The same with a pool of LE buffers of its own (MediaTek):
            // Windows' LE data goes there. 0 (Intel): LE shares the BR/EDR
            // pool, which has some kept already
            let mut p = out.into_owned();
            p[9] = self.credits.adapter_le(p[9]);
            out = p.into();
        }
        match origin {
            Origin::Primary => io.primary(&out),
            Origin::Guest => io.guest(&out),
            _ => {}
        }
        self.pump(io);
    }

    /// LE Meta: true when it was Windows' (or the broker's)
    fn le_meta(&mut self, io: &mut dyn Io, packet: &[u8]) -> bool {
        let sub = packet[3];
        if (sub == 1 || sub == 10) && packet.len() >= 15 {
            return self.le_connected(io, packet);
        }
        // Most LE link events have status before their handle; LTK request,
        // remote parameter request and data length change do not
        let pos = match sub {
            3 | 4 | 12 => 5,
            5 | 6 | 7 | 20 => 4,
            _ => return false,
        };
        if packet.len() < pos + 2 {
            return false;
        }
        if self.is_leaving(u16_at(packet, pos)) {
            return true;
        }
        let Some(i) = self.link(u16_at(packet, pos)) else { return false };
        if sub == 3 && packet[4] == 0 && packet.len() >= 13 {
            let p = &mut self.peers[i];
            p.interval = Some(u16_at(packet, 7));
            p.latency = Some(u16_at(packet, 9));
            p.timeout = Some(u16_at(packet, 11));
        }
        io.guest(packet);
        true
    }
}

/// Each advertising report of a physical LE Meta event (legacy 0x02,
/// extended 0x0D): `f(extended, report)`
pub(crate) fn for_each_advertisement(packet: &[u8], mut f: impl FnMut(bool, &[u8])) {
    if packet.len() < 5 || packet[0] != EVENT || packet[1] != 0x3E || packet.len() != packet[2] as usize + 3 {
        return;
    }
    let (kind, count) = (packet[3], packet[4]);
    if kind != 2 && kind != 13 {
        return;
    }
    let ext = kind == 13;
    let prefix = if ext { 24 } else { 9 };
    let mut offset = 5;
    for _ in 0..count {
        if packet.len() < offset + prefix {
            return;
        }
        let size = packet[offset + prefix - 1] as usize;
        let end = offset + prefix + size + if ext { 0 } else { 1 };
        if end > packet.len() {
            return;
        }
        f(ext, &packet[offset..end]);
        offset = end;
    }
}

/// A report in BTstack's discovery format, as the virtual controller converts it for
/// Windows: 0xDA (legacy: type, address type, address, RSSI, length, data)
/// or 0xDB (extended: the report as it is)
pub(crate) fn discovery_event(ext: bool, body: &[u8]) -> Vec<u8> {
    let mut e = vec![if ext { 0xDB } else { 0xDA }, body.len() as u8];
    if ext {
        e.extend_from_slice(body);
    } else {
        e.extend_from_slice(&body[..8]);
        e.push(body[body.len() - 1]);
        e.extend_from_slice(&body[8..body.len() - 1]);
    }
    e
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    pub(super) const PEER: &str = "01:23:45:67:89:AB";
    const OTHER: &str = "01:23:45:67:89:CD";

    #[derive(Default)]
    pub(super) struct Sinks {
        pub phy: Vec<Vec<u8>>,
        pub primary: Vec<Vec<u8>>,
        pub guest: Vec<Vec<u8>>,
        pub adverts: Vec<Vec<u8>>,
        pub changes: Vec<bool>,
        pub decisions: Vec<&'static str>,
        pub windows_devices: Vec<Vec<String>>,
    }

    impl Io for Sinks {
        fn physical(&mut self, p: &[u8]) {
            self.phy.push(p.to_vec());
        }
        fn primary(&mut self, p: &[u8]) {
            self.primary.push(p.to_vec());
        }
        fn guest(&mut self, p: &[u8]) {
            self.guest.push(p.to_vec());
        }
        fn advertisement(&mut self, e: &[u8]) {
            self.adverts.push(e.to_vec());
        }
        fn links_changed(&mut self, any: bool) {
            self.changes.push(any);
        }
        fn decided(&mut self, what: &'static str) {
            self.decisions.push(what);
        }
        fn windows_devices(&mut self, addresses: Vec<String>) {
            self.windows_devices.push(addresses);
        }
    }

    pub(super) struct Rig {
        pub b: Broker,
        pub io: Sinks,
        now: Arc<Mutex<Instant>>,
    }

    impl Rig {
        pub fn new(peers: &[&str]) -> Rig {
            let now = Arc::new(Mutex::new(Instant::now()));
            let clock = now.clone();
            let peers: Vec<String> = peers.iter().map(|s| s.to_string()).collect();
            let mut b = Broker::new(&peers, Box::new(move || *clock.lock().unwrap()));
            b.audio_ready = true;
            Rig { b, io: Sinks::default(), now }
        }
        pub fn advance(&self, ms: u64) {
            *self.now.lock().unwrap() += Duration::from_millis(ms);
        }
        pub fn guest(&mut self, p: &[u8]) -> bool {
            self.b.guest_packet(&mut self.io, p)
        }
        pub fn primary(&mut self, p: &[u8]) -> bool {
            self.b.primary_packet(&mut self.io, p)
        }
        pub fn controller(&mut self, p: &[u8]) {
            self.b.on_packet(&mut self.io, p);
        }
        pub fn seen(&mut self, i: usize, address_type: u8, rssi: i8) {
            let address = LeAddress { kind: address_type, addr: self.b.peers[i].on_air };
            self.b.heard(&mut self.io, i, address, rssi, true);
        }
        /// What Windows got since the last time
        pub fn told(&mut self) -> Vec<Vec<u8>> {
            std::mem::take(&mut self.io.guest)
        }
        pub fn raw(&self, i: usize) -> [u8; 6] {
            self.b.peers[i].raw
        }
        /// The address of the last create sent to the controller
        pub fn created_to(&self) -> Vec<u8> {
            let sent = self.io.phy.last().unwrap();
            assert_eq!(&sent[1..3], &[0x0D, 0x20]);
            sent[4 + 6..4 + 12].to_vec()
        }
    }

    pub(super) fn connection_complete(status: u8, handle: u16, raw: &[u8], interval: u16) -> Vec<u8> {
        let mut body = vec![1, status];
        body.extend_from_slice(&handle.to_le_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(raw);
        body.extend_from_slice(&interval.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&400u16.to_le_bytes());
        body.push(0);
        let mut p = vec![EVENT, 0x3E, body.len() as u8];
        p.extend_from_slice(&body);
        p
    }

    pub(super) fn accept_list_create() -> Vec<u8> {
        let mut p = vec![0u8; 25];
        p[4] = 1;
        cmd(OP_LE_CREATE, &p)
    }

    fn accept_list_with(raw: [u8; 6]) -> Vec<u8> {
        cmd(OP_LE_ADD_ACCEPT, &[&[0][..], &raw].concat())
    }

    pub(super) fn one_peer() -> Rig {
        let mut r = Rig::new(&[PEER]);
        r.b.peers[0].address_type = Some(0);
        r
    }

    pub(super) fn two_peers() -> Rig {
        let mut r = Rig::new(&[PEER, OTHER]);
        for i in 0..2 {
            let mut p = vec![0];
            p.extend_from_slice(&r.raw(i));
            r.guest(&cmd(OP_LE_ADD_ACCEPT, &p));
        }
        r
    }

    #[test]
    fn addresses() {
        assert_eq!(address_bytes(PEER), Some([0xAB, 0x89, 0x67, 0x45, 0x23, 0x01]));
        assert_eq!(address_text(&address_bytes(PEER).unwrap()), PEER);
        assert_eq!(address_bytes("01:23"), None);
        assert_eq!(address_bytes("01:23:45:67:89:XY"), None);
    }

    #[test]
    fn reset_stays_virtual() {
        let mut r = one_peer();
        assert!(!r.guest(&cmd(OP_RESET, &[])));
        assert!(r.io.phy.is_empty());
    }

    #[test]
    fn acl_ownership() {
        let mut r = one_peer();
        r.b.peers[0].handle = Some(2);
        let audio = [2, 0x01, 0x20, 1, 0, b'x'];
        let guest = [2, 0x02, 0x20, 1, 0, b'y'];
        r.guest(&audio);
        r.guest(&guest);
        assert_eq!(r.io.phy, vec![guest.to_vec()]);
        assert!(r.primary(&audio));
        assert!(!r.primary(&guest));
        r.controller(&audio);
        r.controller(&guest);
        assert_eq!(r.io.primary, vec![audio.to_vec()]);
        assert_eq!(r.io.guest, vec![guest.to_vec()]);
        r.controller(&completed(&[(1, 3), (2, 1)]));
        assert_eq!(r.io.guest.last().unwrap(), &completed(&[(2, 1)]));
        assert_eq!(r.io.primary.last().unwrap(), &completed(&[(1, 3)]));
    }

    #[test]
    fn primary_cannot_disconnect_windows_handle() {
        let mut r = one_peer();
        r.b.peers[0].handle = Some(7);
        r.primary(&cmd(OP_DISCONNECT, &[7, 0, 19]));
        assert!(r.io.phy.is_empty());
        assert_eq!(r.io.primary, vec![status_event(OP_DISCONNECT, 2)]);
    }

    #[test]
    fn only_selected_peer() {
        let mut r = one_peer();
        r.guest(&cmd(OP_LE_CREATE, &[0; 25]));
        assert!(r.io.phy.is_empty());
        assert_eq!(r.io.guest, vec![status_event(OP_LE_CREATE, 2)]);
    }

    #[test]
    fn this_hosts_buffers_leave_windows_its_share() {
        let mut r = one_peer();
        r.primary(&cmd(OP_READ_BUFFER_SIZE, &[]));
        // ACL length 1021, SCO 64, 8 ACL buffers, 2 SCO
        r.controller(&[EVENT, 0x0E, 11, 1, 0x05, 0x10, 0, 0xFD, 0x03, 64, 8, 0, 2, 0]);
        assert_eq!(u16_at(r.io.primary.last().unwrap(), 10), 6);
    }

    #[test]
    fn an_own_le_pool_leaves_one_for_windows() {
        let mut r = Rig::new(&[]);
        for op in [0x2002u16, 0x2060] {
            r.primary(&cmd(op, &[]));
            let mut answer = complete_with(op, &[0, 0xFB, 0x00, 8]);
            if op == 0x2060 {
                answer.extend_from_slice(&[0xFB, 0x00, 4]);
                answer[2] += 3;
            }
            r.controller(&answer);
            let mut expected = answer.clone();
            expected[9] = 7;
            assert_eq!(r.io.primary.pop(), Some(expected));
        }
        // Intel: no LE pool, nothing to keep
        r.primary(&cmd(0x2002, &[]));
        r.controller(&complete_with(0x2002, &[0, 0, 0, 0]));
        assert_eq!(r.io.primary.pop(), Some(complete_with(0x2002, &[0, 0, 0, 0])));
    }

    #[test]
    fn read_bd_addr_makes_audio_ready() {
        let mut r = one_peer();
        r.b.audio_ready = false;
        r.primary(&cmd(OP_READ_BD_ADDR, &[]));
        r.controller(&[EVENT, 0x0E, 10, 1, 0x09, 0x10, 0, 1, 2, 3, 4, 5, 6]);
        assert!(r.b.audio_ready);
        assert_eq!(r.b.bd_addr, Some([1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn commands_wait_for_the_controller() {
        let mut r = one_peer();
        r.primary(&cmd(0x0C14, &[]));
        r.primary(&cmd(0x1001, &[]));
        assert_eq!(r.io.phy.len(), 1);
        r.controller(&complete(0x0C14, 0));
        assert_eq!(r.io.phy.len(), 2);
        assert_eq!(r.io.primary, vec![complete(0x0C14, 0)]);
    }

    /// An adapter that was not ready yet lost the first reset
    #[test]
    fn a_repeated_reset_reaches_the_adapter() {
        let mut r = one_peer();
        let reset = cmd(OP_RESET, &[]);
        for sent in 1..=3 {
            r.primary(&reset);
            assert_eq!(r.io.phy, vec![reset.clone(); sent]);
        }
        r.controller(&complete(OP_RESET, 0));
        assert_eq!(r.io.primary, vec![complete(OP_RESET, 0)]);
        // None is left over
        r.primary(&cmd(0x1001, &[]));
        assert_eq!(r.io.phy[3..], [cmd(0x1001, &[])]);
        // One that was only slow answers each: the host does not hear it twice
        for _ in 0..2 {
            r.controller(&complete(OP_RESET, 0));
        }
        assert_eq!(r.io.primary.len(), 1);
        r.controller(&complete(0x1001, 0));
        assert_eq!(r.io.primary.last(), Some(&complete(0x1001, 0)));
        // The next reset has an answer of its own
        r.primary(&reset);
        r.controller(&complete(OP_RESET, 0));
        assert_eq!(r.io.primary.len(), 3);
        assert_eq!(r.io.primary.last(), Some(&complete(OP_RESET, 0)));
    }

    /// A chip that restarts by a command does not answer it
    #[test]
    fn a_repeated_reset_does_not_wait_for_another_command() {
        let mut r = one_peer();
        r.primary(&cmd(0xFC00, &[1]));
        r.primary(&cmd(OP_RESET, &[]));
        assert_eq!(r.io.phy.len(), 1);
        r.primary(&cmd(OP_RESET, &[]));
        assert_eq!(r.io.phy[1..], [cmd(OP_RESET, &[])]);
        r.controller(&complete(OP_RESET, 0));
        r.primary(&cmd(0x1001, &[]));
        assert_eq!(r.io.phy.len(), 3);
    }

    #[test]
    fn a_reset_answers_the_commands_windows_waits_for() {
        let mut r = one_peer();
        r.b.peers[0].handle = Some(0x40);
        let read = |op| cmd(op, &[0x40, 0]);
        r.guest(&read(OP_READ_RSSI));
        r.guest(&read(0x2016));
        r.b.queue(&mut r.io, Origin::Internal, read(OP_READ_RSSI));
        r.primary(&cmd(OP_RESET, &[]));
        // The one at the adapter may still be answered
        assert!(r.told().contains(&status_event(0x2016, UNSPECIFIED)));
        assert_eq!(r.io.phy, vec![read(OP_READ_RSSI)]);
        r.primary(&cmd(OP_RESET, &[]));
        assert!(r.told().contains(&complete_with(OP_READ_RSSI, &[UNSPECIFIED, 0x40, 0, 0])));
        assert_eq!(r.io.phy[1..], [cmd(OP_RESET, &[])]);
        r.controller(&complete(OP_RESET, 0));
        assert_eq!(r.io.phy.len(), 2);
    }

    /// Windows' connection waits for the pause of the scan as this host
    /// resets the adapter
    #[test]
    fn a_reset_ends_a_connection_that_was_not_sent() {
        let mut r = one_peer();
        r.seen(0, 0, -60);
        r.b.scan_enable = Some(cmd(OP_LE_SCAN_ENABLE, &[1, 0]));
        r.guest(&accept_list_with(r.raw(0)));
        r.guest(&accept_list_create());
        assert_eq!(r.io.phy, vec![cmd(OP_LE_SCAN_ENABLE, &[0, 0])]);
        r.primary(&cmd(OP_RESET, &[]));
        assert_eq!(r.told().last(), Some(&status_event(OP_LE_CREATE, UNSPECIFIED)));
        r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        r.controller(&complete(OP_RESET, 0));
        assert_eq!(r.io.phy[1..], [cmd(OP_RESET, &[])]);
    }

    #[test]
    fn an_unanswered_command_does_not_stop_the_others() {
        let mut r = one_peer();
        r.b.peers[0].handle = Some(0x40);
        let (read, disconnect) = (cmd(OP_READ_RSSI, &[0x40, 0]), cmd(OP_DISCONNECT, &[0x40, 0, 0x13]));
        // The broker's own, Windows' and this host's
        r.b.tick(&mut r.io);
        r.guest(&read);
        r.primary(&cmd(0x0C14, &[]));
        r.guest(&disconnect);
        r.advance(2000);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy, vec![read.clone()]);
        r.advance(1000);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy, vec![read.clone(); 2]);
        assert!(r.told().is_empty());
        r.advance(3000);
        r.b.tick(&mut r.io);
        assert_eq!(r.told(), vec![complete_with(OP_READ_RSSI, &[UNSPECIFIED, 0x40, 0, 0])]);
        assert_eq!(r.io.phy.last(), Some(&cmd(0x0C14, &[])));
        r.advance(3000);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy.last(), Some(&disconnect));
        // This host waits for its answer itself
        assert!(r.io.primary.is_empty());
        // Late ones: Windows had its answer, and this host gets its own
        r.controller(&complete_with(OP_READ_RSSI, &[0, 0x40, 0, 0xC4]));
        r.controller(&complete(0x0C14, 0));
        assert!(r.told().is_empty());
        assert_eq!(r.io.primary, vec![complete(0x0C14, 0)]);
        r.controller(&status_event(OP_DISCONNECT, 0));
        assert_eq!(r.told(), vec![status_event(OP_DISCONNECT, 0)]);
    }

    /// Its own stack does not wait 3 s for a command nothing depends on, and
    /// the adapter gets no other command while it loads firmware
    #[test]
    fn this_host_gives_up_its_own_command() {
        let mut r = one_peer();
        r.b.audio_ready = false;
        r.primary(&cmd(0xFC20, &[]));
        r.b.queue(&mut r.io, Origin::Internal, cmd(0x0C2F, &[1]));
        r.advance(60_000);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy.len(), 1);
        r.controller(&complete(0xFC20, 0));
        r.controller(&complete(0x0C2F, 0));
        r.primary(&cmd(0x1408, &[1, 0, 0]));
        r.advance(1000);
        r.primary(&cmd(0x0C14, &[]));
        assert_eq!(r.io.phy.len(), 3);
        r.advance(500);
        r.primary(&cmd(0x1001, &[]));
        assert_eq!(r.io.phy[3..], [cmd(0x0C14, &[])]);
        r.controller(&complete(0x0C14, 0));
        assert_eq!(r.io.phy[4..], [cmd(0x1001, &[])]);
    }

    /// An adapter that is busy says so, and tells later that it takes
    /// commands again, with an answer to no command
    #[test]
    fn commands_go_on_when_the_adapter_takes_them_again() {
        let mut r = one_peer();
        let busy = |op: u16| [&[EVENT, 0x0E, 4, 0], &op.to_le_bytes()[..], &[0]].concat();
        let ready = [EVENT, 0x0E, 3, 1, 0, 0];
        for op in [0x0C14, 0x1001, 0x1002] {
            r.primary(&cmd(op, &[]));
        }
        r.controller(&busy(0x0C14));
        assert_eq!(r.io.phy.len(), 1);
        r.controller(&ready);
        assert_eq!(r.io.phy.len(), 2);
        // Or it does not tell
        r.controller(&busy(0x1001));
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy.len(), 2);
        r.advance(3000);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy.len(), 3);
    }

    #[test]
    fn two_links_route_by_handle() {
        let mut r = two_peers();
        r.seen(0, 0, -60);
        r.guest(&accept_list_create());
        r.controller(&status_event(OP_LE_CREATE, 0));
        r.controller(&connection_complete(0, 0x40, &r.raw(0), 24));
        r.seen(1, 1, -70);
        r.guest(&accept_list_create());
        assert_eq!(r.created_to(), r.raw(1));
        r.controller(&status_event(OP_LE_CREATE, 0));
        r.controller(&connection_complete(0, 0x41, &r.raw(1), 24));
        assert_eq!((r.b.peers[0].handle, r.b.peers[1].handle), (Some(0x40), Some(0x41)));
        for handle in [0x40u8, 0x41, 0x01] {
            r.controller(&[2, handle, 0x20, 1, 0, 9]);
        }
        assert_eq!(r.io.guest.iter().filter(|p| p[0] == 2).count(), 2);
        assert_eq!(r.io.primary.last().unwrap()[1], 0x01);
        let rows = r.b.snapshot();
        assert!(rows[0].connected && rows[1].connected);
        assert_eq!(rows[0].rx_packets, 1);
        assert_eq!(rows[0].interval, Some(24));
        assert_eq!(r.io.changes, vec![true, true]);
        // A disconnection of one leaves the other
        r.controller(&[EVENT, 5, 4, 0, 0x40, 0, 0x13]);
        assert_eq!(r.b.peers[0].handle, None);
        assert_eq!(r.b.peers[1].handle, Some(0x41));
        assert_eq!(r.io.changes.last(), Some(&true));
    }

    /// Takes every log line, as the app's log: what a line shows is only
    /// read when something takes it
    struct AllLogged;

    impl tracing::Subscriber for AllLogged {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn a_disconnection_without_its_reason_is_not_read_past_its_end() {
        let mut r = one_peer();
        r.b.peers[0].handle = Some(0x40);
        tracing::subscriber::with_default(AllLogged, || r.controller(&[EVENT, 5, 3, 0, 0x40, 0]));
        assert_eq!(r.b.peers[0].handle, None);
        assert_eq!(r.io.guest, vec![vec![EVENT, 5, 3, 0, 0x40, 0]]);
        assert_eq!(r.io.changes, vec![false]);
    }

    /// Any event cut anywhere, with a link and a connection being made
    #[test]
    fn cut_events_do_not_panic() {
        let _logged = tracing::subscriber::set_default(AllLogged);
        for code in 0..=0xFFu8 {
            for sub in [0u8, 1, 2, 3, 4, 5, 6, 7, 10, 12, 13, 20, 0x40] {
                for len in 0..40usize {
                    let mut r = one_peer();
                    r.b.peers[0].handle = Some(0x40);
                    r.b.create_for_test(0);
                    r.b.share_all(true);
                    let mut p = vec![EVENT, code, len as u8, sub, 0x40, 0x00, 0x40];
                    p.resize(3 + len.max(4), 0x40);
                    p.truncate(3 + len);
                    r.controller(&p);
                    r.b.advertising(&mut r.io, &p);
                }
            }
        }
    }

    /// Windows reads the transmit power of its own links only
    #[test]
    fn transmit_power_of_a_link() {
        let mut r = two_peers();
        r.seen(0, 0, -60);
        let read = |handle: u8| cmd(0x0C2D, &[handle, 0, 0]);
        assert!(r.guest(&read(0x40)));
        assert_eq!(r.io.guest.pop(), Some(complete_with(0x0C2D, &[0x02, 0x40, 0, 0])));
        assert!(r.io.phy.is_empty());
        r.guest(&accept_list_create());
        r.controller(&status_event(OP_LE_CREATE, 0));
        r.controller(&connection_complete(0, 0x40, &r.raw(0), 24));
        assert!(r.guest(&read(0x40)));
        assert_eq!(r.io.phy.last(), Some(&read(0x40)));
        let answer = complete_with(0x0C2D, &[0, 0x40, 0, 4]);
        r.controller(&answer);
        assert_eq!(r.io.guest.last(), Some(&answer));
    }

    #[test]
    fn rssi_of_links() {
        let mut r = two_peers();
        r.b.peers[0].handle = Some(0x40);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy.last().unwrap(), &cmd(OP_READ_RSSI, &[0x40, 0]));
        r.controller(&[EVENT, 0x0E, 7, 1, 0x05, 0x14, 0, 0x40, 0, 0xC4]);
        assert_eq!(r.b.peers[0].rssi, Some(-60));
        assert!(r.io.primary.is_empty());
        // Not again before RSSI_EVERY
        let sent = r.io.phy.len();
        r.advance(1000);
        r.b.tick(&mut r.io);
        assert_eq!(r.io.phy.len(), sent);
    }

    #[test]
    fn advertisements_of_selected_peers() {
        let mut r = one_peer();
        r.b.peers[0].address_type = None;
        // Two legacy reports: the peer's (random), and another's
        let mut mine = vec![0x00, 0x01];
        mine.extend_from_slice(&r.raw(0));
        mine.extend_from_slice(&[3, 2, 1, 6, 0xC6]);
        let other = [0x00, 0x00, 1, 2, 3, 4, 5, 6, 3, 2, 1, 6, 0xB0];
        let mut event = vec![EVENT, 0x3E, 0, 2, 2];
        event.extend_from_slice(&mine);
        event.extend_from_slice(&other);
        event[2] = (event.len() - 3) as u8;
        r.b.advertising(&mut r.io, &event);
        assert_eq!(r.b.peers[0].address_type, Some(1));
        assert_eq!(r.b.peers[0].adv_rssi, Some(-58));
        assert_eq!(r.io.adverts.len(), 1);
        let e = &r.io.adverts[0];
        assert_eq!((e[0], e[1] as usize), (0xDA, e.len() - 2));
        // type, address type, address, RSSI, length, data
        assert_eq!(&e[4..10], &r.raw(0));
        assert_eq!(e[10], 0xC6);
        assert_eq!(&e[11..], &[3, 2, 1, 6]);
        // A cut event is skipped
        r.b.advertising(&mut r.io, &event[..event.len() - 1]);
        assert_eq!(r.io.adverts.len(), 1);
    }

    #[test]
    fn extended_advertisement_as_it_is() {
        let mut r = one_peer();
        let mut row = vec![0x13, 0x00, 0x00];
        row.extend_from_slice(&r.raw(0));
        row.extend_from_slice(&[1, 0, 0xFF, 0x7F, 0xC6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 1, 6]);
        let mut event = vec![EVENT, 0x3E, (2 + row.len()) as u8, 13, 1];
        event.extend_from_slice(&row);
        r.b.advertising(&mut r.io, &event);
        assert_eq!(r.b.peers[0].adv_rssi, Some(-58));
        assert_eq!(&r.io.adverts[0][2..], &row[..]);
    }
}
