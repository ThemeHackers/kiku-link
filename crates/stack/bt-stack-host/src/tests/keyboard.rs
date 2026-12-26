//! The headphones and the earbud as keyboards ([`Behaviour::keyboard`](super::fake::Behaviour)):
//! the report descriptor in the service record and over GATT, the reports,
//! and what they get

use bt_proto::sdp::{Element, attribute};

use super::earbud::HANDLE;
use super::fake::World;

pub const CONTROL: u16 = 0x11;
pub const INTERRUPT: u16 = 0x13;
/// Handles of the earbud's: the Report Map, the keys, the lights
pub const MAP: u16 = 3;
pub const KEYS: u16 = 5;
pub const LIGHTS: u16 = 9;
const ATT: u16 = 4;

/// Eight modifiers, a reserved byte, five lights and six keys
pub const DESCRIPTOR: [u8; 63] = [
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95,
    0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05,
    0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07, 0x19,
    0x00, 0x29, 0x65, 0x81, 0x00, 0xC0,
];
/// "a" is held; nothing is
pub const A_DOWN: [u8; 8] = [0, 0, 4, 0, 0, 0, 0, 0];
pub const ALL_UP: [u8; 8] = [0; 8];

impl World {
    pub fn hid_record(&self) -> Vec<Element> {
        if !self.how.keyboard {
            return vec![];
        }
        let descriptor = Element::Sequence(vec![Element::U8(0x22), Element::Text(DESCRIPTOR.to_vec())]);
        vec![Element::U16(attribute::HID_DESCRIPTOR_LIST), Element::Sequence(vec![descriptor])]
    }

    pub fn types(&mut self, report: [u8; 8]) {
        self.send(self.channel_to(INTERRUPT), &[&[0xA1][..], &report].concat());
    }

    pub fn types_over_le(&mut self, report: [u8; 8]) {
        self.send_to(HANDLE, ATT, &[&[0x1B, KEYS as u8, 0][..], &report].concat());
    }

    /// HID over GATT: 2 and 3 the Report Map; 4 to 7 the keys, their client
    /// configuration and Report Reference; 8 to 10 the lights and theirs
    pub fn on_keyboard_att(&mut self, p: &[u8]) {
        let from = u16::from_le_bytes([p[1], *p.get(2).unwrap_or(&0)]);
        let answer: Vec<u8> = match p[0] {
            0x02 => vec![0x03, 23, 0],
            0x10 if from <= 1 && p[5..] == [0, 0x28] => vec![0x11, 6, 1, 0, 10, 0, 0x12, 0x18],
            0x08 if from <= 2 && p[5..] == [3, 0x28] => {
                vec![0x09, 7, 2, 0, 0x02, 3, 0, 0x4B, 0x2A, 4, 0, 0x12, 5, 0, 0x4D, 0x2A]
            }
            0x08 if from <= 8 && p[5..] == [3, 0x28] => vec![0x09, 7, 8, 0, 0x0E, 9, 0, 0x4D, 0x2A],
            0x08 if from <= 7 && p[5..] == [8, 0x29] => vec![0x09, 4, 7, 0, 0, 1, 10, 0, 0, 2],
            0x04 if from <= 6 => vec![0x05, 1, 6, 0, 2, 0x29, 7, 0, 8, 0x29],
            0x04 if from == 7 => vec![0x05, 1, 7, 0, 8, 0x29],
            0x04 if from == 10 => vec![0x05, 1, 10, 0, 8, 0x29],
            0x0A if from == MAP => [&[0x0B][..], &DESCRIPTOR[..22]].concat(),
            0x0C if from == MAP => {
                let at = usize::from(p[3]);
                [&[0x0D][..], &DESCRIPTOR[at..DESCRIPTOR.len().min(at + 22)]].concat()
            }
            0x12 => {
                self.earbud.written.extend(&p[1..]);
                vec![0x13]
            }
            0x52 => return self.earbud.written.extend(&p[1..]),
            request => vec![0x01, request, p[1], p[2], 0x0A],
        };
        self.send_to(HANDLE, ATT, &answer);
    }
}
