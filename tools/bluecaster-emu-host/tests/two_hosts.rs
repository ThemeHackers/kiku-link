//! Two hosts on the virtual link, in virtual time and without threads.

use std::time::Duration;

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::sdp::{self, Element, Record, attribute, uuid};
use bluecaster_emu_host::{
    Address, Advertising, Config, Event, Failure, Host, Identity, IoCapability, OwnAddress, PairingRules, Reply,
    Ticket, data,
};
use bt_virtual_controller::{BdAddr, Config as ControllerConfig, ControllerId, LeConfig, Link};

const A: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x01];
const B: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x02];

struct Two {
    link: Link,
    ids: [ControllerId; 2],
    hosts: [Host; 2],
    events: [Vec<Event>; 2],
}

fn rules(io: IoCapability, protected: bool) -> PairingRules {
    PairingRules { io, protected, bonding: true }
}

const JUST_WORKS: PairingRules = PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true };

impl Two {
    fn new(pairing: [PairingRules; 2]) -> Two {
        let mut link = Link::new();
        let ids = [A, B].map(|address| {
            // Small buffers: every longer frame is cut and put together
            let le = LeConfig { buffers: Some((27, 3)), ..LeConfig::default() };
            let config = ControllerConfig {
                secure_connections: true,
                le: Some(le),
                acl_length: 100,
                acl_packets: 2,
                ..ControllerConfig::new(BdAddr(address))
            };
            let id = link.add(config).expect("an address of its own");
            link.connect_host(id);
            id
        });
        let host = |i: usize| {
            let config = Config {
                name: format!("Host {i}"),
                class_of_device: 0x2540,
                pairing: pairing[i],
                identity: Identity { address: None, key: [i as u8 + 1; 16] },
            };
            Host::new(config, KeyStore::in_memory())
        };
        let mut two = Two { link, ids, hosts: [host(0), host(1)], events: [Vec::new(), Vec::new()] };
        two.run();
        assert!(two.hosts.iter().all(Host::is_ready));
        assert_eq!(two.hosts[1].address(), Address::public(B));
        two
    }

    /// Until nothing moves any more
    fn run(&mut self) {
        loop {
            let mut moved = false;
            for i in 0..2 {
                while let Some(packet) = self.hosts[i].to_controller() {
                    self.link.from_host(self.ids[i], &packet).expect("a whole packet");
                    moved = true;
                }
                let packets: Vec<Vec<u8>> = self.link.to_host(self.ids[i]).collect();
                for packet in packets {
                    self.hosts[i].from_controller(&packet);
                    moved = true;
                }
                self.events[i].extend(std::iter::from_fn(|| self.hosts[i].next_event()));
            }
            if !moved {
                return;
            }
        }
    }

    /// Lets time pass
    fn sleep(&mut self, seconds: u64) {
        self.run();
        let end = self.link.now() + Duration::from_secs(seconds);
        while let Some(next) = self.link.next_timeout().filter(|t| *t <= end) {
            self.link.advance(next);
            self.run();
        }
        self.link.advance(end);
        self.run();
    }

    fn ask(&mut self, host: usize, ask: impl FnOnce(&mut Host) -> Ticket) -> Result<Reply, Failure> {
        let ticket = ask(&mut self.hosts[host]);
        self.run();
        if let Some(result) = self.hosts[host].result(ticket) {
            return result;
        }
        self.sleep(40);
        self.hosts[host].result(ticket).expect("a result within 40 s")
    }

    fn connect(&mut self) -> u16 {
        self.hosts[1].set_visible(true);
        self.run();
        let Ok(Reply::Link(link)) = self.ask(0, |h| h.connect(Address::public(B))) else { panic!("no link") };
        link
    }

    fn connect_le(&mut self, own: OwnAddress) -> (u16, Address) {
        let data = data::field(data::NAME, b"LE");
        let advertising = Advertising { own, data, scan_response: Vec::new() };
        let address = self.hosts[1].start_advertising(&advertising);
        self.run();
        let ticket = self.hosts[0].connect_le(address, false);
        self.sleep(2);
        let Some(Ok(Reply::Link(link))) = self.hosts[0].result(ticket) else { panic!("no LE link") };
        (link, address)
    }

    fn other_link(&self) -> u16 {
        self.hosts[1].links().next().unwrap().handle
    }

    fn has(&self, host: usize, wanted: impl Fn(&Event) -> bool) -> bool {
        self.events[host].iter().any(wanted)
    }

    fn assert_no_problems(&self) {
        for events in &self.events {
            let problems: Vec<&Event> = events.iter().filter(|e| matches!(e, Event::Problem(_))).collect();
            assert!(problems.is_empty(), "{problems:?}");
        }
    }
}

#[test]
fn devices_are_found_by_inquiry_and_by_name() {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].set_visible(true);
    two.hosts[0].inquire(4);
    two.sleep(8);
    let found = two.events[0].iter().find_map(|e| match e {
        Event::InquiryResult { address, class_of_device, data, .. } => {
            Some((*address, *class_of_device, data::name(data)))
        }
        _ => None,
    });
    assert_eq!(found, Some((Address::public(B), 0x2540, Some("Host 1".into()))));
    assert!(two.has(0, |e| *e == Event::InquiryEnded));
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.remote_name(Address::public(B))), Ok(Reply::Bytes(b"Host 1".to_vec())));
    assert_eq!(two.ask(0, |h| h.close_link(link)), Ok(Reply::Done));
    assert!(two.has(1, |e| matches!(e, Event::Disconnected { reason: 0x13, .. })));
    two.assert_no_problems();
}

#[test]
fn nobody_answers_a_page_unless_visible() {
    let mut two = Two::new([JUST_WORKS; 2]);
    assert_eq!(two.ask(0, |h| h.connect(Address::public(B))), Err(Failure::Status(4)));
}

#[test]
fn classic_pairing_leaves_a_key_for_later() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.authenticate(link)), Ok(Reply::Done));
    assert_eq!(two.ask(0, |h| h.encrypt(link)), Ok(Reply::Done));
    for host in 0..2 {
        assert!(two.has(host, |e| matches!(e, Event::Paired(_))));
        assert!(two.has(host, |e| matches!(e, Event::EncryptionChanged(l) if l.encrypted)));
    }
    two.ask(0, |h| h.close_link(link)).unwrap();
    two.events = [Vec::new(), Vec::new()];
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.authenticate(link)), Ok(Reply::Done));
    assert!(!two.has(0, |e| matches!(e, Event::Paired(_))), "the key of before is good");
}

#[test]
fn a_keyboard_types_the_passkey() {
    let mut two = Two::new([rules(IoCapability::DisplayYesNo, true), rules(IoCapability::KeyboardOnly, true)]);
    let link = two.connect();
    let ticket = two.hosts[0].authenticate(link);
    two.run();
    let shown = two.events[0].iter().find_map(|e| match e {
        Event::NumberShown { number, .. } => Some(*number),
        _ => None,
    });
    assert!(two.has(1, |e| matches!(e, Event::PasskeyWanted(_))));
    let other = two.other_link();
    two.hosts[1].enter_passkey(other, shown);
    two.run();
    assert_eq!(two.hosts[0].result(ticket), Some(Ok(Reply::Done)));
}

#[test]
fn channels_carry_data_both_ways() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.open_channel(link, 0x11)), Err(Failure::ChannelRefused(2)));
    two.hosts[1].listen(0x11);
    let Ok(Reply::Channel(channel)) = two.ask(0, |h| h.open_channel(link, 0x11)) else { panic!("no channel") };
    let long: Vec<u8> = (0..1000).map(|i| i as u8).collect();
    two.hosts[0].send(channel, &long);
    two.run();
    let other = two.events[1].iter().find_map(|e| match e {
        Event::ChannelOpened { channel, psm: 0x11, .. } => Some(*channel),
        _ => None,
    });
    let other = other.expect("the other side knows");
    assert!(two.has(1, |e| *e == Event::ChannelData { channel: other, data: long.clone() }));
    two.hosts[1].send(other, b"back");
    two.run();
    assert!(two.has(0, |e| *e == Event::ChannelData { channel, data: b"back".to_vec() }));
    assert_eq!(two.ask(0, |h| h.close_channel(channel)), Ok(Reply::Done));
    assert!(two.has(1, |e| *e == Event::ChannelClosed { channel: other }));
    assert!(two.hosts[0].all_sent(link));
}

#[test]
fn services_are_found() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.find_services(link, uuid::OBJECT_PUSH)), Ok(Reply::Records(Vec::new())));
    let protocols = Element::Sequence(vec![
        Element::Sequence(vec![Element::Uuid(uuid::L2CAP)]),
        Element::Sequence(vec![Element::Uuid(uuid::RFCOMM), Element::U8(9)]),
    ]);
    let record = Record::from([
        (attribute::SERVICE_CLASSES, Element::Sequence(vec![Element::Uuid(uuid::OBJECT_PUSH)])),
        (attribute::PROTOCOLS, protocols),
        (attribute::NAME, Element::Text(vec![b'n'; 5000])),
    ]);
    two.hosts[1].add_record(0x10003, record);
    let found = two.ask(0, |h| h.find_services(link, uuid::OBJECT_PUSH));
    let Ok(Reply::Records(found)) = found else { panic!("{found:?}") };
    assert_eq!(sdp::rfcomm_channel(&found[0]), Some(9));
    assert_eq!(found[0][&attribute::NAME], Element::Text(vec![b'n'; 5000]));
}

#[test]
fn streams_carry_more_than_the_window() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    two.hosts[1].listen_rfcomm(9);
    let refused = two.ask(0, |h| h.open_stream(link, 8));
    assert!(matches!(refused, Err(Failure::Other(_))), "{refused:?}");
    let Ok(Reply::Stream(stream)) = two.ask(0, |h| h.open_stream(link, 9)) else { panic!("no stream") };
    let sent: Vec<u8> = (0..100_000_u32).map(|i| (i % 251) as u8).collect();
    two.hosts[0].write(stream, &sent);
    two.run();
    let received = |events: &[Event]| -> Vec<u8> {
        let data = events.iter().filter_map(|e| if let Event::StreamData { data, .. } = e { Some(data) } else { None });
        data.flatten().copied().collect()
    };
    assert!(received(&two.events[1]) == sent);
    let other = two.events[1].iter().find_map(|e| match e {
        Event::StreamOpened { stream, channel: 9, .. } => Some(*stream),
        _ => None,
    });
    two.hosts[1].write(other.unwrap(), b"thanks");
    two.run();
    assert_eq!(received(&two.events[0]), b"thanks");
    assert_eq!(two.ask(0, |h| h.close_stream(stream)), Ok(Reply::Done));
    assert_eq!(two.ask(0, |h| h.close_rfcomm(link)), Ok(Reply::Done));
    assert!(two.has(1, |e| matches!(e, Event::StreamClosed { .. })));
    two.assert_no_problems();
}

#[test]
fn a_lost_link_ends_what_waits() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    two.hosts[1].listen(0x11);
    let Ok(Reply::Channel(channel)) = two.ask(0, |h| h.open_channel(link, 0x11)) else { panic!("no channel") };
    let other = two.other_link();
    let search = two.hosts[0].find_services(link, uuid::OBJECT_PUSH);
    two.hosts[1].disconnect(other, 0x15);
    two.run();
    assert_eq!(two.hosts[0].result(search), Some(Err(Failure::LinkDown)));
    assert!(two.has(0, |e| *e == Event::ChannelClosed { channel }));
    assert!(two.has(0, |e| matches!(e, Event::Disconnected { reason: 0x15, .. })));
    assert_eq!(two.ask(0, |h| h.open_channel(link, 0x11)), Err(Failure::LinkDown));
}

#[test]
fn le_devices_are_seen() {
    for legacy in [false, true] {
        let mut two = Two::new([JUST_WORKS; 2]);
        let data = data::field(data::NAME, b"LE");
        let advertising = Advertising { own: OwnAddress::Private, data, scan_response: Vec::new() };
        let address = two.hosts[1].start_advertising(&advertising);
        assert!(address.is_resolvable());
        assert!(two.ask(0, |h| h.set_scanning(true, legacy)).is_ok());
        two.sleep(1);
        let seen = |e: &Event| {
            matches!(e, Event::Advertisement { address: a, connectable: true, data, .. }
            if *a == address && data::name(data).as_deref() == Some("LE"))
        };
        assert!(two.has(0, seen), "legacy: {legacy}");
        assert!(two.ask(0, |h| h.set_scanning(false, legacy)).is_ok());
        two.assert_no_problems();
    }
}

#[test]
fn le_pairing_and_the_way_back_with_another_address() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let (link, first) = two.connect_le(OwnAddress::Private);
    assert_eq!(two.ask(0, |h| h.pair_le(link)), Ok(Reply::Done));
    assert!(two.has(1, |e| matches!(e, Event::Paired(l) if l.encrypted)));
    assert_eq!(two.hosts[0].identity_of(link), Some(Address::public(B)));
    two.ask(0, |h| h.close_link(link)).unwrap();
    two.events = [Vec::new(), Vec::new()];
    let (link, second) = two.connect_le(OwnAddress::Private);
    assert_ne!(first, second);
    assert_eq!(two.hosts[0].identity_of(link), Some(Address::public(B)));
    assert_eq!(two.ask(0, |h| h.encrypt(link)), Ok(Reply::Done));
    assert!(two.has(1, |e| matches!(e, Event::EncryptionChanged(l) if l.encrypted)));
    assert!(!two.has(1, |e| matches!(e, Event::Paired(_))));
}

/// The number one side shows, typed on the other
fn pair_with_passkey(typed: impl Fn(u32) -> Option<u32>, central_types: bool) -> Result<Reply, Failure> {
    let (shows, types) = (rules(IoCapability::DisplayYesNo, true), rules(IoCapability::KeyboardOnly, true));
    let mut two = Two::new(if central_types { [types, shows] } else { [shows, types] });
    let (link, _) = two.connect_le(OwnAddress::Public);
    let ticket = two.hosts[0].pair_le(link);
    two.run();
    let (showing, typing) = if central_types { (1, 0) } else { (0, 1) };
    let number = two.events[showing].iter().find_map(|e| match e {
        Event::NumberShown { number, .. } => Some(*number),
        _ => None,
    });
    assert!(two.has(typing, |e| matches!(e, Event::PasskeyWanted(_))));
    let on = if central_types { link } else { two.other_link() };
    two.hosts[typing].enter_passkey(on, typed(number.expect("a passkey is shown")));
    two.run();
    two.hosts[0].result(ticket).expect("a result")
}

#[test]
fn le_passkeys_are_checked() {
    for central_types in [false, true] {
        assert_eq!(pair_with_passkey(Some, central_types), Ok(Reply::Done));
        assert!(pair_with_passkey(|n| Some(n ^ 1 << 7), central_types).is_err());
        assert!(pair_with_passkey(|_| None, central_types).is_err());
    }
}

#[test]
fn le_numbers_to_compare_are_the_same() {
    let mut two = Two::new([rules(IoCapability::DisplayYesNo, true); 2]);
    let (link, _) = two.connect_le(OwnAddress::Public);
    assert_eq!(two.ask(0, |h| h.pair_le(link)), Ok(Reply::Done));
    let shown = [0, 1].map(|host| {
        two.events[host].iter().find_map(|e| match e {
            Event::NumberShown { number, .. } => Some(*number),
            _ => None,
        })
    });
    assert!(shown[0].is_some() && shown[0] == shown[1], "{shown:?}");
}

#[test]
fn gatt_values_are_protected_and_told() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let value = Characteristic {
        uuid: 0x2A4D,
        properties: property::READ | property::NOTIFY | property::WRITE,
        protected: true,
        value: b"value".to_vec(),
        descriptors: vec![(0x2908, vec![1, 1])],
    };
    let handles = two.hosts[1].add_service(Service { uuid: 0x1812, characteristics: vec![value] });
    let (link, _) = two.connect_le(OwnAddress::Public);
    // Service, characteristic, value, descriptor, client configuration
    assert_eq!(handles, [3]);
    assert_eq!(two.ask(0, |h| h.att_request(link, &[0x0A, 3, 0])), Ok(Reply::Bytes(vec![1, 0x0A, 3, 0, 0x0F])));
    two.ask(0, |h| h.pair_le(link)).unwrap();
    let mut ask = |request: &[u8]| match two.ask(0, |h| h.att_request(link, request)) {
        Ok(Reply::Bytes(answer)) => answer,
        other => panic!("{other:?}"),
    };
    assert_eq!(ask(&[0x0A, 3, 0]), b"\x0Bvalue");
    assert_eq!(ask(&[0x06, 1, 0, 0xFF, 0xFF, 0, 0x28, 0x12, 0x18]), [7, 1, 0, 5, 0]);
    assert_eq!(ask(&[0x10, 1, 0, 0xFF, 0xFF, 0, 0x28]), [0x11, 6, 1, 0, 5, 0, 0x12, 0x18]);
    assert_eq!(ask(&[0x10, 2, 0, 0xFF, 0xFF, 0, 0x28]), [1, 0x10, 2, 0, 0x0A]);
    assert_eq!(ask(&[0x04, 4, 0, 5, 0]), [5, 1, 4, 0, 8, 0x29, 5, 0, 2, 0x29]);
    assert_eq!(ask(&[0x12, 4, 0, 1]), [1, 0x12, 4, 0, 3], "a descriptor that cannot be written");
    assert_eq!(ask(&[0x12, 5, 0, 1, 0]), [0x13]);
    assert_eq!(ask(&[0x0A, 5, 0]), [0x0B, 1, 0]);
    assert_eq!(ask(&[0x12, 3, 0, 7]), [0x13]);
    assert!(two.has(1, |e| matches!(e, Event::Subscribed { handle: 3, on: true, .. })));
    assert!(two.has(1, |e| matches!(e, Event::Written { handle: 3, value, .. } if *value == [7])));
    let other = two.other_link();
    two.hosts[1].notify(other, 3, &[8, 9]);
    two.run();
    assert!(two.has(0, |e| matches!(e, Event::Notified { handle: 3, value, .. } if *value == [8, 9])));
}

/// As by an adapter that is shared: the command itself is refused
#[test]
fn a_refused_connect_can_be_tried_again() {
    let mut host = Host::new(
        Config {
            name: "Host".into(),
            class_of_device: 0,
            pairing: JUST_WORKS,
            identity: Identity { address: None, key: [0; 16] },
        },
        KeyStore::in_memory(),
    );
    const CREATE_CONNECTION: [u8; 2] = [0x05, 0x04];
    const UNACCEPTABLE_ADDRESS: u8 = 0x0F;
    // Every command succeeds, without a result, but this one
    let answer = |host: &mut Host| {
        let mut refused = 0;
        while let Some(packet) = host.to_controller() {
            let [low, high] = [packet[1], packet[2]];
            if [low, high] == CREATE_CONNECTION {
                refused += 1;
                host.from_controller(&[4, 0x0F, 4, UNACCEPTABLE_ADDRESS, 1, low, high]);
            } else {
                let result = [0; 64];
                host.from_controller(&[&[4, 0x0E, 68, 1, low, high, 0], &result[..]].concat());
            }
        }
        refused
    };
    answer(&mut host);
    for _ in 0..2 {
        let ticket = host.connect(Address::public(B));
        assert_eq!(answer(&mut host), 1);
        assert_eq!(host.result(ticket), Some(Err(Failure::Status(UNACCEPTABLE_ADDRESS))));
    }
}
