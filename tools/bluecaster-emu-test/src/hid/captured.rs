//! What BlueCaster's own HCI capture shows of a keyboard. "Sent" is what
//! BlueCaster sent.

use std::collections::BTreeMap;

use crate::pklg::{self, ACL_RECEIVED, ACL_SENT, COMMAND, EVENT};

pub const CONTROL_PSM: u16 = 0x0011;
pub const INTERRUPT_PSM: u16 = 0x0013;

/// How a channel request ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Unanswered,
    Result(u16),
    /// Its link was fine, but the other side ended it before a result
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    /// BlueCaster asked for it
    pub by_bluecaster: bool,
    pub end: End,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The start of each L2CAP packet: whether it was sent, its channel and
/// what is in it. Those that matter here fit into one HCI packet
fn l2cap(capture: &[u8]) -> Vec<(bool, u16, &[u8])> {
    let packet = |r: &pklg::Record<'_>| r.kind == ACL_SENT || r.kind == ACL_RECEIVED;
    let records = pklg::records(capture).into_iter().filter(packet);
    records
        .filter_map(|r| {
            const CONTINUATION: u16 = 1;
            let first = u16_at(r.packet, 0)? >> 12 & 3 != CONTINUATION;
            let content = r.packet.get(8..).filter(|_| first)?;
            Some((r.kind == ACL_SENT, u16_at(r.packet, 6)?, content))
        })
        .collect()
}

/// The classic HID channels by PSM, the last request for each
pub fn channels(capture: &[u8]) -> BTreeMap<u16, Channel> {
    const SIGNALLING: u16 = 1;
    const CONNECTION_REQUEST: u8 = 2;
    const CONNECTION_RESPONSE: u8 = 3;
    const DISCONNECTION_REQUEST: u8 = 6;
    const PENDING: u16 = 1;
    // By who asked, and the asker's channel number
    let mut asked: Vec<((bool, u16), u16, End)> = Vec::new();
    for (sent, channel, mut content) in l2cap(capture) {
        while let (SIGNALLING, Some(length)) = (channel, u16_at(content, 2)) {
            let Some((command, rest)) = content.split_at_checked(4 + usize::from(length)) else { break };
            content = rest;
            let (code, data) = (command[0], &command[4..]);
            let (Some(a), Some(b)) = (u16_at(data, 0), u16_at(data, 2)) else { continue };
            let find = |asked: &mut Vec<((bool, u16), u16, End)>, key| asked.iter().rposition(|(k, ..)| *k == key);
            if code == CONNECTION_REQUEST && [CONTROL_PSM, INTERRUPT_PSM].contains(&a) {
                asked.push(((sent, b), a, End::Unanswered));
            } else if code == CONNECTION_RESPONSE
                && let Some(result) = u16_at(data, 4)
            {
                // The number of the asker comes second. BTstack swaps the two
                // when it refuses a PSM it does not know
                let place = find(&mut asked, (!sent, b)).or_else(|| find(&mut asked, (!sent, a)));
                if let Some(place) = place {
                    asked[place].2 = End::Result(result);
                }
            } else if code == DISCONNECTION_REQUEST
                && let Some(place) = find(&mut asked, (!sent, a))
                && matches!(asked[place].2, End::Unanswered | End::Result(PENDING))
            {
                asked[place].2 = End::Closed;
            }
        }
    }
    asked.into_iter().map(|((by_bluecaster, _), psm, end)| (psm, Channel { by_bluecaster, end })).collect()
}

/// Input reports that came in on classic channels
pub fn input_reports(capture: &[u8]) -> usize {
    const FIRST_DYNAMIC: u16 = 0x40;
    const DATA_INPUT: u8 = 0xA1;
    let input = |(sent, channel, content): &(bool, u16, &[u8])| {
        !sent && *channel >= FIRST_DYNAMIC && content.first() == Some(&DATA_INPUT)
    };
    l2cap(capture).iter().filter(|p| input(p)).count()
}

/// What happened over LE
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Le {
    pub connections: usize,
    /// Pairing Requests that BlueCaster sent
    pub pairing_requests: usize,
    pub encryptions: usize,
    /// Notifications turned on
    pub subscriptions: usize,
}

pub fn le(capture: &[u8]) -> Le {
    const LE_ENABLE_ENCRYPTION: u16 = 0x2019;
    let mut found = Le::default();
    for record in pklg::records(capture) {
        match (record.kind, record.packet) {
            (COMMAND, packet) => found.encryptions += usize::from(u16_at(packet, 0) == Some(LE_ENABLE_ENCRYPTION)),
            // LE (Enhanced) Connection Complete
            (EVENT, [0x3E, _, 0x01 | 0x0A, 0, ..]) => found.connections += 1,
            _ => {}
        }
    }
    for (sent, channel, content) in l2cap(capture) {
        match (sent, channel, content) {
            // SMP: Pairing Request
            (true, 6, [1, ..]) => found.pairing_requests += 1,
            // ATT: Write Request of "notifications on"
            (true, 4, [0x12, _, _, 1, 0]) => found.subscriptions += 1,
            _ => {}
        }
    }
    found
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn record(kind: u8, packet: &[u8]) -> Vec<u8> {
        [&(packet.len() as u32 + 9).to_be_bytes()[..], &[0; 8], &[kind], packet].concat()
    }

    /// An L2CAP packet, sent or received
    pub fn packet(sent: bool, channel: u16, content: &[u8]) -> Vec<u8> {
        let length = content.len() as u16;
        let header = [0x2001, length + 4, length, channel].map(u16::to_le_bytes).concat();
        record(if sent { ACL_SENT } else { ACL_RECEIVED }, &[&header, content].concat())
    }

    pub fn signal(sent: bool, code: u8, values: &[u16]) -> Vec<u8> {
        let data: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        packet(sent, 1, &[&[code, 1, data.len() as u8, 0], &data[..]].concat())
    }

    #[test]
    fn channels_have_the_end_their_requests_had() {
        let capture = [
            signal(false, 2, &[CONTROL_PSM, 0x50]),
            signal(true, 3, &[0x40, 0x50, 1, 0]),
            signal(true, 3, &[0x40, 0x50, 0, 0]),
            signal(true, 2, &[INTERRUPT_PSM, 0x41]),
        ];
        let got = channels(&capture.concat());
        assert_eq!(got[&CONTROL_PSM], Channel { by_bluecaster: false, end: End::Result(0) });
        assert_eq!(got[&INTERRUPT_PSM], Channel { by_bluecaster: true, end: End::Unanswered });
        // Swapped numbers, and a request declined by closing it
        let refused = [signal(false, 2, &[CONTROL_PSM, 0x50]), signal(true, 3, &[0x50, 0, 2, 0])].concat();
        assert_eq!(channels(&refused)[&CONTROL_PSM].end, End::Result(2));
        let closed = [
            signal(false, 2, &[CONTROL_PSM, 0x50]),
            signal(true, 3, &[0x40, 0x50, 1, 0]),
            signal(true, 6, &[0x50, 0x40]),
        ];
        assert_eq!(channels(&closed.concat())[&CONTROL_PSM].end, End::Closed);
    }

    #[test]
    fn le_steps_are_counted() {
        let capture = [
            record(EVENT, &[0x3E, 19, 1, 0, 1, 0]),
            record(EVENT, &[0x3E, 19, 1, 2, 1, 0]),
            packet(true, 6, &[1, 4, 0, 13]),
            packet(false, 6, &[1, 4, 0, 13]),
            record(COMMAND, &[0x19, 0x20, 28]),
            packet(true, 4, &[0x12, 9, 0, 1, 0]),
            packet(true, 4, &[0x12, 9, 0, 0, 0]),
        ];
        let expected = Le { connections: 1, pairing_requests: 1, encryptions: 1, subscriptions: 1 };
        assert_eq!(le(&capture.concat()), expected);
        assert_eq!(input_reports(&[packet(false, 0x41, &[0xA1, 3, 0]), packet(false, 0x41, &[0xA2])].concat()), 1);
    }
}
