//! The controller Windows sees (over USB/IP): it answers Windows'
//! initialization and settings itself, as a dual-mode Bluetooth 5.0
//! controller with one ACL buffer; what goes to the air the broker sends to
//! the adapter.
//!
//! Its answers started as those of the Python worker it replaced (Bumble
//! 0.0.236's controller with winvhci's Windows shims, which Windows was seen
//! to bring up): the tests below hold them, recorded from it. Bumble left
//! some commands unanswered, and a host waits for its command timeout then.
//! Inquiry, which Windows sends about once a minute, timed out in BthUsb,
//! and Windows took the radio as not working (#983). So every command gets
//! an answer: a command this controller does not have gets Unknown HCI
//! Command, and what the supported commands list is answered, here or by the
//! broker.

use std::collections::HashSet;

use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit};

use super::broker::{complete_with, status_event, u16_at};

/// HCI 5.0, revision 0, LMP 5.0, company 0xFFFF, subversion 0
const LOCAL_VERSION: [u8; 8] = [0x09, 0x00, 0x00, 0x09, 0xFF, 0xFF, 0x00, 0x00];
/// Supported commands (64 octets): Bumble's, with winvhci's additions, less
/// those neither this controller nor the broker carries out (Read LMP
/// Handle, LE Set Host Channel Classification, the LE receiver and
/// transmitter tests), plus Read / Write Inquiry Scan Type, which the
/// interlaced inquiry scan feature calls for, and the classic commands the
/// broker carries out ([`super::broker`]: inquiry, connections, pairing,
/// link policy, flush timeout). Those for voice are in [`VOICE_COMMANDS`]
const SUPPORTED_COMMANDS: [u8; 64] = [
    0xB3, 0xFF, 0xF9, 0x01, 0xCC, 0xC7, 0x00, 0xA9, 0x2A, 0x3A, 0xF4, 0x03, 0xB0, 0x02, 0xE8, 0x32, 0x00, 0x42, 0x81,
    0x8F, 0x18, 0x00, 0x04, 0x00, 0x60, 0xF7, 0xFF, 0xF7, 0x0F, 0x00, 0x00, 0x00, 0x38, 0xF0, 0xF9, 0x7F, 0x00, 0x00,
    0x80, 0x04, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
/// Commands only Linux gets, with their octet and bit in the supported
/// commands: its setup ends when one of them has no proper answer. Windows
/// keeps the controller it was seen to bring up.
const LINUX_COMMANDS: &[(u16, usize, u8)] = &[
    // Read Number Of Supported IAC, Read / Write Current IAC LAP
    (OP_READ_IAC_COUNT, 11, 2),
    (OP_READ_IAC, 11, 3),
    (OP_WRITE_IAC, 11, 4),
];
/// Commands a system gets while voice data can go to it and to the adapter,
/// with their octet and bit. The broker answers them. The enhanced ones are
/// left out: they can send the sound to a chip's own audio port, past the
/// host
const VOICE_COMMANDS: &[(u16, usize, u8)] = &[
    // Read / Write Voice Setting
    (0x0C25, 9, 2),
    // Read Synchronous Flow Control Enable
    (0x0C2E, 10, 3),
    // Setup, Accept, Reject Synchronous Connection
    (0x0428, 16, 3),
    (0x0429, 16, 4),
    (0x042A, 16, 5),
];
/// The general inquiry access code's LAP, 0x9E8B33
const GENERAL_INQUIRY: [u8; 3] = [0x33, 0x8B, 0x9E];
/// LMP features, page 0: a commodity dual-mode adapter's (BthPort stops at
/// an LE-only controller)
const LMP_FEATURES: [u8; 8] = [0xBF, 0xFE, 0xCF, 0xFE, 0xDB, 0xFF, 0x7B, 0x87];
/// Highest LMP feature page
const MAX_PAGE: u8 = 3;
/// Page 1: Secure Simple Pairing (Host Support), LE Supported (Host)
const HOST_SSP: u8 = 0x01;
const HOST_LE: u8 = 0x02;
/// LE features
const LE_FEATURES: [u8; 8] = [0xFF, 0x79, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00];
/// LE supported states (Windows gives up LE at Bumble's own)
const LE_STATES: [u8; 8] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x03, 0x00];
/// ACL: 27 bytes, one buffer. For LE always; for BR/EDR only until the broker
/// knows the adapter's buffers, and then answers Read Buffer Size itself
const ACL_LENGTH: u16 = 27;
const ACL_BUFFERS: u16 = 1;
/// ISO (LE Read Buffer Size v2)
const ISO_LENGTH: u16 = 960;
const ISO_BUFFERS: u8 = 64;
/// Entries of the filter accept list and of the resolving list
pub(super) const LIST_SIZE: u8 = 8;

/// Commands answered with success and nothing else
const SETTERS: &[u16] = &[
    0x0C01, 0x0C16, 0x0C18, 0x0C1A, 0x0C1C, 0x0C1E, 0x0C20, 0x0C26, 0x0C31, 0x0C33, 0x0C45, 0x0C47, 0x0C52, 0x0C63,
    0x0C7A, 0x2001, 0x2005, 0x2006, 0x2008, 0x2009, 0x200A, 0x200B, 0x200E, 0x2010, 0x2011, 0x2012, 0x202E, 0x2031,
    0x2035, 0x2039, 0x203C, 0x203D, 0x2041, 0x204E, 0x2074,
];
/// Commands the Core Specification answers with Command Status (their
/// result comes in a later event); every other one gets Command Complete.
/// Link Control, Link Policy, Controller & Baseband, LE Controller
const STATUS_COMMANDS: &[u16] = &[
    0x0401, 0x0405, 0x0406, 0x0407, 0x0409, 0x040A, 0x040F, 0x0411, 0x0413, 0x0415, 0x0417, 0x0419, 0x041B, 0x041C,
    0x041D, 0x041F, 0x0428, 0x0429, 0x042A, 0x0435, 0x0436, 0x0437, 0x0438, 0x0439, 0x043A, 0x043C, 0x043D, 0x043E,
    0x043F, 0x0443, 0x0801, 0x0803, 0x0804, 0x0805, 0x0806, 0x0807, 0x080B, 0x0810, 0x0C53, 0x0C5F, 0x200D, 0x2013,
    0x2016, 0x2019, 0x2025, 0x2026, 0x2032, 0x2043, 0x2044, 0x205E, 0x2064, 0x2066, 0x2068, 0x2069, 0x206A, 0x206B,
    0x206D, 0x2077, 0x207E, 0x2085, 0x2088, 0x208A, 0x208C, 0x208E, 0x2090, 0x2091, 0x2094, 0x2096, 0x209D, 0x20A1,
];

/// HCI error codes
const UNKNOWN_COMMAND: u8 = 0x01;
const UNKNOWN_CONNECTION: u8 = 0x02;
const INVALID_PARAMETERS: u8 = 0x12;

const OP_INQUIRY: u16 = 0x0401;
const OP_RESET: u16 = 0x0C03;
/// Tells of buffers Windows freed: the Core Specification has it answered
/// only when its parameters are wrong
const OP_HOST_COMPLETED_PACKETS: u16 = 0x0C35;
const OP_READ_IAC_COUNT: u16 = 0x0C38;
const OP_READ_IAC: u16 = 0x0C39;
const OP_WRITE_IAC: u16 = 0x0C3A;
const OP_SCAN_ENABLE: u16 = 0x200C;
const OP_EXT_SCAN_ENABLE: u16 = 0x2042;

#[derive(Debug, Clone)]
pub(crate) struct VirtualController {
    /// It is Linux' ([`LINUX_COMMANDS`])
    pub linux: bool,
    /// It gets voice links ([`VOICE_COMMANDS`])
    pub voice: bool,
    /// Write Local Name, up to its first NUL
    local_name: Vec<u8>,
    /// Write Class of Device
    class_of_device: [u8; 3],
    /// LMP features page 1 (host bits)
    host_features: u8,
    sync_flow_control: bool,
    /// Standard (0) or interlaced (1)
    inquiry_scan_type: u8,
    suggested_tx: (u16, u16),
    /// Windows scans: the selected peripherals' advertisements go to it
    pub scanning: bool,
    /// ...as extended reports (it enabled the extended scan)
    pub extended_scan: bool,
    /// The adapter's public address (Read BD_ADDR), once known
    pub bd_addr: Option<[u8; 6]>,
    rand: u64,
    /// Unknown opcodes so far: each is logged at info once
    unknown: HashSet<u16>,
}

impl Default for VirtualController {
    fn default() -> Self {
        let seed =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x5EED, |d| d.as_nanos() as u64);
        Self {
            linux: false,
            voice: false,
            local_name: b"Bumble".to_vec(),
            class_of_device: [0; 3],
            host_features: 0,
            sync_flow_control: false,
            inquiry_scan_type: 0,
            suggested_tx: (27, 328),
            scanning: false,
            extended_scan: false,
            bd_addr: None,
            rand: seed | 1,
            unknown: HashSet::new(),
        }
    }
}

impl VirtualController {
    /// Windows' command (H4, the broker left it): the events that answer
    /// it, in order; none only for Host Number Of Completed Packets
    pub(crate) fn command(&mut self, packet: &[u8]) -> Vec<Vec<u8>> {
        if packet.len() < 4 {
            return Vec::new();
        }
        let op = u16_at(packet, 1);
        let p = &packet[4..];
        let ret: Vec<u8> = match op {
            // Inquiry while the broker cannot start one (this host is just
            // starting): complete at once, with no device found
            OP_INQUIRY => return vec![status_event(op, 0), vec![4, 0x01, 1, 0]],
            OP_HOST_COMPLETED_PACKETS => return Vec::new(),
            OP_RESET => {
                // Its scan stops, too. What it is and has logged stays
                *self = Self {
                    linux: self.linux,
                    voice: self.voice,
                    bd_addr: self.bd_addr,
                    rand: self.rand,
                    unknown: std::mem::take(&mut self.unknown),
                    ..Self::default()
                };
                vec![0]
            }
            _ if SETTERS.contains(&op) => vec![0],
            // One access code at a time. Nothing answers an inquiry, so
            // which one stays without effect
            OP_READ_IAC_COUNT if self.linux => vec![0, 1],
            OP_READ_IAC if self.linux => [&[0, 1][..], &GENERAL_INQUIRY].concat(),
            OP_WRITE_IAC if self.linux => vec![0],
            OP_SCAN_ENABLE | OP_EXT_SCAN_ENABLE => {
                self.scanning = p.first().is_some_and(|&e| e != 0);
                self.extended_scan = op == OP_EXT_SCAN_ENABLE;
                vec![0]
            }
            // Write Local Name
            0x0C13 => {
                let end = p.iter().position(|&b| b == 0).unwrap_or(p.len());
                self.local_name = p[..end].to_vec();
                vec![0]
            }
            // Read Local Name: 248 octets
            0x0C14 => {
                let mut r = vec![0u8; 249];
                let n = self.local_name.len().min(248);
                r[1..1 + n].copy_from_slice(&self.local_name[..n]);
                r
            }
            // Class of Device: Windows reads its own back, whatever goes out
            0x0C23 => [&[0][..], &self.class_of_device].concat(),
            0x0C24 => match <[u8; 3]>::try_from(p) {
                Ok(class) => {
                    self.class_of_device = class;
                    vec![0]
                }
                Err(_) => vec![INVALID_PARAMETERS],
            },
            // Synchronous Flow Control Enable
            0x0C2E => vec![0, u8::from(self.sync_flow_control)],
            0x0C2F => {
                self.sync_flow_control = p.first().is_some_and(|&e| e != 0);
                vec![0]
            }
            // Inquiry Scan Type
            0x0C42 => vec![0, self.inquiry_scan_type],
            0x0C43 => match p {
                &[kind @ 0..=1] => {
                    self.inquiry_scan_type = kind;
                    vec![0]
                }
                _ => vec![INVALID_PARAMETERS],
            },
            // Simple Pairing Mode
            0x0C55 => vec![0, u8::from(self.host_features & HOST_SSP != 0)],
            0x0C56 => {
                self.host_bit(HOST_SSP, p.first().is_some_and(|&e| e != 0));
                vec![0]
            }
            // Read Inquiry Response Transmit Power Level
            0x0C58 => vec![0, 0],
            // LE Host Support
            0x0C6C => vec![0, u8::from(self.host_features & HOST_LE != 0), 0],
            0x0C6D => {
                self.host_bit(HOST_LE, p.first().is_some_and(|&e| e != 0));
                vec![0]
            }
            // Authenticated Payload Timeout: read 30 s, write
            0x0C7B => [&[0], handle(p).as_slice(), &[0xB8, 0x0B]].concat(),
            0x0C7C => [&[0][..], handle(p).as_slice()].concat(),
            0x1001 => [&[0][..], &LOCAL_VERSION].concat(),
            0x1002 => [&[0][..], &self.supported_commands()].concat(),
            0x1003 => [&[0][..], &LMP_FEATURES].concat(),
            0x1004 => {
                let page = p.first().copied().unwrap_or(0);
                let mut features = [0u8; 8];
                if page == 0 {
                    features = LMP_FEATURES;
                } else if page == 1 {
                    features[0] = self.host_features;
                }
                // Bumble: pages past the last answer zeros, beyond that
                // Invalid Command Parameters
                let status = if u16::from(page) * 8 > u16::from(MAX_PAGE + 1) * 8 { 0x12 } else { 0 };
                [&[status, page, MAX_PAGE][..], &features].concat()
            }
            0x1005 => {
                let mut r = vec![0];
                r.extend_from_slice(&ACL_LENGTH.to_le_bytes());
                r.push(0);
                r.extend_from_slice(&ACL_BUFFERS.to_le_bytes());
                r.extend_from_slice(&0u16.to_le_bytes());
                r
            }
            // Read BD_ADDR: the adapter's (Bumble's own until known)
            0x1009 => [&[0][..], &self.bd_addr.unwrap_or([0x01, 0x00, 0x00, 0x03, 0xBC, 0x02])].concat(),
            // LE Read Buffer Size (v1, v2)
            0x2002 => [&[0][..], &ACL_LENGTH.to_le_bytes(), &[ACL_BUFFERS as u8]].concat(),
            0x2060 => {
                [&[0][..], &ACL_LENGTH.to_le_bytes(), &[ACL_BUFFERS as u8], &ISO_LENGTH.to_le_bytes(), &[ISO_BUFFERS]]
                    .concat()
            }
            0x2003 => [&[0][..], &LE_FEATURES].concat(),
            // LE Read Advertising Physical Channel Tx Power
            0x2007 => vec![0, 0],
            // LE Read Filter Accept List Size, Resolving List Size
            0x200F | 0x202A => vec![0, LIST_SIZE],
            // LE Read Channel Map: all 37 data channels
            0x2015 => [&[0], handle(p).as_slice(), &[0xFF, 0xFF, 0xFF, 0xFF, 0x1F]].concat(),
            // LE Encrypt: key and plaintext, least significant octet first
            0x2017 => match encrypt(p) {
                Some(data) => [&[0][..], &data].concat(),
                None => vec![INVALID_PARAMETERS],
            },
            // LE Rand
            0x2018 => [&[0][..], &self.next_rand().to_le_bytes()].concat(),
            0x201C => [&[0][..], &LE_STATES].concat(),
            // LE Suggested Default Data Length
            0x2023 => [&[0][..], &self.suggested_tx.0.to_le_bytes(), &self.suggested_tx.1.to_le_bytes()].concat(),
            0x2024 => {
                if p.len() >= 4 {
                    self.suggested_tx = (u16_at(p, 0), u16_at(p, 2));
                }
                vec![0]
            }
            // LE Read Local Resolvable Address: this controller has none,
            // which the Core Specification answers with this error. The
            // rest of the resolving list is the broker's
            0x202C => [&[UNKNOWN_CONNECTION][..], &[0; 6]].concat(),
            // LE Read Maximum Data Length: 27 / 10000 µs both ways
            0x202F => vec![0, 0x1B, 0x00, 0x10, 0x27, 0x1B, 0x00, 0x10, 0x27],
            // LE Read PHY: 1M both ways
            0x2030 => [&[0], handle(p).as_slice(), &[1, 1]].concat(),
            // LE Set Extended Advertising Parameters: selected Tx power 0
            0x2036 => vec![0, 0],
            // LE Read Maximum Advertising Data Length: 1650
            0x203A => vec![0, 0x72, 0x06],
            // LE Read Number of Supported Advertising Sets
            0x203B => vec![0, 0xF0],
            // LE Read Transmit Power
            0x204B => vec![0, 0, 0],
            _ => {
                if self.unknown.insert(op) {
                    tracing::info!(target: "shared_radio", "Windows command {op:04x} is not supported");
                } else {
                    tracing::debug!(target: "shared_radio", "Windows command {op:04x} is not supported");
                }
                if STATUS_COMMANDS.contains(&op) {
                    return vec![status_event(op, UNKNOWN_COMMAND)];
                }
                vec![UNKNOWN_COMMAND]
            }
        };
        vec![complete_with(op, &ret)]
    }

    fn supported_commands(&self) -> [u8; 64] {
        let mut listed = SUPPORTED_COMMANDS;
        let voice = VOICE_COMMANDS.iter().filter(|_| self.voice);
        for &(_, octet, bit) in LINUX_COMMANDS.iter().filter(|_| self.linux).chain(voice) {
            listed[octet] |= 1 << bit;
        }
        listed
    }

    fn host_bit(&mut self, bit: u8, on: bool) {
        if on {
            self.host_features |= bit;
        } else {
            self.host_features &= !bit;
        }
    }

    /// xorshift64*: LE Rand needs no more (Windows takes its keys from its
    /// own generator)
    fn next_rand(&mut self) -> u64 {
        let mut x = self.rand;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rand = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// AES-128 of LE Encrypt's parameters: HCI has the octets in the reverse of
/// the cipher's order
pub(super) fn encrypt(p: &[u8]) -> Option<[u8; 16]> {
    let mut p = <[u8; 32]>::try_from(p).ok()?;
    p[..16].reverse();
    p[16..].reverse();
    let (key, data) = p.split_at(16);
    let mut block = aes::Block::clone_from_slice(data);
    Aes128::new_from_slice(key).ok()?.encrypt_block(&mut block);
    let mut out: [u8; 16] = block.into();
    out.reverse();
    Some(out)
}

fn handle(p: &[u8]) -> [u8; 2] {
    [p.first().copied().unwrap_or(0), p.get(1).copied().unwrap_or(0)]
}

/// Legacy event types as extended ones
const LEGACY_TO_EXT: [u16; 5] = [0x13, 0x15, 0x12, 0x10, 0x1B];

/// A selected peripheral's advertising report (BTstack's discovery format:
/// 0xDA legacy, 0xDB extended) as Windows' scan reports it: an LE Meta
/// Extended Advertising Report when it scans extended, else a legacy one
/// (extended-only advertising is dropped then)
pub(crate) fn advertising_report(event: &[u8], extended: bool) -> Option<Vec<u8>> {
    if event.len() < 2 || event[1] as usize != event.len() - 2 {
        return None;
    }
    let (ext_type, address, ext_body, rssi, data, kind): (u16, &[u8], Vec<u8>, u8, &[u8], u8);
    if event[0] == 0xDA && event.len() >= 12 && event.len() == 12 + event[11] as usize {
        let legacy = event[2];
        data = &event[12..];
        if legacy as usize >= LEGACY_TO_EXT.len() || data.len() > 31 {
            return None;
        }
        kind = legacy;
        address = &event[3..10];
        rssi = event[10];
        ext_type = LEGACY_TO_EXT[legacy as usize];
        let mut b = vec![1, 0, 0xFF, 0x7F, rssi];
        b.extend_from_slice(&[0; 9]);
        ext_body = b;
    } else if event[0] == 0xDB && event.len() >= 26 && event.len() == 26 + event[25] as usize {
        ext_type = u16_at(event, 2);
        address = &event[4..11];
        ext_body = event[11..25].to_vec();
        rssi = event[15];
        data = &event[26..];
        if !extended && (ext_type & 0x10 == 0 || data.len() > 31) {
            return None;
        }
        kind = if ext_type & 8 != 0 {
            4
        } else if ext_type & 4 != 0 {
            1
        } else if ext_type & 1 != 0 {
            0
        } else if ext_type & 2 != 0 {
            2
        } else {
            3
        };
    } else {
        return None;
    }
    let mut body = Vec::with_capacity(32 + data.len());
    if extended {
        body.extend_from_slice(&[13, 1]);
        body.extend_from_slice(&ext_type.to_le_bytes());
        body.extend_from_slice(address);
        body.extend_from_slice(&ext_body);
        body.push(data.len() as u8);
        body.extend_from_slice(data);
    } else {
        body.extend_from_slice(&[2, 1, kind]);
        body.extend_from_slice(address);
        body.push(data.len() as u8);
        body.extend_from_slice(data);
        body.push(rssi);
    }
    if body.len() > 255 {
        return None;
    }
    let mut e = vec![4, 0x3E, body.len() as u8];
    e.extend_from_slice(&body);
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::super::broker::{Broker, Io};
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn cmd(op: u16, params: &str) -> Vec<u8> {
        let p = hex(params);
        let mut c = vec![1, op as u8, (op >> 8) as u8, p.len() as u8];
        c.extend_from_slice(&p);
        c
    }

    /// (opcode, parameters, return parameters) as Bumble's controller
    /// answered them (recorded from Bumble 0.0.236 + winvhci, in this
    /// order: some of them change what later ones answer). The supported
    /// commands are this controller's own
    const RECORDED: &[(u16, &str, &str)] = &[
        (0x0C03, "", "00"),
        (0x1001, "", "0009000009ffff0000"),
        (
            0x1002,
            "",
            "00b3fff901ccc700a92a3af403b002e8320042818f1800040060f7fff70f00000038f0f97f00008004002000000000000000000000000000000000000000000000",
        ),
        (0x1003, "", "00bffecffedbff7b87"),
        (0x1004, "00", "000003bffecffedbff7b87"),
        (0x1004, "01", "0001030000000000000000"),
        (0x1004, "02", "0002030000000000000000"),
        (0x1004, "03", "0003030000000000000000"),
        (0x1004, "04", "0004030000000000000000"),
        (0x1004, "05", "1205030000000000000000"),
        (0x1005, "", "001b000001000000"),
        (0x1009, "", "0001000003bc02"),
        (0x100B, "", "01"),
        (0x0C01, "ffffffffffffbf3d", "00"),
        (0x0C63, "0000000000000000", "00"),
        (0x0C05, "00", "01"),
        (0x0C0D, "00000000000001", "01"),
        (0x0C12, "00000000000001", "01"),
        (0x0C14, "", "0042756d626c65"),
        (0x0C16, "a01f", "00"),
        (0x0C18, "0020", "00"),
        (0x0C1A, "03", "00"),
        (0x0C1B, "", "01"),
        (0x0C1C, "00080012", "00"),
        (0x0C1E, "00100012", "00"),
        (0x0C20, "00", "00"),
        (0x0C23, "", "00000000"),
        (0x0C24, "0c0104", "00"),
        (0x0C25, "", "01"),
        (0x0C26, "6000", "00"),
        (0x0C2E, "", "0000"),
        (0x0C2F, "01", "00"),
        (0x0C2E, "", "0001"),
        (0x0C31, "00", "00"),
        (0x0C33, "fd034008000200", "00"),
        (0x0C38, "", "01"),
        (0x0C39, "", "01"),
        (0x0C45, "02", "00"),
        (0x0C46, "", "01"),
        (0x0C47, "01", "00"),
        (0x0C55, "", "0000"),
        (0x0C56, "01", "00"),
        (0x0C55, "", "0001"),
        (0x1004, "01", "0001030100000000000000"),
        (0x0C58, "", "0000"),
        (0x0C6C, "", "000000"),
        (0x0C6D, "0100", "00"),
        (0x0C6C, "", "000100"),
        (0x1004, "01", "0001030300000000000000"),
        (0x0C56, "00", "00"),
        (0x1004, "01", "0001030200000000000000"),
        (0x0C7A, "01", "00"),
        (0x0C7B, "4000", "004000b80b"),
        (0x0C7C, "4000b80b", "004000"),
        (0x080F, "0f00", "01"),
        (0x2001, "ff1f0a0000000000", "00"),
        (0x2002, "", "001b0001"),
        (0x2060, "", "001b0001c00340"),
        (0x2003, "", "00ff79010000000000"),
        (0x2005, "c1c2c3c4c5c6", "00"),
        (0x2006, "a000a000000000000000000000 0700", "00"),
        (0x2007, "", "0000"),
        (0x200A, "00", "00"),
        (0x200B, "01600030000000", "00"),
        (0x200C, "0100", "00"),
        (0x200C, "0000", "00"),
        (0x200E, "", "00"),
        (0x200F, "", "0008"),
        (0x2010, "", "00"),
        (0x2011, "00abcdef012345", "00"),
        (0x2012, "00abcdef012345", "00"),
        (0x2015, "4000", "004000ffffffff1f"),
        (0x201C, "", "00ffffffffffff0300"),
        (0x2023, "", "001b004801"),
        (0x2024, "fb004808", "00"),
        (0x2023, "", "00fb004808"),
        (0x202A, "", "0008"),
        (0x202E, "8403", "00"),
        (0x202F, "", "001b0010271b001027"),
        (0x2030, "4000", "0040000101"),
        (0x2031, "000303", "00"),
        (0x2035, "00c1c2c3c4c5c6", "00"),
        (0x2036, "001300a00000a00000070000000000000000007f0100010000", "0000"),
        (0x2039, "0000", "00"),
        (0x203A, "", "007206"),
        (0x203B, "", "00f0"),
        (0x203C, "00", "00"),
        (0x203D, "", "00"),
        (0x2041, "0000010160003000", "00"),
        (0x2042, "010000000000", "00"),
        (0x2042, "000000000000", "00"),
        (0x204B, "", "000000"),
        (0x204E, "0000000000000001", "00"),
        (0x2074, "2001", "00"),
        (0x0402, "", "01"),
        (0x0C13, "426c756543617374657220746573740000", "00"),
        (0x0C14, "", "00426c75654361737465722074657374"),
    ];

    /// The commands the bitmap lists: (octet, bit, opcode), by the Core
    /// Specification's table of supported commands
    const ADVERTISED: &[(usize, u8, u16)] = &[
        (0, 0, 0x0401),
        (0, 1, 0x0402),
        (0, 4, 0x0405),
        (0, 5, 0x0406),
        (0, 7, 0x0408),
        (1, 0, 0x0409),
        (1, 1, 0x040A),
        (1, 2, 0x040B),
        (1, 3, 0x040C),
        (1, 4, 0x040D),
        (1, 5, 0x040E),
        (1, 6, 0x040F),
        (1, 7, 0x0411),
        (2, 0, 0x0413),
        (2, 3, 0x0419),
        (2, 4, 0x041A),
        (2, 5, 0x041B),
        (2, 6, 0x041C),
        (2, 7, 0x041D),
        (3, 0, 0x041F),
        (4, 2, 0x0803),
        (4, 3, 0x0804),
        (4, 6, 0x0807),
        (4, 7, 0x0809),
        (5, 0, 0x080B),
        (5, 1, 0x080C),
        (5, 2, 0x080D),
        (5, 6, 0x0C01),
        (5, 7, 0x0C03),
        (7, 0, 0x0C13),
        (7, 3, 0x0C16),
        (7, 5, 0x0C18),
        (7, 7, 0x0C1A),
        (8, 1, 0x0C1C),
        (8, 3, 0x0C1E),
        (8, 5, 0x0C20),
        (9, 1, 0x0C24),
        (9, 3, 0x0C26),
        (9, 4, 0x0C27),
        (9, 5, 0x0C28),
        (10, 2, 0x0C2D),
        (10, 4, 0x0C2F),
        (10, 5, 0x0C31),
        (10, 6, 0x0C33),
        (10, 7, 0x0C35),
        (11, 0, 0x0C36),
        (11, 1, 0x0C37),
        (12, 4, 0x0C42),
        (12, 5, 0x0C43),
        (12, 7, 0x0C45),
        (13, 1, 0x0C47),
        (14, 3, 0x1001),
        (14, 5, 0x1003),
        (14, 6, 0x1004),
        (14, 7, 0x1005),
        (15, 1, 0x1009),
        (15, 4, 0x1403),
        (15, 5, 0x1405),
        (17, 1, 0x0C52),
        (17, 6, 0x0C56),
        (18, 0, 0x0C58),
        (18, 7, 0x042B),
        (19, 0, 0x042C),
        (19, 1, 0x042D),
        (19, 2, 0x042E),
        (19, 3, 0x042F),
        (19, 7, 0x0433),
        (20, 3, 0x0434),
        (20, 4, 0x1408),
        (22, 2, 0x0C63),
        (24, 5, 0x0C6C),
        (24, 6, 0x0C6D),
        (25, 0, 0x2001),
        (25, 1, 0x2002),
        (25, 2, 0x2003),
        (25, 4, 0x2005),
        (25, 5, 0x2006),
        (25, 6, 0x2007),
        (25, 7, 0x2008),
        (26, 0, 0x2009),
        (26, 1, 0x200A),
        (26, 2, 0x200B),
        (26, 3, 0x200C),
        (26, 4, 0x200D),
        (26, 5, 0x200E),
        (26, 6, 0x200F),
        (26, 7, 0x2010),
        (27, 0, 0x2011),
        (27, 1, 0x2012),
        (27, 2, 0x2013),
        (27, 4, 0x2015),
        (27, 5, 0x2016),
        (27, 6, 0x2017),
        (27, 7, 0x2018),
        (28, 0, 0x2019),
        (28, 1, 0x201A),
        (28, 2, 0x201B),
        (28, 3, 0x201C),
        (32, 3, 0x0C7A),
        (32, 4, 0x0C7B),
        (32, 5, 0x0C7C),
        (33, 4, 0x2020),
        (33, 5, 0x2021),
        (33, 6, 0x2022),
        (33, 7, 0x2023),
        (34, 0, 0x2024),
        (34, 3, 0x2027),
        (34, 4, 0x2028),
        (34, 5, 0x2029),
        (34, 6, 0x202A),
        (34, 7, 0x202B),
        (35, 0, 0x202C),
        (35, 1, 0x202D),
        (35, 2, 0x202E),
        (35, 3, 0x202F),
        (35, 4, 0x2030),
        (35, 5, 0x2031),
        (35, 6, 0x2032),
        (38, 7, 0x204B),
        (39, 2, 0x204E),
        (41, 5, 0x2060),
    ];
    /// Carried out, but not listed as supported (as Bumble had it, which
    /// Windows was seen to work with), and Read Local Supported Commands,
    /// which has no bit
    const UNLISTED: &[u16] = &[
        0x0C14, 0x0C23, 0x0C2E, 0x0C55, 0x1002, 0x2035, 0x2036, 0x2039, 0x203A, 0x203B, 0x203C, 0x203D, 0x2041, 0x2042,
        0x2043, 0x2074,
    ];

    /// What Windows gets, and whether the adapter got something
    #[derive(Default)]
    struct Sinks {
        guest: Vec<Vec<u8>>,
        physical: usize,
    }

    impl Io for Sinks {
        fn physical(&mut self, _: &[u8]) {
            self.physical += 1;
        }
        fn primary(&mut self, _: &[u8]) {}
        fn guest(&mut self, p: &[u8]) {
            self.guest.push(p.to_vec());
        }
    }

    /// What Windows gets for a command, without a link: from the broker, or
    /// from the virtual controller for what the broker leaves
    fn windows_sends(op: u16) -> Vec<Vec<u8>> {
        let mut broker = Broker::new(&[], Box::new(std::time::Instant::now));
        let mut io = Sinks::default();
        let packet = cmd(op, "");
        if !broker.guest_packet(&mut io, &packet) {
            io.guest = VirtualController::default().command(&packet);
        }
        assert_eq!(io.physical, 0, "{op:04x}");
        io.guest
    }

    /// The status of the one answer to a command
    fn status(op: u16, events: &[Vec<u8>]) -> u8 {
        let [lo, hi] = op.to_le_bytes();
        let status = match events[0][..] {
            [4, 0x0E, _, 1, l, h, status, ..] if (l, h) == (lo, hi) && !STATUS_COMMANDS.contains(&op) => status,
            [4, 0x0F, 4, status, 1, l, h] if (l, h) == (lo, hi) && STATUS_COMMANDS.contains(&op) => status,
            _ => panic!("{op:04x}: {:02x?}", events[0]),
        };
        assert_eq!(events.len(), 1, "{op:04x}");
        status
    }

    #[test]
    fn the_bitmap_lists_these_commands() {
        let mut bitmap = [0u8; 64];
        for &(octet, bit, _) in ADVERTISED {
            bitmap[octet] |= 1 << bit;
        }
        assert_eq!(bitmap, SUPPORTED_COMMANDS);
    }

    #[test]
    fn listed_commands_are_known() {
        for &(_, _, op) in ADVERTISED {
            let events = windows_sends(op);
            if op == OP_HOST_COMPLETED_PACKETS {
                assert!(events.is_empty());
            } else {
                assert_ne!(status(op, &events), UNKNOWN_COMMAND, "{op:04x}");
            }
        }
        for &op in UNLISTED {
            assert_ne!(status(op, &windows_sends(op)), UNKNOWN_COMMAND, "{op:04x}");
        }
    }

    #[test]
    fn every_other_command_is_unknown() {
        for op in 0..=u16::MAX {
            if !UNLISTED.contains(&op) && !ADVERTISED.iter().any(|a| a.2 == op) {
                assert_eq!(status(op, &windows_sends(op)), UNKNOWN_COMMAND, "{op:04x}");
            }
        }
    }

    #[test]
    fn unknown_commands_get_the_answer_of_their_kind() {
        let mut c = VirtualController::default();
        // LE Set Host Channel Classification; LE Read Local P-256 Public Key
        assert_eq!(c.command(&cmd(0x2014, "ffffffff1f")), vec![hex("04 0e 04 01 14 20 01")]);
        assert_eq!(c.command(&cmd(0x2025, "")), vec![hex("04 0f 04 01 01 25 20")]);
        assert_eq!(c.command(&cmd(0xFC01, "")), vec![hex("04 0e 04 01 01 fc 01")]);
    }

    /// FIPS-197, appendix C.1, in HCI's octet order
    #[test]
    fn le_encrypt() {
        let mut c = VirtualController::default();
        let key = "0f0e0d0c0b0a09080706050403020100";
        let plain = "ffeeddccbbaa99887766554433221100";
        let want = hex("00 5ac5b47080b7cdd830047b6ad8e0c469");
        assert_eq!(c.command(&cmd(0x2017, &format!("{key}{plain}"))), vec![complete_with(0x2017, &want)]);
        assert_eq!(c.command(&cmd(0x2017, key)), vec![complete_with(0x2017, &[0x12])]);
    }

    /// What its setup needs, and Windows' controller stays without
    #[test]
    fn linux_gets_commands_of_its_own() {
        let mut windows = VirtualController::default();
        let mut linux = VirtualController { linux: true, ..Default::default() };
        let ask = |vc: &mut VirtualController, op: u16, p: &[u8]| {
            let mut packet = vec![1, op as u8, (op >> 8) as u8, p.len() as u8];
            packet.extend_from_slice(p);
            vc.command(&packet).remove(0)[6..].to_vec()
        };
        let general = GENERAL_INQUIRY;
        let write = [&[1][..], &general].concat();
        assert_eq!(ask(&mut linux, OP_READ_IAC_COUNT, &[]), [0, 1]);
        assert_eq!(ask(&mut linux, OP_READ_IAC, &[]), [&[0, 1][..], &general].concat());
        assert_eq!(ask(&mut linux, OP_WRITE_IAC, &write), [0]);
        let (ours, theirs) = (ask(&mut linux, 0x1002, &[]), ask(&mut windows, 0x1002, &[]));
        for &(op, octet, bit) in LINUX_COMMANDS {
            assert_eq!(ask(&mut windows, op, &write), [UNKNOWN_COMMAND]);
            assert_eq!((ours[1 + octet] >> bit & 1, theirs[1 + octet] >> bit & 1), (1, 0), "{op:04x}");
        }
        let differ: u32 = ours.iter().zip(&theirs).map(|(a, b)| (a ^ b).count_ones()).sum();
        assert_eq!(differ as usize, LINUX_COMMANDS.len());
    }

    /// The broker answers them only then too
    #[test]
    fn voice_commands_are_listed_only_with_voice() {
        let listed = |voice| VirtualController { voice, ..Default::default() }.supported_commands();
        let (with, without) = (listed(true), listed(false));
        for &(op, octet, bit) in VOICE_COMMANDS {
            assert_eq!((with[octet] >> bit & 1, without[octet] >> bit & 1), (1, 0), "{op:04x}");
        }
        let differ: u32 = with.iter().zip(&without).map(|(a, b)| (a ^ b).count_ones()).sum();
        assert_eq!(differ as usize, VOICE_COMMANDS.len());
        // Write Voice Setting and Write Synchronous Flow Control always were
        assert_eq!((without[9] >> 3 & 1, without[10] >> 4 & 1), (1, 1));
    }

    #[test]
    fn inquiry_scan_type() {
        let mut c = VirtualController::default();
        assert_eq!(c.command(&cmd(0x0C43, "01")), vec![complete_with(0x0C43, &[0])]);
        assert_eq!(c.command(&cmd(0x0C42, "")), vec![complete_with(0x0C42, &[0, 1])]);
        assert_eq!(c.command(&cmd(0x0C43, "02")), vec![complete_with(0x0C43, &[0x12])]);
        c.command(&cmd(OP_RESET, ""));
        assert_eq!(c.command(&cmd(0x0C42, "")), vec![complete_with(0x0C42, &[0, 0])]);
    }

    /// All that a host set is gone; what the controller is stays
    #[test]
    fn a_reset_forgets_what_the_host_set() {
        let mut c = VirtualController { linux: true, voice: true, bd_addr: Some([1; 6]), ..Default::default() };
        let mut asked = |op| c.command(&cmd(op, ""));
        let reads = [0x0C14, 0x0C23, 0x0C2E, 0x0C42, 0x0C6C, 0x1004, 0x2023];
        let before = reads.map(&mut asked);
        for (op, params) in [
            (0x0C13, "416200"),
            (0x0C24, "010203"),
            (0x0C2F, "01"),
            (0x0C43, "01"),
            (0x0C6D, "0100"),
            (0x2024, "fb004808"),
            (0x2042, "010000000000"),
        ] {
            assert_eq!(c.command(&cmd(op, params)), vec![complete_with(op, &[0])], "{op:04x}");
        }
        assert!(c.scanning && c.extended_scan);
        assert_ne!(reads.map(|op| c.command(&cmd(op, ""))), before);
        c.command(&cmd(OP_RESET, ""));
        assert_eq!(reads.map(|op| c.command(&cmd(op, ""))), before);
        assert!(!c.scanning && !c.extended_scan);
        assert!(c.linux && c.voice && c.bd_addr == Some([1; 6]));
    }

    #[test]
    fn answers_as_recorded() {
        let mut c = VirtualController::default();
        for &(op, params, ret) in RECORDED {
            let mut want = hex(ret);
            // Read Local Name pads to 248 octets
            if op == 0x0C14 {
                want.resize(249, 0);
            }
            assert_eq!(c.command(&cmd(op, params)), vec![complete_with(op, &want)], "{op:04x} {params}");
        }
    }

    #[test]
    fn scan_state_and_address() {
        let mut c = VirtualController::default();
        c.command(&cmd(0x2042, "010000000000"));
        assert!(c.scanning && c.extended_scan);
        c.command(&cmd(0x200C, "0000"));
        assert!(!c.scanning && !c.extended_scan);
        c.bd_addr = Some([1, 2, 3, 4, 5, 6]);
        assert_eq!(c.command(&cmd(0x1009, "")), vec![complete_with(0x1009, &[0, 1, 2, 3, 4, 5, 6])]);
        let a = c.command(&cmd(0x2018, "")).remove(0);
        let b = c.command(&cmd(0x2018, "")).remove(0);
        assert_eq!(a.len(), 15);
        assert_ne!(a, b);
    }

    /// Windows' periodic discovery (BthUsb event 3 payload in #983): GIAC,
    /// 10 x 1.28 s, unlimited responses
    #[test]
    fn inquiry_finds_nothing_at_once() {
        let mut c = VirtualController::default();
        assert_eq!(c.command(&cmd(0x0401, "338b9e0a00")), vec![hex("04 0f 04 00 01 01 04"), hex("04 01 01 00")]);
    }

    #[test]
    fn legacy_report() {
        let r = hex("da 0d 00 01 01 02 03 04 05 06 c6 03 02 01 06");
        assert_eq!(advertising_report(&r, false), Some(hex("04 3e 0f 02 01 00 01 01 02 03 04 05 06 03 02 01 06 c6")));
        assert_eq!(&advertising_report(&r, true).unwrap()[3..7], &hex("0d 01 13 00")[..]);
        assert_eq!(advertising_report(&r[..r.len() - 1], false), None);
    }

    #[test]
    fn extended_report() {
        let row = hex("13 00 00 06 05 04 03 02 01 01 00 ff 7f c6 00 00 00 00 00 00 00 00 00 03 02 01 06");
        let mut event = vec![4, 0x3E, (2 + row.len()) as u8, 13, 1];
        event.extend_from_slice(&row);
        let mut db = vec![0xDB, row.len() as u8];
        db.extend_from_slice(&row);
        assert_eq!(advertising_report(&db, true), Some(event));
    }
}
