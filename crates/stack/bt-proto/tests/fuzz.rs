//! Every parser on arbitrary bytes, and every message through its encoder
//! and back

use bt_proto::hci::{AclHeader, Boundary, Event, ScoHeader, iso};
use bt_proto::sdp::{Element, Pdu, Uuid};
use bt_proto::wire::Reader;
use bt_proto::{BdAddr, att, avctp, avdtp, avrcp, hfp, l2cap, rfcomm, smp};
use proptest::collection::vec;
use proptest::prelude::*;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn bytes(max: usize) -> impl Strategy<Value = Vec<u8>> {
    vec(any::<u8>(), 0..max)
}

fn byte_array<const N: usize>() -> impl Strategy<Value = [u8; N]> {
    vec(any::<u8>(), N).prop_map(|v| v.try_into().unwrap())
}

/// Lengths that fit or nearly do, which arbitrary bytes seldom have
fn with_length(max: usize) -> impl Strategy<Value = (Vec<u8>, usize)> {
    (bytes(max), 0usize..4).prop_map(|(v, off)| {
        let len = (v.len() + off).saturating_sub(1);
        (v, len)
    })
}

fn element() -> impl Strategy<Value = Element> {
    let leaf = prop_oneof![
        Just(Element::Nil),
        any::<u8>().prop_map(Element::U8),
        any::<u16>().prop_map(Element::U16),
        any::<u32>().prop_map(Element::U32),
        prop_oneof![vec(any::<u8>(), 8), vec(any::<u8>(), 16)].prop_map(Element::BigUint),
        (0u32..5).prop_flat_map(|n| vec(any::<u8>(), 1 << n)).prop_map(Element::Int),
        any::<u16>().prop_map(|v| Element::Uuid(Uuid::short(v))),
        byte_array().prop_map(|v| Element::Uuid(Uuid(v))),
        bytes(300).prop_map(Element::Text),
        any::<bool>().prop_map(Element::Bool),
        bytes(20).prop_map(Element::Url),
    ];
    leaf.prop_recursive(5, 40, 6, |inner| {
        let list = vec(inner, 0..6);
        prop_oneof![list.clone().prop_map(Element::Sequence), list.prop_map(Element::Alternative)]
    })
}

fn sdp_pdu() -> impl Strategy<Value = Pdu> {
    let uuids = || vec(prop_oneof![any::<u16>().prop_map(Uuid::short), byte_array().prop_map(Uuid)], 0..13);
    let ranges = || vec(any::<(u16, u16)>(), 0..20);
    let more = || bytes(17);
    prop_oneof![
        any::<u16>().prop_map(|code| Pdu::ErrorResponse { code }),
        (uuids(), any::<u16>(), more()).prop_map(|(uuids, max_records, continuation)| Pdu::ServiceSearchRequest {
            uuids,
            max_records,
            continuation
        }),
        (any::<u16>(), vec(any::<u32>(), 0..40), more())
            .prop_map(|(total, handles, continuation)| { Pdu::ServiceSearchResponse { total, handles, continuation } }),
        (any::<u32>(), any::<u16>(), ranges(), more()).prop_map(|(handle, max_bytes, ranges, continuation)| {
            Pdu::ServiceAttributeRequest { handle, max_bytes, ranges, continuation }
        }),
        (bytes(300), more()).prop_map(|(part, continuation)| Pdu::ServiceAttributeResponse { part, continuation }),
        (uuids(), any::<u16>(), ranges(), more()).prop_map(|(uuids, max_bytes, ranges, continuation)| {
            Pdu::ServiceSearchAttributeRequest { uuids, max_bytes, ranges, continuation }
        }),
        (bytes(300), more())
            .prop_map(|(part, continuation)| Pdu::ServiceSearchAttributeResponse { part, continuation }),
    ]
}

fn signal() -> impl Strategy<Value = l2cap::Signal> {
    use l2cap::Signal::*;
    let v = any::<u16>;
    prop_oneof![
        (v(), bytes(20)).prop_map(|(reason, data)| CommandReject { reason, data }),
        (v(), v()).prop_map(|(psm, scid)| ConnectionRequest { psm, scid }),
        (v(), v(), v(), v()).prop_map(|(dcid, scid, result, status)| ConnectionResponse { dcid, scid, result, status }),
        (v(), v(), bytes(40)).prop_map(|(dcid, flags, options)| ConfigureRequest { dcid, flags, options }),
        (v(), v(), v(), bytes(40)).prop_map(|(scid, flags, result, options)| ConfigureResponse {
            scid,
            flags,
            result,
            options
        }),
        (v(), v()).prop_map(|(dcid, scid)| DisconnectionRequest { dcid, scid }),
        (v(), v()).prop_map(|(dcid, scid)| DisconnectionResponse { dcid, scid }),
        bytes(60).prop_map(|data| EchoRequest { data }),
        bytes(60).prop_map(|data| EchoResponse { data }),
        v().prop_map(|kind| InformationRequest { kind }),
        (v(), v(), bytes(20)).prop_map(|(kind, result, data)| InformationResponse { kind, result, data }),
    ]
}

fn config_option() -> impl Strategy<Value = l2cap::ConfigOption> {
    use l2cap::ConfigOption::*;
    prop_oneof![
        any::<u16>().prop_map(Mtu),
        any::<u16>().prop_map(FlushTimeout),
        vec(any::<u8>(), 2..30).prop_map(|data| Qos { service: data[1], data }),
        vec(any::<u8>(), 1..30).prop_map(|data| Retransmission { mode: data[0], data }),
        any::<u8>().prop_map(Fcs),
        (any::<u8>(), bytes(256))
            .prop_filter("a kind known", |(kind, _)| !(1..=5).contains(&(kind & 0x7F)))
            .prop_map(|(kind, data)| Other { kind, data }),
    ]
}

fn control_message() -> impl Strategy<Value = rfcomm::Message> {
    use rfcomm::Message::*;
    let dlci = || 0u8..64;
    prop_oneof![
        (dlci(), 0u8..16, any::<u8>(), any::<u16>(), 0u8..8).prop_map(|(dlci, flow, priority, max_frame, credits)| {
            Parameters(rfcomm::Parameters { dlci, flow, priority, max_frame, credits })
        }),
        (dlci(), any::<u8>()).prop_map(|(dlci, signals)| ModemStatus { dlci, signals }),
        bytes(20).prop_map(PortSettings),
        (dlci(), any::<u8>()).prop_map(|(dlci, status)| LineStatus { dlci, status }),
        // Its length takes one byte or two
        bytes(400).prop_map(Test),
        Just(FlowOn),
        Just(FlowOff),
        any::<u8>().prop_map(NotSupported),
    ]
}

fn pairing_message() -> impl Strategy<Value = smp::Message> {
    use smp::Message::*;
    let features = || {
        byte_array().prop_map(|[io, oob, auth, key_size, initiator_keys, responder_keys]: [u8; 6]| smp::Features {
            io,
            oob,
            auth,
            key_size,
            initiator_keys,
            responder_keys,
        })
    };
    prop_oneof![
        features().prop_map(Request),
        features().prop_map(Response),
        byte_array().prop_map(Confirm),
        byte_array().prop_map(Random),
        any::<u8>().prop_map(Failed),
        byte_array().prop_map(EncryptionInformation),
        (any::<u16>(), byte_array()).prop_map(|(ediv, rand)| CentralIdentification { ediv, rand }),
        byte_array().prop_map(IdentityInformation),
        (any::<bool>(), byte_array()).prop_map(|(random, a)| IdentityAddress { random, addr: BdAddr(a) }),
        byte_array().prop_map(SigningInformation),
        any::<u8>().prop_map(|auth| SecurityRequest { auth }),
        (byte_array(), byte_array()).prop_map(|(x, y)| PublicKey(x, y)),
        byte_array().prop_map(DhKeyCheck),
    ]
}

fn av_body() -> impl Strategy<Value = avrcp::Body> {
    prop_oneof![
        Just(avrcp::Body::UnitInfo),
        Just(avrcp::Body::SubunitInfo),
        (0u8..0x80, any::<bool>(), bytes(256)).prop_map(|(operation, pressed, data)| avrcp::Body::PassThrough {
            operation,
            pressed,
            data
        }),
        (any::<u8>(), bytes(600)).prop_map(|(pdu, params)| avrcp::Body::Vendor { pdu, params }),
    ]
}

/// The events with parameters, whose codes arbitrary bytes seldom hit, and
/// the subevents of LE
fn event() -> impl Strategy<Value = Vec<u8>> {
    let le = (0u8..0x30, bytes(254)).prop_map(|(sub, rest)| (0x3E, [&[sub][..], &rest].concat()));
    let codes = [1u8, 2, 3, 4, 5, 6, 7, 8, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13, 0x14];
    let more = [0x16u8, 0x17, 0x18, 0x22, 0x2C, 0x2F, 0x30, 0x31, 0x33, 0x34, 0x35, 0x36, 0x3B, 0x59];
    let code = proptest::sample::select([&codes[..], &more].concat());
    // A count of 0 to 3 in front of a list, else it is seldom whole
    let list = (code.clone(), 0u8..4, bytes(255))
        .prop_map(|(c, n, rest)| (c, [&[n][..], &rest[..rest.len().min(254)]].concat()));
    let plain = (code, bytes(256));
    prop_oneof![le, list, plain].prop_map(|(code, params)| [&[code, params.len() as u8][..], &params].concat())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn arbitrary_bytes(data in bytes(600)) {
        let _ = att::Pdu::parse(&data);
        let _ = att::Uuid::parse(&data);
        let _ = avdtp::SepInfo::parse_all(&data);
        let _ = avdtp::Capability::parse_all(&data);
        let _ = avrcp::Frame::parse(&data);
        let _ = avrcp::no_element_attributes(&data);
        let _ = AclHeader::parse(&data);
        let _ = ScoHeader::parse(&data);
        let _ = Event::parse(&data);
        let _ = iso::cig_handles(&data);
        let _ = iso::tx_sync(&data);
        let _ = iso::link_quality(&data);
        let _ = iso::IsoHeader::parse(&data);
        let _ = l2cap::parse_frame(&data);
        let _ = l2cap::parse_signals(&data);
        let _ = l2cap::ConfigOption::parse_all(&data);
        let _ = rfcomm::Frame::parse(&data, true);
        let _ = rfcomm::Frame::parse(&data, false);
        let _ = rfcomm::Message::parse(&data);
        let _ = Element::parse(&mut Reader::new(&data));
        let _ = Pdu::parse(&data);
        let _ = bt_proto::sdp::transaction_of(&data);
        let _ = smp::Message::parse(&data);
        let _ = hfp::At::parse(&String::from_utf8_lossy(&data));
    }

    #[test]
    fn events(packet in event()) {
        if let Ok(event) = Event::parse(&packet) {
            let _ = format!("{event:?}");
        }
    }

    /// Bodies whose length field is right, or off by a little
    #[test]
    fn nearly_right_lengths((body, len) in with_length(300), first in any::<u8>(), second in any::<u8>()) {
        let [lo, hi] = (len as u16).to_le_bytes();
        let _ = Pdu::parse(&[&[first % 8, 0, 1, hi, lo], &body[..]].concat());
        let _ = l2cap::parse_signals(&[&[first % 13, second, lo, hi], &body[..]].concat());
        let _ = AclHeader::parse(&[&[first, second, lo, hi], &body[..]].concat());
        let _ = iso::IsoHeader::parse(&[&[first, second, lo, hi], &body[..]].concat());
        let _ = rfcomm::Message::parse(&[&[first | 1, (len as u8) << 1 | 1], &body[..]].concat());
    }

    #[test]
    fn data_elements(e in element(), rest in bytes(5)) {
        let whole = [e.to_bytes(), rest.clone()].concat();
        let mut r = Reader::new(&whole);
        prop_assert_eq!(Element::parse(&mut r), Ok(e));
        prop_assert_eq!(r.rest(), &rest[..]);
    }

    #[test]
    fn sdp_pdus(pdu in sdp_pdu(), transaction in any::<u16>()) {
        prop_assert_eq!(Pdu::parse(&pdu.encode(transaction)), Ok((transaction, pdu)));
    }

    #[test]
    fn signals(list in vec((any::<u8>(), signal()), 0..6)) {
        let bytes: Vec<u8> = list.iter().flat_map(|(id, s)| s.encode(*id)).collect();
        let parsed = l2cap::parse_signals(&bytes);
        let sent: Vec<_> = list.into_iter().map(|(id, signal)| l2cap::Parsed::Signal { id, signal }).collect();
        prop_assert_eq!(parsed, sent);
    }

    #[test]
    fn config_options(options in vec(config_option(), 0..8)) {
        let bytes = l2cap::ConfigOption::encode_all(&options);
        prop_assert_eq!(l2cap::ConfigOption::parse_all(&bytes), Ok(options));
    }

    #[test]
    fn basic_frames(cid in any::<u16>(), payload in bytes(800)) {
        let frame = l2cap::frame(cid, &payload);
        prop_assert_eq!(l2cap::parse_frame(&frame), Ok((cid, &payload[..])));
    }

    #[test]
    fn pairing_messages(m in pairing_message()) {
        prop_assert_eq!(smp::Message::parse(&m.encode()), Ok(Some(m)));
    }

    #[test]
    fn rfcomm_frames(
        initiator in any::<bool>(),
        kind in 0usize..5,
        dlci in 0u8..64,
        credits in any::<Option<u8>>(),
        data in bytes(1000),
    ) {
        use rfcomm::Kind::*;
        let mut f = rfcomm::Frame::new(initiator, [Sabm, Ua, Dm, Disc, Uih][kind], dlci);
        // Only data on a channel of its own gives credits
        if f.kind == Uih && dlci != 0 {
            f.credits = credits;
            f.poll = credits.is_some();
        }
        f.data = data;
        prop_assert_eq!(rfcomm::Frame::parse(&f.encode(), true), Ok(f));
    }

    #[test]
    fn rfcomm_messages(message in control_message(), command in any::<bool>()) {
        let bytes = message.encode(command);
        prop_assert_eq!(rfcomm::Message::parse(&bytes), Ok(rfcomm::Parsed::Message { command, message }));
    }

    #[test]
    fn av_frames(ctype in 0u8..16, body in av_body()) {
        let f = avrcp::Frame { ctype, body };
        prop_assert_eq!(avrcp::Frame::parse(&f.encode()), Ok(f));
    }

    #[test]
    fn avctp_messages(label in 0u8..16, response in any::<bool>(), invalid_profile in any::<bool>(), profile in any::<u16>(), payload in bytes(600)) {
        let m = avctp::Message { label, response, invalid_profile, profile, payload };
        prop_assert_eq!(avctp::Assembler::default().push(&m.encode()), Ok(Some(m)));
    }

    /// Whatever fragments came before, a whole message is read
    #[test]
    fn avctp_fragments(packets in vec(bytes(300), 0..20), payload in bytes(100)) {
        let mut a = avctp::Assembler::default();
        for p in &packets {
            if let Ok(Some(m)) = a.push(p) {
                prop_assert!(m.payload.len() <= 512);
            }
        }
        let m = avctp::Message { label: 1, response: false, invalid_profile: false, profile: 7, payload };
        prop_assert_eq!(a.push(&m.encode()), Ok(Some(m)));
    }

    #[test]
    fn avdtp_messages(before in vec(bytes(60), 0..20), label in 0u8..16, kind in 0usize..4, signal in 0u8..64, data in bytes(3000), mtu in 0usize..1100) {
        use avdtp::MessageKind::*;
        let mut a = avdtp::Assembler::default();
        for p in &before {
            let _ = a.push(p);
        }
        let m = avdtp::Message { label, kind: [Command, GeneralReject, Accept, Reject][kind], signal, data };
        let packets = m.packets(mtu);
        let (last, first) = packets.split_last().unwrap();
        for p in first {
            prop_assert!(p.len() <= mtu.max(48));
            prop_assert_eq!(a.push(p), Ok(None));
        }
        prop_assert_eq!(a.push(last), Ok(Some(m)));
    }

    #[test]
    fn capabilities(list in vec((any::<u8>(), bytes(256)), 0..10), seps in vec((1u8..63, any::<bool>(), 0u8..16, any::<bool>()), 0..20)) {
        let list: Vec<_> = list.into_iter().map(|(category, data)| avdtp::Capability { category, data }).collect();
        prop_assert_eq!(avdtp::Capability::parse_all(&avdtp::Capability::encode_all(&list)), Ok(list));
        let seps: Vec<_> = seps
            .into_iter()
            .map(|(seid, in_use, media_type, sink)| avdtp::SepInfo { seid, in_use, media_type, sink })
            .collect();
        prop_assert_eq!(avdtp::SepInfo::parse_all(&avdtp::SepInfo::encode_all(&seps)), seps);
    }

    /// The same commands, wherever the bytes are cut
    #[test]
    fn at_commands_in_pieces(data in "(AT\\+[A-Z]{2,5}[=?0-9,]{0,9}\r|[ -~\r\n]{0,20}){0,12}", cuts in vec(0usize..40, 0..20)) {
        let whole = hfp::Lines::default().push(data.as_bytes());
        let mut lines = hfp::Lines::default();
        let mut rest = data.as_bytes();
        let mut pieces = Vec::new();
        for n in cuts {
            let (piece, more) = rest.split_at(n.min(rest.len()));
            pieces.extend(lines.push(piece));
            rest = more;
        }
        pieces.extend(lines.push(rest));
        prop_assert_eq!(pieces, whole);
    }

    #[test]
    fn data_packets(handle in 0u16..0x0F00, boundary in 0usize..3, data in bytes(700), sequence in any::<u16>(), fragment in 0usize..4) {
        let boundary = [Boundary::FirstNonFlushable, Boundary::Continuing, Boundary::FirstFlushable][boundary];
        let h = AclHeader { handle, boundary };
        let packet = [&h.to_bytes(data.len() as u16)[..], &data].concat();
        prop_assert_eq!(AclHeader::parse(&packet), Ok((h, &data[..])));

        let short = &data[..data.len().min(255)];
        let h = ScoHeader { handle, status: 0 };
        let packet = [&h.to_bytes(short.len() as u8)[..], short].concat();
        prop_assert_eq!(ScoHeader::parse(&packet), Ok((h, short)));

        use iso::Fragment::*;
        let fragment = [First, Continuing, Complete, Last][fragment];
        let sdu = matches!(fragment, First | Complete).then_some((sequence, data.len() as u16));
        let h = iso::IsoHeader { handle, fragment };
        let packet = h.packet(sdu, &data);
        let (header, read, rest) = iso::IsoHeader::parse(&packet).unwrap();
        prop_assert_eq!((header, rest), (h, &data[..]));
        prop_assert_eq!(read.map(|s| (s.sequence, s.len)), sdu);
    }

    #[test]
    fn addresses(bytes in byte_array::<6>(), text in "[0-9A-Fa-f:\u{e9}+-]{0,20}") {
        let addr = BdAddr(bytes);
        prop_assert_eq!(addr.to_string().parse(), Ok(addr));
        prop_assert_eq!(BdAddr::from_wire(addr.to_wire()), addr);
        let _ = text.parse::<BdAddr>();
    }
}
