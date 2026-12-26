//! OPPO: numbered commands whose answers have the top bit set.

use super::{Act, Earbuds, Out, Place, hex, long_uuid};
use crate::description;

mod command {
    pub const CAPABILITIES: u16 = 0x0100;
    pub const PRODUCT: u16 = 0x0103;
    pub const BATTERY: u16 = 0x0106;
    pub const NOISE_CONTROL: u16 = 0x010C;
    pub const FEATURES: u16 = 0x010D;
    pub const EQUALIZER: u16 = 0x010F;
    pub const CODEC: u16 = 0x0114;
    pub const SET_FEATURE: u16 = 0x0403;
    pub const SET_CODEC: u16 = 0x041A;
}

/// Bits of the capabilities
mod capability {
    pub const BATTERY: u64 = 1 << 1;
    pub const SET_FEATURE: u64 = 1 << 7;
    pub const NOISE_CONTROL: u64 = 1 << 8;
    pub const EQUALIZER: u64 = 1 << 10;
    pub const CODEC: u64 = 1 << 17;
    pub const SET_CODEC: u64 = 1 << 37;
}

const ANSWER: u16 = 0x8000;

pub struct Oppo {
    rules: description::Oppo,
    capabilities: u64,
    hi_res: bool,
    /// Hi-Res was asked for: no limit from the next connection on
    unlimited: bool,
}

fn packet(command: u16, sequence: u8, payload: &[u8]) -> Vec<u8> {
    let length = payload.len() as u8;
    let [low, high] = command.to_le_bytes();
    [&[0xAA, 7 + length, 0, 0, low, high, sequence, length, 0][..], payload].concat()
}

impl Oppo {
    pub fn new(rules: description::Oppo) -> Oppo {
        let mut capabilities = capability::CODEC;
        for (has, bits) in [
            (!rules.no_write, capability::SET_FEATURE),
            (rules.codec_write, capability::SET_CODEC),
            (rules.all_settings, capability::BATTERY | capability::NOISE_CONTROL | capability::EQUALIZER),
        ] {
            capabilities |= if has { bits } else { 0 };
        }
        Oppo { hi_res: rules.hi_res, rules, capabilities, unlimited: false }
    }
}

impl Earbuds for Oppo {
    fn name(&self) -> &'static str {
        "OPPO"
    }

    fn place(&self) -> Place {
        Place::Serial { service: long_uuid("0000079A-D102-11E1-9B23-00025B00A5A5"), handle: 0x0001_0003 }
    }

    fn limits_lhdc(&self) -> bool {
        !self.unlimited
    }

    fn data(&mut self, bytes: &[u8], out: &mut Out) {
        let [_, _, _, _, a, b, sequence, c, d, rest @ ..] = bytes else { return };
        let command = u16::from_le_bytes([*a, *b]);
        let length = usize::from(u16::from_le_bytes([*c, *d]));
        let payload = &rest[..length.min(rest.len())];
        out.say(format!("OPPO control: {command:04X} {}", hex(payload)));
        let has = |bit| self.capabilities & bit != 0;
        // Every answer starts with a status: 0 is success
        let answer = match command {
            command::CAPABILITIES => [&[0], &self.capabilities.to_le_bytes()[..6]].concat(),
            command::PRODUCT => [&[0], &self.rules.product.to_le_bytes()[..3]].concat(),
            command::FEATURES => {
                vec![0, 3, 0x11, 1, 0x18, self.hi_res.into(), 0x1B, self.rules.spatial_audio.into()]
            }
            command::CODEC => vec![0, 8],
            command::BATTERY if has(capability::BATTERY) => vec![0, 2, 1, 0x50, 2, 0x52],
            command::NOISE_CONTROL if has(capability::NOISE_CONTROL) => vec![0, 1, 1, 8, 0],
            command::EQUALIZER if has(capability::EQUALIZER) => vec![0, 0],
            command::SET_FEATURE | command::SET_CODEC => {
                self.hi_res = command == command::SET_CODEC || payload.get(1) == Some(&1);
                self.unlimited = self.hi_res && !self.rules.keeps_limit;
                if self.rules.drops_link {
                    return out.acts.push(Act::Disconnect);
                }
                vec![0]
            }
            _ => return,
        };
        out.send(packet(command | ANSWER, *sequence, &answer));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tell;
    use super::*;

    #[test]
    fn hi_res_lifts_the_limit() {
        let mut earbuds = Oppo::new(Default::default());
        assert!(earbuds.limits_lhdc());
        let out = tell(&mut earbuds, &packet(command::SET_FEATURE, 5, &[0x18, 1]));
        assert_eq!(out.lines, ["OPPO control: 0403 1801"]);
        assert_eq!(out.acts, [Act::Send(packet(0x8403, 5, &[0]))]);
        assert!(!earbuds.limits_lhdc());
        let mut kept = Oppo::new(description::Oppo { keeps_limit: true, drops_link: true, ..Default::default() });
        assert_eq!(tell(&mut kept, &packet(command::SET_CODEC, 5, &[8])).acts, [Act::Disconnect]);
        assert!(kept.limits_lhdc());
    }

    #[test]
    fn capabilities_follow_the_description() {
        let ask = |rules| tell(&mut Oppo::new(rules), &packet(command::CAPABILITIES, 1, &[])).acts;
        let has = |bytes: [u8; 7]| [Act::Send(packet(0x8100, 1, &bytes))];
        assert_eq!(ask(Default::default()), has([0, 0x80, 0, 2, 0, 0, 0]));
        let rules = description::Oppo { no_write: true, codec_write: true, all_settings: true, ..Default::default() };
        assert_eq!(ask(rules), has([0, 2, 5, 2, 0, 0x20, 0]));
    }
}
