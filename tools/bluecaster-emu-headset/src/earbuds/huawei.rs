//! Huawei: packets of a command and parameters (number, length, value), with
//! a CRC.

use super::{Act, Earbuds, Out, Place, SERIAL_PORT, hex};
use crate::codecs::Codec;
use crate::description;

mod command {
    pub const MODEL: u16 = 0x0107;
    pub const BATTERY: u16 = 0x0108;
    pub const SET_NOISE_CONTROL: u16 = 0x2B04;
    pub const NOISE_CONTROL: u16 = 0x2B2A;
    pub const SET_DUAL_CONNECTION: u16 = 0x2B2E;
    pub const DUAL_CONNECTION: u16 = 0x2B2F;
    pub const CONNECTED_DEVICES: u16 = 0x2B31;
    pub const SET_EQUALIZER: u16 = 0x2B49;
    pub const EQUALIZER: u16 = 0x2B4A;
    pub const LOW_LATENCY: u16 = 0x2B6C;
    pub const SET_QUALITY: u16 = 0x2BA2;
    pub const QUALITY: u16 = 0x2BA3;
}

pub struct Huawei {
    rules: description::Huawei,
    quality: u8,
    /// Quality was asked for: LDAC is listed from the next connection on
    ldac: bool,
    low_latency: u8,
    /// Level and mode
    noise: [u8; 2],
    preset: u8,
    dual_connection: u8,
}

/// CRC-16/XMODEM
fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, b| {
        let start = crc ^ (u16::from(*b) << 8);
        (0..8).fold(start, |crc, _| if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 })
    })
}

fn packet(command: u16, parameters: &[(u8, &[u8])]) -> Vec<u8> {
    let mut body = command.to_be_bytes().to_vec();
    for (number, value) in parameters {
        body.extend([*number, value.len() as u8]);
        body.extend(*value);
    }
    let mut packet = vec![0x5A];
    packet.extend((body.len() as u16 + 1).to_be_bytes());
    packet.push(0);
    packet.extend(body);
    packet.extend(crc(&packet).to_be_bytes());
    packet
}

impl Huawei {
    pub fn new(rules: description::Huawei) -> Huawei {
        let quality = rules.quality.into();
        Huawei { rules, quality, ldac: false, low_latency: 0, noise: [1, 0], preset: 5, dual_connection: 1 }
    }

    /// The settings only some of them serve; None: not one of those
    fn other_setting(&mut self, command: u16, parameters: &[u8], out: &mut Out) -> Option<Vec<u8>> {
        // 100000 stands for success
        const DONE: &[(u8, &[u8])] = &[(0x7F, &[0x00, 0x01, 0x86, 0xA0])];
        // The value of the first parameter
        let value = parameters.get(2).copied();
        Some(match command {
            command::MODEL => packet(command, &[(2, &[0x01, 0x49]), (15, b"EMU00001")]),
            command::BATTERY => packet(command, &[(1, &[70]), (2, &[80, 60, 40]), (3, &[0, 1, 0])]),
            command::NOISE_CONTROL => packet(command, &[(1, &self.noise)]),
            command::SET_NOISE_CONTROL => {
                const KEEP_LEVEL: u8 = 0xFF;
                let (mode, level) = (value?, *parameters.get(3)?);
                self.noise = [if level == KEEP_LEVEL { self.noise[0] } else { level }, mode];
                out.say(format!("Huawei control: noise control mode {mode} level {}", self.noise[0]));
                packet(command, &[(2, &[0])])
            }
            command::EQUALIZER => packet(command, &[(1, &[1]), (2, &[self.preset]), (3, &[2, 3, 5, 9, 0xFF])]),
            command::SET_EQUALIZER => {
                self.preset = value?;
                packet(command, DONE)
            }
            command::SET_DUAL_CONNECTION => {
                self.dual_connection = value?;
                packet(command, DONE)
            }
            _ => return None,
        })
    }
}

impl Earbuds for Huawei {
    fn name(&self) -> &'static str {
        "Huawei"
    }

    fn place(&self) -> Place {
        match self.rules.unlisted_channel {
            Some(channel) => Place::Unlisted(channel),
            None => Place::Serial { service: SERIAL_PORT, handle: 0x0001_0002 },
        }
    }

    fn lists(&self, codec: Codec) -> Option<bool> {
        (codec == Codec::Ldac && self.ldac).then_some(true)
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        let [_, _, _, _, a, b, parameters @ .., _, _] = bytes else { return };
        let command = u16::from_be_bytes([*a, *b]);
        out.say(format!("Huawei control: {command:04X} {}", hex(parameters)));
        if self.rules.silent {
            return;
        }
        if self.rules.all_settings
            && let Some(answer) = self.other_setting(command, parameters, out)
        {
            return out.send(answer);
        }
        match (command, parameters) {
            (command::QUALITY, _) => out.send(packet(command, &[(2, &[self.quality])])),
            (command::DUAL_CONNECTION, _) => out.send(packet(command, &[(1, &[self.dual_connection])])),
            (command::LOW_LATENCY, _) => {
                if let [1, _, on, ..] = parameters {
                    self.low_latency = *on;
                }
                out.send(packet(command, &[(2, &[self.low_latency])]));
            }
            (command::CONNECTED_DEVICES, _) => {
                let device = |number: u8, address: u8, state: u8, name: &[u8]| {
                    packet(command, &[(2, &[2]), (3, &[number]), (4, &[address; 6]), (5, &[state]), (9, name)])
                };
                out.send(device(0, 0xAA, 9, b"Emulated phone"));
                out.send(device(1, 0xBB, 1, b"BlueCaster"));
            }
            (command::SET_QUALITY, [_, _, on, ..]) => {
                self.quality = *on;
                self.ldac = *on == 1 && !self.rules.no_ldac;
                if self.rules.drops_link {
                    out.acts.push(Act::Disconnect);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn ldac_comes_with_a_write() {
        let mut earbuds = Huawei::new(description::Huawei { quality: true, ..Default::default() });
        assert_eq!(earbuds.lists(Codec::Ldac), None);
        let read = tell(&mut earbuds, &packet(command::QUALITY, &[(1, &[])]));
        assert_eq!(read.lines, ["Huawei control: 2BA3 0100"]);
        assert_eq!(read.acts, [Act::Send(packet(command::QUALITY, &[(2, &[1])]))]);
        let written = tell(&mut earbuds, &packet(command::SET_QUALITY, &[(1, &[1])]));
        assert_eq!(written.lines, ["Huawei control: 2BA2 010101"]);
        assert!(written.acts.is_empty());
        assert_eq!(earbuds.lists(Codec::Ldac), Some(true));
    }

    #[test]
    fn packets_end_with_a_crc() {
        assert_eq!(crc(b"123456789"), 0x31C3);
        assert_eq!(packet(0x2BA3, &[(2, &[1])])[..9], [0x5A, 0, 6, 0, 0x2B, 0xA3, 2, 1, 1]);
    }

    #[test]
    fn other_settings_are_served_if_told_so() {
        let ask = packet(command::SET_NOISE_CONTROL, &[(1, &[1, 0xFF])]);
        assert!(tell(&mut Huawei::new(Default::default()), &ask).acts.is_empty());
        let mut all = Huawei::new(description::Huawei { all_settings: true, ..Default::default() });
        assert_eq!(tell(&mut all, &ask).lines[1], "Huawei control: noise control mode 1 level 1");
        let read = tell(&mut all, &packet(command::NOISE_CONTROL, &[]));
        assert_eq!(read.acts, [Act::Send(packet(command::NOISE_CONTROL, &[(1, &[1, 1])]))]);
    }
}
