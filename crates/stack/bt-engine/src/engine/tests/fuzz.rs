//! A controller and a device that do anything: mostly what they should, now
//! and then cut short, changed, sent twice or made up. Whatever comes, the
//! engine neither panics nor talks without end.

use bt_proto::hci::iso::{self, CisRequest};
use bt_proto::l2cap::psm;
use bt_proto::sdp::{Record, attribute};
use bt_proto::{att, avctp, rfcomm, smp};
use proptest::collection::vec;
use proptest::prelude::*;

use super::*;
use crate::hci::tests::le_answer;
use crate::hfp::ScoPath;
use crate::inquiry::PagingHint;
use crate::iso::Connectable;
use crate::le::att::Operation;

/// The handles of the links: BR/EDR, LE, voice, isochronous
const LE: u16 = 0x40;
const SCO: u16 = 0x0C;
const CIS: u16 = 0x60;
const PEER: LeAddr = LeAddr { random: false, addr: A };
const SCAN: ScanTiming = ScanTiming { interval: 0x60, window: 0x30 };
const PARAMS: ConnectionParams = ConnectionParams { interval_min: 8, interval_max: 24, latency: 0, timeout: 500 };
/// What one step may set off: commands, packets and events
const MOST_WORK: usize = 5000;

/// What becomes of the next thing sent to the engine
#[derive(Debug, Clone)]
enum Bend {
    No,
    Lost,
    Twice,
    CutTo(usize),
    Byte(usize, u8),
    Longer(Vec<u8>),
    Instead(Vec<u8>),
}

#[derive(Debug, Clone)]
enum Step {
    /// Something this side is asked to do
    Ask(u8, u16),
    /// An event with arbitrary parameters behind a handle or an address
    Event(u8, u8, Vec<u8>),
    /// A frame on a channel in use, or on a fixed one
    Frame(usize, Vec<u8>),
    /// A valid message of a protocol, unasked
    Message(u8, u16),
    /// The device opens a channel
    Opens(u16),
    Packet(u16, Vec<u8>),
    Wait,
    Later(u16),
}

fn bytes(max: usize) -> impl Strategy<Value = Vec<u8>> {
    vec(any::<u8>(), 0..max)
}

fn bend() -> impl Strategy<Value = Bend> {
    prop_oneof![
        12 => Just(Bend::No),
        1 => Just(Bend::Lost),
        1 => Just(Bend::Twice),
        1 => (0usize..40).prop_map(Bend::CutTo),
        2 => (0usize..40, any::<u8>()).prop_map(|(i, v)| Bend::Byte(i, v)),
        1 => bytes(20).prop_map(Bend::Longer),
        1 => bytes(60).prop_map(Bend::Instead),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let codes = [3u8, 4, 5, 6, 8, 0x0C, 0x0E, 0x0F, 0x11, 0x12, 0x13, 0x17, 0x18, 0x2C, 0x30, 0x31, 0x33, 0x36, 0x3E];
    let psms = [psm::SDP, psm::RFCOMM, psm::HID_CONTROL, psm::HID_INTERRUPT, psm::AVCTP, psm::AVDTP, 0x1001];
    prop_oneof![
        5 => (0u8..40, any::<u16>()).prop_map(|(what, v)| Step::Ask(what, v)),
        2 => (prop_oneof![proptest::sample::select(codes.to_vec()), any::<u8>()], 0u8..6, bytes(40))
            .prop_map(|(code, form, rest)| Step::Event(code, form, rest)),
        2 => (0usize..12, bytes(80)).prop_map(|(i, data)| Step::Frame(i, data)),
        4 => (0u8..16, any::<u16>()).prop_map(|(what, v)| Step::Message(what, v)),
        1 => proptest::sample::select(psms.to_vec()).prop_map(Step::Opens),
        1 => (any::<u16>(), bytes(60)).prop_map(|(h, data)| Step::Packet(h, data)),
        2 => Just(Step::Wait),
        1 => any::<u16>().prop_map(Step::Later),
    ]
}

struct World {
    e: Engine,
    now: Time,
    /// Used one after the other, again and again
    bends: Vec<Bend>,
    turn: usize,
    /// Only once the controller is set up
    bending: bool,
    channels: Vec<Channel>,
    /// Channels so far: each has a number of its own
    opened: u16,
    rx: [AclRx; 2],
    /// Work done in this step
    work: usize,
}

impl World {
    fn new(bends: Vec<Bend>, badly_set_up: bool) -> World {
        let e = Engine::new(Config {
            local_name: "PC".into(),
            class_of_device: 0x200428,
            page_timeout: Duration::from_secs(20),
            pair_incoming: true,
            media_flush: Some(100 * MS),
            endpoints: vec![LocalEndpoint { codec_type: 0, info: vec![0xFF, 0xFF, 2, 53] }],
            le: true,
            battery: true,
            voice: true,
            hid: true,
            random: |b| b.fill(0x5A),
        });
        let mut w = World {
            e,
            now: Time::ZERO,
            bends,
            turn: 0,
            bending: badly_set_up,
            channels: Vec::new(),
            opened: 0,
            rx: Default::default(),
            work: 0,
        };
        w.e.start();
        w.e.set_cross_keys(true);
        w.run();
        w.bending = true;
        w
    }

    /// `packet` as it reaches the engine
    fn bent(&mut self, mut packet: Vec<u8>) -> Vec<Vec<u8>> {
        if !self.bending || self.bends.is_empty() {
            return vec![packet];
        }
        self.turn = (self.turn + 1) % self.bends.len();
        match &self.bends[self.turn] {
            Bend::No => {}
            Bend::Lost => return vec![],
            Bend::Twice => return vec![packet.clone(), packet],
            Bend::CutTo(n) => packet.truncate(*n),
            Bend::Byte(i, v) => {
                let len = packet.len().max(1);
                if let Some(b) = packet.get_mut(i % len) {
                    *b = *v;
                }
            }
            Bend::Longer(more) => packet.extend_from_slice(more),
            Bend::Instead(other) => packet = other.clone(),
        }
        vec![packet]
    }

    fn event(&mut self, code: u8, parts: &[&[u8]]) {
        for mut params in self.bent(parts.concat()) {
            params.truncate(255);
            self.e.handle_event(self.now, &[&[code, params.len() as u8][..], &params].concat());
        }
    }

    /// On the channel `cid` of the engine
    fn send(&mut self, handle: u16, cid: u16, payload: Vec<u8>) {
        for payload in self.bent(payload) {
            let f = frame(cid, &payload);
            let (first, second) = f.split_at(if f.len() > 20 { f.len() / 2 } else { f.len() });
            for (boundary, part) in [(Boundary::FirstFlushable, first), (Boundary::Continuing, second)] {
                if boundary == Boundary::FirstFlushable || !part.is_empty() {
                    let header = AclHeader { handle, boundary }.to_bytes(part.len() as u16);
                    self.e.handle_acl(self.now, &[&header[..], part].concat());
                }
            }
        }
    }

    fn signal(&mut self, id: u8, s: &Signal) {
        self.send(H, CID_SIGNALING, s.encode(id));
    }

    fn run(&mut self) {
        loop {
            self.work += 1;
            assert!(self.work < MOST_WORK, "no end");
            if let Some(e) = self.e.next_event() {
                match e {
                    Event::KeyNeeded { addr } => {
                        let key = self.turn.is_multiple_of(2).then_some([7; 16]);
                        self.e.link_key_reply(self.now, addr, key);
                    }
                    Event::Channel(AppEvent::Incoming { cid, handle, .. }) => {
                        self.e.answer_channel(self.now, handle, cid, (!self.turn.is_multiple_of(3)).then_some(77));
                    }
                    Event::Le(crate::le::Event::KeyAsked { handle, .. }) => {
                        self.e.le_key_reply(self.now, handle, self.turn.is_multiple_of(2).then_some([7; 16]));
                    }
                    e => drop(format!("{e:?}")),
                }
            } else if let Some(c) = self.e.next_command(self.now) {
                self.on_command(u16::from_le_bytes([c[0], c[1]]), &c[3..]);
            } else if let Some(p) = self.e.next_acl() {
                self.on_acl(&p);
            } else if let Some(p) = self.e.next_iso() {
                self.event(0x13, &[&[1, p[0], p[1] & 0x0F, 1, 0]]);
            } else {
                return;
            }
        }
    }

    fn on_command(&mut self, opcode: u16, params: &[u8]) {
        let op = opcode.to_le_bytes();
        let (h, le) = ([H as u8, 0], [LE as u8, 0]);
        let done: &[u8] = &[1, op[0], op[1], 0];
        let started = matches!(opcode >> 10, 1 | 2) && !matches!(opcode, 0x040B..=0x040E | 0x042B..=0x0434)
            || matches!(opcode, 0x200D | 0x2043 | 0x2013 | 0x2016 | 0x2019 | 0x2064 | 0x2066 | 0x2068 | 0x206A);
        if started {
            self.event(0x0F, &[&[0, 1], &op]);
        }
        match opcode {
            0x0401 => {
                self.event(0x22, &[&[1], &WIRE, &[1, 0, 4, 4, 0x24, 0, 0, 0xC4]]);
                self.event(0x01, &[&[0]]);
            }
            0x0405 | 0x0409 => {
                self.channels.clear();
                self.event(0x03, &[&[0], &h, &WIRE, &[1, 0]]);
            }
            0x0406 => {
                let handle = [params[0], params[1]];
                self.event(0x05, &[&[0], &handle, &[0x16]]);
            }
            0x0411 => self.event(0x17, &[&WIRE]),
            0x040B => {
                self.event(0x0E, &[done, &WIRE]);
                self.event(0x06, &[&[0], &h]);
            }
            0x040C => {
                self.event(0x0E, &[done, &WIRE]);
                self.event(0x31, &[&WIRE]);
            }
            0x0413 => self.event(0x08, &[&[0], &h, &[2]]),
            0x0419 => self.event(0x07, &[&[0], &WIRE, b"Buds\0"]),
            0x041B => self.event(0x0B, &[&[0], &h, &[0xFF; 8]]),
            0x041D => self.event(0x0C, &[&[0], &h, &[9, 0x5D, 0, 1, 0]]),
            0x0428 | 0x043D | 0x0429 => {
                self.event(0x2C, &[&[0, SCO as u8, 0], &WIRE, &[2, 12, 2, 60, 0, 60, 0, 3]]);
            }
            0x042B => {
                self.event(0x0E, &[done, &WIRE]);
                self.event(0x33, &[&WIRE, &[1, 0, 0, 0]]);
            }
            0x042C => {
                self.event(0x0E, &[done, &WIRE]);
                self.event(0x18, &[&WIRE, &[9; 16], &[8]]);
                self.event(0x36, &[&[0], &WIRE]);
                self.event(0x06, &[&[0], &h]);
            }
            0x080B => self.event(0x12, &[&[0], &WIRE, &[0]]),
            0x200D | 0x2043 => self.event(0x3E, &[&[1, 0], &le, &[0, 0], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]),
            0x2013 => self.event(0x3E, &[&[3, 0], &le, &[24, 0, 0, 0, 0xF4, 1]]),
            0x2016 => self.event(0x3E, &[&[4, 0], &le, &[0xFF; 8]]),
            0x2019 => self.event(0x08, &[&[0], &le, &[1]]),
            0x2062 => self.event(0x0E, &[done, &[params[0], 1, CIS as u8, 0]]),
            0x2064 | 0x2066 => {
                self.event(0x3E, &[&[0x19, 0, CIS as u8, 0], &[1; 27]]);
            }
            0x2068 => {
                let big = params[0];
                self.event(0x3E, &[&[0x1B, 0, big], &[1; 15], &[2, 0x70, 0, 0x71, 0]]);
            }
            0x206A => self.event(0x3E, &[&[0x1C, params[0], 0x16]]),
            0x2061 => self.event(0x0E, &[done, &[params[0], params[1], 1, 0, 0, 1, 0, 0, 0, 0, 0]]),
            0x206E => self.event(0x0E, &[done, &[params[0], params[1]]]),
            _ if started => {}
            _ => {
                let p = le_answer(opcode);
                self.event(0x0E, &[&done[..3], &p]);
            }
        }
    }

    fn on_acl(&mut self, packet: &[u8]) {
        let (head, data) = AclHeader::parse(packet).expect("a packet of the engine");
        self.event(0x13, &[&[1], &head.handle.to_le_bytes(), &[1, 0]]);
        let rx = &mut self.rx[usize::from(head.handle == LE)];
        let Ok(Some(f)) = rx.push(head.boundary, data) else { return };
        let (cid, payload) = parse_frame(&f).expect("a frame of the engine");
        if head.handle == LE {
            return self.on_le(cid, payload);
        }
        if cid == CID_SIGNALING {
            for p in parse_signals(payload) {
                let Parsed::Signal { id, signal } = p else { panic!("{p:?}") };
                self.on_signal(id, signal);
            }
            return;
        }
        let Some(c) = self.channels.iter().rfind(|c| c.own == cid) else { return };
        let (psm, to) = (c.psm, c.engine);
        match psm {
            psm::SDP => self.on_sdp(to, payload),
            psm::RFCOMM => self.on_rfcomm(to, payload),
            psm::AVDTP => self.on_avdtp(to, payload),
            psm::AVCTP => self.on_avctp(to, payload),
            _ => {}
        }
    }

    fn on_signal(&mut self, id: u8, s: Signal) {
        let config = vec![1, 2, 0x7F, 3];
        match s {
            Signal::ConnectionRequest { psm, scid } => {
                self.opened += 1;
                let own = 0x80 + self.opened;
                self.channels.push(Channel { psm, own, engine: scid });
                self.signal(id, &Signal::ConnectionResponse { dcid: own, scid, result: 0, status: 0 });
                self.signal(1, &Signal::ConfigureRequest { dcid: scid, flags: 0, options: config });
            }
            Signal::ConnectionResponse { dcid, scid, result: 0, .. } => {
                if let Some(c) = self.channels.iter_mut().rfind(|c| c.own == scid) {
                    c.engine = dcid;
                }
                self.signal(1, &Signal::ConfigureRequest { dcid, flags: 0, options: config });
            }
            Signal::ConfigureRequest { dcid, .. } => {
                let scid = self.channels.iter().rfind(|c| c.own == dcid).map_or(0x40, |c| c.engine);
                self.signal(id, &Signal::ConfigureResponse { scid, flags: 0, result: 0, options: vec![] });
            }
            Signal::DisconnectionRequest { dcid, scid } => {
                self.channels.retain(|c| c.own != dcid);
                self.signal(id, &Signal::DisconnectionResponse { dcid, scid });
            }
            Signal::InformationRequest { kind } => {
                let data = vec![0x82; if kind == 2 { 4 } else { 8 }];
                self.signal(id, &Signal::InformationResponse { kind, result: 0, data });
            }
            _ => {}
        }
    }

    fn on_sdp(&mut self, to: u16, payload: &[u8]) {
        let Ok((t, Pdu::ServiceSearchAttributeRequest { uuids, .. })) = Pdu::parse(payload) else { return };
        let record = if uuids == [uuid::HUMAN_INTERFACE_DEVICE] {
            hid_record()
        } else if uuids == [uuid::AUDIO_SINK] {
            sdp::a2dp_source_record(1).select(&[(4, 9)])
        } else {
            let rfcomm = Element::Sequence(vec![Element::Uuid(uuid::RFCOMM), Element::U8(7)]);
            let list = Element::Sequence(vec![rfcomm]);
            Record(vec![(attribute::PROTOCOL_DESCRIPTOR_LIST, list)]).select(&[(0, 0xFFFF)])
        };
        let part = Element::Sequence(vec![record]).to_bytes();
        self.send(H, to, Pdu::ServiceSearchAttributeResponse { part, continuation: vec![] }.encode(t));
    }

    fn on_rfcomm(&mut self, to: u16, payload: &[u8]) {
        use rfcomm::{FLOW_AGREED, Frame, Kind, Message, Parsed};
        let Ok(f) = Frame::parse(payload, true) else { return };
        // The engine began the session, or the device did: both try
        let initiator = !f.cr;
        let answer = |kind| Frame { cr: f.cr, ..Frame::new(initiator, kind, f.dlci) };
        match f.kind {
            Kind::Sabm | Kind::Disc => self.send(H, to, answer(Kind::Ua).encode()),
            Kind::Uih if f.dlci == 0 => {
                let Ok(Parsed::Message { command: true, message }) = Message::parse(&f.data) else { return };
                let message = match message {
                    Message::Parameters(p) => Message::Parameters(rfcomm::Parameters { flow: FLOW_AGREED, ..p }),
                    m => m,
                };
                let mut frame = answer(Kind::Uih);
                frame.data = message.encode(false);
                self.send(H, to, frame.encode());
            }
            // A command for each answer, but not without end
            Kind::Uih if !f.data.is_empty() && self.work < MOST_WORK / 10 => {
                let mut frame = answer(Kind::Uih);
                (frame.credits, frame.poll) = (Some(5), true);
                frame.data = HANDS_FREE[self.turn % HANDS_FREE.len()].to_vec();
                self.send(H, to, frame.encode());
            }
            _ => {}
        }
    }

    fn on_avdtp(&mut self, to: u16, payload: &[u8]) {
        let Ok(Some(m)) = Assembler::default().push(payload) else { return };
        if m.kind != MessageKind::Command {
            return;
        }
        let data = match m.signal {
            signal::DISCOVER => vec![1 << 2, 8],
            signal::GET_ALL_CAPABILITIES => Capability::encode_all(&[
                Capability::new(category::MEDIA_TRANSPORT),
                Capability::audio_codec(0, &[0xFF, 0xFF, 2, 53]),
                Capability::new(category::DELAY_REPORTING),
            ]),
            _ => vec![],
        };
        for p in (Message { label: m.label, kind: MessageKind::Accept, signal: m.signal, data }).packets(48) {
            self.send(H, to, p);
        }
    }

    fn on_avctp(&mut self, to: u16, payload: &[u8]) {
        let Ok(Some(m)) = avctp::Assembler::default().push(payload) else { return };
        if m.response {
            return;
        }
        let Ok(f) = Frame::parse(&m.payload) else { return };
        let (kind, body) = match f.body {
            Body::Vendor { pdu, .. } => {
                let params = match pdu {
                    pdu::GET_CAPABILITIES => vec![3, 2, 1, 13],
                    pdu::REGISTER_NOTIFICATION => vec![13, 40],
                    _ => vec![40],
                };
                let kind = if pdu == pdu::REGISTER_NOTIFICATION { ctype::INTERIM } else { ctype::STABLE };
                (kind, Body::Vendor { pdu, params })
            }
            body => (ctype::ACCEPTED, body),
        };
        let payload = Frame { ctype: kind, body }.encode();
        self.send(H, to, avctp::Message { response: true, payload, ..m }.encode());
    }

    fn on_le(&mut self, cid: u16, payload: &[u8]) {
        match (cid, payload) {
            (att::CID, [op, rest @ ..]) => {
                let answer: &[u8] = match op {
                    0x02 => &[0x03, 100, 0],
                    0x04 => &[0x05, 1, 4, 0, 2, 0x29],
                    0x08 => match rest {
                        [1, ..] => &[0x09, 7, 2, 0, 0x1A, 3, 0, 0x37, 0x2A],
                        _ => &[0x01, 0x08, 3, 0, 0x0A],
                    },
                    0x10 => match rest {
                        [1, ..] => &[0x11, 6, 1, 0, 9, 0, 0x12, 0x18],
                        _ => &[0x01, 0x10, 9, 0, 0x0A],
                    },
                    0x0A => &[0x0B; 100],
                    0x0C => &[0x0D, 1, 2],
                    0x12 => &[0x13],
                    0x16 => &[&[0x17][..], rest].concat(),
                    0x18 => &[0x19],
                    _ => return,
                };
                self.send(LE, att::CID, answer.to_vec());
            }
            (6, _) => {
                let Ok(Some(m)) = smp::Message::parse(payload) else { return };
                for m in pairing_answers(&m) {
                    self.send(LE, 6, m.encode());
                }
            }
            _ => {}
        }
    }

    fn ask(&mut self, what: u8, v: u16) {
        let now = self.now;
        let ms = Duration::from_millis(u64::from(v));
        match what {
            0..=5 => self.e.connect(now, A),
            6 => self.e.disconnect(now, A),
            7 => self.e.release(now, A),
            8 | 9 => self.e.configure(now, A, stream()),
            10 | 11 => self.e.start_stream(now, A),
            12 => self.e.suspend_stream(now, A),
            13 => self.e.close_stream(now, A),
            14 => self.e.set_volume(now, A, v as u8 & 0x7F),
            15 => self.e.inquire(now, 8),
            16 => self.e.ask_name(now, A, PagingHint { repetition: 1, clock_offset: v }, ms),
            17 => self.e.open_channel(now, u32::from(v), A, Target::L2cap(0x1001)),
            18 => self.e.open_channel(now, u32::from(v), A, Target::Rfcomm(1 + v as u8 % 30)),
            19 => drop(self.e.listen(0x1001)),
            20 => self.e.query(now, u32::from(v), A, uuid::AUDIO_SINK, vec![(0, 0xFFFF)]),
            21 => {
                self.e.hid_set_devices(now, vec![A]);
                self.e.hid_connect(now, A);
            }
            22 => {
                self.e.set_sco_path(if v & 1 == 0 { ScoPath::Buffers } else { ScoPath::Isochronous });
                let _ = self.e.start_audio(now, Some(v as u8 % 4));
            }
            23 => drop(self.e.stop_audio(now)),
            24 => {
                let info = vec![0xFF, 0xFF, 2, 53];
                self.e.sink_on(now, vec![LocalEndpoint { codec_type: 0, info }], 0x240414, ms);
            }
            25 => self.e.sink_off(now),
            26 => self.e.le_scan(now, v & 1 == 0, SCAN),
            27..=29 => self.e.le_connect(now, PEER, SCAN, PARAMS, ms),
            30 => {
                self.e.le_accept(now, Connectable { set: 9, addr: A, interval: (0xA0, 0xF0), data: vec![2, 1, 6] });
                self.e.le_serve(true);
            }
            31 | 32 => self.e.le_pair(now, LE, v & 1 == 0),
            33 => self.e.le_encrypt(now, LE, [7; 16], v, [1; 8]),
            34 => {
                let (value, data) = (3, vec![7; usize::from(v % 300)]);
                let operation = match v % 6 {
                    0 | 1 => Operation::Discover,
                    2 => Operation::Read { value },
                    3 => Operation::ReadByType { start: 1, end: v, uuid: 0x2A37 },
                    4 => Operation::Write { value, data },
                    _ => Operation::Subscribe { value, end: 9, indicate: v & 1 == 0 },
                };
                self.e.le_gatt(now, LE, u32::from(v), operation);
            }
            35 => self.e.le_channels(now, |le| {
                le.open_channel(now, v, LE, 0x27);
                le.send_on(v, &[1; 200]);
            }),
            36 => self.e.iso(now, |iso| {
                let r = CisRequest { acl_handle: LE, cis_handle: CIS, cig_id: 1, cis_id: 1 };
                iso.accept(now, r);
                iso.send_sdu(CIS, v, &[3; 120]);
            }),
            37 => self.e.set_display(Some(A)),
            38 => self.e.ask_cross_keys(now, A),
            _ => {
                for n in 0..4u32 {
                    self.e.send_media(now, A, n * 128, false, true, &[5; 700]);
                }
                let _ = self.e.sco_packet(&[0; 60]);
                let _ = self.e.send_channel(now, 77, &[1; 40]);
            }
        }
    }

    /// Something valid nobody asked for
    fn message(&mut self, what: u8, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        let of = |w: &World, psm: u16| w.channels.iter().rfind(|c| c.psm == psm).map(|c| c.engine);
        match what {
            // Commands of AVDTP: every one, on an endpoint
            0..=3 => {
                let Some(to) = of(self, psm::AVDTP) else { return };
                let set = [&[1 << 2, 1 << 2, 1, 0, 7, 6, 0, 0][..], &SBC].concat();
                let data = if lo & 15 == 3 { set } else { vec![1 << 2, hi, lo] };
                let m = Message { label: 3, kind: MessageKind::Command, signal: lo & 15, data };
                for p in m.packets(48) {
                    self.send(H, to, p);
                }
            }
            4 => {
                let Some(to) = of(self, psm::AVCTP) else { return };
                let operation =
                    [operation::PLAY, operation::PAUSE, operation::VOLUME_UP, lo & 0x7F][usize::from(hi % 4)];
                let body = match lo % 3 {
                    0 => Body::PassThrough { operation, pressed: hi & 0x80 == 0, data: vec![] },
                    1 => Body::Vendor { pdu: 0x10 + hi % 0x50, params: vec![lo, 0, 0, 0, 0, 0, 0, 0, 0] },
                    _ => Body::UnitInfo,
                };
                let payload = Frame { ctype: hi % 4, body }.encode();
                let m = avctp::Message {
                    label: lo & 15,
                    response: false,
                    invalid_profile: false,
                    profile: 0x110E,
                    payload,
                };
                self.send(H, to, m.encode());
            }
            5 | 6 => {
                let Some(to) = of(self, psm::RFCOMM) else { return };
                let kinds = [rfcomm::Kind::Sabm, rfcomm::Kind::Disc, rfcomm::Kind::Uih, rfcomm::Kind::Uih];
                let mut f =
                    rfcomm::Frame::new(lo & 1 == 0, kinds[usize::from(hi % 4)], [0, 2, 14, 15][usize::from(lo % 4)]);
                f.data = HANDS_FREE[usize::from(hi) % HANDS_FREE.len()].to_vec();
                self.send(H, to, f.encode());
            }
            7 => {
                let Some(to) = of(self, psm::SDP) else { return };
                let (uuids, continuation) = (vec![uuid::L2CAP], if hi & 1 == 0 { vec![] } else { vec![lo, hi] });
                let ranges = vec![(0, 0xFFFF)];
                self.send(
                    H,
                    to,
                    Pdu::ServiceSearchAttributeRequest { uuids, max_bytes: v, ranges, continuation }.encode(1),
                );
            }
            8 => {
                let requests: [&[u8]; 6] = [
                    &[0x10, 1, 0, 0xFF, 0xFF, 0, 0x28],
                    &[0x02, lo, hi],
                    &[0x1D, 3, 0, 1],
                    &[0x1B, 3, 0, 1],
                    &[0x0C, lo, 0, hi, 0],
                    &[0x16, lo, 0, hi, hi, 1],
                ];
                self.send(LE, att::CID, requests[usize::from(hi % 6)].to_vec());
            }
            9 => {
                let f = smp::Features { io: 3, oob: 0, auth: lo, key_size: 16, initiator_keys: 7, responder_keys: 7 };
                let m = if hi & 1 == 0 { smp::Message::Request(f) } else { smp::Message::SecurityRequest { auth: lo } };
                self.send(if hi & 2 == 0 { LE } else { H }, if hi & 2 == 0 { 6 } else { 7 }, m.encode());
            }
            // The signaling of LE: a channel, credits, parameters
            10 => {
                let own = [&[0x14, lo, 10, 0, 0x27, 0], &[0x40 + hi % 4, 0, 200, 0, 100, 0, lo % 4, 0][..]].concat();
                let requests = [
                    own,
                    vec![0x15, lo, 10, 0, 0x40, 0, 200, 0, 100, 0, 2, 0, 0, 0],
                    vec![0x16, lo, 4, 0, 0x40, 0, lo, hi],
                ];
                self.send(LE, 5, requests[usize::from(hi % 3)].clone());
            }
            11 => self.event(0x04, &[&WIRE, &[4, 4, 0x24, [1, 2, 0][usize::from(lo % 3)]]]),
            12 => self.event(0x3E, &[&[0x1A], &LE.to_le_bytes(), &CIS.to_le_bytes(), &[1, 1]]),
            13 => {
                let h = iso::IsoHeader { handle: CIS, fragment: iso::Fragment::Complete };
                self.e.handle_iso(self.now, &h.packet(Some((v, 40)), &[2; 40]));
                self.e.handle_sco(&[SCO as u8, 0, 3, lo, hi, 0]);
            }
            _ => self.event(0x05, &[&[0], &[H, LE, SCO, CIS][usize::from(lo % 4)].to_le_bytes(), &[hi]]),
        }
    }

    fn step(&mut self, step: &Step) {
        self.work = 0;
        match step {
            Step::Ask(what, v) => self.ask(*what, *v),
            Step::Event(code, form, rest) => {
                let head: Vec<u8> = match form {
                    0 => [&[0, H as u8, 0][..], &WIRE].concat(),
                    1 => WIRE.to_vec(),
                    2 => [&[0][..], &WIRE].concat(),
                    3 => vec![0, LE as u8, 0],
                    4 => vec![1],
                    _ => vec![],
                };
                self.event(*code, &[&head, rest]);
            }
            Step::Frame(i, data) => {
                let fixed = [(H, 1), (H, 7), (LE, att::CID), (LE, 5), (LE, 6)];
                let used = self.channels.iter().map(|c| (H, c.engine));
                let all: Vec<_> = used.chain(fixed).collect();
                let (handle, cid) = all[i % all.len()];
                self.send(handle, cid, data.clone());
            }
            Step::Message(what, v) => self.message(*what, *v),
            Step::Opens(psm) => {
                self.opened += 1;
                let own = 0x80 + self.opened;
                self.channels.push(Channel { psm: *psm, own, engine: 0 });
                self.signal(0x55, &Signal::ConnectionRequest { psm: *psm, scid: own });
            }
            Step::Packet(h, data) => {
                let packet = [&h.to_le_bytes()[..], &(data.len() as u16).to_le_bytes(), data].concat();
                self.e.handle_acl(self.now, &packet);
                self.e.handle_iso(self.now, &packet);
                self.e.handle_sco(&packet);
            }
            Step::Wait => {
                if let Some(t) = self.e.next_timeout() {
                    self.now = self.now.max(t);
                    self.e.handle_timeout(self.now);
                }
            }
            Step::Later(ms) => {
                self.now += Duration::from_millis(u64::from(*ms));
                self.e.handle_timeout(self.now);
            }
        }
        self.run();
    }
}

const HANDS_FREE: [&[u8]; 9] = [
    b"AT+BRSF=1023\r",
    b"AT+BAC=1,2,3\r",
    b"AT+CIND=?\r",
    b"AT+CIND?\r",
    b"AT+CMER=3,0,0,1\r",
    b"AT+CHLD=?\r",
    b"AT+BIND=1,2\rAT+BIND=?\rAT+BIND?\r",
    b"AT+BCC\rAT+BCS=2\r",
    b"AT+VGS=9\rAT+BIEV=2,85\rAT+IPHONEACCEV=1,1,6\r",
];

/// What a responder says to a message of a pairing: valid as far as it can
/// be without keys of its own
fn pairing_answers(m: &smp::Message) -> Vec<smp::Message> {
    use smp::Message::*;
    // The generator of the curve: a public key as good as any
    const X: [u8; 32] = [
        0x6B, 0x17, 0xD1, 0xF2, 0xE1, 0x2C, 0x42, 0x47, 0xF8, 0xBC, 0xE6, 0xE5, 0x63, 0xA4, 0x40, 0xF2, 0x77, 0x03,
        0x7D, 0x81, 0x2D, 0xEB, 0x33, 0xA0, 0xF4, 0xA1, 0x39, 0x45, 0xD8, 0x98, 0xC2, 0x96,
    ];
    const Y: [u8; 32] = [
        0x4F, 0xE3, 0x42, 0xE2, 0xFE, 0x1A, 0x7F, 0x9B, 0x8E, 0xE7, 0xEB, 0x4A, 0x7C, 0x0F, 0x9E, 0x16, 0x2B, 0xCE,
        0x33, 0x57, 0x6B, 0x31, 0x5E, 0xCE, 0xCB, 0xB6, 0x40, 0x68, 0x37, 0xBF, 0x51, 0xF5,
    ];
    match m {
        Request(f) => vec![Response(*f)],
        PublicKey(..) => vec![PublicKey(X, Y), Confirm([1; 16])],
        Confirm(_) => vec![Confirm([1; 16])],
        Random(_) => vec![Random([2; 16])],
        DhKeyCheck(_) => vec![DhKeyCheck([3; 16])],
        _ => vec![],
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn devices_and_controllers_that_do_anything(
        bends in vec(bend(), 0..60),
        badly_set_up in proptest::bool::weighted(0.1),
        first in proptest::option::weighted(0.8, 0u8..2),
        steps in vec(step(), 0..60),
    ) {
        let mut w = World::new(bends, badly_set_up);
        // Mostly on a link
        if let Some(le) = first {
            w.step(&Step::Ask(if le == 1 { 27 } else { 0 }, 1000));
        }
        for s in &steps {
            w.step(s);
        }
    }
}
