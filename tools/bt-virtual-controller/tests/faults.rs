//! Every fault, and what a controller that hangs holds back.

mod common;

use bt_virtual_controller::codes::{error, event};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{ControllerId, Fault, Rule, What};
use common::*;

fn disconnect(handle: u16) -> Vec<u8> {
    [&handle.to_le_bytes()[..], &[0x13]].concat()
}

#[test]
fn a_command_gets_no_answer() {
    let mut net = Net::new();
    net.once(A, Fault::NoAnswer { opcode: READ_BD_ADDR });
    net.command(A, READ_BD_ADDR, &[]);
    net.wait(ms(60_000));
    net.silent(A);
    net.done(A, READ_BD_ADDR, &[]);
    assert!(net.notes.iter().any(|n| matches!(n, What::Fault { name: "no_answer", .. })));
}

#[test]
fn a_role_switch_is_accepted_and_never_happens() {
    let mut net = Net::new();
    net.connect(A, B);
    net.once(A, Fault::NoOutcome { opcode: SWITCH_ROLE });
    net.start(A, SWITCH_ROLE, &[&wire(B)[..], &[1]].concat());
    net.wait(ms(60_000));
    net.silent(A);
    net.silent(B);
}

#[test]
fn an_answer_comes_late() {
    let mut net = Net::new();
    net.once(A, Fault::LateAnswer { opcode: WRITE_CLASS_OF_DEVICE, by: ms(500) });
    net.command(A, WRITE_CLASS_OF_DEVICE, &[1, 2, 3]);
    // Another is answered meanwhile, and the first is not carried out yet
    assert_eq!(net.done(A, READ_CLASS_OF_DEVICE, &[]), [0; 3]);
    net.wait(ms(499));
    net.silent(A);
    net.wait(ms(1));
    net.event(A, event::COMMAND_COMPLETE);
    assert_eq!(net.done(A, READ_CLASS_OF_DEVICE, &[]), [1, 2, 3]);
}

#[test]
fn a_disconnect_comes_late() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    net.once(A, Fault::LateOutcome { opcode: DISCONNECT, by: ms(2000) });
    net.start(A, DISCONNECT, &disconnect(a));
    net.wait(ms(1999));
    net.silent(A);
    net.silent(B);
    net.wait(ms(1));
    // No second Command Status
    net.event(A, event::DISCONNECTION_COMPLETE);
    net.event(B, event::DISCONNECTION_COMPLETE);
}

#[test]
fn a_command_is_refused() {
    let mut net = Net::new();
    // As if the peer's page crossed
    net.once(A, Fault::Refused { opcode: CREATE_CONNECTION, status: error::CONNECTION_ALREADY_EXISTS });
    net.once(A, Fault::Refused { opcode: READ_BD_ADDR, status: error::COMMAND_DISALLOWED });
    assert_eq!(net.status(A, CREATE_CONNECTION, &create_connection(B)), error::CONNECTION_ALREADY_EXISTS);
    assert_eq!(net.result(A, READ_BD_ADDR, &[]), [error::COMMAND_DISALLOWED]);
    net.silent(B);
    net.connect(A, B);
}

#[test]
fn data_overtakes_the_encryption_event() {
    let mut net = Net::new();
    let (a, b) = net.connect(A, B);
    net.pair(a);
    net.once(B, Fault::LateEvent { event: event::ENCRYPTION_CHANGE, by: ms(20) });
    net.start(A, SET_CONNECTION_ENCRYPTION, &encryption(a, true));
    net.event(A, event::ENCRYPTION_CHANGE);
    net.acl(A, a, 2, b"early");
    assert_eq!(net.data(B), (b | 2 << 12, b"early".to_vec()));
    net.silent(B);
    net.wait(ms(20));
    net.event(B, event::ENCRYPTION_CHANGE);
}

#[test]
fn pages_go_unanswered() {
    let mut net = Net::new();
    let restart = Fault::PagesUnanswered { reported_after: Some(ms(300)) };
    net.install(B, Rule { fault: restart, times: None, lasts: Some(ms(1000)) });
    for _ in 0..2 {
        net.page(A, B);
        net.wait(ms(300));
        assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::PAGE_TIMEOUT);
    }
    assert_eq!(net.link.controllers()[B].counters().pages_unanswered, 2);
    net.wait(ms(400));
    net.connect(A, B);

    // Without a time of its own, the page timeout counts
    let mut net = Net::new();
    net.once(B, Fault::PagesUnanswered { reported_after: None });
    net.page(A, B);
    net.wait(ms(5119));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::PAGE_TIMEOUT);
}

#[test]
fn authentication_collides() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    // A rule about another peer does not count
    net.once(A, Fault::AuthenticationCollision { peer: Some(address(7)) });
    net.once(A, Fault::AuthenticationCollision { peer: Some(address(B)) });
    net.start(A, AUTHENTICATION_REQUESTED, &a.to_le_bytes());
    assert_eq!(net.event(A, event::AUTHENTICATION_COMPLETE)[0], error::DIFFERENT_TRANSACTION_COLLISION);
    net.silent(B);
    net.pair(a);
}

#[test]
fn encryption_collides_and_the_peer_does_it() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    net.pair(a);
    net.once(A, Fault::EncryptionCollision { peer: None, peer_encrypts_after: Some(ms(100)) });
    net.start(A, SET_CONNECTION_ENCRYPTION, &encryption(a, true));
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE)[0], error::DIFFERENT_TRANSACTION_COLLISION);
    net.wait(ms(99));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(net.event(A, event::ENCRYPTION_CHANGE)[..], [0, a as u8, 0, 1]);
    assert_eq!(net.event(B, event::ENCRYPTION_CHANGE)[0], 0);
}

#[test]
fn a_hang_holds_data_back_and_the_buffers_fill() {
    let mut net = Net::new();
    let (a, b) = net.connect(A, B);
    net.once(B, Fault::Hang { lasts: ms(3000), ends_links: false });
    for n in 0..8 {
        net.acl(A, a, 2, &[n]);
    }
    assert_eq!(net.state(A).unwrap().buffers_used, 8);
    net.silent(A);
    net.silent(B);
    // The host has no credit for a ninth
    net.acl(A, a, 2, &[8]);
    assert_eq!(net.event(A, event::DATA_BUFFER_OVERFLOW), [1]);
    assert!(net.notes.iter().any(|n| matches!(n, What::HostMistake(_))));

    net.wait(ms(3000));
    for n in 0..8 {
        assert_eq!(net.data(B), (b | 2 << 12, vec![n]));
        net.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
    }
    net.silent(A);
    net.silent(B);
}

#[test]
fn a_long_hang_ends_the_link() {
    // At the supervision timeout, or with the hang
    for (lasts, ends_links, lost_after) in [(ms(60_000), false, 20_000), (ms(5000), true, 5000)] {
        let mut net = Net::new();
        let (a, _) = net.connect(A, B);
        net.once(B, Fault::Hang { lasts, ends_links });
        net.acl(A, a, 2, b"lost");
        net.wait(ms(lost_after - 1));
        net.silent(A);
        net.wait(ms(1));
        assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[3], error::CONNECTION_TIMEOUT);
        assert_eq!(net.event(B, event::DISCONNECTION_COMPLETE)[3], error::CONNECTION_TIMEOUT);
        net.wait(lasts);
        net.silent(A);
        net.silent(B);
        net.connect(A, B);
    }
}

#[test]
fn a_disconnect_waits_for_a_peer_that_hangs() {
    let mut net = Net::new();
    let (a, _) = net.connect(A, B);
    let hang = net.install(B, Rule::once(Fault::Hang { lasts: ms(10_000), ends_links: false }));
    net.start(A, DISCONNECT, &disconnect(a));
    net.silent(A);
    // Removing the rule ends the hang
    assert!(net.link.remove(hang));
    net.wait(ms(0));
    net.event(B, event::DISCONNECTION_COMPLETE);
    net.event(A, event::DISCONNECTION_COMPLETE);
    assert!(!net.link.remove(hang));
}

#[test]
fn an_accept_during_a_hang_leaves_nobody_waiting() {
    let mut net = Net::new();
    net.page(A, B);
    net.event(B, event::CONNECTION_REQUEST);
    net.once(A, Fault::Hang { lasts: ms(60_000), ends_links: false });
    net.start(B, ACCEPT_CONNECTION_REQUEST, &[&wire(A)[..], &[1]].concat());
    net.connected(B);
    net.wait(ms(20_000));
    assert_eq!(net.event(B, event::DISCONNECTION_COMPLETE)[3], error::CONNECTION_TIMEOUT);
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::CONNECTION_TIMEOUT);
}

#[test]
fn held_data_is_flushed() {
    let mut net = Net::new();
    let (a, b) = net.connect(A, B);
    // 160 slots are 100 ms
    net.done(A, WRITE_AUTOMATIC_FLUSH_TIMEOUT, &[&a.to_le_bytes()[..], &[160, 0]].concat());
    assert_eq!(net.done(A, READ_AUTOMATIC_FLUSH_TIMEOUT, &a.to_le_bytes())[2..], [160, 0]);
    net.once(B, Fault::Hang { lasts: ms(1000), ends_links: false });
    net.acl(A, a, 0, b"stays");
    net.acl(A, a, 2, b"old");
    net.wait(ms(99));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(net.event(A, event::FLUSH_OCCURRED), a.to_le_bytes());
    assert_eq!(net.event(A, event::NUMBER_OF_COMPLETED_PACKETS)[3..], [1, 0]);
    // The rest of a flushed frame goes with it
    net.acl(A, a, 1, b"old too");
    net.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
    net.wait(ms(900));
    assert_eq!(net.data(B), (b | 2 << 12, b"stays".to_vec()));
    net.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
    net.silent(B);

    // Flush takes everything that waits
    net.once(B, Fault::Hang { lasts: ms(1000), ends_links: false });
    net.acl(A, a, 0, b"gone");
    net.done(A, FLUSH, &a.to_le_bytes());
    net.event(A, event::FLUSH_OCCURRED);
    net.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
    net.wait(ms(1000));
    net.silent(B);
}

#[test]
fn rules_run_out() {
    let mut net = Net::new();
    let fault = Fault::Refused { opcode: READ_BD_ADDR, status: error::COMMAND_DISALLOWED };
    let refused = |net: &mut Net| net.result(A, READ_BD_ADDR, &[])[0] != 0;
    net.install(A, Rule { fault, times: Some(2), lasts: None });
    assert_eq!([refused(&mut net), refused(&mut net), refused(&mut net)], [true, true, false]);
    net.install(A, Rule { fault, times: None, lasts: Some(ms(10)) });
    assert!(refused(&mut net));
    net.wait(ms(10));
    assert!(net.link.faults().is_empty());
    assert!(!refused(&mut net));
    let id = net.install(A, Rule::always(fault));
    assert_eq!(net.link.faults(), [(ControllerId(A), id, Rule::always(fault))]);
    assert!(net.link.remove(id));
    assert!(!refused(&mut net));
}

/// The same calls give the same packets
#[test]
fn a_run_repeats_itself() {
    let run = || {
        let mut net = Net::new();
        let (a, _) = net.connect(A, B);
        (net.pair(a), net.link.now(), net.notes)
    };
    assert_eq!(run(), run());
}
