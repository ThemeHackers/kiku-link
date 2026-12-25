//! LE connections: from an advertisement to the end, parameters, data, and
//! private addresses.

mod common;

use bt_virtual_controller::codes::{error, event, le_event::*};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{Fault, LeActivity, LeParameters, Role, What};
use common::*;

#[test]
fn every_kind_of_advertising_leads_to_a_connection() {
    // The set's properties; None: the older commands, by type
    let ways: [(Option<u16>, u8); 6] =
        [(None, 0), (None, 1), (None, 4), (Some(0x13), 0), (Some(0x01), 0), (Some(0x05), 0)];
    for (properties, kind) in ways {
        for extended in [false, true] {
            // The older initiator does not hear extended PDUs
            if !extended && properties.is_some_and(|p| p & 0x10 == 0) {
                continue;
            }
            let mut net = Net::le(2, |_| {});
            match properties {
                Some(properties) => net.advertise_set(B, 1, properties, A),
                None => net.advertise(B, kind, 0, A),
            }
            if extended {
                net.start(A, LE_EXTENDED_CREATE_CONNECTION, &extended_create(0, 0, B));
            } else {
                net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
            }
            net.wait(ms(100));
            // Status, handle, role, peer, no private addresses, 30 ms,
            // latency 0, 5 s
            let expected =
                |role: u8, peer| [&[0, 1, 0, role, 0][..], &wire(peer), &[0; 12], &[24, 0, 0, 0, 0xF4, 1]].concat();
            let central = net.le_event(A, ENHANCED_CONNECTION_COMPLETE);
            assert_eq!(central[..29], expected(0, B), "{properties:?} {kind} {extended}");
            assert_eq!(net.le_event(B, ENHANCED_CONNECTION_COMPLETE)[..29], expected(1, A));
            if properties.is_some() {
                assert_eq!(net.le_event(B, ADVERTISING_SET_TERMINATED)[..4], [0, 1, 1, 0]);
            }
            // It advertises no longer
            net.wait(ms(500));
            net.silent(A);
            net.silent(B);
            let state = net.le_state(A).unwrap();
            assert_eq!((state.role, state.encrypted, state.peer), (Role::Central, false, address(B)));
        }
    }
}

#[test]
fn a_legacy_initiator_does_not_hear_an_extended_set() {
    let mut net = Net::le(2, |_| {});
    net.advertise_set(B, 1, 0x01, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(1000));
    net.silent(A);
}

#[test]
fn who_cannot_be_connected_to_is_not() {
    let mut net = Net::le(3, |_| {});
    // Scannable only; directed at another
    net.advertise(B, 2, 0, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(200));
    net.done(B, LE_SET_ADVERTISING_ENABLE, &[0]);
    net.advertise(B, 4, 0, 2);
    net.wait(ms(200));
    net.silent(A);
    net.silent(B);
}

/// A host that did not ask for the enhanced event gets the older one
#[test]
fn the_event_is_the_one_the_host_asked_for() {
    let mut net = Net::le(2, |_| {});
    net.done(A, LE_SET_EVENT_MASK, &0x1Fu64.to_le_bytes());
    net.advertise(B, 0, 0, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(100));
    let complete = net.le_event(A, CONNECTION_COMPLETE);
    assert_eq!(complete, [&[0, 1, 0, 0, 0][..], &wire(B), &[24, 0, 0, 0, 0xF4, 1, 0]].concat());
    net.le_connected(B);
}

#[test]
fn the_accept_list_picks_the_peer() {
    let mut net = Net::le(3, |_| {});
    net.done(A, LE_ADD_TO_ACCEPT_LIST, &[&[0][..], &wire(2)].concat());
    net.advertise(B, 0, 0, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(1, 0, B));
    net.wait(ms(300));
    net.silent(A);
    assert_eq!(net.result(A, LE_CLEAR_ACCEPT_LIST, &[]), [error::COMMAND_DISALLOWED]);
    net.advertise(2, 0, 0, A);
    net.le_connected(A);
    assert_eq!(net.le_state(A).unwrap().peer, address(2));
    // Free again
    net.done(A, LE_CLEAR_ACCEPT_LIST, &[]);
}

#[test]
fn the_advertiser_has_an_accept_list_too() {
    let mut net = Net::le(3, |_| {});
    net.done(B, LE_ADD_TO_ACCEPT_LIST, &[&[0][..], &wire(2)].concat());
    // Filter policy 2: connections from the accept list only
    let parameters = [&[0xA0, 0, 0xA0, 0, 0, 0, 0][..], &wire(A), &[7, 2]].concat();
    net.done(B, LE_SET_ADVERTISING_PARAMETERS, &parameters);
    net.done(B, LE_SET_ADVERTISING_ENABLE, &[1]);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(300));
    net.silent(A);
    net.start(2, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(100));
    net.le_connected(2);
    net.le_connected(B);
}

#[test]
fn an_attempt_is_cancelled() {
    for enhanced in [false, true] {
        let mut net = Net::le(2, |_| {});
        assert_eq!(net.result(A, LE_CREATE_CONNECTION_CANCEL, &[]), [error::COMMAND_DISALLOWED]);
        let (mask, subevent, length) =
            if enhanced { (0x3FF, ENHANCED_CONNECTION_COMPLETE, 30) } else { (0x1F, CONNECTION_COMPLETE, 18) };
        net.done(A, LE_SET_EVENT_MASK, &u64::to_le_bytes(mask));
        net.start(A, LE_EXTENDED_CREATE_CONNECTION, &extended_create(0, 0, B));
        assert_eq!(net.status(A, LE_EXTENDED_CREATE_CONNECTION, &extended_create(0, 0, B)), error::COMMAND_DISALLOWED);
        // The answer to the command comes first
        net.done(A, LE_CREATE_CONNECTION_CANCEL, &[]);
        let complete = net.le_event(A, subevent);
        assert_eq!((complete[0], complete.len()), (error::UNKNOWN_CONNECTION, length));
        net.advertise_set(B, 0, 0x13, A);
        net.wait(ms(500));
        net.silent(A);
        net.silent(B);
    }
}

/// The connection is there when the host cancels: the event was on its way
#[test]
fn cancelling_comes_too_late() {
    let mut net = Net::le(2, |_| {});
    net.once(A, Fault::LateLeEvent { subevent: ENHANCED_CONNECTION_COMPLETE, by: ms(50) });
    net.advertise(B, 0, 0, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(100));
    assert_eq!(net.result(A, LE_CREATE_CONNECTION_CANCEL, &[]), [error::COMMAND_DISALLOWED]);
    net.wait(ms(50));
    net.le_connected(A);
}

#[test]
fn a_second_connection_to_the_same_peer_is_refused() {
    let mut net = Net::le(2, |_| {});
    net.le_connect();
    assert_eq!(net.status(A, LE_CREATE_CONNECTION, &le_create(0, 0, B)), error::CONNECTION_ALREADY_EXISTS);
}

#[test]
fn either_side_ends_it() {
    for (ends, other) in [(A, B), (B, A)] {
        let mut net = Net::le(2, |_| {});
        let handles = net.le_connect();
        let handle = [handles.0, handles.1][ends];
        net.start(ends, DISCONNECT, &[&handle.to_le_bytes()[..], &[error::REMOTE_USER_TERMINATED]].concat());
        assert_eq!(net.event(ends, event::DISCONNECTION_COMPLETE)[3], error::LOCAL_HOST_TERMINATED);
        assert_eq!(net.event(other, event::DISCONNECTION_COMPLETE)[3], error::REMOTE_USER_TERMINATED);
        assert_eq!(net.le_state(A), None);
        assert_eq!(net.status(ends, DISCONNECT, &[handle as u8, 0, 0x13]), error::UNKNOWN_CONNECTION);
    }
}

#[test]
fn it_reads_the_other_end() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    let own = net.done(A, LE_READ_LOCAL_FEATURES, &[]);
    for (i, handle) in [(A, a), (B, b)] {
        let handle = handle.to_le_bytes();
        net.start(i, LE_READ_REMOTE_FEATURES, &handle);
        assert_eq!(net.le_event(i, READ_REMOTE_FEATURES_COMPLETE), [&[0][..], &handle, &own].concat());
        net.start(i, READ_REMOTE_VERSION, &handle);
        assert_eq!(net.event(i, event::READ_REMOTE_VERSION_COMPLETE)[3], 12);
        assert_eq!(net.done(i, READ_RSSI, &handle)[2] as i8, -55);
        assert_eq!(net.done(i, LE_READ_CHANNEL_MAP, &handle)[2..], [255, 255, 255, 255, 0x1F]);
        assert_eq!(net.done(i, READ_TRANSMIT_POWER_LEVEL, &[&handle[..], &[0]].concat())[2], 0);
    }
    net.done(A, LE_SET_HOST_CHANNEL_CLASSIFICATION, &[1, 2, 3, 4, 5]);
    assert_eq!(net.done(A, LE_READ_CHANNEL_MAP, &a.to_le_bytes())[2..], [1, 2, 3, 4, 5]);
    // What only BR/EDR has
    assert_eq!(net.result(A, READ_LINK_QUALITY, &a.to_le_bytes())[0], error::UNKNOWN_CONNECTION);
}

// --- Parameters

#[test]
fn the_central_updates_the_parameters() {
    let mut net = Net::le(2, |_| {});
    let (a, _) = net.le_connect();
    net.start(A, LE_CONNECTION_UPDATE, &update(a, [6, 12, 30, 300]));
    // The longest interval
    let parameters = [12, 0, 30, 0, 0x2C, 1];
    for i in [A, B] {
        assert_eq!(net.le_event(i, CONNECTION_UPDATE_COMPLETE), [&[0, 1, 0][..], &parameters].concat());
        let expected = LeParameters { interval: 12, latency: 30, timeout: 300 };
        assert_eq!(net.le_state(i).unwrap().parameters, expected);
    }
    // A timeout shorter than the silence it allows
    assert_eq!(net.status(A, LE_CONNECTION_UPDATE, &update(a, [80, 80, 9, 100])), error::INVALID_PARAMETERS);
}

#[test]
fn the_peripheral_asks_for_an_update() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    let wanted = [6, 9, 0, 200];
    net.start(B, LE_CONNECTION_UPDATE, &update(b, wanted));
    assert_eq!(net.status(B, LE_CONNECTION_UPDATE, &update(b, wanted)), error::COMMAND_DISALLOWED);
    let request = net.le_event(A, REMOTE_CONNECTION_PARAMETER_REQUEST);
    assert_eq!(request, update(a, wanted)[..10]);
    net.silent(B);
    net.done(A, LE_CONNECTION_PARAMETER_REPLY, &update(a, wanted));
    for i in [A, B] {
        assert_eq!(net.le_event(i, CONNECTION_UPDATE_COMPLETE)[3..5], [9, 0]);
    }

    // The central's host does not want it
    net.start(B, LE_CONNECTION_UPDATE, &update(b, [24, 24, 0, 200]));
    net.le_event(A, REMOTE_CONNECTION_PARAMETER_REQUEST);
    let refusal = [&a.to_le_bytes()[..], &[0x3B]].concat();
    net.done(A, LE_CONNECTION_PARAMETER_NEGATIVE_REPLY, &refusal);
    let complete = net.le_event(B, CONNECTION_UPDATE_COMPLETE);
    assert_eq!((complete[0], complete[3]), (0x3B, 9));
    net.silent(A);
    assert_eq!(net.result(A, LE_CONNECTION_PARAMETER_NEGATIVE_REPLY, &refusal)[0], error::COMMAND_DISALLOWED);

    // ... or never hears of it: requests are bit 5
    net.done(A, LE_SET_EVENT_MASK, &0x1Fu64.to_le_bytes());
    net.start(B, LE_CONNECTION_UPDATE, &update(b, [24, 24, 0, 200]));
    assert_eq!(net.le_event(B, CONNECTION_UPDATE_COMPLETE)[0], error::UNSUPPORTED_REMOTE_FEATURE);
}

#[test]
fn a_request_without_an_answer_ends_the_connection() {
    let mut net = Net::le(2, |_| {});
    let (_, b) = net.le_connect();
    net.start(B, LE_CONNECTION_UPDATE, &update(b, [24, 24, 0, 200]));
    net.le_event(A, REMOTE_CONNECTION_PARAMETER_REQUEST);
    net.wait(ms(40_000));
    for i in [A, B] {
        assert_eq!(net.event(i, event::DISCONNECTION_COMPLETE)[3], error::LMP_RESPONSE_TIMEOUT);
    }
}

#[test]
fn packets_get_longer() {
    let mut net = Net::le(2, |_| {});
    // B's connections begin so
    net.done(B, LE_WRITE_SUGGESTED_DATA_LENGTH, &[251, 0, 0x48, 8]);
    let (a, _) = net.le_connect();
    // To send and to receive: bytes and µs
    let (short, long) = ([27, 0, 0x48, 1], [251, 0, 0x48, 8]);
    assert_eq!(net.le_event(A, DATA_LENGTH_CHANGE), [&[1, 0][..], &short, &long].concat());
    assert_eq!(net.le_event(B, DATA_LENGTH_CHANGE), [&[1, 0][..], &long, &short].concat());
    let set = [&a.to_le_bytes()[..], &long].concat();
    net.done(A, LE_SET_DATA_LENGTH, &set);
    for i in [A, B] {
        assert_eq!(net.le_event(i, DATA_LENGTH_CHANGE), [&[1, 0][..], &long, &long].concat());
    }
    // Nothing changes
    net.done(A, LE_SET_DATA_LENGTH, &set);
    net.silent(A);
    net.silent(B);
    assert_eq!(net.result(A, LE_SET_DATA_LENGTH, &[1, 0, 26, 0, 0x48, 1]), [error::INVALID_PARAMETERS]);
}

#[test]
fn the_phy_changes() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    assert_eq!(net.done(A, LE_READ_PHY, &a.to_le_bytes())[2..], [1, 1]);
    // Sends on 2M, receives on 1M
    net.start(A, LE_SET_PHY, &[1, 0, 0, 2, 1, 0, 0]);
    assert_eq!(net.le_event(A, PHY_UPDATE_COMPLETE), [0, 1, 0, 2, 1]);
    assert_eq!(net.le_event(B, PHY_UPDATE_COMPLETE), [0, 1, 0, 1, 2]);
    assert_eq!(net.done(B, LE_READ_PHY, &b.to_le_bytes())[2..], [1, 2]);
    // B does not want to receive on 2M any more; the one who asks is told
    // in any case
    net.done(B, LE_SET_DEFAULT_PHY, &[1, 0, 1]);
    net.start(A, LE_SET_PHY, &[1, 0, 0, 2, 1, 0, 0]);
    assert_eq!(net.le_event(A, PHY_UPDATE_COMPLETE)[3..], [2, 1]);
    net.start(A, LE_SET_PHY, &[1, 0, 3, 0, 0, 0, 0]);
    assert_eq!(net.le_event(A, PHY_UPDATE_COMPLETE)[3..], [1, 2]);
    assert_eq!(net.le_event(B, PHY_UPDATE_COMPLETE)[3..], [2, 1]);
    // The coded PHY is not there
    assert_eq!(net.status(A, LE_SET_PHY, &[1, 0, 0, 4, 1, 0, 0]), error::UNSUPPORTED_PARAMETER);
}

// --- Data

#[test]
fn data_goes_both_ways() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    net.acl(A, a, 0, b"first");
    net.acl(A, a, 1, b"rest");
    assert_eq!(net.data(B), (b | 2 << 12, b"first".to_vec()));
    assert_eq!(net.data(B), (b | 1 << 12, b"rest".to_vec()));
    for _ in 0..2 {
        assert_eq!(net.event(A, event::NUMBER_OF_COMPLETED_PACKETS), [1, 1, 0, 1, 0]);
    }
    net.acl(B, b, 0, b"back");
    assert_eq!(net.data(A), (a | 2 << 12, b"back".to_vec()));
}

/// A device over both transports; its packets wait while B hangs
fn both(buffers: Option<(u16, u8)>) -> (Net, u16, u16) {
    let mut net = Net::le(2, |c| {
        c.acl_packets = 3;
        c.le.as_mut().unwrap().buffers = buffers;
    });
    let (classic, _) = net.connect(A, B);
    let (le, _) = net.le_connect();
    assert_ne!(classic, le);
    net.once(B, Fault::Hang { lasts: ms(1000), ends_links: false });
    (net, classic, le)
}

#[test]
fn le_has_buffers_of_its_own() {
    let (mut net, classic, le) = both(Some((27, 2)));
    assert_eq!(net.done(A, LE_READ_BUFFER_SIZE, &[]), [27, 0, 2]);
    for handle in [classic, le, classic, le, classic] {
        net.acl(A, handle, 0, &[0; 27]);
    }
    net.silent(A);
    assert_eq!((net.state(A).unwrap().buffers_used, net.le_state(A).unwrap().buffers_used), (3, 2));
    // Neither has room now
    for handle in [classic, le] {
        net.acl(A, handle, 0, &[0]);
        net.event(A, event::DATA_BUFFER_OVERFLOW);
    }
    net.wait(ms(1000));
    for handle in [classic, le, classic, le, classic] {
        assert_eq!(net.event(A, event::NUMBER_OF_COMPLETED_PACKETS)[1], handle as u8);
    }
    // 28 bytes are too many for LE
    net.acl(A, le, 0, &[0; 28]);
    net.event(A, event::DATA_BUFFER_OVERFLOW);
}

#[test]
fn le_shares_the_buffers() {
    let (mut net, classic, le) = both(None);
    assert_eq!(net.done(A, LE_READ_BUFFER_SIZE, &[]), [0, 0, 0]);
    for handle in [classic, le, le] {
        net.acl(A, handle, 0, &[0; 500]);
    }
    for handle in [classic, le] {
        net.acl(A, handle, 0, &[0]);
        net.event(A, event::DATA_BUFFER_OVERFLOW);
    }
    net.wait(ms(1000));
    for handle in [classic, le, le] {
        assert_eq!(net.event(A, event::NUMBER_OF_COMPLETED_PACKETS)[1], handle as u8);
    }
}

#[test]
fn both_transports_live_on_their_own() {
    let mut net = Net::le(2, |_| {});
    let (classic, _) = net.connect(A, B);
    let (le, le_b) = net.le_connect();
    net.le_encrypt((le, le_b), [1; 16]);
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE)[1], le as u8);
    net.event(B, event::ENCRYPTION_CHANGE);
    assert_eq!(net.state(A).unwrap().key_size, None);
    net.start(A, DISCONNECT, &[le as u8, 0, 0x13]);
    assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[1], le as u8);
    net.event(B, event::DISCONNECTION_COMPLETE);
    net.acl(A, classic, 0, b"still there");
    assert_eq!(net.data(B).1, b"still there");
    net.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
    // And the other way round
    let (le, _) = net.le_connect();
    net.start(A, DISCONNECT, &[classic as u8, 0, 0x13]);
    assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[1], classic as u8);
    net.event(B, event::DISCONNECTION_COMPLETE);
    net.acl(A, le, 0, b"too");
    assert_eq!(net.data(B).1, b"too");
}

/// Data for one transport is not lost with the other
#[test]
fn losing_one_transport_keeps_what_waits_for_the_other() {
    let (mut net, classic, le) = both(Some((27, 2)));
    net.link.remove(net.link.faults()[0].1);
    // The LE connection has 5 s, this one 0.5 s
    net.done(A, WRITE_LINK_SUPERVISION_TIMEOUT, &[classic as u8, 0, 0x20, 3]);
    net.once(B, Fault::Hang { lasts: ms(1000), ends_links: false });
    net.acl(A, classic, 0, b"gone");
    net.acl(A, le, 0, b"kept");
    net.wait(ms(1000));
    assert_eq!(net.le_state(A).map(|l| l.handle), Some(le));
    assert_eq!(net.state(A), None);
    assert_eq!(net.link.controllers()[B].counters().acl_to_host, 1);
}

#[test]
fn a_reset_ends_the_connection() {
    let mut net = Net::le(2, |_| {});
    net.le_connect();
    net.done(A, RESET, &[]);
    assert_eq!(net.event(B, event::DISCONNECTION_COMPLETE)[3], error::CONNECTION_TIMEOUT);
    assert_eq!((net.le_state(A), net.le_state(B)), (None, None));
    net.silent(A);
}

/// The states it lists: advertising, scanning and both roles together
#[test]
fn a_controller_does_everything_at_once() {
    let mut net = Net::le(3, |_| {});
    net.done(B, LE_SET_SCAN_ENABLE, &[1, 1]);
    net.start(B, LE_CREATE_CONNECTION, &le_create(0, 0, 2));
    net.advertise(B, 0, 0, A);
    let all = LeActivity { advertising: true, scanning: true, connecting: true };
    assert_eq!(net.link.controllers()[B].le_activity(), Some(all));
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(100));
    net.le_connected(B);
    net.advertise(2, 0, 0, A);
    net.le_event(B, ADVERTISING_REPORT);
    net.le_connected(B);
    let roles: Vec<Role> = net.link.controllers()[B].le_links().map(|l| l.role).collect();
    assert_eq!(roles, [Role::Peripheral, Role::Central]);
    net.advertise(B, 0, 0, A);
    assert!(net.notes.iter().any(|n| matches!(n, What::LeConnected { role: Role::Central, .. })));
}

// --- Private addresses

const PEER_KEY: [u8; 16] = [0x11; 16];
const OWN_KEY: [u8; 16] = [0x22; 16];

/// A knows B's key; both have keys of their own
fn private() -> Net {
    let mut net = Net::le(2, |_| {});
    for (i, other, peer, own) in [(A, B, PEER_KEY, OWN_KEY), (B, A, OWN_KEY, PEER_KEY)] {
        net.done(i, LE_ADD_TO_RESOLVING_LIST, &[&[0][..], &wire(other), &peer, &own].concat());
        net.done(i, LE_SET_ADDRESS_RESOLUTION_ENABLE, &[1]);
    }
    net
}

#[test]
fn private_addresses_are_made_and_resolved() {
    let mut net = private();
    // Own address type 2: a private one, from the key for A
    net.advertise(B, 0, 2, A);
    let on_air = net.done(B, LE_READ_LOCAL_RESOLVABLE_ADDRESS, &[&[0][..], &wire(A)].concat());
    assert_eq!(on_air[5] >> 6, 1);
    net.done(A, LE_SET_SCAN_ENABLE, &[1, 1]);
    net.wait(ms(100));
    let report = net.le_event(A, ADVERTISING_REPORT);
    // Type 2: a public identity
    assert_eq!(report[2..9], [&[2][..], &wire(B)].concat());
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 2, B));
    net.wait(ms(100));
    let central = net.le_event(A, ENHANCED_CONNECTION_COMPLETE);
    let own = net.done(A, LE_READ_LOCAL_RESOLVABLE_ADDRESS, &[&[0][..], &wire(B)].concat());
    assert_eq!(central[4..23], [&[2][..], &wire(B), &own, &on_air].concat());
    assert_eq!(net.done(A, LE_READ_PEER_RESOLVABLE_ADDRESS, &[&[0][..], &wire(B)].concat()), on_air);
    assert_eq!(net.le_event(B, ENHANCED_CONNECTION_COMPLETE)[4..11], [&[2][..], &wire(A)].concat());
}

#[test]
fn a_private_address_does_not_last() {
    let mut net = private();
    net.done(B, LE_SET_RESOLVABLE_ADDRESS_TIMEOUT, &[1, 0]);
    net.advertise(B, 0, 2, A);
    let peer = [&[0][..], &wire(A)].concat();
    let first = net.done(B, LE_READ_LOCAL_RESOLVABLE_ADDRESS, &peer);
    net.wait(ms(900));
    assert_eq!(net.done(B, LE_READ_LOCAL_RESOLVABLE_ADDRESS, &peer), first);
    net.wait(ms(100));
    assert_ne!(net.done(B, LE_READ_LOCAL_RESOLVABLE_ADDRESS, &peer), first);
}

#[test]
fn without_resolution_a_private_address_stays_one() {
    let mut net = private();
    net.done(A, LE_SET_ADDRESS_RESOLUTION_ENABLE, &[0]);
    net.done(A, LE_SET_SCAN_ENABLE, &[1, 1]);
    net.advertise(B, 0, 2, A);
    let report = net.le_event(A, ADVERTISING_REPORT);
    assert_eq!((report[2], report[8] >> 6), (1, 1));
}

/// Who has a key hides, unless the host puts up with it (device privacy)
#[test]
fn an_identity_address_is_ignored_in_network_privacy_mode() {
    let mut net = private();
    net.done(A, LE_SET_SCAN_ENABLE, &[1, 1]);
    net.advertise(B, 0, 0, A);
    net.silent(A);
    let mode = [&[0][..], &wire(B), &[1]].concat();
    assert_eq!(net.result(A, LE_SET_PRIVACY_MODE, &mode), [error::COMMAND_DISALLOWED]);
    net.done(A, LE_SET_SCAN_ENABLE, &[0, 0]);
    net.done(A, LE_SET_PRIVACY_MODE, &mode);
    net.done(A, LE_SET_SCAN_ENABLE, &[1, 1]);
    net.wait(ms(100));
    assert_eq!(net.le_event(A, ADVERTISING_REPORT)[2..9], [&[0][..], &wire(B)].concat());
}

#[test]
fn the_resolving_list_is_kept_in_order() {
    let mut net = private();
    let entry = |i: usize| [&[0][..], &wire(i), &PEER_KEY, &OWN_KEY].concat();
    assert_eq!(net.result(A, LE_ADD_TO_RESOLVING_LIST, &entry(B)), [error::INVALID_PARAMETERS]);
    net.done(A, LE_REMOVE_FROM_RESOLVING_LIST, &entry(B)[..7]);
    assert_eq!(net.result(A, LE_REMOVE_FROM_RESOLVING_LIST, &entry(B)[..7]), [error::UNKNOWN_CONNECTION]);
    net.done(A, LE_ADD_TO_RESOLVING_LIST, &entry(B));
    net.done(A, LE_CLEAR_RESOLVING_LIST, &[]);
    net.done(A, LE_ADD_TO_RESOLVING_LIST, &entry(B));
}
