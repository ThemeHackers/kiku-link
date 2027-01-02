//! LE links and the LE keys of BR/EDR devices, through the whole engine

use bt_proto::att;
use bt_proto::hci::Boundary;
use bt_proto::l2cap::{Parsed, Signal, frame, parse_signals};
use bt_proto::smp::{Features, Message};

use super::super::*;
use crate::hci::tests::le_answer;
use crate::le::att::{Answer, Operation};
use crate::le::link::ConnectFailure;
use crate::le::{CrossFailure, Event as Told};
use crate::smp::Failure;

const T0: Time = Time::ZERO;
const A: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 2]);
const WIRE: [u8; 6] = [2, 0, 0, 0xD0, 0xA2, 0];
const PEER: LeAddr = LeAddr { random: false, addr: A };
const SCAN: ScanTiming = ScanTiming { interval: 0x60, window: 0x30 };
const PARAMS: ConnectionParams = ConnectionParams { interval_min: 8, interval_max: 24, latency: 0, timeout: 500 };
const H: u16 = 0x40;
const KEY: [u8; 16] = [0x77; 16];

struct Sim {
    e: Engine,
    commands: Vec<Vec<u8>>,
}

impl Sim {
    fn new() -> Sim {
        let mut e = Engine::new(Config {
            local_name: "PC".into(),
            class_of_device: 0,
            page_timeout: Duration::from_secs(20),
            pair_incoming: false,
            media_flush: None,
            endpoints: Vec::new(),
            le: true,
            battery: false,
            voice: false,
            hid: false,
            random: |b| b.fill(0x5A),
        });
        e.start();
        e.set_cross_keys(true);
        let mut s = Sim { e, commands: Vec::new() };
        s.run();
        assert!(matches!(s.e.next_event(), Some(Event::Ready(_))));
        s.commands.clear();
        s
    }

    fn event(&mut self, code: u8, body: &[&[u8]]) {
        let body = body.concat();
        self.e.handle_event(T0, &[&[code, body.len() as u8][..], &body].concat());
        self.run();
    }

    /// Answers every command: those that start something with a status
    fn run(&mut self) {
        while let Some(c) = self.e.next_command(T0) {
            let (op, [a, b]) = (u16::from_le_bytes([c[0], c[1]]), [c[0], c[1]]);
            self.commands.push(c);
            let started =
                matches!(op >> 10, 1 | 2) && !matches!(op, 0x040B | 0x040C) || matches!(op, 0x200D | 0x2013 | 0x2019);
            let packet = if started {
                vec![0x0F, 4, 0, 1, a, b]
            } else {
                let p = le_answer(op);
                [&[0x0E, 3 + p.len() as u8, 1, a, b][..], &p].concat()
            };
            self.e.handle_event(T0, &packet);
        }
    }

    fn opcodes(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.commands).iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
    }

    /// The next thing told of LE
    fn told(&mut self) -> Option<Told> {
        std::iter::from_fn(|| self.e.next_event()).find_map(|e| if let Event::Le(e) = e { Some(e) } else { None })
    }

    fn data(&mut self, handle: u16, cid: u16, payload: &[u8]) {
        let f = frame(cid, payload);
        let head = AclHeader { handle, boundary: Boundary::FirstFlushable }.to_bytes(f.len() as u16);
        self.e.handle_acl(T0, &[&head[..], &f].concat());
        self.run();
    }

    /// The next frame sent: handle, channel, payload
    fn sent(&mut self) -> (u16, u16, Vec<u8>) {
        let p = self.e.next_acl().expect("a frame");
        let (head, data) = AclHeader::parse(&p).unwrap();
        self.event(0x13, &[&[1], &head.handle.to_le_bytes(), &[1, 0]]);
        let (cid, payload) = parse_frame(data).unwrap();
        (head.handle, cid, payload.to_vec())
    }

    fn le_connected(&mut self) {
        self.e.le_connect(T0, PEER, SCAN, PARAMS, Duration::from_secs(8));
        self.run();
        self.event(0x3E, &[&[1, 0, 0x40, 0, 0, 0], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]);
        assert_eq!(self.told(), Some(Told::Connected { handle: H, peer: PEER, interval: 24 }));
    }

    /// A BR/EDR link, encrypted with a cipher
    fn classic(&mut self, mode: u8) {
        self.e.connect(T0, A);
        self.run();
        self.event(0x03, &[&[0, 0x0B, 0], &WIRE, &[1, 0]]);
        self.event(0x17, &[&WIRE]);
        self.e.link_key_reply(T0, A, Some(KEY));
        self.run();
        self.event(0x06, &[&[0, 0x0B, 0]]);
        self.event(0x08, &[&[0, 0x0B, 0, mode]]);
        while self.e.next_acl().is_some() {}
        self.told();
    }
}

#[test]
fn a_device_is_heard_connected_and_read() {
    let mut s = Sim::new();
    s.e.le_scan(T0, true, SCAN);
    s.run();
    assert_eq!(s.opcodes(), [0x200B, 0x200C]);
    s.event(0x3E, &[&[2, 1, 0, 0], &WIRE, &[0, 0xC4]]);
    assert!(matches!(s.told(), Some(Told::Report(r)) if r.addr == PEER && r.rssi == -60));
    s.e.le_stop_scan(T0);
    s.event(0x3E, &[&[2, 1, 0, 0], &WIRE, &[0, 0xC4]]);
    assert_eq!(s.told(), None);
    s.le_connected();
    s.e.le_gatt(T0, H, 7, Operation::Read { value: 3 });
    assert_eq!(s.sent(), (H, att::CID, vec![2, 5, 2]));
    s.data(H, att::CID, &att::mtu_response(100));
    assert_eq!(s.sent(), (H, att::CID, vec![0x0A, 3, 0]));
    s.data(H, att::CID, &[0x0B, 9]);
    assert_eq!(s.told(), Some(Told::Gatt { id: 7, result: Ok(Answer::Value(vec![9])) }));
    s.opcodes();
    s.e.le_encrypt(T0, H, KEY, 0, [0; 8]);
    s.run();
    assert_eq!(s.opcodes(), [0x2019]);
    s.event(0x08, &[&[0, 0x40, 0, 1]]);
    assert_eq!(s.told(), Some(Told::Encrypted { handle: H, result: Ok(()) }));
    // Its end takes with it what still runs
    s.e.le_gatt(T0, H, 8, Operation::Read { value: 3 });
    s.event(0x05, &[&[0, 0x40, 0, 0x08]]);
    assert_eq!(s.told(), Some(Told::Gatt { id: 8, result: Err(0x1F) }));
    assert_eq!(s.told(), Some(Told::Disconnected { handle: H, reason: 0x08 }));
    assert!(s.e.le_links().is_empty());
    s.e.le_pair(T0, H, false);
    assert!(matches!(s.told(), Some(Told::Paired { result: Err(Failure::LinkDown(_)), .. })));
}

#[test]
fn the_background_scan_makes_way_for_a_link() {
    let quiet = ScanTiming { interval: 0x100, window: 0x18 };
    let mut s = Sim::new();
    s.e.le_background_scan(T0, Some(quiet));
    s.run();
    assert_eq!(s.opcodes(), [0x200B, 0x200C]);
    let report: [&[u8]; 3] = [&[2, 1, 0, 0], &WIRE, &[0, 0xC4]];
    s.event(0x3E, &report);
    assert!(matches!(s.told(), Some(Told::Heard(r)) if r.addr == PEER));
    // Whoever scans gets the reports
    s.e.le_scan(T0, true, SCAN);
    s.event(0x3E, &report);
    assert!(matches!(s.told(), Some(Told::Report(_))));
    s.e.le_stop_scan(T0);
    s.run();
    s.opcodes();
    s.e.le_connect(T0, PEER, SCAN, PARAMS, Duration::from_secs(8));
    s.run();
    assert_eq!(s.opcodes(), [0x200C, 0x200D]);
    s.event(0x3E, &[&[1, 0, 0x40, 0, 0, 0], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]);
    assert_eq!(s.opcodes()[..2], [0x200B, 0x200C]);
}

#[test]
fn what_arrives_before_the_link_is_told_of_waits() {
    let mut s = Sim::new();
    s.e.le_connect(T0, PEER, SCAN, PARAMS, Duration::from_secs(8));
    s.run();
    // A device's own request for the size, and for security
    s.data(H, att::CID, &[0x02, 100, 0]);
    s.data(H, 6, &[0x0B, 1]);
    assert_eq!(s.told(), None);
    s.event(0x3E, &[&[1, 0, 0x40, 0, 0, 0], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]);
    assert_eq!(s.sent().2, [3, 5, 2]);
    s.e.le_refuse_security(T0, H);
    assert_eq!(s.sent(), (H, 6, vec![5, 5]));
}

#[test]
fn a_pairing_that_the_link_ends_is_told_before_its_end() {
    let mut s = Sim::new();
    s.le_connected();
    s.e.le_pair(T0, H, false);
    assert_eq!(s.sent().1, 6);
    s.event(0x05, &[&[0, 0x40, 0, 0x13]]);
    let result = Err(Failure::LinkDown(0x13));
    assert_eq!(s.told(), Some(Told::Paired { handle: H, by_device: false, result }));
    assert_eq!(s.told(), Some(Told::Disconnected { handle: H, reason: 0x13 }));
    s.e.le_connect(T0, PEER, SCAN, PARAMS, Duration::from_secs(8));
    s.e.le_cancel_connect(T0);
    s.run();
    s.event(0x3E, &[&[1, 2, 0, 0, 0, 0], &WIRE, &[0; 7]]);
    assert_eq!(s.told(), Some(Told::ConnectFailed { peer: PEER, failure: ConnectFailure::Cancelled }));
}

const SINK: LeAddr = LeAddr { random: true, addr: BdAddr([0xDA, 5, 4, 3, 2, 1]) };

fn advertise(s: &mut Sim) {
    s.e.le_accept(T0, Connectable { set: 9, addr: SINK.addr, interval: (0xA0, 0xF0), data: vec![2, 1, 6] });
    s.run();
    assert_eq!(s.opcodes(), [0x2036, 0x2035, 0x2037, 0x2039]);
}

/// A device connects to this side, as a central
fn accepted(s: &mut Sim) {
    advertise(s);
    s.event(0x3E, &[&[1, 0, 0x40, 0, 1, 0], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]);
    assert_eq!(s.told(), Some(Told::Accepted { handle: H, peer: PEER, interval: 24 }));
}

/// The controller asks for the key named so; the answer
fn key_asked(s: &mut Sim, rand: [u8; 8], ediv: u16) {
    let rand: Vec<u8> = rand.into_iter().rev().collect();
    s.event(0x3E, &[&[5, 0x40, 0], &rand, &ediv.to_le_bytes()]);
}

#[test]
fn a_device_connects_pairs_and_comes_back_with_its_key() {
    let mut s = Sim::new();
    accepted(&mut s);
    // The device: another Security Manager
    let mut device = smp::Smp::new(|b| b.fill(0x11));
    device.on_link_up(H, true, PEER, SINK);
    device.pair(T0, H, smp::Transport::Le { cross: true }, false);
    let theirs = loop {
        match device.next_output() {
            Some(smp::Output::Frame { frame, .. }) => s.data(H, 6, &frame[4..]),
            Some(smp::Output::Encrypt { key, .. }) => {
                key_asked(&mut s, [0; 8], 0);
                let mut reply = s.commands.pop().unwrap();
                reply[5..].reverse();
                assert_eq!((&reply[..5], &reply[5..]), (&[0x1A, 0x20, 18, 0x40, 0][..], &key[..]));
                s.event(0x08, &[&[0, 0x40, 0, 1]]);
                device.on_encrypted(T0, H, Ok(()));
            }
            Some(smp::Output::Paired { result, .. }) => break result.unwrap(),
            Some(o) => panic!("{o:?}"),
            None => {
                let (H, 6, pdu) = s.sent() else { panic!() };
                device.on_message(T0, H, &pdu, None);
            }
        }
    };
    let Some(Told::Paired { handle: H, by_device: true, result: Ok(ours) }) = s.told() else { panic!() };
    // The keys are for the address advertised, and none for BR/EDR
    assert_eq!((ours.ltk, theirs.identity, ours.link_key), (theirs.ltk, Some(SINK), None));
    assert!(ours.ltk.is_some());

    // The next time the layer above is asked for the key
    let mut s = Sim::new();
    accepted(&mut s);
    key_asked(&mut s, [1, 2, 3, 4, 5, 6, 7, 8], 9);
    let asked = Told::KeyAsked { handle: H, peer: PEER, ediv: 9, rand: [1, 2, 3, 4, 5, 6, 7, 8] };
    assert_eq!((s.told(), s.opcodes()), (Some(asked), vec![]));
    s.e.le_key_reply(T0, H, ours.ltk);
    s.run();
    assert_eq!(s.opcodes(), [0x201A]);
    s.event(0x08, &[&[0, 0x40, 0, 1]]);
    assert_eq!(s.told(), Some(Told::Encrypted { handle: H, result: Ok(()) }));
}

#[test]
fn nobody_connects_once_the_advertising_ended() {
    let mut s = Sim::new();
    advertise(&mut s);
    s.e.le_stop_accept(T0, 9);
    s.run();
    assert_eq!(s.opcodes(), [0x2039, 0x203C]);
    s.event(0x3E, &[&[1, 0, 0x40, 0, 1, 0], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]);
    assert_eq!((s.told(), s.opcodes()), (None, vec![0x0406]));
}

#[test]
fn as_an_le_device_this_side_is_not_found_by_br_edr() {
    let mut s = Sim::new();
    for (on, scans) in [(true, 0), (false, 2)] {
        s.e.set_le_only(on);
        s.e.set_le_only(on);
        s.run();
        assert_eq!(s.commands, [vec![0x1A, 0x0C, 1, scans]]);
        s.commands.clear();
    }
}

/// Answers the question for the fixed channels
fn list_channels(s: &mut Sim, channels: u8) {
    let (h, 1, p) = s.sent() else { panic!() };
    let id = p[1];
    assert_eq!((h, p), (0x0B, vec![0x0A, id, 2, 0, 3, 0]));
    let answer = Signal::InformationResponse { kind: 3, result: 0, data: vec![channels, 0, 0, 0, 0, 0, 0, 0] };
    s.data(0x0B, 1, &answer.encode(id));
}

fn cross(result: Result<(), CrossFailure>) -> impl Fn(Option<Told>) -> bool {
    move |told| match told {
        Some(Told::CrossKeys { addr: A, by_device: false, result: r }) => r.map(|_| ()) == result,
        _ => false,
    }
}

#[test]
fn a_device_paired_over_br_edr_gives_its_le_keys() {
    let mut s = Sim::new();
    s.classic(2);
    s.e.ask_cross_keys(T0, A);
    list_channels(&mut s, 0x82);
    let (0x0B, 7, request) = s.sent() else { panic!() };
    // Of the first three fields only CT2 is used
    assert_eq!(request, [1, 0, 0, 0x20, 16, 3, 3]);
    let f = Features { io: 0, oob: 0, auth: 0x20, key_size: 16, initiator_keys: 1, responder_keys: 3 };
    s.data(0x0B, 7, &Message::Response(f).encode());
    s.data(0x0B, 7, &Message::IdentityInformation([9; 16]).encode());
    s.data(0x0B, 7, &Message::IdentityAddress { random: true, addr: BdAddr([0xC3; 6]) }.encode());
    let Some(Told::CrossKeys { addr: A, result: Ok(bond), .. }) = s.told() else { panic!() };
    assert_eq!(bond.ltk, Some(crate::smp::crypto::ltk_from_link_key(&KEY, true)));
    assert_eq!((bond.irk, bond.identity.map(|i| i.random)), (Some([9; 16]), Some(true)));
}

#[test]
fn a_device_that_gives_none() {
    let mut s = Sim::new();
    s.classic(2);
    s.e.ask_cross_keys(T0, A);
    list_channels(&mut s, 0x02);
    assert!(cross(Err(CrossFailure::NoChannel))(s.told()));
    s.e.ask_cross_keys(T0, A);
    list_channels(&mut s, 0x82);
    s.sent();
    s.data(0x0B, 7, &[5, 5]);
    assert!(cross(Err(CrossFailure::Pairing(Failure::Refused(5))))(s.told()));
    // It says nothing at all
    s.e.ask_cross_keys(T0, A);
    s.e.handle_timeout(Duration::from_secs(10));
    assert!(cross(Err(CrossFailure::Pairing(Failure::Timeout)))(s.told()));
    s.e.ask_cross_keys(T0, A);
    s.event(0x05, &[&[0, 0x0B, 0, 0x13]]);
    assert!(cross(Err(CrossFailure::Pairing(Failure::LinkDown(0x13))))(s.told()));
}

#[test]
fn keys_change_hands_on_a_link_of_secure_connections_only() {
    let mut s = Sim::new();
    s.classic(1);
    s.e.ask_cross_keys(T0, A);
    assert!(cross(Err(CrossFailure::NotSecure))(s.told()));
    let request = [1, 0, 0, 0x20, 16, 3, 3];
    s.data(0x0B, 7, &request);
    assert_eq!(s.sent(), (0x0B, 7, vec![5, 5]));
    let mut s = Sim::new();
    s.classic(2);
    s.data(0x0B, 7, &request);
    assert_eq!(s.sent().2[0], 2);
    // Our channels are told, with the one for this
    s.data(0x0B, 1, &Signal::InformationRequest { kind: 3 }.encode(9));
    let answer = std::iter::from_fn(|| Some(s.sent())).find(|f| f.1 == 1).unwrap().2;
    let [Parsed::Signal { signal: Signal::InformationResponse { data, .. }, .. }] = &parse_signals(&answer)[..] else {
        panic!()
    };
    assert_eq!(data[0], 0x82);
}

#[test]
fn iso_data_of_a_bulk_pipe_is_known_by_its_handle() {
    let mut s = Sim::new();
    s.e.iso = crate::iso::tests::up();
    let sdu = |h: u8| [h, 0x20, 6, 0, 1, 0, 2, 0, 7, 8];
    s.e.handle_acl(T0, &sdu(0x60));
    // No stream's: kept as data of a link to come
    s.e.handle_acl(T0, &sdu(0x70));
    let heard: Vec<_> = std::iter::from_fn(|| s.e.next_event())
        .filter_map(|e| {
            if let Event::Iso(crate::iso::Event::Sdu { handle, data, .. }) = e { Some((handle, data)) } else { None }
        })
        .collect();
    assert_eq!(heard, [(0x60, vec![7, 8])]);
}
