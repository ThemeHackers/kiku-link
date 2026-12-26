//! Connected isochronous streams: groups, streams, their data, its pace, and
//! the end.

mod common;

use bt_virtual_controller::codes::{error, event, h4, le_event::*};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{Config, ControllerId, Fault, Time, What};
use common::*;

/// A group at 10 ms with one SDU size per stream, to the peripheral and back
fn group(streams: &[(u16, u16)]) -> Vec<u8> {
    // Group 1, 10 ms both ways, 20 ms and 40 ms of latency
    let mut params = vec![1, 0x10, 0x27, 0, 0x10, 0x27, 0, 0, 0, 0, 20, 0, 40, 0, streams.len() as u8];
    for (i, (down, up)) in streams.iter().enumerate() {
        params.push(i as u8 + 1);
        params.extend(down.to_le_bytes());
        params.extend(up.to_le_bytes());
        // 2M, 2 retransmissions
        params.extend([2, 2, 2, 2]);
    }
    params
}

fn with_streams(change: impl Fn(&mut Config)) -> Net {
    let mut net = Net::le(2, |c| {
        c.le.as_mut().unwrap().iso_buffers = Some((251, 6));
        change(c);
    });
    for i in [A, B] {
        net.done(i, LE_SET_HOST_FEATURE, &[32, 1]);
    }
    net
}

fn handles(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|h| h.to_le_bytes()).collect()
}

/// The handles at both ends
struct Streams {
    connection: (u16, u16),
    a: Vec<u16>,
    b: Vec<u16>,
}

/// The group is set and its streams are asked for
fn ask(net: &mut Net, streams: &[(u16, u16)]) -> Streams {
    let connection = net.le_connect();
    let set = net.done(A, LE_SET_CIG_PARAMETERS, &group(streams));
    assert_eq!(set[..2], [1, streams.len() as u8]);
    let a: Vec<u16> = set[2..].chunks(2).map(|h| u16_at(h, 0)).collect();
    let pairs: Vec<u16> = a.iter().flat_map(|&h| [h, connection.0]).collect();
    net.start(A, LE_CREATE_CIS, &[&[a.len() as u8][..], &handles(&pairs)].concat());
    Streams { connection, a, b: Vec::new() }
}

/// B's host takes the streams with these numbers
fn accept(net: &mut Net, streams: &mut Streams, numbers: &[u8]) {
    for &number in numbers {
        let request = net.le_event(B, CIS_REQUEST);
        assert_eq!((u16_at(&request, 0), &request[4..]), (streams.connection.1, &[1, number][..]));
        streams.b.push(u16_at(&request, 2));
    }
    for handle in streams.b.clone() {
        net.start(B, LE_ACCEPT_CIS_REQUEST, &handles(&[handle]));
        assert_eq!(net.le_event(B, CIS_ESTABLISHED)[0], 0);
    }
}

fn path(handle: u16, direction: u8) -> Vec<u8> {
    [&handles(&[handle])[..], &[direction, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0]].concat()
}

/// One stream that is up, with its data paths, 100 bytes to B
fn one(net: &mut Net) -> Streams {
    let mut streams = ask(net, &[(100, 0)]);
    accept(net, &mut streams, &[1]);
    assert_eq!(net.le_event(A, CIS_ESTABLISHED)[0], 0);
    net.done(A, LE_SETUP_ISO_DATA_PATH, &path(streams.a[0], 0));
    net.done(B, LE_SETUP_ISO_DATA_PATH, &path(streams.b[0], 1));
    streams
}

impl Net {
    fn iso(&mut self, i: usize, handle: u16, boundary: u16, load: &[u8]) {
        let head = [(handle | boundary << 12).to_le_bytes(), (load.len() as u16).to_le_bytes()].concat();
        self.send(i, &[&[h4::ISO][..], &head, load].concat());
    }

    /// A complete SDU in one packet
    fn sdu(&mut self, handle: u16, sequence: u16, data: &[u8]) {
        let load = [&handles(&[sequence, data.len() as u16])[..], data].concat();
        self.iso(A, handle, 2, &load);
    }

    /// The next packet for a host is an SDU: handle, time, number, data
    #[track_caller]
    fn sdu_heard(&mut self, i: usize) -> (u16, u32, u16, Vec<u8>) {
        let packet = self.packet(i);
        assert_eq!(packet[0], h4::ISO, "host {i} heard {packet:02X?}");
        // Complete, with a time stamp
        assert_eq!(packet[2] >> 4, 0b0110);
        let length = u16_at(&packet, 11);
        assert_eq!((usize::from(length), u16_at(&packet, 3)), (packet.len() - 13, length + 8));
        let stamp = u32::from_le_bytes(packet[5..9].try_into().unwrap());
        (u16_at(&packet, 1) & 0xFFF, stamp, u16_at(&packet, 9), packet[13..].to_vec())
    }

    #[track_caller]
    fn completed(&mut self, handle: u16, count: u16) {
        let params = self.event(A, event::NUMBER_OF_COMPLETED_PACKETS);
        assert_eq!(params, [&[1][..], &handles(&[handle, count])].concat());
    }

    #[track_caller]
    fn disconnected(&mut self, i: usize, handle: u16, reason: u8) {
        let params = self.event(i, event::DISCONNECTION_COMPLETE);
        assert_eq!(params, [&[0][..], &handles(&[handle]), &[reason]].concat());
    }

    fn late(&self) -> Vec<(u16, Time)> {
        let late = |n: &What| match *n {
            What::LeSduLate { sequence, by, .. } => Some((sequence, by)),
            _ => None,
        };
        self.notes.iter().filter_map(late).collect()
    }

    /// As a caller that looks at the clock often
    fn pass(&mut self, millis: u64) {
        for _ in 0..millis {
            self.wait(ms(1));
        }
    }
}

#[test]
fn a_group_and_its_streams_come_up() {
    let mut net = with_streams(|_| {});
    let mut streams = ask(&mut net, &[(100, 0), (100, 40)]);
    net.silent(A);
    accept(&mut net, &mut streams, &[1, 2]);
    let up = net.le_event(A, CIS_ESTABLISHED);
    let expected = [
        &handles(&[streams.a[0]])[..],
        &[0x88, 0x13, 0, 0x88, 0x13, 0], // sync delays: 5 ms
        &[0x88, 0x13, 0, 0x88, 0x13, 0], // latency: 5 ms, and one interval, less an SDU interval
        &[2, 2, 3, 1, 0, 1, 1],          // PHYs, sub-events, bursts, flush timeouts
        &[100, 0, 0, 0, 8, 0],
    ];
    assert_eq!(up[1..], expected.concat());
    // The microphone's direction of the second
    assert_eq!(net.le_event(A, CIS_ESTABLISHED)[18..20], [1, 1]);
    let states: Vec<_> = net.link.controllers()[A].le_streams().map(|s| (s.group, s.stream, s.up)).collect();
    assert_eq!(states, [(1, 1, true), (1, 2, true)]);
}

/// Without it, no host asks for a stream
#[test]
fn features_tell_of_streams_when_there_are_buffers() {
    let features = |net: &mut Net| net.done(A, LE_READ_LOCAL_FEATURES, &[])[3..5].to_vec();
    assert_eq!(features(&mut Net::le(1, |_| {})), [0, 0]);
    let mut net = with_streams(|_| {});
    assert_eq!(features(&mut net), [0x30, 1]);
    net.done(A, LE_SET_HOST_FEATURE, &[32, 0]);
    assert_eq!(features(&mut net), [0x30, 0]);
    assert_eq!(net.result(A, LE_SET_HOST_FEATURE, &[40, 1]), [error::UNSUPPORTED_PARAMETER]);
}

#[test]
fn a_group_set_by_the_test_command_has_the_values_it_says() {
    let mut net = with_streams(|_| {});
    let connection = net.le_connect();
    // 7.5 ms, flush timeouts 3 and 1, ISO interval 6, one stream: 5
    // sub-events, 60 bytes down, 1M, burst 1
    let head = [2, 0x4C, 0x1D, 0, 0x4C, 0x1D, 0, 3, 1, 6, 0, 0, 0, 0, 1];
    let stream = [9, 5, 60, 0, 0, 0, 60, 0, 0, 0, 1, 1, 1, 0];
    let set = net.done(A, LE_SET_CIG_PARAMETERS_TEST, &[&head[..], &stream].concat());
    let handle = u16_at(&set, 2);
    net.start(A, LE_CREATE_CIS, &[&[1][..], &handles(&[handle, connection.0])].concat());
    let request = net.le_event(B, CIS_REQUEST);
    assert_eq!(request[4..], [2, 9]);
    net.start(B, LE_ACCEPT_CIS_REQUEST, &request[2..4]);
    let up = net.le_event(A, CIS_ESTABLISHED);
    assert_eq!(up[15..], [1, 1, 5, 1, 0, 3, 1, 60, 0, 0, 0, 6, 0]);
    // 3.75 ms and two intervals more
    assert_eq!(up[9..12], [0x3E, 0x49, 0]);
}

#[test]
fn a_host_can_refuse_a_stream_or_say_nothing() {
    let mut net = with_streams(|_| {});
    let streams = ask(&mut net, &[(100, 0)]);
    let request = net.le_event(B, CIS_REQUEST);
    net.done(B, LE_REJECT_CIS_REQUEST, &[&request[2..4], &[0x0D]].concat());
    let failed = net.le_event(A, CIS_ESTABLISHED);
    assert_eq!((failed[0], u16_at(&failed, 1)), (0x0D, streams.a[0]));
    // Again, with the same handle; now nobody answers
    let again = [&[1][..], &handles(&[streams.a[0], streams.connection.0])].concat();
    net.start(A, LE_CREATE_CIS, &again);
    let request = net.le_event(B, CIS_REQUEST);
    assert_eq!(net.status(A, LE_CREATE_CIS, &again), error::COMMAND_DISALLOWED);
    net.wait(Time::from_secs(30));
    assert_eq!(net.le_event(A, CIS_ESTABLISHED)[0], error::CONNECTION_ACCEPT_TIMEOUT);
    assert_eq!(net.status(B, LE_ACCEPT_CIS_REQUEST, &request[2..4]), error::UNKNOWN_CONNECTION);
}

#[test]
fn a_host_without_streams_is_not_asked() {
    let mut net = with_streams(|_| {});
    net.done(B, LE_SET_HOST_FEATURE, &[32, 0]);
    ask(&mut net, &[(100, 0)]);
    net.silent(B);
    assert_eq!(net.le_event(A, CIS_ESTABLISHED)[0], error::UNSUPPORTED_REMOTE_FEATURE);
}

#[test]
fn commands_at_the_wrong_time_are_refused() {
    let mut net = with_streams(|_| {});
    let streams = one(&mut net);
    let (a, connection) = (streams.a[0], streams.connection.0);
    let create = |h: u16, c: u16| [&[1][..], &handles(&[h, c])].concat();
    assert_eq!(net.status(A, LE_CREATE_CIS, &create(a, connection)), error::CONNECTION_ALREADY_EXISTS);
    assert_eq!(net.status(A, LE_CREATE_CIS, &create(0x55, connection)), error::UNKNOWN_CONNECTION);
    assert_eq!(net.result(A, LE_SET_CIG_PARAMETERS, &group(&[(100, 0)]))[0], error::COMMAND_DISALLOWED);
    assert_eq!(net.result(A, LE_REMOVE_CIG, &[1]), [error::COMMAND_DISALLOWED, 1]);
    assert_eq!(net.result(A, LE_REMOVE_CIG, &[7]), [error::UNKNOWN_CONNECTION, 7]);
    // Twice, and in a direction the stream does not have
    for direction in [0, 1] {
        assert_eq!(net.result(A, LE_SETUP_ISO_DATA_PATH, &path(a, direction))[0], error::COMMAND_DISALLOWED);
    }
    net.done(A, LE_REMOVE_ISO_DATA_PATH, &[&handles(&[a])[..], &[1]].concat());
    // Latency below 5 ms
    let mut wrong = group(&[(100, 0)]);
    (wrong[0], wrong[10]) = (2, 4);
    assert_eq!(net.result(A, LE_SET_CIG_PARAMETERS, &wrong), [error::INVALID_PARAMETERS]);
}

#[test]
fn sdus_arrive_one_in_each_interval() {
    let mut net = with_streams(|_| {});
    let streams = one(&mut net);
    let (a, b) = (streams.a[0], streams.b[0]);
    for n in 0..3 {
        net.sdu(a, n, &[n as u8; 100]);
    }
    net.silent(B);
    // The first interval begins 2 ms after the first SDU
    net.wait(ms(2));
    let (handle, start, number, data) = net.sdu_heard(B);
    assert_eq!((handle, number, data), (b, 0, vec![0; 100]));
    net.completed(a, 1);
    net.wait(ms(9));
    net.silent(B);
    net.silent(A);
    net.wait(ms(1));
    let (_, stamp, number, _) = net.sdu_heard(B);
    assert_eq!((stamp, number), (start + 10_000, 1));
    net.completed(a, 1);
    // Sequence number, time, and no offset
    let sync = net.done(A, LE_READ_ISO_TX_SYNC, &handles(&[a]));
    assert_eq!(sync, [&handles(&[a, 1])[..], &stamp.to_le_bytes(), &[0; 3]].concat());
    assert_eq!(net.done(A, LE_READ_ISO_LINK_QUALITY, &handles(&[a])).len(), 30);
    net.wait(ms(10));
    assert_eq!(net.sdu_heard(B).1, start + 20_000);
    assert_eq!(net.link.controllers()[A].counters().iso_late, 0);
}

/// Two streams of a group share their intervals
#[test]
fn both_ears_get_the_same_time_stamps() {
    let mut net = with_streams(|_| {});
    let mut streams = ask(&mut net, &[(100, 0), (100, 0)]);
    accept(&mut net, &mut streams, &[1, 2]);
    net.le_event(A, CIS_ESTABLISHED);
    net.le_event(A, CIS_ESTABLISHED);
    for i in 0..2 {
        net.done(A, LE_SETUP_ISO_DATA_PATH, &path(streams.a[i], 0));
        net.done(B, LE_SETUP_ISO_DATA_PATH, &path(streams.b[i], 1));
    }
    net.sdu(streams.a[0], 0, &[1; 100]);
    net.pass(1);
    net.sdu(streams.a[1], 0, &[2; 100]);
    net.pass(1);
    let (left, right) = (net.sdu_heard(B), net.sdu_heard(B));
    assert_eq!((left.1, left.3[0], right.1, right.3[0]), (right.1, 1, left.1, 2));
}

#[test]
fn an_sdu_in_pieces_is_put_together() {
    let mut net = with_streams(|_| {});
    let a = one(&mut net).a[0];
    let first = [&handles(&[7, 100])[..], &[1; 40]].concat();
    net.iso(A, a, 0, &first);
    net.iso(A, a, 1, &[2; 40]);
    net.iso(A, a, 3, &[3; 20]);
    net.wait(ms(2));
    let (.., number, data) = net.sdu_heard(B);
    assert_eq!((number, data), (7, [vec![1; 40], vec![2; 40], vec![3; 20]].concat()));
    // Each piece took a buffer
    net.completed(a, 3);
}

#[test]
fn more_than_the_buffers_hold_is_refused() {
    let mut net = with_streams(|_| {});
    let a = one(&mut net).a[0];
    for n in 0..7 {
        net.sdu(a, n, &[0; 100]);
    }
    // Link type ISO
    assert_eq!(net.event(A, event::DATA_BUFFER_OVERFLOW), [2]);
    net.sdu(a, 7, &[0; 248]);
    assert_eq!(net.event(A, event::DATA_BUFFER_OVERFLOW), [2]);
    // Neither an SDU of another length than told, nor one that is too long
    net.wait(ms(200));
    for _ in 0..6 {
        net.completed(a, 1);
    }
    net.iso(A, a, 2, &[0, 0, 100, 0, 1, 2, 3]);
    net.sdu(a, 9, &[0; 101]);
    net.completed(a, 1);
    net.completed(a, 1);
    let counters = net.link.controllers()[A].counters();
    assert_eq!((counters.iso_from_host, counters.iso_dropped, counters.iso_completed), (10, 4, 8));
}

#[test]
fn a_late_sdu_is_told() {
    let mut net = with_streams(|_| {});
    let a = one(&mut net).a[0];
    net.sdu(a, 0, &[0; 100]);
    // Its interval begins at 2 ms, the next at 12 ms
    net.pass(13);
    net.sdu(a, 1, &[0; 100]);
    assert_eq!(net.late(), []);
    net.pass(14);
    net.sdu(a, 2, &[0; 100]);
    // 5 ms, less the 1 ms that the clock was behind when the last one went
    assert_eq!(net.late(), [(2, ms(4))]);
    // Far behind: into an interval that is not over for long
    net.pass(200);
    net.sdu(a, 3, &[0; 100]);
    assert_eq!(net.late().len(), 2);
    net.sdu_heard(B);
    let second = {
        net.sdu_heard(B);
        net.sdu_heard(B).1
    };
    net.wait(ms(1));
    assert!(net.sdu_heard(B).1 > second + 100_000);
}

/// A caller that looks at the clock 30 ms late, as on a machine under load
#[test]
fn a_host_is_not_late_when_the_clock_was() {
    let mut net = with_streams(|_| {});
    let a = one(&mut net).a[0];
    net.sdu(a, 0, &[0; 100]);
    net.sdu(a, 1, &[0; 100]);
    net.wait(ms(40));
    // It could not send before the buffers came back
    net.sdu(a, 2, &[0; 100]);
    assert_eq!(net.late(), []);
}

/// A host that keeps six SDUs in the queue and sends one for each that is
/// completed, all the time
fn refill(net: &mut Net, handle: u16, next: &mut u16, millis: u64) {
    let sent = |net: &Net| net.link.controllers()[A].counters().iso_completed;
    for _ in 0..millis {
        net.wait(ms(1));
        while u64::from(*next) < sent(net) + 6 {
            net.sdu(handle, *next, &[0; 100]);
            *next += 1;
        }
    }
}

/// The queue ran empty, but only as the clock was not looked at. Until the
/// host has caught up, over several rounds of the queue, it is not late
#[test]
fn a_host_catches_up_after_the_clock_stood_still() {
    let mut net = with_streams(|_| {});
    let a = one(&mut net).a[0];
    let mut next = 0;
    refill(&mut net, a, &mut next, 50);
    net.wait(ms(127));
    refill(&mut net, a, &mut next, 300);
    assert_eq!(net.late(), []);
    // The host itself does nothing for as long
    net.pass(127);
    refill(&mut net, a, &mut next, 300);
    // Its six SDUs lasted for about half of that
    assert!(net.late().first().is_some_and(|(_, by)| *by > ms(50)), "{:?}", net.late());
}

/// The caller did not run for a while, and nothing was due then: it has to
/// tell. Only that time is excused
#[test]
fn time_the_caller_did_not_run_is_not_the_hosts() {
    for (stood_still, late) in [(None, 28), (Some((0, 50)), 0), (Some((12, 22)), 18)] {
        let mut net = with_streams(|_| {});
        assert!(!net.link.carries_streams());
        let a = one(&mut net).a[0];
        let began = net.link.now();
        net.sdu(a, 0, &[0; 100]);
        assert!(net.link.carries_streams());
        // The second interval begins at 12 ms
        net.pass(40);
        if let Some((from, to)) = stood_still {
            net.link.stood_still(began + ms(from), began + ms(to));
        }
        net.sdu(a, 1, &[0; 100]);
        let expected: Vec<_> = (late > 0).then_some((1, ms(late))).into_iter().collect();
        assert_eq!(net.late(), expected);
    }
}

#[test]
fn a_stream_ends_and_what_waits_still_arrives() {
    for by_central in [true, false] {
        let mut net = with_streams(|_| {});
        let streams = one(&mut net);
        let (a, b) = (streams.a[0], streams.b[0]);
        net.sdu(a, 0, &[0; 100]);
        net.sdu(a, 1, &[0; 100]);
        let (who, handle) = if by_central { (A, a) } else { (B, b) };
        net.start(who, DISCONNECT, &[&handles(&[handle])[..], &[0x13]].concat());
        net.sdu_heard(B);
        net.sdu_heard(B);
        net.completed(a, 1);
        net.completed(a, 1);
        let reasons = if by_central { (0x16, 0x13) } else { (0x13, 0x16) };
        net.disconnected(A, a, reasons.0);
        net.disconnected(B, b, reasons.1);
        // The central can bring it up again, or remove the group
        net.start(A, LE_CREATE_CIS, &[&[1][..], &handles(&[a, streams.connection.0])].concat());
        let request = net.le_event(B, CIS_REQUEST);
        net.start(A, DISCONNECT, &[&handles(&[a])[..], &[0x13]].concat());
        assert_eq!(net.le_event(A, CIS_ESTABLISHED)[0], error::CANCELLED_BY_HOST);
        assert_eq!(net.status(B, LE_ACCEPT_CIS_REQUEST, &request[2..4]), error::UNKNOWN_CONNECTION);
        assert_eq!(net.done(A, LE_REMOVE_CIG, &[1]), [1]);
        assert!(net.link.controllers().iter().all(|c| c.le_streams().next().is_none()));
    }
}

/// Every stream has its end before that of the connection
#[test]
fn streams_end_with_their_connection() {
    for by_host in [true, false] {
        let mut net = with_streams(|_| {});
        if !by_host {
            net.once(A, Fault::LeConnectionLost { after: ms(500), reason: error::CONNECTION_TIMEOUT });
        }
        let streams = one(&mut net);
        net.sdu(streams.a[0], 0, &[0; 100]);
        if by_host {
            net.start(B, DISCONNECT, &[&handles(&[streams.connection.1])[..], &[0x15]].concat());
        } else {
            net.wait(ms(500));
        }
        net.sdu_heard(B);
        net.completed(streams.a[0], 1);
        let (a, b) = if by_host { (0x15, 0x16) } else { (8, 8) };
        net.disconnected(A, streams.a[0], a);
        net.disconnected(A, streams.connection.0, a);
        net.disconnected(B, streams.b[0], b);
        net.disconnected(B, streams.connection.1, b);
        let gone = [&handles(&[streams.a[0]])[..], &[0x13]].concat();
        assert_eq!(net.status(A, DISCONNECT, &gone), error::UNKNOWN_CONNECTION);
        net.done(A, LE_REMOVE_CIG, &[1]);
    }
}

#[test]
fn one_stream_is_refused_and_the_other_told_late() {
    let mut net = with_streams(|_| {});
    net.once(A, Fault::LeStreamRefused { stream: 0, status: 0x1E });
    net.once(A, Fault::LeStreamToldLate { by: ms(500) });
    let mut streams = ask(&mut net, &[(100, 0), (100, 0)]);
    let refused = net.le_event(A, CIS_ESTABLISHED);
    assert_eq!((refused[0], u16_at(&refused, 1)), (0x1E, streams.a[0]));
    accept(&mut net, &mut streams, &[2]);
    net.wait(ms(499));
    net.silent(A);
    net.wait(ms(1));
    let up = net.le_event(A, CIS_ESTABLISHED);
    assert_eq!((up[0], u16_at(&up, 1)), (0, streams.a[1]));
}

#[test]
fn buffers_can_come_back_late_or_not_before_the_end() {
    let mut net = with_streams(|c| c.le.as_mut().unwrap().iso_completes_after = ms(35));
    let a = one(&mut net).a[0];
    net.sdu(a, 0, &[0; 100]);
    net.wait(ms(36));
    net.sdu_heard(B);
    net.silent(A);
    net.wait(ms(1));
    net.completed(a, 1);

    let mut net = with_streams(|_| {});
    net.once(A, Fault::LeStreamNeverCompletes { stream: 0 });
    let a = one(&mut net).a[0];
    net.sdu(a, 0, &[0; 100]);
    net.sdu(a, 1, &[0; 100]);
    net.wait(ms(1000));
    net.sdu_heard(B);
    net.sdu_heard(B);
    net.silent(A);
    net.start(A, DISCONNECT, &[&handles(&[a])[..], &[0x13]].concat());
    net.completed(a, 2);
    net.disconnected(A, a, error::LOCAL_HOST_TERMINATED);
}

/// 40 ms until a buffer is free: the flush timeout has to cover it
#[test]
fn the_flush_timeout_follows_the_completions() {
    let mut net = with_streams(|c| c.le.as_mut().unwrap().iso_completes_after = ms(40));
    let mut streams = ask(&mut net, &[(100, 0)]);
    accept(&mut net, &mut streams, &[1]);
    assert_eq!(net.le_event(A, CIS_ESTABLISHED)[20..22], [4, 1]);
}

#[test]
fn a_controller_that_hangs_misses_sdus() {
    let mut net = with_streams(|_| {});
    let streams = one(&mut net);
    net.link
        .install(ControllerId(B), bt_virtual_controller::Rule::once(Fault::Hang { lasts: ms(15), ends_links: false }));
    for n in 0..3 {
        net.sdu(streams.a[0], n, &[0; 100]);
    }
    net.wait(ms(30));
    assert_eq!(net.sdu_heard(B).2, 2);
    net.silent(B);
}
