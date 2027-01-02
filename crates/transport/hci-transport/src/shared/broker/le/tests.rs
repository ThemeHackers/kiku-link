//! LE connections of Windows', through a broker with a fake adapter

use super::super::identities::tests::{IDENTITY, IRK, PRIVATE, add, another};
use super::super::identities::{OP_ADD, OP_ENABLE};
use super::super::tests::{PEER, Rig, Sinks, accept_list_create, connection_complete, one_peer, two_peers};
use super::*;

const SCAN: [u8; 2] = [1, 0];
const PAUSE: [u8; 2] = [0, 0];

/// Create Connection to one address
fn create_to(address: LeAddress) -> Vec<u8> {
    let mut p = vec![0u8; 25];
    // Windows listens all the time
    p[..4].copy_from_slice(&[0x60, 0, 0x60, 0]);
    p[5] = address.kind;
    p[6..12].copy_from_slice(&address.addr);
    cmd(OP_LE_CREATE, &p)
}

/// A legacy report: event type, address, RSSI -58
fn report(event_type: u8, address: LeAddress) -> Vec<u8> {
    [&[EVENT, 0x3E, 15, 2, 1, event_type, address.kind], &address.addr[..], &[3, 2, 1, 6, 0xC6]].concat()
}

fn private_name() -> String {
    address_text(&PRIVATE.addr)
}

impl Rig {
    /// This host scans
    fn scanning(mut self) -> Rig {
        self.primary(&cmd(OP_LE_SCAN_ENABLE, &SCAN));
        self.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        self.io = Sinks::default();
        self
    }

    fn advertises(&mut self, event_type: u8, address: LeAddress) {
        let event = report(event_type, address);
        self.b.advertising(&mut self.io, &event);
        self.controller(&event);
    }

    /// The adapter paused the scan and got a connection to `address`
    fn connects_to(&mut self, address: LeAddress) {
        assert_eq!(self.io.phy.last(), Some(&cmd(OP_LE_SCAN_ENABLE, &PAUSE)));
        self.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        assert_eq!(self.created_to(), address.addr);
        assert_eq!(self.io.phy.last().unwrap()[4 + 5], address.kind);
        self.controller(&status_event(OP_LE_CREATE, 0));
    }

    /// The cancel the broker sent itself, carried out
    fn cancelled(&mut self) {
        assert_eq!(self.io.phy.last(), Some(&cmd(OP_LE_CREATE_CANCEL, &[])));
        self.controller(&complete(OP_LE_CREATE_CANCEL, 0));
        self.controller(&connection_complete(0x02, 0, &[0; 6], 24));
    }

    /// Windows is told the key of the device with [`IDENTITY`]
    fn paired(&mut self) {
        self.guest(&cmd(OP_ADD, &add(IDENTITY, IRK)));
        self.guest(&cmd(OP_ENABLE, &[1]));
        self.guest(&cmd(OP_LE_ADD_ACCEPT, &[&[IDENTITY.kind][..], &IDENTITY.addr].concat()));
        self.io = Sinks::default();
    }
}

#[test]
fn legacy_create_on_extended_controller() {
    let mut r = one_peer();
    r.b.scan_enable = Some(cmd(OP_LE_EXT_SCAN_ENABLE, &[1, 0, 0, 0, 0, 0]));
    r.seen(0, 0, -60);
    r.guest(&create_to(LeAddress { kind: 0, addr: r.raw(0) }));
    assert_eq!(r.io.phy, vec![cmd(OP_LE_EXT_SCAN_ENABLE, &[0; 6])]);
    r.controller(&complete(OP_LE_EXT_SCAN_ENABLE, 0));
    let sent = r.io.phy.last().unwrap();
    assert_eq!(&sent[1..3], &[0x43, 0x20]);
    // Filter policy, own type, peer type, peer, PHYs, scan interval and window
    assert_eq!(&sent[4..7], &[0, 0, 0]);
    assert_eq!(&sent[7..13], &r.raw(0));
    assert_eq!(&sent[13..18], &[1, 0x60, 0, 0x60, 0]);
    r.controller(&status_event(OP_LE_EXT_CREATE, 0));
    assert_eq!(r.io.guest.last().unwrap(), &status_event(OP_LE_CREATE, 0));
    assert!(r.io.primary.is_empty());
}

#[test]
fn a_fast_interval_is_slowed_at_create() {
    let mut r = one_peer();
    let mut p = create_to(LeAddress { kind: 0, addr: r.raw(0) });
    p[4 + 13..4 + 17].copy_from_slice(&[6, 0, 6, 0]);
    r.guest(&p);
    let sent = r.io.phy.last().unwrap();
    assert_eq!(&sent[4 + 13..4 + 17], &[12, 0, 24, 0]);
    // As much listening as Windows asked for, and at least ATTEMPT_SCAN
    assert_eq!(&sent[4..8], &[0x60, 0, 0x60, 0]);
    let mut r = one_peer();
    p[4..8].copy_from_slice(&[0, 8, 0x12, 0]);
    r.guest(&p);
    assert_eq!(&r.io.phy.last().unwrap()[4..8], &[0x60, 0, 0x12, 0]);
}

#[test]
fn one_connection_at_a_time() {
    let mut r = two_peers();
    r.seen(0, 0, -60);
    r.guest(&accept_list_create());
    let sent = r.io.phy.len();
    r.guest(&accept_list_create());
    assert_eq!(r.io.phy.len(), sent);
    assert_eq!(r.io.guest.last().unwrap(), &status_event(OP_LE_CREATE, DISALLOWED));
}

#[test]
fn accept_list_goes_to_the_last_advertiser() {
    let mut r = two_peers();
    r.seen(0, 0, -60);
    r.advance(1000);
    r.seen(1, 0, -50);
    r.guest(&accept_list_create());
    assert_eq!(r.created_to(), r.raw(1));
}

#[test]
fn windows_reset_clears_its_accept_list() {
    let mut r = two_peers();
    r.seen(0, 0, -60);
    assert!(!r.guest(&cmd(OP_RESET, &[])));
    r.guest(&accept_list_create());
    assert!(r.io.phy.is_empty());
    assert_eq!(r.io.guest.last().unwrap(), &status_event(OP_LE_CREATE, UNKNOWN_CONNECTION));
}

#[test]
fn the_scan_goes_on_after_a_connection() {
    let mut r = one_peer().scanning();
    let to = LeAddress { kind: 0, addr: r.raw(0) };
    r.seen(0, 0, -60);
    r.guest(&create_to(to));
    r.connects_to(to);
    r.controller(&connection_complete(0, 0x40, &to.addr, 24));
    assert_eq!(r.io.phy.last().unwrap(), &cmd(OP_LE_SCAN_ENABLE, &SCAN));
}

/// This host turns its scan off, or on with other parameters, while the
/// adapter connects: that is what the scan goes on with
#[test]
fn this_hosts_scan_changes_during_a_connection() {
    let mut r = one_peer().scanning();
    let to = LeAddress { kind: 0, addr: r.raw(0) };
    r.seen(0, 0, -60);
    r.guest(&create_to(to));
    r.connects_to(to);
    r.primary(&cmd(OP_LE_SCAN_ENABLE, &PAUSE));
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    r.controller(&connection_complete(0, 0x40, &to.addr, 24));
    assert_eq!(r.io.phy.last().unwrap(), &cmd(OP_LE_SCAN_ENABLE, &PAUSE));
}

/// Windows' peripherals are off: its connection waits here, and whichever
/// comes back gets it
#[test]
fn a_connection_waits_until_a_device_advertises() {
    let mut r = two_peers().scanning();
    r.guest(&accept_list_create());
    assert_eq!(r.told(), [status_event(OP_LE_CREATE, 0)]);
    r.advance(60_000);
    r.b.tick(&mut r.io);
    assert!(r.io.phy.is_empty());
    let other = LeAddress { kind: 1, addr: r.raw(1) };
    // A scan response and a report that takes no connection
    r.advertises(4, other);
    r.advertises(3, other);
    assert!(r.io.phy.is_empty());
    r.advertises(0, other);
    r.connects_to(other);
    // Windows had its answer
    assert!(r.told().is_empty());
    r.controller(&connection_complete(0, 0x42, &other.addr, 24));
    assert_eq!(r.b.peers[1].handle, Some(0x42));
    let mut told = connection_complete(0, 0x42, &other.addr, 24);
    told[8] = 1;
    assert_eq!(r.told(), [told]);
}

/// The device went away again: the broker stops the adapter's attempt, and
/// the next device to advertise gets one
#[test]
fn an_attempt_gives_way_to_the_scan() {
    let mut r = two_peers().scanning();
    r.guest(&accept_list_create());
    let (first, other) = (LeAddress { kind: 0, addr: r.raw(0) }, LeAddress { kind: 0, addr: r.raw(1) });
    r.advertises(0, first);
    r.connects_to(first);
    r.told();
    r.advance(9_000);
    r.b.tick(&mut r.io);
    assert_eq!(r.created_to(), first.addr);
    r.advance(1_000);
    r.b.tick(&mut r.io);
    r.cancelled();
    // The scan is back, and Windows heard of nothing
    assert_eq!(r.io.phy.last(), Some(&cmd(OP_LE_SCAN_ENABLE, &SCAN)));
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    assert!(r.told().is_empty());
    r.advertises(0, other);
    r.connects_to(other);
    r.controller(&connection_complete(0, 0x42, &other.addr, 24));
    assert_eq!(r.told(), [connection_complete(0, 0x42, &other.addr, 24)]);
}

#[test]
fn windows_cancels() {
    let over = connection_complete(0x02, 0, &[0; 6], 0);
    let failed = |told: Vec<Vec<u8>>| {
        assert_eq!(told[0], complete(OP_LE_CREATE_CANCEL, 0));
        assert_eq!((told.len(), &told[1][3..5]), (2, &over[3..5]));
    };
    let mut r = two_peers().scanning();
    let first = LeAddress { kind: 0, addr: r.raw(0) };
    let cancel = cmd(OP_LE_CREATE_CANCEL, &[]);
    // While it waits here
    r.guest(&accept_list_create());
    r.told();
    r.guest(&cancel);
    failed(r.told());
    assert!(r.io.phy.is_empty());
    r.advertises(0, first);
    assert!(r.io.phy.is_empty());
    // At the adapter
    r.guest(&accept_list_create());
    r.connects_to(first);
    r.told();
    r.guest(&cancel);
    r.cancelled();
    failed(r.told());
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    // While the broker cancels it itself
    r.advertises(0, first);
    r.guest(&accept_list_create());
    r.connects_to(first);
    r.told();
    r.advance(10_000);
    r.b.tick(&mut r.io);
    let sent = r.io.phy.len();
    r.guest(&cancel);
    assert_eq!(r.io.phy.len(), sent);
    r.cancelled();
    failed(r.told());
    assert!(r.b.create.is_none() && r.b.attempt.is_none());
    // Nothing to cancel: the virtual controller answers
    assert!(!r.guest(&cancel));
}

#[test]
fn a_link_that_beats_the_cancel() {
    let mut r = two_peers().scanning();
    let first = LeAddress { kind: 0, addr: r.raw(0) };
    r.guest(&accept_list_create());
    r.advertises(0, first);
    r.connects_to(first);
    r.told();
    r.advance(10_000);
    r.b.tick(&mut r.io);
    r.controller(&connection_complete(0, 0x40, &first.addr, 24));
    r.controller(&complete(OP_LE_CREATE_CANCEL, DISALLOWED));
    assert_eq!(r.told(), [connection_complete(0, 0x40, &first.addr, 24)]);
    assert_eq!(r.b.peers[0].handle, Some(0x40));
    assert!(r.b.create.is_none() && r.b.attempt.is_none());
}

#[test]
fn windows_leaves_while_it_connects() {
    for connected in [false, true] {
        let mut r = two_peers().scanning();
        let first = LeAddress { kind: 0, addr: r.raw(0) };
        r.guest(&accept_list_create());
        r.advertises(0, first);
        r.connects_to(first);
        r.told();
        r.b.guest_closed(&mut r.io);
        if connected {
            r.controller(&connection_complete(0, 0x40, &first.addr, 24));
            r.controller(&complete(OP_LE_CREATE_CANCEL, DISALLOWED));
            assert_eq!(r.io.phy.last(), Some(&cmd(OP_DISCONNECT, &[0x40, 0, 0x13])));
        } else {
            r.cancelled();
            assert_eq!(r.io.phy.last(), Some(&cmd(OP_LE_SCAN_ENABLE, &SCAN)));
        }
        assert!(r.told().is_empty());
        // Nor does this host, but for the reports of its scan
        assert!(r.io.primary.iter().all(|p| p[1] == 0x3E && p[3] == 2));
        assert!(r.b.create.is_none() && r.b.attempt.is_none());
    }
}

/// The controller Windows reset has no links: what comes from the ones it had
/// is not for the next session
#[test]
fn a_link_from_before_a_reset_stays_hidden() {
    let mut r = one_peer().scanning();
    let to = LeAddress { kind: 0, addr: r.raw(0) };
    r.seen(0, 0, -60);
    r.guest(&create_to(to));
    r.connects_to(to);
    r.controller(&connection_complete(0, 0x40, &to.addr, 24));
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    // A command of the old session is at the adapter
    r.guest(&cmd(OP_READ_RSSI, &[0x40, 0]));
    r.guest(&cmd(OP_RESET, &[]));
    r.told();
    r.controller(&complete_with(OP_READ_RSSI, &[0, 0x40, 0, 0xC4]));
    assert_eq!(r.io.phy.last(), Some(&cmd(OP_DISCONNECT, &[0x40, 0, 0x13])));
    r.controller(&status_event(OP_DISCONNECT, 0));
    r.io.primary.clear();
    r.controller(&[ACL, 0x40, 0x20, 1, 0, 7]);
    r.controller(&[EVENT, 0x13, 5, 1, 0x40, 0, 1, 0]);
    r.controller(&[EVENT, 0x3E, 10, 3, 0, 0x40, 0, 12, 0, 0, 0, 100, 0]);
    assert!(r.told().is_empty() && r.io.primary.is_empty());
    // Neither host may use it
    r.guest(&cmd(OP_READ_RSSI, &[0x40, 0]));
    assert_eq!(r.told(), [complete_with(OP_READ_RSSI, &[0x02, 0x40, 0, 0])]);
    r.primary(&cmd(OP_DISCONNECT, &[0x40, 0, 0x13]));
    assert_eq!(r.io.primary.pop(), Some(status_event(OP_DISCONNECT, 0x02)));
    // Windows connects again: once the old link is down
    let sent = r.io.phy.len();
    r.advertises(0, to);
    r.guest(&create_to(to));
    assert_eq!(r.told(), [status_event(OP_LE_CREATE, 0)]);
    r.advertises(0, to);
    assert_eq!(r.io.phy.len(), sent);
    r.controller(&[EVENT, 5, 4, 0, 0x40, 0, 0x16]);
    assert!(r.told().is_empty());
    r.advertises(0, to);
    r.connects_to(to);
    r.controller(&connection_complete(0, 0x40, &to.addr, 24));
    assert_eq!(r.b.peers[0].handle, Some(0x40));
    r.controller(&[ACL, 0x40, 0x20, 1, 0, 7]);
    assert_eq!(r.told().last(), Some(&vec![ACL, 0x40, 0x20, 1, 0, 7]));
}

/// The next session connects while the attempt of the last one ends
#[test]
fn a_connection_after_a_reset_waits_for_the_abandoned_one() {
    for cancels in [false, true] {
        let mut r = one_peer().scanning();
        let to = LeAddress { kind: 0, addr: r.raw(0) };
        r.seen(0, 0, -60);
        r.guest(&create_to(to));
        r.connects_to(to);
        r.guest(&cmd(OP_RESET, &[]));
        r.told();
        r.guest(&create_to(to));
        assert_eq!(r.told(), [status_event(OP_LE_CREATE, 0)]);
        if cancels {
            r.guest(&cmd(OP_LE_CREATE_CANCEL, &[]));
            let told = r.told();
            assert_eq!(told[0], complete(OP_LE_CREATE_CANCEL, 0));
            assert_eq!(&told[1][3..5], &[1, UNKNOWN_CONNECTION]);
        }
        r.cancelled();
        assert!(r.told().is_empty());
        assert_eq!(r.io.phy.last(), Some(&cmd(OP_LE_SCAN_ENABLE, &SCAN)));
        r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        let sent = r.io.phy.len();
        r.advertises(0, to);
        if cancels {
            assert_eq!(r.io.phy.len(), sent);
        } else {
            r.connects_to(to);
        }
    }
}

/// The adapter refuses the connection of the Windows that left
#[test]
fn a_refusal_after_a_reset() {
    let mut r = one_peer().scanning();
    let to = LeAddress { kind: 0, addr: r.raw(0) };
    r.seen(0, 0, -60);
    r.guest(&create_to(to));
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    r.guest(&cmd(OP_RESET, &[]));
    r.told();
    r.controller(&status_event(OP_LE_CREATE, DISALLOWED));
    r.controller(&complete(OP_LE_CREATE_CANCEL, DISALLOWED));
    assert_eq!(r.io.phy.last(), Some(&cmd(OP_LE_SCAN_ENABLE, &SCAN)));
    assert!(r.told().is_empty());
    assert!(r.b.create.is_none() && r.b.attempt.is_none());
}

/// The adapter answers nothing to the connection command: it may have
/// started it all the same
#[test]
fn an_unanswered_connection_is_cancelled() {
    for connected in [false, true] {
        let mut r = one_peer().scanning();
        let to = LeAddress { kind: 0, addr: r.raw(0) };
        r.seen(0, 0, -60);
        r.guest(&create_to(to));
        r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
        r.advance(3_000);
        r.b.tick(&mut r.io);
        assert_eq!(r.told(), [status_event(OP_LE_CREATE, UNSPECIFIED)]);
        assert_eq!(r.io.phy.last(), Some(&cmd(OP_LE_CREATE_CANCEL, &[])));
        r.io.primary.clear();
        if connected {
            r.controller(&connection_complete(0, 0x40, &to.addr, 24));
            r.controller(&complete(OP_LE_CREATE_CANCEL, DISALLOWED));
            r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
            assert_eq!(r.io.phy.last(), Some(&cmd(OP_DISCONNECT, &[0x40, 0, 0x13])));
        } else {
            r.controller(&complete(OP_LE_CREATE_CANCEL, DISALLOWED));
            assert_eq!(r.io.phy.last(), Some(&cmd(OP_LE_SCAN_ENABLE, &SCAN)));
        }
        assert!(r.told().is_empty() && r.io.primary.is_empty());
        assert!(r.b.create.is_none() && r.b.attempt.is_none());
    }
}

#[test]
fn a_reset_of_the_adapter_ends_a_waiting_connection() {
    let mut r = two_peers().scanning();
    r.guest(&accept_list_create());
    r.told();
    r.primary(&cmd(OP_RESET, &[]));
    assert_eq!(&r.told()[0][3..5], &[1, 0x02]);
    assert_eq!(r.io.phy, [cmd(OP_RESET, &[])]);
}

// ---- private addresses ------------------------------------------------------

/// A device selected by a private address: Windows pairs with it, and finds
/// it again at every address it takes
#[test]
fn a_device_that_changes_its_address() {
    let mut r = Rig::new(&[&private_name()]).scanning();
    // Not paired: Windows sees what is on the air
    r.advertises(0, PRIVATE);
    assert_eq!(&r.io.adverts[0][3..10], [&[1][..], &PRIVATE.addr].concat());
    r.guest(&create_to(PRIVATE));
    r.connects_to(PRIVATE);
    r.controller(&connection_complete(0, 0x40, &PRIVATE.addr, 24));
    assert_eq!(&r.told()[1][8..15], [&[1][..], &PRIVATE.addr].concat());
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    r.paired();
    r.controller(&[EVENT, 5, 4, 0, 0x40, 0, 0x13]);
    r.io = Sinks::default();

    // Windows waits for the identity; the device is back at another address
    r.advance(5_000);
    r.guest(&accept_list_create());
    r.advertises(0, another(1));
    let shown = [&[2 | IDENTITY.kind][..], &IDENTITY.addr].concat();
    assert_eq!(&r.io.adverts[0][3..10], shown);
    r.connects_to(another(1));
    r.controller(&connection_complete(0, 0x41, &another(1).addr, 24));
    // LE Connection Complete has no resolved types
    assert_eq!(&r.told()[1][8..15], [&[IDENTITY.kind][..], &IDENTITY.addr].concat());
    assert_eq!(r.b.peers[0].handle, Some(0x41));
    assert_eq!(r.b.snapshot()[0].address, private_name());
    r.controller(&complete(OP_LE_SCAN_ENABLE, 0));
    r.controller(&[EVENT, 5, 4, 0, 0x41, 0, 0x13]);

    // By address, with the enhanced event
    r.guest(&cmd(OP_LE_SET_EVENT_MASK, &(0x3FFu64).to_le_bytes()));
    r.advertises(0, another(2));
    r.guest(&create_to(LeAddress { kind: 2, ..IDENTITY }));
    r.connects_to(another(2));
    r.controller(&connection_complete(0, 0x42, &another(2).addr, 24));
    let told = r.told().pop().unwrap();
    assert_eq!((told[2], told[3], told.len()), (31, 10, 34));
    assert_eq!(&told[8..15], shown);
    assert_eq!(&told[15..27], [&[0; 6][..], &another(2).addr].concat());
    assert_eq!(&told[27..29], &[24, 0]);
}

/// Resolution is off: the addresses as they are on the air, though the
/// device is known
#[test]
fn without_resolution_windows_gets_private_addresses() {
    let mut r = Rig::new(&[&private_name()]).scanning();
    r.paired();
    r.guest(&cmd(OP_ENABLE, &[0]));
    r.advertises(0, another(1));
    assert_eq!(&r.io.adverts[0][3..10], [&[1][..], &another(1).addr].concat());
}

/// Selected by its identity address, or found again by the key after a
/// restart; another device's private address stays unseen
#[test]
fn whose_private_address_it_is() {
    let identity = address_text(&IDENTITY.addr);
    for selected in [identity, private_name()] {
        let mut r = Rig::new(&[&selected]).scanning();
        r.advertises(0, another(1));
        assert!(r.io.adverts.is_empty());
        r.paired();
        r.advertises(0, another(1));
        assert_eq!(r.io.adverts.len(), 1, "{selected}");
    }
    let mut r = Rig::new(&[PEER]).scanning();
    r.paired();
    r.advertises(0, another(1));
    assert!(r.io.adverts.is_empty());
}

/// Windows changes its list as it adds the next device: a device keeps its
/// identity here meanwhile
#[test]
fn a_connection_to_an_identity_whose_key_is_gone() {
    let mut r = Rig::new(&[&private_name()]).scanning();
    r.paired();
    r.guest(&cmd(super::super::identities::OP_CLEAR, &[]));
    r.advertises(0, PRIVATE);
    r.guest(&accept_list_create());
    r.connects_to(PRIVATE);
}
