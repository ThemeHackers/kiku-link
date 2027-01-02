//! Timed ABR samples. LDAC can optionally retain a backlog that cleared
//! before the next 100 ms sample because packets were discarded.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use media_queue::LinkStats;

use super::ABR_INTERVAL;

pub(super) struct Window {
    since: Instant,
    loss: Option<Loss>,
}

struct Loss {
    previous: Instant,
    peak: u32,
    interrupted: bool,
    dropped: u64,
    capture_dropped: u64,
    gaps: u64,
    starts: u32,
}

impl Loss {
    fn new(now: Instant, stats: &LinkStats) -> Self {
        Self {
            previous: now,
            peak: 0,
            interrupted: false,
            dropped: stats.queue_drops.load(Relaxed),
            capture_dropped: stats.capture_dropped_frames.load(Relaxed),
            gaps: stats.capture_discontinuities.load(Relaxed),
            starts: stats.stream_starts.load(Relaxed),
        }
    }

    fn observe(&mut self, now: Instant, stats: &LinkStats, backlog: u32) {
        // A delayed encode thread can enqueue a burst on its return.
        if now.duration_since(self.previous) >= ABR_INTERVAL / 2 {
            self.interrupted = true;
        }
        self.previous = now;
        if stats.queue_wait_ms.load(Relaxed) >= 50 {
            self.peak = self.peak.max(backlog);
        }
    }

    fn sample(&self, stats: &LinkStats, depth: u32) -> u32 {
        // Controller flushes are reported about once a second. Only queue
        // drops can be attributed to this particular observation window.
        if !self.interrupted
            && stats.queue_drops.load(Relaxed).saturating_sub(self.dropped) >= 2
            && stats.capture_dropped_frames.load(Relaxed) == self.capture_dropped
            && stats.capture_discontinuities.load(Relaxed) == self.gaps
            && stats.stream_starts.load(Relaxed) == self.starts
        {
            depth.max(self.peak)
        } else {
            depth
        }
    }
}

impl Window {
    pub(super) fn new(now: Instant, stats: &LinkStats, track_loss: bool) -> Self {
        Self { since: now, loss: track_loss.then(|| Loss::new(now, stats)) }
    }

    pub(super) fn reset(&mut self, now: Instant, stats: &LinkStats) {
        *self = Self::new(now, stats, self.loss.is_some());
    }

    pub(super) fn sample(&mut self, now: Instant, stats: &LinkStats, before: u32, depth: u32) -> Option<u32> {
        if let Some(loss) = &mut self.loss {
            loss.observe(now, stats, before);
        }
        if now.duration_since(self.since) < ABR_INTERVAL {
            return None;
        }
        let observed = self.loss.as_ref().map_or(depth, |loss| loss.sample(stats, depth));
        self.reset(now, stats);
        Some(observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn replay(track: bool, wait_ms: u32, drops: u64, pause: bool, event: impl FnOnce(&LinkStats)) -> u32 {
        let start = Instant::now();
        let stats = LinkStats::default();
        let mut window = Window::new(start, &stats, track);
        stats.queue_wait_ms.store(wait_ms, Relaxed);
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(window.sample(at(20), &stats, 10, 11), None);
        stats.queue_wait_ms.store(0, Relaxed);
        if !pause {
            assert_eq!(window.sample(at(60), &stats, 15, 16), None);
        }
        stats.queue_drops.store(drops, Relaxed);
        event(&stats);
        let sample = window.sample(at(100), &stats, 2, 1).unwrap();
        // Neither the peak nor old drops can feed a second decision.
        stats.queue_wait_ms.store(80, Relaxed);
        for ms in [130, 160, 190] {
            assert_eq!(window.sample(at(ms), &stats, 12, 12), None);
        }
        assert_eq!(window.sample(at(200), &stats, 1, 1), Some(1));
        sample
    }

    #[test]
    fn only_a_delayed_queue_with_repeated_losses_retains_its_peak() {
        assert_eq!(replay(true, 50, 2, false, |_| {}), 10);
        assert_eq!(replay(false, 50, 2, false, |_| {}), 1);
        assert_eq!(replay(true, 49, 2, false, |_| {}), 1);
        assert_eq!(replay(true, 50, 1, false, |_| {}), 1);
    }

    #[test]
    fn ldac_reacts_to_the_replayed_loss_only_in_adaptive_mode() {
        use codec::{CodecKind, EncoderConfig, Pcm, PeerParams, Quality};

        if !CodecKind::Ldac.available() {
            eprintln!("Run with --features codec/ldac to test libldac");
            return;
        }
        let bitrate = |abr, track| {
            let config = EncoderConfig {
                sample_rate: 48000,
                channels: 2,
                quality: Quality::High,
                mtu: 1011,
                bits_per_sample: 24,
                abr,
                peer: PeerParams::default(),
            };
            let mut encoder = codec::create(CodecKind::Ldac, &config).unwrap();
            assert_eq!(encoder.abr_active(), abr);
            let pcm = vec![0; encoder.pcm_frames_per_encode() * 2];
            let mut out = vec![0; encoder.max_output_bytes()];
            for _ in 0..3 {
                encoder.abr_adjust(replay(track, 80, 3, false, |_| {}));
                for _ in 0..38 {
                    encoder.encode(Pcm::I32(&pcm), &mut out).unwrap();
                }
            }
            encoder.bitrate_kbps()
        };
        assert_eq!(bitrate(false, true), 990);
        assert_eq!(bitrate(true, false), 990);
        assert!(bitrate(true, true) < 990);
    }

    #[test]
    fn pauses_capture_losses_and_stream_restarts_keep_the_normal_sample() {
        assert_eq!(replay(true, 80, 3, true, |_| {}), 1);
        for event in [
            |s: &LinkStats| s.capture_discontinuities.store(1, Relaxed),
            |s: &LinkStats| s.capture_dropped_frames.store(480, Relaxed),
            |s: &LinkStats| s.mark_stream_start(),
        ] {
            assert_eq!(replay(true, 80, 3, false, event), 1);
        }
    }
}
