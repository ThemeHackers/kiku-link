//! Telemetry health assessment: classifies each minute of streaming as
//! Healthy / Degraded / At Risk, and detects two specific problem classes
//! the user asked about:
//!
//! - **Audio Pipeline Discontinuity**: gaps in Windows' captured audio that
//!   starve the encoder (capture_discontinuities, capture_gaps,
//!   capture_dropped_frames, capture_lost_ms).
//! - **Coexistence**: Wi-Fi / Bluetooth radio contention from neighbouring
//!   2.4 GHz devices (airtime, queue backlog, failed contacts, Wi-Fi channel
//!   heat, Wireless Guard audit).
//!
//! Every figure comes from `LinkSample` / `LinkWindowStats` the core already
//! sends over IPC, so nothing new is measured here: we only interpret what
//! exists.

use std::time::Duration;

use crate::ai::link_window_stats;
use ipc::LinkSample;

/// Overall health of one minute of streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TelemetryHealth {
    /// No findings above the warn threshold. Audio is flowing cleanly.
    #[default]
    Healthy,
    /// One or more warn-level findings. Audio still plays but quality may
    /// suffer if the cause persists.
    Degraded,
    /// One or more critical-level findings. Drops are likely soon.
    AtRisk,
}

/// One specific finding: what is wrong, how bad, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryFinding {
    /// Human-readable key (also used for translation lookup).
    pub key: &'static str,
    /// Human-readable cause key.
    pub cause_key: &'static str,
    /// Severity: `Bad` or `Warn`.
    pub severity: IssueSeverity,
    /// The measured value, formatted for display.
    pub value: String,
    /// Translation key for the concrete fix shown in the UI.
    pub fix_key: &'static str,
    /// Concrete English fix sent to the AI prompt.
    pub fix: &'static str,
}

/// Severity of a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSeverity {
    Bad,
    Warn,
}

/// Complete assessment of one telemetry window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryAssessment {
    /// Overall health for this window.
    pub health: TelemetryHealth,
    /// All findings, `Bad` first then `Warn`.
    pub findings: Vec<TelemetryFinding>,
    /// One-line summary for the UI status bar.
    pub summary: String,
    /// Whether pipeline discontinuity was detected (capture gaps /
    /// discontinuities from Windows Audio Stack).
    pub pipeline_discontinuous: bool,
    /// Whether coexistence interference was detected (Wi-Fi / radio
    /// contention).
    pub coexistence_issue: bool,
}

/// Thresholds for classifying capture discontinuities as a problem.
const DISCONTINUITY_WARN: u64 = 2;
const DISCONTINUITY_BAD: u64 = 10;

/// Thresholds for capture lost ms (audio Windows never delivered).
const CAPTURE_LOST_WARN_MS: f64 = 50.0;
const CAPTURE_LOST_BAD_MS: f64 = 200.0;

/// Thresholds for encoder dropped frames (encoder fell behind capture).
const ENCODER_DROPPED_WARN: u64 = 5;
const ENCODER_DROPPED_BAD: u64 = 50;

/// Thresholds for queue wait p95 (ms): how long audio waits before the radio.
const QUEUE_P95_WARN_MS: f64 = 100.0;
const QUEUE_P95_BAD_MS: f64 = 200.0;

/// Thresholds for airtime p95 (%): radio busy fraction.
const AIRTIME_P95_WARN: f64 = 70.0;
const AIRTIME_P95_BAD: f64 = 85.0;

/// Thresholds for encoder load peak (%): CPU spent encoding.
const ENCODER_LOAD_WARN: f64 = 50.0;
const ENCODER_LOAD_BAD: f64 = 80.0;

/// Thresholds for loss (%): packets dropped on the air.
const LOSS_WARN: f64 = 0.5;
const LOSS_BAD: f64 = 2.0;

/// Assess one telemetry window: health, findings, pipeline discontinuity,
/// coexistence.
pub fn assess(samples: &[LinkSample], fallback_rate: Option<u32>) -> TelemetryAssessment {
    let stats = match link_window_stats(samples, fallback_rate) {
        Some(s) => s,
        None => return default_assessment(),
    };

    let mut findings: Vec<TelemetryFinding> = Vec::new();
    let mut pipeline_discontinuous = false;
    let mut coexistence_issue = false;

    // --- Audio Pipeline Discontinuity (capture side from Windows) ---
    if let Some(gaps) = stats.capture_gaps
        && gaps >= DISCONTINUITY_WARN
    {
        pipeline_discontinuous = true;
        let sev = if gaps >= DISCONTINUITY_BAD { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.pipeline_discontinuous",
            cause_key: "telemetry.cause.capture_gaps",
            severity: sev,
            value: gaps.to_string(),
            fix_key: "telemetry.fix.capture_gaps",
            fix: "Close competing audio apps or check the capture source in Audio Devices; Windows is dropping captured frames.",
        });
    }
    if let Some(lost_ms) = stats.capture_lost_ms
        && lost_ms >= CAPTURE_LOST_WARN_MS
    {
        pipeline_discontinuous = true;
        let sev = if lost_ms >= CAPTURE_LOST_BAD_MS { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.capture_lost_audio",
            cause_key: "telemetry.cause.capture_lost",
            severity: sev,
            value: format!("{:.1} ms", lost_ms),
            fix_key: "telemetry.fix.capture_lost",
            fix: "Switch to a non-exclusive capture source in Audio Devices or turn off Windows audio enhancements.",
        });
    }
    if let Some(dropped) = stats.capture_dropped_frames
        && dropped >= ENCODER_DROPPED_WARN
    {
        let sev = if dropped >= ENCODER_DROPPED_BAD { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.encoder_dropped_frames",
            cause_key: "telemetry.cause.encoder_starved",
            severity: sev,
            value: dropped.to_string(),
            fix_key: "telemetry.fix.encoder_starved",
            fix: "Lower codec quality or bitrate in Codecs, or close heavy background workloads so the encoder can keep up.",
        });
    }

    // --- Coexistence (2.4 GHz radio contention) ---
    if let Some(p95) = stats.airtime_p95_pct
        && p95 >= AIRTIME_P95_WARN
    {
        coexistence_issue = true;
        let sev = if p95 >= AIRTIME_P95_BAD { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.coexistence_airtime",
            cause_key: "telemetry.cause.radio_congestion",
            severity: sev,
            value: format!("{:.0}%", p95),
            fix_key: "telemetry.fix.radio_congestion",
            fix: "Move the Bluetooth adapter away from Wi-Fi routers and USB 3.x ports, or run Wireless Guard and adjust AFH in Diagnostics > Radio.",
        });
    }
    if let Some(p95) = stats.queue_p95_ms
        && p95 >= QUEUE_P95_WARN_MS
    {
        coexistence_issue = true;
        let sev = if p95 >= QUEUE_P95_BAD_MS { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.coexistence_queue_backlog",
            cause_key: "telemetry.cause.queue_backlog",
            severity: sev,
            value: format!("{:.0} ms", p95),
            fix_key: "telemetry.fix.queue_backlog",
            fix: "Lower codec bitrate, turn on Adaptive Bitrate (ABR) in Codecs, or move away from 2.4 GHz interference.",
        });
    }
    if let Some(peak) = stats.encoder_load_peak_pct
        && peak >= ENCODER_LOAD_WARN
    {
        let sev = if peak >= ENCODER_LOAD_BAD { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.coexistence_encoder_load",
            cause_key: "telemetry.cause.encoder_busy",
            severity: sev,
            value: format!("{:.0}%", peak),
            fix_key: "telemetry.fix.encoder_busy",
            fix: "Lower codec quality in Codecs or switch to a lighter codec (such as SBC or Opus).",
        });
    }
    if let Some(loss) = stats.loss_pct
        && loss >= LOSS_WARN
    {
        coexistence_issue = true;
        let sev = if loss >= LOSS_BAD { IssueSeverity::Bad } else { IssueSeverity::Warn };
        findings.push(TelemetryFinding {
            key: "telemetry.coexistence_packet_loss",
            cause_key: "telemetry.cause.air_loss",
            severity: sev,
            value: format!("{:.1}%", loss),
            fix_key: "telemetry.fix.air_loss",
            fix: "Move closer to the headphones, reduce 2.4 GHz interference, or check AFH in Diagnostics > Radio.",
        });
    }

    // --- Overall health ---
    let has_bad = findings.iter().any(|f| f.severity == IssueSeverity::Bad);
    let health = if has_bad {
        TelemetryHealth::AtRisk
    } else if !findings.is_empty() {
        TelemetryHealth::Degraded
    } else {
        TelemetryHealth::Healthy
    };

    // Sort: Bad first, then Warn, keeping insertion order within each.
    findings.sort_by(|a, b| {
        let sa = if a.severity == IssueSeverity::Bad { 0 } else { 1 };
        let sb = if b.severity == IssueSeverity::Bad { 0 } else { 1 };
        sa.cmp(&sb)
    });

    let summary = match health {
        TelemetryHealth::Healthy => crate::i18n::t("telemetry.summary.healthy"),
        TelemetryHealth::Degraded => {
            crate::i18n::tf("telemetry.summary.degraded", &[crate::i18n::Arg::from(findings.len())])
        }
        TelemetryHealth::AtRisk => {
            crate::i18n::tf("telemetry.summary.at_risk", &[crate::i18n::Arg::from(findings.len())])
        }
    };

    TelemetryAssessment { health, findings, summary, pipeline_discontinuous, coexistence_issue }
}

fn default_assessment() -> TelemetryAssessment {
    TelemetryAssessment {
        health: TelemetryHealth::Healthy,
        findings: Vec::new(),
        summary: crate::i18n::t("telemetry.summary.none"),
        pipeline_discontinuous: false,
        coexistence_issue: false,
    }
}

/// How long one minute of streaming is, used by the UI to bucket assessments.
pub const ASSESSMENT_WINDOW: Duration = Duration::from_secs(60);

impl TelemetryHealth {
    /// Colour-style label for the UI.
    pub fn label(self) -> &'static str {
        match self {
            TelemetryHealth::Healthy => "healthy",
            TelemetryHealth::Degraded => "degraded",
            TelemetryHealth::AtRisk => "at_risk",
        }
    }

    /// Translation key for the status badge shown in the UI.
    pub fn badge_key(self) -> &'static str {
        match self {
            TelemetryHealth::Healthy => "telemetry.health.healthy",
            TelemetryHealth::Degraded => "telemetry.health.degraded",
            TelemetryHealth::AtRisk => "telemetry.health.at_risk",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counters_with(gaps: u64, lost: u64, dropped: u64) -> ipc::LinkCounters {
        ipc::LinkCounters {
            total: ipc::LinkTotals {
                packets: 1000,
                bytes: 0,
                dropped,
                capture_frames: 1000,
                capture_dropped: dropped,
                capture_discontinuities: gaps,
                capture_lost: lost,
            },
            stream_start: ipc::LinkTotals::default(),
            stream_starts: 1,
        }
    }

    fn sample_with_capture_gaps(gaps: u64, lost: u64, dropped: u64, time_ms: u64) -> LinkSample {
        LinkSample {
            time_ms,
            capture_discontinuities: Some(gaps),
            capture_lost: Some(lost),
            capture_dropped: dropped,
            counters: Some(counters_with(gaps, lost, dropped)),
            source_rate: Some(48_000),
            ..Default::default()
        }
    }

    fn sample_with_coexistence(
        airtime_pct: f64,
        queue_ms_val: u32,
        encoder_load_pct: f64,
        loss_pct: f64,
        time_ms: u64,
    ) -> LinkSample {
        LinkSample {
            time_ms,
            airtime: airtime_pct / 100.0,
            queue_ms: Some(queue_ms_val),
            encode: Some(Box::new(ipc::EncodeLoad { load: encoder_load_pct / 100.0, avg_us: 0.0, max_us: 0.0 })),
            dropped: (loss_pct * 10.0) as u64,
            counters: Some(ipc::LinkCounters {
                total: ipc::LinkTotals {
                    packets: 1000,
                    bytes: 0,
                    dropped: (loss_pct * 10.0) as u64,
                    capture_frames: 1000,
                    capture_dropped: 0,
                    capture_discontinuities: 0,
                    capture_lost: 0,
                },
                stream_start: ipc::LinkTotals::default(),
                stream_starts: 1,
            }),
            source_rate: Some(48_000),
            ..Default::default()
        }
    }

    #[test]
    fn healthy_stream_has_no_findings() {
        let s1 = sample_with_coexistence(0.3, 20, 20.0, 0.0, 10_000);
        let s2 = sample_with_coexistence(0.3, 20, 20.0, 0.0, 60_000);
        let a = assess(&[s1, s2], None);
        assert_eq!(a.health, TelemetryHealth::Healthy);
        assert!(a.findings.is_empty());
        assert!(!a.pipeline_discontinuous);
        assert!(!a.coexistence_issue);
    }

    #[test]
    fn capture_gaps_are_pipeline_discontinuity() {
        let s1 = sample_with_capture_gaps(0, 0, 0, 10_000);
        let s2 = sample_with_capture_gaps(5, 0, 0, 60_000);
        let a = assess(&[s1, s2], None);
        assert!(a.pipeline_discontinuous);
        assert!(a.findings.iter().any(|f| f.key == "telemetry.pipeline_discontinuous"));
        assert!(matches!(a.health, TelemetryHealth::Degraded | TelemetryHealth::AtRisk));
    }

    #[test]
    fn high_airtime_is_coexistence() {
        let s1 = sample_with_coexistence(0.3, 20, 20.0, 0.0, 10_000);
        let s2 = sample_with_coexistence(80.0, 50, 40.0, 0.1, 60_000);
        let a = assess(&[s1, s2], None);
        assert!(a.coexistence_issue);
        assert!(a.findings.iter().any(|f| f.key == "telemetry.coexistence_airtime"));
    }

    #[test]
    fn bad_findings_make_at_risk() {
        let s1 = sample_with_capture_gaps(0, 0, 0, 10_000);
        let s2 = sample_with_capture_gaps(20, 5000, 100, 60_000);
        let a = assess(&[s1, s2], None);
        assert_eq!(a.health, TelemetryHealth::AtRisk);
        assert!(a.pipeline_discontinuous);
    }

    #[test]
    fn no_samples_means_healthy_default() {
        let a = assess(&[], None);
        assert_eq!(a.health, TelemetryHealth::Healthy);
        assert_eq!(a.summary, "No telemetry yet");
    }

    #[test]
    fn health_badge_keys_and_finding_fix_keys_translate() {
        for h in [TelemetryHealth::Healthy, TelemetryHealth::Degraded, TelemetryHealth::AtRisk] {
            let key = h.badge_key();
            assert_ne!(crate::i18n::t(key), key, "missing translation for {key}");
        }
        let s1 = sample_with_capture_gaps(0, 0, 0, 10_000);
        let s2 = LinkSample {
            time_ms: 60_000,
            airtime: 0.90,
            queue_ms: Some(250),
            encode: Some(Box::new(ipc::EncodeLoad { load: 0.90, avg_us: 0.0, max_us: 0.0 })),
            dropped: 40,
            capture_discontinuities: Some(20),
            capture_lost: Some(15_000),
            capture_dropped: 100,
            counters: Some(ipc::LinkCounters {
                total: ipc::LinkTotals {
                    packets: 1000,
                    bytes: 0,
                    dropped: 40,
                    capture_frames: 1000,
                    capture_dropped: 100,
                    capture_discontinuities: 20,
                    capture_lost: 15_000,
                },
                stream_start: ipc::LinkTotals::default(),
                stream_starts: 1,
            }),
            source_rate: Some(48_000),
            ..Default::default()
        };
        let a = assess(&[s1, s2], None);
        assert_eq!(a.findings.len(), 7);
        for f in &a.findings {
            assert_ne!(crate::i18n::t(f.key), f.key, "missing translation for {}", f.key);
            assert_ne!(crate::i18n::t(f.cause_key), f.cause_key, "missing translation for {}", f.cause_key);
            assert_ne!(crate::i18n::t(f.fix_key), f.fix_key, "missing translation for {}", f.fix_key);
        }
    }
}
