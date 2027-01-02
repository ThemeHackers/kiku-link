//! Synchronous connections, SCO and eSCO, and what goes over them.

mod common;

use bt_virtual_controller::codes::{error, event, h4};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{ControllerId, Fault, Rule, Time, What};
use common::*;

/// 16-bit samples, which the controller makes CVSD of; and a codec's frames
const CVSD: u16 = 0x0060;
const TRANSPARENT: u16 = 0x0043;
/// EV3 and 2-EV3; EV3, EV4, EV5 and all of EDR; HV1 and HV3
const EV3_2EV3: u16 = 0x0388;
const ANY_ESCO: u16 = 0x0038;
const ONLY_SCO: u16 = 0x03C5;
/// Slots
const ESCO: Time = Time::from_micros(12 * 625);

const BUFFERS: u16 = 8;
const LENGTH: usize = 60;

fn voice() -> Net {
    Net::with(2, |c| c.sco = Some((LENGTH as u8, BUFFERS)))
}

/// 8000 bytes a second both ways, then latency, voice setting, effort and
/// packet types
fn wanted(latency: u16, voice: u16, effort: u8, types: u16) -> Vec<u8> {
    let rate = 8000u32.to_le_bytes();
    [&rate[..], &rate, &latency.to_le_bytes(), &voice.to_le_bytes(), &[effort], &types.to_le_bytes()].concat()
}

fn set_up(handle: u16, wanted: &[u8]) -> Vec<u8> {
    [&handle.to_le_bytes()[..], wanted].concat()
}

fn accept(from: usize, wanted: &[u8]) -> Vec<u8> {
    [&wire(from)[..], wanted].concat()
}

/// S4 or T2 of the Hands-Free Profile
fn hands_free(voice: u16) -> Vec<u8> {
    wanted(12, voice, 2, EV3_2EV3)
}

/// The outcome for one side: status, handle, and link type to air mode
#[track_caller]
fn complete(net: &mut Net, i: usize) -> (u8, u16, Vec<u8>) {
    let p = net.event(i, event::SYNCHRONOUS_CONNECTION_COMPLETE);
    assert_eq!((p.len(), &p[3..9]), (17, &wire(1 - i)[..]));
    (p[0], u16_at(&p, 1), p[9..].to_vec())
}

/// A sets up voice, B accepts: both handles
fn open(net: &mut Net, acl: u16, voice: u16) -> (u16, u16) {
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &hands_free(voice)));
    let request = net.event(B, event::CONNECTION_REQUEST);
    assert_eq!((&request[..6], request[9]), (&wire(A)[..], 2));
    net.start(B, ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &wanted(0xFFFF, voice, 0xFF, ANY_ESCO)));
    let ((0, a, _), (0, b, _)) = (complete(net, A), complete(net, B)) else { panic!("no voice") };
    (a, b)
}

fn sco(net: &mut Net, i: usize, handle: u16, data: &[u8]) {
    net.send(i, &[&[h4::SCO][..], &handle.to_le_bytes(), &[data.len() as u8], data].concat());
}

/// The next packet is voice, received without errors
#[track_caller]
fn heard(net: &mut Net, i: usize, handle: u16) -> Vec<u8> {
    let packet = net.packet(i);
    assert_eq!((packet[0], u16_at(&packet, 1), usize::from(packet[3])), (h4::SCO, handle, packet.len() - 4));
    packet[4..].to_vec()
}

#[track_caller]
fn completed(net: &mut Net, i: usize, handle: u16) -> u16 {
    let p = net.event(i, event::NUMBER_OF_COMPLETED_PACKETS);
    assert_eq!((p[0], u16_at(&p, 1)), (1, handle));
    u16_at(&p, 3)
}

#[test]
fn an_adapter_without_voice_says_so() {
    let mut net = Net::new();
    let bit = |mask: &[u8], octet: usize, bit: u8| mask[octet] >> bit & 1;
    // Setup, Accept, Reject; flow control; the enhanced two
    const COMMANDS: [(usize, u8); 7] = [(16, 3), (16, 4), (16, 5), (10, 3), (10, 4), (29, 3), (29, 4)];
    // SCO, HV3, CVSD, transparent, EV3, 2-EV3
    const FEATURES: [(usize, u8); 6] = [(1, 3), (1, 5), (2, 0), (2, 3), (3, 7), (5, 5)];
    let told = |net: &mut Net, all: u8| {
        let commands = net.done(A, READ_LOCAL_SUPPORTED_COMMANDS, &[]);
        assert!(COMMANDS.iter().all(|&(o, b)| bit(&commands, o, b) == all));
        let features = net.done(A, READ_LOCAL_SUPPORTED_FEATURES, &[]);
        assert!(FEATURES.iter().all(|&(o, b)| bit(&features, o, b) == all));
        let buffers = net.done(A, READ_BUFFER_SIZE, &[]);
        (buffers[2], u16_at(&buffers, 5))
    };
    assert_eq!(told(&mut net, 0), (0, 0));
    assert_eq!(told(&mut voice(), 1), (60, 8));
    assert_eq!(net.result(A, WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE, &[1]), [error::UNKNOWN_COMMAND]);
    assert!(net.link.from_host(ControllerId(A), &[h4::SCO, 1, 0, 0]).is_err());
}

#[test]
fn an_esco_connection_comes_up_with_what_both_want() {
    let mut net = voice();
    net.done(A, WRITE_CLASS_OF_DEVICE, &[1, 2, 3]);
    let (acl, _) = net.connect(A, B);
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &hands_free(TRANSPARENT)));
    assert_eq!(net.event(B, event::CONNECTION_REQUEST), [&wire(A)[..], &[1, 2, 3, 2]].concat());
    net.silent(A);
    net.start(B, ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &wanted(0xFFFF, TRANSPARENT, 1, ANY_ESCO)));
    // eSCO, 12 slots, a window of 2: B wants one retransmission. 60 bytes
    for i in [A, B] {
        let (status, handle, link) = complete(&mut net, i);
        assert_eq!((status, &link[..]), (0, &[2, 12, 2, 60, 0, 60, 0, 3][..]));
        let state = net.link.controllers()[i].sync_links().next().unwrap();
        assert_eq!((state.handle, state.peer, state.interval, state.extended), (handle, address(1 - i), 12, true));
        assert_ne!(handle, acl);
    }
    assert!(net.notes.iter().any(|n| matches!(n, What::SyncUp { extended: true, air_mode: 3, .. })));
    // One to a peer
    let again = set_up(acl, &hands_free(TRANSPARENT));
    assert_eq!(net.status(A, SETUP_SYNCHRONOUS_CONNECTION, &again), error::SYNCHRONOUS_LIMIT_EXCEEDED);
}

#[test]
fn plain_sco_tells_no_parameters() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    let wanted = wanted(0xFFFF, CVSD, 0xFF, ONLY_SCO);
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &wanted));
    assert_eq!(net.event(B, event::CONNECTION_REQUEST)[9], 0);
    net.start(B, ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &wanted));
    let (status, a, link) = complete(&mut net, A);
    assert_eq!((status, &link[..]), (0, &[0, 0, 0, 0, 0, 0, 0, 2][..]));
    let (_, b, _) = complete(&mut net, B);
    // HV3: 30 bytes of CVSD, 60 of samples, every 3.75 ms
    sco(&mut net, A, a, &[7; 60]);
    net.wait(Time::from_micros(3749));
    net.silent(B);
    net.wait(Time::from_micros(1));
    assert_eq!(heard(&mut net, B, b), [7; 60]);
}

#[test]
fn what_cannot_be_is_refused() {
    let mut net = voice();
    let good = hands_free(CVSD);
    assert_eq!(net.status(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(9, &good)), error::UNKNOWN_CONNECTION);
    let (acl, _) = net.connect(A, B);
    // No packet type; µ-law, which the features do not have
    for wrong in [wanted(12, CVSD, 2, 0x03C0), wanted(12, CVSD | 1, 2, EV3_2EV3)] {
        let status = net.status(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &wrong));
        assert_eq!(status, error::UNSUPPORTED_PARAMETER);
    }
    assert_eq!(net.status(B, ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &good)), error::UNKNOWN_CONNECTION);

    // B's host has no room; wants another coding; wants what does not fit
    let reject = [&wire(A)[..], &[error::REJECTED_LIMITED_RESOURCES]].concat();
    let answers = [
        (REJECT_SYNCHRONOUS_CONNECTION_REQUEST, reject, error::REJECTED_LIMITED_RESOURCES),
        (ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, accept(A, &hands_free(TRANSPARENT)), error::SCO_AIR_MODE_REJECTED),
        (ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, accept(A, &wanted(12, CVSD, 2, 0x03C0)), error::SCO_INTERVAL_REJECTED),
    ];
    for (answer, params, reason) in answers {
        net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &good));
        net.event(B, event::CONNECTION_REQUEST);
        net.start(B, answer, &params);
        for i in [A, B] {
            let (status, handle, _) = complete(&mut net, i);
            assert_eq!((status, handle), (reason, 0));
        }
    }
    // Nobody answers
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &good));
    assert_eq!(net.status(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &good)), error::COMMAND_DISALLOWED);
    net.event(B, event::CONNECTION_REQUEST);
    net.wait(ms(5060));
    for i in [A, B] {
        assert_eq!(complete(&mut net, i).0, error::CONNECTION_ACCEPT_TIMEOUT);
    }
    open(&mut net, acl, CVSD);
}

#[test]
fn a_peer_without_voice_refuses_by_itself() {
    let mut net = Net::with(2, |c| c.sco = (c.address == address(A)).then_some((60, 8)));
    let (acl, _) = net.connect(A, B);
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &hands_free(CVSD)));
    assert_eq!(complete(&mut net, A).0, error::UNSUPPORTED_REMOTE_FEATURE);
    net.silent(B);
}

#[test]
fn both_hosts_ask_and_the_centrals_request_counts() {
    let mut net = voice();
    let (a, b) = net.connect(A, B);
    // B stayed the peripheral. Held up on the way, the two requests cross
    let hang = Fault::Hang { lasts: ms(10), ends_links: false };
    net.once(B, hang);
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(a, &hands_free(CVSD)));
    net.start(B, SETUP_SYNCHRONOUS_CONNECTION, &set_up(b, &hands_free(CVSD)));
    net.wait(ms(10));
    net.event(B, event::CONNECTION_REQUEST);
    assert_eq!(complete(&mut net, B).0, error::LMP_COLLISION);
    net.start(B, ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &hands_free(CVSD)));
    assert_eq!((complete(&mut net, A).0, complete(&mut net, B).0), (0, 0));
}

#[test]
fn data_goes_at_the_pace_of_the_air() {
    for (voice_setting, packets) in [(CVSD, 2), (TRANSPARENT, 1)] {
        let mut net = voice();
        for i in [A, B] {
            net.done(i, WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE, &[1]);
        }
        let (acl, _) = net.connect(A, B);
        let (a, b) = open(&mut net, acl, voice_setting);
        for n in 0..4 {
            sco(&mut net, A, a, &[n; LENGTH]);
        }
        let mut next = 0;
        for _ in 0..4 / packets {
            net.wait(ESCO - Time::from_micros(1));
            net.silent(A);
            net.silent(B);
            net.wait(Time::from_micros(1));
            for _ in 0..packets {
                assert_eq!(heard(&mut net, B, b), [next; LENGTH]);
                next += 1;
            }
            assert_eq!(completed(&mut net, A, a), packets);
        }
        // The other way at the same time, and nothing without data
        sco(&mut net, B, b, &[9; LENGTH]);
        net.wait(ESCO);
        assert_eq!(heard(&mut net, A, a), [9; LENGTH]);
        assert_eq!(completed(&mut net, B, b), 1);
        net.wait(ms(100));
        net.silent(A);
        net.silent(B);
        // Slots that passed without data are gone: no burst afterwards
        for n in 0..4 {
            sco(&mut net, A, a, &[n; LENGTH]);
        }
        net.wait(ESCO);
        assert_eq!(completed(&mut net, A, a), packets);
    }
}

#[test]
fn packets_of_another_size_fill_the_slots_by_their_bytes() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    let (a, b) = open(&mut net, acl, TRANSPARENT);
    // As over USB: 24 bytes, so 2, 3, 2, 3 in 60 bytes each
    for n in 0..10 {
        sco(&mut net, A, a, &[n; 24]);
    }
    let mut counts = Vec::new();
    for _ in 0..4 {
        let before = net.link.controllers()[B].counters().sco_to_host;
        net.wait(ESCO);
        counts.push(net.link.controllers()[B].counters().sco_to_host - before);
    }
    assert_eq!(counts, [2, 3, 2, 3]);
    for n in 0..10 {
        assert_eq!(heard(&mut net, B, b), [n; 24]);
    }
}

#[test]
fn the_buffers_are_counted_only_for_a_host_that_asked() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    let (a, b) = open(&mut net, acl, TRANSPARENT);
    // Not asked: the oldest makes room, and the host hears nothing
    for n in 0..BUFFERS + 2 {
        sco(&mut net, A, a, &[n as u8; LENGTH]);
    }
    net.silent(A);
    net.wait(ESCO);
    assert_eq!(heard(&mut net, B, b)[0], 2);
    net.silent(A);
    net.wait(ESCO * 10);
    for n in 3..BUFFERS + 2 {
        assert_eq!(heard(&mut net, B, b)[0], n as u8);
    }
    let counters = net.link.controllers()[A].counters();
    assert_eq!((counters.sco_from_host, counters.sco_dropped, counters.sco_completed), (10, 2, 0));

    net.done(A, WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE, &[1]);
    assert_eq!(net.done(A, READ_SYNCHRONOUS_FLOW_CONTROL_ENABLE, &[]), [1]);
    for n in 0..BUFFERS + 1 {
        sco(&mut net, A, a, &[n as u8; LENGTH]);
    }
    assert_eq!(net.event(A, event::DATA_BUFFER_OVERFLOW), [0], "the new one is lost, and it is told");
    assert_eq!(net.link.controllers()[A].counters().host_mistakes, 1);
    net.wait(ESCO);
    assert_eq!(heard(&mut net, B, b)[0], 0);
}

#[test]
fn a_caller_that_stood_still_gets_no_burst() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    let (a, _) = open(&mut net, acl, TRANSPARENT);
    for n in 0..BUFFERS {
        sco(&mut net, A, a, &[n as u8; LENGTH]);
    }
    // 40 ms late: all that was due. 200 ms late: what was due first, and on
    // from there
    net.wait(ESCO * 5);
    assert_eq!(net.link.controllers()[B].counters().sco_to_host, 5);
    net.wait(ms(200));
    assert_eq!(net.link.controllers()[B].counters().sco_to_host, 7);
    net.wait(ESCO);
    assert_eq!(net.link.controllers()[B].counters().sco_to_host, 8);
}

#[test]
fn either_side_ends_it_and_it_ends_with_the_connection() {
    let mut net = voice();
    let (acl, other) = net.connect(A, B);
    for (i, reasons) in [(A, [0x16, 0x13]), (B, [0x13, 0x16])] {
        let (a, b) = open(&mut net, acl, CVSD);
        let own = [a, b][i];
        net.start(i, DISCONNECT, &[&own.to_le_bytes()[..], &[0x13]].concat());
        for (side, handle) in [(A, a), (B, b)] {
            let gone = net.event(side, event::DISCONNECTION_COMPLETE);
            assert_eq!((gone[0], u16_at(&gone, 1), gone[3]), (0, handle, reasons[side]));
        }
        // Still on its way when the host heard of it
        sco(&mut net, i, own, &[0; 60]);
        net.wait(ms(100));
        net.silent(A);
        net.silent(B);
    }
    let (a, b) = open(&mut net, acl, CVSD);
    net.start(A, DISCONNECT, &[&acl.to_le_bytes()[..], &[0x13]].concat());
    for (side, handles) in [(A, [a, acl]), (B, [b, other])] {
        for handle in handles {
            assert_eq!(u16_at(&net.event(side, event::DISCONNECTION_COMPLETE), 1), handle);
        }
    }
    net.wait(ms(10_000));
    net.silent(A);
    net.silent(B);
}

#[test]
fn a_reset_ends_it_for_the_peer() {
    let mut net = voice();
    let (acl, other) = net.connect(A, B);
    let (_, b) = open(&mut net, acl, CVSD);
    net.done(A, RESET, &[]);
    net.silent(A);
    for handle in [b, other] {
        assert_eq!(u16_at(&net.event(B, event::DISCONNECTION_COMPLETE), 1), handle);
    }
    assert_eq!(net.link.controllers()[A].sync_links().count(), 0);
}

#[test]
fn an_esco_connection_changes_and_both_hear_of_it() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    let (a, b) = open(&mut net, acl, TRANSPARENT);
    // EV3 only: every 3.75 ms
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(a, &wanted(8, TRANSPARENT, 2, 0x03C8)));
    for (i, handle) in [(B, b), (A, a)] {
        let changed = net.event(i, event::SYNCHRONOUS_CONNECTION_CHANGED);
        assert_eq!((u16_at(&changed, 1), &changed[3..]), (handle, &[6, 4, 30, 0, 30, 0][..]));
    }
    // Its data stays
    let status = net.status(A, SETUP_SYNCHRONOUS_CONNECTION, &set_up(a, &hands_free(CVSD)));
    assert_eq!(status, error::UNSUPPORTED_PARAMETER);
}

/// The parameters of the enhanced commands behind the handle or address
fn enhanced(on_air: u8, of_host: u8, data_path: u8) -> Vec<u8> {
    let rate = 8000u32.to_le_bytes();
    let host_rate = if of_host == 4 { 32000u32 } else { 8000 }.to_le_bytes();
    let coding = |id: u8| [id, 0, 0, 0, 0];
    let mut p = [rate, rate].concat();
    p.extend([coding(on_air), coding(on_air)].concat());
    p.extend([60, 0, 60, 0]);
    p.extend([host_rate, host_rate].concat());
    p.extend([coding(of_host), coding(of_host)].concat());
    p.extend([16, 0, 16, 0]);
    // Two's complement, no padding; over HCI
    p.extend([2, 2, 0, 0, data_path, data_path, 0, 0]);
    p.extend([12, 0]);
    p.extend(EV3_2EV3.to_le_bytes());
    p.push(2);
    p
}

#[test]
fn the_enhanced_commands_do_the_same() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    // mSBC in the controller; samples over PCM
    for wrong in [enhanced(5, 4, 0), enhanced(2, 4, 1)] {
        assert_eq!(wrong.len(), 57);
        let status = net.status(A, ENHANCED_SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &wrong));
        assert_eq!(status, error::UNSUPPORTED_PARAMETER);
    }
    net.start(A, ENHANCED_SETUP_SYNCHRONOUS_CONNECTION, &set_up(acl, &enhanced(2, 4, 0)));
    net.event(B, event::CONNECTION_REQUEST);
    net.start(B, ENHANCED_ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &enhanced(2, 4, 0)));
    let (status, a, link) = complete(&mut net, A);
    assert_eq!((status, &link[..]), (0, &[2, 12, 4, 60, 0, 60, 0, 2][..]));
    let (_, b, _) = complete(&mut net, B);
    // 120 bytes of samples in the slots
    sco(&mut net, A, a, &[1; 60]);
    sco(&mut net, A, a, &[2; 60]);
    net.wait(ESCO);
    assert_eq!((heard(&mut net, B, b)[0], heard(&mut net, B, b)[0]), (1, 2));
}

/// What the emulator's cases need of the general rules
#[test]
fn rules_refuse_and_delay_it() {
    let mut net = voice();
    let (acl, _) = net.connect(A, B);
    let request = set_up(acl, &hands_free(CVSD));
    net.once(A, Fault::Refused { opcode: SETUP_SYNCHRONOUS_CONNECTION, status: error::REJECTED_LIMITED_RESOURCES });
    assert_eq!(net.status(A, SETUP_SYNCHRONOUS_CONNECTION, &request), error::REJECTED_LIMITED_RESOURCES);
    net.silent(B);

    // The command slot is taken meanwhile: other commands wait in the host
    net.install(A, Rule::always(Fault::LateAnswer { opcode: WRITE_LINK_POLICY, by: ms(50) }));
    net.command(A, WRITE_LINK_POLICY, &[&acl.to_le_bytes()[..], &[1, 0]].concat());
    net.wait(ms(49));
    net.silent(A);
    net.wait(ms(1));
    net.event(A, event::COMMAND_COMPLETE);

    net.once(A, Fault::LateEvent { event: event::SYNCHRONOUS_CONNECTION_COMPLETE, by: ms(30) });
    net.start(A, SETUP_SYNCHRONOUS_CONNECTION, &request);
    net.event(B, event::CONNECTION_REQUEST);
    net.start(B, ACCEPT_SYNCHRONOUS_CONNECTION_REQUEST, &accept(A, &hands_free(CVSD)));
    assert_eq!(complete(&mut net, B).0, 0);
    net.silent(A);
    net.wait(ms(30));
    assert_eq!(complete(&mut net, A).0, 0);
}
