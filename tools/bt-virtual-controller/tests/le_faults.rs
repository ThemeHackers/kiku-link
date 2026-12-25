//! Encryption of LE connections, and what the rules make of LE.

mod common;

use bt_virtual_controller::codes::{error, event, le_event::*};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{Fault, What};
use common::*;

const KEY: [u8; 16] = [0x5A; 16];

/// Reasons both hosts get for the end of their connection
#[track_caller]
fn ended(net: &mut Net) -> [u8; 2] {
    [A, B].map(|i| net.event(i, event::DISCONNECTION_COMPLETE)[3])
}

#[test]
fn both_have_the_key() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    // One at a time
    let again = net.status(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    assert_eq!(again, error::COMMAND_DISALLOWED);
    // The random number and the diversifier tell which key
    let request = net.le_event(B, LONG_TERM_KEY_REQUEST);
    assert_eq!(request, [&b.to_le_bytes()[..], &[7; 8], &[9, 1]].concat());
    net.silent(A);
    net.done(B, LE_LONG_TERM_KEY_REPLY, &[&b.to_le_bytes()[..], &KEY].concat());
    for i in [A, B] {
        assert_eq!(net.event(i, event::ENCRYPTION_CHANGE), [0, 1, 0, 1]);
        assert!(net.le_state(i).unwrap().encrypted);
    }
    // Again: a new key
    net.le_encrypt((a, b), [1; 16]);
    for i in [A, B] {
        assert_eq!(net.event(i, event::ENCRYPTION_KEY_REFRESH_COMPLETE), [0, 1, 0]);
    }
    assert!(net.notes.contains(&What::LeEncryption { peer: address(B), on: true }));
}

#[test]
fn a_wrong_key_ends_the_connection() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    net.le_event(B, LONG_TERM_KEY_REQUEST);
    net.done(B, LE_LONG_TERM_KEY_REPLY, &[&b.to_le_bytes()[..], &[1; 16]].concat());
    assert_eq!(ended(&mut net), [error::MIC_FAILURE; 2]);
}

#[test]
fn a_missing_key_is_told() {
    let mut net = Net::le(2, |_| {});
    let (a, b) = net.le_connect();
    let handle = b.to_le_bytes();
    // Nobody asked yet
    assert_eq!(net.result(B, LE_LONG_TERM_KEY_NEGATIVE_REPLY, &handle)[0], error::COMMAND_DISALLOWED);
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    net.le_event(B, LONG_TERM_KEY_REQUEST);
    net.done(B, LE_LONG_TERM_KEY_NEGATIVE_REPLY, &handle);
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE), [error::PIN_OR_KEY_MISSING, 1, 0, 0]);
    net.silent(B);
    // The connection is still there, and a new key works
    net.le_encrypt((a, b), KEY);
    net.event(A, event::ENCRYPTION_CHANGE);
    net.event(B, event::ENCRYPTION_CHANGE);
    // Once encrypted, there is no way back
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    net.le_event(B, LONG_TERM_KEY_REQUEST);
    net.done(B, LE_LONG_TERM_KEY_NEGATIVE_REPLY, &handle);
    assert_eq!(ended(&mut net), [error::PIN_OR_KEY_MISSING; 2]);
}

#[test]
fn only_the_central_encrypts() {
    let mut net = Net::le(2, |_| {});
    let (_, b) = net.le_connect();
    assert_eq!(net.status(B, LE_ENABLE_ENCRYPTION, &enable_encryption(b, KEY)), error::COMMAND_DISALLOWED);
}

#[test]
fn a_host_that_does_not_hear_of_keys_has_none() {
    let mut net = Net::le(2, |_| {});
    let (a, _) = net.le_connect();
    // Key requests are bit 4
    net.done(B, LE_SET_EVENT_MASK, &0x0Fu64.to_le_bytes());
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE)[0], error::PIN_OR_KEY_MISSING);
}

#[test]
fn a_host_that_keeps_the_key_to_itself_loses_the_connection() {
    let mut net = Net::le(2, |_| {});
    let (a, _) = net.le_connect();
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    net.le_event(B, LONG_TERM_KEY_REQUEST);
    net.wait(ms(39_999));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(ended(&mut net), [error::LMP_RESPONSE_TIMEOUT; 2]);
}

// --- Rules

#[test]
fn encryption_fails() {
    let mut net = Net::le(2, |_| {});
    let handles = net.le_connect();
    net.once(A, Fault::LeEncryptionFails { reason: error::PIN_OR_KEY_MISSING, ends_link: false });
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(handles.0, KEY));
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE), [error::PIN_OR_KEY_MISSING, 1, 0, 0]);
    net.silent(B);
    // Once: then it works
    net.le_encrypt(handles, KEY);
    net.event(A, event::ENCRYPTION_CHANGE);
}

#[test]
fn the_connection_goes_down_with_the_encryption() {
    for reason in [error::NOT_ESTABLISHED, error::CONNECTION_TIMEOUT] {
        let mut net = Net::le(2, |_| {});
        let (a, _) = net.le_connect();
        net.once(A, Fault::LeEncryptionFails { reason, ends_link: true });
        net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
        assert_eq!(ended(&mut net), [reason; 2]);
    }
}

#[test]
fn encryption_starts_late() {
    let mut net = Net::le(2, |_| {});
    let (a, _) = net.le_connect();
    net.once(A, Fault::LateOutcome { opcode: LE_ENABLE_ENCRYPTION, by: ms(700) });
    net.start(A, LE_ENABLE_ENCRYPTION, &enable_encryption(a, KEY));
    net.wait(ms(699));
    net.silent(B);
    net.wait(ms(1));
    net.le_event(B, LONG_TERM_KEY_REQUEST);
}

/// The first connection fails to be established, the second one lasts
#[test]
fn a_connection_is_lost() {
    let mut net = Net::le(2, |_| {});
    net.once(B, Fault::LeConnectionLost { after: ms(30), reason: error::NOT_ESTABLISHED });
    net.le_connect();
    net.wait(ms(29));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(ended(&mut net), [error::NOT_ESTABLISHED; 2]);
    net.le_connect();
    net.wait(ms(5000));
    net.silent(A);
}

/// A rule is for the connection it was used on
#[test]
fn a_lost_connection_does_not_take_the_next_one_with_it() {
    let mut net = Net::le(2, |_| {});
    net.once(A, Fault::LeConnectionLost { after: ms(1000), reason: error::CONNECTION_TIMEOUT });
    let (a, _) = net.le_connect();
    net.start(A, DISCONNECT, &[a as u8, 0, 0x13]);
    ended(&mut net);
    net.le_connect();
    net.wait(ms(2000));
    net.silent(A);
}

#[test]
fn a_connection_comes_late_or_not_at_all() {
    let mut net = Net::le(2, |_| {});
    net.once(B, Fault::LeConnectsUnheard);
    net.advertise(B, 0, 0, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(100));
    net.silent(A);
    // The next advertisement gets it through
    net.wait(ms(100));
    net.le_connected(A);

    let mut net = Net::le(2, |_| {});
    net.once(A, Fault::Refused { opcode: LE_CREATE_CONNECTION, status: error::COMMAND_DISALLOWED });
    assert_eq!(net.status(A, LE_CREATE_CONNECTION, &le_create(0, 0, B)), error::COMMAND_DISALLOWED);
    net.advertise(B, 0, 0, A);
    net.once(A, Fault::LateOutcome { opcode: LE_CREATE_CONNECTION, by: ms(1000) });
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(999));
    net.silent(A);
    net.wait(ms(101));
    net.le_connected(A);
}

#[test]
fn an_update_is_refused() {
    let mut net = Net::le(2, |_| {});
    let handles = net.le_connect();
    for (i, handle) in [(A, handles.0), (B, handles.1)] {
        net.once(i, Fault::LeUpdateRefused { status: 0x3B });
        net.start(i, LE_CONNECTION_UPDATE, &update(handle, [6, 6, 0, 100]));
        let complete = net.le_event(i, CONNECTION_UPDATE_COMPLETE);
        // The parameters are those from before
        assert_eq!((complete[0], complete[3]), (0x3B, 24));
    }
    net.silent(A);
}

#[test]
fn a_device_that_hangs_loses_the_connection_and_is_not_heard() {
    let mut net = Net::le(2, |_| {});
    net.le_connect();
    net.once(B, Fault::Hang { lasts: ms(6000), ends_links: false });
    // The supervision timeout is 5 s
    net.wait(ms(4999));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(ended(&mut net), [error::CONNECTION_TIMEOUT; 2]);
    net.advertise(B, 0, 0, A);
    net.start(A, LE_CREATE_CONNECTION, &le_create(0, 0, B));
    net.wait(ms(999));
    net.silent(A);
    net.wait(ms(101));
    net.le_connected(A);
}

/// The same calls give the same packets, private addresses too
#[test]
fn a_run_repeats_itself() {
    let run = || {
        let mut net = Net::le(2, |_| {});
        let entry = [&[0][..], &wire(B), &[1; 16], &[2; 16]].concat();
        net.done(A, LE_ADD_TO_RESOLVING_LIST, &entry);
        net.advertise(A, 0, 2, B);
        let address = net.done(A, LE_READ_LOCAL_RESOLVABLE_ADDRESS, &entry[..7]);
        net.done(A, LE_SET_ADVERTISING_ENABLE, &[0]);
        net.le_connect();
        (address, net.link.now(), net.notes)
    };
    assert_eq!(run(), run());
}
