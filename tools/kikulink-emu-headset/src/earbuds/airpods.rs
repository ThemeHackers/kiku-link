//! AirPods: battery and listening modes on an L2CAP channel of their own.

use std::time::Duration;

use super::{Act, Earbuds, Out, Place, hex};
use crate::description::{self, AirpodsModel};

const PSM: u16 = 0x1001;
/// In front of every packet after the connect
const HEADER: [u8; 4] = [4, 0, 4, 0];
const CONNECT: [u8; 4] = [0, 0, 4, 0];
const CONNECTED: [u8; 18] = [1, 0, 4, 0, 0, 0, 1, 0, 2, 0, 5, 0, 0x49, 0x4E, 5, 0, 0xA5, 0x4F];
/// How long after the first report the second comes
const SECOND_REPORT: Duration = Duration::from_secs(1);

mod opcode {
    pub const BATTERY: u16 = 0x0004;
    pub const IN_EAR: u16 = 0x0006;
    pub const SETTING: u16 = 0x0009;
    pub const NOTIFICATIONS: u16 = 0x000F;
    pub const INFORMATION: u16 = 0x001D;
    pub const FEATURES: u16 = 0x004D;
}

/// The number of the listening mode setting
const LISTENING_MODE: u8 = 0x0D;
const ADAPTIVE: u8 = 4;

pub struct Airpods {
    rules: description::Airpods,
    number: &'static str,
    /// 1 off, 2 noise cancellation, 3 transparency, 4 adaptive
    modes: &'static [u8],
    mode: u8,
    /// The other side told its features: adaptive needs them
    features: bool,
}

fn packet(opcode: u16, payload: &[u8]) -> Vec<u8> {
    [&HEADER[..], &opcode.to_le_bytes(), payload].concat()
}

/// Part (2 right, 4 left, 8 case), percent, and state (1 charging, 2 not,
/// 4 away) of each cell
fn battery(cells: [[u8; 3]; 3]) -> Vec<u8> {
    let mut payload = vec![cells.len() as u8];
    for [part, percent, state] in cells {
        payload.extend([part, 1, percent, state, 1]);
    }
    packet(opcode::BATTERY, &payload)
}

impl Airpods {
    pub fn new(rules: description::Airpods) -> Airpods {
        // No table has the last two: models of the future
        let (number, modes): (_, &[u8]) = match rules.model {
            AirpodsModel::Pro2 => ("A3048", &[1, 2, 3, ADAPTIVE]),
            AirpodsModel::Pro => ("A2084", &[1, 2, 3]),
            AirpodsModel::Plain => ("A0000", &[]),
            AirpodsModel::New => ("A0001", &[1, 2, 3]),
        };
        Airpods { rules, number, modes, mode: 1, features: false }
    }

    fn mode_packet(&self) -> Vec<u8> {
        packet(opcode::SETTING, &[LISTENING_MODE, self.mode, 0, 0, 0])
    }

    fn report(&self, out: &mut Out) {
        out.send(battery([[4, 75, 1], [2, 80, 2], [8, 30, 2]]));
        out.send(packet(opcode::IN_EAR, &[0, 0]));
        let about = [&[2, 0xD5, 0, 4, 0], &b"Test AirPods\0"[..], self.number.as_bytes(), b"\0Apple Inc.\0"];
        out.send(packet(opcode::INFORMATION, &about.concat()));
        if !self.modes.is_empty() {
            out.send(self.mode_packet());
        }
        let second = battery([[2, 79, 2], [4, 75, 1], [8, 0, 4]]);
        out.later(SECOND_REPORT, Act::SendThenSay(second, "AirPods: reported"));
    }

    fn set_mode(&mut self, wanted: u8, out: &mut Out) {
        if self.modes.is_empty() {
            return out.say(format!("AirPods: listening mode {wanted} ignored"));
        }
        let refused = wanted == ADAPTIVE && (self.rules.refuses_adaptive || !self.features);
        if self.modes.contains(&wanted) && !refused {
            self.mode = wanted;
            out.say(format!("AirPods: listening mode set to {wanted}"));
        } else {
            out.say(format!("AirPods: listening mode {wanted} refused"));
        }
        out.send(self.mode_packet());
    }
}

impl Earbuds for Airpods {
    fn name(&self) -> &'static str {
        "AirPods"
    }

    fn place(&self) -> Place {
        if self.rules.opens_channel { Place::OwnChannel(PSM) } else { Place::Channel(PSM) }
    }

    fn opened(&mut self, out: &mut Out) {
        out.say("AirPods: channel open");
    }

    fn closed(&mut self, out: &mut Out) {
        out.say("AirPods: channel closed");
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        if bytes.starts_with(&CONNECT) {
            out.say(format!("AirPods: connect {}", hex(&bytes[4..bytes.len().min(8)])));
            if !self.rules.silent_connect {
                out.send(CONNECTED.to_vec());
            }
            return;
        }
        let [4, 0, 4, 0, a, b, payload @ ..] = bytes else {
            return out.say(format!("AirPods: unknown packet {}", hex(bytes)));
        };
        match (u16::from_le_bytes([*a, *b]), payload) {
            (opcode::FEATURES, _) => {
                self.features = true;
                out.say(format!("AirPods: host features {}", hex(payload)));
            }
            (opcode::NOTIFICATIONS, _) => {
                out.say(format!("AirPods: notifications {}", hex(payload)));
                self.report(out);
            }
            (opcode::SETTING, [LISTENING_MODE, wanted, ..]) => self.set_mode(*wanted, out),
            (opcode, _) => out.say(format!("AirPods: opcode {opcode:04X} {}", hex(payload))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn they_report_when_asked() {
        let mut earbuds = Airpods::new(Default::default());
        let connect = tell(&mut earbuds, &[0, 0, 4, 0, 1, 0, 2, 0, 0, 0]);
        assert_eq!(connect.lines, ["AirPods: connect 01000200"]);
        assert_eq!(connect.acts, [Act::Send(CONNECTED.to_vec())]);
        let out = tell(&mut earbuds, &packet(opcode::NOTIFICATIONS, &[0xFF; 4]));
        assert_eq!(out.acts.len(), 5);
        assert!(matches!(&out.acts[4], Act::After(SECOND_REPORT, _)));
    }

    #[test]
    fn adaptive_needs_the_features() {
        let mut earbuds = Airpods::new(Default::default());
        let wish = packet(opcode::SETTING, &[LISTENING_MODE, ADAPTIVE, 0, 0, 0]);
        let refused = tell(&mut earbuds, &wish);
        assert_eq!(refused.lines, ["AirPods: listening mode 4 refused"]);
        assert_eq!(refused.acts, [Act::Send(packet(opcode::SETTING, &[LISTENING_MODE, 1, 0, 0, 0]))]);
        tell(&mut earbuds, &packet(opcode::FEATURES, &[0xD7]));
        assert_eq!(tell(&mut earbuds, &wish).lines, ["AirPods: listening mode set to 4"]);
        let mut plain = Airpods::new(description::Airpods { model: AirpodsModel::Plain, ..Default::default() });
        let ignored = tell(&mut plain, &wish);
        assert_eq!((ignored.lines, ignored.acts), (vec!["AirPods: listening mode 4 ignored".into()], vec![]));
    }
}
