//! Two hosts on the virtual link, in virtual time and without threads.

use std::time::Duration;

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::sdp::{self, Element, Record, attribute, uuid};
use bluecaster_emu_host::{
    Address, Advertising, ChannelAnswer, Config, Event, Extended, Failure, Host, Identity, IoCapability, IsoDirection,
    KeyRefusal, LeChannelLimits, LeKeys, OwnAddress, PairingRules, Reply, Ticket, Uuid, Voice, data,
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
            let le = LeConfig { buffers: Some((27, 3)), iso_buffers: Some((960, 24)), ..LeConfig::default() };
            let config = ControllerConfig {
                secure_connections: true,
                le: Some(le),
                acl_length: 100,
                acl_packets: 2,
                sco: Some((60, 8)),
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
fn the_application_decides_on_channels() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    two.hosts[1].listen(0x19);
    two.hosts[1].ask_about_channels();
    let mut ask = |answer: Option<ChannelAnswer>| {
        two.events[1].clear();
        let ticket = two.hosts[0].open_channel(link, 0x19);
        two.run();
        let request = two.events[1].iter().find_map(|e| match e {
            Event::ChannelRequested(request) => Some(*request),
            _ => None,
        });
        let request = request.expect("it is asked");
        assert_eq!(request.psm, 0x19);
        if let Some(answer) = answer {
            two.hosts[1].answer_channel(request, answer);
            two.run();
        }
        (two.hosts[0].result(ticket), two.has(1, |e| matches!(e, Event::ChannelOpened { .. })))
    };
    assert_eq!(ask(Some(ChannelAnswer::Refuse(4))), (Some(Err(Failure::ChannelRefused(4))), false));
    assert_eq!(ask(None), (None, false));
    assert_eq!(ask(Some(ChannelAnswer::LeaveUnconfigured)), (None, false));
    let (result, opened) = ask(Some(ChannelAnswer::Accept));
    assert!(matches!(result, Some(Ok(Reply::Channel(_)))) && opened, "{result:?}");
}

#[test]
fn a_close_can_be_confirmed_late() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    two.hosts[1].listen(0x11);
    two.hosts[1].hold_next_close(0x11);
    let Ok(Reply::Channel(channel)) = two.ask(0, |h| h.open_channel(link, 0x11)) else { panic!("no channel") };
    let ticket = two.hosts[0].close_channel(channel);
    two.run();
    assert_eq!(two.hosts[0].result(ticket), None);
    let held = two.events[1].iter().find_map(|e| if let Event::CloseHeld(held) = e { Some(*held) } else { None });
    assert!(!two.has(1, |e| matches!(e, Event::ChannelClosed { .. })));
    two.hosts[1].confirm_close(held.expect("it is told"));
    two.run();
    assert_eq!(two.hosts[0].result(ticket), Some(Ok(Reply::Done)));
    // Only that one
    let Ok(Reply::Channel(channel)) = two.ask(0, |h| h.open_channel(link, 0x11)) else { panic!("no channel") };
    assert_eq!(two.ask(0, |h| h.close_channel(channel)), Ok(Reply::Done));
}

#[test]
fn a_search_is_told_once_answered() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    assert!(!two.has(1, |e| matches!(e, Event::Searched(_))));
    two.ask(0, |h| h.find_services(link, uuid::OBJECT_PUSH)).unwrap();
    assert!(two.has(1, |e| matches!(e, Event::Searched(_))));
}

#[test]
fn early_data_comes_with_the_first_credits() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    two.hosts[1].listen_rfcomm(9);
    two.hosts[1].send_early(9, b"AT\r");
    let Ok(Reply::Stream(stream)) = two.ask(0, |h| h.open_stream(link, 9)) else { panic!("no stream") };
    assert!(two.has(1, |e| matches!(e, Event::EarlySent { credits: 1.., .. })));
    assert!(two.has(0, |e| *e == Event::StreamData { stream, data: b"AT\r".to_vec() }), "{:?}", two.events[0]);
    // The credits hold for what comes after it
    let sent = vec![7; 20_000];
    two.hosts[0].write(stream, &sent);
    two.run();
    let received = two.events[1]
        .iter()
        .filter_map(|e| if let Event::StreamData { data, .. } = e { Some(data.len()) } else { None });
    assert_eq!(received.sum::<usize>(), sent.len());
}

#[test]
fn a_device_can_keep_its_name_from_inquiries() {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].set_inquiry_data(&[]);
    two.hosts[1].set_visible(true);
    two.hosts[0].inquire(4);
    two.sleep(8);
    let nameless = |e: &Event| matches!(e, Event::InquiryResult { data, .. } if data::name(data).is_none());
    assert!(two.has(0, nameless));
    assert_eq!(two.ask(0, |h| h.remote_name(Address::public(B))), Ok(Reply::Bytes(b"Host 1".to_vec())));
}

#[test]
fn a_host_that_ignores_a_link_answers_nothing_on_it() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    two.hosts[1].listen(0x11);
    let other = two.other_link();
    two.hosts[1].ignore_data(other);
    let ticket = two.hosts[0].open_channel(link, 0x11);
    two.sleep(5);
    assert_eq!(two.hosts[0].result(ticket), None);
    assert!(!two.has(1, |e| matches!(e, Event::ChannelOpened { .. })));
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

/// Whom the first host sees advertise in a second
fn seen(two: &mut Two, legacy: bool) -> Vec<Address> {
    two.events[0].clear();
    two.ask(0, |h| h.set_scanning(true, legacy)).unwrap();
    two.sleep(1);
    two.ask(0, |h| h.set_scanning(false, legacy)).unwrap();
    let address = |e: &Event| if let Event::Advertisement { address, .. } = e { Some(*address) } else { None };
    let mut seen: Vec<Address> = two.events[0].iter().filter_map(address).collect();
    seen.dedup();
    seen
}

#[test]
fn the_controller_recognizes_paired_devices_if_told_to() {
    // Through the accept list with the commands of Bluetooth 4, else with
    // those of Bluetooth 5: a controller refuses a mix
    for accept_list in [true, false] {
        let mut two = Two::new([JUST_WORKS; 2]);
        assert_eq!(two.ask(0, |h| h.set_resolving(true)), Ok(Reply::Bytes(vec![0])));
        let private = bluecaster_emu_host::private_address(&[2; 16]);
        let advertising = Advertising { own: OwnAddress::Chosen(private), data: Vec::new(), scan_response: Vec::new() };
        assert_eq!(two.hosts[1].start_advertising(&advertising), private);
        let ticket = two.hosts[0].connect_le(private, accept_list);
        two.sleep(2);
        let Some(Ok(Reply::Link(link))) = two.hosts[0].result(ticket) else { panic!("no LE link") };
        assert_eq!(two.ask(0, |h| h.pair_le(link)), Ok(Reply::Done));
        two.ask(0, |h| h.close_link(link)).unwrap();

        two.hosts[1].start_advertising(&advertising);
        two.run();
        assert_eq!(seen(&mut two, accept_list), [Address::public(B)], "by the key that pairing left");
        let ticket = two.hosts[0].connect_le(Address::public(B), accept_list);
        two.sleep(2);
        let Some(Ok(Reply::Link(link))) = two.hosts[0].result(ticket) else { panic!("no LE link again") };
        assert_eq!(two.hosts[0].identity_of(link), Some(Address::public(B)));
        assert_eq!(two.ask(0, |h| h.encrypt(link)), Ok(Reply::Done));
        two.ask(0, |h| h.close_link(link)).unwrap();

        two.hosts[1].start_advertising(&advertising);
        two.run();
        assert_eq!(two.ask(0, |h| h.set_resolving(false)), Ok(Reply::Bytes(vec![0])));
        assert_eq!(seen(&mut two, accept_list), [private]);
        two.assert_no_problems();
    }
}

#[test]
fn many_devices_can_advertise_in_turn() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let crowd = [1, 2, 3].map(|n| Address::random([0xC1, 0, 0, 0, 0, n]));
    let own = OwnAddress::Chosen(crowd[0]);
    two.hosts[1].start_advertising(&Advertising { own, data: Vec::new(), scan_response: Vec::new() });
    two.hosts[1].stop_advertising();
    two.ask(0, |h| h.set_scanning(true, false)).unwrap();
    two.events[0].clear();
    for address in crowd {
        assert_eq!(two.ask(1, |h| h.advertise_once(address)), Ok(Reply::Bytes(vec![0])));
    }
    two.sleep(1);
    let mut heard: Vec<Address> = two.events[0]
        .iter()
        .filter_map(|e| if let Event::Advertisement { address, .. } = e { Some(*address) } else { None })
        .collect();
    // A scan response is an event of its own
    heard.dedup();
    assert_eq!(heard, crowd);
    two.assert_no_problems();
}

#[test]
fn being_found_and_being_connected_to_are_two_things() {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].set_inquiry_response(&[0x1105]);
    two.hosts[1].set_scan(false, true);
    two.hosts[0].inquire(4);
    two.sleep(8);
    let services = two.events[0].iter().find_map(|e| match e {
        Event::InquiryResult { data, .. } => Some((data::name(data), data::services(data))),
        _ => None,
    });
    assert_eq!(services, Some((Some("Host 1".into()), vec![0x1105])));
    assert_eq!(two.ask(0, |h| h.connect(Address::public(B))), Err(Failure::Status(4)));
    two.events[0].clear();
    two.hosts[1].set_scan(true, false);
    two.hosts[0].inquire(4);
    two.sleep(8);
    assert!(!two.has(0, |e| matches!(e, Event::InquiryResult { .. })));
    assert!(two.ask(0, |h| h.connect(Address::public(B))).is_ok());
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

#[test]
fn the_application_can_answer_writes_and_indicate() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let changed = two.hosts[1].add_generic_attribute_service(true);
    let value = Characteristic {
        uuid: 0x2B7E,
        properties: property::READ | property::WRITE | property::NOTIFY,
        protected: false,
        value: vec![5; 40],
        descriptors: Vec::new(),
    };
    let handle = two.hosts[1].add_service(Service { uuid: 0x1844, characteristics: vec![value] })[0];
    assert_eq!((changed, handle), (3, 11));
    two.hosts[1].ask_before_writing(handle);
    two.hosts[1].set_own_mtu(30);
    let (link, _) = two.connect_le(OwnAddress::Public);
    let ask = |two: &mut Two, request: &[u8]| match two.ask(0, |h| h.att_request(link, request)) {
        Ok(Reply::Bytes(answer)) => answer,
        other => panic!("{other:?}"),
    };
    assert_eq!(ask(&mut two, &[2, 200, 0]), [3, 30, 0]);
    assert_eq!(ask(&mut two, &[0x0A, 11, 0]).len(), 30, "as much as fits");
    assert!(two.has(1, |e| matches!(e, Event::Read { handle: 11, .. })));
    // The answer is the application's, and so is the value
    for (result, answer) in [(Err(0x80), &[1, 0x12, 11, 0, 0x80][..]), (Ok(()), &[0x13])] {
        let ticket = two.hosts[0].att_request(link, &[0x12, 11, 0, 4, 9]);
        two.run();
        assert_eq!(two.hosts[0].result(ticket), None);
        assert!(two.has(1, |e| matches!(e, Event::WriteAsked { handle: 11, value, .. } if *value == [4, 9])));
        let other = two.other_link();
        two.hosts[1].answer_write(other, 11, result);
        two.run();
        assert_eq!(two.hosts[0].result(ticket), Some(Ok(Reply::Bytes(answer.to_vec()))));
    }
    two.hosts[1].store_value(11, &[1]);
    assert_eq!(ask(&mut two, &[0x0A, 11, 0]), [0x0B, 1]);

    assert_eq!(ask(&mut two, &[0x12, 4, 0, 2, 0]), [0x13]);
    assert!(two.has(1, |e| matches!(e, Event::Subscribed { handle: 3, on: true, .. })));
    let other = two.other_link();
    two.hosts[1].indicate(other, changed, &[1, 0, 0xFF, 0xFF]);
    two.run();
    assert!(two.has(0, |e| matches!(e, Event::Notified { handle: 3, value, .. } if *value == [1, 0, 0xFF, 0xFF])));
    // The hash changes with the services
    let first = ask(&mut two, &[0x0A, 8, 0]);
    two.hosts[1].add_service(Service { uuid: 0xFFF0, characteristics: Vec::new() });
    let second = ask(&mut two, &[0x0A, 8, 0]);
    assert!(first.len() == 17 && second.len() == 17 && first != second);
    two.hosts[1].ignore_att_requests();
    assert_eq!(ask(&mut two, &[2, 200, 0]), [3, 30, 0]);
    let ticket = two.hosts[0].att_request(link, &[0x0A, 11, 0]);
    two.run();
    assert_eq!(two.hosts[0].result(ticket), None);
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

/// A paired BR/EDR link; `rule`: what the second host does about LE keys
fn encrypted_link(rule: LeKeys) -> (Two, u16) {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].set_le_keys(rule);
    let link = two.connect();
    two.ask(0, |h| h.authenticate(link)).unwrap();
    two.ask(0, |h| h.encrypt(link)).unwrap();
    (two, link)
}

#[test]
fn le_keys_are_made_from_the_link_key() {
    let (mut two, link) = encrypted_link(LeKeys::Made);
    two.hosts[0].ask_le_keys(link);
    two.run();
    for host in 0..2 {
        assert!(two.has(host, |e| matches!(e, Event::LeKeysMade { .. })));
    }
    let keys = two.hosts[0].keys_of(Address::public(B)).unwrap();
    let others = two.hosts[1].keys_of(Address::public(A)).unwrap();
    assert!(keys.long_term_key.is_some() && keys.long_term_key == others.long_term_key);
    assert_eq!((keys.identity_key, others.identity_key), (Some([2; 16]), Some([1; 16])));
    // They are good for a link over LE
    let (le_link, _) = two.connect_le(OwnAddress::Public);
    assert_eq!(two.ask(0, |h| h.encrypt(le_link)), Ok(Reply::Done));
    two.assert_no_problems();
}

#[test]
fn le_keys_are_not_always_given() {
    let (mut two, link) = encrypted_link(LeKeys::Refused);
    two.hosts[0].ask_le_keys(link);
    two.run();
    assert!(two.has(0, |e| matches!(e, Event::LeKeysFailed { reason: 5, .. })));
    for (rule, asked) in [(LeKeys::Ignored, true), (LeKeys::NotListed, false)] {
        let (mut two, link) = encrypted_link(rule);
        two.hosts[0].ask_le_keys(link);
        two.sleep(5);
        assert_eq!(two.has(1, |e| matches!(e, Event::LeKeysAsked(_))), asked);
        assert!(!two.has(0, |e| matches!(e, Event::LeKeysMade { .. } | Event::LeKeysFailed { .. })));
    }
    // Without encryption there is no key to make them from
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].set_le_keys(LeKeys::Made);
    let link = two.connect();
    two.hosts[0].ask_le_keys(link);
    two.run();
    assert!(two.has(0, |e| matches!(e, Event::LeKeysFailed { reason: 0x0E, .. })));
}

const SMALL: LeChannelLimits = LeChannelLimits { mtu: 100, mps: 30, credits: 4 };

#[test]
fn le_channels_carry_more_than_their_credits() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let (link, _) = two.connect_le(OwnAddress::Public);
    let refused = two.ask(0, |h| h.open_le_channel(link, 0x81, SMALL));
    assert_eq!(refused, Err(Failure::ChannelRefused(2)));
    two.hosts[1].listen_le(0x80, SMALL);
    let Ok(Reply::Channel(ours)) = two.ask(0, |h| h.open_le_channel(link, 0x80, SMALL)) else { panic!("no channel") };
    let opened = |e: &Event| matches!(e, Event::ChannelOpened { psm: 0x80, .. });
    let Some(Event::ChannelOpened { channel: theirs, .. }) = two.events[1].iter().find(|e| opened(e)).cloned() else {
        panic!("not told")
    };
    assert_eq!(two.hosts[0].channel_mtu(ours), 100);
    // Each takes four packets, which are all the credits
    let sdus: Vec<Vec<u8>> = (0..20).map(|i| vec![i; 100]).collect();
    for sdu in &sdus {
        two.hosts[0].send(ours, sdu);
        two.hosts[1].send(theirs, &sdu[..1]);
    }
    two.run();
    let got = |host: usize| -> Vec<Vec<u8>> {
        let data = |e: &Event| if let Event::ChannelData { data, .. } = e { Some(data.clone()) } else { None };
        two.events[host].iter().filter_map(data).collect()
    };
    assert_eq!(got(1), sdus);
    assert_eq!(got(0), sdus.iter().map(|s| s[..1].to_vec()).collect::<Vec<_>>());
    assert_eq!(two.ask(0, |h| h.close_channel(ours)), Ok(Reply::Done));
    assert!(two.has(1, |e| *e == Event::ChannelClosed { channel: theirs }));
    assert!(!two.hosts[1].is_open(theirs));
    two.assert_no_problems();
}

#[test]
fn an_sdu_that_is_too_long_ends_the_channel() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let (link, _) = two.connect_le(OwnAddress::Public);
    two.hosts[1].listen_le(0x80, SMALL);
    let Ok(Reply::Channel(ours)) = two.ask(0, |h| h.open_le_channel(link, 0x80, SMALL)) else { panic!("no channel") };
    two.hosts[0].send(ours, &[0; 101]);
    two.run();
    assert!(two.has(0, |e| *e == Event::ChannelClosed { channel: ours }));
    assert!(!two.has(1, |e| matches!(e, Event::ChannelData { .. })));
}

/// Pairs over LE; the link keys both sides keep, and the one told
fn link_keys_over_le(rules: [Option<bool>; 2]) -> [Option<[u8; 16]>; 3] {
    let mut two = Two::new([JUST_WORKS; 2]);
    for (host, rule) in two.hosts.iter_mut().zip(rules) {
        host.set_link_keys_over_le(rule.is_some(), rule == Some(true));
    }
    let (link, _) = two.connect_le(OwnAddress::Public);
    assert_eq!(two.ask(0, |h| h.pair_le(link)), Ok(Reply::Done));
    let kept = |host: usize, of| two.hosts[host].keys_of(Address::public(of)).and_then(|k| k.link_key);
    let told =
        two.events[1].iter().find_map(|e| if let Event::LinkKeyMade { key, .. } = e { Some(*key) } else { None });
    [kept(0, B), kept(1, A), told]
}

#[test]
fn pairing_over_le_leaves_a_link_key_if_both_sides_agree() {
    for both in [[Some(true), Some(true)], [Some(false), Some(true)]] {
        let [ours, theirs, told] = link_keys_over_le(both);
        assert!(ours.is_some());
        assert_eq!((ours, ours), (theirs, told));
    }
    assert_eq!(link_keys_over_le([Some(true), None]), [None; 3]);
}

#[test]
fn a_link_key_made_over_le_is_good_for_classic() {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts.iter_mut().for_each(|h| h.set_link_keys_over_le(true, true));
    let (link, _) = two.connect_le(OwnAddress::Public);
    assert_eq!(two.ask(0, |h| h.pair_le(link)), Ok(Reply::Done));
    two.events = Default::default();
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.authenticate(link)), Ok(Reply::Done));
    assert_eq!(two.ask(0, |h| h.encrypt(link)), Ok(Reply::Done));
    assert!(!two.has(0, |e| matches!(e, Event::Paired(_))), "paired again");
    // Another key on one side
    two.ask(0, |h| h.close_link(link)).unwrap();
    two.hosts[1].set_link_key(Address::public(A), Some([1; 16]));
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.authenticate(link)), Err(Failure::Status(5)));
}

#[test]
fn services_with_long_uuids_are_served() {
    const LONG: u128 = 0x6333651E_C481_4A3E_9169_7C902AAD37BB;
    let mut two = Two::new([JUST_WORKS; 2]);
    let value = |uuid: Uuid| Characteristic {
        uuid,
        properties: property::READ | property::NOTIFY,
        protected: false,
        value: vec![1],
        descriptors: Vec::new(),
    };
    let characteristics = vec![value(LONG.into()), value(0x2A19_u16.into())];
    let handles = two.hosts[1].add_long_service(Service { uuid: 0xFDF0_u16.into(), characteristics });
    assert_eq!(handles, [3, 6]);
    let (link, _) = two.connect_le(OwnAddress::Public);
    let mut ask = |request: &[u8]| {
        let Ok(Reply::Bytes(answer)) = two.ask(0, |h| h.att_request(link, request)) else { panic!("no answer") };
        answer
    };
    // Characteristics: the first one's declaration is longer, so each has an
    // answer of its own
    ask(&[2, 200, 0]);
    let first = ask(&[8, 1, 0, 0xFF, 0xFF, 0x03, 0x28]);
    assert_eq!(first, [&[9, 21, 2, 0, 0x12, 3, 0][..], &LONG.to_le_bytes()].concat());
    assert_eq!(ask(&[8, 3, 0, 0xFF, 0xFF, 0x03, 0x28]), [9, 7, 5, 0, 0x12, 6, 0, 0x19, 0x2A]);
    // Handles and UUIDs, those of one length at a time
    assert_eq!(ask(&[4, 3, 0, 0xFF, 0xFF]), [&[5, 2, 3, 0][..], &LONG.to_le_bytes()].concat());
    assert_eq!(ask(&[4, 4, 0, 5, 0]), [5, 1, 4, 0, 0x02, 0x29, 5, 0, 0x03, 0x28]);
    // A new value is told once it is asked for
    two.hosts[1].set_value(6, &[2]);
    two.ask(0, |h| h.att_request(link, &[0x12, 7, 0, 1, 0])).unwrap();
    two.hosts[1].set_value(6, &[3]);
    two.run();
    let told: Vec<&Event> = two.events[0].iter().filter(|e| matches!(e, Event::Notified { .. })).collect();
    assert!(matches!(told[..], [Event::Notified { handle: 6, value, .. }] if *value == [3]), "{told:?}");
    assert_eq!(two.ask(0, |h| h.att_request(link, &[0x0A, 6, 0])), Ok(Reply::Bytes(vec![0x0B, 3])));
}

#[test]
fn le_parameters_are_known() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let (link, _) = two.connect_le(OwnAddress::Public);
    let other = two.other_link();
    let known = two.hosts[1].le_parameters(other).unwrap();
    assert_eq!((known.interval, known.latency, known.timeout), (6, 0, 300));
    let update = [&[0x13, 0x20, 14][..], &link.to_le_bytes(), &[16, 0, 16, 0, 10, 0, 100, 0, 0, 0, 0, 0]].concat();
    two.ask(0, |h| h.raw_command(&update)).unwrap();
    two.sleep(2);
    for (host, link) in [(0, link), (1, other)] {
        let known = two.hosts[host].le_parameters(link).unwrap();
        assert_eq!((known.interval, known.latency, known.timeout), (16, 10, 100));
    }
}

#[test]
fn a_stream_is_asked_for_and_carries_data() {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts.iter_mut().for_each(Host::take_streams);
    let (link, _) = two.connect_le(OwnAddress::Public);
    let mut command = |opcode: u16, parameters: &[u8]| {
        let command = [&opcode.to_le_bytes()[..], &[parameters.len() as u8], parameters].concat();
        let Ok(Reply::Bytes(answer)) = two.ask(0, |h| h.raw_command(&command)) else { panic!("no answer") };
        answer
    };
    // Group 1 with stream 2: 100 bytes every 10 ms to the peripheral
    let interval = [0x10, 0x27, 0];
    let group = [&[1][..], &interval, &interval, &[0, 0, 0, 20, 0, 20, 0, 1], &[2, 100, 0, 0, 0, 2, 2, 5, 0]].concat();
    let answer = command(0x2062, &group);
    let stream = u16::from_le_bytes([answer[8], answer[9]]);
    let pair = [stream.to_le_bytes(), link.to_le_bytes()].concat();
    command(0x2064, &[&[1], pair.as_slice()].concat());
    let asked = |e: &Event| match *e {
        Event::IsoAsked { stream, group: 1, id: 2, .. } => Some(stream),
        _ => None,
    };
    let theirs = two.events[1].iter().find_map(asked).expect("the peripheral is asked");
    two.hosts[1].accept_stream(theirs);
    two.sleep(1);
    assert!(two.has(0, |e| *e == Event::IsoUp { stream }) && two.has(1, |e| *e == Event::IsoUp { stream: theirs }));
    two.hosts[0].open_data_path(stream, IsoDirection::Send);
    two.hosts[1].open_data_path(theirs, IsoDirection::Receive);
    two.run();
    two.hosts[0].send_iso(stream, 0, &[7; 100]);
    two.sleep(1);
    let data = Event::IsoData { stream: theirs, sequence: 0, data: vec![7; 100] };
    assert!(two.has(1, |e| *e == data), "{:?}", two.events[1]);
    assert!(two.has(0, |e| *e == Event::IsoSent { stream, count: 1 }));
    // It ends with its link
    two.ask(0, |h| h.disconnect(link, 0x13)).unwrap();
    assert!(two.has(1, |e| matches!(e, Event::IsoDown { stream, .. } if *stream == theirs)));
}

/// A BASE is longer than one report of periodic advertising
const TRAIN: [u8; 251] = [7; 251];

/// Host 0 broadcasts one stream of 40 bytes, by commands of its own; host 1
/// found its periodic advertising
fn broadcast() -> (Two, u16) {
    let mut two = Two::new([JUST_WORKS; 2]);
    let mut command = |opcode: u16, parameters: &[u8]| {
        let command = [&opcode.to_le_bytes()[..], &[parameters.len() as u8], parameters].concat();
        let Ok(Reply::Bytes(answer)) = two.ask(0, |h| h.raw_command(&command)) else { panic!("no answer") };
        // Command Status, or Command Complete
        assert_eq!(if answer[0] == 0x0F { answer[2] } else { answer[5] }, 0, "{opcode:04X}: {answer:02X?}");
    };
    // Set 1: nobody can connect, SID 5; its train every 100 ms
    let set = [&[1, 0, 0, 0xA0, 0, 0, 0xA0, 0, 0, 7, 0][..], &[0; 8], &[0x7F, 1, 0, 2, 5, 0]].concat();
    command(0x2036, &set);
    let name = data::field(data::NAME, b"Broadcast");
    command(0x2037, &[&[1, 3, 1, name.len() as u8], name.as_slice()].concat());
    command(0x203E, &[1, 80, 0, 80, 0, 0, 0]);
    command(0x203F, &[&[1, 3, 251][..], &TRAIN].concat());
    command(0x2039, &[1, 1, 1, 0, 0, 0]);
    command(0x2040, &[1, 1]);
    // One stream every 10 ms on the 2M PHY, encrypted with zeros and a 9
    let mut code = [0; 16];
    code[0] = 9;
    command(0x2068, &[&[3, 1, 1, 0x10, 0x27, 0, 40, 0, 20, 0, 2, 2, 0, 0, 1][..], &code].concat());
    two.hosts[0].open_data_path(1, IsoDirection::Send);

    two.hosts[1].listen_to_broadcasts();
    two.hosts[1].find_train(Address::public(A), 5, Duration::from_secs(1));
    let ticket = two.hosts[1].set_scanning(true, false);
    two.sleep(1);
    assert_eq!(two.hosts[1].result(ticket).map(|r| r.is_ok()), Some(true));
    let found = |e: &Event| match *e {
        Event::TrainFound { train, advertiser, sid: 5 } if advertiser == Address::public(A) => Some(train),
        _ => None,
    };
    let train = two.events[1].iter().find_map(found).expect("the train");
    let heard = |e: &Event| {
        matches!(e, Event::Advertisement { extended: Some(Extended { sid: 5, scannable: false }), connectable: false,
            data, .. } if data::name(data).as_deref() == Some("Broadcast"))
    };
    assert!(two.has(1, heard));
    assert!(two.has(1, |e| *e == Event::TrainData { train, data: TRAIN.to_vec() }), "whole");
    (two, train)
}

#[test]
fn a_broadcast_is_listened_to() {
    let (mut two, train) = broadcast();
    let told = |e: &Event| match e {
        Event::GroupTold { train: t, info } if *t == train => Some(*info),
        _ => None,
    };
    let info = two.events[1].iter().find_map(told).expect("it tells of its group");
    assert_eq!((info.streams, info.sdu_interval, info.max_sdu, info.encrypted), (1, 10_000, 40, true));
    // Without the code it cannot be heard
    let mut code = [0; 16];
    two.hosts[1].join_group(7, train, None, &[1]);
    two.sleep(1);
    assert!(two.has(1, |e| *e == Event::GroupDown { group: 7, reason: 0x25 }));
    code[0] = 9;
    two.hosts[1].join_group(7, train, Some(code), &[1]);
    two.sleep(1);
    let up = |e: &Event| if let Event::GroupUp { group: 7, streams } = e { Some(streams.clone()) } else { None };
    let streams = two.events[1].iter().find_map(up).expect("the group");
    two.hosts[1].open_data_path(streams[0], IsoDirection::Receive);
    two.run();
    two.hosts[0].send_iso(1, 0, &[1; 40]);
    two.sleep(1);
    let data = Event::IsoData { stream: streams[0], sequence: 0, data: vec![1; 40] };
    assert!(two.has(1, |e| *e == data));

    // The broadcaster is gone, and its train a second later
    two.hosts[0].raw_command(&[3, 0x0C, 0]);
    two.sleep(2);
    assert!(two.has(1, |e| *e == Event::GroupDown { group: 7, reason: 8 }));
    assert!(two.has(1, |e| *e == Event::TrainLost { train }));
    two.assert_no_problems();
}

#[test]
fn a_host_that_listens_can_be_found() {
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].listen_to_broadcasts();
    two.hosts[1].start_advertising(&Advertising {
        own: OwnAddress::Public,
        data: data::field(data::NAME, b"Receiver"),
        scan_response: Vec::new(),
    });
    two.hosts[0].listen_to_broadcasts();
    two.hosts[0].set_scanning(true, false);
    two.sleep(1);
    let seen = |e: &Event| {
        matches!(e, Event::Advertisement { address, connectable: true, extended: None, data, .. }
            if *address == Address::public(B) && data::name(data).as_deref() == Some("Receiver"))
    };
    assert!(two.has(0, seen), "{:?}", two.events[0]);
    two.assert_no_problems();
}

#[test]
fn a_listener_can_leave() {
    let (mut two, train) = broadcast();
    let mut code = [0; 16];
    code[0] = 9;
    two.hosts[1].join_group(7, train, Some(code), &[1]);
    two.sleep(1);
    two.hosts[1].leave_group(7);
    two.hosts[1].leave_train(train);
    two.hosts[1].find_train(Address::public(A), 6, Duration::from_secs(1));
    two.hosts[1].stop_finding_train();
    two.run();
    two.events[1].clear();
    // The broadcast ends, then its train
    two.hosts[0].raw_command(&[0x6A, 0x20, 2, 3, 0x13]);
    two.hosts[0].raw_command(&[0x40, 0x20, 2, 0, 1]);
    two.sleep(2);
    let scanned = two.events[1].iter().all(|e| matches!(e, Event::Advertisement { .. }));
    assert!(scanned, "{:?}", two.events[1]);
    // It can be connected to with the commands it uses now
    two.hosts[1].set_scanning(false, false);
    let (link, address) = two.connect_le(OwnAddress::Public);
    assert_eq!(address, Address::public(B));
    two.ask(0, |h| h.disconnect(link, 0x13)).unwrap();
    two.assert_no_problems();
}

#[test]
fn a_key_can_be_refused_once() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let (link, _) = two.connect_le(OwnAddress::Public);
    assert_eq!(two.ask(0, |h| h.pair_le(link)), Ok(Reply::Done));
    two.ask(0, |h| h.disconnect(link, 0x13)).unwrap();
    for (how, why) in [(KeyRefusal::NoKey, Failure::Status(6)), (KeyRefusal::EndsLink, Failure::LinkDown)] {
        let (link, _) = two.connect_le(OwnAddress::Public);
        two.hosts[1].refuse_next_key(how);
        assert_eq!(two.ask(0, |h| h.encrypt(link)), Err(why), "{how:?}");
        if how == KeyRefusal::NoKey {
            assert_eq!(two.ask(0, |h| h.encrypt(link)), Ok(Reply::Done));
            two.ask(0, |h| h.disconnect(link, 0x13)).unwrap();
        }
    }
}

#[test]
fn voice_goes_both_ways_as_fast_as_the_air_takes_it() {
    let mut two = Two::new([JUST_WORKS; 2]);
    let link = two.connect();
    assert_eq!(two.ask(0, |h| h.open_voice(link, Voice::Cvsd)), Err(Failure::Status(0x0D)));
    assert!(two.has(0, |e| matches!(e, Event::VoiceFailed { reason: 0x0D, .. })), "nobody takes voice");

    two.hosts[1].take_voice();
    let opened = two.hosts[0].open_voice(link, Voice::Cvsd);
    let again = two.hosts[0].open_voice(link, Voice::Cvsd);
    assert!(matches!(two.hosts[0].result(again), Some(Err(Failure::Other(_)))), "one at a time");
    two.run();
    assert!(two.has(1, |e| matches!(e, Event::VoiceAsked { extended: true, .. })));
    two.hosts[1].accept_voice(Address::public(A), Voice::Cvsd);
    two.run();
    let voice = [0, 1].map(|i| {
        let up = two.events[i].iter().find_map(|e| match e {
            Event::VoiceUp { voice, air_mode: 2, .. } => Some(*voice),
            _ => None,
        });
        up.expect("a voice connection")
    });
    assert_eq!(two.hosts[0].result(opened), Some(Ok(Reply::Link(voice[0]))));

    let mut sent = 0;
    while two.hosts[1].takes_more_voice() {
        two.hosts[1].send_voice(voice[1], &[sent; 60]);
        sent += 1;
    }
    assert_eq!(sent, 8, "the controller's buffers");
    two.sleep(1);
    assert!(two.hosts[1].takes_more_voice());
    let heard = two.events[0].iter().filter_map(|e| match e {
        Event::VoiceData { voice: v, status: 0, data } if *v == voice[0] && data.len() == 60 => Some(data[0]),
        _ => None,
    });
    assert_eq!(heard.collect::<Vec<u8>>(), (0..sent).collect::<Vec<u8>>());

    two.hosts[0].end_voice(voice[0]);
    two.run();
    for (i, voice) in voice.into_iter().enumerate() {
        assert!(two.has(i, |e| matches!(e, Event::VoiceDown { voice: v, .. } if *v == voice)));
    }
    assert!(!two.has(1, |e| matches!(e, Event::Disconnected { .. })), "the link stays");
    two.assert_no_problems();
}

#[test]
fn a_service_may_take_longer_payloads() {
    const LONG: u16 = 0x0019;
    const USUAL: u16 = 0x001B;
    let mut two = Two::new([JUST_WORKS; 2]);
    two.hosts[1].listen(USUAL);
    two.hosts[1].listen_with_mtu(LONG, 48);
    // The later one counts
    two.hosts[1].listen_with_mtu(LONG, 1500);
    let link = two.connect();
    let mtu = |two: &mut Two, psm| {
        let Ok(Reply::Channel(channel)) = two.ask(0, |h| h.open_channel(link, psm)) else { panic!("no channel") };
        (channel, two.hosts[0].channel_mtu(channel))
    };
    let (usual, usual_mtu) = mtu(&mut two, USUAL);
    let (long, long_mtu) = mtu(&mut two, LONG);
    assert_eq!(long_mtu, 1500);
    assert_ne!((usual, usual_mtu), (long, long_mtu));
    two.hosts[0].send(long, &[7; 1500]);
    two.run();
    assert!(two.has(1, |e| matches!(e, Event::ChannelData { data, .. } if *data == [7; 1500])));
    two.assert_no_problems();
}

#[test]
fn le_stays_off_when_not_wanted() {
    let mut link = Link::new();
    let le = LeConfig { buffers: Some((27, 3)), ..LeConfig::default() };
    let id = link.add(ControllerConfig { le: Some(le), ..ControllerConfig::new(BdAddr(A)) }).unwrap();
    link.connect_host(id);
    let config = Config {
        name: "Host".into(),
        class_of_device: 0x2540,
        pairing: JUST_WORKS,
        identity: Identity { address: None, key: [1; 16] },
    };
    let mut host = Host::new(config, KeyStore::in_memory()).without_le();
    while let Some(packet) = host.to_controller() {
        // The group of the LE commands is 8 (Core Vol 4 Part E, 7.8)
        assert!(packet[2] >> 2 != 8, "{packet:02X?}");
        // Write LE Host Support
        assert!(packet[1..3] != [0x6D, 0x0C] || packet[4] == 0, "{packet:02X?}");
        link.from_host(id, &packet).unwrap();
        link.to_host(id).for_each(|p| host.from_controller(&p));
    }
    assert!(host.is_ready());
}
