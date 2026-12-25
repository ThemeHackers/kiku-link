//! Pairing, authentication and encryption.

mod common;

use bt_virtual_controller::codes::{error, event};
use bt_virtual_controller::commands::*;
use common::*;

const DISPLAY_YES_NO: u8 = 1;
const KEYBOARD_ONLY: u8 = 2;
const MITM: u8 = 5;

/// A asks for the pairing and has no key
fn begin(net: &mut Net) -> (u16, u16) {
    let (a, b) = net.connect(A, B);
    net.start(A, AUTHENTICATION_REQUESTED, &a.to_le_bytes());
    assert_eq!(net.event(A, event::LINK_KEY_REQUEST), wire(B));
    net.done(A, LINK_KEY_REQUEST_NEGATIVE_REPLY, &wire(B));
    (a, b)
}

/// A proves this key, B answers with that one: how it ends for A
fn authenticate(net: &mut Net, handle: u16, a: &[u8], b: Option<&[u8]>) -> u8 {
    net.start(A, AUTHENTICATION_REQUESTED, &handle.to_le_bytes());
    net.event(A, event::LINK_KEY_REQUEST);
    net.done(A, LINK_KEY_REQUEST_REPLY, &[&wire(B)[..], a].concat());
    assert_eq!(net.event(B, event::LINK_KEY_REQUEST), wire(A));
    match b {
        Some(key) => net.done(B, LINK_KEY_REQUEST_REPLY, &[&wire(A)[..], key].concat()),
        None => net.done(B, LINK_KEY_REQUEST_NEGATIVE_REPLY, &wire(A)),
    };
    net.event(A, event::AUTHENTICATION_COMPLETE)[0]
}

fn reconnect(net: &mut Net, handle: u16) -> u16 {
    net.start(A, DISCONNECT, &[&handle.to_le_bytes()[..], &[0x13]].concat());
    net.event(A, event::DISCONNECTION_COMPLETE);
    net.event(B, event::DISCONNECTION_COMPLETE);
    net.connect(A, B).0
}

#[test]
fn just_works_gives_both_the_same_key() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    let key = net.pair(a);
    assert_ne!(key, [0; 16]);
    net.silent(A);
    net.silent(B);

    // The key is good for the next connection
    let a = reconnect(&mut net, a);
    assert_eq!(authenticate(&mut net, a, &key, Some(&key)), 0);
}

#[test]
fn users_compare_a_number() {
    let mut net = Net::new();
    begin(&mut net);
    net.capabilities([DISPLAY_YES_NO, 0, MITM], [DISPLAY_YES_NO, 0, MITM]);
    let number = net.event(A, event::USER_CONFIRMATION_REQUEST);
    assert_eq!(net.event(B, event::USER_CONFIRMATION_REQUEST)[6..], number[6..]);
    assert!(u32::from_le_bytes(number[6..].try_into().unwrap()) < 1_000_000);
    net.done(B, USER_CONFIRMATION_REQUEST_REPLY, &wire(A));
    net.silent(A);
    net.done(A, USER_CONFIRMATION_REQUEST_REPLY, &wire(B));
    // An authenticated P-192 key
    assert_eq!(net.paired(A)[16], 5);
    assert_eq!(net.paired(B)[16], 5);
}

#[test]
fn a_user_says_no() {
    let mut net = Net::new();
    begin(&mut net);
    net.capabilities([DISPLAY_YES_NO, 0, MITM], [DISPLAY_YES_NO, 0, MITM]);
    net.event(A, event::USER_CONFIRMATION_REQUEST);
    net.event(B, event::USER_CONFIRMATION_REQUEST);
    net.done(B, USER_CONFIRMATION_REQUEST_NEGATIVE_REPLY, &wire(A));
    assert_eq!(net.event(B, event::SIMPLE_PAIRING_COMPLETE)[0], error::AUTHENTICATION_FAILURE);
    assert_eq!(net.event(A, event::SIMPLE_PAIRING_COMPLETE)[0], error::AUTHENTICATION_FAILURE);
    assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], error::AUTHENTICATION_FAILURE);
    net.silent(B);
}

#[test]
fn a_passkey_is_typed() {
    for right in [true, false] {
        let mut net = Net::new();
        begin(&mut net);
        net.capabilities([DISPLAY_YES_NO, 0, MITM], [KEYBOARD_ONLY, 0, MITM]);
        let shown = net.event(A, event::USER_PASSKEY_NOTIFICATION);
        net.event(B, event::USER_PASSKEY_REQUEST);
        net.done(B, SEND_KEYPRESS_NOTIFICATION, &[&wire(A)[..], &[1]].concat());
        assert_eq!(net.event(A, event::KEYPRESS_NOTIFICATION)[6], 1);
        let mut passkey = u32::from_le_bytes(shown[6..].try_into().unwrap());
        if !right {
            passkey ^= 1;
        }
        net.done(B, USER_PASSKEY_REQUEST_REPLY, &[&wire(A)[..], &passkey.to_le_bytes()].concat());
        if right {
            assert_eq!(net.paired(A), net.paired(B));
            assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], 0);
        } else {
            for i in [A, B] {
                assert_eq!(net.event(i, event::SIMPLE_PAIRING_COMPLETE)[0], error::AUTHENTICATION_FAILURE);
            }
        }
    }
}

#[test]
fn secure_connections_give_another_key_and_aes() {
    let mut net = Net::with(2, |c| c.secure_connections = true);
    net.done(A, WRITE_SECURE_CONNECTIONS_HOST_SUPPORT, &[1]);
    net.done(B, WRITE_SECURE_CONNECTIONS_HOST_SUPPORT, &[1]);
    let (a, _) = begin(&mut net);
    net.capabilities([3, 0, 0], [3, 0, 0]);
    for (i, other) in [(A, B), (B, A)] {
        net.event(i, event::USER_CONFIRMATION_REQUEST);
        net.done(i, USER_CONFIRMATION_REQUEST_REPLY, &wire(other));
    }
    // An unauthenticated P-256 key
    assert_eq!((net.paired(A)[16], net.paired(B)[16]), (7, 7));
    net.event(A, event::AUTHENTICATION_COMPLETE);
    net.start(A, SET_CONNECTION_ENCRYPTION, &encryption(a, true));
    assert_eq!((net.event(A, event::ENCRYPTION_CHANGE)[3], net.event(B, event::ENCRYPTION_CHANGE)[3]), (2, 2));
}

#[test]
fn a_wrong_or_missing_key_fails() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    let key = net.pair(a);
    let a = reconnect(&mut net, a);
    assert_eq!(authenticate(&mut net, a, &[7; 16], Some(&key)), error::AUTHENTICATION_FAILURE);
    assert_eq!(authenticate(&mut net, a, &key, None), error::PIN_OR_KEY_MISSING);
    assert_eq!(authenticate(&mut net, a, &key, Some(&key)), 0);
}

#[test]
fn a_host_without_simple_pairing_does_not_pair() {
    let mut net = Net::new();
    net.done(B, WRITE_SIMPLE_PAIRING_MODE, &[0]);
    begin(&mut net);
    net.event(A, event::IO_CAPABILITY_REQUEST);
    net.done(A, IO_CAPABILITY_REQUEST_REPLY, &[&wire(B)[..], &[3, 0, 0]].concat());
    assert_eq!(net.event(A, event::SIMPLE_PAIRING_COMPLETE)[0], error::PAIRING_NOT_ALLOWED);
    assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], error::PAIRING_NOT_ALLOWED);
    net.silent(B);
}

#[test]
fn a_host_refuses_to_pair() {
    let mut net = Net::new();
    begin(&mut net);
    net.event(A, event::IO_CAPABILITY_REQUEST);
    net.done(A, IO_CAPABILITY_REQUEST_REPLY, &[&wire(B)[..], &[3, 0, 0]].concat());
    net.event(B, event::IO_CAPABILITY_RESPONSE);
    net.event(B, event::IO_CAPABILITY_REQUEST);
    net.done(B, IO_CAPABILITY_REQUEST_NEGATIVE_REPLY, &[&wire(A)[..], &[error::PAIRING_NOT_ALLOWED]].concat());
    assert_eq!(net.event(A, event::SIMPLE_PAIRING_COMPLETE)[0], error::PAIRING_NOT_ALLOWED);
    assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], error::PAIRING_NOT_ALLOWED);
}

#[test]
fn a_silent_host_ends_the_authentication() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    net.start(A, AUTHENTICATION_REQUESTED, &a.to_le_bytes());
    net.event(A, event::LINK_KEY_REQUEST);
    net.done(A, LINK_KEY_REQUEST_REPLY, &[&wire(B)[..], &[1; 16]].concat());
    net.event(B, event::LINK_KEY_REQUEST);
    net.wait(ms(29_999));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], error::LMP_RESPONSE_TIMEOUT);
}

#[test]
fn the_central_wins_when_both_authenticate() {
    for first in [A, B] {
        let mut net = Net::new();
        let (a, b) = net.connect(A, B);
        let key = [5; 16];
        for (i, handle) in [(A, a), (B, b)] {
            net.start(i, AUTHENTICATION_REQUESTED, &handle.to_le_bytes());
            net.event(i, event::LINK_KEY_REQUEST);
        }
        let second = 1 - first;
        net.done(first, LINK_KEY_REQUEST_REPLY, &[&wire(second)[..], &key].concat());
        if first == A {
            // B gives way: its own ends, and it answers A's
            assert_eq!(net.event(B, event::AUTHENTICATION_COMPLETE)[0], error::LMP_COLLISION);
            net.event(B, event::LINK_KEY_REQUEST);
            net.done(B, LINK_KEY_REQUEST_REPLY, &[&wire(A)[..], &key].concat());
        } else {
            assert_eq!(net.event(B, event::AUTHENTICATION_COMPLETE)[0], error::LMP_COLLISION);
            net.done(A, LINK_KEY_REQUEST_REPLY, &[&wire(B)[..], &key].concat());
            net.event(B, event::LINK_KEY_REQUEST);
            net.done(B, LINK_KEY_REQUEST_REPLY, &[&wire(A)[..], &key].concat());
        }
        assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], 0);
        net.silent(B);
    }
}

#[test]
fn encryption_needs_a_key_and_has_a_size() {
    let mut net = Net::with(2, |c| c.key_size = if c.address == address(B) { 7 } else { 16 });
    let (a, b) = net.connect(A, B);
    net.start(A, SET_CONNECTION_ENCRYPTION, &encryption(a, true));
    let change = net.event(A, event::ENCRYPTION_CHANGE);
    assert_eq!((change[0], change[3]), (error::PIN_OR_KEY_MISSING, 0));
    assert_eq!(net.result(A, READ_ENCRYPTION_KEY_SIZE, &a.to_le_bytes())[0], error::INSUFFICIENT_SECURITY);

    net.pair(a);
    net.start(A, SET_CONNECTION_ENCRYPTION, &encryption(a, true));
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE), [&[0][..], &a.to_le_bytes(), &[1]].concat());
    assert_eq!(net.event(B, event::ENCRYPTION_CHANGE), [&[0][..], &b.to_le_bytes(), &[1]].concat());
    // The shorter of the two
    assert_eq!(net.done(A, READ_ENCRYPTION_KEY_SIZE, &a.to_le_bytes())[2], 7);
    assert_eq!(net.done(B, READ_ENCRYPTION_KEY_SIZE, &b.to_le_bytes())[2], 7);

    // Once more: only the asking host hears of it
    net.start(A, SET_CONNECTION_ENCRYPTION, &encryption(a, true));
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE)[3], 1);
    net.silent(B);
    net.start(B, SET_CONNECTION_ENCRYPTION, &encryption(b, false));
    assert_eq!((net.event(A, event::ENCRYPTION_CHANGE)[3], net.event(B, event::ENCRYPTION_CHANGE)[3]), (0, 0));
    assert_eq!(net.state(A).unwrap().key_size, None);
}
