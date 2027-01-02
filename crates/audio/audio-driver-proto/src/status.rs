//! [`ioctl::GET_STATUS`](crate::ioctl::GET_STATUS): what a cable is doing.

use crate::{Format, i32_at, put, u16_at, u32_at, u64_at, volume};

const SPEAKER_RUNS: u32 = 1 << 0;
const MICROPHONE_RUNS: u32 = 1 << 1;
const HAS_READER: u32 = 1 << 2;
const SPEAKER_PROTECTED: u32 = 1 << 3;
const HAS_WRITER: u32 = 1 << 4;

/// One cable's state. The counters start at 0 when the device starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    /// The format of what is played to the cable now; None while nothing is
    pub speaker: Option<Format>,
    /// What plays is copy-protected: recordings and the reader get silence.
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
    /// too late. No audio got lost in this time.
    pub held_ms: u32,
    /// The speaker's volume, as in
    /// [`PacketHeader::levels`](crate::PacketHeader::levels)
    pub levels: [i32; volume::CHANNELS],
    /// How much faster than the PC's clock the cable runs, in parts per
    /// billion ([`ioctl::SET_RATE`](crate::ioctl::SET_RATE))
    pub rate_ppb: i32,
    /// Frames that never reached the reading program, because it had no read
    /// pending
    pub dropped: u64,
    /// The format of the program that has the microphone
    /// ([`ioctl::WRITE`](crate::ioctl::WRITE)); None while there is none
    pub writer: Option<Format>,
    /// Frames of the writing program that wait to be recorded
    pub fill: i32,
    /// [`Written::restarts`](crate::Written::restarts)
    pub restarts: u32,
    /// [`Written::skipped`](crate::Written::skipped)
    pub skipped: u64,
}

impl Status {
    /// Later minor versions may use what is reserved now; it is 0.
    pub const SIZE: usize = 96;

    /// Something plays and something records, but at different rates: the
    /// recording gets silence.
    pub fn rates_differ(&self) -> bool {
        let source = self.writer.or(self.speaker);
        matches!((source, self.microphone), (Some(s), Some(m)) if s.sample_rate != m.sample_rate)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0; Self::SIZE];
        let flags = [
            (self.speaker.is_some(), SPEAKER_RUNS),
            (self.microphone.is_some(), MICROPHONE_RUNS),
            (self.reader, HAS_READER),
            (self.protected, SPEAKER_PROTECTED),
            (self.writer.is_some(), HAS_WRITER),
        ];
        let flags = flags.iter().filter(|(on, _)| *on).fold(0, |all, (_, bit)| all | bit);
        put(&mut b, 0, &flags.to_le_bytes());
        put(&mut b, 4, &self.held_ms.to_le_bytes());
        for (at, format) in [(8, self.speaker), (20, self.microphone), (72, self.writer)] {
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
        put(&mut b, 48, &self.levels[0].to_le_bytes());
        put(&mut b, 52, &self.levels[1].to_le_bytes());
        put(&mut b, 56, &self.rate_ppb.to_le_bytes());
        put(&mut b, 60, &self.restarts.to_le_bytes());
        put(&mut b, 64, &self.dropped.to_le_bytes());
        put(&mut b, 84, &self.fill.to_le_bytes());
        put(&mut b, 88, &self.skipped.to_le_bytes());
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
            levels: [i32_at(b, 48), i32_at(b, 52)],
            rate_ppb: i32_at(b, 56),
            dropped: u64_at(b, 64),
            writer: format(HAS_WRITER, 72),
            fill: i32_at(b, 84),
            restarts: u32_at(b, 60),
            skipped: u64_at(b, 88),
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
            levels: [-3, volume::SILENT],
            rate_ppb: -70_000,
            dropped: 1 << 40,
            writer: Some(Format { sample_rate: 88_200, ..F }),
            fill: -5,
            restarts: 6,
            skipped: 1 << 50,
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
        assert!(b[48..].iter().all(|&b| b == 0));
        let b = Status { levels: [-1, volume::SILENT], rate_ppb: 1, dropped: 7, ..Status::default() }.to_bytes();
        assert_eq!(b[48..60], [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0x80, 1, 0, 0, 0]);
        assert_eq!(b[60..68], [0, 0, 0, 0, 7, 0, 0, 0]);
        let b = Status { writer: Some(F), fill: 2, restarts: 3, skipped: 4, ..Status::default() }.to_bytes();
        assert_eq!((b[0], b[60]), (16, 3));
        assert_eq!(b[72..], [0x80, 0xBB, 0, 0, 2, 0, 32, 0, 24, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(Status { protected: true, ..Status::default() }.to_bytes()[..4], [8, 0, 0, 0]);
    }

    #[test]
    fn different_rates_show() {
        let s = Status { speaker: Some(F), microphone: Some(F), ..Status::default() };
        assert!(!s.rates_differ());
        assert!(Status { microphone: Some(Format { sample_rate: 96_000, ..F }), ..s }.rates_differ());
        assert!(!Status { microphone: None, ..s }.rates_differ());
        // A program that writes takes the speaker's place
        assert!(Status { writer: Some(Format { sample_rate: 44_100, ..F }), ..s }.rates_differ());
    }
}
