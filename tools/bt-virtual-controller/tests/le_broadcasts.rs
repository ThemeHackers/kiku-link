//! Periodic advertising and broadcast isochronous groups: the broadcaster,
//! and who listens.

mod common;

use bt_virtual_controller::codes::{error, event, h4, le_event::*};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{BdAddr, ControllerId, Fault, Rule, Time, What};
use common::*;

const C: usize = 2;
const CODE: [u8; 16] = *b"secret\0\0\0\0\0\0\0\0\0\0";

/// Three controllers with isochronous channels
fn net() -> Net {
    Net::le(3, |c| c.le.as_mut().unwrap().iso_buffers = Some((960, 24)))
}

/// Set `set` of A advertises, and has periodic advertising every 100 ms
fn train(net: &mut Net, set: u8, data: &[u8]) {
    let mut parameters = set_parameters(set, 0, B);
    // The SID
    let sid = parameters.len() - 2;
    parameters[sid] = 5 + set;
    net.done(A, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &parameters);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_PARAMETERS, &[set, 80, 0, 80, 0, 0, 0]);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_DATA, &[&[set, 3, data.len() as u8], data].concat());
    net.done(A, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[1, 1, set, 0, 0, 0]);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_ENABLE, &[1, set]);
}

/// B or C scans for everything
fn scan(net: &mut Net, i: usize) {
    net.done(i, LE_SET_EXTENDED_SCAN_PARAMETERS, &[0, 0, 1, 0, 0x60, 0, 0x30, 0]);
    net.done(i, LE_SET_EXTENDED_SCAN_ENABLE, &[1, 0, 0, 0, 0, 0]);
}

/// Looks for A's set `set`, for 1 s without a sign of it
fn create_sync(set: u8) -> Vec<u8> {
    [&[0, 5 + set, 0][..], &wire(A), &[0, 0, 100, 0, 0]].concat()
}

/// ... finds it and no longer scans: the handle
fn sync(net: &mut Net, i: usize, set: u8) -> u16 {
    scan(net, i);
    net.start(i, LE_PERIODIC_ADVERTISING_CREATE_SYNC, &create_sync(set));
    let handle = loop {
        net.wait(ms(10));
        let heard = net.le_events(i);
        if let Some(event) = heard.iter().find(|e| e[0] == PERIODIC_ADVERTISING_SYNC_ESTABLISHED) {
            assert_eq!((event[1], event[4], event[5]), (0, 5 + set, 0));
            assert_eq!((&event[6..12], event[12], u16_at(event, 13)), (&wire(A)[..], 1, 80));
            break u16_at(event, 2);
        }
    };
    net.done(i, LE_SET_EXTENDED_SCAN_ENABLE, &[0, 0, 0, 0, 0, 0]);
    handle
}

/// Streams of 100 bytes every 10 ms on set `set`, 2 retransmissions
fn create_big(big: u8, set: u8, streams: u8, code: Option<[u8; 16]>) -> Vec<u8> {
    let encryption = [&[code.is_some().into()][..], &code.unwrap_or_default()].concat();
    [&[big, set, streams, 0x10, 0x27, 0, 100, 0, 40, 0, 2, 2, 0, 0][..], &encryption].concat()
}

/// The group is there: its handles
fn broadcast(net: &mut Net, big: u8, set: u8, streams: u8, code: Option<[u8; 16]>) -> Vec<u16> {
    net.start(A, LE_CREATE_BIG, &create_big(big, set, streams, code));
    let complete = net.le_event(A, CREATE_BIG_COMPLETE);
    // Three sub-events for the packet and its two copies, each at 2M
    let delay = u32::from(streams) * 3 * (114 * 4 + 150);
    let times = [&delay.to_le_bytes()[..3], &delay.to_le_bytes()[..3]].concat();
    assert_eq!(complete[..2], [0, big]);
    assert_eq!(complete[2..8], times);
    assert_eq!(complete[8..18], [2, 3, 1, 0, 3, 100, 0, 8, 0, streams]);
    let handles: Vec<u16> = complete[18..].chunks(2).map(|h| u16_at(h, 0)).collect();
    assert_eq!(handles.len(), streams.into());
    for handle in &handles {
        net.done(A, LE_SETUP_ISO_DATA_PATH, &path(*handle, 0));
    }
    handles
}

fn path(handle: u16, direction: u8) -> Vec<u8> {
    [&handle.to_le_bytes()[..], &[direction, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0]].concat()
}

fn big_create_sync(big: u8, sync: u16, code: Option<[u8; 16]>, streams: &[u8]) -> Vec<u8> {
    let encryption = [&[code.is_some().into()][..], &code.unwrap_or_default()].concat();
    let head = [&[big][..], &sync.to_le_bytes(), &encryption].concat();
    [&head[..], &[0, 100, 0, streams.len() as u8], streams].concat()
}

/// Listens to streams of the group: the outcome
fn listen(net: &mut Net, i: usize, sync: u16, code: Option<[u8; 16]>, streams: &[u8]) -> Vec<u8> {
    net.le_events(i);
    net.start(i, LE_BIG_CREATE_SYNC, &big_create_sync(7, sync, code, streams));
    net.wait(ms(100));
    let heard = net.le_events(i);
    heard.into_iter().find(|e| e[0] == BIG_SYNC_ESTABLISHED).expect("an outcome")[1..].to_vec()
}

fn handles_of(established: &[u8]) -> Vec<u16> {
    assert_eq!(established[..2], [0, 7]);
    established[14..].chunks(2).map(|h| u16_at(h, 0)).collect()
}

impl Net {
    /// The events of LE a host heard, and nothing else was there
    fn le_events(&mut self, i: usize) -> Vec<Vec<u8>> {
        let events: Vec<_> = self.packets(i).collect();
        events
            .into_iter()
            .map(|packet| {
                assert_eq!(packet[..2], [h4::EVENT, event::LE_META], "host {i} heard {packet:02X?}");
                packet[3..].to_vec()
            })
            .collect()
    }

    fn sdu(&mut self, handle: u16, sequence: u16, data: &[u8]) {
        let length = (data.len() as u16).to_le_bytes();
        let head = [(handle | 2 << 12).to_le_bytes(), (data.len() as u16 + 4).to_le_bytes(), sequence.to_le_bytes()];
        self.send(A, &[&[h4::ISO][..], head.as_flattened(), &length, data].concat());
    }

    /// The SDUs a host got: handle, sequence number, the first byte
    fn sdus(&mut self, i: usize) -> Vec<(u16, u16, u8)> {
        let packets = self.packets(i).filter(|p| p[0] == h4::ISO);
        packets.map(|p| (u16_at(&p, 1) & 0xFFF, u16_at(&p, 9), p[13])).collect()
    }
}

#[test]
fn an_advertising_set_has_periodic_advertising() {
    let mut net = net();
    let parameters = [1, 80, 0, 80, 0, 0, 0];
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_PARAMETERS, &parameters), [error::UNKNOWN_ADVERTISING_SET]);
    // A connectable set can have none, nor one with an interval below 7.5 ms
    net.done(A, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(1, 1, B));
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_PARAMETERS, &parameters), [error::INVALID_PARAMETERS]);
    net.done(A, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(1, 0, B));
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_ENABLE, &[1, 1]), [error::COMMAND_DISALLOWED]);
    let short = [1, 5, 0, 80, 0, 0, 0];
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_PARAMETERS, &short), [error::INVALID_PARAMETERS]);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_PARAMETERS, &parameters);
    // Data in pieces, which has to be complete
    net.done(A, LE_SET_PERIODIC_ADVERTISING_DATA, &[1, 1, 2, 1, 2]);
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_ENABLE, &[1, 1]), [error::COMMAND_DISALLOWED]);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_DATA, &[1, 2, 1, 3]);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_ENABLE, &[1, 1]);
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_DATA, &[1, 1, 1, 9]), [error::COMMAND_DISALLOWED]);
    assert_eq!(net.result(A, LE_SET_PERIODIC_ADVERTISING_PARAMETERS, &parameters), [error::COMMAND_DISALLOWED]);
    assert_eq!(net.result(A, LE_REMOVE_ADVERTISING_SET, &[1]), [error::COMMAND_DISALLOWED]);
    assert_eq!(net.result(A, LE_CLEAR_ADVERTISING_SETS, &[]), [error::COMMAND_DISALLOWED]);

    // Reports tell of it once it is on air, which needs the advertisements
    scan(&mut net, B);
    net.done(A, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[1, 1, 1, 0, 0, 0]);
    let interval = |report: &[u8]| u16_at(report, 15);
    assert_eq!(interval(&net.le_event(B, EXTENDED_ADVERTISING_REPORT)), 0, "sent before the train began");
    net.wait(ms(100));
    assert_eq!(interval(&net.le_event(B, EXTENDED_ADVERTISING_REPORT)), 80);

    net.done(A, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[0, 0]);
    net.done(A, LE_SET_PERIODIC_ADVERTISING_ENABLE, &[0, 1]);
    net.done(A, LE_REMOVE_ADVERTISING_SET, &[1]);
}

#[test]
fn a_controller_synchronizes_and_loses_the_train() {
    let mut net = net();
    let data: Vec<u8> = (0..=250).collect();
    train(&mut net, 1, &data);
    // Without a scan it finds nothing
    net.start(B, LE_PERIODIC_ADVERTISING_CREATE_SYNC, &create_sync(1));
    net.wait(ms(500));
    net.silent(B);
    assert_eq!(net.status(B, LE_PERIODIC_ADVERTISING_CREATE_SYNC, &create_sync(1)), error::COMMAND_DISALLOWED);
    net.done(B, LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL, &[]);
    assert_eq!(net.le_event(B, PERIODIC_ADVERTISING_SYNC_ESTABLISHED)[0], error::CANCELLED_BY_HOST);
    let nothing = net.result(B, LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL, &[]);
    assert_eq!(nothing, [error::COMMAND_DISALLOWED]);

    let handle = sync(&mut net, B, 1);
    net.le_events(B);
    // Its data comes in two pieces
    net.wait(ms(100));
    let heard = net.le_events(B);
    let piece = |more: u8, data: &[u8]| {
        let head = [&[PERIODIC_ADVERTISING_REPORT][..], &handle.to_le_bytes(), &[0x7F, -55i8 as u8, 0xFF, more]];
        [&head.concat()[..], &[data.len() as u8], data].concat()
    };
    assert_eq!(heard, [piece(1, &data[..247]), piece(0, &data[247..])]);

    // The advertisements may end, the train goes on
    net.done(A, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[0, 1, 1, 0, 0, 0]);
    net.wait(ms(200));
    assert_eq!(net.le_events(B).len(), 4);
    // Lost a second after the last event
    net.done(A, LE_SET_PERIODIC_ADVERTISING_ENABLE, &[0, 1]);
    net.wait(ms(899));
    net.silent(B);
    net.wait(ms(101));
    assert_eq!(net.le_event(B, PERIODIC_ADVERTISING_SYNC_LOST), handle.to_le_bytes());
    let unknown = net.result(B, LE_PERIODIC_ADVERTISING_TERMINATE_SYNC, &handle.to_le_bytes());
    assert_eq!(unknown, [error::UNKNOWN_ADVERTISING_SET]);
}

#[test]
fn a_terminated_synchronization_is_silent() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    train(&mut net, 2, &[2]);
    let (first, second) = (sync(&mut net, B, 1), sync(&mut net, B, 2));
    net.done(B, LE_PERIODIC_ADVERTISING_TERMINATE_SYNC, &first.to_le_bytes());
    net.le_events(B);
    net.wait(ms(1500));
    let heard = net.le_events(B);
    assert!(heard.len() >= 14 && heard.iter().all(|e| u16_at(e, 1) == second && e[8..] == [2]), "{heard:02X?}");
}

#[test]
fn a_broadcast_is_heard_by_who_listens() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    let before = sync(&mut net, B, 1);
    let sent = broadcast(&mut net, 3, 1, 2, None);
    let after = sync(&mut net, C, 1);
    net.le_events(B);
    net.wait(ms(100));
    let info = [2, 3, 8, 0, 1, 0, 3, 100, 0, 0x10, 0x27, 0, 100, 0, 2, 0, 0];
    for (i, sync) in [(B, before), (C, after)] {
        let heard = net.le_events(i);
        let expected = [&[BIGINFO_ADVERTISING_REPORT][..], &sync.to_le_bytes(), &info].concat();
        assert_eq!(heard.last(), Some(&expected));
    }
    let both = handles_of(&listen(&mut net, B, before, None, &[1, 2]));
    let second = handles_of(&listen(&mut net, C, after, None, &[2]));
    assert_eq!((both.len(), second.len()), (2, 1));
    net.le_events(B);
    // The way of the data is the way of the broadcast
    let wrong = net.result(B, LE_SETUP_ISO_DATA_PATH, &path(both[0], 0));
    assert_eq!(wrong[0], error::COMMAND_DISALLOWED);
    for (i, handle) in [(B, both[0]), (B, both[1]), (C, second[0])] {
        net.done(i, LE_SETUP_ISO_DATA_PATH, &path(handle, 1));
    }
    net.le_events(B);
    net.le_events(C);
    for sequence in 0..3 {
        net.sdu(sent[0], sequence, &[1; 100]);
        net.sdu(sent[1], sequence, &[2; 100]);
        net.wait(ms(10));
    }
    net.wait(ms(10));
    let of = |sequence| [(both[0], sequence, 1), (both[1], sequence, 2)];
    assert_eq!(net.sdus(B), [of(0), of(1), of(2)].concat());
    assert_eq!(net.sdus(C), [0, 1, 2].map(|sequence| (second[0], sequence, 2)));
    // Every buffer came back, and nobody asks for a connection
    let completed = net.packets(A).filter(|p| p[1] == event::NUMBER_OF_COMPLETED_PACKETS).count();
    assert_eq!(completed, 6);
    assert!(net.link.carries_streams());

    // One of them stops; for the other, the end comes with the reason
    assert_eq!(net.result(C, LE_BIG_TERMINATE_SYNC, &[7]), [0, 7]);
    assert_eq!(net.result(C, LE_BIG_TERMINATE_SYNC, &[7]), [error::UNKNOWN_ADVERTISING_SET, 7]);
    net.sdu(sent[0], 3, &[1; 100]);
    net.start(A, LE_TERMINATE_BIG, &[3, error::REMOTE_USER_TERMINATED]);
    // What was sent before goes out
    assert_eq!(net.sdus(C), []);
    let heard: Vec<_> = net.packets(B).collect();
    assert_eq!((heard[0][0], u16_at(&heard[0], 9)), (h4::ISO, 3));
    assert_eq!(heard[1][3..], [BIG_SYNC_LOST, 7, error::REMOTE_USER_TERMINATED]);
    assert_eq!(net.event(A, event::NUMBER_OF_COMPLETED_PACKETS)[0], 1);
    assert_eq!(net.le_event(A, TERMINATE_BIG_COMPLETE), [3, error::LOCAL_HOST_TERMINATED]);
    assert!(!net.link.carries_streams());
    let created = What::BigCreated {
        big: 3,
        set: 1,
        streams: 2,
        sdu_interval: ms(10),
        max_sdu: 100,
        retransmissions: 2,
        encrypted: false,
    };
    let ended = What::BigEnded { big: 3, reason: error::REMOTE_USER_TERMINATED };
    let told: Vec<_> = net.notes.iter().filter(|n| **n == created || **n == ended).collect();
    assert_eq!(told, [&created, &ended]);
    assert_eq!(net.link.controllers()[A].counters().host_mistakes, 0);
}

#[test]
fn an_encrypted_broadcast_needs_its_code() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    let sync = sync(&mut net, B, 1);
    broadcast(&mut net, 3, 1, 2, Some(CODE));
    let mut wrong = CODE;
    wrong[0] ^= 1;
    for (code, streams, status) in [
        (None, &[1][..], error::ENCRYPTION_MODE_NOT_ACCEPTABLE),
        (Some(wrong), &[1], error::MIC_FAILURE),
        (Some(CODE), &[1, 3], error::UNSUPPORTED_PARAMETER),
    ] {
        assert_eq!(listen(&mut net, B, sync, code, streams), [&[status, 7][..], &[0; 12]].concat());
    }
    assert_eq!(handles_of(&listen(&mut net, B, sync, Some(CODE), &[2])).len(), 1);
}

#[test]
fn a_listener_waits_for_the_broadcast() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    let handle = sync(&mut net, B, 1);
    net.le_events(B);
    let unknown = big_create_sync(7, handle + 1, None, &[1]);
    assert_eq!(net.status(B, LE_BIG_CREATE_SYNC, &unknown), error::UNKNOWN_ADVERTISING_SET);
    let twice = big_create_sync(7, handle, None, &[1, 1]);
    assert_eq!(net.status(B, LE_BIG_CREATE_SYNC, &twice), error::INVALID_PARAMETERS);
    // Given up while it waits
    net.start(B, LE_BIG_CREATE_SYNC, &big_create_sync(7, handle, None, &[1]));
    assert_eq!(net.result(B, LE_BIG_TERMINATE_SYNC, &[7]), [0, 7]);
    assert_eq!(net.le_event(B, BIG_SYNC_ESTABLISHED)[..2], [error::CANCELLED_BY_HOST, 7]);

    net.start(B, LE_BIG_CREATE_SYNC, &big_create_sync(7, handle, None, &[1]));
    let again = big_create_sync(7, handle, None, &[1]);
    assert_eq!(net.status(B, LE_BIG_CREATE_SYNC, &again), error::COMMAND_DISALLOWED);
    net.wait(ms(300));
    assert!(net.le_events(B).iter().all(|e| e[0] == PERIODIC_ADVERTISING_REPORT));
    broadcast(&mut net, 3, 1, 1, None);
    net.wait(ms(100));
    assert!(net.le_events(B).iter().any(|e| e[..3] == [BIG_SYNC_ESTABLISHED, 0, 7]));
    // The train may be given up once the group is heard
    net.done(B, LE_PERIODIC_ADVERTISING_TERMINATE_SYNC, &handle.to_le_bytes());
    // The broadcaster is reset
    net.done(A, RESET, &[]);
    assert_eq!(net.le_event(B, BIG_SYNC_LOST), [7, error::CONNECTION_TIMEOUT]);
}

#[test]
fn groups_that_cannot_be() {
    let mut net = net();
    net.done(A, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(1, 0, B));
    let no_train = net.status(A, LE_CREATE_BIG, &create_big(3, 1, 2, None));
    assert_eq!(no_train, error::UNKNOWN_ADVERTISING_SET);
    train(&mut net, 1, &[1]);
    let handles = broadcast(&mut net, 3, 1, 2, None);
    train(&mut net, 2, &[1]);
    // The handle or the set is taken; no stream, too many
    for (command, status) in [
        (create_big(3, 2, 2, None), error::COMMAND_DISALLOWED),
        (create_big(4, 1, 2, None), error::COMMAND_DISALLOWED),
        (create_big(4, 2, 0, None), error::INVALID_PARAMETERS),
        (create_big(4, 2, 32, None), error::INVALID_PARAMETERS),
    ] {
        assert_eq!(net.status(A, LE_CREATE_BIG, &command), status);
    }
    assert_eq!(net.status(A, LE_TERMINATE_BIG, &[4, 0x13]), error::UNKNOWN_ADVERTISING_SET);
    // A stream of a broadcast is no connection, and nothing comes from it
    let disconnect = [&handles[0].to_le_bytes()[..], &[0x13]].concat();
    assert_eq!(net.status(A, DISCONNECT, &disconnect), error::UNKNOWN_CONNECTION);
    let back = net.result(A, LE_SETUP_ISO_DATA_PATH, &path(handles[0], 1));
    assert_eq!(back[0], error::COMMAND_DISALLOWED);
    assert_eq!(net.link.controllers()[A].le_streams().count(), 0, "those of connections");
}

#[test]
fn what_a_hanging_controller_misses() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    let sync = sync(&mut net, B, 1);
    let sent = broadcast(&mut net, 3, 1, 1, None);
    let heard = handles_of(&listen(&mut net, B, sync, None, &[1]));
    net.done(B, LE_SETUP_ISO_DATA_PATH, &path(heard[0], 1));
    net.packets(B).count();
    let hang = Fault::Hang { lasts: ms(300), ends_links: false };
    net.link.install(ControllerId(B), Rule::once(hang));
    net.sdu(sent[0], 0, &[1; 100]);
    net.wait(ms(100));
    net.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
    net.start(A, LE_TERMINATE_BIG, &[3, 0x13]);
    net.wait(ms(199));
    net.silent(B);
    // The SDU is gone, the end of the broadcast is not
    net.wait(ms(1));
    let heard: Vec<_> = net.packets(B).collect();
    assert!(heard.iter().all(|p| p[0] == h4::EVENT));
    assert_eq!(heard[0][3..], [BIG_SYNC_LOST, 7, 0x13]);
}

#[test]
fn a_late_sdu_is_told() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    let sent = broadcast(&mut net, 3, 1, 1, None);
    for (sequence, wait) in [(0, 10), (1, 25), (2, 0)] {
        net.sdu(sent[0], sequence, &[1; 100]);
        for _ in 0..wait {
            net.wait(ms(1));
        }
    }
    let late: Vec<(u16, Time)> = net
        .notes
        .iter()
        .filter_map(|n| match *n {
            What::LeSduLate { sequence, by, .. } => Some((sequence, by)),
            _ => None,
        })
        .collect();
    assert_eq!(late, [(2, ms(13))]);
}

#[test]
fn the_address_of_the_advertiser_counts() {
    let mut net = net();
    train(&mut net, 1, &[1]);
    scan(&mut net, B);
    // The same SID from somebody else
    let mut other: BdAddr = address(A);
    other.0[0] ^= 1;
    let mut command = create_sync(1);
    command[3..9].copy_from_slice(&other.0.iter().rev().copied().collect::<Vec<_>>());
    net.start(B, LE_PERIODIC_ADVERTISING_CREATE_SYNC, &command);
    net.wait(ms(500));
    assert!(net.le_events(B).iter().all(|e| e[0] == EXTENDED_ADVERTISING_REPORT));
}
