use bt_proto::avdtp::{Message, MessageKind, signal};
use bt_proto::hci::{Event as HciEvent, LinkType};
use bt_proto::l2cap::{CID_SIGNALING, Parsed, Signal, frame, parse_frame, parse_signals, psm};

use super::*;
use crate::acl::AclTx;
use crate::avrcp::Avrcp;
use crate::l2cap::{Client, L2cap, Output as L2capOutput};
use crate::link::Links;
use crate::sdp::SdpClient;

const A: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 2]);
const H: u16 = 0x0B;
const MS: Duration = Duration::from_millis(1);
/// SEP 1 of ours, 5 of the source's: SBC
const SET: [u8; 12] = [1 << 2, 5 << 2, 1, 0, 7, 6, 0, 0, 0x21, 0x15, 2, 53];

/// The module on a real L2CAP, with a source that answers at once
struct Sim {
    s: Sink,
    avrcp: Avrcp,
    core: Core,
    now: Time,
    /// The source's channel IDs and ours, as opened
    channels: Vec<(u16, u16)>,
    refused: u32,
    received: Vec<(u16, Vec<u8>)>,
}

impl Sim {
    fn new(on: bool) -> Sim {
        let mut links = Links::new(20 * 1000 * MS, false);
        let up = HciEvent::ConnectionComplete { status: 0, handle: H, addr: A, link_type: LinkType::Acl };
        links.on_event(Time::ZERO, &up);
        let mut l2cap = L2cap::default();
        l2cap.serve(psm::AVDTP, Client::A2dp, CHANNEL);
        l2cap.serve(psm::AVCTP, Client::Avrcp, crate::avrcp::CHANNEL);
        l2cap.on_link_up(H);
        l2cap.on_security(Time::ZERO, H, true);
        let core = Core { links, l2cap, tx: AclTx::default(), sdp: SdpClient::default() };
        let mut s = Sim {
            s: Sink::default(),
            avrcp: Avrcp::default(),
            core,
            now: Time::ZERO,
            channels: vec![],
            refused: 0,
            received: vec![],
        };
        if on {
            let sbc = LocalEndpoint { codec_type: 0, info: vec![0xFF, 0xFF, 2, 53] };
            s.s.turn_on(s.now, vec![sbc], 1000 * MS);
        }
        s
    }

    fn signal(&mut self, id: u8, s: &Signal) {
        self.core.l2cap.on_frame(self.now, H, &frame(CID_SIGNALING, &s.encode(id)));
    }

    fn run(&mut self) {
        while let Some(o) = self.core.l2cap.next_output() {
            match o {
                L2capOutput::Event(Client::Avrcp, e) => self.avrcp.on_channel(self.now, &mut self.core, e, true),
                L2capOutput::Event(_, e) => self.s.on_channel(self.now, &mut self.core, e),
                L2capOutput::Frame { frame, .. } => {
                    let (cid, payload) = parse_frame(&frame).unwrap();
                    if cid != CID_SIGNALING {
                        self.received.push((cid, payload.to_vec()));
                        continue;
                    }
                    for s in parse_signals(payload) {
                        let Parsed::Signal { id, signal } = s else { panic!() };
                        self.on_signal(id, signal);
                    }
                }
                _ => {}
            }
        }
    }

    fn on_signal(&mut self, id: u8, s: Signal) {
        match s {
            Signal::ConnectionResponse { dcid, scid, result: 0, .. } => {
                self.channels.push((scid, dcid));
                self.signal(9, &Signal::ConfigureRequest { dcid, flags: 0, options: vec![] });
            }
            Signal::ConnectionResponse { result, .. } if result != 1 => self.refused += 1,
            Signal::ConfigureRequest { dcid, .. } => {
                let scid = self.ours(dcid);
                self.signal(id, &Signal::ConfigureResponse { scid, flags: 0, result: 0, options: vec![] });
            }
            Signal::DisconnectionRequest { dcid, scid } => {
                self.channels.retain(|c| c.0 != dcid);
                self.signal(id, &Signal::DisconnectionResponse { dcid, scid });
            }
            _ => {}
        }
    }

    fn ours(&self, theirs: u16) -> u16 {
        self.channels.iter().find(|c| c.0 == theirs).unwrap().1
    }

    fn open(&mut self, psm: u16, scid: u16) {
        self.signal(1, &Signal::ConnectionRequest { psm, scid });
        self.run();
    }

    fn close(&mut self, scid: u16) {
        let dcid = self.ours(scid);
        self.channels.retain(|c| c.0 != scid);
        self.signal(2, &Signal::DisconnectionRequest { dcid, scid });
        self.run();
    }

    fn send(&mut self, theirs: u16, data: &[u8]) {
        let cid = self.ours(theirs);
        self.core.l2cap.on_frame(self.now, H, &frame(cid, data));
        self.run();
    }

    /// An AVDTP command that is accepted
    fn command(&mut self, signal: u8, data: &[u8]) {
        let m = Message { label: 3, kind: MessageKind::Command, signal, data: data.to_vec() };
        for p in m.packets(48) {
            self.send(0x70, &p);
        }
        // Label 3, single packet, accept
        assert_eq!(self.received.pop().unwrap(), (0x70, vec![0x32, signal]));
    }

    fn events(&mut self) -> Vec<SinkEvent> {
        std::iter::from_fn(|| self.s.next_event().or_else(|| self.avrcp.next_source_event())).collect()
    }

    /// The source streams
    fn streaming() -> Sim {
        let mut s = Sim::new(true);
        s.open(psm::AVDTP, 0x70);
        s.command(signal::SET_CONFIGURATION, &SET);
        s.command(signal::OPEN, &[4]);
        s.open(psm::AVDTP, 0x71);
        s.command(signal::START, &[4]);
        let events = s.events();
        assert!(matches!(
            events[..],
            [SinkEvent::Connected { addr: A, .. }, SinkEvent::Configured(_), SinkEvent::MediaOpen, SinkEvent::Started]
        ));
        s
    }
}

#[test]
fn a_source_streams_and_goes() {
    let mut s = Sim::streaming();
    // One media channel
    s.open(psm::AVDTP, 0x72);
    assert_eq!(s.refused, 1);
    s.send(0x71, &[0x80; 1500]);
    assert_eq!(s.events(), [SinkEvent::Media(vec![0x80; 1500])]);
    s.command(signal::SUSPEND, &[4]);
    s.command(signal::CLOSE, &[4]);
    s.close(0x71);
    assert_eq!(s.events(), [SinkEvent::Stopped, SinkEvent::Closed]);
    let cid = s.ours(0x70);
    assert!(s.s.owns(cid) && s.s.is_source(A));
    s.close(0x70);
    assert_eq!(s.events(), [SinkEvent::Disconnected { cid }]);
    assert!(!s.s.owns(cid) && !s.s.is_source(A));
}

#[test]
fn the_media_channel_ends_with_the_signaling() {
    let mut s = Sim::streaming();
    s.close(0x70);
    assert!(s.channels.is_empty());
    assert!(matches!(s.events()[..], [SinkEvent::Disconnected { .. }]));
}

#[test]
fn turned_off_nothing_goes_up() {
    let mut s = Sim::new(false);
    s.open(psm::AVDTP, 0x70);
    assert_eq!((s.refused, s.events()), (1, vec![]));
    let mut s = Sim::streaming();
    assert_eq!(s.s.turn_off(), Some(A));
    s.send(0x71, &[0x80; 20]);
    assert_eq!((s.events(), s.s.next_timeout()), (vec![], None));
}

#[test]
fn found_for_a_time_only() {
    let mut s = Sim::new(true);
    s.now = s.s.next_timeout().unwrap();
    assert_eq!(s.now, 1000 * MS);
    assert!(s.s.on_timeout(s.now, &mut s.core));
    assert_eq!((s.events(), s.s.next_timeout()), (vec![SinkEvent::Hidden], None));
    // One that paired still connects
    s.open(psm::AVDTP, 0x70);
    assert!(matches!(s.events()[..], [SinkEvent::Connected { .. }]));
}

#[test]
fn a_media_channel_that_does_not_come() {
    let mut s = Sim::new(true);
    s.open(psm::AVDTP, 0x70);
    s.command(signal::SET_CONFIGURATION, &SET);
    s.command(signal::OPEN, &[4]);
    s.events();
    // ABORT goes out, which nobody answers either
    for _ in 0..2 {
        if s.now == Time::ZERO {
            s.s.visible_until = None;
        }
        s.now = s.s.next_timeout().unwrap();
        s.s.on_timeout(s.now, &mut s.core);
        s.run();
    }
    assert_eq!((s.events(), s.s.next_timeout()), (vec![SinkEvent::Closed], None));
}

#[test]
fn the_source_sets_the_volume() {
    // AVCTP command, AVRCP: AV/C panel, vendor (BT SIG), PDU, length, value
    let vendor = |ctype, pdu, params: &[u8]| {
        let head = [0x10, 0x11, 0x0E, ctype, 0x48, 0, 0, 0x19, 0x58, pdu, 0, 0, params.len() as u8];
        [&head[..], params].concat()
    };
    let mut s = Sim::new(true);
    s.open(psm::AVCTP, 0x80);
    assert!(matches!(s.events()[..], [SinkEvent::ControlOpen { .. }]));
    // Nothing is asked of it
    assert!(s.received.is_empty() && s.avrcp.next_event().is_none());
    s.send(0x80, &vendor(3, 0x31, &[0x0D, 0, 0, 0, 0]));
    assert_eq!(s.received.pop().unwrap().1[3..], vendor(0x0F, 0x31, &[0x0D, 127])[3..]);
    s.send(0x80, &vendor(0, 0x50, &[64]));
    assert_eq!(s.received.pop().unwrap().1[3..], vendor(9, 0x50, &[64])[3..]);
    assert_eq!(s.events(), [SinkEvent::Volume(64)]);
    s.send(0x80, &vendor(1, 0x10, &[3]));
    assert_eq!(s.received.pop().unwrap().1[3..], vendor(0x0C, 0x10, &[3, 2, 1, 13])[3..]);
    s.send(0x80, &vendor(0, 0x50, &[]));
    assert_eq!(s.events(), []);
    s.close(0x80);
    assert_eq!(s.events(), [SinkEvent::ControlClosed]);
}
