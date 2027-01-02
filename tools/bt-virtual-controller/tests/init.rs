//! Bringing a controller up, as both stacks do it, and what it answers.

mod common;

use bt_virtual_controller::codes::{error, event};
use bt_virtual_controller::commands::*;
use bt_virtual_controller::{ControllerId, HostError, LeConfig};
use common::*;

/// Runs a sequence: every command has to succeed, and the state to be there
/// afterwards
fn bring_up(net: &mut Net, commands: &[(u16, Vec<u8>)]) {
    for (opcode, params) in commands {
        net.done(A, *opcode, params);
        net.silent(A);
    }
    assert_eq!(net.link.controllers()[A].counters().unknown_commands, 0);
}

fn name() -> Vec<u8> {
    let mut name = b"Test adapter".to_vec();
    name.resize(248, 0);
    name
}

#[test]
fn the_rust_stack_comes_up() {
    let mut net = Net::bare(1, |_| {});
    bring_up(
        &mut net,
        &[
            (0x0C03, vec![]),
            (0x1001, vec![]),
            (0x1002, vec![]),
            (0x1003, vec![]),
            (0x1009, vec![]),
            (0x1005, vec![]),
            (0x0C01, 0x003F_DFFF_FFFF_FFFFu64.to_le_bytes().to_vec()),
            (0x0C56, vec![1]),
            (0x0C13, name()),
            (0x0C24, vec![0x0C, 0x01, 0x2A]),
            (0x0C18, 0x8000u16.to_le_bytes().to_vec()),
            (0x080F, vec![5, 0]),
            (0x0C1A, vec![2]),
        ],
    );
    assert_eq!(net.link.controllers()[A].scans(), (false, true));
}

#[test]
fn btstack_comes_up() {
    let mut net = Net::bare(1, |_| {});
    let mut response = vec![0; 241];
    response[1..4].copy_from_slice(&[2, 0x0A, 0]);
    bring_up(
        &mut net,
        &[
            (0x0C03, vec![]),
            (0x1001, vec![]),
            (0x0C14, vec![]),
            (0x1002, vec![]),
            (0x1009, vec![]),
            (0x1005, vec![]),
            (0x1003, vec![]),
            (0x0C01, 0x3FFF_FFFF_FFFF_FFFFu64.to_le_bytes().to_vec()),
            (0x0C63, vec![0; 8]),
            (0x0C56, vec![1]),
            (0x0C45, vec![2]),
            (0x0C24, vec![0x0C, 0x01, 0x2A]),
            (0x0C13, name()),
            (0x0C52, response),
            (0x080F, vec![5, 0]),
            (0x0C1C, vec![0, 8, 0x12, 0]),
            (0x0C47, vec![1]),
            (0x0C18, vec![0, 0x20]),
            (0x0C1A, vec![3]),
            (0x0C1E, vec![0, 8, 0x12, 0]),
            (0x0C59, vec![0]),
        ],
    );
    assert_eq!(net.link.controllers()[A].scans(), (true, true));
}

fn dual_mode() -> Net {
    Net::bare(1, |c| c.le = Some(LeConfig::default()))
}

#[test]
fn the_rust_stack_brings_up_le() {
    bring_up(
        &mut dual_mode(),
        &[
            (0x0C03, vec![]),
            (0x1001, vec![]),
            (0x1002, vec![]),
            (0x1003, vec![]),
            (0x1009, vec![]),
            (0x1005, vec![]),
            (0x0C01, 0x203F_DFFF_FFFF_FFFFu64.to_le_bytes().to_vec()),
            (0x0C6D, vec![1, 0]),
            (0x2001, 0x1237u64.to_le_bytes().to_vec()),
            (0x2003, vec![]),
            (0x2002, vec![]),
        ],
    );
}

#[test]
fn btstack_brings_up_le() {
    let mut net = dual_mode();
    bring_up(
        &mut net,
        &[
            (0x0C03, vec![]),
            (0x1002, vec![]),
            (0x2002, vec![]),
            (0x0C6D, vec![1, 0]),
            (0x2001, vec![0xFF, 0xFD, 0xFF, 0xFF, 0x07, 0xFC, 0x7F, 0]),
            (0x202F, vec![]),
            (0x2024, vec![0xFB, 0, 0x48, 8]),
            (0x200F, vec![]),
            (0x203A, vec![]),
            (0x202D, vec![1]),
            (0x202A, vec![]),
            (0x2029, vec![]),
            // Its own key, for whom it does not know
            (0x2027, [vec![0; 7], vec![0; 16], vec![7; 16]].concat()),
            (0x2041, vec![0, 0, 1, 1, 0x60, 0, 0x30, 0]),
            (0x2042, vec![1, 0, 0, 0, 0, 0]),
        ],
    );
}

#[test]
fn a_host_brings_up_le() {
    let mut net = dual_mode();
    let mut set = set_parameters(0, 0x13, A);
    // A random address of its own
    set[10] = 1;
    bring_up(
        &mut net,
        &[
            (0x0C03, vec![]),
            (0x1002, vec![]),
            (0x1001, vec![]),
            (0x2003, vec![]),
            (0x0C01, vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3F]),
            (0x2001, vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0]),
            (0x1005, vec![]),
            (0x2002, vec![]),
            (0x2023, vec![]),
            (0x2024, vec![0xFB, 0, 0x48, 8]),
            (0x203B, vec![]),
            (0x203A, vec![]),
            (0x1009, vec![]),
            (0x0C6D, vec![1, 0]),
            (0x2005, vec![1, 2, 3, 4, 5, 0xC6]),
            (0x2036, set),
            (0x2035, vec![0, 1, 2, 3, 4, 5, 0xC6]),
            (0x2037, vec![0, 3, 1, 3, 2, 1, 6]),
            (0x2038, vec![0, 3, 1, 0]),
            (0x2039, vec![1, 1, 0, 0, 0, 0]),
        ],
    );
}

#[test]
fn it_tells_what_le_it_has() {
    let mut net = dual_mode();
    // LE, and both transports at once; the host turns it on
    let features = net.done(A, READ_LOCAL_SUPPORTED_FEATURES, &[]);
    assert_eq!((features[4] >> 6 & 1, features[6] >> 1 & 1), (1, 1));
    assert_eq!(net.done(A, READ_LOCAL_EXTENDED_FEATURES, &[1])[2], 0);
    net.done(A, WRITE_LE_HOST_SUPPORT, &[1, 1]);
    assert_eq!(net.done(A, READ_LE_HOST_SUPPORT, &[]), [1, 1]);
    assert_eq!(net.done(A, READ_LOCAL_EXTENDED_FEATURES, &[1])[2], 0b110);

    assert_eq!(net.done(A, LE_READ_BUFFER_SIZE, &[]), [251, 0, 8]);
    // Extended and periodic advertising are bits 12 and 13; nothing
    // isochronous, bits 28 to 32
    assert_eq!(net.done(A, LE_READ_LOCAL_FEATURES, &[])[..5], [0b0110_1011, 0b0011_0001, 0, 0, 0]);
    let sizes = [LE_READ_ACCEPT_LIST_SIZE, LE_READ_RESOLVING_LIST_SIZE, LE_READ_NUMBER_OF_ADVERTISING_SETS];
    assert_eq!(sizes.map(|c| net.done(A, c, &[])[0]), [16, 16, 4]);
    assert_eq!(net.done(A, LE_READ_MAXIMUM_ADVERTISING_DATA_LENGTH, &[]), 1650u16.to_le_bytes());
    assert_eq!(net.done(A, LE_READ_MAXIMUM_DATA_LENGTH, &[]), [251, 0, 0x48, 8, 251, 0, 0x48, 8]);
    assert_eq!(net.done(A, LE_READ_SUPPORTED_STATES, &[]), [255, 255, 255, 255, 255, 3, 0, 0]);
    assert_eq!(net.done(A, LE_READ_ADVERTISING_TX_POWER, &[]), [0]);
    assert_eq!(net.done(A, LE_READ_SUGGESTED_DATA_LENGTH, &[]), [27, 0, 0x48, 1]);
}

#[test]
fn an_older_controller_has_no_extended_advertising() {
    let mut net = Net::le_legacy(1);
    let listed = net.done(A, READ_LOCAL_SUPPORTED_COMMANDS, &[]);
    // From Set Advertising Set Random Address to Periodic Advertising
    // Terminate Sync
    assert_eq!((listed[36] & 0xFE, listed[37], listed[38]), (0, 0, 0));
    assert_eq!(net.done(A, LE_READ_LOCAL_FEATURES, &[])[1] & 3 << 4, 0);
    assert_eq!(net.result(A, LE_SET_EXTENDED_SCAN_ENABLE, &[0; 6]), [error::UNKNOWN_COMMAND]);
}

#[test]
fn isochronous_buffers_are_told_when_asked_for() {
    let mut net = Net::le(1, |c| c.le.as_mut().unwrap().iso_buffers = Some((960, 24)));
    assert_ne!(net.done(A, READ_LOCAL_SUPPORTED_COMMANDS, &[])[41] & 1 << 5, 0);
    assert_eq!(net.done(A, LE_READ_BUFFER_SIZE_V2, &[]), [251, 0, 8, 0xC0, 3, 24]);
    assert_eq!(net.done(A, LE_READ_LOCAL_FEATURES, &[])[3], 0b1111_0000, "connected and broadcast streams");
    let mut net = Net::le(1, |_| {});
    assert_eq!(net.done(A, READ_LOCAL_SUPPORTED_COMMANDS, &[])[41] & 1 << 5, 0);
    assert_eq!(net.result(A, LE_READ_BUFFER_SIZE_V2, &[]), [error::UNKNOWN_COMMAND]);
}

#[test]
fn a_slow_controller_answers_all_that_waited() {
    let mut net = Net::bare(1, |c| c.first_answer_after = ms(250));
    for _ in 0..2 {
        net.command(A, RESET, &[]);
        net.wait(ms(200));
        net.silent(A);
        // Its host did not wait
        net.command(A, RESET, &[]);
        net.command(A, READ_BD_ADDR, &[]);
        net.wait(ms(49));
        net.silent(A);
        net.wait(ms(1));
        for opcode in [RESET, RESET, READ_BD_ADDR] {
            let answer = net.event(A, event::COMMAND_COMPLETE);
            assert_eq!((u16_at(&answer, 1), answer[3]), (opcode, 0));
        }
        // From then on it is as fast as any
        net.done(A, RESET, &[]);
        net.done(A, READ_BD_ADDR, &[]);
        // ... and slow again for its next host
        net.link.disconnect_host(ControllerId(A));
        net.link.connect_host(ControllerId(A));
    }
}

/// FIPS 197, appendix B, the other way round as HCI has it
#[test]
fn it_encrypts_a_block() {
    let block = |n: u128| n.to_le_bytes();
    let (key, plain) = (0x2B7E_1516_28AE_D2A6_ABF7_1588_09CF_4F3C, 0x3243_F6A8_885A_308D_3131_98A2_E037_0734);
    let mut net = dual_mode();
    let result = net.done(A, LE_ENCRYPT, &[block(key), block(plain)].concat());
    assert_eq!(result, block(0x3925_841D_02DC_09FB_DC11_8597_196A_0B32));
    assert_ne!(net.done(A, LE_RAND, &[]), net.done(A, LE_RAND, &[]));
}

#[test]
fn it_tells_what_it_is() {
    let mut net = Net::bare(1, |_| {});
    assert_eq!(net.done(A, READ_BD_ADDR, &[]), wire(A));
    // 1021 bytes in 8 buffers, no SCO
    assert_eq!(net.done(A, READ_BUFFER_SIZE, &[]), [0xFD, 3, 0, 8, 0, 0, 0]);
    let version = net.done(A, READ_LOCAL_VERSION, &[]);
    assert_eq!((version[0], u16_at(&version, 4)), (12, 0xFFFF));

    let features = net.done(A, READ_LOCAL_SUPPORTED_FEATURES, &[]);
    // SSP yes; LE, SCO and eSCO no
    assert_ne!(features[6] & 1 << 3, 0);
    assert_eq!((features[4] & 1 << 6, features[1] & 1 << 3, features[3] & 1 << 7), (0, 0, 0));
    let extended = net.done(A, READ_LOCAL_EXTENDED_FEATURES, &[0]);
    assert_eq!((extended[0], extended[1], &extended[2..]), (0, 2, &features[..]));
    net.done(A, WRITE_SIMPLE_PAIRING_MODE, &[1]);
    assert_eq!(net.done(A, READ_LOCAL_EXTENDED_FEATURES, &[1])[2], 1);
    assert_eq!(net.result(A, READ_LOCAL_EXTENDED_FEATURES, &[3])[0], error::INVALID_PARAMETERS);
}

#[test]
fn every_command_it_lists_is_carried_out() {
    let mut net = Net::bare(1, |c| {
        c.secure_connections = true;
        c.sco = Some((60, 8));
        c.le = Some(LeConfig { iso_buffers: Some((960, 24)), ..LeConfig::default() });
    });
    let listed = net.done(A, READ_LOCAL_SUPPORTED_COMMANDS, &[]);
    assert_eq!(listed.len(), 64);
    for info in ALL {
        if let Some((octet, bit)) = info.bit {
            assert_ne!(listed[usize::from(octet)] & 1 << bit, 0, "0x{:04X}", info.opcode);
        }
        // Enough for any command. Whatever it makes of the zeros, it answers.
        net.command(A, info.opcode, &[0; 255]);
        let packets: Vec<_> = net.link.to_host(ControllerId(A)).collect();
        assert!(packets.is_empty());
        let code = if info.reply == Reply::Status { event::COMMAND_STATUS } else { event::COMMAND_COMPLETE };
        let answer = net.event(A, code);
        let (opcode, status) = if code == event::COMMAND_STATUS {
            (u16_at(&answer, 2), answer[0])
        } else {
            (u16_at(&answer, 1), answer[3])
        };
        assert_eq!(opcode, info.opcode);
        assert_ne!(status, error::UNKNOWN_COMMAND, "0x{opcode:04X}");
        net.silent(A);
        // An inquiry or a page it started
        net.command(A, RESET, &[]);
        net.event(A, event::COMMAND_COMPLETE);
    }
}

#[test]
fn an_unknown_command_is_answered() {
    let mut net = Net::bare(1, |c| c.without_commands = vec![READ_RSSI]);
    // LE Set Event Mask without LE, a vendor command, and one left out
    for opcode in [0x2001, 0xFC20, READ_RSSI] {
        assert_eq!(net.result(A, opcode, &[0; 8]), [error::UNKNOWN_COMMAND]);
    }
    assert_eq!(net.link.controllers()[A].counters().unknown_commands, 3);
    assert_eq!(net.done(A, READ_LOCAL_SUPPORTED_COMMANDS, &[])[15] & 1 << 5, 0);
}

#[test]
fn wrong_parameters_are_refused() {
    let mut net = Net::bare(1, |_| {});
    assert_eq!(net.result(A, WRITE_PAGE_TIMEOUT, &[1]), [error::INVALID_PARAMETERS]);
    assert_eq!(net.status(A, CREATE_CONNECTION, &[1, 2, 3]), error::INVALID_PARAMETERS);
    assert_eq!(net.link.controllers()[A].counters().host_mistakes, 2);
}

#[test]
fn settings_are_kept_until_a_reset() {
    let mut net = Net::bare(1, |_| {});
    for (write, read, value) in [
        (WRITE_CLASS_OF_DEVICE, READ_CLASS_OF_DEVICE, &[1, 2, 3][..]),
        (WRITE_PAGE_TIMEOUT, READ_PAGE_TIMEOUT, &[0, 0x10]),
        (WRITE_VOICE_SETTING, READ_VOICE_SETTING, &[0x63, 0]),
        (WRITE_DEFAULT_LINK_POLICY, READ_DEFAULT_LINK_POLICY, &[5, 0]),
        (WRITE_CURRENT_IAC_LAP, READ_CURRENT_IAC_LAP, &[1, 0, 0x8B, 0x9E]),
    ] {
        let before = net.done(A, read, &[]);
        net.done(A, write, value);
        assert_eq!(net.done(A, read, &[]), value);
        net.done(A, RESET, &[]);
        assert_eq!(net.done(A, read, &[]), before);
    }
}

#[test]
fn masked_events_are_not_sent() {
    let mut net = Net::bare(1, |_| {});
    // Inquiry Complete is bit 0
    net.done(A, SET_EVENT_MASK, &[0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0x1F, 0, 0]);
    let inquiry = [0x33, 0x8B, 0x9E, 1, 0];
    net.start(A, INQUIRY, &inquiry);
    net.wait(ms(2000));
    net.silent(A);
    net.done(A, SET_EVENT_MASK, &[0xFF; 8]);
    net.start(A, INQUIRY, &inquiry);
    net.wait(ms(2000));
    net.event(A, event::INQUIRY_COMPLETE);
}

#[test]
fn what_is_no_hci_is_told() {
    let mut net = Net::bare(1, |_| {});
    let id = ControllerId(A);
    assert_eq!(net.link.from_host(id, &[9, 0, 0, 0]), Err(HostError::PacketType(9)));
    assert_eq!(net.link.from_host(id, &[1, 3, 0x0C, 4]), Err(HostError::Length));
    // SCO data: no links for it
    assert_eq!(net.link.from_host(id, &[3, 1, 0, 0]), Err(HostError::PacketType(3)));
}
