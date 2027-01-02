//! The headphones' buttons: AVRCP 1.6 over AVCTP 1.4. No Bluetooth here:
//! messages in, messages out.

use crate::description::Button;

/// AVCTP's PSM
pub const PSM: u16 = 0x0017;

const REMOTE_CONTROL: [u8; 2] = [0x11, 0x0E];
const RESPONSE: u8 = 1 << 1;
const PASS_THROUGH: u8 = 0x7C;
const VENDOR: u8 = 0x00;
/// Subunit "panel", number 0
const PANEL: u8 = 0x48;
const RELEASED: u8 = 0x80;
const BLUETOOTH_SIG: [u8; 3] = [0x00, 0x19, 0x58];

/// Of a command and of an answer (AV/C Digital Interface Command Set 4.2, 8.3)
mod code {
    pub const CONTROL: u8 = 0x00;
    pub const STATUS: u8 = 0x01;
    pub const NOT_IMPLEMENTED: u8 = 0x08;
    pub const ACCEPTED: u8 = 0x09;
    pub const REJECTED: u8 = 0x0A;
    pub const STABLE: u8 = 0x0C;
}

mod pdu {
    pub const GET_CAPABILITIES: u8 = 0x10;
    pub const SET_ABSOLUTE_VOLUME: u8 = 0x50;
}

impl Button {
    fn operation(self) -> u8 {
        match self {
            Button::Play => 0x44,
            Button::FastForward => 0x49,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Button::Play => "PLAY",
            Button::FastForward => "FAST_FORWARD",
        }
    }
}

/// The other side's answer to a pressed or released button
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    code: u8,
    operation: u8,
}

impl Answer {
    /// Whether it is about the same button in the same state
    pub fn matches(self, button: Button, pressed: bool) -> bool {
        self.operation == command_operand(button, pressed)
    }

    pub fn describe(self) -> String {
        let code = match self.code {
            code::ACCEPTED => "ACCEPTED".into(),
            code::NOT_IMPLEMENTED => "NOT_IMPLEMENTED".into(),
            code::REJECTED => "REJECTED".into(),
            other => format!("0x{other:02X}"),
        };
        format!("{code} {} 0x{:02X}", state(self.operation & RELEASED == 0), self.operation & !RELEASED)
    }
}

pub fn state(pressed: bool) -> &'static str {
    if pressed { "PRESSED" } else { "RELEASED" }
}

fn command_operand(button: Button, pressed: bool) -> u8 {
    button.operation() | if pressed { 0 } else { RELEASED }
}

fn message(label: u8, response: u8, body: &[u8]) -> Vec<u8> {
    [&[label << 4 | response][..], &REMOTE_CONTROL, body].concat()
}

/// A button goes down or up
pub fn press(label: u8, button: Button, pressed: bool) -> Vec<u8> {
    message(label, 0, &[code::CONTROL, PANEL, PASS_THROUGH, command_operand(button, pressed), 0])
}

/// The answer to [`ask_events`] or [`set_volume`]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub accepted: bool,
    pub parameters: Vec<u8>,
}

/// A command with a PDU of the Bluetooth SIG, in one packet
fn vendor(label: u8, code: u8, id: u8, parameters: &[u8]) -> Vec<u8> {
    let [a, b, c] = BLUETOOTH_SIG;
    let head = [code, PANEL, VENDOR, a, b, c, id, 0, 0, parameters.len() as u8];
    message(label, 0, &[&head, parameters].concat())
}

/// Asks which events the other side tells of (6.4.1)
pub fn ask_events(label: u8) -> Vec<u8> {
    const EVENTS: u8 = 3;
    vendor(label, code::STATUS, pdu::GET_CAPABILITIES, &[EVENTS])
}

/// Sets the volume, 0 to 127 (6.13.2)
pub fn set_volume(label: u8, volume: u8) -> Vec<u8> {
    vendor(label, code::CONTROL, pdu::SET_ABSOLUTE_VOLUME, &[volume & 0x7F])
}

/// What a message of the other side is
#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    /// The answer to the button with this label
    Answer(u8, Answer),
    /// What it says to one of the commands below, with this label
    Told(u8, Told),
    /// A command, and what to say to it
    Command(Vec<u8>),
    /// Anything else, which needs no answer
    Other,
}

pub fn read(bytes: &[u8]) -> Message {
    // In one packet: longer messages do not come here
    let [header, a, b, body @ ..] = bytes else { return Message::Other };
    if header & 0x0C != 0 || [*a, *b] != REMOTE_CONTROL {
        return Message::Other;
    }
    let label = header >> 4;
    match *body {
        [code, _, PASS_THROUGH, operation, ..] if header & RESPONSE != 0 => {
            Message::Answer(label, Answer { code, operation })
        }
        [code, PANEL, VENDOR, a, b, c, _, _, _, _, ref parameters @ ..]
            if header & RESPONSE != 0 && [a, b, c] == BLUETOOTH_SIG =>
        {
            let accepted = matches!(code, code::ACCEPTED | code::STABLE);
            Message::Told(label, Told { accepted, parameters: parameters.to_vec() })
        }
        [_, ref rest @ ..] if header & RESPONSE == 0 => Message::Command(answer(label, rest)),
        _ => Message::Other,
    }
}

/// They take a volume, have no events, and nothing else
fn answer(label: u8, command: &[u8]) -> Vec<u8> {
    const HEADER: usize = 9;
    let say = |code: u8, body: &[u8]| message(label, RESPONSE, &[&[code], body].concat());
    match *command {
        [_, PASS_THROUGH, ..] => say(code::ACCEPTED, command),
        [_, VENDOR, a, b, c, id, 0, _, _, ref parameters @ ..] if [a, b, c] == BLUETOOTH_SIG => {
            let begin = &command[..HEADER - 2];
            match (id, parameters) {
                (pdu::GET_CAPABILITIES, [what, ..]) => say(code::STABLE, &[begin, &[0, 2, *what, 0]].concat()),
                (pdu::SET_ABSOLUTE_VOLUME, [_volume, ..]) => say(code::ACCEPTED, command),
                _ => say(code::NOT_IMPLEMENTED, command),
            }
        }
        _ => say(code::NOT_IMPLEMENTED, command),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_compared_with_what_was_pressed() {
        assert_eq!(press(3, Button::FastForward, true), [0x30, 0x11, 0x0E, 0, 0x48, 0x7C, 0x49, 0]);
        let released = press(4, Button::Play, false);
        assert_eq!(released[6], 0xC4);
        // The same message as an answer
        let answer = |operation| read(&[0x42, 0x11, 0x0E, 9, 0x48, 0x7C, operation, 0]);
        let Message::Answer(4, right) = answer(0xC4) else { panic!("no answer") };
        assert!(right.matches(Button::Play, false));
        assert_eq!(right.describe(), "ACCEPTED RELEASED 0x44");
        // Issue #420: the release came back as a press
        let Message::Answer(4, wrong) = answer(0x44) else { panic!("no answer") };
        assert!(!wrong.matches(Button::Play, false));
        assert!(!right.matches(Button::FastForward, false));
    }

    #[test]
    fn commands_are_answered() {
        let ask = |body: &[u8]| match read(&message(5, 0, body)) {
            Message::Command(answer) => answer,
            other => panic!("{other:?}"),
        };
        let volume = [0, 0x48, 0, 0, 0x19, 0x58, 0x50, 0, 0, 1, 64];
        assert_eq!(ask(&volume)[3..], [&[9][..], &volume[1..]].concat());
        assert_eq!(ask(&volume)[0], 0x52);
        let events = [1, 0x48, 0, 0, 0x19, 0x58, 0x10, 0, 0, 1, 3];
        assert_eq!(ask(&events)[3..], [0x0C, 0x48, 0, 0, 0x19, 0x58, 0x10, 0, 0, 2, 3, 0]);
        assert_eq!(ask(&[1, 0xFF, 0x30, 0xFF, 0xFF])[3], code::NOT_IMPLEMENTED);
        // The same from the other side
        assert_eq!(set_volume(5, 64), message(5, 0, &volume));
        let told = |accepted, parameters: &[u8]| Message::Told(5, Told { accepted, parameters: parameters.to_vec() });
        assert_eq!(read(&ask(&volume)), told(true, &[64]));
        assert_eq!(ask_events(5), message(5, 0, &events));
        assert_eq!(read(&ask(&events)), told(true, &[3, 0]));
        assert_eq!(read(&[0x50, 0x11, 0x0C]), Message::Other);
        assert_eq!(read(&[]), Message::Other);
    }
}
