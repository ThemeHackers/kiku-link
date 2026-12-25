use super::*;

const T0: Time = Time::ZERO;
const H: u16 = 1;
const PSM: u16 = 0x19;
/// The device's channel
const R: u16 = 0x70;
const C: ChannelConfig = ChannelConfig { mtu: 672, flush_timeout: None, secure: false };
const SECURE: ChannelConfig = ChannelConfig { secure: true, ..C };

fn l2cap() -> L2cap {
    let mut l = L2cap::default();
    l.serve(PSM, Client::A2dp, C);
    l.on_link_up(H);
    l
}

/// What came out: signals with their identifiers, and the rest
fn out(l: &mut L2cap) -> (Vec<(u8, Signal)>, Vec<Output>) {
    let (mut signals, mut rest) = (Vec::new(), Vec::new());
    while let Some(o) = l.next_output() {
        match &o {
            Output::Frame { frame, .. } if frame[2..4] == [1, 0] => {
                for p in parse_signals(&frame[4..]) {
                    let Parsed::Signal { id, signal } = p else { panic!() };
                    signals.push((id, signal));
                }
            }
            _ => rest.push(o),
        }
    }
    (signals, rest)
}

fn input(l: &mut L2cap, now: Time, id: u8, s: &Signal) {
    l.on_frame(now, H, &frame(CID_SIGNALING, &s.encode(id)));
}

fn accept(dcid: u16, scid: u16) -> Signal {
    Signal::ConnectionResponse { dcid, scid, result: 0, status: 0 }
}

fn config_request(dcid: u16, options: &[ConfigOption]) -> Signal {
    Signal::ConfigureRequest { dcid, flags: 0, options: ConfigOption::encode_all(options) }
}

fn config_response(scid: u16, result: u16, options: &[ConfigOption]) -> Signal {
    Signal::ConfigureResponse { scid, flags: 0, result, options: ConfigOption::encode_all(options) }
}

fn closed(cid: u16, reason: CloseReason) -> Vec<Output> {
    vec![Output::Event(Client::A2dp, ChannelEvent::Closed { cid, handle: H, reason })]
}

fn opened(cid: u16, mtu: u16) -> Vec<Output> {
    vec![Output::Event(Client::A2dp, ChannelEvent::Open { cid, handle: H, mtu })]
}

/// A channel of ours the device has accepted, with our Configure Request's
/// identifier
fn configuring(l: &mut L2cap) -> (u16, u8) {
    let cid = l.open(T0, H, PSM, Client::A2dp, C).unwrap();
    let (s, _) = out(l);
    let [(id, Signal::ConnectionRequest { psm: PSM, scid })] = s[..] else { panic!("{s:?}") };
    assert_eq!(scid, cid);
    input(l, T0, id, &accept(R, cid));
    let (s, _) = out(l);
    let [(id, Signal::ConfigureRequest { dcid: R, .. })] = s[..] else { panic!("{s:?}") };
    (cid, id)
}

fn open(l: &mut L2cap) -> u16 {
    let (cid, id) = configuring(l);
    input(l, T0, 1, &config_request(cid, &[ConfigOption::Mtu(1000)]));
    input(l, T0, id, &config_response(cid, 0, &[]));
    assert_eq!(out(l).1, opened(cid, 1000));
    assert_eq!(l.next_timeout(), None);
    cid
}

#[test]
fn a_channel_opens_whoever_configures_first() {
    let mut l = l2cap();
    let cid = open(&mut l);
    let (cid2, id) = configuring(&mut l);
    assert_ne!(cid, cid2);
    input(&mut l, T0, id, &config_response(cid2, 0, &[]));
    assert_eq!(out(&mut l).1, []);
    // Without an MTU the default counts
    input(&mut l, T0, 9, &config_request(cid2, &[]));
    let (s, rest) = out(&mut l);
    assert_eq!(s, [(9, config_response(R, 0, &[]))]);
    assert_eq!(rest, opened(cid2, DEFAULT_MTU));
}

#[test]
fn data_goes_both_ways_within_the_mtu() {
    let mut l = l2cap();
    let cid = open(&mut l);
    assert!(l.send(cid, &[5; 1000], Class::Media));
    assert!(!l.send(cid, &[5; 1001], Class::Media));
    assert!(!l.send(99, &[5], Class::Media));
    assert_eq!(out(&mut l).1, [Output::Frame { handle: H, frame: frame(R, &[5; 1000]), class: Class::Media }]);
    l.on_frame(T0, H, &frame(cid, &[1, 2]));
    l.on_frame(T0, H, &frame(cid, &[0; 673]));
    l.on_frame(T0, H, &frame(0x99, &[1]));
    l.on_frame(T0, 7, &frame(cid, &[1]));
    assert_eq!(out(&mut l).1, [Output::Event(Client::A2dp, ChannelEvent::Data { cid, data: vec![1, 2] })]);
}

#[test]
fn both_ends_close() {
    let mut l = l2cap();
    let cid = open(&mut l);
    l.close(T0, cid);
    l.close(T0, cid);
    let (s, rest) = out(&mut l);
    let [(id, Signal::DisconnectionRequest { dcid: R, scid })] = s[..] else { panic!() };
    assert_eq!((scid, rest), (cid, vec![]));
    input(&mut l, T0, id, &Signal::DisconnectionResponse { dcid: R, scid: cid });
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Local));

    let cid = open(&mut l);
    // Another channel's number is not enough
    input(&mut l, T0, 4, &Signal::DisconnectionRequest { dcid: cid, scid: R + 1 });
    assert_eq!(out(&mut l), (vec![], vec![]));
    input(&mut l, T0, 5, &Signal::DisconnectionRequest { dcid: cid, scid: R });
    let (s, rest) = out(&mut l);
    assert_eq!(s, [(5, Signal::DisconnectionResponse { dcid: cid, scid: R })]);
    assert_eq!(rest, closed(cid, CloseReason::Remote));

    // No answer to our request, then both at the same time
    let cid = open(&mut l);
    l.close(T0, cid);
    out(&mut l);
    l.on_timeout(DISCONNECT_TIMEOUT);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Unconfirmed));
    let cid = open(&mut l);
    l.close(T0, cid);
    input(&mut l, T0, 6, &Signal::DisconnectionRequest { dcid: cid, scid: R });
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Local));
}

#[test]
fn a_refused_or_unanswered_channel_is_told() {
    let mut l = l2cap();
    let cid = l.open(T0, H, PSM, Client::A2dp, C).unwrap();
    let id = out(&mut l).0[0].0;
    // Pending gives it more time
    let answer = |result| Signal::ConnectionResponse { dcid: 0, scid: cid, result, status: 0 };
    input(&mut l, T0, id, &answer(connection_result::PENDING));
    assert_eq!(l.next_timeout(), Some(PENDING_TIMEOUT));
    input(&mut l, T0, id.wrapping_add(7), &answer(2));
    assert_eq!(out(&mut l).1, []);
    input(&mut l, T0, id, &answer(2));
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Refused(2)));

    let cid = l.open(T0, H, PSM, Client::A2dp, C).unwrap();
    out(&mut l);
    l.on_timeout(CONNECT_TIMEOUT);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::NoAnswer));
    assert_eq!(l.open(T0, 9, PSM, Client::A2dp, C), None);
}

#[test]
fn a_channel_closed_before_it_was_accepted_is_closed_after() {
    let mut l = l2cap();
    let cid = l.open(T0, H, PSM, Client::A2dp, C).unwrap();
    let id = out(&mut l).0[0].0;
    l.close(T0, cid);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Local));
    input(&mut l, T0, id, &accept(R, cid));
    let (s, rest) = out(&mut l);
    assert!(matches!(s[..], [(_, Signal::DisconnectionRequest { dcid: R, .. })]));
    assert_eq!(rest, []);
}

#[test]
fn a_channel_never_configured_is_given_up() {
    let mut l = l2cap();
    let (cid, _) = configuring(&mut l);
    assert_eq!(l.next_timeout(), Some(CONFIG_TIMEOUT));
    l.on_timeout(CONFIG_TIMEOUT);
    let (s, rest) = out(&mut l);
    assert!(matches!(s[..], [(_, Signal::DisconnectionRequest { .. })]));
    let note = Output::Note(H, Note::ConfigStalled { cid, after: CONFIG_TIMEOUT });
    assert_eq!((&rest[0], &rest[1..]), (&note, &closed(cid, CloseReason::ConfigStalled)[..]));
}

#[test]
fn our_configuration_bends_to_the_device() {
    let mut l = l2cap();
    let config = ChannelConfig { flush_timeout: Some(100), ..C };
    let cid = l.open(T0, H, PSM, Client::A2dp, config).unwrap();
    let id = out(&mut l).0[0].0;
    input(&mut l, T0, id, &accept(R, cid));
    let s = out(&mut l).0;
    assert_eq!(s[0].1, config_request(R, &[ConfigOption::Mtu(672), ConfigOption::FlushTimeout(100)]));
    input(&mut l, T0, s[0].0, &config_response(cid, config_result::UNACCEPTABLE, &[ConfigOption::Mtu(500)]));
    let s = out(&mut l).0;
    assert_eq!(s[0].1, config_request(R, &[ConfigOption::Mtu(500)]));
    // Refused for good
    let mut id = s[0].0;
    for _ in 0..2 {
        input(&mut l, T0, id, &config_response(cid, config_result::UNACCEPTABLE, &[]));
        id = out(&mut l).0[0].0;
    }
    input(&mut l, T0, id, &config_response(cid, config_result::UNACCEPTABLE, &[]));
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::ConfigRefused));
}

#[test]
fn the_devices_configuration_is_judged() {
    let mut l = l2cap();
    let (cid, _) = configuring(&mut l);
    let mut ask = |options: &[ConfigOption]| {
        input(&mut l, T0, 3, &config_request(cid, options));
        let (mut s, rest) = out(&mut l);
        assert_eq!((s.len(), rest), (1, vec![]));
        s.remove(0).1
    };
    let small = [ConfigOption::Mtu(20)];
    assert_eq!(ask(&small), config_response(R, 1, &[ConfigOption::Mtu(48)]));
    let unknown = |kind, data| ConfigOption::Other { kind, data };
    assert_eq!(ask(&[unknown(0x20, vec![1, 2])]), config_response(R, 3, &[unknown(0x20, vec![])]));
    let ertm = ConfigOption::Retransmission { mode: 3, data: vec![1; 9] };
    let basic = ConfigOption::Retransmission { mode: 0, data: vec![0; 9] };
    let refused = ask(&[ConfigOption::Mtu(900), ertm]);
    assert!(matches!(&refused, Signal::ConfigureResponse { result: 1, .. }));
    assert_eq!(refused, config_response(R, 1, &[basic]));
    // A hint is ignored
    let good = [ConfigOption::Mtu(895), unknown(0xA0, vec![1])];
    assert_eq!(ask(&good), config_response(R, 0, &[ConfigOption::Mtu(895)]));
}

#[test]
fn options_may_come_in_parts() {
    let mut l = l2cap();
    let (cid, id) = configuring(&mut l);
    input(&mut l, T0, id, &config_response(cid, 0, &[]));
    let options = ConfigOption::encode_all(&[ConfigOption::Mtu(777)]);
    input(&mut l, T0, 3, &Signal::ConfigureRequest { dcid: cid, flags: 1, options: options[..2].to_vec() });
    assert_eq!(out(&mut l).0[0].1, Signal::ConfigureResponse { scid: R, flags: 1, result: 0, options: vec![] });
    input(&mut l, T0, 4, &Signal::ConfigureRequest { dcid: cid, flags: 0, options: options[2..].to_vec() });
    assert_eq!(out(&mut l).1, opened(cid, 777));
    // An open channel may be configured anew
    input(&mut l, T0, 5, &config_request(cid, &[ConfigOption::Mtu(300)]));
    assert_eq!(out(&mut l).1, []);
    assert!(!l.send(cid, &[0; 301], Class::Control) && l.send(cid, &[0; 300], Class::Control));
}

#[test]
fn a_device_opens_a_channel() {
    let mut l = l2cap();
    input(&mut l, T0, 8, &Signal::ConnectionRequest { psm: PSM, scid: R });
    let (s, rest) = out(&mut l);
    let [Output::Event(Client::A2dp, ChannelEvent::Incoming { cid, handle: H, psm: PSM })] = rest[..] else { panic!() };
    assert_eq!(s, []);
    l.accept(T0, cid);
    let (s, _) = out(&mut l);
    assert_eq!(s[0], (8, accept(cid, R)));
    input(&mut l, T0, s[1].0, &config_response(cid, 0, &[]));
    input(&mut l, T0, 9, &config_request(cid, &[]));
    assert_eq!(out(&mut l).1, opened(cid, DEFAULT_MTU));
    // The same number again, a reserved one, a PSM nobody serves
    for (psm, scid, result) in [(PSM, R, 7), (PSM, 0x3F, 6), (0x1001, R + 1, 2)] {
        input(&mut l, T0, 10, &Signal::ConnectionRequest { psm, scid });
        let refused = Signal::ConnectionResponse { dcid: 0, scid, result, status: 0 };
        assert_eq!(out(&mut l), (vec![(10, refused)], vec![]));
    }
    input(&mut l, T0, 11, &Signal::ConnectionRequest { psm: PSM, scid: R + 1 });
    let rest = out(&mut l).1;
    let [Output::Event(_, ChannelEvent::Incoming { cid, .. })] = rest[..] else { panic!() };
    l.refuse(cid, connection_result::NO_RESOURCES);
    let refused = Signal::ConnectionResponse { dcid: 0, scid: R + 1, result: 4, status: 0 };
    assert_eq!(out(&mut l), (vec![(11, refused)], vec![]));
}

#[test]
fn a_secure_channel_waits_for_encryption() {
    let mut l = l2cap();
    let cid = l.open(T0, H, PSM, Client::A2dp, SECURE).unwrap();
    assert_eq!(out(&mut l), (vec![], vec![Output::Secure { handle: H }]));
    l.on_security(T0, H, true);
    assert!(matches!(out(&mut l).0[..], [(_, Signal::ConnectionRequest { .. })]));
    // Encrypted now
    l.open(T0, H, PSM, Client::A2dp, SECURE).unwrap();
    assert!(matches!(out(&mut l).0[..], [(_, Signal::ConnectionRequest { .. })]));
    l.on_link_down(H);
    assert_eq!(out(&mut l).1[0], closed(cid, CloseReason::LinkDown)[0]);

    l.on_link_up(H);
    let cid = l.open(T0, H, PSM, Client::A2dp, SECURE).unwrap();
    out(&mut l);
    l.on_security(T0, H, false);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Security));
}

#[test]
fn a_devices_secure_channel_is_told_to_wait() {
    let mut l = L2cap::default();
    l.serve(PSM, Client::A2dp, SECURE);
    l.on_link_up(H);
    let pending = |l: &mut L2cap| {
        input(l, T0, 8, &Signal::ConnectionRequest { psm: PSM, scid: R });
        let (s, rest) = out(l);
        assert!(matches!(s[..], [(8, Signal::ConnectionResponse { scid: R, result: 1, status: 1, .. })]));
        assert_eq!(rest, [Output::Note(H, Note::ChannelWaits)]);
    };
    pending(&mut l);
    // The device does not encrypt: this side does, and it fails
    l.on_timeout(SECURITY_GRACE);
    assert_eq!(out(&mut l).1, [Output::Secure { handle: H }]);
    l.on_security(T0, H, false);
    let (s, rest) = out(&mut l);
    assert_eq!(s, [(8, Signal::ConnectionResponse { dcid: 0, scid: R, result: 3, status: 0 })]);
    assert_eq!(rest, []);
    pending(&mut l);
    l.on_security(T0, H, true);
    let rest = out(&mut l).1;
    assert_eq!(rest[0], Output::Note(H, Note::ChannelsGoOn(1)));
    assert!(matches!(rest[1..], [Output::Event(_, ChannelEvent::Incoming { .. })]));
}

#[test]
fn other_requests_are_answered() {
    let mut l = l2cap();
    let mut ask = |s: Signal| {
        input(&mut l, T0, 2, &s);
        out(&mut l).0.remove(0)
    };
    assert_eq!(ask(Signal::EchoRequest { data: vec![1, 2] }), (2, Signal::EchoResponse { data: vec![1, 2] }));
    for (kind, result, data) in
        [(2, 0, vec![0x80, 0, 0, 0]), (3, 0, vec![2, 0, 0, 0, 0, 0, 0, 0]), (1, 1, vec![]), (9, 1, vec![])]
    {
        let answer = Signal::InformationResponse { kind, result, data };
        assert_eq!(ask(Signal::InformationRequest { kind }), (2, answer));
    }
    let gone = Signal::CommandReject { reason: 2, data: vec![0x99, 0, 0x70, 0] };
    assert_eq!(ask(Signal::DisconnectionRequest { dcid: 0x99, scid: 0x70 }), (2, gone));
    let gone = Signal::CommandReject { reason: 2, data: vec![0x99, 0, 0, 0] };
    assert_eq!(ask(config_request(0x99, &[])), (2, gone));
    // An unknown command
    l.on_frame(T0, H, &frame(1, &[0x77, 5, 0, 0]));
    assert_eq!(out(&mut l).0, [(5, Signal::CommandReject { reason: 0, data: vec![] })]);
    l.on_frame(T0, H, &frame(1, &[0; 700]));
    assert!(matches!(out(&mut l).0[..], [(0, Signal::CommandReject { reason: 1, .. })]));
}

#[test]
fn a_reject_ends_what_it_is_about() {
    let reject = Signal::CommandReject { reason: 0, data: vec![] };
    let mut l = l2cap();
    let cid = l.open(T0, H, PSM, Client::A2dp, C).unwrap();
    let id = out(&mut l).0[0].0;
    input(&mut l, T0, id, &reject);
    assert!(matches!(out(&mut l).1[..], [Output::Event(_, ChannelEvent::Closed { cid: c, .. })] if c == cid));
    let (cid, id) = configuring(&mut l);
    input(&mut l, T0, id, &reject);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::ConfigRefused));
    let mut l = l2cap();
    let cid = open(&mut l);
    l.close(T0, cid);
    let id = out(&mut l).0[0].0;
    input(&mut l, T0, id, &reject);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::Local));
}

#[test]
fn a_broken_link_closes_channels_in_every_state() {
    let mut l = l2cap();
    let requested = l.open(T0, H, PSM, Client::A2dp, C).unwrap();
    out(&mut l);
    let (configuring, _) = configuring(&mut l);
    l.on_link_down(H);
    let mut all = closed(requested, CloseReason::LinkDown);
    all.extend(closed(configuring, CloseReason::LinkDown));
    assert_eq!(out(&mut l).1, all);
    assert_eq!(l.next_timeout(), None);
    let mut l = l2cap();
    let cid = open(&mut l);
    l.close(T0, cid);
    out(&mut l);
    l.on_link_down(H);
    assert_eq!(out(&mut l).1, closed(cid, CloseReason::LinkDown));
}

#[test]
fn garbage_is_survived() {
    let mut l = l2cap();
    let cid = open(&mut l);
    let mut x = 1u32;
    for n in 0..20_000 {
        let mut bytes: Vec<u8> = (0..n % 40)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        if bytes.len() > 7 {
            // Likely enough to be read
            bytes[0] = 2 + bytes[0] % 10;
            bytes[2] = (bytes.len() - 4) as u8;
            bytes[3] = 0;
            bytes[4] = cid as u8;
            bytes[5] = 0;
        }
        l.on_frame(T0, H, &frame(CID_SIGNALING, &bytes));
        l.on_frame(T0, H, &bytes);
        while let Some(o) = l.next_output() {
            if let Output::Event(_, ChannelEvent::Incoming { cid, .. }) = o {
                l.accept(T0, cid);
            }
        }
    }
}
