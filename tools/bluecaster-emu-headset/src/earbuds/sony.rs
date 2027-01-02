//! Sony: escaped frames, each acknowledged, with a sequence bit per side.

use std::time::Duration;

use super::{Act, BEFORE_THE_END, Earbuds, Out, Place, hex, long_uuid, sum};
use crate::codecs::Codec;
use crate::description;

const START: u8 = 0x3E;
const END: u8 = 0x3C;
const ESCAPE: u8 = 0x3D;
/// Cleared in an escaped byte
const ESCAPED: u8 = 0x10;

/// Types of frames
const ACK: u8 = 0x01;
const COMMAND: u8 = 0x0C;

/// How long after the first answer they tell the codec in use
const NOTIFICATION: Duration = Duration::from_millis(200);
const QUALITY: u8 = 0;
const STABLE: u8 = 1;

pub struct Sony {
    rules: description::Sony,
    /// The connection mode
    mode: u8,
    buffer: Vec<u8>,
    /// The bit of this side's next command
    sequence: u8,
    /// The bit the other side's next command should have
    expected: Option<u8>,
    /// A new mode that waits for a yes
    pending: Option<u8>,
    noise: [u8; 5],
    preset: u8,
    curve: [u8; BANDS],
    multipoint: bool,
    /// A new state of multipoint that waits for a yes
    pending_multipoint: Option<bool>,
}

/// Of the equalizer; 6 is level
const BANDS: usize = 10;
const LEVEL: u8 = 6;
const CUSTOM: u8 = 0xA0;
/// The settings' numbers
const NOISE: u8 = 0x17;
const MULTIPOINT: u8 = 0xD2;

fn frame(kind: u8, sequence: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![kind, sequence];
    body.extend((payload.len() as u32).to_be_bytes());
    body.extend(payload);
    body.push(sum(&body));
    let mut frame = vec![START];
    for byte in body {
        match byte {
            START | END | ESCAPE => frame.extend([ESCAPE, byte & !ESCAPED]),
            _ => frame.push(byte),
        }
    }
    frame.push(END);
    frame
}

/// Type, sequence bit and payload of what was between the markers
fn read_frame(escaped: &[u8]) -> Option<(u8, u8, Vec<u8>)> {
    let mut body = Vec::new();
    let mut bytes = escaped.iter();
    while let Some(byte) = bytes.next() {
        body.push(match *byte {
            ESCAPE => bytes.next().map(|b| b | ESCAPED).filter(|b| [START, END, ESCAPE].contains(b))?,
            byte => byte,
        });
    }
    let (check, body) = body.split_last()?;
    let [kind, sequence, a, b, c, d, payload @ ..] = body else { return None };
    let length = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
    (*check == sum(body) && payload.len() == length).then(|| (*kind, *sequence, payload.to_vec()))
}

impl Sony {
    pub fn new(rules: description::Sony) -> Sony {
        let mode = if rules.quality { QUALITY } else { STABLE };
        Sony {
            rules,
            mode,
            buffer: Vec::new(),
            sequence: 0,
            expected: None,
            pending: None,
            noise: [1, 0, 0, 0, 0],
            preset: 0,
            curve: [LEVEL; BANDS],
            multipoint: true,
            pending_multipoint: None,
        }
    }

    fn command(&self, payload: &[u8]) -> Vec<u8> {
        frame(COMMAND, self.sequence, payload)
    }

    fn on_frame(&mut self, (kind, sequence, payload): (u8, u8, Vec<u8>), out: &mut Out) {
        if kind == ACK {
            if sequence == 1 - self.sequence {
                self.sequence = sequence;
                out.say("Sony control: ACK");
            } else {
                out.say(format!("Sony control: bad ACK {sequence}"));
            }
            return;
        }
        out.say(format!("Sony control: {kind:02X} {}", hex(&payload)));
        if self.rules.silent {
            return;
        }
        if self.expected.is_some_and(|e| e != sequence) {
            out.say(format!("Sony control: host sequence wrong ({sequence})"));
        }
        let next = (sequence & 1) ^ 1;
        self.expected = Some(next);
        out.send(frame(ACK, next, &[]));
        if kind == COMMAND {
            self.on_command(&payload, out);
        }
    }

    fn equalizer(&self, code: u8) -> Vec<u8> {
        self.command(&[&[code, 0, self.preset, BANDS as u8][..], &self.curve].concat())
    }

    fn multipoint(&self, code: u8) -> Vec<u8> {
        self.command(&[code, MULTIPOINT, 0, u8::from(!self.multipoint)])
    }

    /// Noise control, equalizer and multipoint; whether it was about them
    fn on_more(&mut self, payload: &[u8], out: &mut Out) -> bool {
        let (noise, equalizer) = (self.rules.noise_control, self.rules.equalizer);
        match *payload {
            // The presets there are
            [0x50, 0, 1] if equalizer => out.send(self.command(&[
                0x51, 0, 0x0A, 0x0D, 0x08, 0, 0, 0x30, 0, 0x31, 0, 0x32, 0, 0x33, 0, 0xA0, 0, 0xA1, 0, 0xA2, 0,
            ])),
            // The bands: in Hz, or in kHz
            [0x5A, 0] if equalizer => {
                const HERTZ: [u16; BANDS] = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
                let mut answer = vec![0x5B, 0, BANDS as u8];
                for hertz in HERTZ {
                    let (unit, number) = if hertz < 1000 { (1, hertz) } else { (2, hertz / 1000) };
                    answer.push(unit);
                    answer.extend(number.to_be_bytes());
                }
                out.send(self.command(&answer));
            }
            [0x56, 0] if equalizer => out.send(self.equalizer(0x57)),
            [0x58, 0, preset, _, ref curve @ ..] if equalizer => {
                self.preset = preset;
                if let (CUSTOM, Ok(curve)) = (preset, curve.try_into()) {
                    self.curve = curve;
                }
                out.say(format!("Sony control: equalizer preset {preset:02X}, curve {}", hex(&self.curve)));
                out.send(self.equalizer(0x59));
            }
            [0xD0, MULTIPOINT, 1] if equalizer => {
                let mut answer = vec![0xD1, MULTIPOINT, 0, 1];
                for name in ["MULTIPOINT_SETTING", "MULTIPOINT_SETTING_SUMMARY_LDAC_AVAILABLE"] {
                    answer.push(name.len() as u8);
                    answer.extend(name.as_bytes());
                }
                out.send(self.command(&answer));
            }
            [0xD6, MULTIPOINT] if equalizer => out.send(self.multipoint(0xD7)),
            [0xD8, MULTIPOINT, 0, off] if equalizer => {
                self.pending_multipoint = Some(off == 0);
                out.send(self.command(&[0x99, 0, 7, 1]));
            }
            [0x98, _, _, answer, ..] if equalizer && self.pending_multipoint.is_some() => {
                let wanted = self.pending_multipoint.take();
                if let (Some(on), 1) = (wanted, answer) {
                    self.multipoint = on;
                    out.say(format!("Sony control: multipoint {}", if on { "on" } else { "off" }));
                    out.send(self.multipoint(0xD9));
                }
            }
            [0x66, NOISE] if noise => out.send(self.command(&[&[0x67, NOISE][..], &self.noise].concat())),
            [0x68, NOISE, a, b, c, d, e] if noise => {
                self.noise = [a, b, c, d, e];
                out.say(format!("Sony control: noise control {}", hex(&self.noise)));
                out.send(self.command(&[&[0x69, NOISE][..], &self.noise].concat()));
            }
            _ => return false,
        }
        true
    }

    fn on_command(&mut self, payload: &[u8], out: &mut Out) {
        if self.on_more(payload, out) {
            return;
        }
        let first = self.rules.first_generation;
        // The number of the connection mode setting
        let setting = if first { 0x01 } else { 0x02 };
        // The first generation has one more byte before the mode
        let mode = |code: u8, mode: u8| if first { vec![code, setting, 0, mode] } else { vec![code, setting, mode] };
        match *payload {
            // Connect
            [0x00, 0x00, ..] => {
                let answer: &[u8] = if first { &[1, 0, 0x40, 0x10] } else { &[1, 0, 3, 0, 0, 0, 0, 0] };
                out.send(self.command(answer));
                out.later(NOTIFICATION, Act::Wake);
            }
            // What they can do
            [0x06, 0x00, ..] if first => out.send(self.command(&[7, 0, 5, 0x11, 0x13, 0xE1, 0xE2, 0x61])),
            [0x06, 0x00, ..] => {
                let mut functions = vec![0x20, 0x12, 0xE3, 0xE2, 0x90, 0x61];
                if self.rules.noise_control {
                    functions.push(0x6B);
                }
                if self.rules.equalizer {
                    functions.extend([0x50, MULTIPOINT]);
                }
                let mut answer = vec![7, 0, functions.len() as u8];
                answer.extend(functions.iter().flat_map(|f| [*f, 0]));
                out.send(self.command(&answer));
            }
            [0x94, ..] => out.say("Sony control: alerts on"),
            [0xE2, s, ..] if s == setting => out.send(self.command(&[0xE3, setting, 0, 0])),
            [0xE6, s, ..] if s == setting => out.send(self.command(&mode(0xE7, self.mode))),
            [0xE8, s, .., wanted] if s == setting => {
                if self.rules.restarts {
                    self.pending = Some(wanted);
                    let alert = u8::from(first);
                    out.send(self.command(&[0x99, alert, alert, 1]));
                } else {
                    self.mode = wanted;
                    out.send(self.command(&mode(0xE9, wanted)));
                }
            }
            // The answer to the question: yes
            [0x98, _, _, 0x01, ..] => {
                if let Some(wanted) = self.pending.take() {
                    self.mode = wanted;
                    out.say(format!("Sony control: restarting for connection mode {wanted}"));
                    out.acts.push(Act::RestartAfter(BEFORE_THE_END));
                }
            }
            _ => {}
        }
    }
}

impl Earbuds for Sony {
    fn name(&self) -> &'static str {
        "Sony"
    }

    fn place(&self) -> Place {
        let service = if self.rules.first_generation {
            "96CC203E-5068-46AD-B32D-E316F5E069BA"
        } else {
            "956C7B26-D49A-4BA8-B03F-B17D393CB6E2"
        };
        Place::Serial { service: long_uuid(service), handle: 0x0001_0008 }
    }

    fn lists(&self, codec: Codec) -> Option<bool> {
        (codec == Codec::Ldac && self.mode == QUALITY && !self.rules.no_ldac).then_some(true)
    }

    fn opened(&mut self, out: &mut Out) {
        self.buffer.clear();
        self.expected = None;
        out.say("Sony control channel open");
    }

    /// The codec in use, with the sequence bit of now
    fn woken(&mut self, out: &mut Out) {
        let codec: &[u8] = if self.rules.first_generation { &[0x1B, 0, 1] } else { &[0x15, 2, 1] };
        out.send(self.command(codec));
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        self.buffer.extend(bytes);
        while let Some(start) = self.buffer.iter().position(|b| *b == START)
            && let Some(length) = self.buffer[start..].iter().position(|b| *b == END)
        {
            let whole: Vec<u8> = self.buffer.drain(..=start + length).collect();
            match read_frame(&whole[start + 1..start + length]) {
                Some(frame) => self.on_frame(frame, out),
                None => out.say("Sony control: broken frame"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn frames_are_escaped() {
        let framed = frame(COMMAND, 0, &[0x3C, 0x3D, 0x3E]);
        assert_eq!(framed.iter().filter(|b| **b == ESCAPE).count(), 3);
        assert_eq!(read_frame(&framed[1..framed.len() - 1]), Some((COMMAND, 0, vec![0x3C, 0x3D, 0x3E])));
        assert_eq!(read_frame(&[ESCAPE, 1]), None);
    }

    #[test]
    fn a_mode_is_written() {
        let mut headphones = Sony::new(Default::default());
        assert_eq!(headphones.lists(Codec::Ldac), None);
        let out = tell(&mut headphones, &frame(COMMAND, 0, &[0xE8, 2, 0]));
        assert_eq!(out.lines, ["Sony control: 0C e80200"]);
        let answers = [frame(ACK, 1, &[]), frame(COMMAND, 0, &[0xE9, 2, 0])];
        assert_eq!(out.acts, answers.map(Act::Send));
        assert_eq!(headphones.lists(Codec::Ldac), Some(true));
        assert_eq!(tell(&mut headphones, &frame(ACK, 1, &[])).lines, ["Sony control: ACK"]);
        assert_eq!(tell(&mut headphones, &frame(ACK, 1, &[])).lines, ["Sony control: bad ACK 1"]);
        let again = tell(&mut headphones, &frame(COMMAND, 0, &[0x94]));
        assert_eq!(again.lines[1..], ["Sony control: host sequence wrong (0)", "Sony control: alerts on"]);
    }

    #[test]
    fn the_codec_is_told_with_the_bit_of_that_moment() {
        let mut headphones = Sony::new(Default::default());
        let greeted = tell(&mut headphones, &frame(COMMAND, 0, &[0, 0]));
        assert_eq!(greeted.acts.last(), Some(&Act::After(NOTIFICATION, Box::new(Act::Wake))));
        tell(&mut headphones, &frame(ACK, 1, &[]));
        let mut out = Out::default();
        headphones.woken(&mut out);
        assert_eq!(out.acts, [Act::Send(frame(COMMAND, 1, &[0x15, 2, 1]))]);
    }

    #[test]
    fn noise_control_equalizer_and_multipoint() {
        let rules = description::Sony { noise_control: true, equalizer: true, ..Default::default() };
        let mut headphones = Sony::new(rules);
        let mut say = |payload: &[u8]| {
            let mut out = Out::default();
            headphones.on_command(payload, &mut out);
            let [Act::Send(answer)] = &out.acts[..] else { panic!("{:?}", out.acts) };
            let (_, _, answer) = read_frame(&answer[1..answer.len() - 1]).expect("a whole frame");
            (out.lines.join(""), answer)
        };
        assert_eq!(say(&[6, 0]).1[2], 9, "functions");
        assert_eq!(say(&[0x66, NOISE]).1, [0x67, NOISE, 1, 0, 0, 0, 0]);
        let (line, told) = say(&[0x68, NOISE, 1, 1, 0, 0, 0]);
        assert_eq!((line.as_str(), &told[..3]), ("Sony control: noise control 0101000000", &[0x69, NOISE, 1][..]));
        assert_eq!(say(&[0x58, 0, 0x30, 0]).0, "Sony control: equalizer preset 30, curve 06060606060606060606");
        let custom = [&[0x58, 0, 0xA0, 10][..], &[3, 4, 5, 7, 7, 7, 6, 6, 6, 6]].concat();
        assert_eq!(say(&custom).0, "Sony control: equalizer preset A0, curve 03040507070706060606");
        assert_eq!(say(&[0xD8, MULTIPOINT, 0, 1]).1, [0x99, 0, 7, 1]);
        assert_eq!(say(&[0xD6, MULTIPOINT]).1, [0xD7, MULTIPOINT, 0, 0], "not without a yes");
        let (line, told) = say(&[0x98, 0, 7, 1]);
        assert_eq!((line.as_str(), &told[..]), ("Sony control: multipoint off", &[0xD9, MULTIPOINT, 0, 1][..]));
    }

    #[test]
    fn older_ones_ask_before_they_restart() {
        let rules = description::Sony { first_generation: true, restarts: true, ..Default::default() };
        let mut headphones = Sony::new(rules);
        let asked = tell(&mut headphones, &frame(COMMAND, 0, &[0xE8, 1, 0, 0]));
        assert_eq!(asked.acts[1], Act::Send(frame(COMMAND, 0, &[0x99, 1, 1, 1])));
        assert_eq!(headphones.lists(Codec::Ldac), None);
        let yes = tell(&mut headphones, &frame(COMMAND, 1, &[0x98, 1, 1, 1]));
        assert_eq!(yes.lines[1], "Sony control: restarting for connection mode 0");
        assert_eq!(yes.acts[1], Act::RestartAfter(BEFORE_THE_END));
    }
}
