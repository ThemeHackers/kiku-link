//! Sony's setting for the LE Audio link: high reliability or low latency,
//! over a service of its own. A change ends the link.

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::{Host, Uuid};

const SERVICE: u128 = 0x5B833E20_6BC7_4802_8E9A_723CECA4BD8F;
/// Of nobody: only what they allow tells them
const COMMAND: u128 = 0x5B833E21_6BC7_4802_8E9A_723CECA4BD8F;
const ANSWER: u128 = 0x5B833E22_6BC7_4802_8E9A_723CECA4BD8F;

const START: u8 = 0x3E;
const END: u8 = 0x3C;
const ESCAPE: u8 = 0x3D;
/// Cleared in an escaped byte
const ESCAPED: u8 = 0x10;
/// Types of frames; the setting's commands are of the second type
const ACK: u8 = 0x01;
const FIRST: u8 = 0x0C;
const SECOND: u8 = 0x0E;

/// What fits into a notification of the smallest ATT packets
const PIECE: usize = 20;

pub struct Quality {
    command: u16,
    answer: u16,
    /// 0: high reliability, 2: low latency
    mode: u8,
    buffer: Vec<u8>,
    /// The bit of this side's next command
    sequence: u8,
}

fn frame(kind: u8, sequence: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = [&[kind, sequence][..], &(payload.len() as u32).to_be_bytes(), payload].concat();
    body.push(body.iter().fold(0, |sum, b| sum.wrapping_add(*b)));
    let escape = |b: u8| if matches!(b, START | END | ESCAPE) { vec![ESCAPE, b & !ESCAPED] } else { vec![b] };
    [&[START][..], &body.into_iter().flat_map(escape).collect::<Vec<_>>(), &[END]].concat()
}

/// Type, sequence bit and payload of what is between the markers
fn unframe(escaped: &[u8]) -> Option<(u8, u8, Vec<u8>)> {
    let (mut body, mut bytes) = (Vec::new(), escaped.iter());
    while let Some(&b) = bytes.next() {
        body.push(if b == ESCAPE { bytes.next()? | ESCAPED } else { b });
    }
    let (sum, body) = body.split_last()?;
    let right = body.len() >= 6 && body.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == *sum;
    right.then(|| (body[0], body[1], body[6..].to_vec()))
}

impl Quality {
    pub fn offer(host: &mut Host, mode: u8) -> Quality {
        let value = |uuid: u128, properties| Characteristic::<Uuid> {
            uuid: uuid.into(),
            properties,
            protected: true,
            value: Vec::new(),
            descriptors: Vec::new(),
        };
        let characteristics = vec![value(COMMAND, property::WRITE_WITHOUT_RESPONSE), value(ANSWER, property::NOTIFY)];
        let handles = host.add_long_service(Service { uuid: SERVICE.into(), characteristics });
        Quality { command: handles[0], answer: handles[1], mode, buffer: Vec::new(), sequence: 0 }
    }

    pub fn disconnected(&mut self) {
        self.buffer.clear();
        self.sequence = 0;
    }

    /// The answer to a command, and whether it is a change
    fn answer(&mut self, kind: u8, payload: &[u8]) -> Option<(Vec<u8>, bool)> {
        Some(match (kind, payload) {
            (FIRST, [0, 0]) => (vec![1, 0, 3, 0, 0, 0, 0, 0], false),
            (SECOND, [6, 0]) => (vec![7, 0, 3, 0x44, 0x0A, 0x60, 0xFF, 0x62, 0x06], false),
            (SECOND, [0x60, 2]) => (vec![0x61, 2, 2, 0, 2], false),
            (SECOND, [0x66, 2]) => (vec![0x67, 2, self.mode], false),
            (SECOND, [0x68, 2, mode @ (0 | 2)]) => {
                self.mode = *mode;
                (vec![0x69, 2, *mode, 0], true)
            }
            _ => return None,
        })
    }

    /// A write to a characteristic: what there is to say, and whether the
    /// link is to end now
    pub fn write(&mut self, host: &mut Host, link: u16, handle: u16, value: &[u8]) -> (Vec<String>, bool) {
        let (mut lines, mut ends) = (Vec::new(), false);
        if handle != self.command {
            return (lines, ends);
        }
        self.buffer.extend(value);
        while let Some(end) = self.buffer.iter().position(|b| *b == END) {
            let bytes: Vec<u8> = self.buffer.drain(..=end).collect();
            let Some((kind, sequence, payload)) = bytes[..end].strip_prefix(&[START]).and_then(unframe) else {
                lines.push("problem: not a frame of Sony's".into());
                continue;
            };
            if kind == ACK {
                continue;
            }
            host.notify(link, self.answer, &frame(ACK, 1 - (sequence & 1), &[]));
            let Some((answer, change)) = self.answer(kind, &payload) else {
                lines.push(format!("problem: unknown command {kind:02x} {payload:02x?} of Sony's"));
                continue;
            };
            for piece in frame(kind, self.sequence, &answer).chunks(PIECE) {
                host.notify(link, self.answer, piece);
            }
            self.sequence ^= 1;
            if change {
                lines.push(format!("connection quality {}", self.mode));
                ends = true;
            }
        }
        (lines, ends)
    }
}
