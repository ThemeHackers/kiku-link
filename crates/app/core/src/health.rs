//! The stream health log: what each part of the stream path did, every few
//! seconds and once more when the stream ends.
//!
//! Issue #84: after a Disconnect / Connect a stream stuttered until the app
//! was restarted, and the log of the two sessions read the same. These lines
//! put numbers on each step, so two sessions can be compared from a log:
//!
//! - capture: audio delivered against the clock, silence the fill added
//!   (no packet for two periods), the longest wait between packets, WASAPI
//!   discontinuities and the audio lost in them, frames the encoder fell
//!   behind on
//! - encode: the longest wait between rounds, the send queue's fill and
//!   drops
//! - send: packets handed to L2CAP and the longest gap between them, the
//!   longest wait for BTstack to allow one (controller buffers full)
//! - air: the longest gap between Number Of Completed Packets events (the
//!   controller got nothing out), the most ACL packets the controller held,
//!   and the longest USB write
//! - radio: RSSI, the AFH channels in use, link quality and failed contacts
//! - process: CPU, threads (a thread left from an earlier stream shows as
//!   more threads and CPU), the system timer resolution
//!
//! The first minute of a stream logs every interval, later ones only every
//! minute or when an interval looks wrong (drops, filled silence while audio
//! plays, an air or send gap over [`GAP_WARN`]).
//!
//! LE Audio streams have a line of their own, logged by the stack ("LE
//! stream health"). [`LeDriverHealth`] adds what BlueCaster driver tells.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use media_queue::LinkStats;
use media_queue::stats::MEDIA_QUEUE_PACKETS;

/// One interval
const INTERVAL: Duration = Duration::from_secs(10);
/// Every interval is logged this long after a stream starts
const VERBOSE_FOR: Duration = Duration::from_secs(60);
/// Later, every this many intervals (and the unusual ones)
const QUIET_EVERY: u32 = 6;
/// A gap this long in what goes out is audible on most sinks
const GAP_WARN: Duration = Duration::from_millis(150);
/// The start of a stream gets a line of its own after this long: drops
/// then come from the stream start, not from the radio (#897)
const STARTUP: Duration = Duration::from_secs(2);

/// Developer mode: every interval is logged for the whole stream
static EVERY_INTERVAL: AtomicBool = AtomicBool::new(false);

/// Log every interval of a stream (developer mode), not only its first
/// minute and the unusual ones
pub fn set_every_interval(on: bool) {
    EVERY_INTERVAL.store(on, Ordering::Relaxed);
}

/// Streams this process ran (the log says which one a line belongs to)
static STREAMS: AtomicU32 = AtomicU32::new(0);

/// What the capture says since the stream started (the caller reads its
/// [`audio_capture::Running`])
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CaptureReading {
    pub filled_frames: u64,
    /// The longest wait between packets since the last reading
    pub packet_gap: Duration,
}

/// Counters at the start of an interval
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Counters {
    packets: u64,
    bytes: u64,
    drops: u64,
    /// Of drops, those the controller dropped after the flush timeout
    flushes: u64,
    send_errors: u64,
    capture_frames: u64,
    capture_dropped: u64,
    silence_frames: u64,
    filled_frames: u64,
    discontinuities: u64,
    lost_frames: u64,
    completed_events: u64,
    cpu: Option<Duration>,
}

/// The longest waits of an interval (or of the whole stream)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Peaks {
    capture_gap: Duration,
    encode_gap: Duration,
    queue_depth: u64,
    send_gap: Duration,
    can_send_wait: Duration,
    completed_gap: Duration,
    usb_write: Duration,
    usb_in_flight: usize,
    controller_backlog: u64,
    driver_reads: DriverReads,
    driver_counts: DriverCounts,
}

/// BlueCaster driver (protocol 1.1 and later): how late the transport
/// picked up reads the driver had completed (hci_transport's
/// take_read_timing). All 0 on WinUSB and older drivers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct DriverReads {
    events: u64,
    event_sum: Duration,
    event_max: Duration,
    /// The part the link's pipe thread took
    event_pipe_max: Duration,
    acl: u64,
    acl_max: Duration,
}

impl DriverReads {
    /// The own driver is a Windows driver: no timed reads elsewhere
    #[cfg(not(windows))]
    fn take() -> DriverReads {
        DriverReads::default()
    }

    #[cfg(windows)]
    fn take() -> DriverReads {
        let (events, acl) = hci_transport::usb_link::driver::take_read_timing();
        let mut r = DriverReads::default();
        if let Some(e) = events {
            r.events = e.reads;
            r.event_sum = e.avg * e.reads.min(u64::from(u32::MAX)) as u32;
            r.event_max = e.max;
            r.event_pipe_max = e.pipe_max;
        }
        if let Some(a) = acl {
            r.acl = a.reads;
            r.acl_max = a.max;
        }
        r
    }

    fn add(&mut self, o: &DriverReads) {
        self.events += o.events;
        self.event_sum += o.event_sum;
        self.event_max = self.event_max.max(o.event_max);
        self.event_pipe_max = self.event_pipe_max.max(o.event_pipe_max);
        self.acl += o.acl;
        self.acl_max = self.acl_max.max(o.acl_max);
    }

    /// " | driver: ..." for the health line; empty without timed reads
    fn line(&self) -> String {
        if self.events == 0 && self.acl == 0 {
            return String::new();
        }
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let avg = self.event_sum.checked_div(self.events.clamp(1, u64::from(u32::MAX)) as u32).unwrap_or_default();
        format!(
            " | driver: event reads picked up <= {:.2} ms (avg {:.3} ms, pipe thread <= {:.2} ms, {} reads), \
             ACL reads <= {:.2} ms ({} reads)",
            ms(self.event_max),
            ms(avg),
            ms(self.event_pipe_max),
            self.events,
            ms(self.acl_max),
            self.acl
        )
    }
}

/// BlueCaster driver (protocol 1.2 and later): what the driver counted
/// itself (hci_transport's take_driver_stats). All 0 on WinUSB and older
/// drivers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct DriverCounts {
    /// USB transfers of every kind
    completed: u64,
    failed: u64,
    timed_out: u64,
    cancelled: u64,
    isoch_packets_failed: u64,
    isoch_gaps: u64,
    completion_max: Duration,
}

impl DriverCounts {
    /// The own driver is a Windows driver: nothing counted elsewhere
    #[cfg(not(windows))]
    fn take() -> DriverCounts {
        DriverCounts::default()
    }

    #[cfg(windows)]
    fn take() -> DriverCounts {
        let Some(s) = hci_transport::usb_link::driver::take_driver_stats() else { return DriverCounts::default() };
        let mut c = DriverCounts {
            isoch_packets_failed: s.isoch_in_packets_failed + s.isoch_out_packets_failed,
            isoch_gaps: s.isoch_gaps,
            completion_max: Duration::from_nanos(s.completion_max.saturating_mul(100)),
            ..Default::default()
        };
        for t in [s.control, s.pipe_in, s.pipe_out, s.isoch_in, s.isoch_out] {
            c.completed += t.completed;
            c.failed += t.failed;
            c.timed_out += t.timed_out;
            c.cancelled += t.cancelled;
        }
        c
    }

    fn add(&mut self, o: &DriverCounts) {
        self.completed += o.completed;
        self.failed += o.failed;
        self.timed_out += o.timed_out;
        self.cancelled += o.cancelled;
        self.isoch_packets_failed += o.isoch_packets_failed;
        self.isoch_gaps += o.isoch_gaps;
        self.completion_max = self.completion_max.max(o.completion_max);
    }

    /// " | driver counted: ..." for the health line; empty without counters
    fn line(&self) -> String {
        if *self == DriverCounts::default() {
            return String::new();
        }
        format!(
            " | driver counted: {} transfers ({} failed, {} timed out, {} cancelled), isochronous packets failed {}, \
             gaps {}, completions <= {:.1} us",
            self.completed,
            self.failed,
            self.timed_out,
            self.cancelled,
            self.isoch_packets_failed,
            self.isoch_gaps,
            self.completion_max.as_secs_f64() * 1e6
        )
    }
}

/// BlueCaster driver's part of the health log for an LE Audio stream or a
/// broadcast: the stack logs the rest itself, on a thread that must not ask
/// the driver. Reading the counters here also refreshes those on the
/// Diagnostics page (hci_transport's driver_facts).
pub(crate) struct LeDriverHealth {
    started: Instant,
    interval_start: Instant,
    session: (DriverReads, DriverCounts),
}

impl LeDriverHealth {
    /// At the start of the stream: what came before is not counted
    pub fn start() -> LeDriverHealth {
        Self::take();
        let now = Instant::now();
        LeDriverHealth { started: now, interval_start: now, session: Default::default() }
    }

    /// Call often (the session loop's tick); logs when an interval is over
    pub fn tick(&mut self) {
        if let Some(line) = self.interval(Instant::now(), Self::take) {
            tracing::info!("LE driver health: {line}");
        }
    }

    /// The stream ends: the whole of it
    pub fn finish(mut self) {
        if let Some(line) = self.summary(Instant::now(), Self::take()) {
            tracing::info!("LE driver health summary: {line}");
        }
    }

    fn take() -> (DriverReads, DriverCounts) {
        (DriverReads::take(), DriverCounts::take())
    }

    /// The line of an interval that is over; `take` is called only then
    fn interval(&mut self, now: Instant, take: impl FnOnce() -> (DriverReads, DriverCounts)) -> Option<String> {
        let elapsed = now - self.interval_start;
        if elapsed < INTERVAL {
            return None;
        }
        self.interval_start = now;
        let taken = take();
        self.add(&taken);
        Self::line(elapsed, &taken)
    }

    fn summary(&mut self, now: Instant, rest: (DriverReads, DriverCounts)) -> Option<String> {
        self.add(&rest);
        Self::line(now - self.started, &self.session)
    }

    fn add(&mut self, (reads, counts): &(DriverReads, DriverCounts)) {
        self.session.0.add(reads);
        self.session.1.add(counts);
    }

    /// None on WinUSB
    fn line(elapsed: Duration, (reads, counts): &(DriverReads, DriverCounts)) -> Option<String> {
        let parts = reads.line() + &counts.line();
        (!parts.is_empty()).then(|| format!("{:.1} s{parts}", elapsed.as_secs_f64()))
    }
}

impl Peaks {
    fn max(&mut self, o: &Peaks) {
        self.driver_reads.add(&o.driver_reads);
        self.driver_counts.add(&o.driver_counts);
        self.capture_gap = self.capture_gap.max(o.capture_gap);
        self.encode_gap = self.encode_gap.max(o.encode_gap);
        self.queue_depth = self.queue_depth.max(o.queue_depth);
        self.send_gap = self.send_gap.max(o.send_gap);
        self.can_send_wait = self.can_send_wait.max(o.can_send_wait);
        self.completed_gap = self.completed_gap.max(o.completed_gap);
        self.usb_write = self.usb_write.max(o.usb_write);
        self.usb_in_flight = self.usb_in_flight.max(o.usb_in_flight);
        self.controller_backlog = self.controller_backlog.max(o.controller_backlog);
    }
}

/// The process side of an interval
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Process {
    /// CPU of all threads over the interval, in % of one core
    cpu_percent: Option<f64>,
    threads: Option<u32>,
    timer: Option<Duration>,
}

fn us(v: u64) -> Duration {
    Duration::from_micros(v)
}

fn ms(d: Duration) -> String {
    format!("{:.0}", d.as_secs_f64() * 1000.0)
}

pub(crate) struct StreamHealth {
    stats: Arc<LinkStats>,
    sample_rate: u32,
    stream: u32,
    started: Instant,
    interval_start: Instant,
    intervals: u32,
    first: Counters,
    prev: Counters,
    session: Peaks,
    worst_cpu: f64,
    first_threads: Option<u32>,
    /// The line for the stream's first [`STARTUP`] is logged
    startup_logged: bool,
}

impl StreamHealth {
    /// At the start of the stream (after the capture started): what came
    /// before is not counted
    pub fn start(stats: Arc<LinkStats>, sample_rate: u32, capture: CaptureReading) -> StreamHealth {
        let stream = STREAMS.fetch_add(1, Ordering::Relaxed) + 1;
        take_peaks(&stats, capture);
        let now = Instant::now();
        let c = counters(&stats, capture);
        let p = Process {
            cpu_percent: None,
            threads: crate::os_hooks::os().process_threads(),
            timer: crate::os_hooks::os().timer_resolution(),
        };
        tracing::info!(
            "stream health: stream {stream} of this process starts{}",
            process_text(&p).map(|t| format!(" ({t})")).unwrap_or_default()
        );
        StreamHealth {
            stats,
            sample_rate,
            stream,
            started: now,
            interval_start: now,
            intervals: 0,
            first: c,
            prev: c,
            session: Peaks::default(),
            worst_cpu: 0.0,
            first_threads: p.threads,
            startup_logged: false,
        }
    }

    /// Call often (the session loop's tick); logs when an interval is over.
    /// `capture` is read only then (it takes the capture's packet gap).
    pub fn tick(&mut self, capture: impl FnOnce() -> CaptureReading) {
        let now = Instant::now();
        if !self.startup_logged && now - self.started >= STARTUP {
            self.startup_logged = true;
            self.log_startup(now - self.started);
        }
        let elapsed = now - self.interval_start;
        if elapsed < INTERVAL {
            return;
        }
        let capture = capture();
        let peaks = take_peaks(&self.stats, capture);
        let c = counters(&self.stats, capture);
        tracing::trace!("health: counters {c:?}, peaks {peaks:?}, capture {capture:?}");
        let process = Process {
            cpu_percent: cpu_percent(self.prev.cpu, c.cpu, elapsed),
            threads: crate::os_hooks::os().process_threads(),
            timer: crate::os_hooks::os().timer_resolution(),
        };
        self.session.max(&peaks);
        self.worst_cpu = self.worst_cpu.max(process.cpu_percent.unwrap_or(0.0));
        self.intervals += 1;
        let d = Delta::between(&self.prev, &c);
        let unusual = d.unusual(&peaks);
        let verbose = now - self.started <= VERBOSE_FOR + INTERVAL / 2
            || self.intervals.is_multiple_of(QUIET_EVERY)
            || EVERY_INTERVAL.load(Ordering::Relaxed);
        if unusual || verbose {
            let line = self.line(elapsed, &d, &peaks, Some(&process));
            if unusual {
                tracing::warn!("stream health {}: {line}", self.stream);
            } else {
                tracing::info!("stream health {}: {line}", self.stream);
            }
        } else {
            tracing::debug!(
                "health interval {} of stream {}: {}",
                self.intervals,
                self.stream,
                self.line(elapsed, &d, &peaks, Some(&process))
            );
        }
        self.prev = c;
        self.interval_start = now;
    }

    /// The stream ends: the whole of it, worst values
    pub fn finish(mut self, capture: CaptureReading) {
        let peaks = take_peaks(&self.stats, capture);
        self.session.max(&peaks);
        let c = counters(&self.stats, capture);
        let elapsed = self.started.elapsed();
        let d = Delta::between(&self.first, &c);
        let threads = crate::os_hooks::os().process_threads();
        let line = self.line(elapsed, &d, &self.session.clone(), None);
        let mut process = Vec::new();
        if let Some(c) = cpu_percent(self.first.cpu, c.cpu, elapsed) {
            process.push(format!("CPU {c:.1}% (worst interval {:.1}%)", self.worst_cpu));
        }
        if let (Some(a), Some(b)) = (self.first_threads, threads) {
            process.push(format!("threads {a} -> {b}"));
        }
        let link = self.stats.link();
        let link = crate::link::link_state_text(&link)
            .map(|t| {
                format!(" | link: {t}, {} role change(s), {} sniff entries", link.role_changes, link.sniff_entries)
            })
            .unwrap_or_default();
        tracing::info!("stream health {} summary: {line}{link} | process: {}", self.stream, process.join(", "));
    }

    /// The stream's first seconds: what was lost while it started. The
    /// interval lines mix these drops with those of the radio.
    fn log_startup(&self, elapsed: Duration) {
        let capture = CaptureReading { filled_frames: self.first.filled_frames, ..Default::default() };
        let d = Delta::between(&self.first, &counters(&self.stats, capture));
        let r = Ordering::Relaxed;
        let line = format!(
            "first {:.1} s: {} pkt, drops {}{}, queue now {}/{}, controller backlog <= {} ACL packets so far",
            elapsed.as_secs_f64(),
            d.packets,
            d.drops,
            drop_split(&d),
            self.stats.queue_depth.load(r),
            MEDIA_QUEUE_PACKETS,
            self.stats.controller_backlog_stream_max.load(r),
        );
        if d.drops > 0 {
            tracing::warn!("stream health {}: {line}", self.stream);
        } else {
            tracing::info!("stream health {}: {line}", self.stream);
        }
    }

    fn line(&self, elapsed: Duration, d: &Delta, p: &Peaks, process: Option<&Process>) -> String {
        let secs = elapsed.as_secs_f64().max(0.001);
        let expected = self.sample_rate as f64 * secs;
        let audio_pct = d.capture_frames as f64 * 100.0 / expected;
        let silence_pct = d.silence_frames as f64 * 100.0 / expected;
        let radio = self.stats.radio();
        let mut s = format!(
            "{secs:.1} s | capture: audio {audio_pct:.1}%, silence {silence_pct:.1}% (filled {} frames), \
             packet gaps <= {} ms, discontinuities {} ({} ms lost), behind {} frames | encode: gaps <= {} ms, queue <= {}/{}, \
             drops {}{} | send: {} pkt ({:.1}/s, {:.0} kbps), gaps <= {} ms, can-send waits <= {} ms, errors {} | \
             air: completed gaps <= {} ms ({} events), controller backlog <= {} ACL packets, USB writes <= {} ms \
             ({} in flight)",
            d.filled_frames,
            ms(p.capture_gap),
            d.discontinuities,
            ms(Duration::from_secs_f64(d.lost_frames as f64 / f64::from(self.sample_rate.max(1)))),
            d.capture_dropped,
            ms(p.encode_gap),
            p.queue_depth,
            MEDIA_QUEUE_PACKETS,
            d.drops,
            drop_split(d),
            d.packets,
            d.packets as f64 / secs,
            d.bytes as f64 * 8.0 / secs / 1000.0,
            ms(p.send_gap),
            ms(p.can_send_wait),
            d.send_errors,
            ms(p.completed_gap),
            d.completed_events,
            p.controller_backlog,
            ms(p.usb_write),
            p.usb_in_flight,
        );
        s += &p.driver_reads.line();
        s += &p.driver_counts.line();
        let mut radio_parts = Vec::new();
        if let Some(r) = radio.rssi {
            radio_parts.push(format!("RSSI {r}"));
        }
        if let Some(n) = radio.afh_in_use {
            radio_parts.push(format!("AFH {n}/79 in use"));
        }
        if !radio.afh_avoided.is_empty() {
            radio_parts.push(format!("avoiding Wi-Fi {}", radio.afh_avoided));
        }
        let link = self.stats.link();
        if let Some(q) = link.link_quality {
            radio_parts.push(format!("link quality {q}"));
        }
        if link.failed_contacts.is_some() {
            radio_parts.push(format!("failed contacts {} this stream", link.failed_contacts_stream));
        }
        if !radio_parts.is_empty() {
            s += &format!(" | radio: {}", radio_parts.join(", "));
        }
        if let Some(t) = process.and_then(process_text) {
            s += &format!(" | process: {t}");
        }
        s
    }
}

/// Where the drops of `d` happened: " (queue n, controller m)", empty
/// without drops
fn drop_split(d: &Delta) -> String {
    if d.drops == 0 {
        return String::new();
    }
    let controller = d.flushes.min(d.drops);
    format!(" (queue {}, controller {controller})", d.drops - controller)
}

fn process_text(p: &Process) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(c) = p.cpu_percent {
        parts.push(format!("CPU {c:.1}%"));
    }
    if let Some(t) = p.threads {
        parts.push(format!("{t} threads"));
    }
    if let Some(t) = p.timer {
        parts.push(format!("timer {:.1} ms", t.as_secs_f64() * 1000.0));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn cpu_percent(before: Option<Duration>, now: Option<Duration>, wall: Duration) -> Option<f64> {
    let (b, n) = (before?, now?);
    (wall > Duration::ZERO).then(|| n.saturating_sub(b).as_secs_f64() * 100.0 / wall.as_secs_f64())
}

fn counters(s: &LinkStats, capture: CaptureReading) -> Counters {
    let r = Ordering::Relaxed;
    Counters {
        packets: s.packets_sent.load(r),
        bytes: s.bytes_sent.load(r),
        // The controller's flushes too: lost on the link all the same
        drops: s.queue_drops.load(r) + s.controller_flushes.load(r),
        flushes: s.controller_flushes.load(r),
        send_errors: s.send_errors.load(r),
        capture_frames: s.capture_frames.load(r),
        capture_dropped: s.capture_dropped_frames.load(r),
        silence_frames: s.silence_frames.load(r),
        filled_frames: capture.filled_frames,
        discontinuities: s.capture_discontinuities.load(r),
        lost_frames: s.capture_lost_frames.load(r),
        completed_events: s.timing.completed_events.load(r),
        cpu: crate::os_hooks::os().process_cpu_time(),
    }
}

fn take_peaks(s: &LinkStats, capture: CaptureReading) -> Peaks {
    let t = &s.timing;
    let (usb_write, usb_in_flight) = hci_transport::usb::take_acl_out_timing();
    Peaks {
        capture_gap: capture.packet_gap,
        encode_gap: us(t.encode_gap_us.take()),
        queue_depth: t.queue_depth_max.take(),
        send_gap: us(t.send_gap_us.take()),
        can_send_wait: us(t.can_send_wait_us.take()),
        completed_gap: us(t.completed_gap_us.take()),
        usb_write,
        usb_in_flight,
        controller_backlog: t.controller_backlog_max.take(),
        driver_reads: DriverReads::take(),
        driver_counts: DriverCounts::take(),
    }
}

/// What changed over an interval
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Delta {
    packets: u64,
    bytes: u64,
    drops: u64,
    flushes: u64,
    send_errors: u64,
    capture_frames: u64,
    capture_dropped: u64,
    silence_frames: u64,
    filled_frames: u64,
    discontinuities: u64,
    lost_frames: u64,
    completed_events: u64,
}

impl Delta {
    fn between(a: &Counters, b: &Counters) -> Delta {
        Delta {
            packets: b.packets.saturating_sub(a.packets),
            bytes: b.bytes.saturating_sub(a.bytes),
            drops: b.drops.saturating_sub(a.drops),
            flushes: b.flushes.saturating_sub(a.flushes),
            send_errors: b.send_errors.saturating_sub(a.send_errors),
            capture_frames: b.capture_frames.saturating_sub(a.capture_frames),
            capture_dropped: b.capture_dropped.saturating_sub(a.capture_dropped),
            silence_frames: b.silence_frames.saturating_sub(a.silence_frames),
            // A new capture (an application that started again) counts
            // from 0
            filled_frames: b.filled_frames.checked_sub(a.filled_frames).unwrap_or(b.filled_frames),
            discontinuities: b.discontinuities.saturating_sub(a.discontinuities),
            lost_frames: b.lost_frames.saturating_sub(a.lost_frames),
            completed_events: b.completed_events.saturating_sub(a.completed_events),
        }
    }

    /// Something a listener may have heard: audio lost before the radio,
    /// silence filled in while audio played, or a long gap in what went
    /// out while packets were sent
    fn unusual(&self, p: &Peaks) -> bool {
        let audio_playing = self.capture_frames > 0;
        self.drops > 0
            || self.send_errors > 0
            || self.capture_dropped > 0
            || (audio_playing && self.filled_frames > 0)
            || (self.packets > 0 && (p.completed_gap >= GAP_WARN || p.send_gap >= GAP_WARN))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_between_counters() {
        let a = Counters { packets: 10, filled_frames: 5, discontinuities: 2, lost_frames: 480, ..Default::default() };
        let b = Counters { packets: 25, filled_frames: 9, discontinuities: 3, lost_frames: 1440, ..Default::default() };
        let d = Delta::between(&a, &b);
        assert_eq!(d.packets, 15);
        assert_eq!(d.filled_frames, 4);
        assert_eq!((d.discontinuities, d.lost_frames), (1, 960));
        // The capture started anew
        let c = Counters { filled_frames: 2, ..b };
        assert_eq!(Delta::between(&b, &c).filled_frames, 2);
    }

    #[test]
    fn what_counts_as_unusual() {
        let quiet = Peaks::default();
        let playing = Delta { capture_frames: 480_000, packets: 500, ..Default::default() };
        assert!(!playing.unusual(&quiet));
        assert!(Delta { drops: 1, ..playing }.unusual(&quiet));
        assert!(Delta { filled_frames: 480, ..playing }.unusual(&quiet));
        // Silence filled while nothing plays is what the fill is for
        assert!(!Delta { capture_frames: 0, filled_frames: 480_000, ..playing }.unusual(&quiet));
        let gap = Peaks { completed_gap: Duration::from_millis(200), ..Default::default() };
        assert!(playing.unusual(&gap));
        assert!(!Delta { packets: 0, ..playing }.unusual(&gap));
    }

    #[test]
    fn drops_split_into_queue_and_controller() {
        assert_eq!(drop_split(&Delta::default()), "");
        assert_eq!(drop_split(&Delta { drops: 12, flushes: 8, ..Default::default() }), " (queue 4, controller 8)");
        assert_eq!(drop_split(&Delta { drops: 3, ..Default::default() }), " (queue 3, controller 0)");
    }

    #[test]
    fn cpu_over_an_interval() {
        let s = Duration::from_secs;
        assert_eq!(cpu_percent(Some(s(1)), Some(s(2)), s(10)), Some(10.0));
        assert_eq!(cpu_percent(None, Some(s(2)), s(10)), None);
    }

    #[test]
    fn peaks_keep_the_worst() {
        let mut a = Peaks { send_gap: Duration::from_millis(20), queue_depth: 3, ..Default::default() };
        a.max(&Peaks { send_gap: Duration::from_millis(10), queue_depth: 9, ..Default::default() });
        assert_eq!((a.send_gap, a.queue_depth), (Duration::from_millis(20), 9));
    }

    #[test]
    fn driver_counts_add_up_and_stay_out_of_the_line_without_any() {
        assert_eq!(DriverCounts::default().line(), "");
        let us = Duration::from_micros;
        let mut a = DriverCounts { completed: 100, failed: 1, completion_max: us(4), ..Default::default() };
        a.add(&DriverCounts {
            completed: 50,
            timed_out: 2,
            cancelled: 3,
            isoch_packets_failed: 6,
            isoch_gaps: 1,
            completion_max: us(9),
            ..Default::default()
        });
        assert_eq!(
            a.line(),
            " | driver counted: 150 transfers (1 failed, 2 timed out, 3 cancelled), isochronous packets failed 6, \
             gaps 1, completions <= 9.0 us"
        );
    }

    #[test]
    fn an_le_stream_logs_the_driver_every_interval_and_in_full_at_the_end() {
        let start = Instant::now();
        let new = || LeDriverHealth { started: start, interval_start: start, session: Default::default() };
        let taken = |completed| (DriverReads::default(), DriverCounts { completed, ..Default::default() });
        let mut h = new();
        // Nothing is asked of the driver before the interval is over
        assert_eq!(h.interval(start + INTERVAL / 2, || panic!("too early")), None);
        let line = h.interval(start + INTERVAL, || taken(100)).expect("a line");
        assert!(line.starts_with("10.0 s | driver counted: 100 transfers"), "{line}");
        assert_eq!(h.interval(start + INTERVAL * 3 / 2, || panic!("too early")), None);
        let line = h.interval(start + INTERVAL * 2, || taken(50)).expect("a line");
        assert!(line.starts_with("10.0 s | driver counted: 50 transfers"), "{line}");
        let line = h.summary(start + INTERVAL * 5 / 2, taken(7)).expect("a line");
        assert!(line.starts_with("25.0 s | driver counted: 157 transfers"), "{line}");
        // WinUSB and older drivers: no line
        let mut h = new();
        assert_eq!(h.interval(start + INTERVAL, Default::default), None);
        assert_eq!(h.summary(start + INTERVAL, Default::default()), None);
    }

    #[test]
    fn driver_reads_add_up_and_stay_out_of_the_line_without_any() {
        assert_eq!(DriverReads::default().line(), "");
        let us = Duration::from_micros;
        let mut a = DriverReads {
            events: 2,
            event_sum: us(100),
            event_max: us(80),
            event_pipe_max: us(30),
            ..Default::default()
        };
        a.add(&DriverReads {
            events: 2,
            event_sum: us(300),
            event_max: us(2500),
            acl: 5,
            acl_max: us(40),
            ..Default::default()
        });
        assert_eq!((a.events, a.event_max, a.event_pipe_max, a.acl), (4, us(2500), us(30), 5));
        let line = a.line();
        assert!(
            line.contains("event reads picked up <= 2.50 ms (avg 0.100 ms, pipe thread <= 0.03 ms, 4 reads)"),
            "{line}"
        );
        assert!(line.contains("ACL reads <= 0.04 ms (5 reads)"), "{line}");
    }
}
