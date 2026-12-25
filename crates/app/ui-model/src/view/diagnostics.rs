//! The Diagnostics screen's texts and rules: the rows of the stream, radio,
//! capture and microphone tabs, the verbose logging choice, the Wi-Fi scan's
//! bands. The screen (app/src/ui: screens/diagnostics) only draws them.

use std::collections::VecDeque;

use chrono::{Local, TimeZone};
use ipc::{
    DriverFacts, DriverReads, LinkDetails, LinkMode, LinkRole, LinkSample, LinkTotals, LogLevel, MicRenderCounters,
    MicSample, MicTestState, RemoteChip, StreamState, StreamStatus, VerboseState, VoiceStatus, WifiAccessPoint,
};

use crate::codecs::{bitrate_note_key, codec_label_key};
use crate::linkstats::percent;
use crate::view::stream::voice_codec_name;

use crate::i18n::t;
use crate::series::{GAP_MS, js_round, to_fixed};
use crate::t;
use crate::view::charts::Status;
use crate::view::stream::{QUALITY_AIRTIME_MAX, QUALITY_DROP_SAMPLES, QUALITY_QUEUE_BACKLOG_MS};

/// An unknown value
pub const DASH: &str = "\u{2013}";

/// A number as JavaScript's `toFixed(digits)` writes it (the panels' figures)
pub fn fixed(x: f64, digits: usize) -> String {
    to_fixed(x, digits)
}

/// JavaScript's `Math.round` (a tie rounds up)
pub fn round(x: f64) -> f64 {
    js_round(x)
}

// ---- Diagnostics: the report card ---------------------------------------------

/// GitHub takes issue attachments up to this size
pub const GITHUB_ATTACHMENT_LIMIT: u64 = 25 * 1024 * 1024;

/// Verbose logging as the select offers it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerboseChoice {
    Off,
    Debug,
    Trace,
}

/// The select's value for the core's verbose state
pub fn verbose_choice(v: Option<&VerboseState>) -> VerboseChoice {
    match v {
        Some(v) if v.level == LogLevel::Trace => VerboseChoice::Trace,
        Some(_) => VerboseChoice::Debug,
        None => VerboseChoice::Off,
    }
}

/// The level diag.set_verbose asks for (None: back to info)
pub fn verbose_level(c: VerboseChoice) -> Option<LogLevel> {
    match c {
        VerboseChoice::Off => None,
        VerboseChoice::Debug => Some(LogLevel::Debug),
        VerboseChoice::Trace => Some(LogLevel::Trace),
    }
}

/// When verbose logging ends, as the local date and time ("11/24 15:05")
pub fn until_text(ms: u64) -> String {
    match Local.timestamp_millis_opt(ms as i64).earliest() {
        Some(d) => d.format("%-m/%-d %H:%M").to_string(),
        None => String::new(),
    }
}

/// The verbose row's hint
pub fn verbose_help(v: Option<&VerboseState>) -> String {
    match v {
        Some(v) => t!("ui.diag.verbose_until", until_text(v.until_ms)),
        None => t("ui.diag.verbose_help"),
    }
}

/// The Diagnostics page's end-to-end IPC ping: the round trips of
/// `app.ping` as the screen measured them, in microseconds
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IpcPing {
    samples: VecDeque<u32>,
    /// Requests that got no answer (the core restarted, the pipe broke)
    pub failures: u32,
}

impl IpcPing {
    /// How many round trips the average, minimum and maximum cover
    pub const SAMPLES: usize = 20;

    /// One answered round trip
    pub fn record(&mut self, us: u32) {
        if self.samples.len() == Self::SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(us);
    }

    /// One request without an answer
    pub fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
    }

    /// The round trip measured last
    pub fn last(&self) -> Option<u32> {
        self.samples.back().copied()
    }

    pub fn avg(&self) -> Option<u32> {
        if self.samples.is_empty() {
            return None;
        }
        let sum: u64 = self.samples.iter().map(|&us| u64::from(us)).sum();
        Some((sum / self.samples.len() as u64).min(u64::from(u32::MAX)) as u32)
    }

    pub fn min(&self) -> Option<u32> {
        self.samples.iter().copied().min()
    }

    pub fn max(&self) -> Option<u32> {
        self.samples.iter().copied().max()
    }
}

/// An IPC round trip as the page's figures show it: "412 µs" under a
/// millisecond, "3.2 ms" from there
pub fn ping_text(us: u32) -> String {
    if us < 1000 { format!("{us} µs") } else { format!("{:.1} ms", f64::from(us) / 1000.0) }
}

// ---- Stream tab ----------------------------------------------------------------

pub fn ms_text(v: f64) -> String {
    format!("{} ms", js_round(v))
}

pub fn count_text(v: f64) -> String {
    format!("{}", js_round(v))
}

/// "4.2 %", "12 %"
pub fn pct_text(v: f64) -> String {
    if v < 10.0 { format!("{} %", to_fixed(v, 1)) } else { format!("{} %", js_round(v)) }
}

/// "4.2 µs", "12 µs"
pub fn us_text(v: f64) -> String {
    if v < 10.0 { format!("{} µs", to_fixed(v, 1)) } else { format!("{} µs", js_round(v)) }
}

// ---- Performance analysis -----------------------------------------------------
// Automated analysis of the sample the screen draws: stream, link and
// capture. Pure functions with no side effects.

/// Severity of a performance issue
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSeverity {
    Info,
    Warn,
    Bad,
}

impl IssueSeverity {
    /// Score points deducted by a finding of this severity.
    pub const fn penalty(self) -> u8 {
        match self {
            IssueSeverity::Bad => 25,
            IssueSeverity::Warn => 10,
            IssueSeverity::Info => 0,
        }
    }

    const fn sort_rank(self) -> u8 {
        match self {
            IssueSeverity::Bad => 0,
            IssueSeverity::Warn => 1,
            IssueSeverity::Info => 2,
        }
    }
}

/// A single performance finding
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: IssueSeverity,
    pub key: &'static str,
    pub cause_key: &'static str,
    pub value: String,
}

impl Finding {
    /// Score points this finding deducts from 100%.
    pub const fn penalty(&self) -> u8 {
        self.severity.penalty()
    }
}

/// Live performance score together with the issues that lowered it and any
/// informational notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerformanceBreakdown {
    pub score: u8,
    pub status: Status,
    /// Sum of point deductions across `issues` (before clamping the score at 0).
    pub total_penalty: u16,
    /// Score-lowering findings (`Bad` first, then `Warn`).
    pub issues: Vec<Finding>,
    /// Advisory findings (`Info`, 0 points deducted).
    pub notes: Vec<Finding>,
}

/// Analyze stream performance metrics and return findings.
/// All inputs come from the existing LinkSample (already collected by core).
pub fn analyze_stream(s: Option<&LinkSample>) -> Vec<Finding> {
    let Some(s) = s else { return vec![] };
    let mut findings = Vec::with_capacity(6);

    // The send queue, with the colours of the queue's own rows: the queue is
    // what the stream panel and the queue row call full, not a second set of
    // thresholds
    let queue = match queue_status(s) {
        Status::Bad => Some((IssueSeverity::Bad, "perf.queue_overloaded", "perf.cause.queue_overloaded")),
        Status::Warn => Some((IssueSeverity::Warn, "perf.queue_high", "perf.cause.queue_high")),
        Status::Good => None,
    };
    if let Some((severity, key, cause_key)) = queue {
        let value = if s.queue_ms.is_some() { wait_text(Some(s)) } else { queue_text(Some(s)) };
        findings.push(Finding { severity, key, cause_key, value });
    }

    // Encoder load analysis
    if let Some(e) = s.encode.as_deref() {
        if e.load > 0.8 {
            findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "perf.encode_overloaded",
                cause_key: "perf.cause.encode_overloaded",
                value: format!("{:.1}%", e.load * 100.0),
            });
        } else if e.load > 0.5 {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "perf.encode_high",
                cause_key: "perf.cause.encode_high",
                value: format!("{:.1}%", e.load * 100.0),
            });
        }
        let frame_budget_us = (e.load > 0.001 && e.avg_us > 0.0).then(|| e.avg_us / e.load).filter(|&b| b >= 1000.0);
        let (warn_us, bad_us) = match frame_budget_us {
            Some(budget) => ((budget * 0.8).max(1000.0), budget.max(1500.0)),
            None => (1000.0, f64::INFINITY),
        };
        if e.max_us > bad_us {
            findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "perf.encode_spike",
                cause_key: "perf.cause.encode_spike",
                value: format!("{} µs", js_round(e.max_us)),
            });
        } else if e.max_us > warn_us {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "perf.encode_spike",
                cause_key: "perf.cause.encode_spike",
                value: format!("{} µs", js_round(e.max_us)),
            });
        }
    }

    // Airtime analysis: the limit the radio panel draws
    if s.airtime > QUALITY_AIRTIME_MAX {
        findings.push(Finding {
            severity: IssueSeverity::Warn,
            key: "perf.airtime_high",
            cause_key: "perf.cause.airtime_high",
            value: format!("{:.1}%", s.airtime * 100.0),
        });
    }

    // Controller backlog analysis: prefer real time (ms) so different codecs'
    // packet rates are judged on the same latency scale; fall back to packets
    // when ms is unavailable.
    if let Some(ms) = s.controller_backlog_ms {
        if ms > 120.0 {
            findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "perf.backlog_high",
                cause_key: "perf.cause.backlog_high",
                value: ms_text(ms),
            });
        } else if ms > 60.0 {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "perf.backlog_high",
                cause_key: "perf.cause.backlog_high",
                value: ms_text(ms),
            });
        }
    } else if let Some(backlog) = s.controller_backlog
        && backlog > 10
    {
        findings.push(Finding {
            severity: IssueSeverity::Warn,
            key: "perf.backlog_high",
            cause_key: "perf.cause.backlog_high",
            value: t!("ui.diag.backlog_packets", backlog),
        });
    }

    // Packets per second check (too low might indicate issues)
    if s.packets_per_second > 0.0 && s.packets_per_second < 10.0 {
        findings.push(Finding {
            severity: IssueSeverity::Info,
            key: "perf.low_packet_rate",
            cause_key: "perf.cause.low_packet_rate",
            value: format!("{:.1}/s", s.packets_per_second),
        });
    }

    // AFH channel analysis
    if let Some(usable) = s.afh_usable {
        let in_use = s.afh_in_use.unwrap_or(usable);
        if usable < 40 {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "perf.afh_few_channels",
                cause_key: "perf.cause.afh_few_channels",
                value: usable.to_string(),
            });
        }
        if in_use < usable && in_use > 0 {
            let avoided = usable - in_use;
            if avoided > 10 {
                findings.push(Finding {
                    severity: IssueSeverity::Info,
                    key: "perf.afh_avoiding",
                    cause_key: "perf.cause.afh_avoiding",
                    value: avoided.to_string(),
                });
            }
        }
    }

    findings
}

/// Analyze link quality and return findings
pub fn analyze_link(d: Option<&LinkDetails>) -> Vec<Finding> {
    let Some(d) = d else { return vec![] };
    let mut findings = Vec::with_capacity(4);

    if let Some(q) = d.link_quality {
        if q < 100 {
            findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "perf.link_quality_low",
                cause_key: "perf.cause.link_quality_low",
                value: format!("{}/255", q),
            });
        } else if q < 180 {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "perf.link_quality_moderate",
                cause_key: "perf.cause.link_quality_moderate",
                value: format!("{}/255", q),
            });
        }
    }

    if let Some(n) = d.failed_contacts_stream
        && n > 5
    {
        findings.push(Finding {
            severity: IssueSeverity::Warn,
            key: "perf.failed_contacts",
            cause_key: "perf.cause.failed_contacts",
            value: n.to_string(),
        });
    }

    if let Some(rate) = d.failed_contacts_per_second
        && rate > 1.0
    {
        findings.push(Finding {
            severity: IssueSeverity::Bad,
            key: "perf.high_failure_rate",
            cause_key: "perf.cause.high_failure_rate",
            value: format!("{:.1}/s", rate),
        });
    }

    if d.role_changes > 3 {
        findings.push(Finding {
            severity: IssueSeverity::Info,
            key: "perf.role_changes",
            cause_key: "perf.cause.role_changes",
            value: d.role_changes.to_string(),
        });
    }

    if d.sniff_entries > 5 {
        findings.push(Finding {
            severity: IssueSeverity::Info,
            key: "perf.sniff_entries",
            cause_key: "perf.cause.sniff_entries",
            value: d.sniff_entries.to_string(),
        });
    }

    findings
}

/// Analyze capture performance and return findings
pub fn analyze_capture(gaps: u64, lost_ms: Option<f64>) -> Vec<Finding> {
    let mut findings = Vec::with_capacity(2);

    if gaps > 0 {
        match lost_ms {
            Some(ms) if ms > 100.0 => findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "perf.capture_lost",
                cause_key: "perf.cause.capture_lost",
                value: capture_ms_text(ms),
            }),
            Some(ms) if ms > 10.0 => findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "perf.capture_gaps",
                cause_key: "perf.cause.capture_gaps",
                value: capture_ms_text(ms),
            }),
            // A discontinuity still matters when Windows could not measure
            // lost frames, or explicitly reported a gap with zero lost frames.
            _ => findings.push(Finding {
                severity: IssueSeverity::Info,
                key: "perf.capture_gaps_count",
                cause_key: "perf.cause.capture_gaps_count",
                value: gaps.to_string(),
            }),
        }
    }

    findings
}

fn recent_delta(
    now: &LinkSample,
    before: &LinkSample,
    sample_value: fn(&LinkSample) -> u64,
    total_value: fn(&LinkTotals) -> u64,
) -> u64 {
    match (now.counters.as_ref(), before.counters.as_ref()) {
        (Some(now), Some(before)) => total_value(&now.total).saturating_sub(total_value(&before.total)),
        _ => sample_value(now).saturating_sub(sample_value(before)),
    }
}

/// Second-highest value in a short trailing window: filters out single-tick
/// scheduling blips while reacting within ~0.5 s to sustained problems.
fn sustained_f64(vals: impl Iterator<Item = f64>) -> Option<f64> {
    let mut v: Vec<f64> = vals.filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(if v.len() >= 3 { v[v.len() - 2] } else { v[v.len() - 1] })
}

fn sustained_u32(vals: impl Iterator<Item = u32>) -> Option<u32> {
    let mut v: Vec<u32> = vals.collect();
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    Some(if v.len() >= 3 { v[v.len() - 2] } else { v[v.len() - 1] })
}

/// Builds a smoothed instantaneous sample over the last ~1 s (up to 4 ticks)
/// so one-tick transient spikes do not bounce the live score.
fn smoothed_stream_sample(samples: &[LinkSample]) -> LinkSample {
    let now = samples.last().expect("non-empty samples");
    if samples.len() < 3 {
        return now.clone();
    }
    let tail = &samples[samples.len().saturating_sub(4)..];
    let mut s = now.clone();
    s.queue_ms = sustained_u32(tail.iter().filter_map(|x| x.queue_ms));
    s.queue_depth = sustained_u32(tail.iter().map(|x| x.queue_depth)).unwrap_or(now.queue_depth);
    s.airtime = sustained_f64(tail.iter().map(|x| x.airtime)).unwrap_or(now.airtime);
    s.controller_backlog = sustained_u32(tail.iter().filter_map(|x| x.controller_backlog));
    s.controller_backlog_ms = sustained_f64(tail.iter().filter_map(|x| x.controller_backlog_ms));
    if let Some(enc) = s.encode.as_deref_mut() {
        if let Some(load) = sustained_f64(tail.iter().filter_map(|x| x.encode.as_deref().map(|e| e.load))) {
            enc.load = load;
        }
        if let Some(max_us) = sustained_f64(tail.iter().filter_map(|x| x.encode.as_deref().map(|e| e.max_us))) {
            enc.max_us = max_us;
        }
    }
    s
}

/// Analyze the most recent window using the same sample span as the link
/// quality indicator. Cumulative counters are differenced so old incidents
/// stop affecting the score once they leave the window.
pub fn analyze_performance(samples: &[LinkSample], fallback_rate: Option<u32>) -> Vec<Finding> {
    let Some(now) = samples.last() else { return Vec::new() };
    let start = samples.len().saturating_sub(QUALITY_DROP_SAMPLES);
    let before = &samples[start];
    let smoothed = smoothed_stream_sample(samples);
    let mut findings = analyze_stream(Some(&smoothed));

    let packet_drops = recent_delta(now, before, |s| s.dropped, |t| t.dropped);
    if packet_drops > 0 {
        findings.push(Finding {
            severity: if packet_drops > 5 { IssueSeverity::Bad } else { IssueSeverity::Warn },
            key: "perf.packet_drops",
            cause_key: "perf.cause.packet_drops",
            value: packet_drops.to_string(),
        });
    }

    let encoder_drops = recent_delta(now, before, |s| s.capture_dropped, |t| t.capture_dropped);
    if encoder_drops > 0 {
        findings.push(Finding {
            severity: IssueSeverity::Warn,
            key: "perf.encoder_dropped_frames",
            cause_key: "perf.cause.encoder_dropped_frames",
            value: encoder_drops.to_string(),
        });
    }

    // LE Audio ISO jitter-buffer underruns and overflows over the window
    if let Some(iso_now) = now.iso.as_ref()
        && let Some(iso_before) = samples[start..].iter().find_map(|s| s.iso.as_ref())
    {
        let underruns = iso_now.underruns.saturating_sub(iso_before.underruns);
        if underruns > 0 {
            findings.push(Finding {
                severity: if underruns > 2 { IssueSeverity::Bad } else { IssueSeverity::Warn },
                key: "perf.iso_underruns",
                cause_key: "perf.cause.iso_underruns",
                value: underruns.to_string(),
            });
        }
        let iso_dropped = iso_now.dropped.saturating_sub(iso_before.dropped);
        if iso_dropped > 0 {
            findings.push(Finding {
                severity: if iso_dropped > 2 { IssueSeverity::Bad } else { IssueSeverity::Warn },
                key: "perf.iso_dropped",
                cause_key: "perf.cause.iso_dropped",
                value: iso_dropped.to_string(),
            });
        }
    }

    // Headset / HFP microphone uplink air loss and PLC over the window
    if let Some(rx_now) = now.voice_rx.as_ref()
        && let Some(rx_before) = samples[start..].iter().find_map(|s| s.voice_rx.as_ref())
    {
        let packets = rx_now.packets.saturating_sub(rx_before.packets);
        let bad = rx_now.bad.saturating_sub(rx_before.bad);
        let concealed = rx_now.concealed.saturating_sub(rx_before.concealed);
        let damaged = bad.max(concealed);
        if packets >= 10 && damaged > 0 {
            let loss_pct = damaged as f64 * 100.0 / packets as f64;
            if loss_pct > 5.0 {
                findings.push(Finding {
                    severity: IssueSeverity::Bad,
                    key: "perf.voice_rx_loss",
                    cause_key: "perf.cause.voice_rx_loss",
                    value: pct_text(loss_pct),
                });
            } else if loss_pct > 1.0 {
                findings.push(Finding {
                    severity: IssueSeverity::Warn,
                    key: "perf.voice_rx_loss",
                    cause_key: "perf.cause.voice_rx_loss",
                    value: pct_text(loss_pct),
                });
            }
        }
    }

    if let Some(mut details) = now.link_details.as_deref().cloned() {
        if let Some(previous) = before.link_details.as_deref() {
            details.failed_contacts_stream = details
                .failed_contacts_stream
                .zip(previous.failed_contacts_stream)
                .map(|(now, before)| now.saturating_sub(before));
            details.role_changes = details.role_changes.saturating_sub(previous.role_changes);
            details.sniff_entries = details.sniff_entries.saturating_sub(previous.sniff_entries);
        } else {
            // Do not attribute lifetime counts to a window when its starting
            // sample has no link details.
            details.failed_contacts_stream = None;
            details.role_changes = 0;
            details.sniff_entries = 0;
        }
        findings.extend(analyze_link(Some(&details)));
    }

    let gaps = recent_delta(now, before, |s| s.capture_discontinuities.unwrap_or(0), |t| t.capture_discontinuities);
    let lost_frames = recent_delta(now, before, |s| s.capture_lost.unwrap_or(0), |t| t.capture_lost);
    let rate = now.source_rate.filter(|&r| r > 0).or(fallback_rate.filter(|&r| r > 0));
    let lost_ms = if lost_frames == 0 { Some(0.0) } else { rate.map(|rate| lost_frames as f64 * 1000.0 / rate as f64) };
    findings.extend(analyze_capture(gaps, lost_ms));
    findings.sort_by_key(|f| f.severity.sort_rank());
    findings
}

/// Numeric summary of the last minute of retained stream samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PerformanceSummary {
    pub packet_drops: u64,
    pub packet_loss_pct: Option<f64>,
    pub queue_wait_p95_ms: Option<u32>,
    pub queue_wait_max_ms: Option<u32>,
    pub encoder_dropped_frames: u64,
    pub capture_gaps: Option<u64>,
    pub capture_lost_ms: Option<f64>,
    pub peak_encoder_load_pct: Option<f64>,
    pub peak_airtime_pct: Option<f64>,
}

/// Summarize the last 60 seconds. Cumulative counters use the first sample in
/// the window as their baseline so older events do not inflate these totals.
pub fn performance_summary(samples: &[LinkSample], fallback_rate: Option<u32>) -> Option<PerformanceSummary> {
    let now = samples.last()?;
    let start = now.time_ms.saturating_sub(60_000);
    let first = samples.partition_point(|s| s.time_ms < start);
    let before = &samples[first];
    let window = &samples[first..];

    let packet_drops = recent_delta(now, before, |s| s.dropped, |t| t.dropped);
    let packet_loss_pct = match (now.counters.as_ref(), before.counters.as_ref()) {
        (Some(now), Some(before)) => {
            let sent = now.total.packets.saturating_sub(before.total.packets) as f64;
            let dropped = now.total.dropped.saturating_sub(before.total.dropped) as f64;
            let total = sent + dropped;
            (total > 0.0).then_some(dropped * 100.0 / total)
        }
        _ => None,
    };

    let mut queue_waits: Vec<u32> = window.iter().filter_map(|s| s.queue_ms).collect();
    queue_waits.sort_unstable();
    let queue_wait_p95_ms = (!queue_waits.is_empty()).then(|| queue_waits[(queue_waits.len() * 95).div_ceil(100) - 1]);
    let queue_wait_max_ms = queue_waits.last().copied();

    let encoder_dropped_frames = recent_delta(now, before, |s| s.capture_dropped, |t| t.capture_dropped);
    let has_gap_count = now.counters.is_some() && before.counters.is_some()
        || now.capture_discontinuities.is_some() && before.capture_discontinuities.is_some();
    let capture_gaps = has_gap_count
        .then(|| recent_delta(now, before, |s| s.capture_discontinuities.unwrap_or(0), |t| t.capture_discontinuities));
    let has_lost_frames = now.counters.is_some() && before.counters.is_some()
        || now.capture_lost.is_some() && before.capture_lost.is_some();
    let lost_frames = recent_delta(now, before, |s| s.capture_lost.unwrap_or(0), |t| t.capture_lost);
    let rate = now.source_rate.filter(|&r| r > 0).or(fallback_rate.filter(|&r| r > 0));
    let capture_lost_ms = if !has_lost_frames {
        None
    } else if lost_frames == 0 {
        Some(0.0)
    } else {
        rate.map(|rate| lost_frames as f64 * 1000.0 / rate as f64)
    };

    let peak_encoder_load_pct = window
        .iter()
        .filter_map(|s| s.encode.as_deref().map(|e| e.load * 100.0))
        .filter(|v| v.is_finite())
        .reduce(f64::max);
    let peak_airtime_pct = window
        .iter()
        .filter(|s| s.packets_per_second > 0.0)
        .map(|s| s.airtime * 100.0)
        .filter(|v| v.is_finite())
        .reduce(f64::max);

    Some(PerformanceSummary {
        packet_drops,
        packet_loss_pct,
        queue_wait_p95_ms,
        queue_wait_max_ms,
        encoder_dropped_frames,
        capture_gaps,
        capture_lost_ms,
        peak_encoder_load_pct,
        peak_airtime_pct,
    })
}

/// Overall performance score (0-100): Bad costs 25 points, Warn 10. Info is
/// advisory and does not lower the score; the score stops at 0.
pub fn performance_score(findings: &[Finding]) -> u8 {
    let mut score: i32 = 100;
    for f in findings {
        score -= i32::from(f.penalty());
    }
    score.clamp(0, 100) as u8
}

/// Status colour for a performance score and its findings.
pub fn performance_status(score: u8, findings: &[Finding]) -> Status {
    if score <= 75 || findings.iter().any(|f| f.severity == IssueSeverity::Bad) {
        Status::Bad
    } else if score < 100 {
        Status::Warn
    } else {
        Status::Good
    }
}

/// Split findings into score-lowering issues (Bad first, then Warn) and
/// informational notes, together with the resulting score and total deduction.
pub fn performance_breakdown(findings: &[Finding]) -> PerformanceBreakdown {
    let mut issues: Vec<Finding> = findings.iter().filter(|f| f.penalty() > 0).cloned().collect();
    issues.sort_by_key(|f| f.severity.sort_rank());
    let notes: Vec<Finding> = findings.iter().filter(|f| f.penalty() == 0).cloned().collect();
    let total_penalty: u16 = issues.iter().map(|f| u16::from(f.penalty())).sum();
    let score = performance_score(&issues);
    let status = performance_status(score, &issues);
    PerformanceBreakdown { score, status, total_penalty, issues, notes }
}

/// The send queue's colour: how full it is, by its wait where the core
/// measures it
pub fn queue_status(s: &LinkSample) -> Status {
    let f = match s.queue_ms {
        Some(ms) => ms as f64 / (2.0 * QUALITY_QUEUE_BACKLOG_MS as f64),
        None => s.queue_depth as f64 / s.queue_capacity.filter(|&c| c != 0).unwrap_or(64) as f64,
    };
    if f < 0.25 {
        Status::Good
    } else if f < 0.5 {
        Status::Warn
    } else {
        Status::Bad
    }
}

pub fn queue_text(s: Option<&LinkSample>) -> String {
    let Some(s) = s else { return DASH.into() };
    match s.queue_capacity.filter(|&c| c != 0) {
        Some(cap) => t!("quality.queue_value", s.queue_depth, cap),
        None => s.queue_depth.to_string(),
    }
}

pub fn wait_text(s: Option<&LinkSample>) -> String {
    match s.and_then(|s| s.queue_ms) {
        Some(ms) => ms_text(ms as f64),
        None => DASH.into(),
    }
}

/// The adapter's backlog: ms of audio, and the packets it held
pub fn backlog_text(s: Option<&LinkSample>) -> String {
    let Some(s) = s else { return DASH.into() };
    let Some(packets) = s.controller_backlog else { return DASH.into() };
    match s.controller_backlog_ms {
        Some(ms) => t!("ui.diag.backlog_value", ms_text(ms), packets),
        None => t!("ui.diag.backlog_packets", packets),
    }
}

/// The playout delay the device reported (not every device does)
pub fn sink_delay_text(s: Option<&LinkSample>) -> String {
    match s.and_then(|s| s.sink_delay_ms) {
        Some(d) => t!("quality.sink_delay_value", d),
        None => DASH.into(),
    }
}

/// The encoder's time per time of audio, and per frame
pub fn encode_text(s: Option<&LinkSample>) -> String {
    match s.and_then(|s| s.encode.as_deref()) {
        Some(e) => t!("ui.diag.encode_load_value", pct_text(e.load * 100.0), us_text(e.avg_us), us_text(e.max_us)),
        None => DASH.into(),
    }
}

/// Packets per second (and their average size) of the last sample sending
pub fn packets_text(s: Option<&LinkSample>) -> String {
    let Some(s) = s else { return DASH.into() };
    match s.avg_packet_bytes {
        Some(b) => t!("quality.packets_value", s.packets_per_second, b),
        None => format!("{} /s", to_fixed(s.packets_per_second, 1)),
    }
}

/// The call link of a classic device: A2DP is suspended meanwhile
pub fn voice_link(stream: &StreamStatus) -> Option<&VoiceStatus> {
    stream.voice.as_ref().filter(|v| stream.state == StreamState::Streaming && v.link == "hfp")
}

/// The codec row: the call link's voice codec, else the A2DP codec with its setup
pub fn codec_text(stream: &StreamStatus) -> String {
    if let Some(v) = voice_link(stream) {
        return t!("ui.diag.voice_codec_value", voice_codec_name(&v.codec), v.rate as f64 / 1000.0);
    }
    let Some(i) = stream.info.as_ref().filter(|_| stream.state == StreamState::Streaming) else { return DASH.into() };
    let key = codec_label_key(&i.codec);
    let name = if key.is_empty() { i.codec.clone() } else { t(key) };
    let note = bitrate_note_key(i.abr, i.bitrate_capped).map(t).unwrap_or_default();
    t!("quality.codec_value", name, i.sample_rate as f64 / 1000.0, i.channels, i.bitrate_kbps) + &note
}

/// An ISO counter, or the dash without counters
pub fn iso_count(v: Option<u64>) -> String {
    v.map_or_else(|| DASH.into(), |v| v.to_string())
}

/// "avg 0.15 ms, max 1.70 ms"
fn read_delay_text(r: &DriverReads) -> String {
    let ms = |us: f64| format!("{} ms", to_fixed(us / 1000.0, 2));
    t!("ui.diag.drv_delay_value", ms(r.avg_us), ms(r.max_us))
}

/// BlueCaster driver's card: label, value and colour of each row. An older
/// driver has fewer. The report has the counters by kind.
pub fn driver_rows(d: &DriverFacts) -> Vec<(String, String, Option<Status>)> {
    let warn = |n: u64| (n > 0).then_some(Status::Warn);
    let mut rows = vec![
        (t("ui.diag.cd_aptxad_version"), d.version.clone(), None),
        (t("ui.diag.drv_protocol"), format!("{}.{}", d.protocol_major, d.protocol_minor), None),
    ];
    for (key, reads) in [("ui.diag.drv_event_reads", &d.event_reads), ("ui.diag.drv_acl_reads", &d.acl_reads)] {
        if let Some(r) = reads {
            rows.push((t(key), read_delay_text(r), None));
        }
    }
    if let Some(c) = &d.counts {
        let kinds = [c.control, c.data_in, c.data_out, c.isoch_in, c.isoch_out];
        let completed: u64 = kinds.iter().map(|k| k.completed).sum();
        // Cancelled ones are normal: a closed pipe ends its reads so
        let failed: u64 = kinds.iter().map(|k| k.failed + k.timed_out).sum();
        let packets = c.isoch_in_packets_failed + c.isoch_out_packets_failed;
        rows.extend([
            (
                t("ui.diag.drv_transfers"),
                t!("ui.diag.drv_transfers_value", completed.to_string(), failed.to_string()),
                warn(failed),
            ),
            (t("ui.diag.drv_isoch_failed"), packets.to_string(), warn(packets)),
            (t("ui.diag.drv_isoch_gaps"), c.isoch_gaps.to_string(), warn(c.isoch_gaps)),
            (t("ui.diag.drv_completion"), us_text(c.completion_max_us), None),
        ]);
    }
    rows
}

// ---- Radio tab -----------------------------------------------------------------

/// The highest the golden receive range's lower edge may sit (Core spec):
/// a reading below the range is at most this plus the reading
pub const GOLDEN_LOW_MAX_DBM: i32 = -56;

/// BR/EDR hops over 79 channels
pub const BR_CHANNELS: f64 = 79.0;

pub fn rssi_db(v: f64) -> String {
    format!("{}{} dB", if v > 0.0 { "+" } else { "" }, js_round(v))
}

/// The reading, and below the range the most the actual level can be
pub fn rssi_value(v: f64) -> String {
    if v < 0.0 { t!("ui.diag.rssi_value", rssi_db(v), js_round(v) as i32 + GOLDEN_LOW_MAX_DBM) } else { rssi_db(v) }
}

/// The chip's fastest packet type and its rate ("3-DH5 (3 Mbps)")
pub fn chip_packet_text(c: Option<&RemoteChip>) -> String {
    let Some(f) = c.and_then(|c| c.features.as_ref()) else { return DASH.into() };
    t!(
        "ui.diag.chip_packet_value",
        &f.largest_packet,
        if f.edr_3m {
            3
        } else if f.edr_2m {
            2
        } else {
            1
        }
    )
}

/// "20 s", "1.25 s"
pub fn seconds_text(ms: f64) -> String {
    let s = to_fixed(ms / 1000.0, 2);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    format!("{s} s")
}

/// Role, with the changes since the stream started
pub fn role_text(d: &LinkDetails) -> String {
    let Some(role) = d.role else { return DASH.into() };
    let role = t(if role == LinkRole::Central { "ui.diag.role_central" } else { "ui.diag.role_peripheral" });
    if d.role_changes > 0 { t!("ui.diag.changes_value", role, d.role_changes) } else { role }
}

/// Mode (sniff with its interval), with the sniff entries since the stream started
pub fn mode_text(d: &LinkDetails) -> String {
    let Some(mode) = d.mode else { return DASH.into() };
    let mode = match (mode, d.sniff_interval_ms) {
        (LinkMode::Sniff, Some(i)) => t!("ui.diag.mode_sniff_value", js_round(i)),
        (LinkMode::Active, _) => t("ui.diag.mode_active"),
        (LinkMode::Hold, _) => t("ui.diag.mode_hold"),
        (LinkMode::Sniff, None) => t("ui.diag.mode_sniff"),
        (LinkMode::Park, _) => t("ui.diag.mode_park"),
    };
    if d.sniff_entries > 0 { t!("ui.diag.sniff_entries_value", mode, d.sniff_entries) } else { mode }
}

/// Failed contacts since the stream started, and their rate
pub fn failed_text(d: &LinkDetails) -> String {
    let Some(n) = d.failed_contacts_stream else { return DASH.into() };
    match d.failed_contacts_per_second {
        Some(rate) if n > 0 && rate > 0.0 => format!("{n} ({} /s)", to_fixed(rate, 1)),
        _ => n.to_string(),
    }
}

pub fn link_quality_text(d: &LinkDetails) -> String {
    d.link_quality.map_or_else(|| DASH.into(), |q| t!("ui.diag.of_255", q))
}

pub fn key_size_text(d: &LinkDetails) -> String {
    d.encryption_key_size.map_or_else(|| DASH.into(), |k| t!("ui.diag.bytes_value", k))
}

pub fn supervision_text(d: &LinkDetails) -> String {
    d.supervision_timeout_ms.map_or_else(|| DASH.into(), seconds_text)
}

/// Channel hopping: in use, the Wi-Fi channels avoided, and in developer
/// mode (`detailed`) the channels the host's classification leaves usable
pub fn afh_text(s: Option<&LinkSample>, detailed: bool) -> String {
    let Some(s) = s else { return DASH.into() };
    let mut parts = Vec::new();
    if let Some(n) = s.afh_in_use {
        parts.push(t!("radio.afh", n));
    }
    if let Some(n) = s.afh_usable.filter(|_| detailed) {
        parts.push(t!("ui.diag.afh_usable", n));
    }
    if parts.is_empty() {
        return DASH.into();
    }
    let avoid = if s.afh_usable.is_some() && !s.afh_avoided.is_empty() {
        t!("radio.afh_avoid", &s.afh_avoided)
    } else {
        String::new()
    };
    parts.join(&t("radio.separator")) + &avoid
}

/// The share of the radio's time the stream takes, with its packet type
pub fn air_text(s: Option<&LinkSample>) -> String {
    let Some(s) = s else { return DASH.into() };
    let p = s.airtime * 100.0;
    match &s.acl_packet {
        Some(a) => t!("quality.airtime_value", p, &a.name, a.slots),
        None => format!("{} %", to_fixed(p, 1)),
    }
}

// ---- Audio capture tab --------------------------------------------------------

pub fn khz_text(v: f64) -> String {
    format!("{} kHz", to_fixed(v / 1000.0, 1))
}

/// Capture losses in ms: a decimal below 10
pub fn capture_ms_text(v: f64) -> String {
    if v < 10.0 && v > 0.0 { format!("{} ms", to_fixed(v, 1)) } else { format!("{} ms", js_round(v)) }
}

/// Windows' gaps: the count, and the audio lost in them when known
pub fn gaps_text(gaps: u64, lost_ms: Option<f64>) -> String {
    match lost_ms {
        Some(ms) if ms > 0.0 => t!("ui.diag.capture_gaps_value", gaps, capture_ms_text(ms)),
        _ => gaps.to_string(),
    }
}

// ---- Microphone tab -----------------------------------------------------------

/// Segments of the level bar
pub const MIC_SEGMENTS: usize = 48;
/// The bar's floor in dBFS: quieter is dark
pub const MIC_FLOOR_DB: f64 = -54.0;
/// How fast the bar falls back per poll (peak hold)
pub const MIC_FALL: f64 = 0.82;

/// A peak level 0..1 as the lit share of the bar (dB scale)
pub fn bar_share(level: f64) -> f64 {
    if level <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * level.log10();
    ((db - MIC_FLOOR_DB) / -MIC_FLOOR_DB).clamp(0.0, 1.0)
}

fn mic_seconds(ms: u32) -> String {
    format!("{} s", to_fixed(ms as f64 / 1000.0, 1))
}

/// The test's time: recorded of the longest, played of the recording
pub fn mic_progress(s: &MicTestState) -> String {
    match s.phase.as_str() {
        "recording" => format!("{} / {}", mic_seconds(s.recorded_ms), mic_seconds(s.max_ms)),
        "playing" => format!("{} / {}", mic_seconds(s.played_ms), mic_seconds(s.recorded_ms)),
        "recorded" => mic_seconds(s.recorded_ms),
        _ => String::new(),
    }
}

// ---- Mic stream tab --------------------------------------------------------

/// Formats a dBFS level reading, treating <= -119.5 dBFS as silence.
pub fn db_text(db: f64) -> String {
    if !db.is_finite() {
        return DASH.to_owned();
    }
    if db <= -119.5 {
        return t("ui.diag.mic_level_silent");
    }
    format!("{} dBFS", to_fixed(db, 1))
}

/// Cumulative baseline of microphone counters saved by Reset (or session start).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MicBaseline {
    pub packets: u64,
    pub bad_packets: u64,
    pub decoded_frames: u64,
    pub concealed_frames: u64,
    pub rx_overflow: u64,
    pub late_sdus: u64,
    pub jitter_resyncs: u64,
    pub decode_errors: u64,
    pub frames_written: u64,
    pub silence_frames: u64,
    pub underruns: u64,
    pub render_overflow: u64,
    pub drift_dropped: u64,
    pub drift_duplicated: u64,
    pub time_ms: u64,
}

impl MicBaseline {
    fn from_sample(s: &LinkSample) -> Option<Self> {
        let m = s.mic.as_deref()?;
        let r = m.render.unwrap_or_default();
        Some(Self {
            packets: m.packets,
            bad_packets: m.bad_packets,
            decoded_frames: m.decoded_frames,
            concealed_frames: m.concealed_frames,
            rx_overflow: m.rx_overflow,
            late_sdus: m.late_sdus.unwrap_or(0),
            jitter_resyncs: m.jitter_resyncs.unwrap_or(0),
            decode_errors: m.decode_errors.unwrap_or(0),
            frames_written: r.frames_written,
            silence_frames: r.silence_frames,
            underruns: r.underruns,
            render_overflow: r.overflow,
            drift_dropped: r.drift_dropped,
            drift_duplicated: r.drift_duplicated,
            time_ms: s.time_ms,
        })
    }

    fn is_monotonic_before(self, cur: &MicSample) -> bool {
        let core_ok = cur.packets >= self.packets
            && cur.bad_packets >= self.bad_packets
            && cur.decoded_frames >= self.decoded_frames
            && cur.concealed_frames >= self.concealed_frames
            && cur.rx_overflow >= self.rx_overflow
            && cur.late_sdus.unwrap_or(0) >= self.late_sdus
            && cur.jitter_resyncs.unwrap_or(0) >= self.jitter_resyncs
            && cur.decode_errors.unwrap_or(0) >= self.decode_errors;
        if !core_ok {
            return false;
        }
        match cur.render {
            Some(r) => {
                r.frames_written >= self.frames_written
                    && r.silence_frames >= self.silence_frames
                    && r.underruns >= self.underruns
                    && r.overflow >= self.render_overflow
                    && r.drift_dropped >= self.drift_dropped
                    && r.drift_duplicated >= self.drift_duplicated
            }
            None => true,
        }
    }
}

/// Captures the current microphone counters as a Reset baseline.
pub fn take_mic_baseline(s: Option<&LinkSample>) -> Option<MicBaseline> {
    MicBaseline::from_sample(s?)
}

/// Returns the trailing contiguous slice of samples belonging to the latest
/// active microphone run, stopping cleanly whenever mic goes `None` or a new
/// stream/counter reset starts.
pub fn trailing_mic_run(samples: &[LinkSample]) -> &[LinkSample] {
    let Some(end_idx) = samples.iter().rposition(|s| s.mic.is_some()) else {
        return &[];
    };
    let mut start = end_idx;
    while start > 0 {
        let Some(prev) = samples[start - 1].mic.as_deref() else { break };
        let Some(cur) = samples[start].mic.as_deref() else { break };
        if !mic_monotonic(prev, cur) {
            break;
        }
        start -= 1;
    }
    &samples[start..=end_idx]
}

fn mic_monotonic(prev: &MicSample, cur: &MicSample) -> bool {
    if prev.link != cur.link || cur.packets < prev.packets || cur.decoded_frames < prev.decoded_frames {
        return false;
    }
    match (prev.render, cur.render) {
        (Some(pr), Some(cr)) => cr.frames_written >= pr.frames_written && cr.underruns >= pr.underruns,
        _ => true,
    }
}

/// Computes per-second rates from consecutive microphone samples (breaking on gaps
/// or counter restarts).
pub fn mic_rate_series(samples: &[LinkSample], pick: impl Fn(&MicSample) -> Option<u64>) -> Vec<Option<f64>> {
    samples
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let p = &samples[i.checked_sub(1)?];
            let (xm, pm) = (x.mic.as_deref()?, p.mic.as_deref()?);
            if !mic_monotonic(pm, xm) {
                return None;
            }
            let dt = x.time_ms as i64 - p.time_ms as i64;
            if dt <= 0 || dt > GAP_MS as i64 {
                return None;
            }
            let now = pick(xm)?;
            let prev = pick(pm)?;
            let d = now.checked_sub(prev)?;
            Some((d as f64 * 1000.0) / dt as f64)
        })
        .collect()
}

/// Computes per-sample non-negative integer deltas across consecutive mic
/// samples (used for loss, PLC, jitter resync, underrun, and overflow charts).
pub fn mic_delta_series(samples: &[LinkSample], pick: impl Fn(&MicSample) -> Option<u64>) -> Vec<Option<f64>> {
    samples
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let xm = x.mic.as_deref()?;
            let prev_idx = i.checked_sub(1)?;
            let p = &samples[prev_idx];
            let pm = p.mic.as_deref()?;
            if !mic_monotonic(pm, xm) {
                return None;
            }
            let now = pick(xm)?;
            let prev = pick(pm)?;
            now.checked_sub(prev).map(|d| d as f64)
        })
        .collect()
}

/// Cumulative microphone statistics since stream start or since Reset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicLossStats {
    pub packets: u64,
    pub bad_packets: u64,
    pub bad_pct: f64,
    pub decoded_frames: u64,
    pub concealed_frames: u64,
    pub conceal_pct: f64,
    pub rx_overflow: u64,
    pub late_sdus: Option<u64>,
    pub jitter_resyncs: Option<u64>,
    pub decode_errors: Option<u64>,
    pub frames_written: Option<u64>,
    pub silence_frames: Option<u64>,
    pub silence_pct: Option<f64>,
    pub underruns: Option<u64>,
    pub render_overflow: Option<u64>,
    pub drift_dropped: Option<u64>,
    pub drift_duplicated: Option<u64>,
    pub since_reset: bool,
}

/// Computes microphone statistics over the latest active run from either `reset`
/// (if still valid) or the start of the active run.
pub fn mic_loss_stats(samples: &[LinkSample], reset: Option<&MicBaseline>) -> Option<MicLossStats> {
    let run = trailing_mic_run(samples);
    let last_sample = run.last()?;
    let cur = last_sample.mic.as_deref()?;
    let (base, since_reset) = match reset {
        Some(r) if r.is_monotonic_before(cur) => (*r, true),
        _ => (MicBaseline::from_sample(run.first()?)?, false),
    };
    let packets = cur.packets.saturating_sub(base.packets);
    let bad_packets = cur.bad_packets.saturating_sub(base.bad_packets);
    let decoded_frames = cur.decoded_frames.saturating_sub(base.decoded_frames);
    let concealed_frames = cur.concealed_frames.saturating_sub(base.concealed_frames);
    let rx_overflow = cur.rx_overflow.saturating_sub(base.rx_overflow);
    let total_frames = decoded_frames.saturating_add(concealed_frames);
    let denom_packets = packets.max(total_frames);
    let render = cur.render.map(|r| {
        let frames_written = r.frames_written.saturating_sub(base.frames_written);
        let silence_frames = r.silence_frames.saturating_sub(base.silence_frames);
        let total_rendered = frames_written.saturating_add(silence_frames);
        (
            frames_written,
            silence_frames,
            (total_rendered > 0).then(|| percent(silence_frames as f64, total_rendered as f64)),
            r.underruns.saturating_sub(base.underruns),
            r.overflow.saturating_sub(base.render_overflow),
            r.drift_dropped.saturating_sub(base.drift_dropped),
            r.drift_duplicated.saturating_sub(base.drift_duplicated),
        )
    });
    Some(MicLossStats {
        packets,
        bad_packets,
        bad_pct: percent(bad_packets as f64, denom_packets as f64),
        decoded_frames,
        concealed_frames,
        conceal_pct: percent(concealed_frames as f64, total_frames as f64),
        rx_overflow,
        late_sdus: cur.late_sdus.map(|v| v.saturating_sub(base.late_sdus)),
        jitter_resyncs: cur.jitter_resyncs.map(|v| v.saturating_sub(base.jitter_resyncs)),
        decode_errors: cur.decode_errors.map(|v| v.saturating_sub(base.decode_errors)),
        frames_written: render.as_ref().map(|r| r.0),
        silence_frames: render.as_ref().map(|r| r.1),
        silence_pct: render.as_ref().and_then(|r| r.2),
        underruns: render.as_ref().map(|r| r.3),
        render_overflow: render.as_ref().map(|r| r.4),
        drift_dropped: render.as_ref().map(|r| r.5),
        drift_duplicated: render.as_ref().map(|r| r.6),
        since_reset,
    })
}

/// 60-second rolling numeric summary of microphone stream telemetry.
#[derive(Debug, Clone, PartialEq)]
pub struct MicPerformanceSummary {
    pub link: String,
    pub codec: String,
    pub rate: u32,
    pub packets: u64,
    pub bad_packets: u64,
    pub air_loss_pct: Option<f64>,
    pub decoded_frames: u64,
    pub concealed_frames: u64,
    pub plc_pct: Option<f64>,
    pub rx_overflow: u64,
    pub late_sdus: Option<u64>,
    pub jitter_resyncs: Option<u64>,
    pub decode_errors: Option<u64>,
    pub peak_db: Option<f64>,
    pub avg_rms_db: Option<f64>,
    pub clipped_samples: u64,
    pub render_underruns: Option<u64>,
    pub render_overflow: Option<u64>,
    pub render_silence_pct: Option<f64>,
    pub render_drift_dropped: Option<u64>,
    pub render_drift_duplicated: Option<u64>,
    pub render_queued_ms_p95: Option<f64>,
}

fn find_render_pair(window: &[LinkSample]) -> Option<(MicRenderCounters, MicRenderCounters)> {
    let first = window.iter().find_map(|s| s.mic.as_deref().and_then(|m| m.render))?;
    let last = window.iter().rev().find_map(|s| s.mic.as_deref().and_then(|m| m.render))?;
    Some((first, last))
}

/// Summarizes the last 60 seconds of the active microphone run.
pub fn mic_performance_summary(samples: &[LinkSample]) -> Option<MicPerformanceSummary> {
    let run = trailing_mic_run(samples);
    let last_sample = run.last()?;
    let now = last_sample.mic.as_deref()?;
    let start_ms = last_sample.time_ms.saturating_sub(60_000);
    let idx = run.partition_point(|s| s.time_ms < start_ms);
    let window = &run[idx..];
    let first = window.first()?.mic.as_deref()?;

    let packets = now.packets.saturating_sub(first.packets);
    let bad_packets = now.bad_packets.saturating_sub(first.bad_packets);
    let decoded_frames = now.decoded_frames.saturating_sub(first.decoded_frames);
    let concealed_frames = now.concealed_frames.saturating_sub(first.concealed_frames);
    let rx_overflow = now.rx_overflow.saturating_sub(first.rx_overflow);
    let total_frames = decoded_frames.saturating_add(concealed_frames);
    let denom_packets = packets.max(total_frames);
    let air_loss_pct = (denom_packets > 0).then(|| percent(bad_packets as f64, denom_packets as f64));
    let plc_pct = (total_frames > 0).then(|| percent(concealed_frames as f64, total_frames as f64));

    let late_sdus = now.late_sdus.zip(first.late_sdus).map(|(n, b)| n.saturating_sub(b));
    let jitter_resyncs = now.jitter_resyncs.zip(first.jitter_resyncs).map(|(n, b)| n.saturating_sub(b));
    let decode_errors = now.decode_errors.zip(first.decode_errors).map(|(n, b)| n.saturating_sub(b));

    let peak_db = window.iter().filter_map(|s| s.mic.as_deref()?.peak_db).filter(|v| v.is_finite()).reduce(f64::max);
    let rms_vals: Vec<f64> =
        window.iter().filter_map(|s| s.mic.as_deref()?.rms_db).filter(|v| v.is_finite() && *v > -119.5).collect();
    let avg_rms_db = if rms_vals.is_empty() {
        window.iter().filter_map(|s| s.mic.as_deref()?.rms_db).filter(|v| v.is_finite()).reduce(f64::max)
    } else {
        Some(rms_vals.iter().sum::<f64>() / rms_vals.len() as f64)
    };
    let clipped_samples: u64 = window.iter().filter_map(|s| s.mic.as_deref().map(|m| m.clipped_samples)).sum();

    let (render_underruns, render_overflow, render_silence_pct, render_drift_dropped, render_drift_duplicated) =
        match find_render_pair(window) {
            Some((b, n)) => {
                let written = n.frames_written.saturating_sub(b.frames_written);
                let silence = n.silence_frames.saturating_sub(b.silence_frames);
                let tot = written.saturating_add(silence);
                (
                    Some(n.underruns.saturating_sub(b.underruns)),
                    Some(n.overflow.saturating_sub(b.overflow)),
                    (tot > 0).then(|| percent(silence as f64, tot as f64)),
                    Some(n.drift_dropped.saturating_sub(b.drift_dropped)),
                    Some(n.drift_duplicated.saturating_sub(b.drift_duplicated)),
                )
            }
            None => (None, None, None, None, None),
        };
    let mut queued: Vec<f64> =
        window.iter().filter_map(|s| s.mic.as_deref()?.render_queued_ms).filter(|v| v.is_finite()).collect();
    queued.sort_by(f64::total_cmp);
    let render_queued_ms_p95 = (!queued.is_empty()).then(|| queued[(queued.len() * 95).div_ceil(100) - 1]);

    Some(MicPerformanceSummary {
        link: now.link.clone(),
        codec: now.codec.clone(),
        rate: now.rate,
        packets,
        bad_packets,
        air_loss_pct,
        decoded_frames,
        concealed_frames,
        plc_pct,
        rx_overflow,
        late_sdus,
        jitter_resyncs,
        decode_errors,
        peak_db,
        avg_rms_db,
        clipped_samples,
        render_underruns,
        render_overflow,
        render_silence_pct,
        render_drift_dropped,
        render_drift_duplicated,
        render_queued_ms_p95,
    })
}

/// Evaluates the trailing live microphone window (~3 s = `QUALITY_DROP_SAMPLES`)
/// into scored findings for the separate Microphone Stream Quality score card.
pub fn analyze_mic_performance(samples: &[LinkSample]) -> Vec<Finding> {
    let run = trailing_mic_run(samples);
    let Some(last) = run.last() else { return Vec::new() };
    let Some(now) = last.mic.as_deref() else { return Vec::new() };
    let start = run.len().saturating_sub(QUALITY_DROP_SAMPLES);
    let slice = &run[start..];
    let Some(before) = slice.first().and_then(|s| s.mic.as_deref()) else {
        return Vec::new();
    };

    let mut findings = Vec::new();
    let packets = now.packets.saturating_sub(before.packets);
    let bad_packets = now.bad_packets.saturating_sub(before.bad_packets);
    let decoded = now.decoded_frames.saturating_sub(before.decoded_frames);
    let concealed = now.concealed_frames.saturating_sub(before.concealed_frames);
    let total_frames = decoded.saturating_add(concealed);
    let denom_packets = packets.max(total_frames);

    if denom_packets >= 10 && bad_packets > 0 {
        let pct = percent(bad_packets as f64, denom_packets as f64);
        if pct > 5.0 {
            findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "mic.perf.air_loss",
                cause_key: "mic.perf.cause.air_loss",
                value: pct_text(pct),
            });
        } else if pct > 1.0 {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "mic.perf.air_loss",
                cause_key: "mic.perf.cause.air_loss",
                value: pct_text(pct),
            });
        }
    }

    if total_frames >= 10 && concealed > 0 {
        let pct = percent(concealed as f64, total_frames as f64);
        if pct > 5.0 {
            findings.push(Finding {
                severity: IssueSeverity::Bad,
                key: "mic.perf.plc_high",
                cause_key: "mic.perf.cause.plc_high",
                value: pct_text(pct),
            });
        } else if pct > 1.5 {
            findings.push(Finding {
                severity: IssueSeverity::Warn,
                key: "mic.perf.plc_high",
                cause_key: "mic.perf.cause.plc_high",
                value: pct_text(pct),
            });
        }
    }

    let late = now.late_sdus.zip(before.late_sdus).map_or(0, |(n, b)| n.saturating_sub(b));
    let resyncs = now.jitter_resyncs.zip(before.jitter_resyncs).map_or(0, |(n, b)| n.saturating_sub(b));
    if resyncs > 0 || late > 3 {
        let sev = if resyncs >= 3 { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(Finding {
            severity: sev,
            key: "mic.perf.jitter_late",
            cause_key: "mic.perf.cause.jitter_late",
            value: if resyncs > 0 {
                t!("ui.diag.mic_jitter_value", late, resyncs)
            } else {
                t!("ui.diag.mic_late_value", late)
            },
        });
    }

    let decode_err = now.decode_errors.zip(before.decode_errors).map_or(0, |(n, b)| n.saturating_sub(b));
    if decode_err > 0 {
        findings.push(Finding {
            severity: if decode_err > 3 { IssueSeverity::Bad } else { IssueSeverity::Warn },
            key: "mic.perf.decode_errors",
            cause_key: "mic.perf.cause.decode_errors",
            value: decode_err.to_string(),
        });
    }

    let rx_overflow = now.rx_overflow.saturating_sub(before.rx_overflow);
    let render_pair = find_render_pair(slice);
    let render_overflow = render_pair.map_or(0, |(b, n)| n.overflow.saturating_sub(b.overflow));
    let total_overflow = rx_overflow.saturating_add(render_overflow);
    if total_overflow > 0 {
        findings.push(Finding {
            severity: if total_overflow > 1000 { IssueSeverity::Bad } else { IssueSeverity::Warn },
            key: "mic.perf.rx_overflow",
            cause_key: "mic.perf.cause.rx_overflow",
            value: total_overflow.to_string(),
        });
    }

    let underruns = render_pair.map_or(0, |(b, n)| n.underruns.saturating_sub(b.underruns));
    if underruns > 0 {
        findings.push(Finding {
            severity: if underruns >= 3 { IssueSeverity::Bad } else { IssueSeverity::Warn },
            key: "mic.perf.render_underruns",
            cause_key: "mic.perf.cause.render_underruns",
            value: underruns.to_string(),
        });
    }

    let clipped: u64 = slice.iter().filter_map(|s| s.mic.as_deref().map(|m| m.clipped_samples)).sum();
    if clipped >= 5 {
        findings.push(Finding {
            severity: IssueSeverity::Warn,
            key: "mic.perf.clipping",
            cause_key: "mic.perf.cause.clipping",
            value: clipped.to_string(),
        });
    }

    let peaks: Vec<f64> = slice.iter().filter_map(|s| s.mic.as_deref()?.peak_db).filter(|v| v.is_finite()).collect();
    if peaks.len() >= 4
        && let Some(max_peak) = peaks.iter().copied().reduce(f64::max)
        && max_peak <= -119.5
        && total_frames >= 20
    {
        findings.push(Finding {
            severity: IssueSeverity::Info,
            key: "mic.perf.signal_silent",
            cause_key: "mic.perf.cause.signal_silent",
            value: db_text(max_peak),
        });
    }

    findings.sort_by_key(|f| f.severity.sort_rank());
    findings
}

// ---- Connection flow tab ------------------------------------------------------

/// "+1.234 s" since the attempt started
pub fn elapsed_text(ms: Option<u64>) -> String {
    ms.map_or_else(String::new, |ms| format!("+{} s", to_fixed(ms as f64 / 1000.0, 3)))
}

// ---- Radio tab: the Wi-Fi scan ------------------------------------------------

/// A Wi-Fi band
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    G2_4,
    G5,
    G6,
}

impl Band {
    /// "2.4", "5", "6"
    pub fn as_str(self) -> &'static str {
        match self {
            Band::G2_4 => "2.4",
            Band::G5 => "5",
            Band::G6 => "6",
        }
    }
}

/// The scan table's filter: 2.4 GHz first, the only band Bluetooth shares
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BandFilter {
    #[default]
    G2_4,
    G5,
    G6,
    All,
}

pub fn band_of(mhz: u32) -> Band {
    if mhz < 2500 {
        Band::G2_4
    } else if mhz < 5925 {
        Band::G5
    } else {
        Band::G6
    }
}

/// The access points the band drawing can show (2.4 GHz)
pub fn near(scan: &[WifiAccessPoint]) -> Vec<&WifiAccessPoint> {
    scan.iter().filter(|ap| ap.mhz < 2500).collect()
}

/// The table's rows
pub fn shown(scan: &[WifiAccessPoint], filter: BandFilter) -> Vec<&WifiAccessPoint> {
    scan.iter()
        .filter(|ap| {
            let band = band_of(ap.mhz);
            match filter {
                BandFilter::All => true,
                BandFilter::G2_4 => band == Band::G2_4,
                BandFilter::G5 => band == Band::G5,
                BandFilter::G6 => band == Band::G6,
            }
        })
        .collect()
}

/// The text under an empty table: the 2.4 GHz band has its own
pub fn scan_empty_key(filter: BandFilter) -> &'static str {
    if filter == BandFilter::G2_4 { "ui.radio.scan_empty" } else { "ui.radio.scan_none" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::{EncodeLoad, RemoteChipFeatures};

    fn features(edr_2m: bool, edr_3m: bool, largest: &str) -> RemoteChip {
        RemoteChip {
            device_id: None,
            company_id: None,
            company: None,
            version: None,
            lmp_version: None,
            lmp_subversion: None,
            features: Some(RemoteChipFeatures {
                edr_2m,
                edr_3m,
                three_slot: true,
                five_slot: true,
                edr_three_slot: true,
                edr_five_slot: true,
                largest_packet: largest.into(),
            }),
        }
    }

    // The series of the capture and radio tabs
    #[test]
    fn gaps_row_is_the_count_with_the_audio_lost_when_known() {
        assert_eq!(gaps_text(0, Some(0.0)), "0");
        assert_eq!(gaps_text(3, Some(0.0)), "3");
        assert_eq!(gaps_text(3, None), "3");
        assert_eq!(gaps_text(2, Some(40.0)), "2 (40 ms lost)");
    }

    #[test]
    fn names_the_remote_chips_fastest_packet_type_with_its_rate() {
        assert_eq!(chip_packet_text(Some(&features(true, true, "3-DH5"))), "3-DH5 (3 Mbps)");
        assert_eq!(chip_packet_text(Some(&features(true, false, "2-DH5"))), "2-DH5 (2 Mbps)");
        assert_eq!(chip_packet_text(Some(&features(false, false, "DH5"))), "DH5 (1 Mbps)");
        let company_only = RemoteChip { company: Some("Airoha".into()), features: None, ..features(true, true, "") };
        assert_eq!(chip_packet_text(Some(&company_only)), DASH);
        assert_eq!(chip_packet_text(None), DASH);
    }

    // The Diagnostics screen
    #[test]
    fn verbose_logging_choice_follows_the_cores_state() {
        assert_eq!(verbose_choice(None), VerboseChoice::Off);
        let v = VerboseState { level: LogLevel::Debug, until_ms: 0 };
        assert_eq!(verbose_choice(Some(&v)), VerboseChoice::Debug);
        assert_eq!(verbose_choice(Some(&VerboseState { level: LogLevel::Trace, ..v })), VerboseChoice::Trace);
        assert_eq!(verbose_level(VerboseChoice::Debug), Some(LogLevel::Debug));
        assert_eq!(verbose_level(VerboseChoice::Off), None);
        assert!(verbose_help(Some(&v)).starts_with("On until "));
        assert_eq!(verbose_help(None), t("ui.diag.verbose_help"));
    }

    #[test]
    fn shows_the_links_details_in_words() {
        let d = LinkDetails {
            role: Some(LinkRole::Central),
            role_changes: 0,
            mode: Some(LinkMode::Active),
            sniff_interval_ms: None,
            sniff_entries: 0,
            encryption_key_size: Some(16),
            supervision_timeout_ms: Some(20000.0),
            failed_contacts: Some(0),
            failed_contacts_stream: Some(3),
            failed_contacts_per_second: Some(0.25),
            link_quality: Some(231),
        };
        assert_eq!(role_text(&d), "Central");
        assert_eq!(mode_text(&d), "Active");
        assert_eq!(key_size_text(&d), "16 bytes");
        assert_eq!(supervision_text(&d), "20 s");
        assert_eq!(link_quality_text(&d), "231 / 255");
        assert_eq!(failed_text(&d), "3 (0.3 /s)");
        let sniff = LinkDetails {
            role: Some(LinkRole::Peripheral),
            role_changes: 2,
            mode: Some(LinkMode::Sniff),
            sniff_interval_ms: Some(52.5),
            sniff_entries: 1,
            supervision_timeout_ms: Some(1250.0),
            ..d.clone()
        };
        assert_eq!(role_text(&sniff), "Peripheral (changes: 2)");
        assert_eq!(mode_text(&sniff), "Sniff, every 53 ms (sniff entries: 1)");
        assert_eq!(seconds_text(1250.0), "1.25 s");
        let none = LinkDetails { role: None, mode: None, link_quality: None, failed_contacts_stream: None, ..d };
        assert_eq!(role_text(&none), DASH);
        assert_eq!(mode_text(&none), DASH);
        assert_eq!(link_quality_text(&none), DASH);
        assert_eq!(failed_text(&none), DASH);
    }

    #[test]
    fn stream_rows() {
        let s = LinkSample {
            controller_backlog: Some(4),
            controller_backlog_ms: Some(31.6),
            queue_depth: 3,
            queue_capacity: Some(64),
            queue_ms: Some(20),
            packets_per_second: 87.5,
            encode: Some(Box::new(EncodeLoad { load: 0.042, avg_us: 3.25, max_us: 120.0 })),
            ..Default::default()
        };
        // The backlog in ms, the packets beside it
        assert_eq!(backlog_text(Some(&s)), "32 ms (4 packets)");
        assert_eq!(backlog_text(Some(&LinkSample { controller_backlog_ms: None, ..s.clone() })), "4 packets");
        assert_eq!(backlog_text(None), DASH);
        assert_eq!(queue_text(Some(&s)), "3 / 64 packets");
        assert_eq!(wait_text(Some(&s)), "20 ms");
        assert_eq!(queue_status(&s), Status::Good);
        assert_eq!(queue_status(&LinkSample { queue_ms: Some(100), ..s.clone() }), Status::Warn);
        assert_eq!(queue_status(&LinkSample { queue_ms: Some(150), ..s.clone() }), Status::Bad);
        assert_eq!(queue_status(&LinkSample { queue_ms: None, queue_depth: 40, ..s.clone() }), Status::Bad);
        assert_eq!(packets_text(Some(&s)), "87.5 /s");
        assert_eq!(encode_text(Some(&s)), "4.2 % (per frame: avg 3.3 µs, max 120 µs)");
        assert_eq!(pct_text(12.4), "12 %");
    }

    #[test]
    fn driver_rows_follow_what_the_driver_tells() {
        use ipc::{DriverCounts, DriverTransfers};
        let reads = |avg_us, max_us| Some(DriverReads { reads: 10, avg_us, max_us });
        let v1_2 = DriverFacts {
            version: "1.0.3.0".into(),
            protocol_major: 1,
            protocol_minor: 2,
            capabilities: 0x1f,
            event_reads: reads(150.0, 1700.0),
            acl_reads: reads(90.0, 200.0),
            counts: Some(Box::new(DriverCounts {
                control: DriverTransfers { completed: 40, ..Default::default() },
                data_in: DriverTransfers { completed: 1200, cancelled: 8, ..Default::default() },
                data_out: DriverTransfers { completed: 5000, failed: 1, timed_out: 2, ..Default::default() },
                isoch_gaps: 4,
                completion_max_us: 12.3,
                ..Default::default()
            })),
        };
        let texts = |d: &DriverFacts| -> Vec<String> {
            driver_rows(d).into_iter().map(|(label, value, _)| format!("{label}: {value}")).collect()
        };
        assert_eq!(
            texts(&v1_2),
            [
                "Version: 1.0.3.0",
                "Protocol: 1.2",
                "Event read delay: avg 0.15 ms, max 1.70 ms",
                "ACL read delay: avg 0.09 ms, max 0.20 ms",
                "USB transfers: 6240 (3 failed)",
                "Failed isochronous packets: 0",
                "Isochronous gaps: 4",
                "Longest completion time: 12 µs",
            ]
        );
        let colours: Vec<_> = driver_rows(&v1_2).into_iter().map(|r| r.2).collect();
        assert_eq!(colours[4..], [Some(Status::Warn), None, Some(Status::Warn), None]);
        // Protocol 1.1 has no counters, 1.0 no read times either
        let v1_1 = DriverFacts { protocol_minor: 1, counts: None, ..v1_2 };
        assert_eq!(texts(&v1_1).len(), 4);
        let v1_0 = DriverFacts { protocol_minor: 0, event_reads: None, acl_reads: None, ..v1_1 };
        assert_eq!(texts(&v1_0), ["Version: 1.0.3.0", "Protocol: 1.0"]);
    }

    #[test]
    fn radio_rows() {
        assert_eq!(rssi_db(3.0), "+3 dB");
        assert_eq!(rssi_db(0.0), "0 dB");
        assert_eq!(rssi_value(-10.0), "-10 dB (≤ -66 dBm)");
        let s = LinkSample { afh_in_use: Some(52), afh_usable: Some(79), ..Default::default() };
        assert_eq!(afh_text(Some(&s), true), "AFH 52/79 ch, 79 usable by host classification");
        // Without developer mode: the channels in use, and the Wi-Fi channels avoided
        assert_eq!(afh_text(Some(&s), false), "AFH 52/79 ch");
        let avoiding = LinkSample { afh_avoided: "6".into(), ..s.clone() };
        assert_eq!(afh_text(Some(&avoiding), false), "AFH 52/79 ch (avoiding Wi-Fi 6)");
        assert_eq!(afh_text(Some(&LinkSample::default()), true), DASH);
        assert_eq!(afh_text(Some(&LinkSample::default()), false), DASH);
        assert_eq!(air_text(Some(&LinkSample { airtime: 0.123, ..Default::default() })), "12.3 %");
    }

    #[test]
    fn capture_rows() {
        assert_eq!(khz_text(48000.0), "48.0 kHz");
        assert_eq!(capture_ms_text(4.25), "4.3 ms");
        assert_eq!(capture_ms_text(0.0), "0 ms");
    }

    #[test]
    fn microphone_bar_and_time() {
        assert_eq!(bar_share(0.0), 0.0);
        assert_eq!(bar_share(1.0), 1.0);
        assert!((bar_share(0.5) - (1.0 - 6.0206 / 54.0)).abs() < 1e-3);
        assert_eq!(bar_share(0.0001), 0.0);
        let st = MicTestState { phase: "recording".into(), recorded_ms: 1500, max_ms: 10000, ..Default::default() };
        assert_eq!(mic_progress(&st), "1.5 s / 10.0 s");
        assert_eq!(mic_progress(&MicTestState { phase: "recorded".into(), ..st.clone() }), "1.5 s");
        assert_eq!(mic_progress(&MicTestState { phase: "idle".into(), ..st }), "");
        assert_eq!(elapsed_text(Some(1234)), "+1.234 s");
        assert_eq!(elapsed_text(None), "");
    }

    #[test]
    fn scans_wifi_by_band() {
        let ap = |ssid: &str, channel: u8, mhz: u32| WifiAccessPoint { ssid: ssid.into(), channel, mhz, rssi: -50 };
        let scan = vec![ap("home-2g", 6, 2437), ap("home-5g", 36, 5180), ap("x", 1, 2412), ap("", 11, 2462)];
        // 2.4 GHz first, the drawing 2.4 GHz only
        assert_eq!(shown(&scan, BandFilter::G2_4).len(), 3);
        assert_eq!(shown(&scan, BandFilter::G5).len(), 1);
        assert_eq!(shown(&scan, BandFilter::G6).len(), 0);
        assert_eq!(shown(&scan, BandFilter::All).len(), 4);
        assert_eq!(near(&scan).len(), 3);
        assert_eq!(band_of(5180).as_str(), "5");
        assert_eq!(band_of(5955), Band::G6);
        assert_eq!(scan_empty_key(BandFilter::G6), "ui.radio.scan_none");
    }

    // The performance analysis card

    fn link_details() -> LinkDetails {
        LinkDetails {
            role: None,
            role_changes: 0,
            mode: None,
            sniff_interval_ms: None,
            sniff_entries: 0,
            encryption_key_size: None,
            supervision_timeout_ms: None,
            failed_contacts: None,
            failed_contacts_stream: None,
            failed_contacts_per_second: None,
            link_quality: None,
        }
    }

    #[test]
    fn analysis_uses_the_send_queues_own_colours() {
        let quiet = LinkSample { queue_ms: Some(20), ..Default::default() };
        assert!(analyze_stream(Some(&quiet)).is_empty());
        let filling = LinkSample { queue_ms: Some(100), ..Default::default() };
        let f = analyze_stream(Some(&filling));
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].severity, f[0].key, f[0].value.as_str()), (IssueSeverity::Warn, "perf.queue_high", "100 ms"));
        let full = LinkSample { queue_ms: Some(150), ..Default::default() };
        let f = analyze_stream(Some(&full));
        assert_eq!((f[0].severity, f[0].key), (IssueSeverity::Bad, "perf.queue_overloaded"));
        // Without the wait, the depth is what the row shows
        let depth = LinkSample { queue_ms: None, queue_depth: 40, queue_capacity: Some(64), ..Default::default() };
        assert_eq!(analyze_stream(Some(&depth))[0].value, "40 / 64 packets");
    }

    #[test]
    fn analysis_flags_the_encoder_and_the_radio() {
        let s = LinkSample {
            encode: Some(Box::new(EncodeLoad { load: 0.9, avg_us: 10.0, max_us: 1200.0 })),
            airtime: 0.85,
            controller_backlog: Some(20),
            packets_per_second: 5.0,
            afh_usable: Some(20),
            afh_in_use: Some(20),
            ..Default::default()
        };
        let keys: Vec<&str> = analyze_stream(Some(&s)).iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            [
                "perf.encode_overloaded",
                "perf.encode_spike",
                "perf.airtime_high",
                "perf.backlog_high",
                "perf.low_packet_rate",
                "perf.afh_few_channels",
            ]
        );
        let high = LinkSample {
            encode: Some(Box::new(EncodeLoad { load: 0.6, avg_us: 1.0, max_us: 100.0 })),
            ..Default::default()
        };
        assert_eq!(analyze_stream(Some(&high))[0].key, "perf.encode_high");
        let avoiding = LinkSample { afh_usable: Some(60), afh_in_use: Some(30), ..Default::default() };
        assert_eq!(analyze_stream(Some(&avoiding))[0].key, "perf.afh_avoiding");
    }

    #[test]
    fn analysis_reads_the_links_details() {
        let d = LinkDetails {
            link_quality: Some(80),
            failed_contacts_stream: Some(10),
            failed_contacts_per_second: Some(2.0),
            role_changes: 5,
            sniff_entries: 6,
            ..link_details()
        };
        let keys: Vec<&str> = analyze_link(Some(&d)).iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            [
                "perf.link_quality_low",
                "perf.failed_contacts",
                "perf.high_failure_rate",
                "perf.role_changes",
                "perf.sniff_entries",
            ]
        );
        let moderate = LinkDetails { link_quality: Some(150), ..link_details() };
        assert_eq!(analyze_link(Some(&moderate))[0].key, "perf.link_quality_moderate");
        assert!(analyze_link(None).is_empty());
    }

    #[test]
    fn analysis_reads_the_capture_gaps() {
        assert!(analyze_capture(0, None).is_empty());
        let bad = analyze_capture(2, Some(250.0));
        assert_eq!(
            (bad[0].severity, bad[0].key, bad[0].value.as_str()),
            (IssueSeverity::Bad, "perf.capture_lost", "250 ms")
        );
        let warn = analyze_capture(2, Some(40.0));
        assert_eq!((warn[0].severity, warn[0].key), (IssueSeverity::Warn, "perf.capture_gaps"));
        let unknown = analyze_capture(2, None);
        assert_eq!((unknown[0].severity, unknown[0].key), (IssueSeverity::Info, "perf.capture_gaps_count"));
        let no_measurable_loss = analyze_capture(2, Some(0.0));
        assert_eq!(
            (no_measurable_loss[0].severity, no_measurable_loss[0].key),
            (IssueSeverity::Info, "perf.capture_gaps_count")
        );
    }

    #[test]
    fn performance_analysis_uses_recent_counter_deltas() {
        let counters = |dropped, capture_dropped, gaps, lost| ipc::LinkCounters {
            total: LinkTotals {
                dropped,
                capture_dropped,
                capture_discontinuities: gaps,
                capture_lost: lost,
                ..Default::default()
            },
            ..Default::default()
        };
        let before = LinkSample {
            time_ms: 0,
            dropped: 50,
            capture_dropped: 500,
            capture_discontinuities: Some(3),
            capture_lost: Some(480),
            source_rate: Some(48_000),
            counters: Some(counters(50, 500, 3, 480)),
            link_details: Some(Box::new(LinkDetails {
                failed_contacts_stream: Some(8),
                role_changes: 5,
                sniff_entries: 6,
                ..link_details()
            })),
            ..Default::default()
        };
        let now = LinkSample {
            time_ms: 10_000,
            dropped: 56,
            capture_dropped: 620,
            capture_discontinuities: Some(4),
            capture_lost: Some(1_440),
            source_rate: Some(48_000),
            counters: Some(counters(56, 620, 4, 1_440)),
            link_details: Some(Box::new(LinkDetails {
                failed_contacts_stream: Some(14),
                role_changes: 6,
                sniff_entries: 7,
                ..link_details()
            })),
            ..Default::default()
        };
        let findings = analyze_performance(&[before, now], None);
        let keyed: Vec<(&str, IssueSeverity, &str)> =
            findings.iter().map(|f| (f.key, f.severity, f.value.as_str())).collect();
        assert!(keyed.contains(&("perf.packet_drops", IssueSeverity::Bad, "6")));
        assert!(keyed.contains(&("perf.encoder_dropped_frames", IssueSeverity::Warn, "120")));
        assert!(keyed.contains(&("perf.capture_gaps", IssueSeverity::Warn, "20 ms")));
        assert!(keyed.contains(&("perf.failed_contacts", IssueSeverity::Warn, "6")));
        assert!(!keyed.iter().any(|(key, _, _)| *key == "perf.role_changes"));
        assert!(!keyed.iter().any(|(key, _, _)| *key == "perf.sniff_entries"));
    }

    #[test]
    fn performance_findings_expire_after_the_quality_window() {
        let samples: Vec<LinkSample> =
            (0..42).map(|i| LinkSample { time_ms: i * 250, dropped: 20, ..Default::default() }).collect();
        let findings = analyze_performance(&samples, None);
        assert!(!findings.iter().any(|f| f.key == "perf.packet_drops"));
    }

    #[test]
    fn performance_summary_uses_the_last_minute_and_excludes_older_peaks() {
        let sample = |time_ms, packets, dropped, queue_ms, lost, encode_load, airtime| LinkSample {
            time_ms,
            queue_ms: Some(queue_ms),
            packets_per_second: 100.0,
            airtime,
            source_rate: Some(48_000),
            counters: Some(ipc::LinkCounters {
                total: LinkTotals {
                    packets,
                    dropped,
                    capture_dropped: lost / 2,
                    capture_discontinuities: u64::from(lost > 0),
                    capture_lost: lost,
                    ..Default::default()
                },
                ..Default::default()
            }),
            encode: Some(Box::new(EncodeLoad { load: encode_load, avg_us: 0.0, max_us: 0.0 })),
            ..Default::default()
        };
        let samples = [
            sample(0, 100, 10, 250, 0, 0.2, 0.2),
            sample(10_000, 1_000, 12, 25, 0, 0.3, 0.4),
            sample(40_000, 4_000, 17, 70, 0, 0.9, 0.7),
            sample(70_000, 7_000, 19, 120, 960, 0.5, 0.6),
        ];
        let summary = performance_summary(&samples, None).unwrap();
        assert_eq!(summary.packet_drops, 7);
        assert!((summary.packet_loss_pct.unwrap() - 100.0 * 7.0 / 6007.0).abs() < 1e-9);
        assert_eq!(summary.queue_wait_p95_ms, Some(120));
        assert_eq!(summary.queue_wait_max_ms, Some(120));
        assert_eq!(summary.encoder_dropped_frames, 480);
        assert_eq!(summary.capture_gaps, Some(1));
        assert_eq!(summary.capture_lost_ms, Some(20.0));
        assert_eq!(summary.peak_encoder_load_pct, Some(90.0));
        assert_eq!(summary.peak_airtime_pct, Some(70.0));
        assert!(performance_summary(&[], None).is_none());
    }

    #[test]
    fn analysis_score_charges_only_actionable_findings() {
        let info = analyze_capture(2, None);
        assert_eq!(performance_score(&[]), 100);
        assert_eq!(performance_score(&info), 100);
        assert_eq!(performance_score(&analyze_capture(2, Some(250.0))), 75);
        assert_eq!(performance_score(&analyze_capture(2, Some(40.0))), 90);
    }

    #[test]
    fn breakdown_separates_causes_and_sorts_by_impact() {
        let clean = performance_breakdown(&[]);
        assert_eq!((clean.score, clean.status, clean.total_penalty), (100, Status::Good, 0));
        assert!(clean.issues.is_empty());
        assert!(clean.notes.is_empty());

        let info_only = performance_breakdown(&analyze_capture(2, None));
        assert_eq!((info_only.score, info_only.status, info_only.total_penalty), (100, Status::Good, 0));
        assert!(info_only.issues.is_empty());
        assert_eq!(info_only.notes.len(), 1);
        assert_eq!(info_only.notes[0].cause_key, "perf.cause.capture_gaps_count");

        let mut mixed = analyze_capture(2, None);
        mixed.extend(analyze_capture(2, Some(40.0)));
        mixed.extend(analyze_capture(2, Some(250.0)));
        let b = performance_breakdown(&mixed);
        assert_eq!((b.score, b.status, b.total_penalty), (65, Status::Bad, 35));
        assert_eq!(b.issues.len(), 2);
        assert_eq!(b.issues[0].severity, IssueSeverity::Bad);
        assert_eq!(b.issues[0].penalty(), 25);
        assert_eq!(b.issues[1].severity, IssueSeverity::Warn);
        assert_eq!(b.issues[1].penalty(), 10);
        assert_eq!(b.notes.len(), 1);

        let warn_only = performance_breakdown(&analyze_capture(2, Some(40.0)));
        assert_eq!((warn_only.score, warn_only.status, warn_only.total_penalty), (90, Status::Warn, 10));
        assert_eq!(warn_only.issues.len(), 1);
    }

    #[test]
    fn every_analysis_key_is_in_the_language_files() {
        let stream = LinkSample {
            queue_ms: Some(150),
            encode: Some(Box::new(EncodeLoad { load: 0.9, avg_us: 10.0, max_us: 1200.0 })),
            airtime: 0.85,
            controller_backlog: Some(20),
            packets_per_second: 5.0,
            afh_usable: Some(20),
            afh_in_use: Some(20),
            ..Default::default()
        };
        let queue_high = LinkSample { queue_ms: Some(100), ..Default::default() };
        let encode_high = LinkSample {
            encode: Some(Box::new(EncodeLoad { load: 0.6, avg_us: 1.0, max_us: 100.0 })),
            ..Default::default()
        };
        let afh = LinkSample { afh_usable: Some(60), afh_in_use: Some(30), ..Default::default() };
        let d = LinkDetails {
            link_quality: Some(80),
            failed_contacts_stream: Some(10),
            failed_contacts_per_second: Some(2.0),
            role_changes: 5,
            sniff_entries: 6,
            ..link_details()
        };
        let moderate = LinkDetails { link_quality: Some(150), ..link_details() };
        let mut findings: Vec<Finding> = Vec::new();
        for s in [stream, queue_high, encode_high, afh] {
            findings.extend(analyze_stream(Some(&s)));
        }
        findings.extend(analyze_link(Some(&d)));
        findings.extend(analyze_link(Some(&moderate)));
        findings.extend(analyze_capture(2, Some(250.0)));
        findings.extend(analyze_capture(2, Some(40.0)));
        findings.extend(analyze_capture(2, None));
        for f in &findings {
            assert!(crate::i18n::has_key(f.key), "missing translation: {}", f.key);
            assert!(crate::i18n::has_key(f.cause_key), "missing cause translation: {}", f.cause_key);
        }
        // The analysis card and tab's own texts
        for key in [
            "perf.score",
            "perf.no_issues",
            "perf.not_streaming",
            "perf.reasons_below_100",
            "perf.penalty",
            "perf.info_badge",
            "perf.notes_heading",
            "perf.packet_drops",
            "perf.cause.packet_drops",
            "perf.encoder_dropped_frames",
            "perf.cause.encoder_dropped_frames",
            "perf.iso_underruns",
            "perf.cause.iso_underruns",
            "perf.iso_dropped",
            "perf.cause.iso_dropped",
            "perf.voice_rx_loss",
            "perf.cause.voice_rx_loss",
            "ui.diag.tab_analysis",
            "diag.analysis.summary",
            "diag.analysis.window",
            "diag.analysis.caveat",
            "diag.analysis.packet_loss",
            "diag.analysis.queue_p95",
            "diag.analysis.queue_max",
            "diag.analysis.capture_timeline",
            "diag.analysis.load_timeline",
            "diag.analysis.synced_charts",
            "diag.analysis.no_data",
        ] {
            assert!(crate::i18n::has_key(key), "missing translation: {key}");
        }
    }

    #[test]
    fn analysis_handles_codec_budget_ms_backlog_smoothing_and_le_voice() {
        // 1) AAC 48 kHz (21.3 ms frame budget): a 1.5 ms spike is < 80% budget -> no false alarm
        let aac_ok = LinkSample {
            encode: Some(Box::new(EncodeLoad { load: 0.05, avg_us: 1066.0, max_us: 1500.0 })),
            controller_backlog: Some(15),
            controller_backlog_ms: Some(40.0), // 40 ms <= 60 ms -> fine despite 15 packets
            ..Default::default()
        };
        assert!(analyze_stream(Some(&aac_ok)).is_empty());

        // 2) Controller backlog > 120 ms is Bad even at low packet count
        let slow_backlog =
            LinkSample { controller_backlog: Some(4), controller_backlog_ms: Some(140.0), ..Default::default() };
        let f = analyze_stream(Some(&slow_backlog));
        assert_eq!((f[0].severity, f[0].key, f[0].value.as_str()), (IssueSeverity::Bad, "perf.backlog_high", "140 ms"));

        // 3) Single-tick spike in a 4-sample window is filtered out by sustained smoothing
        let clean = LinkSample { queue_ms: Some(10), ..Default::default() };
        let blip = LinkSample { queue_ms: Some(180), ..Default::default() };
        let f_blip = analyze_performance(&[clean.clone(), clean.clone(), clean.clone(), blip.clone()], None);
        assert!(f_blip.is_empty(), "single tick blip should not drop score: {f_blip:?}");
        // Two sustained high ticks trigger immediately
        let f_sustained = analyze_performance(&[clean.clone(), clean.clone(), blip.clone(), blip], None);
        assert_eq!(f_sustained[0].key, "perf.queue_overloaded");

        // 4) LE Audio ISO underruns and drops + Voice RX air loss
        let iso0 = LinkSample {
            iso: Some(ipc::IsoCounters { cis: 2, sdu_sets: 100, underruns: 1, dropped: 0, ..Default::default() }),
            voice_rx: Some(ipc::VoiceRxCounters { packets: 100, bad: 0, concealed: 0 }),
            ..Default::default()
        };
        let iso1 = LinkSample {
            iso: Some(ipc::IsoCounters { cis: 2, sdu_sets: 200, underruns: 4, dropped: 1, ..Default::default() }),
            voice_rx: Some(ipc::VoiceRxCounters { packets: 200, bad: 8, concealed: 6 }),
            ..Default::default()
        };
        let f_le = analyze_performance(&[iso0, iso1], None);
        assert!(f_le.iter().any(|x| x.key == "perf.iso_underruns" && x.severity == IssueSeverity::Bad));
        assert!(f_le.iter().any(|x| x.key == "perf.iso_dropped" && x.severity == IssueSeverity::Warn));
        assert!(f_le.iter().any(|x| x.key == "perf.voice_rx_loss" && x.severity == IssueSeverity::Bad));
    }

    #[test]
    fn ipc_ping_keeps_a_rolling_window() {
        let mut ping = IpcPing::default();
        assert_eq!((ping.last(), ping.avg(), ping.min(), ping.max()), (None, None, None, None));
        ping.record(40);
        ping.record(80);
        assert_eq!((ping.last(), ping.avg(), ping.min(), ping.max()), (Some(80), Some(60), Some(40), Some(80)));
        for _ in 0..IpcPing::SAMPLES {
            ping.record(100);
        }
        assert_eq!(ping.last(), Some(100));
        assert_eq!(ping.min(), Some(100), "the window keeps only the newest round trips");
        ping.failed();
        assert_eq!(ping.failures, 1);
        assert_eq!(ping_text(412), "412 µs");
        assert_eq!(ping_text(3_200), "3.2 ms");
    }

    #[test]
    fn mic_stream_analysis_summarizes_and_scores_separate_from_playback() {
        let mk = |time_ms: u64,
                  packets: u64,
                  bad_packets: u64,
                  decoded_frames: u64,
                  concealed_frames: u64,
                  underruns: u64,
                  clipped_samples: u64| LinkSample {
            time_ms,
            mic: Some(Box::new(MicSample {
                link: "le".into(),
                codec: "lc3".into(),
                rate: 32_000,
                packets,
                bad_packets,
                decoded_frames,
                concealed_frames,
                rx_overflow: 0,
                late_sdus: Some(if packets > 100 { 5 } else { 0 }),
                jitter_resyncs: Some(if packets > 100 { 1 } else { 0 }),
                decode_errors: Some(0),
                peak_db: Some(-8.5),
                rms_db: Some(-22.0),
                clipped_samples,
                render_queued_ms: Some(40.0),
                render: Some(MicRenderCounters {
                    frames_written: packets * 320,
                    silence_frames: underruns * 320,
                    underruns,
                    overflow: 0,
                    drift_dropped: 10,
                    drift_duplicated: 2,
                }),
            })),
            ..Default::default()
        };

        let samples = vec![mk(10_000, 100, 0, 100, 0, 0, 0), mk(11_000, 200, 8, 185, 15, 2, 12)];
        let loss = mic_loss_stats(&samples, None).unwrap();
        assert!(!loss.since_reset);
        assert_eq!((loss.packets, loss.bad_packets, loss.decoded_frames, loss.concealed_frames), (100, 8, 85, 15));
        assert_eq!((loss.late_sdus, loss.jitter_resyncs, loss.underruns), (Some(5), Some(1), Some(2)));

        let summary = mic_performance_summary(&samples).unwrap();
        assert_eq!(summary.codec, "lc3");
        assert!(summary.air_loss_pct.unwrap() > 7.0);
        assert!(summary.plc_pct.unwrap() > 14.0);
        assert_eq!(summary.clipped_samples, 12);
        assert_eq!(summary.render_queued_ms_p95, Some(40.0));

        let findings = analyze_mic_performance(&samples);
        assert!(findings.iter().any(|f| f.key == "mic.perf.air_loss" && f.severity == IssueSeverity::Bad));
        assert!(findings.iter().any(|f| f.key == "mic.perf.plc_high" && f.severity == IssueSeverity::Bad));
        assert!(findings.iter().any(|f| f.key == "mic.perf.jitter_late" && f.severity == IssueSeverity::Warn));
        assert!(findings.iter().any(|f| f.key == "mic.perf.render_underruns" && f.severity == IssueSeverity::Warn));
        assert!(findings.iter().any(|f| f.key == "mic.perf.clipping" && f.severity == IssueSeverity::Warn));

        // Reset baseline zeroes counters from this point on
        let reset = take_mic_baseline(samples.last()).unwrap();
        let after = vec![samples[0].clone(), samples[1].clone(), mk(12_000, 250, 8, 235, 15, 2, 0)];
        let loss_reset = mic_loss_stats(&after, Some(&reset)).unwrap();
        assert!(loss_reset.since_reset);
        assert_eq!((loss_reset.packets, loss_reset.bad_packets, loss_reset.underruns), (50, 0, Some(0)));
    }
}
