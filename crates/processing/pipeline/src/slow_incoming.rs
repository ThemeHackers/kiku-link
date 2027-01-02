//! Opening the link from the PC when the one the headphones opened is slow.
//!
//! A Barrot adapter carried 82 packets/s on every link the headphones had
//! opened themselves (turned on after the PC woke up, say) and 187 on every
//! link the PC opened, also right after and without restarting the adapter
//! (issue #1298). LDAC at 990 kbps then lost 56 % of its audio with a strong
//! signal, for as long as the link was up. So when a link the device opened
//! loses [`LOSS_PCT`] % of the audio or more for [`SECONDS`] seconds in a
//! row although the signal is good, the session drops it and connects again
//! from the PC: once, until a link the PC opened has carried a stream.

use std::time::{Duration, Instant};

/// The share of the audio a second has to lose to count (%)
const LOSS_PCT: u64 = 40;
/// Seconds like that in a row
const SECONDS: u32 = 8;
/// The least RSSI of a good signal: within the golden receive range or
/// above. The losses of a weak signal came with -17 and below.
const GOOD_RSSI: i8 = 0;
/// Packets a second needs for its share to count
const MIN_PACKETS: u64 = 10;
const SECOND: Duration = Duration::from_secs(1);
/// A second that took longer had a pause in it (a call, a suspended stream)
const PAUSE: Duration = Duration::from_secs(3);

/// Follows the loss and says when to connect again ([`SlowIncoming::tick`])
#[derive(Debug, Default)]
pub struct SlowIncoming {
    /// When the current second began, and the counters then
    from: Option<(Instant, u64, u64)>,
    bad: u32,
    /// Connected again already, and no link of the PC's played since
    tried: bool,
}

impl SlowIncoming {
    /// Takes the cumulative counters of a playing stream: `dropped` in the
    /// send queue, `made` = those and the ones sent; whether the device
    /// opened the link, and its RSSI (None: not known). True when the link is
    /// to be dropped and opened from the PC.
    pub fn tick(&mut self, now: Instant, dropped: u64, made: u64, by_device: Option<bool>, rssi: Option<i8>) -> bool {
        if by_device == Some(false) {
            self.tried = false;
        }
        if by_device != Some(true) || self.tried {
            self.reset();
            return false;
        }
        let Some((since, d0, m0)) = self.from else {
            self.from = Some((now, dropped, made));
            return false;
        };
        let took = now.duration_since(since);
        if took < SECOND {
            return false;
        }
        self.from = Some((now, dropped, made));
        // A new stack's counters start again
        let (Some(lost), Some(of)) = (dropped.checked_sub(d0), made.checked_sub(m0)) else {
            self.bad = 0;
            return false;
        };
        let bad =
            took < PAUSE && of >= MIN_PACKETS && lost * 100 >= of * LOSS_PCT && rssi.is_some_and(|r| r >= GOOD_RSSI);
        self.bad = if bad { self.bad + 1 } else { 0 };
        if self.bad < SECONDS {
            return false;
        }
        self.reset();
        self.tried = true;
        true
    }

    fn reset(&mut self) {
        (self.from, self.bad) = (None, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream fed in 200 ms ticks
    struct Run {
        watch: SlowIncoming,
        now: Instant,
        dropped: u64,
        made: u64,
    }

    impl Run {
        fn new() -> Run {
            Run { watch: SlowIncoming::default(), now: Instant::now(), dropped: 0, made: 0 }
        }

        /// `secs` seconds of 190 packets/s with `lost` of them dropped; the
        /// second it fired in
        fn play(&mut self, secs: u64, lost: u64, by_device: Option<bool>, rssi: Option<i8>) -> Option<u64> {
            let mut fired = None;
            for tick in 0..secs * 5 {
                self.now += Duration::from_millis(200);
                self.dropped += lost / 5;
                self.made += 38;
                if self.watch.tick(self.now, self.dropped, self.made, by_device, rssi) {
                    assert_eq!(fired, None, "once");
                    fired = Some(tick / 5);
                }
            }
            fired
        }
    }

    /// The figures of issue #1298: 82 of 189 packets a second got through
    #[test]
    fn a_slow_link_the_device_opened_is_opened_from_the_pc_once() {
        let mut r = Run::new();
        assert_eq!(r.play(60, 107, Some(true), Some(9)), Some(8));
        // The headphones were faster and opened it again: no endless loop.
        // Nor does a link not known yet start one.
        r.play(1, 107, None, None);
        assert_eq!(r.play(60, 107, Some(true), Some(9)), None);
        // The PC's own link played: the next one of the device's may be
        // dropped again
        r.play(5, 0, Some(false), Some(9));
        assert!(r.play(20, 107, Some(true), Some(9)).is_some());
    }

    #[test]
    fn other_losses_leave_the_link() {
        // The PC opened it: opening it again changes nothing
        assert_eq!(Run::new().play(60, 107, Some(false), Some(9)), None);
        // A weak signal, or one not read
        assert_eq!(Run::new().play(60, 107, Some(true), Some(-17)), None);
        assert_eq!(Run::new().play(60, 107, Some(true), None), None);
        // Some loss, and a burst now and then
        assert_eq!(Run::new().play(60, 60, Some(true), Some(9)), None);
        let mut r = Run::new();
        for _ in 0..10 {
            assert_eq!(r.play(6, 107, Some(true), Some(9)), None);
            assert_eq!(r.play(2, 0, Some(true), Some(9)), None);
        }
    }

    #[test]
    fn a_pause_or_new_counters_start_over() {
        let mut r = Run::new();
        assert_eq!(r.play(7, 107, Some(true), Some(9)), None);
        r.now += Duration::from_secs(10);
        assert_eq!(r.play(7, 107, Some(true), Some(9)), None);
        (r.dropped, r.made) = (0, 0);
        assert_eq!(r.play(7, 107, Some(true), Some(9)), None);
        assert!(r.play(5, 107, Some(true), Some(9)).is_some());
    }
}
