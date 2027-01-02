//! The whole engine against a controller and a pair of headphones made of
//! bt-proto's codecs, which do what the test tells them to

use bt_proto::avctp;
use bt_proto::avdtp::{Assembler, Capability, Message, MessageKind, category, signal};
use bt_proto::avrcp::{Body, Frame, ctype, operation, pdu};
use bt_proto::hci::{Boundary, status};
use bt_proto::l2cap::{CID_SIGNALING, Parsed, Signal, frame, parse_frame, parse_signals};
use bt_proto::rtp;
use bt_proto::sdp::{Element, Pdu, uuid};

mod fuzz;
mod hid;
mod le;

use self::hid::hid_record;
use super::*;
use crate::avdtp::{Failure, Step};
use crate::hci::tests::answer;

const A: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 2]);
const WIRE: [u8; 6] = [2, 0, 0, 0xD0, 0xA2, 0];
const H: u16 = 0x0B;
const SBC: [u8; 4] = [0x21, 0x15, 2, 53];
const MS: Duration = Duration::from_millis(1);

/// How the headphones and the controller behave
#[derive(Default, Clone)]
struct Traits {
    /// The page's status
    page: u8,
    /// Authentication's status
    auth: u8,
    /// Packets are not reported completed until told
    hold_credits: bool,
    /// The SDP query finds nothing
    no_sink: bool,
    /// Nothing is answered on L2CAP until the link is encrypted
    deaf_before_encryption: bool,
    /// The signaling channel is accepted and never configured
    never_configures: bool,
    /// L2CAP, SDP or AVDTP requests answered before the link breaks
    breaks_after: Option<u32>,
    /// Nothing is answered any more, the link stays
    silent: bool,
    /// Endpoints listed
    seps: u8,
    /// No keyboards and mice
    no_hid: bool,
    /// The control channel is refused
    no_avrcp: bool,
}

struct Channel {
    psm: u16,
    /// Its number here (the engine's name for the remote end), and the
    /// engine's
    own: u16,
    engine: u16,
}

struct Sim {
    e: Engine,
    now: Time,
    t: Traits,
    events: Vec<Event>,
    links: Vec<Event>,
    commands: Vec<u16>,
    /// The scans turned on, each time that is set after bring-up
    scans: Vec<u8>,
    encrypted: bool,
    up: bool,
    channels: Vec<Channel>,
    rx: AclRx,
    assembler: Assembler,
    /// Media packets received, and whether the ACL starts were flushable
    media: Vec<Vec<u8>>,
    flushable: Vec<(bool, bool)>,
    /// The most data in one ACL packet
    longest: usize,
    held: u16,
    answered: u32,
    /// AVDTP commands seen
    signals: Vec<u8>,
    /// AVRCP messages, which the test answers itself
    avrcp: Vec<avctp::Message>,
    /// Results of refused channels, and HID messages by PSM
    refused: Vec<u16>,
    hid: Vec<(u16, Vec<u8>)>,
}

impl Sim {
    fn new(t: Traits) -> Sim {
        let mut s = Sim {
            e: Engine::new(Config {
                local_name: "PC".into(),
                class_of_device: 0x200428,
                page_timeout: 20 * 1000 * MS,
                pair_incoming: false,
                media_flush: Some(100 * MS),
                endpoints: vec![LocalEndpoint { codec_type: 0, info: vec![0xFF, 0xFF, 2, 53] }],
                le: true,
                battery: false,
                voice: false,
                hid: !t.no_hid,
                random: |b| b.fill(0x5A),
            }),
            now: Time::ZERO,
            t: Traits { seps: t.seps.max(1), ..t },
            events: Vec::new(),
            links: Vec::new(),
            commands: Vec::new(),
            scans: Vec::new(),
            encrypted: false,
            up: false,
            channels: Vec::new(),
            rx: AclRx::default(),
            assembler: Assembler::default(),
            media: Vec::new(),
            flushable: Vec::new(),
            longest: 0,
            held: 0,
            answered: 0,
            signals: Vec::new(),
            avrcp: Vec::new(),
            refused: Vec::new(),
            hid: Vec::new(),
        };
        s.e.start();
        s.run();
        s.scans.clear();
        assert!(matches!(s.take()[..], [Event::Ready(_)]));
        s
    }

    /// What a user of the headphones waits for; what is told of the link on
    /// the way goes to `links`
    fn take(&mut self) -> Vec<Event> {
        let (links, rest) = std::mem::take(&mut self.events).into_iter().partition(|e| {
            matches!(
                e,
                Event::LinkUp { .. }
                    | Event::LinkDown { .. }
                    | Event::PageFailed { .. }
                    | Event::Encrypted { .. }
                    | Event::RoleChanged { .. }
                    | Event::Signaling { .. }
                    | Event::DroppingLink { .. }
                    | Event::Note { .. }
                    | Event::Avrcp { .. }
                    | Event::Detail { .. }
            )
        });
        self.links = links;
        rest
    }

    fn event(&mut self, code: u8, params: &[u8]) {
        let mut p = vec![code, params.len() as u8];
        p.extend_from_slice(params);
        self.e.handle_event(self.now, &p);
    }

    fn with_addr(&mut self, code: u8, before: &[u8], after: &[u8]) {
        self.event(code, &[before, &WIRE, after].concat());
    }

    /// Lets both ends talk until neither has anything to say
    fn run(&mut self) {
        loop {
            while let Some(e) = self.e.next_event() {
                if let Event::KeyNeeded { addr } = e {
                    self.e.link_key_reply(self.now, addr, None);
                }
                self.events.push(e);
            }
            if let Some(c) = self.e.next_command(self.now) {
                self.on_command(u16::from_le_bytes([c[0], c[1]]), &c[3..]);
            } else if let Some(p) = self.e.next_acl() {
                self.on_acl(&p);
            } else {
                return;
            }
        }
    }

    /// Lets the time pass up to the engine's next timeout
    fn wait(&mut self) {
        self.now = self.e.next_timeout().expect("nothing to wait for");
        self.e.handle_timeout(self.now);
        self.run();
    }

    fn status(&mut self, opcode: u16, status: u8) {
        let [a, b] = opcode.to_le_bytes();
        self.event(0x0F, &[status, 1, a, b]);
    }

    fn on_command(&mut self, opcode: u16, params: &[u8]) {
        self.commands.push(opcode);
        let [a, b] = opcode.to_le_bytes();
        let h = [H as u8, 0];
        match opcode {
            0x0405 => {
                self.status(opcode, 0);
                if self.t.page == 0 {
                    self.link_up(0x03);
                } else {
                    self.with_addr(0x03, &[self.t.page, 0, 0], &[1, 0]);
                }
            }
            0x0406 => {
                self.status(opcode, 0);
                self.link_down(status::LOCAL_HOST_TERMINATED);
            }
            0x0411 => {
                self.status(opcode, 0);
                self.with_addr(0x17, &[], &[]);
            }
            0x040C => {
                self.event(0x0E, &[1, a, b, 0]);
                self.with_addr(0x31, &[], &[]);
            }
            0x042B => {
                self.event(0x0E, &[1, a, b, 0]);
                self.with_addr(0x33, &[], &[1, 0, 0, 0]);
            }
            0x042C => {
                self.event(0x0E, &[1, a, b, 0]);
                self.with_addr(0x18, &[], &[&[9; 16][..], &[4]].concat());
                self.event(0x06, &[self.t.auth, h[0], h[1]]);
            }
            0x0413 => {
                self.status(opcode, 0);
                self.encrypted = true;
                self.event(0x08, &[0, h[0], h[1], 1]);
            }
            0x0409 => self.status(opcode, 0),
            0x0C1A => {
                self.scans.push(params[0]);
                self.event(0x0E, &[1, a, b, 0]);
            }
            _ => {
                let mut p = vec![1, a, b];
                p.extend(answer(opcode));
                self.event(0x0E, &p);
            }
        }
    }

    fn link_up(&mut self, code: u8) {
        self.up = true;
        self.encrypted = false;
        self.channels.clear();
        self.with_addr(code, &[0, H as u8, 0], &[1, 0]);
    }

    fn link_down(&mut self, reason: u8) {
        if std::mem::take(&mut self.up) {
            self.event(0x05, &[0, H as u8, 0, reason]);
        }
    }

    fn complete(&mut self, n: u16) {
        self.event(0x13, &[1, H as u8, 0, n as u8, 0]);
    }

    fn on_acl(&mut self, packet: &[u8]) {
        let (h, data) = AclHeader::parse(packet).unwrap();
        assert_eq!((h.handle, self.up), (H, true));
        self.longest = self.longest.max(data.len());
        if self.t.hold_credits {
            self.held += 1;
        } else {
            self.complete(1);
        }
        let Some(f) = self.rx.push(h.boundary, data).unwrap() else { return };
        let (cid, payload) = parse_frame(&f).unwrap();
        let media = self.channels.iter().rposition(|c| c.psm == 0x19).filter(|i| *i > 0);
        let is_media = media.is_some_and(|i| self.channels[i].own == cid && self.avdtp_channels() == 2);
        if h.boundary != Boundary::Continuing {
            self.flushable.push((is_media, h.boundary == Boundary::FirstFlushable));
        }
        if is_media {
            self.media.push(payload.to_vec());
            return;
        }
        if self.t.deaf_before_encryption && !self.encrypted {
            return;
        }
        self.answered += 1;
        if self.t.silent {
            return;
        }
        if self.t.breaks_after.is_some_and(|n| self.answered > n) {
            return self.link_down(status::CONNECTION_TIMEOUT);
        }
        let payload = payload.to_vec();
        if cid == CID_SIGNALING {
            for p in parse_signals(&payload) {
                let Parsed::Signal { id, signal } = p else { panic!() };
                self.on_signal(id, signal);
            }
        } else if self.channels.iter().any(|c| c.own == cid && c.psm == 1) {
            self.on_sdp(&payload);
        } else if self.channels.iter().any(|c| c.own == cid && c.psm == 0x17) {
            self.on_avctp(&payload);
        } else if let Some(c) = self.channels.iter().find(|c| c.own == cid && matches!(c.psm, 0x11 | 0x13)) {
            self.hid.push((c.psm, payload));
        } else {
            self.on_avdtp(&payload);
        }
    }

    fn avdtp_channels(&self) -> usize {
        self.channels.iter().filter(|c| c.psm == 0x19).count()
    }

    fn send(&mut self, cid: u16, payload: &[u8]) {
        let f = frame(cid, payload);
        // In two parts, so that reassembly takes part
        let cut = f.len() / 2;
        for (boundary, part) in [(Boundary::FirstFlushable, &f[..cut]), (Boundary::Continuing, &f[cut..])] {
            let header = AclHeader { handle: H, boundary }.to_bytes(part.len() as u16);
            self.e.handle_acl(self.now, &[&header[..], part].concat());
        }
    }

    fn signal(&mut self, id: u8, s: Signal) {
        self.send(CID_SIGNALING, &s.encode(id));
    }

    /// Opens a channel from the headphones' side
    fn opens(&mut self, psm: u16) {
        let own = 0x80 + self.channels.len() as u16;
        self.channels.push(Channel { psm, own, engine: 0 });
        self.signal(0x55, Signal::ConnectionRequest { psm, scid: own });
        self.run();
    }

    fn on_signal(&mut self, id: u8, s: Signal) {
        match s {
            Signal::ConnectionRequest { psm: psm::AVCTP, scid } if self.t.no_avrcp => {
                self.signal(id, Signal::ConnectionResponse { dcid: 0, scid, result: 2, status: 0 });
            }
            Signal::ConnectionRequest { psm, scid } => {
                let own = 0x80 + self.channels.len() as u16;
                self.channels.push(Channel { psm, own, engine: scid });
                self.signal(id, Signal::ConnectionResponse { dcid: own, scid, result: 0, status: 0 });
                if !(self.t.never_configures && psm == 0x19) {
                    self.signal(1, Signal::ConfigureRequest { dcid: scid, flags: 0, options: vec![1, 2, 0x7F, 3] });
                }
            }
            Signal::ConnectionResponse { dcid, scid, result: 0, .. } => {
                self.channels.iter_mut().find(|c| c.own == scid).unwrap().engine = dcid;
                self.signal(1, Signal::ConfigureRequest { dcid, flags: 0, options: vec![1, 2, 0x7F, 3] });
            }
            Signal::ConnectionResponse { scid, result, .. } if result != 1 => {
                self.channels.retain(|c| c.own != scid);
                self.refused.push(result);
            }
            Signal::ConfigureRequest { dcid, .. } => {
                let c = self.channels.iter().find(|c| c.own == dcid).unwrap();
                if !(self.t.never_configures && c.psm == 0x19) {
                    let scid = c.engine;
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

    fn on_sdp(&mut self, payload: &[u8]) {
        let (t, pdu) = Pdu::parse(payload).unwrap();
        let Pdu::ServiceSearchAttributeRequest { uuids, continuation, .. } = pdu else { panic!() };
        let record = if uuids == [uuid::HUMAN_INTERFACE_DEVICE] {
            hid_record()
        } else {
            assert_eq!(uuids, [uuid::AUDIO_SINK]);
            sdp::a2dp_source_record(1).select(&[(4, 9)])
        };
        let all = Element::Sequence(if self.t.no_sink { vec![] } else { vec![record] }).to_bytes();
        // In two parts
        let half = all.len() / 2;
        let (part, continuation) = match continuation[..] {
            [] => (all[..half].to_vec(), vec![7]),
            [7] => (all[half..].to_vec(), vec![]),
            _ => panic!(),
        };
        let cid = self.channels.iter().find(|c| c.psm == 1).unwrap().engine;
        self.send(cid, &Pdu::ServiceSearchAttributeResponse { part, continuation }.encode(t));
    }

    fn avdtp(&mut self, m: Message) {
        let cid = self.channels.iter().find(|c| c.psm == 0x19).unwrap().engine;
        for p in m.packets(48) {
            self.send(cid, &p);
        }
    }

    /// A command from the headphones
    fn commands(&mut self, signal: u8, data: &[u8]) {
        self.avdtp(Message { label: 3, kind: MessageKind::Command, signal, data: data.to_vec() });
        self.run();
    }

    fn on_avdtp(&mut self, payload: &[u8]) {
        let Some(m) = self.assembler.push(payload).unwrap() else { return };
        if m.kind != MessageKind::Command {
            assert_eq!(m.kind, MessageKind::Accept, "{m:?}");
            return;
        }
        self.signals.push(m.signal);
        let data = match m.signal {
            signal::DISCOVER => (1..=self.t.seps).flat_map(|s| [s << 2, 8]).collect(),
            signal::GET_ALL_CAPABILITIES => Capability::encode_all(&[
                Capability::new(category::MEDIA_TRANSPORT),
                Capability::audio_codec(0, &[0xFF, 0xFF, 2, 53]),
            ]),
            _ => vec![],
        };
        self.avdtp(Message { label: m.label, kind: MessageKind::Accept, signal: m.signal, data });
    }

    fn on_avctp(&mut self, payload: &[u8]) {
        self.avrcp.push(avctp::Assembler::default().push(payload).unwrap().unwrap());
    }

    fn avctp(&mut self, label: u8, response: bool, frame: Frame) {
        let cid = self.channels.iter().find(|c| c.psm == 0x17).unwrap().engine;
        let profile = avctp::PID_AVRCP;
        let m = avctp::Message { label, response, invalid_profile: false, profile, payload: frame.encode() };
        self.send(cid, &m.encode());
        self.run();
    }

    /// The last AVRCP messages, read
    fn take_avrcp(&mut self) -> Vec<(u8, bool, Frame)> {
        let read = |m: avctp::Message| (m.label, m.response, Frame::parse(&m.payload).unwrap());
        std::mem::take(&mut self.avrcp).into_iter().map(read).collect()
    }

    fn take_avrcp_events(&mut self) -> Vec<AvrcpEvent> {
        self.take();
        let event = |e: &Event| match e {
            Event::Avrcp { addr: A, event } => Some(*event),
            _ => None,
        };
        self.links.iter().filter_map(event).collect()
    }

    fn connected(t: Traits) -> Sim {
        let mut s = Sim::new(t);
        s.e.connect(s.now, A);
        s.run();
        let events = s.take();
        assert!(matches!(events.last(), Some(Event::Connected { .. })), "{events:?}");
        s
    }

    fn streaming(t: Traits) -> Sim {
        let mut s = Sim::connected(t);
        s.e.configure(s.now, A, stream());
        s.run();
        let opened = SessionEvent::Opened { config: stream(), mtu: 895, by_device: false };
        assert_eq!(s.take(), [Event::Stream { addr: A, event: opened }]);
        s.e.start_stream(s.now, A);
        s.run();
        assert_eq!(s.take(), [stream_event(SessionEvent::Started { by_device: false })]);
        s
    }

    fn media(&mut self, n: u8) -> bool {
        self.e.send_media(self.now, A, 128 * u32::from(n), false, true, &[n; 600])
    }
}

fn stream() -> StreamConfig {
    StreamConfig { local_seid: 1, remote_seid: 1, codec_type: 0, info: SBC.to_vec(), delay_reporting: false }
}

fn stream_event(event: SessionEvent) -> Event {
    Event::Stream { addr: A, event }
}

fn failed(failure: ConnectFailure) -> Event {
    Event::ConnectFailed { addr: A, failure }
}

fn disconnected(reason: u8) -> Event {
    Event::Disconnected { addr: A, reason }
}

#[test]
fn from_the_page_to_the_last_packet() {
    let mut s = Sim::new(Traits { deaf_before_encryption: true, seps: 18, ..Traits::default() });
    s.e.connect(s.now, A);
    s.run();
    let events = s.take();
    let [Event::KeyNeeded { addr: A }, Event::KeyCreated { key, key_type: 4, .. }, Event::Connected { endpoints, .. }] =
        &events[..]
    else {
        panic!("{events:?}")
    };
    assert_eq!((key, endpoints.len()), (&[9; 16], 18));
    // The flush timeout: 100 ms are 160 slots
    assert!(s.commands.contains(&0x0C28));
    s.e.configure(s.now, A, stream());
    s.run();
    s.e.start_stream(s.now, A);
    s.run();
    s.take();
    assert!(s.e.media_ready(A));
    for n in 0..20 {
        assert!(s.media(n));
        s.run();
    }
    assert_eq!(s.media.len(), 20);
    for (n, p) in s.media.iter().enumerate() {
        let n = n as u8;
        let header =
            rtp::Header { marker: false, payload_type: 96, sequence: n.into(), timestamp: 128 * u32::from(n), ssrc: 1 };
        assert_eq!(p[..], [&header.to_bytes()[..], &[n; 600]].concat());
    }
    // Only audio may be flushed
    assert!(s.flushable.iter().all(|(media, flushable)| media == flushable));
    s.e.suspend_stream(s.now, A);
    s.e.close_stream(s.now, A);
    s.e.disconnect(s.now, A);
    s.run();
    let events = s.take();
    assert_eq!(events.last(), Some(&disconnected(status::LOCAL_HOST_TERMINATED)));
    assert!(s.channels.is_empty(), "closed one by one before the link");
    assert_eq!(s.e.next_timeout(), None);
}

#[test]
fn the_link_is_told_of_step_by_step() {
    let mut s = Sim::connected(Traits::default());
    let up = Event::LinkUp { addr: A, handle: H, by_device: false };
    let note = |note| Event::Note { addr: A, note };
    let encrypted = Event::Encrypted { addr: A, key_size: Some(16), aes_ccm: false };
    let secured = [note(Note::Authenticated(0)), note(Note::Encryption { status: 0, on: true }), encrypted];
    assert_eq!(s.links[..2], [up, note(Note::SecuresFirst)]);
    assert_eq!(s.links[2..5], secured);
    assert!(matches!(s.links[5], Event::Signaling { handle: H, .. }));
    let completed = s.e.controller_packets(A);
    assert!(completed.0 == 0 && completed.1 > 5);
    // The link's end comes before what follows from it
    s.link_down(status::CONNECTION_TIMEOUT);
    s.run();
    let down = Event::LinkDown { addr: A, handle: H, reason: 8, completed: completed.1 };
    s.events.retain(|e| !matches!(e, Event::Avrcp { .. }));
    assert_eq!(s.events, [down, disconnected(8)]);
    s.take();
    s.t.page = status::PAGE_TIMEOUT;
    s.e.connect(s.now, A);
    s.run();
    assert_eq!(s.events, [Event::PageFailed { addr: A, status: 4 }, failed(ConnectFailure::NoAnswer)]);
    s.take();
    s.e.probe();
    s.e.set_afh_channels([0xFF; 10]);
    s.run();
    assert_eq!(s.take(), [Event::Probed, Event::ChannelsAnswered { status: 0 }]);
    assert_eq!(s.commands.last(), Some(&0x0C3F));
    s.e.set_afh_channels([0; 10]);
    assert!(s.e.next_command(s.now).is_some());
    s.status(0x0C3F, status::UNSUPPORTED_PARAMETER);
    s.run();
    assert_eq!(s.take(), [Event::ChannelsAnswered { status: 0x11 }]);
}

#[test]
fn a_chip_makers_command_is_sent_and_its_end_told() {
    let ended = |status| Event::CommandAnswered { opcode: 0xFD98, status };
    let mut s = Sim::new(Traits::default());
    s.e.send_command(0xFD98, vec![0x56, 1]);
    s.run();
    assert_eq!((s.take(), s.commands.last()), (vec![ended(Some(0))], Some(&0xFD98)));
    // Refused, then left unanswered, more often than a dead controller's
    // commands are
    s.e.send_command(0xFD98, vec![0x56, 1]);
    assert_eq!(s.e.next_command(s.now), Some(vec![0x98, 0xFD, 2, 0x56, 1]));
    s.status(0xFD98, status::UNKNOWN_COMMAND);
    s.run();
    assert_eq!(s.take(), [ended(Some(1))]);
    for _ in 0..4 {
        s.e.send_command(0xFD98, vec![0x56, 1]);
        assert!(s.e.next_command(s.now).is_some());
        s.wait();
        assert_eq!(s.take(), [ended(None)]);
    }
    s.e.probe();
    s.run();
    assert_eq!(s.take(), [Event::Probed]);
}

const OTHER: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 3]);

/// A stream that needs the time of page scan, and what was sent for it since
fn quiet(t: Traits) -> Sim {
    let mut s = Sim::streaming(Traits { no_hid: true, ..t });
    s.e.set_quiet_scan(true);
    s.run();
    s
}

fn page_scans(s: &mut Sim) -> Vec<bool> {
    let on = |e| match e {
        Event::PageScan { on } => Some(on),
        _ => None,
    };
    s.take().into_iter().filter_map(on).collect()
}

#[test]
fn page_scan_is_off_while_a_busy_stream_plays() {
    let s = Sim::streaming(Traits { no_hid: true, ..Traits::default() });
    assert_eq!(s.scans, []);
    let mut s = quiet(s.t.clone());
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![false], vec![0]));
    s.e.suspend_stream(s.now, A);
    s.run();
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![true], vec![2]));
    s.e.start_stream(s.now, A);
    s.run();
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![false], vec![0]));
    // A light stream comes next
    s.e.set_quiet_scan(false);
    s.run();
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![true], vec![2]));
    s.e.set_quiet_scan(true);
    s.run();
    s.take();
    // The headphones have to be able to come back
    s.link_down(status::CONNECTION_TIMEOUT);
    s.run();
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![true], vec![0, 2]));
}

#[test]
fn page_scan_stays_on_for_what_needs_it() {
    // Keyboards and mice
    let mut s = Sim::streaming(Traits::default());
    s.e.set_quiet_scan(true);
    s.run();
    assert_eq!(s.scans, []);
    // Headphones beside the stream's
    let mut s = quiet(Traits::default());
    s.e.set_beside(OTHER, Some(false));
    s.run();
    assert_eq!(s.scans, [0, 2]);
    s.e.set_beside(OTHER, None);
    s.run();
    assert_eq!(std::mem::take(&mut s.scans), [0, 2, 0]);
    // This PC as a speaker, which devices find for a while
    page_scans(&mut s);
    s.e.sink_on(s.now, vec![], 0x240414, 1000 * MS);
    s.run();
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![true], vec![3]));
    s.now += 1001 * MS;
    s.e.handle_timeout(s.now);
    s.run();
    assert_eq!(std::mem::take(&mut s.scans), [2]);
    s.e.sink_off(s.now);
    s.run();
    assert_eq!((page_scans(&mut s), std::mem::take(&mut s.scans)), (vec![false], vec![0]));
}

#[test]
fn each_start_asks_for_a_short_poll_interval() {
    let asked = |s: &mut Sim| std::mem::take(&mut s.commands).iter().filter(|&&c| c == 0x0807).count();
    let again = |s: &mut Sim| {
        s.e.suspend_stream(s.now, A);
        s.run();
        s.e.start_stream(s.now, A);
        s.run();
        asked(s)
    };
    let mut s = Sim::streaming(Traits::default());
    assert_eq!((asked(&mut s), again(&mut s)), (0, 0));
    s.e.set_short_poll(true);
    assert_eq!(again(&mut s), 1);
    s.take();
    s.event(0x0D, &[&[0, H as u8, 0][..], &[0; 18]].concat());
    s.run();
    s.take();
    assert_eq!(s.links.last(), Some(&Event::Detail { addr: A, detail: Detail::ShortPoll(0) }));
    // Headphones beside the stream's
    s.e.set_beside(A, Some(false));
    assert_eq!(again(&mut s), 0);
    s.e.set_beside(A, None);
    assert_eq!(again(&mut s), 1);
    // They are the central now: theirs to decide
    s.with_addr(0x12, &[0], &[1]);
    assert_eq!(again(&mut s), 0);
}

#[test]
fn a_link_the_device_does_not_use_can_be_ended() {
    let mut s = Sim::new(Traits::default());
    s.link_up(0x03);
    s.run();
    s.e.disconnect(s.now, A);
    s.run();
    assert_eq!(s.take(), []);
    let told = [&s.links[0], &s.links[1], &s.links[2]];
    assert!(matches!(
        told,
        [Event::LinkUp { by_device: true, .. }, Event::DroppingLink { .. }, Event::LinkDown { .. }]
    ));
    assert!(!s.up);
}

#[test]
fn headphones_turned_off_say_so_themselves() {
    for ends_the_link in [true, false] {
        let mut s = Sim::streaming(Traits::default());
        let c = s.channels.iter().position(|c| c.psm == 0x19).unwrap();
        let c = s.channels.remove(c);
        s.signal(9, Signal::DisconnectionRequest { dcid: c.engine, scid: c.own });
        s.run();
        assert!(s.up);
        if ends_the_link {
            s.link_down(status::REMOTE_POWER_OFF);
            s.run();
        }
        while s.up {
            s.wait();
        }
        assert!(s.now <= 5 * 1000 * MS);
        let reason = if ends_the_link { status::REMOTE_POWER_OFF } else { status::LOCAL_HOST_TERMINATED };
        assert_eq!(s.take().last(), Some(&disconnected(reason)));
    }
}

#[test]
fn a_whole_teardown_closes_the_stream_first() {
    let mut s = Sim::streaming(Traits::default());
    s.e.disconnect(s.now, A);
    s.run();
    assert_eq!(
        s.take(),
        [stream_event(SessionEvent::Closed { by_device: false }), disconnected(status::LOCAL_HOST_TERMINATED)]
    );
    assert_eq!(s.signals.last(), Some(&signal::CLOSE));
}

#[test]
fn a_release_keeps_the_link_for_the_next_connection() {
    let mut s = Sim::streaming(Traits::default());
    s.e.release(s.now, A);
    s.run();
    let released = Event::Released { addr: A };
    assert_eq!(s.take(), [stream_event(SessionEvent::Closed { by_device: false }), released]);
    assert!(s.up && s.channels.is_empty());
    let pages = |s: &Sim| s.commands.iter().filter(|&&c| c == 0x0405).count();
    let before = pages(&s);
    s.e.connect(s.now, A);
    s.run();
    assert!(matches!(s.take()[..], [Event::Connected { .. }]) && pages(&s) == before);
    // The link goes as well when asked for meanwhile, or later
    s.e.release(s.now, A);
    s.e.disconnect(s.now, A);
    s.run();
    assert_eq!(s.take(), [Event::Released { addr: A }, disconnected(status::LOCAL_HOST_TERMINATED)]);
    let mut s = Sim::connected(Traits::default());
    s.e.release(s.now, A);
    s.run();
    s.e.release(s.now, A);
    s.e.disconnect(s.now, A);
    s.run();
    assert_eq!(s.take(), [Event::Released { addr: A }, Event::Released { addr: A }]);
    assert!(!s.up && s.e.next_timeout().is_none_or(|t| t <= s.now + STALE_TIME));
}

#[test]
fn a_release_nobody_confirms_drops_the_link() {
    let mut s = Sim::streaming(Traits::default());
    s.t.silent = true;
    s.e.release(s.now, A);
    s.run();
    while s.up {
        s.wait();
    }
    assert!(s.now <= 8 * 1000 * MS);
    let released = Event::Released { addr: A };
    assert!(s.take().contains(&released) && s.links.contains(&Event::Note { addr: A, note: Note::Silent }));
}

#[test]
fn suspend_waits_for_the_audio() {
    let mut s = Sim::streaming(Traits::default());
    s.t.hold_credits = true;
    for n in 0..10 {
        assert!(s.media(n));
    }
    s.e.suspend_stream(s.now, A);
    s.run();
    // Eight buffers, and no SUSPEND before the rest is out
    assert_eq!((s.media.len(), s.held), (8, 8));
    assert!(!s.e.media_ready(A) && !s.media(99));
    assert_eq!(s.signals.last(), Some(&signal::START));
    s.t.hold_credits = false;
    s.complete(8);
    s.run();
    assert_eq!(s.media.len(), 10);
    assert_eq!(s.take(), [stream_event(SessionEvent::Suspended { by_device: false })]);
}

#[test]
fn a_stuck_link_does_not_hold_the_suspend_for_ever() {
    let mut s = Sim::streaming(Traits::default());
    s.t.hold_credits = true;
    for n in 0..10 {
        s.media(n);
    }
    s.e.suspend_stream(s.now, A);
    s.run();
    s.wait();
    assert_eq!(s.now, 1000 * MS);
    // The SUSPEND itself finds no room either
    s.complete(1);
    s.t.hold_credits = false;
    s.run();
    assert_eq!(s.take(), [stream_event(SessionEvent::Suspended { by_device: false })]);
    assert_eq!(s.media.len(), 8);
}

#[test]
fn connects_that_fail() {
    let cases = [
        (Traits { page: status::PAGE_TIMEOUT, ..Traits::default() }, ConnectFailure::NoAnswer),
        (Traits { page: 0x0D, ..Traits::default() }, ConnectFailure::Link(0x0D)),
        (Traits { auth: 5, ..Traits::default() }, ConnectFailure::Security(5)),
        (Traits { no_sink: true, ..Traits::default() }, ConnectFailure::NotASink),
    ];
    for (t, failure) in cases {
        let mut s = Sim::new(t);
        s.e.connect(s.now, A);
        s.run();
        assert_eq!(s.take().last(), Some(&failed(failure)));
        // The link is dropped, and the next connect starts afresh
        assert!(!s.up);
        s.t = Traits { seps: 1, ..Traits::default() };
        s.e.connect(s.now, A);
        s.run();
        assert!(matches!(s.take().last(), Some(Event::Connected { .. })));
    }
    let mut s = Sim::new(Traits { never_configures: true, ..Traits::default() });
    s.e.connect(s.now, A);
    s.run();
    s.take();
    s.wait();
    assert_eq!((s.now, s.take()), (4000 * MS, vec![failed(ConnectFailure::Stalled)]));
}

#[test]
fn the_link_breaks_at_every_step() {
    let mut connected = 0;
    for n in 0..40 {
        let mut s = Sim::new(Traits { breaks_after: Some(n), seps: 2, ..Traits::default() });
        s.e.connect(s.now, A);
        s.run();
        let mut events = s.take();
        if matches!(events.last(), Some(Event::Connected { .. })) {
            connected += 1;
            s.e.configure(s.now, A, stream());
            s.run();
            s.e.start_stream(s.now, A);
            s.run();
            s.e.disconnect(s.now, A);
            s.run();
            events = s.take();
            // Before the start, if it broke that early
            assert_eq!(events.iter().filter(|e| matches!(e, Event::Disconnected { .. })).count(), 1, "{n}");
        } else if let [.., Event::Connected { .. }, last] = &events[..] {
            // While AVRCP was opening
            assert_eq!(last, &disconnected(8), "{n}");
        } else {
            assert_eq!(events.last(), Some(&failed(ConnectFailure::Link(8))), "{n}");
        }
        assert_eq!(s.e.next_timeout(), None, "{n}");
        // And it all works again
        s.t.breaks_after = None;
        s.e.connect(s.now, A);
        s.run();
        assert!(matches!(s.take().last(), Some(Event::Connected { .. })), "{n}");
    }
    assert!((5..35).contains(&connected), "{connected}");
}

#[test]
fn the_device_connects_and_plays_by_itself() {
    let mut s = Sim::new(Traits::default());
    s.with_addr(0x04, &[], &[0x04, 0x04, 0x24, 1]);
    s.run();
    s.link_up(0x03);
    s.run();
    assert_eq!(s.take(), []);
    // The device encrypts, its request having come first
    s.opens(0x19);
    assert_eq!(s.take(), []);
    s.event(0x08, &[0, H as u8, 0, 1]);
    s.run();
    // It is asked nothing at once: it may not listen yet
    assert_eq!((s.take(), s.signals.len()), (vec![], 0));
    s.wait();
    assert_eq!(s.now, 100 * MS);
    let events = s.take();
    assert!(matches!(&events[..], [Event::Connected { by_device: true, endpoints, .. }] if endpoints.len() == 1));
    s.commands(signal::SET_CONFIGURATION, &[4, 4, 1, 0, 7, 6, 0, 0, 0x21, 0x15, 2, 53]);
    s.commands(signal::OPEN, &[4]);
    s.opens(0x19);
    s.commands(signal::START, &[4]);
    assert_eq!(
        s.take(),
        [
            stream_event(SessionEvent::Opened { config: stream(), mtu: 895, by_device: true }),
            stream_event(SessionEvent::Started { by_device: true })
        ]
    );
    // The same asked for by this side: it is there
    let commands = s.signals.len();
    s.e.configure(s.now, A, stream());
    s.e.start_stream(s.now, A);
    s.run();
    let opened = SessionEvent::Opened { config: stream(), mtu: 895, by_device: false };
    assert_eq!(s.take(), [stream_event(opened), stream_event(SessionEvent::Started { by_device: false })]);
    assert_eq!(s.signals.len(), commands);
    assert!(s.media(1));
    s.run();
    assert_eq!(s.media.len(), 1);
    // The device is the central until asked to give that up
    assert_eq!(s.e.role(A), Some(Role::Peripheral));
    assert!(s.e.follow_clock(s.now, A) && !s.e.follow_clock(s.now, A));
    s.run();
    assert_eq!(s.commands.last(), Some(&0x080B));
    s.with_addr(0x12, &[0], &[0]);
    assert_eq!(s.e.role(A), Some(Role::Central));
    s.link_down(status::REMOTE_USER_TERMINATED);
    s.run();
    assert_eq!(s.take(), [disconnected(status::REMOTE_USER_TERMINATED)]);
    assert!(!s.media(1));
}

#[test]
fn data_before_its_link_is_kept() {
    let mut s = Sim::new(Traits::default());
    let f = frame(CID_SIGNALING, &Signal::EchoRequest { data: vec![] }.encode(9));
    let header = AclHeader { handle: H, boundary: Boundary::FirstFlushable }.to_bytes(f.len() as u16);
    s.e.handle_acl(s.now, &[&header[..], &f].concat());
    s.link_up(0x03);
    let answer = s.e.next_acl().unwrap();
    assert_eq!(answer[8..], Signal::EchoResponse { data: vec![] }.encode(9));
}

impl Sim {
    /// An echo request on a link the headphones have; over USB it may come
    /// at any time
    fn echo(&mut self, id: u8) {
        self.send(CID_SIGNALING, &Signal::EchoRequest { data: vec![] }.encode(id));
    }
}

#[test]
fn data_no_link_is_announced_for_is_dropped_in_time() {
    let mut s = Sim::new(Traits::default());
    s.echo(9);
    // Two packets: the time runs from the first
    assert_eq!(s.e.next_timeout(), Some(200 * MS));
    s.now = 200 * MS;
    s.e.handle_timeout(s.now);
    assert_eq!((s.e.unclaimed(), s.e.next_timeout()), (2, None));
    s.link_up(0x03);
    assert_eq!(s.e.next_acl(), None);
    // And no more than so much of it
    let mut s = Sim::new(Traits::default());
    for n in 0..20 {
        s.echo(n);
    }
    assert_eq!(s.e.unclaimed(), 8);
}

#[test]
fn data_after_the_end_of_its_link_is_not_the_next_links() {
    let mut s = Sim::connected(Traits::default());
    s.link_down(status::REMOTE_USER_TERMINATED);
    s.run();
    s.take();
    s.echo(9);
    assert_eq!((s.e.unclaimed(), s.e.next_timeout()), (2, None));
    // The same handle again, whose first data comes early
    s.now += 60 * MS;
    s.echo(10);
    s.link_up(0x03);
    let answer = s.e.next_acl().unwrap();
    assert_eq!(answer[8..], Signal::EchoResponse { data: vec![] }.encode(10));
    assert_eq!((s.e.next_acl(), s.e.unclaimed()), (None, 2));
}

#[test]
fn a_channel_asked_for_before_the_encryption_is_told_waits_for_it() {
    let mut s = Sim::new(Traits::default());
    s.link_up(0x03);
    s.run();
    let results = |s: &mut Sim| -> Vec<u16> {
        let packets: Vec<_> = std::iter::from_fn(|| s.e.next_acl()).collect();
        let signals = packets.iter().flat_map(|p| parse_signals(&p[8..]));
        let result = |p| match p {
            Parsed::Signal { signal: Signal::ConnectionResponse { result, .. }, .. } => Some(result),
            _ => None,
        };
        signals.filter_map(result).collect()
    };
    // This side authenticates; the device's request overtakes the event
    s.e.connect(s.now, A);
    assert!(s.e.next_command(s.now).is_some());
    s.signal(0x55, Signal::ConnectionRequest { psm: 0x19, scid: 0x80 });
    assert_eq!(results(&mut s), [1], "pending");
    // Encrypted, with a key of a size not known yet
    s.event(0x08, &[0, H as u8, 0, 1]);
    assert_eq!(results(&mut s), []);
    s.event(0x0E, &[1, 0x08, 0x14, 0, H as u8, 0, 16]);
    // Read Encryption Key Size goes out only now
    assert_eq!(s.e.next_command(s.now).map(|c| c[..2].to_vec()), Some(vec![0x08, 0x14]));
    s.event(0x0E, &[1, 0x08, 0x14, 0, H as u8, 0, 16]);
    assert_eq!(results(&mut s), [0], "accepted");
}

#[test]
fn a_connect_can_be_taken_back_and_asked_for_twice() {
    let mut s = Sim::new(Traits::default());
    s.e.connect(s.now, A);
    s.e.disconnect(s.now, A);
    // The page went out before the cancel, the link is up at once
    s.run();
    assert_eq!(s.take(), [failed(ConnectFailure::Cancelled)]);
    assert!(!s.up);
    s.e.connect(s.now, A);
    s.e.connect(s.now, A);
    s.run();
    assert_eq!(s.take().iter().filter(|e| matches!(e, Event::Connected { .. })).count(), 1);
    // Connected already: told again
    s.e.connect(s.now, A);
    s.run();
    assert!(matches!(s.take()[..], [Event::Connected { .. }]));
    // While it goes down: once it is
    s.e.disconnect(s.now, A);
    s.e.connect(s.now, A);
    s.run();
    let events = s.take();
    assert!(matches!(events[0], Event::Disconnected { .. }));
    assert!(matches!(events.last(), Some(Event::Connected { .. })), "{events:?}");
}

#[test]
fn stream_commands_without_a_connection() {
    let mut s = Sim::new(Traits::default());
    s.e.configure(s.now, A, stream());
    s.e.start_stream(s.now, A);
    s.e.suspend_stream(s.now, A);
    s.e.close_stream(s.now, A);
    s.e.disconnect(s.now, A);
    s.run();
    let bad = |step| stream_event(SessionEvent::Failed(step, Failure::BadState));
    let closed = stream_event(SessionEvent::Closed { by_device: false });
    assert_eq!(s.take(), [bad(Step::Configure), bad(Step::Start), bad(Step::Suspend), closed]);
}

#[test]
fn packets_stay_below_the_transports_limit_too() {
    for (limit, used) in [(None, 1021), (Some(1023), 1021), (Some(300), 300)] {
        let mut s = Sim::new(Traits::default());
        s.e.set_max_acl_payload(limit);
        s.e.start();
        s.run();
        let [Event::Ready(info)] = &s.take()[..] else { panic!() };
        assert_eq!(info.acl_len, used);
        s.e.connect(s.now, A);
        s.run();
        s.e.configure(s.now, A, stream());
        s.run();
        s.e.start_stream(s.now, A);
        s.run();
        for n in 0..3 {
            assert!(s.media(n));
            s.run();
        }
        assert_eq!((s.media.len(), s.media[2].len()), (3, 612), "whole again at the headphones");
        // The whole frame, or the limit
        assert_eq!(s.longest, usize::from(used).min(616));
    }
}

#[test]
fn a_dead_controller_is_told_once() {
    let mut s = Sim::streaming(Traits::default());
    s.event(0x10, &[1]);
    s.event(0x10, &[1]);
    s.run();
    assert!(matches!(s.take()[..], [Event::Failed(_)]));
    assert_eq!(s.e.next_command(s.now), None);
}

fn volume(v: u8) -> Frame {
    Frame::vendor(ctype::CONTROL, pdu::SET_ABSOLUTE_VOLUME, &[v])
}

#[test]
fn the_volume_goes_both_ways() {
    let mut s = Sim::new(Traits::default());
    s.e.set_restore_volume(Some(30));
    s.e.connect(s.now, A);
    s.run();
    let events = s.take_avrcp_events();
    let [AvrcpEvent::Connected { .. }, AvrcpEvent::VolumeSent { volume: 30, restored: true }] = events[..] else {
        panic!("{events:?}")
    };
    let register = Frame::vendor(ctype::NOTIFY, pdu::REGISTER_NOTIFICATION, &[0x0D, 0, 0, 0, 0]);
    let sent = s.take_avrcp();
    let [(l1, false, a), (l2, false, b)] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((a, b), (&volume(30), &register));
    // The volume from before the command is not told
    let interim = |v| Frame::vendor(ctype::INTERIM, pdu::REGISTER_NOTIFICATION, &[0x0D, v]);
    s.avctp(*l2, true, interim(80));
    // Of those asked for meanwhile the last counts
    s.e.set_volume(s.now, A, 40);
    s.e.set_volume(s.now, A, 200);
    s.run();
    assert_eq!((s.take_avrcp_events(), s.take_avrcp()), (vec![], vec![]));
    s.avctp(*l1, true, Frame::vendor(ctype::ACCEPTED, pdu::SET_ABSOLUTE_VOLUME, &[31]));
    let events = [AvrcpEvent::VolumeConfirmed(31), AvrcpEvent::VolumeSent { volume: 127, restored: false }];
    assert_eq!(s.take_avrcp_events(), events);
    assert_eq!(s.take_avrcp()[0].2, volume(127));
    // Without an answer the next one goes out all the same
    s.e.set_volume(s.now, A, 50);
    s.wait();
    assert_eq!((s.now, s.take_avrcp()[0].2.clone()), (1000 * MS, volume(50)));
    // The user turns it: told, and asked for again
    s.avctp(*l2, true, Frame::vendor(ctype::CHANGED, pdu::REGISTER_NOTIFICATION, &[0x0D, 70]));
    assert_eq!(s.take_avrcp_events().last(), Some(&AvrcpEvent::Volume(70)));
    let sent = s.take_avrcp();
    assert!(matches!(&sent[..], [(l, false, f)] if l != l2 && *f == register), "{sent:?}");
    // The next connection starts with that
    s.e.disconnect(s.now, A);
    s.run();
    assert!(matches!(s.take_avrcp_events()[..], [AvrcpEvent::Disconnected { .. }]));
    assert_eq!(s.e.next_timeout(), None);
    s.e.connect(s.now, A);
    s.run();
    assert_eq!(s.take_avrcp()[0].2, volume(70));
}

#[test]
fn a_refused_control_channel_is_told() {
    let mut s = Sim::new(Traits { no_avrcp: true, ..Default::default() });
    s.e.connect(s.now, A);
    s.run();
    assert_eq!(s.take_avrcp_events(), [AvrcpEvent::Failed(l2cap::CloseReason::Refused(2))]);
    // One that goes with its link failed nothing
    let mut s = Sim::new(Traits { silent: true, ..Default::default() });
    s.e.connect(s.now, A);
    s.run();
    s.link_down(status::CONNECTION_TIMEOUT);
    s.run();
    assert_eq!(s.take_avrcp_events(), []);
}

#[test]
fn headphones_without_absolute_volume_say_so() {
    let mut s = Sim::connected(Traits::default());
    let sent = s.take_avrcp();
    let [(l, false, f)] = &sent[..] else { panic!("{sent:?}") };
    s.avctp(*l, true, Frame { ctype: ctype::NOT_IMPLEMENTED, ..f.clone() });
    assert_eq!(s.e.avrcp.next_timeout(), None);
    s.take();
    s.e.set_volume(s.now, A, 5);
    s.run();
    let l = s.take_avrcp()[0].0;
    s.avctp(l, true, Frame::vendor(ctype::REJECTED, pdu::SET_ABSOLUTE_VOLUME, &[0]));
    assert_eq!(s.take_avrcp_events().last(), Some(&AvrcpEvent::VolumeRefused(None)));
}

#[test]
fn buttons_and_what_they_go_by() {
    let mut s = Sim::connected(Traits::default());
    s.take();
    s.take_avrcp();
    let button =
        |ctype, pressed| Frame { ctype, body: Body::PassThrough { operation: operation::PLAY, pressed, data: vec![] } };
    for pressed in [true, false] {
        s.avctp(4, false, button(ctype::CONTROL, pressed));
        assert_eq!(s.take_avrcp(), [(4, true, button(ctype::ACCEPTED, pressed))]);
        assert_eq!(s.take_avrcp_events(), [AvrcpEvent::Button { operation: operation::PLAY, pressed }]);
    }
    // The playback status: told at once, and once more at its next change
    let status = |ctype, v| Frame::vendor(ctype, pdu::REGISTER_NOTIFICATION, &[1, v]);
    s.avctp(5, false, Frame::vendor(ctype::NOTIFY, pdu::REGISTER_NOTIFICATION, &[1, 0, 0, 0, 0]));
    assert_eq!(s.take_avrcp(), [(5, true, status(ctype::INTERIM, 0))]);
    for _ in 0..2 {
        s.e.set_playback_status(s.now, PlaybackStatus::Playing);
    }
    s.e.set_playback_status(s.now, PlaybackStatus::Paused);
    s.run();
    assert_eq!(s.take_avrcp(), [(5, true, status(ctype::CHANGED, 1))]);
    // What it asks for, and what the answer starts with
    let asks: [(u8, &[u8], u8, &[u8]); 7] = [
        (0x10, &[2], ctype::STABLE, &[2, 1, 0, 0x19, 0x58]),
        (0x10, &[3], ctype::STABLE, &[3, 1, 1]),
        (0x30, &[], ctype::STABLE, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 2]),
        (0x20, &[0; 9], ctype::STABLE, &[1, 0, 0, 0, 1]),
        (0x31, &[2, 0, 0, 0, 0], ctype::REJECTED, &[1]),
        (0x20, &[], ctype::REJECTED, &[1]),
        (0x77, &[], ctype::REJECTED, &[0]),
    ];
    for (pdu, params, answer, start) in asks {
        s.avctp(6, false, Frame::vendor(ctype::STATUS, pdu, params));
        let got = s.take_avrcp();
        let [(6, true, Frame { ctype, body: Body::Vendor { pdu: p, params } })] = &got[..] else { panic!("{got:?}") };
        assert_eq!((*p, *ctype, params.starts_with(start)), (pdu, answer, true), "{got:?}");
    }
    // Another profile, and a frame of another kind
    let cid = s.channels.iter().find(|c| c.psm == 0x17).unwrap().engine;
    s.send(cid, &[0x70, 0x12, 0x34, 1]);
    s.run();
    let answer = s.avrcp.pop().unwrap();
    assert_eq!((answer.label, answer.response, answer.invalid_profile), (7, true, true));
    s.avctp(8, false, Frame { ctype: ctype::STATUS, body: Body::Other(vec![0x48, 0x02, 9]) });
    assert_eq!(s.take_avrcp()[0].2.ctype, ctype::NOT_IMPLEMENTED);
}

#[test]
fn a_control_channel_of_the_devices_own_is_used() {
    // Both open one at the same time: the first one open stays
    let mut s = Sim::new(Traits::default());
    s.link_up(0x03);
    s.run();
    s.event(0x08, &[0, H as u8, 0, 1]);
    s.run();
    s.opens(0x17);
    s.opens(0x17);
    assert!(matches!(s.take_avrcp_events()[..], [AvrcpEvent::Connected { .. }]));
    // The second one is refused; and none is opened from here
    s.e.connect(s.now, A);
    s.run();
    assert!(matches!(s.take()[..], [Event::Connected { .. }]));
    assert!(!s.links.iter().any(|e| matches!(e, Event::Avrcp { .. })));
}

#[test]
fn garbage_is_survived() {
    let mut x = 3u32;
    let mut s = Sim::streaming(Traits::default());
    for n in 0..30_000u32 {
        let mut p: Vec<u8> = (0..n % 30)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        if n % 2 == 0 {
            if p.len() > 2 {
                p[1] = p.len() as u8 - 2;
                // Any event but the end of the controller
                p[0] = if p[0] % 0x40 == 0x10 { 3 } else { p[0] % 0x40 };
            }
            s.e.handle_event(s.now, &p);
        } else {
            if p.len() > 8 {
                let (len, cid) = (p.len() as u8, 1 + (p[6] & 0x40));
                p[..4].copy_from_slice(&[H as u8, 0x20, len - 4, 0]);
                p[4..8].copy_from_slice(&[len - 8, 0, cid, 0]);
            }
            s.e.handle_acl(s.now, &p);
        }
        if n % 500 == 0 {
            s.now += 700 * MS;
            s.e.handle_timeout(s.now);
            s.e.connect(s.now, A);
        }
        while s.e.next_command(s.now).is_some() || s.e.next_acl().is_some() || s.e.next_event().is_some() {}
    }
    assert!(s.e.malformed() > 0);
}
