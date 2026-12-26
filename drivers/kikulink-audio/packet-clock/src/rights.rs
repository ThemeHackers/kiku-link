//! Which part of a playing stream is copy-protected.
//!
//! Windows sets a stream's rights at any time, but they are for the audio, and
//! some of it is still in the buffer when they change. So this counts in
//! stream positions: audio that was, or may have been, written while the
//! stream was protected stays silent, also after the protection has ended.

/// The protection of one stream. Positions are bytes, as in [`crate::PacketClock`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Protection {
    on: bool,
    /// Audio before this position stays silent after the protection ended
    until: u64,
}

impl Protection {
    /// Whether the stream is protected now
    pub const fn on(&self) -> bool {
        self.on
    }

    /// Windows sets the stream's rights. A cable hands audio to other
    /// programs, which is a copy as well as a digital output, so either right
    /// alone silences it.
    ///
    /// `reached`: up to where the audio is known to be written or played.
    /// `packet`: the length of a packet. A program can be ahead by one that it
    /// has written and not announced yet, or by the whole of a looped buffer.
    /// `block`: the length of a frame.
    pub fn set(&mut self, copy_protect: bool, no_digital_output: bool, reached: u64, packet: u32, block: u32) {
        let on = copy_protect || no_digital_output;
        if self.on && !on {
            let end = reached.saturating_add(u64::from(packet));
            self.until = self.until.max(end.checked_next_multiple_of(u64::from(block.max(1))).unwrap_or(u64::MAX));
        }
        self.on = on;
    }

    /// The stream goes back from `reached` to position 0 and keeps its buffer.
    pub fn reset(&mut self, reached: u64, packet: u32) {
        // What is left in the buffer may be protected audio
        self.until = if self.until > reached { u64::from(packet) } else { 0 };
    }

    /// The stream gets a new, empty buffer and starts at position 0. Its
    /// rights stay.
    pub fn new_buffer(&mut self) {
        self.until = 0;
    }

    /// Whether the audio at position `at` has to be silent, and for how many
    /// of the next `bytes` bytes the answer is the same
    pub fn part(&self, at: u64, bytes: u64) -> (bool, u64) {
        if self.on {
            (true, bytes)
        } else if at < self.until {
            (true, bytes.min(self.until - at))
        } else {
            (false, bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: u32 = 3840;
    const BLOCK: u32 = 8;

    fn set(p: &mut Protection, on: bool, reached: u64) {
        p.set(on, false, reached, PACKET, BLOCK);
    }

    #[test]
    fn either_right_silences_everything() {
        for (copy, digital, silent) in
            [(false, false, false), (true, false, true), (false, true, true), (true, true, true)]
        {
            let mut p = Protection::default();
            p.set(copy, digital, 0, PACKET, BLOCK);
            assert_eq!((p.on(), p.part(0, 100), p.part(1 << 40, 8)), (silent, (silent, 100), (silent, 8)));
        }
    }

    #[test]
    fn what_was_written_under_protection_stays_silent() {
        let mut p = Protection::default();
        set(&mut p, true, 0);
        set(&mut p, false, 10_000);
        assert!(!p.on());
        // One more packet can be written already, up to a whole frame
        assert_eq!(p.part(0, 100), (true, 100));
        assert_eq!(p.part(13_000, 5000), (true, 840));
        assert_eq!(p.part(13_840, 5000), (false, 5000));
        let mut p = Protection::default();
        set(&mut p, true, 0);
        set(&mut p, false, 10_001);
        assert_eq!(p.part(13_840, 5000), (true, 8));
    }

    #[test]
    fn rights_that_do_not_change_change_nothing() {
        let mut p = Protection::default();
        set(&mut p, false, 10_000);
        assert_eq!(p.part(0, 8), (false, 8));
        set(&mut p, true, 10_000);
        set(&mut p, true, 20_000);
        set(&mut p, false, 30_000);
        let ended = p;
        set(&mut p, false, 90_000);
        assert_eq!(p, ended);
    }

    #[test]
    fn a_second_protection_never_opens_the_first_ones_audio() {
        let mut p = Protection::default();
        set(&mut p, true, 0);
        set(&mut p, false, 80_000);
        set(&mut p, true, 0);
        set(&mut p, false, 40_000);
        assert_eq!(p.part(83_000, 1000), (true, 840));
    }

    #[test]
    fn a_reset_keeps_the_rights_and_covers_the_old_buffer() {
        let mut p = Protection::default();
        set(&mut p, true, 0);
        p.reset(50_000, PACKET);
        assert_eq!(p.part(1 << 30, 8), (true, 8));
        set(&mut p, false, 10_000);
        let mut played = p;
        p.reset(10_000, PACKET);
        assert_eq!(p.part(0, 10_000), (true, u64::from(PACKET)));
        // The protected audio was over long ago
        played.reset(50_000, PACKET);
        assert_eq!(played.part(0, 8), (false, 8));
        p.new_buffer();
        assert_eq!(p.part(0, 8), (false, 8));
        p = Protection::default();
        set(&mut p, true, 0);
        p.new_buffer();
        assert!(p.on() && p.part(0, 8).0);
    }
}
