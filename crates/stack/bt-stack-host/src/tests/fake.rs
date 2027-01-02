//! A transport with a controller and a pair of headphones behind it, made of
//! bt-proto's codecs. A test sets how they behave ([`Behaviour`]), also
//! while the stack runs, and lets the headphones act on their own.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bt_hci::{HciBackend, TransportKind, TransportSource, Upstream, UsbNeeds};
use bt_proto::avctp;
use bt_proto::avdtp::{Assembler, Capability, Message, MessageKind, category, signal};
use bt_proto::avrcp::{Body, Frame, ctype, pdu};
use bt_proto::hci::{AclHeader, Boundary, status};
use bt_proto::l2cap::{CID_SIGNALING, Parsed, Signal, frame, parse_frame, parse_signals};
use bt_proto::sdp::{Element, Pdu};

use super::earbud::{self, Earbud};
use super::headset::{self, Headset};
use super::keyboard;
use super::usb::ToPc;

pub const HEADPHONES: [u8; 6] = [0, 0xA2, 0xD0, 0, 0, 2];
pub const ADAPTER: [u8; 6] = [0xE0, 0, 0, 0, 0, 1];
const HANDLE: u16 = 0x0B;
const SDP: u16 = 1;
const AVDTP: u16 = 0x19;
const AVCTP: u16 = 0x17;
pub const VENDOR: u16 = 0x1001;
/// SBC, everything
pub const SBC_ALL: [u8; 4] = [0xFF, 0xFF, 2, 53];

#[derive(Default)]
pub struct Behaviour {
    /// The adapter does not open
    pub closed: bool,
    /// The controller answers nothing
    pub dead: bool,
    /// How the next pages end; without any left: the headphones answer
    pub pages: VecDeque<u8>,
    /// How the next authentications end, whatever the key
    pub auth: VecDeque<u8>,
    /// The headphones' key for this PC
    pub key: Option<[u8; 16]>,
    /// They take a new pairing
    pub pairing_mode: bool,
    /// They end the link at the next so many connects
    pub ends_link: u32,
    /// They accept the next so many AVDTP connections and never go on
    pub stays_silent: u32,
    /// They refuse the next so many AVDTP connections and keep the link
    pub refuses_a2dp: u32,
    /// They take the next so many AVDTP connections and close them at once
    pub closes_a2dp: u32,
    pub refuses_config: bool,
    pub key_size: u8,
    /// The transport takes one packet at a time and says later that it is
    /// out, before or after the answer to it
    pub is_async: bool,
    /// It never says so again
    pub sent_is_lost: bool,
    /// It has no room for data
    pub no_data_room: bool,
    /// Events take another way than data, and longer, as over USB
    pub late_events: bool,
    /// The controller does not report packets completed
    pub holds_credits: bool,
    /// The headphones answer when asked how loud they are
    pub tells_volume: bool,
    /// The adapter is shared with Windows
    pub shared: bool,
    /// The controller has LE
    pub le: bool,
    /// ... with extended advertising, and the earbud is a phone: it connects
    /// to the PC and asks its GATT server
    pub phone: bool,
    /// The controller takes SCO packets
    pub sco: bool,
    /// The headphones have a microphone, with these codecs (AT+BAC)
    pub codecs: Option<&'static str>,
    /// How the next audio connections end; without any left: they come up
    pub esco: VecDeque<u8>,
    /// The transport takes SCO packets like USB: 20 of them ahead, and it
    /// says when there is room again
    pub is_h2: bool,
    /// Its pipes for them do not start, or stop
    pub no_pipes: bool,
    /// Each turn of the stack takes at least this long
    pub slow_turn: Duration,
    /// ... and each voice packet
    pub slow_voice: Duration,
    /// Inquiries go on until they are cancelled
    pub endless_inquiry: bool,
    /// The controller tells the channels a link hops over: with adaptive
    /// hopping on (1) or off (0), and the map
    pub channels: Option<(u8, [u8; 10])>,
    /// The chip maker's company ID; 0: Realtek's
    pub company: u16,
    /// The controller does not list QoS Setup
    pub no_qos_setup: bool,
    /// ... or refuses its values with this status
    pub refuses_qos: u8,
    /// The controller's ISO buffers; 0: 6 of them
    pub iso_packets: u8,
    /// The headphones, and the earbud, are keyboards (keyboard.rs)
    pub keyboard: bool,
    /// ... and pair with this number typed on them
    pub types_number: Option<u32>,
}

struct Channel {
    psm: u16,
    /// Its number at the headphones, and at the PC
    own: u16,
    pc: u16,
}

#[derive(Default)]
pub struct World {
    pub how: Behaviour,
    pub earbud: Earbud,
    pub headset: Headset,
    pub up: Option<ToPc>,
    link: bool,
    channels: Vec<Channel>,
    rx: Vec<u8>,
    /// The same from the LE link
    le_rx: Vec<u8>,
    assembler: Assembler,
    /// Media packets received
    pub media: usize,
    /// The first bytes of the last one
    pub last_media: Vec<u8>,
    /// What came on a keyboard's interrupt channel
    pub to_keyboard: Vec<Vec<u8>>,
    /// AVDTP commands received
    pub signals: Vec<u8>,
    /// Pages received, authentications asked for, HCI commands
    pub pages: u32,
    pub authentications: u32,
    pub commands: Vec<u16>,
    /// For each of them, the media packets received before it
    pub media_before: Vec<usize>,
    /// The scans turned on, each time that is set
    pub scans: Vec<u8>,
    /// What came with QoS Setup, behind the handle
    pub qos: Vec<Vec<u8>>,
    /// The chip maker's own commands, whole
    pub vendor_commands: Vec<Vec<u8>>,
    /// ISO packets received, none of them reported completed
    pub iso: Vec<Vec<u8>>,
    pub open: bool,
    /// The transport has a packet; packets it was given meanwhile
    busy: bool,
    pub overruns: u32,
    /// Packets it did not say are out ([`Behaviour::sent_is_lost`])
    pub lost: u32,
    /// The slow way of the events
    late: Option<Sender<Vec<u8>>>,
    /// Packets not reported completed
    held: u8,
    /// Volumes received over AVRCP, and where a change is told
    pub volumes: Vec<u8>,
    volume_label: u8,
    turned: Option<u8>,
}

#[derive(Clone)]
pub struct Fake(Arc<Mutex<World>>);

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Fake")
    }
}

impl Fake {
    pub fn new(how: Behaviour) -> Fake {
        let key_size = if how.key_size == 0 { 16 } else { how.key_size };
        Fake(Arc::new(Mutex::new(World { how: Behaviour { key_size, ..how }, ..World::default() })))
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl TransportSource for Fake {
    fn kind(&self) -> TransportKind {
        if self.world().how.shared { TransportKind::SharedRadio } else { TransportKind::Tcp }
    }

    fn backend(&self, _needs: UsbNeeds) -> Box<dyn HciBackend> {
        Box::new(self.clone())
    }
}

impl HciBackend for Fake {
    fn is_async(&self) -> bool {
        self.world().how.is_async
    }

    fn is_h2(&self) -> bool {
        self.world().how.is_h2
    }

    fn set_sco_config(&mut self, voice_setting: u16, connections: u8) {
        self.world().set_pipes((connections > 0).then_some(voice_setting));
    }

    fn sco_ready(&self) -> bool {
        let slow = self.world().how.slow_turn;
        std::thread::sleep(slow);
        self.world().pipes_run()
    }

    fn can_send(&mut self, packet_type: u8) -> bool {
        let w = self.world();
        if packet_type == 3 && w.how.is_h2 {
            return w.has_sco_room();
        }
        !w.busy && !(packet_type == 2 && w.how.no_data_room)
    }

    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        let mut w = self.world();
        if w.how.late_events {
            let (late, events) = mpsc::channel::<Vec<u8>>();
            let up = upstream.clone();
            std::thread::spawn(move || {
                for e in events {
                    std::thread::sleep(Duration::from_millis(3));
                    up.deliver(4, &e);
                }
            });
            w.late = Some(late);
        }
        w.up = Some(ToPc::Direct(upstream));
        w.open = !w.how.closed;
        if w.open { Ok(()) } else { Err("no such adapter".into()) }
    }

    fn close(&mut self) {
        let mut w = self.world();
        w.open = false;
        w.late = None;
    }

    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        let mut w = self.world();
        if w.how.dead {
            return true;
        }
        if packet_type == 3 && w.how.is_h2 {
            w.on_sco_queued(packet);
            let slow = w.how.slow_voice;
            drop(w);
            std::thread::sleep(slow);
            return true;
        }
        if !w.how.is_async {
            w.on_packet(packet_type, packet);
            return true;
        }
        w.overruns += u32::from(std::mem::replace(&mut w.busy, true));
        drop(w);
        let (fake, packet) = (self.clone(), packet.to_vec());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_micros(200));
            let mut w = fake.world();
            let first = packet.len() % 2 == 0;
            if first {
                w.on_packet(packet_type, &packet);
            }
            w.busy = false;
            if w.how.sent_is_lost {
                w.lost += 1;
            } else {
                w.pc().packet_sent();
            }
            if !first {
                w.on_packet(packet_type, &packet);
            }
        });
        true
    }
}

/// The address as it goes over the wire
fn wire() -> Vec<u8> {
    HEADPHONES.iter().rev().copied().collect()
}

impl World {
    pub(super) fn on_packet(&mut self, packet_type: u8, packet: &[u8]) {
        match packet_type {
            1 => {
                let opcode = u16::from_le_bytes([packet[0], packet[1]]);
                if opcode >> 10 == 0x3F {
                    self.vendor_commands.push(packet.to_vec());
                }
                self.on_command(opcode, &packet[3..]);
            }
            2 => self.on_acl(packet),
            3 => self.on_sco(packet),
            5 => self.iso.push(packet.to_vec()),
            _ => panic!("packet type {packet_type}"),
        }
    }

    pub(super) fn pc(&self) -> &ToPc {
        self.up.as_ref().expect("not open")
    }

    /// Reports the packets held back completed, and all from now on
    pub fn gives_credits(&mut self) {
        self.how.holds_credits = false;
        let held = std::mem::take(&mut self.held);
        self.event(0x13, &[1, HANDLE as u8, 0, held, 0]);
    }

    // ---- what the headphones do on their own ----

    pub fn link_down(&mut self, reason: u8) {
        if std::mem::take(&mut self.link) {
            self.event(0x05, &[0, HANDLE as u8, 0, reason]);
        }
    }

    /// Turned on: they connect to the PC they used last
    pub fn connects(&mut self) {
        self.event(0x04, &[&wire()[..], &[0x04, 0x04, 0x24, 1]].concat());
    }

    /// They open an AVDTP channel; the rest follows from it
    pub fn opens_signaling(&mut self) {
        let own = self.add_channel(AVDTP, 0);
        self.signal(0x55, Signal::ConnectionRequest { psm: AVDTP, scid: own });
    }

    pub fn closes_signaling(&mut self) {
        let i = self.channels.iter().position(|c| c.psm == AVDTP).expect("no signaling channel");
        let c = self.channels.remove(i);
        self.signal(0x56, Signal::DisconnectionRequest { dcid: c.pc, scid: c.own });
    }

    /// The adapter is pulled out
    pub fn unplug(&mut self) {
        self.pc().fail("unplugged");
    }

    /// They take the central's role on the link
    pub fn leads(&mut self) {
        self.event(0x12, &[&[0][..], &wire(), &[1]].concat());
    }

    pub fn has_link(&self) -> bool {
        self.link
    }

    // ---- the controller ----

    pub(super) fn event(&mut self, code: u8, params: &[u8]) {
        let packet = [&[code, params.len() as u8][..], params].concat();
        match &self.late {
            Some(late) => drop(late.send(packet)),
            None => self.pc().deliver(4, &packet),
        }
    }

    pub(super) fn complete(&mut self, opcode: u16, answer: &[u8]) {
        let [a, b] = opcode.to_le_bytes();
        self.event(0x0E, &[&[1, a, b][..], answer].concat());
    }

    pub(super) fn status(&mut self, opcode: u16) {
        let [a, b] = opcode.to_le_bytes();
        self.event(0x0F, &[0, 1, a, b]);
    }

    pub(super) fn is_busy(&self) -> bool {
        self.busy
    }

    fn authenticated(&mut self, status: u8) {
        self.event(0x06, &[status, HANDLE as u8, 0]);
    }

    fn pairs(&mut self) {
        if self.how.pairing_mode {
            // Another one each time
            let key = [self.authentications as u8; 16];
            self.how.key = Some(key);
            self.event(0x18, &[&wire()[..], &key, &[4]].concat());
            self.authenticated(0);
        } else {
            self.authenticated(status::PAIRING_NOT_ALLOWED);
        }
    }

    fn link_up(&mut self) {
        self.link = true;
        self.channels.clear();
        self.rx.clear();
        self.assembler = Assembler::default();
        self.event(0x03, &[&[0, HANDLE as u8, 0][..], &wire(), &[1, 0]].concat());
    }

    fn on_command(&mut self, opcode: u16, params: &[u8]) {
        self.commands.push(opcode);
        self.media_before.push(self.media);
        match opcode {
            // Create Connection
            0x0405 => {
                self.pages += 1;
                self.status(opcode);
                match self.how.pages.pop_front().unwrap_or(0) {
                    0 => self.link_up(),
                    // Nobody answers until the page is cancelled
                    0xFF => {}
                    s => self.event(0x03, &[&[s, 0, 0][..], &wire(), &[1, 0]].concat()),
                }
            }
            // Create Connection Cancel
            0x0408 => {
                self.complete(opcode, &[&[0][..], &wire()].concat());
                self.event(0x03, &[&[2, 0, 0][..], &wire(), &[1, 0]].concat());
            }
            // Accept Connection Request
            0x0409 => {
                self.status(opcode);
                self.link_up();
            }
            op if op >> 10 == 8 => self.on_le_command(op, params),
            0x0428 | 0x0406 if self.on_audio_command(opcode, params) => {}
            0x0406 if params[0] == earbud::HANDLE as u8 => self.on_earbud_link(opcode, params[2]),
            // Disconnect
            0x0406 => {
                self.status(opcode);
                self.link_down(status::LOCAL_HOST_TERMINATED);
            }
            // Authentication Requested
            0x0411 => {
                self.authentications += 1;
                self.status(opcode);
                match self.how.auth.pop_front() {
                    Some(s) => self.authenticated(s),
                    None => self.event(0x17, &wire()),
                }
            }
            // Link Key Request Reply
            0x040B => {
                self.complete(opcode, &[0]);
                let fits = self.how.key.is_some_and(|k| k[..] == params[6..22]);
                self.authenticated(if fits { 0 } else { status::AUTHENTICATION_FAILURE });
            }
            // ... Negative Reply, so they pair: IO Capability Request
            0x040C => {
                self.complete(opcode, &[0]);
                self.event(0x31, &wire());
            }
            // IO Capability Request Reply: User Confirmation Request
            0x042B => {
                self.complete(opcode, &[0]);
                match self.how.types_number {
                    // The PC has a display: User Passkey Notification
                    Some(number) if params[6] == 0 => {
                        self.event(0x3B, &[&wire()[..], &number.to_le_bytes()].concat());
                        self.pairs();
                    }
                    _ => self.event(0x33, &[&wire()[..], &[1, 0, 0, 0]].concat()),
                }
            }
            // User Confirmation Request Reply
            0x042C => {
                self.complete(opcode, &[0]);
                self.pairs();
            }
            // Set Connection Encryption
            0x0413 => {
                self.status(opcode);
                self.event(0x08, &[0, HANDLE as u8, 0, 1]);
            }
            // Inquiry: the headphones answer, without their name
            0x0401 => {
                self.status(opcode);
                self.event(0x22, &[&[1][..], &wire(), &[1, 0, 0x04, 0x04, 0x24, 0x34, 0x12, 0xD8]].concat());
                if !self.how.endless_inquiry {
                    self.event(0x01, &[0]);
                }
            }
            // Remote Name Request
            0x0419 => {
                self.status(opcode);
                self.event(0x07, &[&[0][..], &wire(), b"Fake\0"].concat());
            }
            0x1406 if let Some((mode, map)) = self.how.channels => {
                self.complete(opcode, &[&[0, HANDLE as u8, 0, mode][..], &map].concat());
            }
            0x0C1A => {
                self.scans.push(params[0]);
                self.complete(opcode, &[0]);
            }
            // QoS Setup: the values come back
            0x0807 => {
                self.qos.push(params[2..].to_vec());
                self.status(opcode);
                self.event(0x0D, &[&[self.how.refuses_qos][..], params].concat());
            }
            0x1408 => self.complete(opcode, &[0, HANDLE as u8, 0, self.how.key_size]),
            // A Realtek adapter, over USB with its firmware loaded: without
            // it is refused there
            0x1001 => {
                let version = if matches!(self.pc(), ToPc::Usb(_)) { [0x34, 0x12] } else { [0x61, 0x87] };
                let company = if self.how.company == 0 { 0x5D } else { self.how.company };
                self.complete(opcode, &[&[0, 9, 1, 0, 9][..], &company.to_le_bytes(), &version].concat());
            }
            // Read Encryption Key Size, and LE Audio's isochronous channels
            0x1002 => {
                let mut commands = [0; 64];
                // QoS Setup
                commands[4] = u8::from(!self.how.no_qos_setup) << 6;
                commands[20] = 1 << 4;
                commands[41] = 1 << 5;
                // Extended advertising
                commands[37] = if self.how.phone { 0xE0 } else { 0 };
                // Read AFH Channel Map
                commands[15] = u8::from(self.how.channels.is_some()) << 6;
                self.complete(opcode, &[&[0][..], &commands].concat());
            }
            0x1003 => {
                let le = if self.how.le { 0x40 } else { 0 };
                // Transparent SCO data, eSCO
                let (transparent, esco) = if self.how.sco { (0x08, 0x80) } else { (0, 0) };
                self.complete(opcode, &[0, 0, 0, transparent, esco, le, 0, 0x48, 0]);
            }
            0x1009 => {
                let own: Vec<u8> = ADAPTER.iter().rev().copied().collect();
                self.complete(opcode, &[&[0][..], &own].concat());
            }
            0x1005 => {
                let (len, packets) = if self.how.sco { (60, 8) } else { (0, 0) };
                self.complete(opcode, &[0, 0xFD, 0x03, len, 8, 0, packets, 0]);
            }
            _ => self.complete(opcode, &[0]),
        }
    }

    // ---- the headphones ----

    fn on_acl(&mut self, packet: &[u8]) {
        let (header, data) = AclHeader::parse(packet).unwrap();
        if header.handle == earbud::HANDLE {
            // A long frame comes in pieces
            let starts = header.boundary != Boundary::Continuing;
            assert_eq!(starts, self.le_rx.is_empty(), "a frame that was not finished, or a piece of none");
            self.le_rx.extend_from_slice(data);
            if self.le_rx.len() < 4 + usize::from(u16::from_le_bytes([self.le_rx[0], self.le_rx[1]])) {
                return;
            }
            let f = std::mem::take(&mut self.le_rx);
            let (cid, payload) = parse_frame(&f).unwrap();
            return self.on_earbud_frame(cid, payload);
        }
        if !self.link || header.handle != HANDLE {
            return;
        }
        if self.how.holds_credits {
            self.held += 1;
        } else {
            self.event(0x13, &[1, HANDLE as u8, 0, 1, 0]);
        }
        if header.boundary != Boundary::Continuing {
            self.rx.clear();
        }
        self.rx.extend_from_slice(data);
        let whole = 4 + usize::from(u16::from_le_bytes([self.rx[0], self.rx[1]]));
        if self.rx.len() < whole {
            return;
        }
        let f = std::mem::take(&mut self.rx);
        let (cid, payload) = parse_frame(&f).unwrap();
        if cid == CID_SIGNALING {
            for p in parse_signals(payload) {
                let Parsed::Signal { id, signal } = p else { panic!("not a signal: {p:?}") };
                self.on_signal(id, signal);
            }
            return;
        }
        let first = self.channels.iter().position(|c| c.psm == AVDTP);
        match self.channels.iter().position(|c| c.own == cid) {
            Some(i) if self.channels[i].psm == SDP => self.on_sdp(payload),
            Some(i) if Some(i) == first => self.on_avdtp(payload),
            Some(i) if self.channels[i].psm == headset::RFCOMM => self.on_rfcomm(payload),
            Some(i) if self.channels[i].psm == AVCTP => self.on_avrcp(payload),
            // A maker's own service: sends back what it gets
            Some(i) if self.channels[i].psm == VENDOR => self.send(self.channels[i].pc, payload),
            Some(i) if self.channels[i].psm == keyboard::INTERRUPT => self.to_keyboard.push(payload.to_vec()),
            Some(_) => {
                self.media += 1;
                self.last_media = payload[..payload.len().min(16)].to_vec();
            }
            None => {}
        }
    }

    pub(super) fn send(&mut self, cid: u16, payload: &[u8]) {
        self.send_to(HANDLE, cid, payload);
    }

    pub(super) fn send_to(&mut self, handle: u16, cid: u16, payload: &[u8]) {
        let f = frame(cid, payload);
        let header = AclHeader { handle, boundary: Boundary::FirstFlushable }.to_bytes(f.len() as u16);
        self.pc().deliver(2, &[&header[..], &f].concat());
    }

    fn signal(&mut self, id: u8, s: Signal) {
        self.send(CID_SIGNALING, &s.encode(id));
    }

    fn add_channel(&mut self, psm: u16, pc: u16) -> u16 {
        let own = self.channels.iter().map(|c| c.own).max().unwrap_or(0x7F) + 1;
        self.channels.push(Channel { psm, own, pc });
        own
    }

    fn configure_request(&mut self, dcid: u16) {
        self.signal(1, Signal::ConfigureRequest { dcid, flags: 0, options: vec![1, 2, 0x7F, 3] });
    }

    fn on_signal(&mut self, id: u8, s: Signal) {
        match s {
            Signal::ConnectionRequest { psm, scid } => {
                if self.how.ends_link > 0 {
                    self.how.ends_link -= 1;
                    return self.link_down(status::REMOTE_USER_TERMINATED);
                }
                if psm == AVDTP && self.how.refuses_a2dp > 0 {
                    self.how.refuses_a2dp -= 1;
                    return self.signal(id, Signal::ConnectionResponse { dcid: 0, scid, result: 4, status: 0 });
                }
                let own = self.add_channel(psm, scid);
                self.signal(id, Signal::ConnectionResponse { dcid: own, scid, result: 0, status: 0 });
                if psm == AVDTP && self.how.stays_silent > 0 {
                    self.how.stays_silent -= 1;
                    // Neither its own configuration nor an answer to ours
                    self.channels.last_mut().unwrap().psm = 0;
                } else {
                    self.configure_request(scid);
                }
                if psm == AVDTP && self.how.closes_a2dp > 0 {
                    self.how.closes_a2dp -= 1;
                    self.closes_signaling();
                }
            }
            Signal::ConnectionResponse { dcid, scid, result: 0, .. } => {
                if let Some(c) = self.channels.iter_mut().find(|c| c.own == scid) {
                    c.pc = dcid;
                    self.configure_request(dcid);
                }
            }
            Signal::ConfigureRequest { dcid, .. } => {
                if let Some(c) = self.channels.iter().find(|c| c.own == dcid && c.psm != 0) {
                    let scid = c.pc;
                    self.signal(id, Signal::ConfigureResponse { scid, flags: 0, result: 0, options: vec![] });
                }
            }
            Signal::DisconnectionRequest { dcid, scid } => {
                self.channels.retain(|c| c.own != dcid);
                self.signal(id, Signal::DisconnectionResponse { dcid, scid });
            }
            _ => {}
        }
    }

    /// Opens a channel to the PC
    pub fn opens(&mut self, psm: u16) {
        let scid = self.add_channel(psm, 0);
        self.signal(0x66, Signal::ConnectionRequest { psm, scid });
    }

    /// Whether the PC took the channel
    pub fn has_channel(&self, psm: u16) -> bool {
        self.channels.iter().any(|c| c.psm == psm && c.pc != 0)
    }

    pub(super) fn channel_to(&self, psm: u16) -> u16 {
        self.channels.iter().find(|c| c.psm == psm).expect("no such channel").pc
    }

    /// Lists an audio sink, with nothing said of it, or the microphone
    fn on_sdp(&mut self, payload: &[u8]) {
        let (transaction, _) = Pdu::parse(payload).unwrap();
        let mut record = vec![Element::U16(4), self.headset_protocols(payload)];
        record.extend(self.hid_record());
        let record = Element::Sequence(record);
        let part = Element::Sequence(vec![record]).to_bytes();
        let answer = Pdu::ServiceSearchAttributeResponse { part, continuation: vec![] };
        self.send(self.channel_to(SDP), &answer.encode(transaction));
    }

    /// Takes every volume, and says how loud it is when asked to
    fn on_avrcp(&mut self, payload: &[u8]) {
        let m = avctp::Assembler::default().push(payload).unwrap().unwrap();
        // Another profile's message is answered without a frame
        if m.invalid_profile {
            return;
        }
        let Body::Vendor { pdu, params } = Frame::parse(&m.payload).unwrap().body else { return };
        match pdu {
            _ if m.response => {}
            pdu::SET_ABSOLUTE_VOLUME => {
                self.volumes.push(params[0]);
                self.avrcp(m.label, true, &Frame::vendor(ctype::ACCEPTED, pdu, &params));
            }
            _ if !self.how.tells_volume => {}
            _ => {
                self.volume_label = m.label;
                let volume = self.turned.or(self.volumes.last().copied()).unwrap_or(60);
                self.avrcp(m.label, true, &Frame::vendor(ctype::INTERIM, pdu, &[params[0], volume]));
            }
        }
    }

    fn avrcp(&mut self, label: u8, response: bool, frame: &Frame) {
        let profile = avctp::PID_AVRCP;
        let m = avctp::Message { label, response, invalid_profile: false, profile, payload: frame.encode() };
        self.send(self.channel_to(AVCTP), &m.encode());
    }

    /// Turned louder or quieter on the headphones
    pub fn turns_volume(&mut self, volume: u8) {
        self.turned = Some(volume);
        let f = Frame::vendor(ctype::CHANGED, pdu::REGISTER_NOTIFICATION, &[0x0D, volume]);
        self.avrcp(self.volume_label, true, &f);
    }

    pub fn presses(&mut self, operation: u8) {
        for pressed in [true, false] {
            let body = Body::PassThrough { operation, pressed, data: vec![] };
            self.avrcp(9, false, &Frame { ctype: ctype::CONTROL, body });
        }
    }

    fn on_avdtp(&mut self, payload: &[u8]) {
        let Some(m) = self.assembler.push(payload).unwrap() else { return };
        if m.kind != MessageKind::Command {
            return;
        }
        self.signals.push(m.signal);
        let (mut kind, mut data) = (MessageKind::Accept, vec![]);
        match m.signal {
            // Endpoint 1 is free, 2 plays for a phone
            signal::DISCOVER => data = vec![1 << 2, 8, 2 << 2 | 2, 8],
            signal::GET_ALL_CAPABILITIES => {
                data = Capability::encode_all(&[
                    Capability::new(category::MEDIA_TRANSPORT),
                    Capability::audio_codec(0, &SBC_ALL),
                ]);
            }
            // Category 0: none in particular; Unsupported Configuration
            signal::SET_CONFIGURATION if self.how.refuses_config => {
                (kind, data) = (MessageKind::Reject, vec![0, 0x29]);
            }
            _ => {}
        }
        let cid = self.channel_to(AVDTP);
        for p in (Message { label: m.label, kind, signal: m.signal, data }).packets(48) {
            self.send(cid, &p);
        }
    }
}
