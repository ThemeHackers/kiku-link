//! EarFun: the codec setting, on the chip maker's protocol.

use super::{Act, BEFORE_THE_END, Earbuds, Out, Place, SERIAL_PORT, chip_packet, hex, take_chip_packet};
use crate::codecs::Codec;
use crate::description;

const CHIP: u16 = 0x000A;
const VERSION: u8 = 4;
const ANSWER: u16 = 0x8000;

mod command {
    pub const FIRMWARE: u16 = 0x0309;
    /// Gets no answer
    pub const SET_AMBIENT: u16 = 0x0314;
    pub const AMBIENT: u16 = 0x0315;
    pub const MULTIPOINT: u16 = 0x0326;
    pub const NOISE_CANCELLING: u16 = 0x033B;
    pub const SET_CODEC: u16 = 0x032E;
    pub const CODEC: u16 = 0x032F;
}

pub struct Earfun {
    rules: description::Earfun,
    setting: u8,
    ambient: u8,
    buffer: Vec<u8>,
}

/// That of the Air Pro 4
const FIRMWARE: &[u8] = b"TW600-3091_20250919_v0.4.1";

impl Earfun {
    pub fn new(rules: description::Earfun) -> Earfun {
        Earfun { setting: rules.setting, ambient: 0, rules, buffer: Vec::new() }
    }

    fn on_command(&mut self, command: u16, payload: &[u8], out: &mut Out) {
        // Every answer starts with a status: 0 is success
        let answer = match (command, payload) {
            (command::FIRMWARE, _) if self.rules.noise_control => [&[0], FIRMWARE].concat(),
            (command::AMBIENT, _) if self.rules.noise_control => vec![0, self.ambient],
            (command::SET_AMBIENT, [setting, ..]) if self.rules.noise_control => {
                self.ambient = *setting;
                return out.say(format!("EarFun control: ambient setting {setting:02X}"));
            }
            // Strong
            (command::NOISE_CANCELLING, _) if self.rules.noise_control => vec![0, 2],
            // Off
            (command::MULTIPOINT, _) if self.rules.noise_control => vec![0, 0],
            (command::CODEC, _) => vec![0, self.setting],
            (command::SET_CODEC, [setting, ..]) => {
                self.setting = *setting;
                if self.rules.restarts {
                    out.say(format!("EarFun control: restarting for codec setting {setting:02X}"));
                    return out.acts.push(Act::RestartAfter(BEFORE_THE_END));
                }
                vec![0]
            }
            _ => return,
        };
        out.send(chip_packet(VERSION, CHIP, command | ANSWER, &answer));
    }
}

impl Earbuds for Earfun {
    fn name(&self) -> &'static str {
        "EarFun"
    }

    fn place(&self) -> Place {
        Place::Serial { service: SERIAL_PORT, handle: 0x0001_000B }
    }

    /// The setting alone decides these, whatever the description lists
    fn lists(&self, codec: Codec) -> Option<bool> {
        const APTX_ADAPTIVE: [u8; 2] = [0x03, 0x13];
        Some(match codec {
            Codec::Ldac => self.setting == 0x08 && !self.rules.no_ldac,
            Codec::Aptx => self.setting == 0x01 || APTX_ADAPTIVE.contains(&self.setting),
            Codec::AptxHd => self.setting == 0x01,
            Codec::AptxAd => APTX_ADAPTIVE.contains(&self.setting),
            _ => return None,
        })
    }

    fn opened(&mut self, out: &mut Out) {
        self.buffer.clear();
        out.say("EarFun control channel open");
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        self.buffer.extend(bytes);
        while let Some((vendor, command, payload)) = take_chip_packet(&mut self.buffer) {
            out.say(format!("EarFun control: {vendor:04X}/{command:04X} {}", hex(&payload)));
            if vendor == CHIP && !self.rules.silent {
                self.on_command(command, &payload, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn the_setting_decides_the_codecs() {
        let listed = |setting| {
            let earbuds = Earfun::new(description::Earfun { setting, ..Default::default() });
            assert_eq!(earbuds.lists(Codec::Sbc), None);
            [Codec::Ldac, Codec::Aptx, Codec::AptxHd, Codec::AptxAd].map(|c| earbuds.lists(c) == Some(true))
        };
        assert_eq!(listed(0), [false, false, false, false]);
        assert_eq!(listed(1), [false, true, true, false]);
        assert_eq!(listed(3), [false, true, false, true]);
        assert_eq!(listed(8), [true, false, false, false]);
    }

    #[test]
    fn noise_control_is_there_only_if_asked_for() {
        let read = chip_packet(VERSION, CHIP, command::AMBIENT, &[]);
        assert_eq!(tell(&mut Earfun::new(Default::default()), &read).acts, []);
        let mut earbuds = Earfun::new(description::Earfun { noise_control: true, ..Default::default() });
        let written = tell(&mut earbuds, &chip_packet(VERSION, CHIP, command::SET_AMBIENT, &[1]));
        assert_eq!((written.lines[1].as_str(), written.acts.len()), ("EarFun control: ambient setting 01", 0));
        assert_eq!(tell(&mut earbuds, &read).acts, [Act::Send(chip_packet(VERSION, CHIP, 0x8315, &[0, 1]))]);
    }

    #[test]
    fn a_write_is_answered_or_restarts_them() {
        let write = chip_packet(VERSION, CHIP, command::SET_CODEC, &[8]);
        let out = tell(&mut Earfun::new(Default::default()), &write);
        assert_eq!(out.lines, ["EarFun control: 000A/032E 08"]);
        assert_eq!(out.acts, [Act::Send(chip_packet(VERSION, CHIP, 0x832E, &[0]))]);
        let mut earbuds = Earfun::new(description::Earfun { restarts: true, ..Default::default() });
        assert_eq!(tell(&mut earbuds, &write).acts, [Act::RestartAfter(BEFORE_THE_END)]);
    }
}
