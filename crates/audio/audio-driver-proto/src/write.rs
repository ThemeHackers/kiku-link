//! [`ioctl::WRITE`](crate::ioctl::WRITE): a program puts audio on the cable's
//! microphone without going through the speaker.
//!
//! The headset microphone comes with the headset's clock, and in packets of
//! its own. What the program sends is recorded [`WriteHeader::target_us`]
//! later at the earliest. Every answer says how much of the earlier audio was
//! still waiting ([`Written::fill`]). [`Control`](crate::rate::Control) turns
//! [`Written::lasting`] into a rate for [`ioctl::SET_RATE`](crate::ioctl::SET_RATE), and the
//! recording then runs as fast as the headset: no sample is added or left out.

use crate::cable::offers;
use crate::{Format, i32_at, put, u16_at, u32_at, u64_at};

/// The longest lead a program can ask for, in µs
pub const MAX_TARGET_US: u32 = 100_000;

/// What the audio of every write starts with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteHeader {
    /// Stereo at one of the cable's rates ([`crate::cable::RATES`]), 16 or 32
    /// bits per sample. A new format starts anew.
    pub format: Format,
    /// How much audio is to wait in the cable when the next write comes, in
    /// µs. The cable holds 128 KB, and uses less than a program asks for when
    /// that is more than a quarter of it.
    pub target_us: u32,
}

impl WriteHeader {
    pub const SIZE: usize = 16;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0; Self::SIZE];
        put(&mut b, 0, &self.format.sample_rate.to_le_bytes());
        put(&mut b, 4, &self.format.channels.to_le_bytes());
        put(&mut b, 6, &self.format.container_bits.to_le_bytes());
        put(&mut b, 8, &self.format.valid_bits.to_le_bytes());
        // 10: reserved, 0
        put(&mut b, 12, &self.target_us.to_le_bytes());
        b
    }

    /// None if the format is not one of those above, a reserved field is not 0
    /// or the target is too long
    pub fn decode(b: &[u8; Self::SIZE]) -> Option<Self> {
        let format = Format {
            sample_rate: u32_at(b, 0),
            channels: u16_at(b, 4),
            container_bits: u16_at(b, 6),
            valid_bits: u16_at(b, 8),
        };
        let target_us = u32_at(b, 12);
        let sound = offers(format.sample_rate)
            && format.channels == 2
            && matches!(format.container_bits, 16 | 32)
            && (16..=format.container_bits).contains(&format.valid_bits)
            && u16_at(b, 10) == 0
            && target_us <= MAX_TARGET_US;
        sound.then_some(Self { format, target_us })
    }
}

/// The answer to a write
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Written {
    /// Frames of earlier writes that were not recorded yet when this one came.
    /// Below 0: this one came that many frames too late.
    pub fill: i32,
    /// The rate of the recording that started last; 0 while there is none.
    /// A recording at another rate than the writes gets silence.
    pub recording: u32,
    /// How often the cable had to start anew, because a write came too late
    pub restarts: u32,
    /// Frames the cable left out, because too many were waiting
    pub skipped: u64,
    /// How many frames of [`Self::fill`] do not stay, whatever the rate is:
    /// the cable stood still and catches up with them, or leaves them out. A
    /// driver before 2.4 says 0. More than `fill` while the program itself
    /// still has audio from that time.
    pub catching_up: u32,
}

impl Written {
    pub const SIZE: usize = 24;

    /// The frames for [`Control`](crate::rate::Control): those that only the
    /// rate can change
    pub fn lasting(&self) -> i32 {
        self.fill.saturating_sub_unsigned(self.catching_up)
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0; Self::SIZE];
        put(&mut b, 0, &self.fill.to_le_bytes());
        put(&mut b, 4, &self.recording.to_le_bytes());
        put(&mut b, 8, &self.restarts.to_le_bytes());
        put(&mut b, 12, &self.catching_up.to_le_bytes());
        put(&mut b, 16, &self.skipped.to_le_bytes());
        b
    }

    /// None unless `b` is exactly [`Self::SIZE`] long
    pub fn decode(b: &[u8]) -> Option<Self> {
        (b.len() == Self::SIZE).then(|| Self {
            fill: i32_at(b, 0),
            recording: u32_at(b, 4),
            restarts: u32_at(b, 8),
            skipped: u64_at(b, 16),
            catching_up: u32_at(b, 12),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Format = Format { sample_rate: 48_000, channels: 2, container_bits: 16, valid_bits: 16 };

    /// As numbers: a change here breaks every installed driver
    #[test]
    fn the_layouts_are_fixed() {
        let h = WriteHeader { format: F, target_us: 40_000 };
        assert_eq!(h.to_bytes(), [0x80, 0xBB, 0, 0, 2, 0, 16, 0, 16, 0, 0, 0, 0x40, 0x9C, 0, 0]);
        assert_eq!(WriteHeader::decode(&h.to_bytes()), Some(h));
        let w = Written { fill: -2, recording: 48_000, restarts: 3, skipped: 1 << 40, catching_up: 5 };
        assert_eq!(w.to_bytes()[..12], [0xFE, 0xFF, 0xFF, 0xFF, 0x80, 0xBB, 0, 0, 3, 0, 0, 0]);
        assert_eq!(w.to_bytes()[12..], [5, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(Written::decode(&w.to_bytes()), Some(w));
        assert_eq!(w.lasting(), -7);
        assert_eq!(Written::decode(&w.to_bytes()[1..]), None);
    }

    /// Its answer has a 0 there: everything stays as it was
    #[test]
    fn an_older_driver_tells_only_the_fill() {
        let mut old = Written { fill: 9_600, catching_up: 7_000, ..Written::default() }.to_bytes();
        old[12..16].fill(0);
        assert_eq!(Written::decode(&old).unwrap().lasting(), 9_600);
    }

    #[test]
    fn refuses_what_the_cable_cannot_carry() {
        let takes = |format, target_us| WriteHeader::decode(&WriteHeader { format, target_us }.to_bytes()).is_some();
        assert!(takes(F, 0) && takes(F, MAX_TARGET_US));
        assert!(takes(Format { container_bits: 32, valid_bits: 24, ..F }, 0));
        assert!(!takes(F, MAX_TARGET_US + 1));
        assert!(!takes(Format { sample_rate: 16_000, ..F }, 0));
        assert!(!takes(Format { channels: 1, ..F }, 0));
        assert!(!takes(Format { container_bits: 24, ..F }, 0));
        assert!(!takes(Format { valid_bits: 17, ..F }, 0));
        assert!(!takes(Format { valid_bits: 0, ..F }, 0));
        let mut reserved = WriteHeader { format: F, target_us: 0 }.to_bytes();
        reserved[10] = 1;
        assert_eq!(WriteHeader::decode(&reserved), None);
    }
}
