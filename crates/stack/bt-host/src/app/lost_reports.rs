//! Packets the controller sent and BTstack still counts as held.
//!
//! BTstack adds a packet to its link's count when it hands it over, and takes
//! it off with Number Of Completed Packets. When the read of such an event
//! fails, the count stays too high for as long as the link lasts. A UB600
//! failed six reads in the minute after Windows started. From then on most of
//! its six buffers looked taken: packets went out almost one by one, and a
//! new channel map ([`super::bad_channels`]) waited for an empty controller
//! that never came. The media rested 21 times for one, and 722 packets were
//! lost over it.
//!
//! So after a failed read the media rests for a moment. The controller sends
//! what it has, and says so for each packet. When it has been silent for a
//! while, whatever is left of the count was sent before, and BTstack is told.
//! Watching for the lowest count needs no rest, but it told nothing on a link
//! in trouble: with media always queued, the count never comes down.

use super::*;

/// The media rests this long after the last failed read: they come in groups
const AFTER: Duration = Duration::from_secs(1);
/// A controller with packets left completes one in this time: 13 tries. In
/// the middle of 184 rests for a map, one sent all it held in 40 ms.
const SILENT: Duration = Duration::from_millis(50);
/// The media goes on after this long in any case
const REST_MOST: Duration = Duration::from_millis(150);
/// If that was not enough to tell, the next rest comes this much later
const NEXT: Duration = Duration::from_secs(5);
const TICK_MS: u32 = 10;

#[derive(Debug, Default)]
pub(super) struct LostReports {
    /// Reads that had failed when last asked
    failed: u32,
    /// When to count again
    due: Option<Instant>,
    /// The media rests for it since then
    rests: Option<Instant>,
    /// The controller's last report for the stream's link. Those for other
    /// links, such as a second pair of headphones, do not break its silence.
    last: Option<Instant>,
    /// The link and the packets BTstack is about to be told of
    told: Option<(u16, u16)>,
}

impl LostReports {
    /// `failed`: the reads of the controller's events that have failed in
    /// this run. Each may have lost one or more.
    fn reads_failed(&mut self, now: Instant, failed: u32) {
        if std::mem::replace(&mut self.failed, failed) != failed {
            self.due = Some(now + AFTER);
        }
    }

    /// The controller should have run empty and did not. Without a failed read
    /// in this run no report is lost: then the link is bad, and what the
    /// controller holds is really there.
    pub fn suspect(&mut self, now: Instant) {
        if self.failed > 0 {
            self.due.get_or_insert(now + AFTER);
        }
    }

    /// The controller reported packets of the stream's link
    pub fn completed(&mut self, now: Instant) {
        self.last = Some(now);
    }

    fn due(&self, now: Instant) -> bool {
        self.rests.is_none() && self.due.is_some_and(|due| now >= due)
    }

    /// The media rests to see what the controller holds
    pub fn counting(&self) -> bool {
        self.rests.is_some()
    }

    /// The stream ended, or something else needs the rest: later
    pub fn put_off(&mut self) {
        self.rests = None;
    }

    /// Whether this report is the one BTstack was told with: it says nothing
    /// of how long the packets took
    pub fn own(&mut self, handle: u16, packets: u16) -> bool {
        self.told.take_if(|told| *told == (handle, packets)).is_some()
    }

    /// The media rests since `rest`, and `held` packets are left by BTstack's
    /// count. How many of those were sent before, once the media may go on.
    fn recount(&mut self, now: Instant, rest: Instant, held: u32) -> Option<u32> {
        let silent = now.saturating_duration_since(self.last.map_or(rest, |last| last.max(rest)));
        if held == 0 || silent >= SILENT {
            self.due = None;
            return Some(held);
        }
        if now.saturating_duration_since(rest) < REST_MOST {
            return None;
        }
        self.due = Some(now + NEXT);
        Some(0)
    }
}

impl HostApp {
    /// With each report, and once a second in case none comes any more
    pub(super) fn recount_if_in_doubt(&mut self, stack: &Stack, now: Instant) {
        self.lost.reads_failed(now, stack.event_reads_failed());
        if !self.lost.due(now) || self.bad.needs_rest() {
            return;
        }
        self.bad.rest(self.media_held(stack), now + REST_MOST);
        self.lost.rests = Some(now);
        stack.timer_start(TIMER_RECOUNT, TICK_MS);
    }

    pub(super) fn recount_tick(&mut self, stack: &Stack) {
        let Some((rest, acl)) = self.lost.rests.zip(self.media_acl) else { return };
        let held = self.media_held(stack);
        let Some(sent) = self.lost.recount(Instant::now(), rest, held) else {
            stack.timer_start(TIMER_RECOUNT, TICK_MS);
            return;
        };
        self.lost.rests = None;
        self.bad.rest_over();
        if sent == 0 {
            self.kick_media(stack);
            return;
        }
        tracing::warn!(
            "{sent} packet(s) had gone out without a report from the controller; they no longer count as held ({} ms)",
            rest.elapsed().as_millis()
        );
        // BTstack has buffers again when it hears it, and the media goes on
        let sent = u16::try_from(sent).unwrap_or(u16::MAX);
        self.lost.told = Some((acl, sent));
        stack.packets_completed(acl, sent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn after_a_failed_read() -> LostReports {
        LostReports { failed: 1, ..Default::default() }
    }

    /// A rest with `held` packets by the count, of which `real` complete, one
    /// every `each` ms. What was found, and after how many ms.
    fn rest(lost: &mut LostReports, start: Instant, held: u32, real: u32, each: u32) -> (u32, u32) {
        for ms in (0..).step_by(TICK_MS as usize) {
            let sent = (ms / each).min(real);
            if sent > 0 {
                lost.completed(start + MS * (sent * each));
            }
            if let Some(found) = lost.recount(start + MS * ms, start, held - sent) {
                return (found, ms);
            }
        }
        unreachable!()
    }

    #[test]
    fn a_failed_read_calls_for_a_rest() {
        let now = Instant::now();
        let mut lost = LostReports::default();
        lost.reads_failed(now, 0);
        assert!(!lost.due(now + AFTER));
        lost.reads_failed(now, 1);
        assert!(!lost.due(now));
        // Another one half a second later: a second after that one
        lost.reads_failed(now + AFTER / 2, 2);
        assert!(!lost.due(now + AFTER));
        assert!(lost.due(now + AFTER * 3 / 2));
        // Not while it rests already
        lost.rests = Some(now + AFTER * 3 / 2);
        assert!(!lost.due(now + AFTER * 2));
        lost.put_off();
        assert!(lost.due(now + AFTER * 2));
    }

    #[test]
    fn a_bad_link_alone_is_no_lost_report() {
        let now = Instant::now();
        let mut lost = LostReports::default();
        lost.suspect(now);
        assert!(!lost.due(now + AFTER));
        let mut lost = after_a_failed_read();
        lost.suspect(now);
        assert!(lost.due(now + AFTER));
    }

    #[test]
    fn what_never_completes_was_sent_before() {
        let now = Instant::now();
        let mut lost = after_a_failed_read();
        lost.suspect(now);
        // Two of the six go out in 16 ms, and nothing comes for 50 more
        assert_eq!(rest(&mut lost, now, 6, 2, 8), (4, 70));
        assert!(!lost.due(now + NEXT * 2));
        // All six: nothing goes out any more
        let later = now + NEXT;
        lost.suspect(later);
        assert_eq!(rest(&mut lost, later, 6, 0, 8), (6, 50));
    }

    #[test]
    fn a_controller_that_runs_empty_lost_nothing() {
        let now = Instant::now();
        let mut lost = after_a_failed_read();
        lost.suspect(now);
        assert_eq!(rest(&mut lost, now, 6, 6, 6), (0, 40));
        assert!(!lost.due(now + NEXT * 2));
    }

    /// Six packets a bad link needs 40 ms each for: not enough rest to tell
    #[test]
    fn a_slow_link_is_asked_again_later() {
        let now = Instant::now();
        let mut lost = after_a_failed_read();
        lost.suspect(now);
        assert_eq!(rest(&mut lost, now, 6, 6, 40), (0, 150));
        assert!(!lost.due(now + NEXT));
        assert!(lost.due(now + NEXT + REST_MOST));
    }

    #[test]
    fn its_own_report_is_known_once() {
        let mut lost = LostReports { told: Some((0x0B, 4)), ..Default::default() };
        assert!(!lost.own(0x0B, 1), "the controller's, just before");
        assert!(lost.own(0x0B, 4));
        assert!(!lost.own(0x0B, 4));
    }
}
