//! vivo: game mode, on the chip maker's protocol.

use super::{Act, Earbuds, Out, Place, chip_packet, hex, long_uuid, take_chip_packet};
use crate::description;

const CHIP: u16 = 0x000A;
const VIVO: u16 = 0x001B;
const ANSWER: u16 = 0x8000;

mod command {
    pub const HANDSHAKE: u16 = 0x0300;
    pub const SET_GAME_MODE: u16 = 0x0151;
    pub const BATTERY: u16 = 0x0207;
    pub const EQUALIZER: u16 = 0x0218;
    pub const MODEL: u16 = 0x021B;
    pub const NOISE_CONTROL: u16 = 0x0230;
    pub const GAME_MODE: u16 = 0x0251;
    /// The earbuds ask for it
    pub const TIME: u16 = 0x8509;
}

pub struct Vivo {
    rules: description::Vivo,
    game_mode: u8,
    buffer: Vec<u8>,
}

impl Vivo {
    pub fn new(rules: description::Vivo) -> Vivo {
        Vivo { game_mode: rules.game_mode.into(), rules, buffer: Vec::new() }
    }

    fn on_command(&mut self, command: u16, payload: &[u8], out: &mut Out) {
        // Every answer starts with a status: 0 is success
        let answer: &[u8] = match (command, payload) {
            (command::GAME_MODE, _) => &[0, self.game_mode],
            (command::MODEL, _) => b"\0\x08DPD2327A\x07QCC3081",
            (command::NOISE_CONTROL, _) => &[0, 0, 3, 1],
            (command::BATTERY, _) => &[0, 0x53, 0x52, 0x5F, 0],
            (command::EQUALIZER, _) => &[0, 2],
            (command::SET_GAME_MODE, [on, ..]) => {
                self.game_mode = *on;
                if self.rules.advertises_le_audio && *on != 0 {
                    out.acts.push(Act::AdvertiseLeAudio);
                }
                if self.rules.drops_link {
                    return out.acts.push(Act::Disconnect);
                }
                &[0, *on]
            }
            _ => return,
        };
        out.send(chip_packet(3, VIVO, command | ANSWER, answer));
    }
}

impl Earbuds for Vivo {
    fn name(&self) -> &'static str {
        "vivo"
    }

    fn place(&self) -> Place {
        Place::Serial { service: long_uuid("00000837-D102-11E1-9B23-00025B00A5A5"), handle: 0x0001_0007 }
    }

    fn unlinked(&mut self, out: &mut Out) {
        if self.rules.forgets_game_mode && std::mem::take(&mut self.game_mode) != 0 {
            out.say("vivo control: game mode lost with the link");
        }
    }

    fn opened(&mut self, out: &mut Out) {
        self.buffer.clear();
        out.say("vivo control channel open");
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        self.buffer.extend(bytes);
        while let Some((vendor, command, payload)) = take_chip_packet(&mut self.buffer) {
            out.say(format!("vivo control: {vendor:04X}/{command:04X} {}", hex(&payload)));
            if (vendor, command) == (CHIP, command::HANDSHAKE) {
                out.send(chip_packet(4, CHIP, command | ANSWER, &[0]));
                out.send(chip_packet(3, VIVO, command::TIME, &[]));
            } else {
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
    fn game_mode_is_kept_or_lost() {
        let rules = description::Vivo { forgets_game_mode: true, advertises_le_audio: true, ..Default::default() };
        let mut earbuds = Vivo::new(rules);
        let write = chip_packet(3, VIVO, command::SET_GAME_MODE, &[1]);
        // In two pieces
        assert!(tell(&mut earbuds, &write[..5]).acts.is_empty());
        let out = tell(&mut earbuds, &write[5..]);
        assert_eq!(out.lines, ["vivo control: 001B/0151 01"]);
        assert_eq!(out.acts, [Act::AdvertiseLeAudio, Act::Send(chip_packet(3, VIVO, 0x8151, &[0, 1]))]);
        for lines in [&["vivo control: game mode lost with the link"][..], &[]] {
            let mut out = Out::default();
            earbuds.unlinked(&mut out);
            assert_eq!(out.lines, lines);
        }
    }

    #[test]
    fn they_ask_for_the_time() {
        let out = tell(&mut Vivo::new(Default::default()), &chip_packet(4, CHIP, command::HANDSHAKE, &[]));
        assert_eq!(out.acts.len(), 2);
    }
}
