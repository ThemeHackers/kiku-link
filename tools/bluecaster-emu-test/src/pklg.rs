//! Reads HCI captures in the PacketLogger format (`.pklg`), as BlueCaster
//! and the emulated devices write them. The format is simple enough to read
//! here: 4 bytes length, 8 bytes time, 1 byte type, then the packet, all
//! numbers with the highest byte first.

use std::collections::BTreeMap;
use std::path::Path;

/// The packet types of a capture. "Sent" is from the host to its adapter
pub const COMMAND: u8 = 0x00;
pub const EVENT: u8 = 0x01;
pub const ACL_SENT: u8 = 0x02;
pub const ACL_RECEIVED: u8 = 0x03;
pub const VOICE_SENT: u8 = 0x08;
pub const VOICE_RECEIVED: u8 = 0x09;

/// Time and type, before the packet
const HEADER: usize = 9;
const LENGTH: usize = 4;

/// One packet of a capture
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Record<'a> {
    /// Seconds since 1970
    pub time: f64,
    pub kind: u8,
    pub packet: &'a [u8],
    /// The whole record, to write it into another capture
    pub raw: &'a [u8],
}

fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |n, &b| n << 8 | u32::from(b))
}

/// The records of a capture. One cut short at the end, by a program that was
/// stopped, is left out
pub fn records(capture: &[u8]) -> Vec<Record<'_>> {
    let mut found = Vec::new();
    let mut rest = capture;
    while rest.len() >= LENGTH + HEADER {
        let length = number(&rest[..LENGTH]) as usize;
        if length < HEADER || rest.len() < LENGTH + length {
            break;
        }
        let (raw, after) = rest.split_at(LENGTH + length);
        found.push(Record {
            time: f64::from(number(&raw[4..8])) + f64::from(number(&raw[8..12])) / 1e6,
            kind: raw[12],
            packet: &raw[LENGTH + HEADER..],
            raw,
        });
        rest = after;
    }
    found
}

/// How many records of each type a capture has; none without a file
pub fn counts(path: &Path) -> BTreeMap<u8, usize> {
    let mut counts = BTreeMap::new();
    for record in records(&std::fs::read(path).unwrap_or_default()) {
        *counts.entry(record.kind).or_default() += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(seconds: u32, kind: u8, packet: &[u8]) -> Vec<u8> {
        let mut out = (packet.len() as u32 + 9).to_be_bytes().to_vec();
        out.extend(seconds.to_be_bytes());
        out.extend(500_000u32.to_be_bytes());
        out.push(kind);
        out.extend(packet);
        out
    }

    #[test]
    fn records_are_read_up_to_one_cut_short() {
        let mut capture = [record(7, COMMAND, &[3, 12, 0]), record(8, EVENT, &[])].concat();
        capture.extend(&record(9, ACL_SENT, &[1; 20])[..25]);
        let found = records(&capture);
        assert_eq!(found.iter().map(|r| (r.time, r.kind)).collect::<Vec<_>>(), [(7.5, COMMAND), (8.5, EVENT)]);
        assert_eq!(found[0].packet, [3, 12, 0]);
        assert_eq!(found[1].raw, record(8, EVENT, &[]));
        assert!(records(&[0; 40]).is_empty(), "a length below the header's");
    }
}
