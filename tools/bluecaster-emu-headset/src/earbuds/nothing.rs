//! Nothing: numbered frames, with a CRC if a bit says so.

use super::{Act, BEFORE_THE_END, Earbuds, Out, Place, hex, long_uuid};
use crate::codecs::Codec;
use crate::description;

const START: u8 = 0x55;
const WITH_CRC: u16 = 0x0020;
const CONTROL: u16 = 0x0140 | WITH_CRC;
/// Cleared in an answer
const ASKED: u16 = 0x8000;

mod command {
    pub const VERSION: u16 = 0xC001;
    pub const MODEL: u16 = 0xC01C;
    pub const CODEC: u16 = 0xC029;
    pub const HELLO: u16 = 0xF001;
    pub const SET_CODEC: u16 = 0xF01C;
}

pub struct Nothing {
    rules: description::Nothing,
    setting: u8,
    buffer: Vec<u8>,
    /// A frame came without a CRC: they take no more writes on this link, as
    /// the real ones
    distrusts: bool,
}

/// CRC-16/MODBUS
fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |crc, b| {
        (0..8).fold(crc ^ u16::from(*b), |crc, _| if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 })
    })
}

fn frame(control: u16, command: u16, sequence: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![START];
    for number in [control, command, payload.len() as u16] {
        frame.extend(number.to_le_bytes());
    }
    frame.push(sequence);
    frame.extend(payload);
    if control & WITH_CRC != 0 {
        frame.extend(crc(&frame).to_le_bytes());
    }
    frame
}

impl Nothing {
    pub fn new(rules: description::Nothing) -> Nothing {
        Nothing { setting: rules.setting, rules, buffer: Vec::new(), distrusts: false }
    }

    fn on_command(&mut self, command: u16, sequence: u8, payload: &[u8], out: &mut Out) {
        let answer = match command {
            command::VERSION => b"4.0".to_vec(),
            command::MODEL => self.rules.model.to_le_bytes().to_vec(),
            command::CODEC => vec![self.setting],
            command::HELLO | command::SET_CODEC => Vec::new(),
            _ => return,
        };
        out.send(frame(CONTROL, command & !ASKED, sequence, &answer));
        if command != command::SET_CODEC {
            return;
        }
        if self.distrusts {
            return out.say("Nothing control: write ignored (a frame without CRC came)");
        }
        let Some(setting) = payload.first() else { return };
        self.setting = *setting;
        out.say(format!("Nothing control: hi-res codec now {setting}"));
        if self.rules.restarts {
            out.acts.push(Act::RestartAfter(BEFORE_THE_END));
        } else {
            out.later(BEFORE_THE_END, Act::Close);
        }
    }
}

impl Earbuds for Nothing {
    fn name(&self) -> &'static str {
        "Nothing"
    }

    fn place(&self) -> Place {
        Place::Serial { service: long_uuid("AEAC4A03-DFF5-498F-843A-34487CF133EB"), handle: 0x0001_0009 }
    }

    fn lists(&self, codec: Codec) -> Option<bool> {
        let chosen = matches!((codec, self.setting), (Codec::LhdcV5, 1) | (Codec::Ldac, 2));
        (chosen && !self.rules.no_codec).then_some(true)
    }

    fn linked(&mut self) {
        self.distrusts = false;
    }

    fn opened(&mut self, out: &mut Out) {
        self.buffer.clear();
        out.say("Nothing control channel open");
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        const HEADER: usize = 8;
        const CRC: usize = 2;
        self.buffer.extend(bytes);
        loop {
            let start = self.buffer.iter().position(|b| *b == START).unwrap_or(self.buffer.len());
            self.buffer.drain(..start);
            let &[_, a, b, c, d, e, f, sequence, ..] = self.buffer.as_slice() else { return };
            let [control, command, length] = [[a, b], [c, d], [e, f]].map(u16::from_le_bytes);
            let with_crc = control & WITH_CRC != 0;
            let end = HEADER + usize::from(length);
            let total = end + if with_crc { CRC } else { 0 };
            if self.buffer.len() < total {
                return;
            }
            let frame: Vec<u8> = self.buffer.drain(..total).collect();
            if !with_crc {
                out.say("Nothing control: frame without CRC");
                self.distrusts = true;
            } else if frame[end..] != crc(&frame[..end]).to_le_bytes() {
                out.say("Nothing control: bad CRC");
                continue;
            }
            let payload = &frame[HEADER..end];
            out.say(format!("Nothing control: {command:04X} {}", hex(payload)));
            if !self.rules.silent {
                self.on_command(command, sequence, payload, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn the_setting_decides_the_codec() {
        assert_eq!(crc(b"123456789"), 0x4B37);
        let mut earbuds = Nothing::new(Default::default());
        assert_eq!([Codec::Ldac, Codec::LhdcV5].map(|c| earbuds.lists(c)), [None, None]);
        let out = tell(&mut earbuds, &frame(CONTROL, command::SET_CODEC, 3, &[2]));
        assert_eq!(out.lines, ["Nothing control: F01C 02", "Nothing control: hi-res codec now 2"]);
        let answer = Act::Send(frame(CONTROL, 0x701C, 3, &[]));
        assert_eq!(out.acts, [answer, Act::After(BEFORE_THE_END, Box::new(Act::Close))]);
        assert_eq!([Codec::Ldac, Codec::LhdcV5].map(|c| earbuds.lists(c)), [Some(true), None]);
    }

    #[test]
    fn a_frame_without_crc_ends_their_trust() {
        let mut earbuds = Nothing::new(Default::default());
        let write = frame(CONTROL, command::SET_CODEC, 3, &[1]);
        let both = [frame(0, command::HELLO, 1, &[]), write.clone()].concat();
        let out = tell(&mut earbuds, &both);
        assert_eq!(out.lines.last().unwrap(), "Nothing control: write ignored (a frame without CRC came)");
        earbuds.linked();
        let mut broken = write.clone();
        broken[8] = 2;
        assert_eq!(tell(&mut earbuds, &broken).lines, ["Nothing control: bad CRC"]);
        assert_eq!(tell(&mut earbuds, &write).acts.len(), 2);
    }
}
