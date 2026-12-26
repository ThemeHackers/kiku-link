//! [`ioctl::GET_STATUS`](crate::ioctl::GET_STATUS): what a cable is doing.

use crate::{Format, put, u16_at, u32_at, u64_at};

const SPEAKER_RUNS: u32 = 1 << 0;
const MICROPHONE_RUNS: u32 = 1 << 1;
const HAS_READER: u32 = 1 << 2;
const SPEAKER_PROTECTED: u32 = 1 << 3;

/// One cable's state. The counters start at 0 when the device starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    /// The format of what is played to the cable now; None while nothing is
    pub speaker: Option<Format>,
    /// What plays is copy-protected: recordings and the reader get silence.
    /// Always false from a driver before protocol 1.3.
    pub protected: bool,
    /// The format of the recording that started last; None while there is none
    pub microphone: Option<Format>,
    /// A program has sent [`ioctl::READ`](crate::ioctl::READ) and still has
    /// the device open
    pub reader: bool,
    /// Frames a playing program wrote too late; the cable carried silence
    pub missed: u64,
    /// Frames that were gone before a recording got them
    pub lost: u64,
    /// How long the cable stood still, in ms, to wait for a program that came
    /// too late. No audio got lost in this time. 0 from a driver before
    /// protocol 1.2.
    pub held_ms: u32,
}

impl Status {
    pub const SIZE: usize = 48;

    /// Something plays and something records, but at different rates: the
    /// recording gets silence.
    pub fn rates_differ(&self) -> bool {
        matches!((self.speaker, self.microphone), (Some(s), Some(m)) if s.sample_rate != m.sample_rate)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0; Self::SIZE];
        let flags = [
            (self.speaker.is_some(), SPEAKER_RUNS),
            (self.microphone.is_some(), MICROPHONE_RUNS),
            (self.reader, HAS_READER),
            (self.protected, SPEAKER_PROTECTED),
        ];
        let flags = flags.iter().filter(|(on, _)| *on).fold(0, |all, (_, bit)| all | bit);
        put(&mut b, 0, &flags.to_le_bytes());
        put(&mut b, 4, &self.held_ms.to_le_bytes());
        for (at, format) in [(8, self.speaker), (20, self.microphone)] {
            if let Some(f) = format {
                put(&mut b, at, &f.sample_rate.to_le_bytes());
                put(&mut b, at + 4, &f.channels.to_le_bytes());
                put(&mut b, at + 6, &f.container_bits.to_le_bytes());
                put(&mut b, at + 8, &f.valid_bits.to_le_bytes());
                // at + 10: reserved, 0
            }
        }
        put(&mut b, 32, &self.missed.to_le_bytes());
        put(&mut b, 40, &self.lost.to_le_bytes());
        b
    }

    /// None unless `b` is exactly [`Self::SIZE`] long
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != Self::SIZE {
            return None;
        }
        let flags = u32_at(b, 0);
        let format = |bit, at| {
            (flags & bit != 0).then(|| Format {
                sample_rate: u32_at(b, at),
                channels: u16_at(b, at + 4),
                container_bits: u16_at(b, at + 6),
                valid_bits: u16_at(b, at + 8),
            })
        };
        Some(Self {
            speaker: format(SPEAKER_RUNS, 8),
            microphone: format(MICROPHONE_RUNS, 20),
            reader: flags & HAS_READER != 0,
            protected: flags & SPEAKER_PROTECTED != 0,
            missed: u64_at(b, 32),
            lost: u64_at(b, 40),
            held_ms: u32_at(b, 4),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Format = Format { sample_rate: 48_000, channels: 2, container_bits: 32, valid_bits: 24 };

    #[test]
    fn a_status_comes_back() {
        let all = Status {
            speaker: Some(F),
            microphone: Some(Format { sample_rate: 44_100, container_bits: 16, valid_bits: 16, ..F }),
            reader: true,
            protected: true,
            missed: 0x0102_0304_0506_0708,
            lost: 9,
            held_ms: 0x0A0B_0C0D,
        };
        for s in [Status::default(), all, Status { speaker: None, ..all }, Status { microphone: None, ..all }] {
            assert_eq!(Status::decode(&s.to_bytes()), Some(s));
        }
        assert_eq!(Status::decode(&all.to_bytes()[1..]), None);
    }

    /// As numbers: a change here breaks every installed driver
    #[test]
    fn the_layout_is_fixed() {
        let b =
            Status { speaker: Some(F), reader: true, missed: 1, lost: 2, held_ms: 3, ..Status::default() }.to_bytes();
        assert_eq!(b[..20], [5, 0, 0, 0, 3, 0, 0, 0, 0x80, 0xBB, 0, 0, 2, 0, 32, 0, 24, 0, 0, 0]);
        assert_eq!((b[32], b[40]), (1, 2));
        assert_eq!(Status { protected: true, ..Status::default() }.to_bytes()[..4], [8, 0, 0, 0]);
    }

    #[test]
    fn different_rates_show() {
        let s = Status { speaker: Some(F), microphone: Some(F), ..Status::default() };
        assert!(!s.rates_differ());
        assert!(Status { microphone: Some(Format { sample_rate: 96_000, ..F }), ..s }.rates_differ());
        assert!(!Status { microphone: None, ..s }.rates_differ());
    }
}
