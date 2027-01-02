//! The stack's end of the media queue, what is counted of the audio on its
//! way out ([`LinkStats`]), and the watch for a link that takes no more

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bt_engine::Time;
use bt_proto::BdAddr;
use media_queue::LinkStats;
use media_queue::media::{MediaPacket, RTP_HEADER_SIZE, StreamingFlag, drop_stale_later};
use media_queue::stats::MEDIA_QUEUE_PACKETS;

/// How often a running stream is looked at
pub const TICK: Duration = Duration::from_secs(1);
/// Packets wait in the controller and none went out for this long: the link
/// is stuck (#86). A good one sends some every few milliseconds, a slow one
/// dozens a second.
const STALL_AFTER: Duration = Duration::from_secs(5);
/// In front of each L2CAP packet, in its first ACL packet
const L2CAP_HEADER_SIZE: usize = 4;
/// Media packets [`crate::Tuning::packet_dump`] shows, and bytes of each
const DUMPED_PACKETS: u32 = 6;
const DUMPED_BYTES: usize = 24;

pub struct Media {
    queue: rtrb::Consumer<MediaPacket>,
    streaming: StreamingFlag,
    /// A message about queued audio is on its way
    woken: Arc<AtomicBool>,
    stats: Arc<LinkStats>,
    /// Where the audio goes
    addr: Option<BdAddr>,
    /// Who reported the playout delay told now
    delay_from: Option<BdAddr>,
    /// Bytes an ACL packet holds
    acl_len: usize,
    /// How much longer than usual a packet may wait
    spared: Duration,
    /// Since when the next packet waits for room in the controller
    waiting: Option<Instant>,
    last_sent: Option<Instant>,
    /// Packets the controller has completed on the stream's link, and when
    /// that last changed
    completed: u64,
    completed_at: Option<Instant>,
    flushed: u64,
    dumped: u32,
    tick: Option<Time>,
    /// Since when nothing was completed while packets waited, and how many
    /// were then
    stuck: Option<(Time, u64)>,
}

impl Media {
    pub fn new(
        queue: rtrb::Consumer<MediaPacket>,
        streaming: StreamingFlag,
        woken: Arc<AtomicBool>,
        stats: Arc<LinkStats>,
    ) -> Media {
        Media {
            queue,
            streaming,
            woken,
            stats,
            addr: None,
            delay_from: None,
            acl_len: 0,
            spared: Duration::ZERO,
            waiting: None,
            last_sent: None,
            completed: 0,
            completed_at: None,
            flushed: 0,
            dumped: 0,
            tick: None,
            stuck: None,
        }
    }

    pub fn set_acl_len(&mut self, len: u16) {
        self.acl_len = len.into();
    }

    pub fn acl_len(&self) -> u16 {
        u16::try_from(self.acl_len).unwrap_or(u16::MAX)
    }

    /// The device the stream that plays goes to
    pub fn playing(&self) -> Option<BdAddr> {
        self.addr.filter(|_| self.streaming.load(Ordering::Acquire))
    }

    /// Audio is ready and has no room yet
    pub fn waits(&self) -> bool {
        self.waiting.is_some() && self.playing().is_some()
    }

    /// How much longer than usual a packet may wait in the queue from now on
    pub fn spare(&mut self, wait: Duration) {
        self.spared = wait;
    }

    /// The encode thread queued audio
    pub fn on_queued(&mut self) {
        // Before looking into the queue: what comes after wakes again
        self.woken.store(false, Ordering::Release);
        self.drop_stale();
    }

    fn drop_stale(&mut self) {
        let dropped = drop_stale_later(&mut self.queue, &self.stats, Instant::now(), self.spared);
        if dropped > 0 {
            let n = self.stats.queue_drops.load(Ordering::Relaxed);
            if n <= 10 || n.is_power_of_two() {
                let queued = self.queue.slots();
                tracing::debug!("media: dropped {dropped} old packet(s), {queued} queued, {n} queue drop(s) so far");
            }
        }
    }

    /// A stream to `addr` plays from now on. How many packets were left of
    /// an earlier one, which are too old.
    pub fn start(&mut self, addr: BdAddr, now: Time, completed: u64) -> usize {
        // Never more than the queue holds: the encode thread may go on
        let stale = (0..MEDIA_QUEUE_PACKETS).take_while(|_| self.queue.pop().is_ok()).count();
        self.stats.queue_depth.store(0, Ordering::Relaxed);
        self.stats.queue_wait_ms.store(0, Ordering::Relaxed);
        self.addr = Some(addr);
        self.waiting = None;
        self.last_sent = None;
        self.completed = completed;
        self.completed_at = None;
        self.stuck = None;
        self.tick = Some(now + TICK);
        self.stats.mark_stream_start();
        self.streaming.store(true, Ordering::Release);
        stale
    }

    /// The device did not suspend after all
    pub fn resume(&mut self, addr: BdAddr) {
        if self.addr == Some(addr) {
            self.streaming.store(true, Ordering::Release);
        }
    }

    /// The stream to `addr` takes no more audio. What is queued is given
    /// out for the last time.
    pub fn pause(&mut self, addr: BdAddr) -> bool {
        self.addr == Some(addr) && self.streaming.swap(false, Ordering::AcqRel)
    }

    /// The stream to `addr` is suspended
    pub fn suspended(&mut self, addr: BdAddr) {
        if self.addr == Some(addr) {
            self.streaming.store(false, Ordering::Release);
            self.addr = None;
            self.tick = None;
            self.stats.record_controller_backlog(0);
        }
    }

    /// The stream to `addr` is gone
    pub fn closed(&mut self, addr: BdAddr) {
        self.suspended(addr);
        if self.delay_from.take_if(|a| *a == addr).is_some() {
            self.stats.set_sink_delay(None);
        }
    }

    pub fn end(&mut self) {
        self.streaming.store(false, Ordering::Release);
    }

    /// The next packet, whether or not it is still in time
    pub fn pop(&mut self) -> Option<MediaPacket> {
        let p = self.queue.pop().ok()?;
        self.stats.queue_depth.store(self.queue.slots() as u32, Ordering::Relaxed);
        Some(p)
    }

    /// The next packet for a controller that has `room` or not
    pub fn next(&mut self, room: bool) -> Option<MediaPacket> {
        if self.queue.is_empty() {
            return None;
        }
        let since = *self.waiting.get_or_insert_with(Instant::now);
        if !room {
            return None;
        }
        self.waiting = None;
        self.stats.timing.can_send_wait_us.record_duration(since.elapsed());
        self.drop_stale();
        self.pop()
    }

    /// Shows the first packets of a run
    pub fn dump(&mut self, p: &MediaPacket) {
        if p.rtp && self.dumped < DUMPED_PACKETS {
            self.dumped += 1;
            let head: Vec<String> = p.payload().iter().take(DUMPED_BYTES).map(|b| format!("{b:02X}")).collect();
            tracing::info!("media packet: {} bytes, ts {}: {}", p.payload().len(), p.timestamp, head.join(" "));
        }
    }

    /// The packet went to the engine, which took it or not
    pub fn on_sent(&mut self, p: &MediaPacket, taken: bool) {
        if !taken {
            let n = self.stats.send_errors.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 10 || n.is_power_of_two() {
                tracing::warn!("media packet of {} bytes not sent ({n} so far)", p.payload().len());
            }
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last_sent.replace(now) {
            self.stats.timing.send_gap_us.record_duration(now - last);
        }
        let bytes = p.payload().len() + if p.rtp { RTP_HEADER_SIZE } else { 0 };
        let acl = (bytes + L2CAP_HEADER_SIZE).div_ceil(self.acl_len.max(1));
        self.stats.packets_sent.fetch_add(1, Ordering::Relaxed);
        self.stats.bytes_sent.fetch_add(bytes as u64, Ordering::Relaxed);
        self.stats.acl_packets_sent.fetch_add(acl as u64, Ordering::Relaxed);
    }

    /// What the controller holds of the stream's link, and has completed
    pub fn on_controller(&mut self, waiting: u16, completed: u64) {
        if completed != self.completed {
            self.completed = completed;
            let now = Instant::now();
            if let Some(last) = self.completed_at.replace(now) {
                self.stats.timing.completed_gap_us.record_duration(now - last);
            }
            self.stats.timing.completed_events.fetch_add(1, Ordering::Relaxed);
        } else if self.stats.controller_backlog.load(Ordering::Relaxed) == u32::from(waiting) {
            return;
        }
        self.stats.record_controller_backlog(waiting.into());
    }

    /// Media packets the controller has dropped so far
    pub fn on_flushed(&mut self, flushed: u64) {
        if flushed != self.flushed {
            self.stats.controller_flushes.fetch_add(flushed - self.flushed, Ordering::Relaxed);
            self.flushed = flushed;
        }
    }

    pub fn set_sink_delay(&mut self, addr: BdAddr, delay: u16) {
        // It may come before the start, when nothing plays elsewhere
        if self.playing().is_none_or(|a| a == addr) {
            self.delay_from = Some(addr);
            self.stats.set_sink_delay(Some(delay));
        }
    }

    pub fn next_tick(&self) -> Option<Time> {
        self.tick
    }

    /// Looks at the stream when it is time: how long its link has been
    /// stuck with how many packets, once it is
    pub fn on_tick(&mut self, now: Time, waiting: u16, completed: u64) -> Option<(Duration, u16)> {
        self.tick.take_if(|t| *t <= now)?;
        self.tick = Some(now + TICK);
        match self.stuck {
            _ if waiting == 0 || !self.streaming.load(Ordering::Acquire) => self.stuck = None,
            Some((since, at)) if at == completed => {
                let took = now.saturating_sub(since);
                if took >= STALL_AFTER {
                    self.stuck = None;
                    return Some((took, waiting));
                }
            }
            _ => self.stuck = Some((now, completed)),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: BdAddr = BdAddr([1; 6]);
    const B: BdAddr = BdAddr([2; 6]);

    fn media() -> (media_queue::MediaSink, Media, Arc<LinkStats>) {
        let stats = Arc::new(LinkStats::default());
        let (sink, queue, streaming) = media_queue::media::queue(stats.clone(), Arc::new(|| {}));
        let mut m = Media::new(queue, streaming, Arc::default(), stats.clone());
        m.set_acl_len(100);
        (sink, m, stats)
    }

    fn packet(len: usize, rtp: bool) -> MediaPacket {
        MediaPacket { len: len as u16, rtp, ..MediaPacket::default() }
    }

    #[test]
    fn what_goes_out_is_counted() {
        let (mut sink, mut m, stats) = media();
        assert!(!sink.send(&packet(1, true)));
        assert_eq!(m.start(A, Time::ZERO, 7), 0);
        assert!(sink.send(&packet(185, true)) && sink.send(&packet(184, false)) && sink.send(&packet(500, true)));
        assert!(m.next(false).is_none());
        for taken in [true, true, false] {
            let p = m.next(true).unwrap();
            m.on_sent(&p, taken);
        }
        assert!(m.next(true).is_none());
        let r = Ordering::Relaxed;
        assert_eq!((stats.packets_sent.load(r), stats.bytes_sent.load(r)), (2, 185 + 12 + 184));
        // 201 bytes with the headers take three, 188 two
        assert_eq!((stats.acl_packets_sent.load(r), stats.send_errors.load(r)), (3 + 2, 1));
        m.on_controller(5, 7);
        m.on_controller(3, 9);
        m.on_flushed(4);
        m.on_flushed(4);
        assert_eq!((stats.controller_backlog.load(r), stats.controller_backlog_peak.take()), (3, 5));
        assert_eq!((stats.timing.completed_events.load(r), stats.controller_flushes.load(r)), (1, 4));
        // The next stream does not play what is left of this one
        assert!(sink.send(&packet(1, true)));
        assert!(m.pause(A) && !m.pause(A) && !m.pause(B));
        assert_eq!(m.start(A, Time::ZERO, 9), 1);
        m.set_sink_delay(A, 1500);
        m.set_sink_delay(B, 1);
        m.closed(B);
        assert_eq!(m.playing(), Some(A));
        // The delay is the stream's, also while it is suspended
        m.suspended(A);
        assert_eq!((m.playing(), sink.is_streaming()), (None, false));
        assert_eq!(stats.sink_delay(), Some(Duration::from_millis(150)));
        m.closed(A);
        assert_eq!(stats.sink_delay(), None);
        assert_eq!(stats.stream_starts.load(r), 2);
    }

    #[test]
    fn only_a_link_that_sends_nothing_is_stuck() {
        let (_sink, mut m, _) = media();
        let run = |m: &mut Media, waiting: u16, step: u64| {
            m.start(A, Time::ZERO, 0);
            (1..60).find_map(|s| m.on_tick(TICK * s, waiting, u64::from(s) * step).map(|r| (s, r)))
        };
        assert_eq!(run(&mut m, 8, 0), Some((6, (STALL_AFTER, 8))));
        assert_eq!(run(&mut m, 8, 1), None);
        assert_eq!(run(&mut m, 0, 0), None);
        // Not a paused one either
        m.start(A, Time::ZERO, 0);
        m.pause(A);
        assert!((1..60).all(|s| m.on_tick(TICK * s, 8, 0).is_none()));
    }
}
