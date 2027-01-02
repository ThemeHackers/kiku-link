//! An LE device behind the fake controller: it advertises, takes a link and
//! a stored key (no pairing), and has one service. Or a phone, which connects
//! to the PC.

use bt_proto::hci::status;

use super::fake::World;

/// Random static, so it is its own identity
pub const EARBUD: [u8; 6] = [0xC0, 0, 0, 0, 0, 3];
pub const EARBUD_KEY: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
pub const HANDLE: u16 = 0x40;
/// Its characteristic's value
pub const VALUE: u16 = 3;
const ATT: u16 = 4;
const SMP: u16 = 6;

/// Answers a request with any number of frames
pub type Answers = Box<dyn FnMut(&[u8]) -> Vec<Vec<u8>> + Send>;

#[derive(Default)]
pub struct Earbud {
    /// The PC is to take the link down first
    link: bool,
    /// It lost its keys
    pub forgot_key: bool,
    /// The next so many links fail to be established
    pub fails: u32,
    /// It does not answer a connection
    pub away: bool,
    /// It never answers an encryption
    pub stalls: bool,
    /// It does not advertise
    pub silent: bool,
    pub links: u32,
    pub written: Vec<u8>,
    /// The PC's answers to its requests ([`World::earbud_asks`])
    pub answers: Vec<Vec<u8>>,
    pub pairings: u32,
    /// The commands of a phone's link and streams, with their parameters
    pub commands: Vec<(u16, Vec<u8>)>,
    /// The connection updates the PC asked for: their parameters
    pub updates: Vec<Vec<u8>>,
    /// What it answers instead, and says beside that: ATT PDUs
    pub gatt: Option<Answers>,
}

fn wire() -> Vec<u8> {
    EARBUD.iter().rev().copied().collect()
}

impl World {
    fn le(&mut self, body: &[&[u8]]) {
        self.event(0x3E, &body.concat());
    }

    pub fn earbud_goes(&mut self, reason: u8) {
        if std::mem::take(&mut self.earbud.link) {
            self.event(0x05, &[0, HANDLE as u8, 0, reason]);
        }
    }

    /// It asks the PC's GATT server
    pub fn earbud_asks(&mut self, request: &[u8]) {
        self.send_to(HANDLE, ATT, request);
    }

    /// It says this on any channel
    pub fn earbud_sends(&mut self, cid: u16, payload: &[u8]) {
        self.send_to(HANDLE, cid, payload);
    }

    /// It connects to the PC, as a central
    pub fn phone_connects(&mut self) {
        self.earbud.link = true;
        self.le(&[&[1, 0, HANDLE as u8, 0, 1, 1], &wire(), &[24, 0, 0, 0, 0xF4, 1, 0]]);
    }

    /// It encrypts the link with the key of its bond: the PC is asked for it
    pub fn phone_encrypts(&mut self) {
        self.le(&[&[5, HANDLE as u8, 0], &[0; 10]]);
    }

    /// It asks for a stream
    pub fn phone_streams(&mut self, cis: u8, cig_id: u8, cis_id: u8) {
        self.le(&[&[0x1A, HANDLE as u8, 0, cis, 0, cig_id, cis_id]]);
    }

    pub fn phone_sends(&mut self, cis: u8, sequence: u8, data: &[u8]) {
        let (sdu, load) = (data.len() as u8, data.len() as u8 + 4);
        self.pc().deliver(5, &[&[cis, 0x20, load, 0, sequence, 0, sdu, 0], data].concat());
    }

    /// A command that is LE's own
    pub fn on_le_command(&mut self, opcode: u16, params: &[u8]) {
        if self.how.phone {
            self.earbud.commands.push((opcode, params.to_vec()));
        }
        match opcode {
            0x2002 => self.complete(opcode, &[0, 251, 0, 4]),
            0x2003 => self.complete(opcode, &[0, 1, 0, 0, 0, 0, 0, 0, 0]),
            0x2060 => {
                let iso = if self.how.iso_packets == 0 { 6 } else { self.how.iso_packets };
                self.complete(opcode, &[0, 251, 0, 4, 0x78, 0, iso]);
            }
            // Long Term Key Request Reply
            0x201A => {
                self.complete(opcode, &[0, HANDLE as u8, 0]);
                let key: Vec<u8> = params[2..].iter().rev().copied().collect();
                assert_eq!(key, EARBUD_KEY);
                self.event(0x08, &[0, HANDLE as u8, 0, 1]);
            }
            // Accept CIS Request: up at once
            0x2066 => {
                self.status(opcode);
                self.le(&[&[0x19, 0], params, &[0; 25]]);
            }
            // Create BIG: up at once, its streams from 0x70 on
            0x2068 => {
                self.status(opcode);
                let (big, streams) = (params[0], params[2]);
                let handles: Vec<u8> = (0..streams).flat_map(|i| [0x70 + i, 0]).collect();
                self.le(&[&[0x1B, 0, big], &[0; 6], &[2, 1, 1, 1, 1, 60, 0, 8, 0, streams], &handles]);
            }
            // Terminate BIG
            0x206A => {
                self.status(opcode);
                self.le(&[&[0x1C, params[0], status::LOCAL_HOST_TERMINATED]]);
            }
            // Scan Enable: ASCS and a name, RSSI -60
            0x200C => {
                self.complete(opcode, &[0]);
                if params[0] == 1 && !self.earbud.silent {
                    let data = [3, 3, 0x4E, 0x18, 4, 9, b'B', b'u', b'd'];
                    self.le(&[&[2, 1, 0, 1], &wire(), &[data.len() as u8], &data, &[0xC4]]);
                }
            }
            // Create Connection
            0x200D => {
                self.status(opcode);
                if self.earbud.away {
                    return;
                }
                self.earbud.link = true;
                self.earbud.links += 1;
                self.le(&[&[1, 0, HANDLE as u8, 0, 0, 1], &wire(), &[24, 0, 0, 0, 0xF4, 1, 0]]);
                if self.earbud.fails > 0 {
                    self.earbud.fails -= 1;
                    self.earbud_goes(status::FAILED_TO_BE_ESTABLISHED);
                }
            }
            // ... Cancel
            0x200E => {
                self.complete(opcode, &[0]);
                self.le(&[&[1, 2, 0, 0, 0, 1], &wire(), &[0, 0, 0, 0, 0, 0, 0]]);
            }
            // Connection Update
            0x2013 => {
                self.earbud.updates.push(params.to_vec());
                self.status(opcode);
                self.le(&[&[3, 0, HANDLE as u8, 0], &params[2..4], &[0, 0, 0xF4, 1]]);
            }
            // Enable Encryption: the key comes last, least significant first
            0x2019 => {
                self.status(opcode);
                let key: Vec<u8> = params[12..28].iter().rev().copied().collect();
                if self.earbud.stalls {
                    return;
                }
                let fits = key == EARBUD_KEY && !self.earbud.forgot_key;
                let status = if fits { 0 } else { status::PIN_OR_KEY_MISSING };
                self.event(0x08, &[status, HANDLE as u8, 0, fits.into()]);
            }
            _ => self.complete(opcode, &[0]),
        }
    }

    pub fn on_earbud_link(&mut self, opcode: u16, reason: u8) {
        self.status(opcode);
        assert!(reason != 0);
        self.earbud_goes(status::LOCAL_HOST_TERMINATED);
    }

    pub fn on_earbud_frame(&mut self, cid: u16, payload: &[u8]) {
        self.event(0x13, &[1, HANDLE as u8, 0, 1, 0]);
        if !self.earbud.link {
            return;
        }
        match cid {
            ATT if self.earbud.gatt.is_some() => {
                let said = self.earbud.gatt.as_mut().map(|gatt| gatt(payload)).unwrap_or_default();
                for pdu in said {
                    self.send_to(HANDLE, ATT, &pdu);
                }
            }
            ATT if self.how.keyboard => self.on_keyboard_att(payload),
            ATT => self.on_att(payload),
            // Pairing Request: not supported
            SMP if payload[0] == 1 => {
                self.earbud.pairings += 1;
                self.send_to(HANDLE, SMP, &[5, 5]);
            }
            _ => {}
        }
    }

    /// ASCS with one characteristic: read, write, notify
    fn on_att(&mut self, p: &[u8]) {
        // Read Response, Write Response
        if self.how.phone || matches!(p[0], 0x0B | 0x13) {
            return self.earbud.answers.push(p.to_vec());
        }
        let from = u16::from_le_bytes([p[1], *p.get(2).unwrap_or(&0)]);
        let answer: Vec<u8> = match p[0] {
            // MTU
            0x02 => vec![0x03, 23, 0],
            // Primary services
            0x10 if from <= 1 && p[5..] == [0, 0x28] => vec![0x11, 6, 1, 0, 4, 0, 0x4E, 0x18],
            // Characteristics
            0x08 if from <= 2 && p[5..] == [3, 0x28] => vec![0x09, 7, 2, 0, 0x1A, 3, 0, 0xC6, 0x2B],
            // Descriptors: its client configuration
            0x04 if from <= 4 => vec![0x05, 1, 4, 0, 2, 0x29],
            0x0A if from == VALUE => vec![0x0B, 0xAB, 0xCD],
            0x12 => {
                self.earbud.written.extend(&p[3..]);
                vec![0x13]
            }
            0x52 => return self.earbud.written.extend(&p[3..]),
            request => vec![0x01, request, p[1], p[2], 0x0A],
        };
        self.send_to(HANDLE, ATT, &answer);
        if p[0] == 0x12 && from == 4 {
            self.send_to(HANDLE, ATT, &[0x1B, VALUE as u8, 0, 0x77]);
        }
    }
}
