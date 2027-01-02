//! TOZO's earbuds: noise control over LE (GATT service B610). No Bluetooth
//! here: what is written comes in, answers and lines go out.
//!
//! They answer what BlueCaster's tests need, and nothing more.

use bluecaster_emu_host::data::{self, FLAGS};
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::{Address, Advertising, OwnAddress};

const SERVICE: u16 = 0xB610;
const COMMANDS: u16 = 0xB611;
const ANSWERS: u16 = 0xB612;

const READ: u8 = 0x00;
const WRITE: u8 = 0x10;
const NOTICE: u8 = 0x20;

const BATTERIES: u8 = 0x02;
const GAINS: u8 = 0x0B;
const MODE: u8 = 0x30;
/// Each mode but "off" has a switch of its own: its number and the mode
const SWITCHES: [(u8, u8); 5] = [(0x04, 1), (0x05, 2), (0x07, 3), (0x08, 4), (0x11, 6)];
/// Multipoint and LDAC: with a write of these the link ends
const DROPS_LINK: [u8; 2] = [0x25, 0x29];

#[derive(Debug, Default)]
pub struct Tozo {
    mode: u8,
    gains: [u8; 10],
}

/// What a write leads to
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub lines: Vec<String>,
    pub answer: Option<Vec<u8>>,
    /// This noise mode is on a moment later
    pub mode: Option<u8>,
    pub drops_link: bool,
}

/// The service: the characteristics are commands and answers, in this order
pub fn service() -> Service {
    let characteristic = |uuid, properties| Characteristic {
        uuid,
        properties,
        protected: false,
        value: Vec::new(),
        descriptors: Vec::new(),
    };
    let commands = characteristic(COMMANDS, property::WRITE_WITHOUT_RESPONSE);
    Service { uuid: SERVICE, characteristics: vec![commands, characteristic(ANSWERS, property::NOTIFY)] }
}

/// Their address and a mark of the model, and no name
pub fn advertising(own: Address) -> Advertising {
    const DISCOVERABLE: u8 = 0x06;
    const MANUFACTURER: u8 = 0xFF;
    let mut address = own.bytes;
    address.reverse();
    let told = [&address[..], &[0x16], b"WR", &[0x0E]].concat();
    let data = [data::field(FLAGS, &[DISCOVERABLE]), data::field(MANUFACTURER, &told)].concat();
    Advertising { own: OwnAddress::Public, data, scan_response: Vec::new() }
}

fn frame(operation: u8, id: u8, payload: &[u8]) -> Vec<u8> {
    let sum = payload.iter().fold(0_u8, |sum, b| sum.wrapping_add(*b));
    [&[operation, id, payload.len() as u8], payload, &[sum]].concat()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

impl Tozo {
    /// What they tell unasked once someone listens
    pub fn burst(&self) -> [Vec<u8>; 4] {
        let mode = frame(READ, MODE, &[self.mode]);
        [mode.clone(), frame(READ, BATTERIES, &[100, 100]), frame(NOTICE, 0x0D, &[1, 3]), mode]
    }

    fn value(&self, id: u8) -> Vec<u8> {
        const FREQUENCIES: [u8; 10] = [0x05, 0x06, 0x07, 0x08, 0x0A, 0x0C, 0x0E, 0x10, 0x12, 0x14];
        match (id, SWITCHES.iter().find(|(switch, _)| *switch == id)) {
            (MODE, _) => vec![self.mode],
            (_, Some((_, mode))) => vec![u8::from(self.mode == *mode)],
            (GAINS, _) => [self.gains, FREQUENCIES].concat(),
            _ => vec![0xFF],
        }
    }

    pub fn set_mode(&mut self, mode: u8) -> String {
        self.mode = mode;
        format!("TOZO control: noise mode {mode}")
    }

    pub fn written(&mut self, value: &[u8]) -> Out {
        let mut out = Out::default();
        let whole = match value {
            [operation, id, _, payload @ .., _] if frame(*operation, *id, payload) == value => {
                Some((*operation, *id, payload))
            }
            _ => None,
        };
        let Some((operation, id, payload)) = whole else {
            out.lines.push(format!("TOZO control: broken frame {}", hex(value)));
            return out;
        };
        match operation {
            READ => {
                out.lines.push(format!("TOZO control: read {id:02X}"));
                out.answer = Some(frame(READ, id, &self.value(id)));
            }
            WRITE => {
                out.lines.push(format!("TOZO control: write {id:02X} {}", hex(payload)));
                if DROPS_LINK.contains(&id) {
                    out.lines.push("TOZO control: a write that drops the LE link".into());
                    out.drops_link = true;
                    return out;
                }
                out.answer = Some(frame(WRITE, id, &[0]));
                let switch = SWITCHES.iter().find(|(switch, _)| *switch == id);
                match (switch, payload) {
                    (Some((_, mode)), [1]) => out.mode = Some(*mode),
                    (Some(_), [0]) => out.mode = Some(0),
                    (None, [gains @ .., _]) if id == GAINS && payload.len() == 21 => {
                        self.gains.copy_from_slice(&gains[..10]);
                    }
                    _ => {}
                }
            }
            _ => out.lines.push(format!("TOZO control: op {operation:02X} not known")),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_is_written_and_read_back() {
        let mut earbuds = Tozo::default();
        let out = earbuds.written(&[0x10, 0x04, 1, 1, 1]);
        assert_eq!(out.lines, ["TOZO control: write 04 01"]);
        assert_eq!((out.answer, out.mode), (Some(vec![0x10, 0x04, 1, 0, 0]), Some(1)));
        let read = |e: &mut Tozo| e.written(&[0, MODE, 0, 0]).answer;
        assert_eq!(read(&mut earbuds), Some(vec![0, MODE, 1, 0, 0]), "not at once");
        assert_eq!(earbuds.set_mode(1), "TOZO control: noise mode 1");
        assert_eq!(read(&mut earbuds), Some(vec![0, MODE, 1, 1, 1]));
        assert_eq!(earbuds.burst()[0], [0, MODE, 1, 1, 1]);
    }

    #[test]
    fn what_real_ones_do_not_take() {
        let mut earbuds = Tozo::default();
        assert!(earbuds.written(&[0x10, 0x29, 1, 1, 1]).drops_link);
        for broken in [&[0x10, 0x04, 1, 1, 2][..], &[0x10, 4, 2, 1, 1], &[0, 1]] {
            assert!(earbuds.written(broken).lines[0].contains("broken frame"), "{broken:?}");
        }
        assert_eq!(earbuds.written(&[0x30, 4, 0, 0]).lines, ["TOZO control: op 30 not known"]);
    }

    #[test]
    fn they_tell_their_address() {
        let own = Address::public([0x94, 0x4B, 0xF8, 0, 0, 2]);
        let data = advertising(own).data;
        assert_eq!(data, [2, 1, 6, 11, 0xFF, 2, 0, 0, 0xF8, 0x4B, 0x94, 0x16, b'W', b'R', 0x0E]);
    }
}
