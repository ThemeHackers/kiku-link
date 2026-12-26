//! Counts the packets of a stream by the numbers in their RTP headers
//! (RFC 3550, 5.1).

use std::fmt;

/// What came over the media channel, from its opening to its end
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    /// The codec's packets have an RTP header
    rtp: bool,
    pub packets: u64,
    pub bytes: u64,
    /// Numbers that were left out
    pub lost: u64,
    /// Packets with a number that had been passed already
    pub late: u64,
    /// Packets with an earlier time than the one before
    pub back_in_time: u64,
    /// Packets that are cut short, or are no RTP
    pub broken: u64,
    last: Option<(u16, u32)>,
}

impl Counts {
    pub fn new(rtp: bool) -> Counts {
        Counts { rtp, packets: 0, bytes: 0, lost: 0, late: 0, back_in_time: 0, broken: 0, last: None }
    }

    pub fn add(&mut self, packet: &[u8]) {
        self.packets += 1;
        self.bytes += packet.len() as u64;
        if !self.rtp {
            return;
        }
        let &[first, _, a, b, c, d, e, f, _, _, _, _, _, ..] = packet else {
            self.broken += 1;
            return;
        };
        const VERSION_2: u8 = 2;
        if first >> 6 != VERSION_2 {
            self.broken += 1;
            return;
        }
        let (number, time) = (u16::from_be_bytes([a, b]), u32::from_be_bytes([c, d, e, f]));
        if let Some((last_number, last_time)) = self.last {
            // Both wrap around: less than half the range is forward
            let step = number.wrapping_sub(last_number);
            if step == 0 || step > u16::MAX / 2 {
                self.late += 1;
                return;
            }
            self.lost += u64::from(step - 1);
            if time.wrapping_sub(last_time) > u32::MAX / 2 {
                self.back_in_time += 1;
            }
        }
        self.last = Some((number, time));
    }
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} packets, {} bytes", self.packets, self.bytes)?;
        if self.rtp {
            let Counts { lost, late, back_in_time, broken, .. } = self;
            write!(f, ", {lost} lost, {late} late, {back_in_time} back in time, {broken} broken")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(number: u16, time: u32) -> Vec<u8> {
        [&[0x80, 0x60][..], &number.to_be_bytes(), &time.to_be_bytes(), &[0; 4], &[7]].concat()
    }

    #[test]
    fn gaps_and_wrong_times_are_counted() {
        let mut counts = Counts::new(true);
        for (number, time) in [(65534, u32::MAX - 10), (65535, 100), (0, 200), (3, 500), (2, 400), (4, 450)] {
            counts.add(&packet(number, time));
        }
        counts.add(&[0x80; 12]);
        counts.add(&[0; 20]);
        assert_eq!(counts.to_string(), "8 packets, 110 bytes, 2 lost, 1 late, 1 back in time, 2 broken");
    }

    #[test]
    fn without_a_header_only_packets_are_counted() {
        let mut counts = Counts::new(false);
        counts.add(&[1, 2, 3]);
        assert_eq!(counts.to_string(), "1 packets, 3 bytes");
    }
}
