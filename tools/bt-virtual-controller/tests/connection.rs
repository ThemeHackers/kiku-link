//! Finding, connecting, talking, disconnecting.

mod common;

use bt_virtual_controller::codes::{error, event};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{ControllerId, Mode, Role};
use common::*;

const GIAC: [u8; 3] = [0x33, 0x8B, 0x9E];

fn inquiry(length: u8, limit: u8) -> Vec<u8> {
    [&GIAC[..], &[length, limit]].concat()
}

#[test]
fn an_inquiry_finds_who_wants_to_be_found() {
    let mut net = Net::with(3, |_| {});
    let mut response = vec![0; 241];
    response[1..5].copy_from_slice(&[3, 9, b'H', b'i']);
    net.done(B, WRITE_EXTENDED_INQUIRY_RESPONSE, &response);
    net.done(B, WRITE_CLASS_OF_DEVICE, &[0x04, 0x04, 0x24]);
    // The third only answers pages
    net.done(2, WRITE_SCAN_ENABLE, &[2]);

    for (mode, code) in
        [(0, event::INQUIRY_RESULT), (1, event::INQUIRY_RESULT_WITH_RSSI), (2, event::EXTENDED_INQUIRY_RESULT)]
    {
        net.done(A, WRITE_INQUIRY_MODE, &[mode]);
        net.start(A, INQUIRY, &inquiry(1, 0));
        assert_eq!(net.status(A, INQUIRY, &inquiry(1, 0)), error::COMMAND_DISALLOWED);
        net.wait(ms(1279));
        let result = net.event(A, code);
        assert_eq!(result[1..7], wire(B));
        let class = if mode == 0 { 10 } else { 9 };
        assert_eq!(result[class..class + 3], [0x04, 0x04, 0x24]);
        if mode == 2 {
            assert_eq!((result.len(), &result[15..19]), (255, &[3, 9, b'H', b'i'][..]));
        }
        net.silent(A);
        net.wait(ms(1));
        net.event(A, event::INQUIRY_COMPLETE);
        net.silent(A);
    }
}

#[test]
fn an_inquiry_ends_at_its_limit_or_when_cancelled() {
    let mut net = Net::new();
    net.start(A, INQUIRY, &inquiry(8, 1));
    net.wait(ms(1000));
    net.event(A, event::INQUIRY_RESULT);
    net.event(A, event::INQUIRY_COMPLETE);

    net.start(A, INQUIRY, &inquiry(8, 0));
    net.done(A, INQUIRY_CANCEL, &[]);
    assert_eq!(net.result(A, INQUIRY_CANCEL, &[]), [error::COMMAND_DISALLOWED]);
    net.wait(ms(20_000));
    net.silent(A);
}

#[test]
fn a_name_is_read_without_a_connection() {
    let mut net = Net::new();
    let mut name = b"Virtual headphones".to_vec();
    name.resize(248, 0);
    net.done(B, WRITE_LOCAL_NAME, &name);
    let request = [&wire(B)[..], &[1, 0, 0, 0]].concat();
    net.start(A, REMOTE_NAME_REQUEST, &request);
    let complete = net.event(A, event::REMOTE_NAME_REQUEST_COMPLETE);
    assert_eq!((complete[0], &complete[7..]), (0, &name[..]));

    net.done(B, WRITE_SCAN_ENABLE, &[0]);
    net.start(A, REMOTE_NAME_REQUEST, &request);
    net.wait(ms(5120));
    assert_eq!(net.event(A, event::REMOTE_NAME_REQUEST_COMPLETE)[0], error::PAGE_TIMEOUT);
    net.start(A, REMOTE_NAME_REQUEST, &request);
    net.done(A, REMOTE_NAME_REQUEST_CANCEL, &wire(B));
    assert_eq!(net.event(A, event::REMOTE_NAME_REQUEST_COMPLETE)[0], error::UNKNOWN_CONNECTION);
}

#[test]
fn a_connection_is_made_and_ended() {
    let mut net = Net::new();
    net.done(A, WRITE_CLASS_OF_DEVICE, &[0x0C, 0x01, 0x2A]);
    net.page(A, B);
    assert_eq!(net.event(B, event::CONNECTION_REQUEST), [&wire(A)[..], &[0x0C, 0x01, 0x2A, 1]].concat());
    net.silent(A);
    net.start(B, ACCEPT_CONNECTION_REQUEST, &[&wire(A)[..], &[1]].concat());
    let (a, b) = (net.connected(A), net.connected(B));
    assert_eq!(net.done(A, ROLE_DISCOVERY, &a.to_le_bytes())[2], 0);
    assert_eq!(net.done(B, ROLE_DISCOVERY, &b.to_le_bytes())[2], 1);
    assert!(!net.state(A).unwrap().opened_by_peer && net.state(B).unwrap().opened_by_peer);
    assert_eq!(net.status(A, CREATE_CONNECTION, &create_connection(B)), error::CONNECTION_ALREADY_EXISTS);

    net.start(A, DISCONNECT, &[&a.to_le_bytes()[..], &[0x13]].concat());
    assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[3], error::LOCAL_HOST_TERMINATED);
    assert_eq!(net.event(B, event::DISCONNECTION_COMPLETE)[3], 0x13);
    assert_eq!((net.state(A), net.state(B)), (None, None));
    assert_eq!(net.status(A, DISCONNECT, &[&a.to_le_bytes()[..], &[0x13]].concat()), error::UNKNOWN_CONNECTION);
}

#[test]
fn the_paged_host_can_become_the_central() {
    let mut net = Net::new();
    net.page(A, B);
    net.event(B, event::CONNECTION_REQUEST);
    net.start(B, ACCEPT_CONNECTION_REQUEST, &[&wire(A)[..], &[0]].concat());
    assert_eq!(net.event(A, event::ROLE_CHANGE)[7], 1);
    assert_eq!(net.event(B, event::ROLE_CHANGE)[7], 0);
    net.connected(A);
    net.connected(B);
    assert_eq!(net.state(B).unwrap().role, Role::Central);
}

#[test]
fn a_page_without_an_answer_times_out() {
    let mut net = Net::new();
    net.done(B, WRITE_SCAN_ENABLE, &[1]);
    // 0x2000 slots
    net.page(A, B);
    net.wait(ms(5119));
    net.silent(A);
    net.wait(ms(1));
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::PAGE_TIMEOUT);

    net.done(A, WRITE_PAGE_TIMEOUT, &[0x40, 0x06]);
    net.page(A, B);
    net.wait(ms(1000));
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::PAGE_TIMEOUT);
    net.silent(B);
}

#[test]
fn a_connection_is_refused_or_not_answered() {
    let mut net = Net::new();
    net.page(A, B);
    net.event(B, event::CONNECTION_REQUEST);
    net.start(B, REJECT_CONNECTION_REQUEST, &[&wire(A)[..], &[0x0F]].concat());
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], 0x0F);
    assert_eq!(net.event(B, event::CONNECTION_COMPLETE)[0], 0x0F);

    // The accept timeout, 0x1FA0 slots, is not the page timeout
    net.page(A, B);
    net.event(B, event::CONNECTION_REQUEST);
    net.wait(ms(5060));
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::CONNECTION_ACCEPT_TIMEOUT);
    assert_eq!(net.event(B, event::CONNECTION_COMPLETE)[0], error::CONNECTION_ACCEPT_TIMEOUT);
}

#[test]
fn a_page_is_cancelled() {
    let mut net = Net::new();
    net.done(B, WRITE_SCAN_ENABLE, &[0]);
    net.page(A, B);
    assert_eq!(net.status(A, CREATE_CONNECTION, &create_connection(B)), error::COMMAND_DISALLOWED);
    net.done(A, CREATE_CONNECTION_CANCEL, &wire(B));
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::UNKNOWN_CONNECTION);
    assert_eq!(net.result(A, CREATE_CONNECTION_CANCEL, &wire(B))[0], error::UNKNOWN_CONNECTION);
    net.wait(ms(30_000));
    net.silent(A);
}

#[test]
fn when_both_page_one_page_gets_through() {
    let mut net = Net::new();
    net.done(A, WRITE_SCAN_ENABLE, &[0]);
    net.done(B, WRITE_SCAN_ENABLE, &[0]);
    // Nobody hears the first page; the second meets a host that pages, too
    net.page(A, B);
    net.done(A, WRITE_SCAN_ENABLE, &[2]);
    net.page(B, A);
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::CONNECTION_ALREADY_EXISTS);
    net.event(A, event::CONNECTION_REQUEST);
    net.start(A, ACCEPT_CONNECTION_REQUEST, &[&wire(B)[..], &[1]].concat());
    net.connected(A);
    net.connected(B);
}

#[test]
fn data_goes_both_ways_and_frees_its_buffers() {
    let mut net = Net::new();
    let (a, b) = net.connect(A, B);
    for (from, own, to, other) in [(A, a, B, b), (B, b, A, a)] {
        // A first packet that cannot be flushed, and the rest of the frame
        net.acl(from, own, 0, b"first");
        net.acl(from, own, 1, b"rest");
        assert_eq!(net.data(to), (other | 2 << 12, b"first".to_vec()));
        assert_eq!(net.data(to), (other | 1 << 12, b"rest".to_vec()));
        for _ in 0..2 {
            let completed = net.event(from, event::NUMBER_OF_COMPLETED_PACKETS);
            assert_eq!(completed, [&[1][..], &own.to_le_bytes(), &[1, 0]].concat());
        }
        net.silent(from);
    }
    let counters = net.link.controllers()[A].counters();
    assert_eq!((counters.acl_from_host, counters.acl_to_host, counters.acl_completed), (2, 2, 2));
}

#[test]
fn three_controllers_share_a_link() {
    let mut net = Net::with(3, |_| {});
    let (to_b, _) = net.connect(A, B);
    let (to_c, c) = net.connect(A, 2);
    assert_ne!(to_b, to_c);
    net.acl(A, to_c, 2, b"for the third");
    assert_eq!(net.data(2), (c | 2 << 12, b"for the third".to_vec()));
    net.silent(B);
}

#[test]
fn roles_are_switched_if_the_policy_lets_them() {
    let mut net = Net::new();
    let (a, b) = net.connect(A, B);
    net.start(A, SWITCH_ROLE, &[&wire(B)[..], &[1]].concat());
    assert_eq!(net.event(A, event::ROLE_CHANGE), [&[0][..], &wire(B), &[1]].concat());
    assert_eq!(net.event(B, event::ROLE_CHANGE), [&[0][..], &wire(A), &[0]].concat());
    assert_eq!(net.done(A, ROLE_DISCOVERY, &a.to_le_bytes())[2], 1);

    // The other side does not allow it
    net.done(B, WRITE_LINK_POLICY, &[&b.to_le_bytes()[..], &[4, 0]].concat());
    net.start(A, SWITCH_ROLE, &[&wire(B)[..], &[0]].concat());
    assert_eq!(net.event(A, event::ROLE_CHANGE)[0], error::ROLE_CHANGE_NOT_ALLOWED);
    net.silent(B);
    assert_eq!(net.state(A).unwrap().role, Role::Peripheral);
}

#[test]
fn a_link_sniffs_if_the_policy_lets_it() {
    let mut net = Net::new();
    let (a, b) = net.connect(A, B);
    let sniff = [&a.to_le_bytes()[..], &[0x20, 3, 0x90, 1, 4, 0, 1, 0]].concat();
    net.start(A, SNIFF_MODE, &sniff);
    assert_eq!(net.event(A, event::MODE_CHANGE), [&[0][..], &a.to_le_bytes(), &[2, 0x20, 3]].concat());
    assert_eq!(net.event(B, event::MODE_CHANGE), [&[0][..], &b.to_le_bytes(), &[2, 0x20, 3]].concat());
    assert_eq!(net.state(B).unwrap().mode, Mode::Sniff(800));
    net.start(B, EXIT_SNIFF_MODE, &b.to_le_bytes());
    assert_eq!((net.event(A, event::MODE_CHANGE)[3], net.event(B, event::MODE_CHANGE)[3]), (0, 0));

    net.done(B, WRITE_LINK_POLICY, &[&b.to_le_bytes()[..], &[1, 0]].concat());
    net.start(A, SNIFF_MODE, &sniff);
    assert_eq!(net.event(A, event::MODE_CHANGE)[0], error::LMP_PDU_NOT_ALLOWED);
    assert_eq!(net.state(A).unwrap().mode, Mode::Active);
}

#[test]
fn a_link_tells_about_itself_and_its_peer() {
    let mut net = Net::with(2, |c| (c.rssi, c.link_quality) = (-7, 201));
    let (a, b) = net.connect(A, B);
    let handle = a.to_le_bytes();
    assert_eq!(net.done(A, READ_RSSI, &handle), [&handle[..], &[-7i8 as u8]].concat());
    assert_eq!(net.done(A, READ_LINK_QUALITY, &handle)[2], 201);
    assert_eq!(net.result(A, READ_RSSI, &[9, 0])[0], error::UNKNOWN_CONNECTION);

    net.start(A, READ_REMOTE_SUPPORTED_FEATURES, &handle);
    let features = net.event(A, event::READ_REMOTE_SUPPORTED_FEATURES_COMPLETE);
    assert_eq!(features[3..], net.done(B, READ_LOCAL_SUPPORTED_FEATURES, &[]));
    net.start(A, READ_REMOTE_EXTENDED_FEATURES, &[&handle[..], &[1]].concat());
    // Page 1 of 2: the peer's host turned SSP on
    assert_eq!(net.event(A, event::READ_REMOTE_EXTENDED_FEATURES_COMPLETE)[3..6], [1, 2, 1]);
    net.start(A, READ_REMOTE_VERSION, &handle);
    assert_eq!(net.event(A, event::READ_REMOTE_VERSION_COMPLETE)[3], 12);
    net.start(A, READ_CLOCK_OFFSET, &handle);
    net.event(A, event::READ_CLOCK_OFFSET_COMPLETE);

    // Guaranteed, 20 kB/s, 7.5 ms: the values come back
    let qos = [0, 2, 0x20, 0x4E, 0, 0, 0x20, 0x4E, 0, 0, 0x4C, 0x1D, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF];
    net.start(A, QOS_SETUP, &[&handle[..], &qos].concat());
    assert_eq!(net.event(A, event::QOS_SETUP_COMPLETE), [&[0][..], &handle, &qos].concat());

    net.start(A, CHANGE_CONNECTION_PACKET_TYPE, &[&handle[..], &[0x18, 0xCC]].concat());
    assert_eq!(net.event(A, event::CONNECTION_PACKET_TYPE_CHANGED), [&[0][..], &handle, &[0x18, 0xCC]].concat());

    // The channels the host leaves to AFH
    let channels = [0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
    net.done(A, SET_AFH_HOST_CHANNEL_CLASSIFICATION, &channels);
    assert_eq!(net.done(A, READ_AFH_CHANNEL_MAP, &handle)[3..], channels);
    assert_eq!(net.done(A, READ_AFH_CHANNEL_ASSESSMENT_MODE, &[]), [1]);
    net.done(A, WRITE_AFH_CHANNEL_ASSESSMENT_MODE, &[0]);
    assert_eq!(net.done(A, READ_AFH_CHANNEL_ASSESSMENT_MODE, &[]), [0]);

    // The central sets the supervision timeout, the peer hears of it
    net.done(A, WRITE_LINK_SUPERVISION_TIMEOUT, &[&handle[..], &[0x40, 0x1F]].concat());
    let changed = net.event(B, event::LINK_SUPERVISION_TIMEOUT_CHANGED);
    assert_eq!(changed, [&b.to_le_bytes()[..], &[0x40, 0x1F]].concat());
    assert_eq!(net.done(B, READ_LINK_SUPERVISION_TIMEOUT, &b.to_le_bytes())[2..], [0x40, 0x1F]);
    let refused = net.result(B, WRITE_LINK_SUPERVISION_TIMEOUT, &[&b.to_le_bytes()[..], &[1, 0]].concat());
    assert_eq!(refused[0], error::COMMAND_DISALLOWED);
}

#[test]
fn a_host_that_is_gone_leaves_no_links() {
    let mut net = Net::new();
    net.connect(A, B);
    net.link.disconnect_host(ControllerId(B));
    net.wait(ms(0));
    assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[3], error::CONNECTION_TIMEOUT);
    // Nobody answers there now
    net.page(A, B);
    net.wait(ms(5120));
    assert_eq!(net.event(A, event::CONNECTION_COMPLETE)[0], error::PAGE_TIMEOUT);
}

#[test]
fn a_reset_ends_the_links() {
    let mut net = Net::new();
    net.connect(A, B);
    net.done(B, RESET, &[]);
    net.silent(B);
    assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[3], error::CONNECTION_TIMEOUT);
    assert_eq!(net.link.controllers()[B].scans(), (false, false));
}

#[test]
fn a_link_can_end_unnoticed_by_one_side() {
    let mut net = Net::new();
    let (_, stale) = net.connect(A, B);
    assert!(net.link.end_unnoticed_by(ControllerId(B), address(A)));
    net.wait(ms(0));
    assert_eq!(net.event(A, event::DISCONNECTION_COMPLETE)[3], error::REMOTE_USER_TERMINATED);
    net.silent(B);
    // What it sends is lost, and frees its buffer
    net.acl(B, stale, 0, b"hello");
    assert_eq!(u16_at(&net.event(B, event::NUMBER_OF_COMPLETED_PACKETS), 1), stale);
    net.silent(A);
    // A new connection has another handle
    let (_, new) = net.connect(A, B);
    assert_ne!(new, stale);
    assert!(!net.link.end_unnoticed_by(ControllerId(B), address(2)));
}
