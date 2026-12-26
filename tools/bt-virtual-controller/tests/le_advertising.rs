//! Advertising and scanning, with the older commands and the extended ones.

mod common;

use bt_virtual_controller::What;
use bt_virtual_controller::codes::{error, event, le_event::*};
use bt_virtual_controller::commands::*;
use common::*;

/// What a legacy report says: event type, address type, address, data
fn report(net: &mut Net, i: usize) -> (u8, u8, Vec<u8>, Vec<u8>) {
    let r = net.le_event(i, ADVERTISING_REPORT);
    // One report, heard at -55 dBm
    assert_eq!((r[0], r[9] as usize, r[r.len() - 1] as i8), (1, r.len() - 11, -55));
    (r[1], r[2], r[3..9].to_vec(), r[10..r.len() - 1].to_vec())
}

struct Extended {
    kind: u16,
    address_type: u8,
    address: Vec<u8>,
    secondary_phy: u8,
    sid: u8,
    data: Vec<u8>,
}

#[track_caller]
fn extended_report(net: &mut Net, i: usize) -> Extended {
    let r = net.le_event(i, EXTENDED_ADVERTISING_REPORT);
    assert_eq!((r[0], r[10], usize::from(r[24]), r[14] as i8), (1, 1, r.len() - 25, -55));
    Extended {
        kind: u16_at(&r, 1),
        address_type: r[3],
        address: r[4..10].to_vec(),
        secondary_phy: r[11],
        sid: r[12],
        data: r[25..].to_vec(),
    }
}

/// Active or not, own address type 0, filter policy; then duplicates
fn scan(net: &mut Net, i: usize, active: bool, filter: u8, no_duplicates: bool) {
    net.done(i, LE_SET_SCAN_PARAMETERS, &[active.into(), 0x60, 0, 0x30, 0, 0, filter]);
    net.done(i, LE_SET_SCAN_ENABLE, &[1, no_duplicates.into()]);
}

fn scan_extended(net: &mut Net, i: usize, active: bool, no_duplicates: bool) {
    net.done(i, LE_SET_EXTENDED_SCAN_PARAMETERS, &[0, 0, 1, active.into(), 0x60, 0, 0x30, 0]);
    net.done(i, LE_SET_EXTENDED_SCAN_ENABLE, &[1, no_duplicates.into(), 0, 0, 0, 0]);
}

fn data(net: &mut Net, i: usize) {
    net.done(i, LE_SET_ADVERTISING_DATA, &[&[3, 2, 1, 6][..], &[0; 28]].concat());
    net.done(i, LE_SET_SCAN_RESPONSE_DATA, &[&[2, 1, 9][..], &[0; 29]].concat());
}

fn set_data(net: &mut Net, i: usize, opcode: u16, handle: u8, operation: u8, data: &[u8]) -> u8 {
    net.result(i, opcode, &[&[handle, operation, 1, data.len() as u8][..], data].concat())[0]
}

#[test]
fn a_scan_hears_every_type() {
    let mut net = Net::le_legacy(2);
    data(&mut net, B);
    scan(&mut net, A, true, 0, false);
    for (kind, heard, answers) in [(0, 0, true), (2, 2, true), (3, 3, false)] {
        net.advertise(B, kind, 0, A);
        assert_eq!(report(&mut net, A), (heard, 0, wire(B), vec![2, 1, 6]));
        if answers {
            assert_eq!(report(&mut net, A), (4, 0, wire(B), vec![1, 9]));
        }
        net.done(B, LE_SET_ADVERTISING_ENABLE, &[0]);
    }
    // Directed at A, with a high and a low duty cycle: no data
    for kind in [1, 4] {
        net.advertise(B, kind, 0, A);
        assert_eq!(report(&mut net, A), (1, 0, wire(B), vec![]));
        net.done(B, LE_SET_ADVERTISING_ENABLE, &[0]);
    }
    net.wait(ms(1000));
    net.silent(A);
}

#[test]
fn it_is_repeated_at_the_interval() {
    let mut net = Net::le_legacy(2);
    scan(&mut net, A, false, 0, false);
    net.advertise(B, 0, 0, A);
    report(&mut net, A);
    net.wait(ms(99));
    net.silent(A);
    net.wait(ms(1));
    report(&mut net, A);
    net.done(A, LE_SET_SCAN_ENABLE, &[0, 0]);
    net.wait(ms(500));
    net.silent(A);
}

#[test]
fn duplicates_are_left_out() {
    let mut net = Net::le(2, |_| {});
    scan_extended(&mut net, A, false, true);
    net.advertise_set(B, 1, 0x13, A);
    assert_eq!(set_data(&mut net, B, LE_SET_EXTENDED_ADVERTISING_DATA, 1, 3, &[1, 6]), 0);
    extended_report(&mut net, A);
    net.wait(ms(100));
    // New data is no duplicate
    assert_eq!(extended_report(&mut net, A).data, [1, 6]);
    net.wait(ms(1000));
    net.silent(A);
    // A scan that begins anew has heard nothing yet
    net.done(A, LE_SET_EXTENDED_SCAN_ENABLE, &[0; 6]);
    net.done(A, LE_SET_EXTENDED_SCAN_ENABLE, &[1, 1, 0, 0, 0, 0]);
    net.wait(ms(100));
    extended_report(&mut net, A);

    let mut net = Net::le_legacy(2);
    scan(&mut net, A, false, 0, true);
    net.advertise(B, 0, 0, A);
    report(&mut net, A);
    data(&mut net, B);
    net.wait(ms(1000));
    net.silent(A);
}

#[test]
fn an_extended_scan_hears_legacy_advertisements() {
    // B has the older commands only
    let mut net = Net::le(2, |_| {});
    data(&mut net, B);
    scan_extended(&mut net, A, true, false);
    net.advertise(B, 0, 0, A);
    let heard = extended_report(&mut net, A);
    assert_eq!((heard.kind, heard.address, heard.secondary_phy, heard.sid), (0x13, wire(B), 0, 0xFF));
    let response = extended_report(&mut net, A);
    assert_eq!((response.kind, response.data), (0x1B, vec![1, 9]));
    net.done(B, LE_SET_ADVERTISING_ENABLE, &[0]);
    net.advertise(B, 2, 0, A);
    assert_eq!([extended_report(&mut net, A).kind, extended_report(&mut net, A).kind], [0x12, 0x1A]);
}

#[test]
fn a_legacy_scan_does_not_hear_extended_pdus() {
    let mut net = Net::le(2, |_| {});
    scan(&mut net, A, false, 0, false);
    net.advertise_set(B, 1, 0x01, A);
    net.wait(ms(300));
    net.silent(A);
    net.advertise_set(B, 2, 0x13, A);
    assert_eq!(report(&mut net, A).0, 0);
}

#[test]
fn long_data_comes_in_pieces() {
    let mut net = Net::le(2, |_| {});
    net.done(B, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(3, 0, A));
    let long: Vec<u8> = (0..=255).chain(0..=99).collect();
    let op = LE_SET_EXTENDED_ADVERTISING_DATA;
    assert_eq!(set_data(&mut net, B, op, 3, 1, &long[..200]), 0);
    assert_eq!(set_data(&mut net, B, op, 3, 2, &long[200..]), 0);
    scan_extended(&mut net, A, false, false);
    net.done(B, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[1, 1, 3, 0, 0, 0]);
    let (first, second) = (extended_report(&mut net, A), extended_report(&mut net, A));
    // The first says that there is more
    assert_eq!((first.kind, second.kind, first.sid, first.secondary_phy), (0x20, 0, 5, 1));
    assert_eq!([first.data, second.data].concat(), long);
    // While it runs, only all at once
    assert_eq!(set_data(&mut net, B, op, 3, 1, &[0]), error::COMMAND_DISALLOWED);
    assert_eq!(set_data(&mut net, B, op, 9, 3, &[0]), error::UNKNOWN_ADVERTISING_SET);
}

#[test]
fn a_scannable_set_answers_and_tells() {
    let mut net = Net::le(2, |_| {});
    net.done(B, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(0, 0x02, A));
    // Nothing to answer with yet
    let enable = [1, 1, 0, 0, 0, 0];
    assert_eq!(net.result(B, LE_SET_EXTENDED_ADVERTISING_ENABLE, &enable), [error::COMMAND_DISALLOWED]);
    assert_eq!(set_data(&mut net, B, LE_SET_EXTENDED_SCAN_RESPONSE_DATA, 0, 3, &[7; 100]), 0);
    scan_extended(&mut net, A, true, false);
    net.done(B, LE_SET_EXTENDED_ADVERTISING_ENABLE, &enable);
    assert_eq!(extended_report(&mut net, A).kind, 0x02);
    let response = extended_report(&mut net, A);
    assert_eq!((response.kind, response.data), (0x0A, vec![7; 100]));
    assert_eq!(net.le_event(B, SCAN_REQUEST_RECEIVED), [&[0, 0][..], &wire(A)].concat());
}

#[test]
fn only_the_accept_list_is_heard() {
    let mut net = Net::le_legacy(3);
    net.done(A, LE_ADD_TO_ACCEPT_LIST, &[&[0][..], &wire(2)].concat());
    scan(&mut net, A, false, 1, false);
    net.advertise(B, 0, 0, A);
    net.silent(A);
    net.advertise(2, 0, 0, A);
    assert_eq!(report(&mut net, A).2, wire(2));
    // Not to be changed while it is used
    assert_eq!(net.result(A, LE_CLEAR_ACCEPT_LIST, &[]), [error::COMMAND_DISALLOWED]);
    net.done(A, LE_SET_SCAN_ENABLE, &[0, 0]);
    net.done(A, LE_REMOVE_FROM_ACCEPT_LIST, &[&[0][..], &wire(2)].concat());
    net.done(A, LE_SET_SCAN_ENABLE, &[1, 0]);
    net.wait(ms(200));
    net.silent(A);
}

#[test]
fn an_accept_list_has_an_end() {
    let mut net = Net::le(1, |_| {});
    for i in 0..16 {
        net.done(A, LE_ADD_TO_ACCEPT_LIST, &[0, i, 0, 0, 0, 0, 0]);
    }
    // Again is no new entry
    net.done(A, LE_ADD_TO_ACCEPT_LIST, &[0; 7]);
    assert_eq!(net.result(A, LE_ADD_TO_ACCEPT_LIST, &[1; 7]), [error::MEMORY_CAPACITY_EXCEEDED]);
    net.done(A, LE_CLEAR_ACCEPT_LIST, &[]);
    net.done(A, LE_ADD_TO_ACCEPT_LIST, &[1; 7]);
}

#[test]
fn a_scan_and_a_set_end_by_themselves() {
    let mut net = Net::le(2, |_| {});
    net.done(A, LE_SET_EXTENDED_SCAN_PARAMETERS, &[0, 0, 1, 0, 0x60, 0, 0x30, 0]);
    // 250 ms
    net.done(A, LE_SET_EXTENDED_SCAN_ENABLE, &[1, 0, 25, 0, 0, 0]);
    net.done(B, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(1, 0x10, A));
    net.done(B, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(2, 0x10, A));
    // One for 150 ms, the other three times
    net.done(B, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[1, 2, 1, 15, 0, 0, 2, 0, 0, 3]);
    net.wait(ms(300));
    // Both sets at 0 and 100 ms, the second at 200 ms again
    for _ in 0..5 {
        extended_report(&mut net, A);
    }
    assert_eq!(net.le_event(A, SCAN_TIMEOUT), []);
    net.silent(A);
    let scanning = |n: &What| if let What::LeScanning { on } = n { Some(*on) } else { None };
    assert_eq!(net.notes.iter().filter_map(scanning).collect::<Vec<_>>(), [true, false]);
    assert_eq!(net.le_event(B, ADVERTISING_SET_TERMINATED), [error::ADVERTISING_TIMEOUT, 1, 0, 0, 2]);
    assert_eq!(net.le_event(B, ADVERTISING_SET_TERMINATED), [error::LIMIT_REACHED, 2, 0, 0, 3]);
}

#[test]
fn directed_advertising_gives_up() {
    let mut net = Net::le(2, |_| {});
    net.advertise(B, 1, 0, A);
    net.wait(ms(1279));
    net.silent(B);
    net.wait(ms(1));
    let complete = net.le_event(B, ENHANCED_CONNECTION_COMPLETE);
    assert_eq!((complete[0], complete[3]), (error::ADVERTISING_TIMEOUT, 1));

    let mut net = Net::le(2, |_| {});
    net.advertise_set(B, 1, 0x1D, A);
    net.wait(ms(1280));
    assert_eq!(net.le_event(B, ADVERTISING_SET_TERMINATED)[..2], [error::ADVERTISING_TIMEOUT, 1]);
}

#[test]
fn sets_are_kept_apart() {
    let mut net = Net::le(1, |_| {});
    for handle in 0..4 {
        net.advertise_set(A, handle, 0x13, B);
    }
    let result = net.result(A, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(4, 0x13, B));
    assert_eq!(result[0], error::MEMORY_CAPACITY_EXCEEDED);
    assert_eq!(net.result(A, LE_REMOVE_ADVERTISING_SET, &[0]), [error::COMMAND_DISALLOWED]);
    net.done(A, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[0, 1, 0, 0, 0, 0]);
    net.done(A, LE_REMOVE_ADVERTISING_SET, &[0]);
    assert_eq!(net.result(A, LE_REMOVE_ADVERTISING_SET, &[0]), [error::UNKNOWN_ADVERTISING_SET]);
    assert_eq!(net.result(A, LE_CLEAR_ADVERTISING_SETS, &[]), [error::COMMAND_DISALLOWED]);
    // All of them
    net.done(A, LE_SET_EXTENDED_ADVERTISING_ENABLE, &[0, 0]);
    net.done(A, LE_CLEAR_ADVERTISING_SETS, &[]);
}

#[test]
fn a_random_address_is_set_first() {
    let mut net = Net::le(2, |_| {});
    let mut parameters = set_parameters(0, 0x13, A);
    parameters[10] = 1;
    net.done(B, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &parameters);
    let enable = [1, 1, 0, 0, 0, 0];
    assert_eq!(net.result(B, LE_SET_EXTENDED_ADVERTISING_ENABLE, &enable), [error::INVALID_PARAMETERS]);
    net.done(B, LE_SET_ADVERTISING_SET_RANDOM_ADDRESS, &[0, 1, 2, 3, 4, 5, 0xC6]);
    scan_extended(&mut net, A, false, false);
    net.done(B, LE_SET_EXTENDED_ADVERTISING_ENABLE, &enable);
    let heard = extended_report(&mut net, A);
    assert_eq!((heard.address_type, heard.address), (1, vec![1, 2, 3, 4, 5, 0xC6]));

    let mut net = Net::le_legacy(1);
    net.done(A, LE_SET_ADVERTISING_PARAMETERS, &[0xA0, 0, 0xA0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7, 0]);
    assert_eq!(net.result(A, LE_SET_ADVERTISING_ENABLE, &[1]), [error::INVALID_PARAMETERS]);
    net.done(A, LE_SET_RANDOM_ADDRESS, &[1, 2, 3, 4, 5, 0xC6]);
    net.done(A, LE_SET_ADVERTISING_ENABLE, &[1]);
    assert_eq!(net.result(A, LE_SET_RANDOM_ADDRESS, &[1; 6]), [error::COMMAND_DISALLOWED]);
}

#[test]
fn the_older_commands_and_the_extended_ones_do_not_mix() {
    let mut net = Net::le(1, |_| {});
    scan(&mut net, A, false, 0, false);
    assert_eq!(net.result(A, LE_SET_EXTENDED_SCAN_ENABLE, &[0; 6]), [error::COMMAND_DISALLOWED]);
    assert_eq!(net.status(A, LE_EXTENDED_CREATE_CONNECTION, &extended_create(0, 0, B)), error::COMMAND_DISALLOWED);
    net.done(A, LE_READ_NUMBER_OF_ADVERTISING_SETS, &[]);
    net.done(A, RESET, &[]);
    scan_extended(&mut net, A, false, false);
    assert_eq!(net.result(A, LE_SET_ADVERTISING_ENABLE, &[0]), [error::COMMAND_DISALLOWED]);
}

#[test]
fn masked_le_events_are_not_sent() {
    let mut net = Net::le(2, |_| {});
    // Extended reports are bit 12
    net.done(A, LE_SET_EVENT_MASK, &0x1Fu64.to_le_bytes());
    scan_extended(&mut net, A, false, false);
    net.advertise_set(B, 0, 0x13, A);
    net.silent(A);
    // LE Meta is bit 61 of the other mask
    net.done(A, LE_SET_EVENT_MASK, &[0xFF; 8]);
    net.done(A, SET_EVENT_MASK, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x1F]);
    net.wait(ms(100));
    net.silent(A);
    net.done(A, SET_EVENT_MASK, &[0xFF; 8]);
    net.wait(ms(100));
    net.event(A, event::LE_META);
}

#[test]
fn what_is_not_modelled_is_refused() {
    let mut net = Net::le(1, |_| {});
    // Scans on the coded PHY, and reports of what is directed at others
    for params in [[0, 0, 4, 0, 0x60, 0, 0x30, 0], [0, 2, 1, 0, 0x60, 0, 0x30, 0]] {
        assert_eq!(net.result(A, LE_SET_EXTENDED_SCAN_PARAMETERS, &params), [error::UNSUPPORTED_PARAMETER]);
    }
    // Anonymous advertisements; connectable and scannable at once
    let mut set =
        |properties| net.result(A, LE_SET_EXTENDED_ADVERTISING_PARAMETERS, &set_parameters(0, properties, B))[0];
    assert_eq!((set(0x20), set(0x03)), (error::UNSUPPORTED_PARAMETER, error::INVALID_PARAMETERS));
}
