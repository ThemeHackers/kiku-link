//! Soundcore: packets with a sum. The models tell their LDAC setting in
//! different places.

use std::time::Duration;

use super::{Act, Earbuds, Out, Place, hex, long_uuid, sum};
use crate::codecs::Codec;
use crate::description::{self, SoundcoreModel};

const FROM_HOST: [u8; 5] = [0x08, 0xEE, 0, 0, 0];
/// The last byte: done, or refused
const DONE: [u8; 5] = [0x09, 0xFF, 0, 0, 1];
const REFUSED: [u8; 5] = [0x09, 0xFF, 0, 0, 0];
/// Header, command, length and sum
const FRAME: usize = 10;

mod command {
    pub const STATE: [u8; 2] = [0x01, 0x01];
    pub const LDAC: [u8; 2] = [0x01, 0x7F];
    pub const SET_LDAC: [u8; 2] = [0x01, 0xFF];
}

pub struct Soundcore {
    rules: description::Soundcore,
    ldac: u8,
    buffer: Vec<u8>,
}

fn packet(header: [u8; 5], command: [u8; 2], body: &[u8]) -> Vec<u8> {
    let length = (FRAME + body.len()) as u16;
    let mut packet = [&header[..], &command, &length.to_le_bytes(), body].concat();
    packet.push(sum(&packet));
    packet
}

impl Soundcore {
    pub fn new(rules: description::Soundcore) -> Soundcore {
        Soundcore { ldac: rules.ldac.into(), rules, buffer: Vec::new() }
    }

    fn digits(&self) -> &'static str {
        match self.rules.model {
            SoundcoreModel::B3947 => "3947",
            SoundcoreModel::B3035 => "3035",
            SoundcoreModel::B3959 => "3959",
            SoundcoreModel::B3999 => "3999",
        }
    }

    /// The state of everything, whose places differ from model to model
    fn state(&self) -> Vec<u8> {
        let serial = [self.digits().as_bytes(), b"ABCDEF012345"].concat();
        let long = [&[0, 1, 3, 4, 0, 0], &b"01.2301.23"[..], &serial].concat();
        // A length in front of the sound mode says where that is
        match self.rules.model {
            SoundcoreModel::B3035 => {
                let mut state = [&[4, 0xFF], &b"01.23"[..], &serial].concat();
                state.resize(95, 0);
                (state[65], state[81]) = (4, self.ldac);
                state
            }
            SoundcoreModel::B3959 => {
                let mut state = long;
                state.resize(91, 0);
                state[54] = 10;
                state
            }
            SoundcoreModel::B3947 | SoundcoreModel::B3999 => [long, vec![0; 20]].concat(),
        }
    }

    fn on_command(&mut self, command: [u8; 2], body: &[u8], out: &mut Out) {
        let tells_ldac = self.rules.model == SoundcoreModel::B3947;
        match (command, body) {
            (command::STATE, _) => out.send(packet(DONE, command, &self.state())),
            (command::LDAC, _) if self.rules.refuses_read => out.send(packet(REFUSED, command, &[])),
            (command::LDAC, _) if tells_ldac => out.send(packet(DONE, command, &[self.ldac])),
            (command::SET_LDAC, [on]) => {
                self.ldac = *on;
                if self.rules.restarts {
                    // The link ends before an answer
                    out.say(format!("Soundcore control: restarting for LDAC {on}"));
                    return out.acts.push(Act::RestartAfter(Duration::ZERO));
                }
                out.send(packet(DONE, command, &[]));
                if tells_ldac {
                    out.send(packet(DONE, command::LDAC, &[*on]));
                }
            }
            _ => {}
        }
    }
}

impl Earbuds for Soundcore {
    fn name(&self) -> &'static str {
        "Soundcore"
    }

    fn place(&self) -> Place {
        let service = format!("0CF12D31-FAC3-4553-BD80-D6832E7B{}", self.digits());
        Place::Serial { service: long_uuid(&service), handle: 0x0001_000A }
    }

    fn lists(&self, codec: Codec) -> Option<bool> {
        (codec == Codec::Ldac && self.ldac == 1 && !self.rules.no_ldac).then_some(true)
    }

    fn opened(&mut self, out: &mut Out) {
        self.buffer.clear();
        out.say("Soundcore control channel open");
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        self.buffer.extend(bytes);
        while let &[_, _, _, _, _, a, b, c, d, _, ..] = self.buffer.as_slice() {
            let length = usize::from(u16::from_le_bytes([c, d]));
            if !self.buffer.starts_with(&FROM_HOST) || length < FRAME {
                out.say("Soundcore control: broken packet");
                return self.buffer.clear();
            }
            if self.buffer.len() < length {
                return;
            }
            let packet: Vec<u8> = self.buffer.drain(..length).collect();
            if sum(&packet[..length - 1]) != packet[length - 1] {
                out.say("Soundcore control: broken packet");
                continue;
            }
            let (command, body) = ([a, b], &packet[FRAME - 1..length - 1]);
            out.say(format!("Soundcore control: {} {}", hex(&command), hex(body)));
            if !self.rules.silent {
                self.on_command(command, body, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn ldac_is_written_and_told() {
        let mut earbuds = Soundcore::new(Default::default());
        let out = tell(&mut earbuds, &packet(FROM_HOST, command::SET_LDAC, &[1]));
        assert_eq!(out.lines, ["Soundcore control: 01ff 01"]);
        let answers = [packet(DONE, command::SET_LDAC, &[]), packet(DONE, command::LDAC, &[1])];
        assert_eq!(out.acts, answers.map(Act::Send));
        assert_eq!(earbuds.lists(Codec::Ldac), Some(true));
    }

    #[test]
    fn models_differ() {
        let ask = |model, command| {
            let mut earbuds = Soundcore::new(description::Soundcore { model, ldac: true, ..Default::default() });
            tell(&mut earbuds, &packet(FROM_HOST, command, &[])).acts
        };
        assert_eq!(ask(SoundcoreModel::B3035, command::LDAC), []);
        let [Act::Send(state)] = &ask(SoundcoreModel::B3035, command::STATE)[..] else { panic!("no state") };
        assert_eq!((state.len(), state[9 + 81]), (95 + FRAME, 1));
        let [Act::Send(state)] = &ask(SoundcoreModel::B3959, command::STATE)[..] else { panic!("no state") };
        assert_eq!((state.len(), state[9 + 54]), (91 + FRAME, 10));
    }

    #[test]
    fn broken_packets_are_told() {
        let mut earbuds = Soundcore::new(description::Soundcore { restarts: true, ..Default::default() });
        let mut wrong = packet(FROM_HOST, command::STATE, &[]);
        wrong[9] ^= 1;
        assert_eq!(tell(&mut earbuds, &wrong).lines, ["Soundcore control: broken packet"]);
        assert_eq!(tell(&mut earbuds, &[7; 10]).lines, ["Soundcore control: broken packet"]);
        let write = packet(FROM_HOST, command::SET_LDAC, &[1]);
        assert_eq!(tell(&mut earbuds, &write).acts, [Act::RestartAfter(Duration::ZERO)]);
    }
}
