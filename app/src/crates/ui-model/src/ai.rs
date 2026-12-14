//! Pure prompt builders and response parsers for local LM Studio AI assistance:
//! - Diagnostics root-cause analysis (Performance, Wireless Guard / AFH, Radar /
//!   Room Heat Map, Connection Flow, and recent warning/error logs)
//! - Developer Measurements audio quality interpretation
//! - Natural-language Parametric EQ generation (Equalizer APO filter extraction)

use std::fmt::Write as _;

use ipc::{
    ActiveAdapter, EqPoint, FlowView, InterferenceRisk, LinkSample, LogLevel, LogLine, Msg, StreamState, StreamStatus,
    WifiAccessPoint, WirelessAudit, WirelessReceiverKind,
};

use crate::eq::{
    EqImportError, FREQ_MAX, FREQ_MIN, GAIN_LIMIT, GRAPH_RATE, MAX_POINTS, Q_MAX, Q_MIN, eq_apo_text, eq_response_db,
    held_point, max_boost_db, parse_eq_apo_text,
};
use crate::format::{know_name, mask_identifiers};
use crate::heatmap::{RadarTracker, RoomHeatMap};
use crate::i18n::english_text;
use crate::radio::analyze_collisions;
use crate::telemetry::MicTelemetryAssessment;
use crate::view::diagnostics::{
    MicPerformanceSummary, analyze_mic_performance, analyze_performance, mic_performance_summary, performance_breakdown,
};
use crate::view::measure_summary::{Edge, SummaryAcc, edge_text, hz_short};

/// Default LM Studio local server URL
pub const DEFAULT_LM_STUDIO_URL: &str = "http://127.0.0.1:1234";

/// System + user prompt pair ready to send to LM Studio `/v1/chat/completions`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptPair {
    pub system: String,
    pub user: String,
}

/// Live snapshot of Diagnostics telemetry fed into [`build_diagnostics_prompt`]
pub struct DiagAiContext<'a> {
    /// Active Diagnostics tab name (e.g. `"stream"`, `"radio"`, `"heatmap"`, `"flow"`, `"log"`)
    pub active_tab: &'a str,
    pub stream: &'a StreamStatus,
    pub adapter: Option<&'a ActiveAdapter>,
    pub afh_policy: &'a str,
    pub link_samples: &'a [LinkSample],
    pub fallback_rate: Option<u32>,
    pub wifi_aps: Option<&'a [WifiAccessPoint]>,
    pub wireless_audit: Option<&'a WirelessAudit>,
    pub radar: &'a RadarTracker,
    pub room_map: &'a RoomHeatMap,
    pub flow: Option<&'a FlowView>,
    pub logs: &'a [LogLine],
    /// When true, redact MAC addresses, user paths, SIDs and quoted device names
    pub mask: bool,
}

/// Parsed EQ bands and brief explanation extracted from an AI EQ reply
#[derive(Debug, Clone, PartialEq)]
pub struct AiEqResult {
    pub bands: Vec<EqPoint>,
    pub notes: String,
}

/// What the last Developer → Measurements run said about the headphones: the
/// band the recorder heard and its ripple, the level and balance, and how the
/// output's channels line up. Fed to [`build_eq_prompt`] so the curve follows
/// the measured response instead of a guess about the model's sound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeasureFacts {
    /// Analyses behind the averages
    pub takes: u32,
    /// How long they were collected (seconds)
    pub seconds: f64,
    /// The stream that was measured, e.g. "LDAC 96000 Hz 2 ch 990 kbps"
    pub setup: Option<String>,
    /// Where the codec's out passband ends (Hz)
    pub codec_high_hz: Option<f64>,
    /// How far under the middle the band may fall (the summary's edge)
    pub edge_db: u32,
    pub band_low: Option<Edge>,
    pub band_high: Option<Edge>,
    /// Ripple inside the band (`+`, `-` dB)
    pub ripple: Option<(f32, f32)>,
    pub gain_db: Option<f64>,
    pub balance_db: Option<f64>,
    pub correlation: Option<f64>,
    pub lag_ms: Option<f64>,
}

impl MeasureFacts {
    /// The figures the Measurements summary has, as the equalizer reads them.
    pub fn from_summary(acc: &SummaryAcc, edge_db: u32) -> MeasureFacts {
        let response = acc.response(edge_db);
        MeasureFacts {
            takes: acc.takes,
            edge_db,
            band_low: response.map(|r| r.low),
            band_high: response.map(|r| r.high),
            ripple: response.map(|r| (r.plus_db, r.minus_db)),
            gain_db: acc.gain_db.mean(),
            balance_db: acc.balance_db.mean(),
            correlation: acc.out_correlation.mean(),
            lag_ms: acc.out_lag_ms.mean(),
            ..Default::default()
        }
    }

    /// "45 Hz - 18.5 kHz": the band the recorder heard
    pub fn band_text(&self) -> Option<String> {
        Some(format!("{} - {}", edge_text(self.band_low?, true), edge_text(self.band_high?, false)))
    }

    /// Where boosting stops being reproduced: the measured band's top, else
    /// the codec's own passband
    pub fn boost_edge_hz(&self) -> Option<f64> {
        self.band_high.map(|e| f64::from(e.hz())).or(self.codec_high_hz)
    }

    /// Whether there is any figure to reason about
    pub fn is_useful(&self) -> bool {
        self.takes > 0 && (self.band_text().is_some() || self.ripple.is_some() || self.balance_db.is_some())
    }

    /// English lines for the prompt
    fn prompt_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "{} analyses over {:.0} s{}",
            self.takes,
            self.seconds,
            self.setup.as_ref().map_or_else(String::new, |s| format!(" of a {s} stream"))
        )];
        if let Some(band) = self.band_text() {
            lines.push(format!("band within -{} dB of the middle (1/3-octave smoothed): {band}", self.edge_db));
        }
        if let Some((plus, minus)) = self.ripple {
            lines.push(format!("ripple inside that band: {plus:+.1} / {minus:+.1} dB"));
        }
        if let Some(g) = self.gain_db {
            lines.push(format!("output against input: {g:+.1} dB"));
        }
        if let Some(b) = self.balance_db {
            lines.push(format!("left/right balance (L - R): {b:+.1} dB"));
        }
        if let Some(c) = self.correlation {
            lines.push(format!("output channels' correlation: {c:+.2}"));
        }
        if let Some(l) = self.lag_ms {
            lines.push(format!("right after left: {l:+.3} ms"));
        }
        if let Some(hz) = self.codec_high_hz {
            lines.push(format!("the codec's passband ends at {}", hz_short(hz as f32)));
        }
        lines
    }
}

/// Above this boost a curve is worth warning about: KikuLink's automatic
/// preamp lowers everything else by the largest boost, so more costs level.
pub const AI_EQ_BOOST_WARN_DB: f64 = 6.0;

/// What [`check_ai_eq`] made of a reply's curve, before it is applied.
#[derive(Debug, Clone, PartialEq)]
pub struct EqCheck {
    /// The points as KikuLink will play them: in range, at most [`MAX_POINTS`]
    pub bands: Vec<EqPoint>,
    /// The curve's largest boost (dB), as the preamp takes it
    pub max_boost_db: f64,
    /// Warnings as a translation key and its value, like `view::diagnostics::Finding`
    pub warnings: Vec<(&'static str, String)>,
}

/// Whether KikuLink holds this point to a different value than the reply gave
fn out_of_range(b: &EqPoint) -> bool {
    !(FREQ_MIN..=FREQ_MAX).contains(&f64::from(b.frequency))
        || !(-GAIN_LIMIT..=GAIN_LIMIT).contains(&f64::from(b.gain))
        || !(Q_MIN..=Q_MAX).contains(&f64::from(b.q))
}

/// Reads an AI curve with the equations the core and the editor use: every
/// point is held to KikuLink's ranges ([`held_point`]), the curve's peak boost
/// is [`max_boost_db`], and the response above the measured band comes from
/// [`eq_response_db`]. The curve is never applied as the model wrote it.
pub fn check_ai_eq(bands: &[EqPoint], facts: Option<&MeasureFacts>) -> EqCheck {
    let mut warnings: Vec<(&'static str, String)> = Vec::new();
    let mut adjusted = bands.iter().filter(|b| out_of_range(b)).count();
    let mut kept: Vec<EqPoint> = bands.iter().map(held_point).collect();
    if kept.len() > MAX_POINTS {
        adjusted += kept.len() - MAX_POINTS;
        kept.truncate(MAX_POINTS);
    }
    if adjusted > 0 {
        warnings.push(("eq.ai_clamped", adjusted.to_string()));
    }
    let max_boost = if kept.is_empty() { 0.0 } else { max_boost_db(&kept, GRAPH_RATE) };
    if max_boost > AI_EQ_BOOST_WARN_DB {
        warnings.push(("eq.ai_warn_boost", format!("{max_boost:.1}")));
    }
    // A boost past what the headphones reproduce is wasted and costs headroom:
    // the response there is the curve's own, read as the core reads it
    if let Some(edge) = facts.and_then(|f| f.boost_edge_hz()).filter(|e| *e < FREQ_MAX) {
        let start = edge.max(FREQ_MIN);
        let mut worst = 0.0f64;
        if !kept.is_empty() {
            for i in 0..8 {
                let f = start + (FREQ_MAX - start) * f64::from(i) / 7.0;
                worst = worst.max(eq_response_db(&kept, f, GRAPH_RATE));
            }
        }
        if worst > 1.0 {
            warnings.push(("eq.ai_warn_band", hz_short(edge as f32)));
        }
    }
    EqCheck { bands: kept, max_boost_db: max_boost, warnings }
}

/// Quantitative summary of the link samples in the 60-second window before now.
///
/// Every figure here comes from a `LinkSample` field the core already sends, so
/// the model reasons over measured distributions (percentiles, peaks, deltas)
/// instead of a single instantaneous snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LinkWindowStats {
    /// Span of the window in seconds (capped by how long the app has run)
    pub window_s: f64,
    /// Samples in the window
    pub samples: usize,
    pub rssi_avg: Option<f64>,
    pub rssi_min: Option<f64>,
    pub rssi_max: Option<f64>,
    /// Second half average minus first half average, dB: negative is weakening
    pub rssi_trend_db: Option<f64>,
    pub link_quality_avg: Option<f64>,
    pub failed_contacts_stream: Option<u64>,
    pub airtime_p50_pct: Option<f64>,
    pub airtime_p95_pct: Option<f64>,
    pub airtime_max_pct: Option<f64>,
    pub queue_p95_ms: Option<f64>,
    pub queue_max_ms: Option<f64>,
    pub queue_depth_max: Option<u32>,
    pub queue_capacity: Option<u32>,
    pub controller_backlog_max: Option<u32>,
    pub bandwidth_share_p95_pct: Option<f64>,
    pub packets_per_second_avg: Option<f64>,
    pub packet_bytes_avg: Option<f64>,
    pub encoder_load_avg_pct: Option<f64>,
    pub encoder_load_peak_pct: Option<f64>,
    pub encoder_avg_us: Option<f64>,
    pub encoder_max_us: Option<f64>,
    /// The playout delay the device reported (AVDTP Delay Reporting)
    pub sink_delay_ms: Option<f64>,
    pub sent_packets: Option<u64>,
    pub dropped_packets: Option<u64>,
    pub loss_pct: Option<f64>,
    pub capture_dropped_frames: Option<u64>,
    pub capture_gaps: Option<u64>,
    pub capture_lost_ms: Option<f64>,
    pub role_changes: Option<u32>,
    pub sniff_entries: Option<u32>,
    pub iso_underruns: Option<u64>,
    pub iso_dropped: Option<u64>,
    pub iso_silence_sets: Option<u64>,
    pub voice_packets: Option<u64>,
    pub voice_bad_pct: Option<f64>,
    pub voice_concealed_pct: Option<f64>,
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn sorted(values: Vec<f64>) -> Vec<f64> {
    let mut values: Vec<f64> = values.into_iter().filter(|v| v.is_finite()).collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values
}

/// Nearest-rank percentile, `p` in `0.0..=1.0`.
fn percentile(values: &[f64], p: f64) -> Option<f64> {
    let sorted = sorted(values.to_vec());
    if sorted.is_empty() {
        return None;
    }
    let rank = (sorted.len() as f64 * p).ceil().max(1.0) as usize;
    sorted.get(rank.min(sorted.len()) - 1).copied()
}

/// Derives [`LinkWindowStats`] from the last 60 seconds of link samples.
pub fn link_window_stats(samples: &[LinkSample], fallback_rate: Option<u32>) -> Option<LinkWindowStats> {
    let now = samples.last()?;
    let start = now.time_ms.saturating_sub(60_000);
    let first = samples.partition_point(|s| s.time_ms < start);
    let before = &samples[first];
    let window = &samples[first..];

    let mut st = LinkWindowStats {
        window_s: now.time_ms.saturating_sub(before.time_ms) as f64 / 1000.0,
        samples: window.len(),
        ..Default::default()
    };

    // RSSI, link quality and the trend across the window
    let rssi: Vec<f64> = window.iter().filter_map(|s| s.rssi.map(f64::from)).collect();
    st.rssi_avg = mean(&rssi);
    st.rssi_min = rssi.iter().copied().reduce(f64::min);
    st.rssi_max = rssi.iter().copied().reduce(f64::max);
    if rssi.len() >= 4 {
        let mid = rssi.len() / 2;
        if let (Some(a), Some(b)) = (mean(&rssi[..mid]), mean(&rssi[mid..])) {
            st.rssi_trend_db = Some(b - a);
        }
    }
    let lq: Vec<f64> =
        window.iter().filter_map(|s| s.link_details.as_deref().and_then(|d| d.link_quality).map(f64::from)).collect();
    st.link_quality_avg = mean(&lq);
    st.failed_contacts_stream = now.link_details.as_deref().and_then(|d| d.failed_contacts_stream);

    // Radio: air time percentiles
    let air: Vec<f64> = window.iter().map(|s| s.airtime * 100.0).filter(|v| v.is_finite()).collect();
    st.airtime_p50_pct = percentile(&air, 0.50);
    st.airtime_p95_pct = percentile(&air, 0.95);
    st.airtime_max_pct = air.iter().copied().reduce(f64::max);

    // Send queue and the controller's own backlog
    let waits: Vec<f64> = window.iter().filter_map(|s| s.queue_ms.map(f64::from)).collect();
    st.queue_p95_ms = percentile(&waits, 0.95);
    st.queue_max_ms = waits.iter().copied().reduce(f64::max);
    st.queue_depth_max = window.iter().map(|s| s.queue_depth).max();
    st.queue_capacity = now.queue_capacity;
    st.controller_backlog_max = window.iter().filter_map(|s| s.controller_backlog).max();

    // Throughput
    let share: Vec<f64> = window.iter().filter_map(|s| s.bandwidth_share.map(|v| v * 100.0)).collect();
    st.bandwidth_share_p95_pct = percentile(&share, 0.95);
    let pps: Vec<f64> = window.iter().map(|s| s.packets_per_second).filter(|v| *v > 0.0 && v.is_finite()).collect();
    st.packets_per_second_avg = mean(&pps);
    let sizes: Vec<f64> = window.iter().filter_map(|s| s.avg_packet_bytes).filter(|v| v.is_finite()).collect();
    st.packet_bytes_avg = mean(&sizes);

    // Encoder load
    let loads: Vec<f64> =
        window.iter().filter_map(|s| s.encode.as_deref().map(|e| e.load * 100.0)).filter(|v| v.is_finite()).collect();
    st.encoder_load_avg_pct = mean(&loads);
    st.encoder_load_peak_pct = loads.iter().copied().reduce(f64::max);
    let avg_us: Vec<f64> = window.iter().filter_map(|s| s.encode.as_deref().map(|e| e.avg_us)).collect();
    st.encoder_avg_us = mean(&avg_us);
    let max_us: Vec<f64> = window.iter().filter_map(|s| s.encode.as_deref().map(|e| e.max_us)).collect();
    st.encoder_max_us = max_us.iter().copied().reduce(f64::max);

    st.sink_delay_ms = now.sink_delay_ms;

    // Cumulative counters over the window
    if let (Some(now_c), Some(before_c)) = (now.counters.as_ref(), before.counters.as_ref()) {
        let sent = now_c.total.packets.saturating_sub(before_c.total.packets);
        let dropped = now_c.total.dropped.saturating_sub(before_c.total.dropped);
        st.sent_packets = Some(sent);
        st.dropped_packets = Some(dropped);
        let total = sent + dropped;
        st.loss_pct = (total > 0).then(|| dropped as f64 * 100.0 / total as f64);
        st.capture_dropped_frames = Some(now_c.total.capture_dropped.saturating_sub(before_c.total.capture_dropped));
        st.capture_gaps =
            Some(now_c.total.capture_discontinuities.saturating_sub(before_c.total.capture_discontinuities));
        let lost = now_c.total.capture_lost.saturating_sub(before_c.total.capture_lost);
        let rate = now.source_rate.filter(|&r| r > 0).or(fallback_rate.filter(|&r| r > 0));
        st.capture_lost_ms = rate.map(|r| lost as f64 * 1000.0 / f64::from(r));
    }

    if let Some(details) = now.link_details.as_deref() {
        st.role_changes = Some(details.role_changes);
        st.sniff_entries = Some(details.sniff_entries);
    }

    // LE Audio jitter buffer: deltas across the window
    if let (Some(now_iso), Some(first_iso)) = (now.iso.as_ref(), window.iter().find_map(|s| s.iso.as_ref())) {
        st.iso_underruns = Some(now_iso.underruns.saturating_sub(first_iso.underruns));
        st.iso_dropped = Some(now_iso.dropped.saturating_sub(first_iso.dropped));
        st.iso_silence_sets = Some(now_iso.silence.saturating_sub(first_iso.silence));
    }

    // The call link's microphone side
    if let (Some(now_rx), Some(first_rx)) = (now.voice_rx.as_ref(), window.iter().find_map(|s| s.voice_rx.as_ref())) {
        let packets = now_rx.packets.saturating_sub(first_rx.packets);
        let bad = now_rx.bad.saturating_sub(first_rx.bad);
        let concealed = now_rx.concealed.saturating_sub(first_rx.concealed);
        st.voice_packets = Some(packets);
        if packets > 0 {
            st.voice_bad_pct = Some(bad as f64 * 100.0 / packets as f64);
            st.voice_concealed_pct = Some(concealed as f64 * 100.0 / packets as f64);
        }
    }

    Some(st)
}

/// Maps a KikuLink UI language code (`app/lang/*.json`) to an explicit reply
/// language instruction for the local LLM.
pub fn language_instruction(lang: &str) -> &'static str {
    match lang {
        "th" => "Respond in Thai (ภาษาไทย) using clear, practical technical explanations.",
        "ja" => "Respond in Japanese (日本語) using clear, practical technical explanations.",
        "de" => "Respond in German (Deutsch) using clear, practical technical explanations.",
        "fr" => "Respond in French (Français) using clear, practical technical explanations.",
        "es" => "Respond in Spanish (Español) using clear, practical technical explanations.",
        "ko" => "Respond in Korean (한국어) using clear, practical technical explanations.",
        "zh-CN" => "Respond in Simplified Chinese (简体中文) using clear, practical technical explanations.",
        "zh-TW" => "Respond in Traditional Chinese (繁體中文) using clear, practical technical explanations.",
        "uk" => "Respond in Ukrainian (Українська) using clear, practical technical explanations.",
        "ru" => "Respond in Russian (Русский) using clear, practical technical explanations.",
        _ => "Respond in English using clear, practical technical explanations.",
    }
}

fn risk_label(r: InterferenceRisk) -> &'static str {
    match r {
        InterferenceRisk::Low => "low",
        InterferenceRisk::Medium => "medium",
        InterferenceRisk::High => "high",
    }
}

fn receiver_kind_label(k: WirelessReceiverKind) -> &'static str {
    match k {
        WirelessReceiverKind::Dongle24ghz => "2.4 GHz dongle",
        WirelessReceiverKind::BluetoothRadio => "other Bluetooth radio",
        WirelessReceiverKind::Usb3Interference => "USB 3.x interference",
    }
}

fn redact_name(name: &str, mask: bool, fallback: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return fallback.to_owned();
    }
    if mask { format!("\u{201C}{trimmed}\u{201D}") } else { trimmed.to_owned() }
}

fn or_na(v: Option<f64>, unit: &str, decimals: usize) -> String {
    v.map_or_else(|| "n/a".to_owned(), |v| format!("{v:.decimals$}{unit}"))
}

fn or_na_u(v: Option<u64>) -> String {
    v.map_or_else(|| "n/a".to_owned(), |v| v.to_string())
}

/// Severity hint for a link statistic, so the model can weigh numbers instead
/// of guessing thresholds (references are the ones KikuLink's score uses).
fn health_hint(value: Option<f64>, warn: f64, bad: f64, higher_is_worse: bool) -> &'static str {
    let Some(v) = value else { return "" };
    let (warn_hit, bad_hit) = if higher_is_worse { (v >= warn, v >= bad) } else { (v <= warn, v <= bad) };
    if bad_hit {
        " [critical]"
    } else if warn_hit {
        " [elevated]"
    } else {
        ""
    }
}

/// Builds a concise, high-signal Diagnostics prompt combining stream health,
/// performance score, 60-second link statistics, 2.4 GHz Wireless Guard / AFH
/// collision state, Bluetooth proximity radar / room coverage heat map, the
/// connection flow, and recent warning/error logs.
///
/// Every value comes from telemetry the core already sends; sections that
/// were never measured are reported as gaps so the model does not guess.
pub fn build_diagnostics_prompt(ctx: &DiagAiContext<'_>, lang: &str) -> PromptPair {
    let system = format!(
        "You are a senior Bluetooth Classic / LE Audio, 2.4 GHz RF coexistence and Windows audio pipeline engineer \
         performing a root-cause analysis on live KikuLink telemetry.\n\
         {}\n\
         Analysis rules:\n\
         - Ground every claim in a number copied from the telemetry. Never invent a value, a device capability, or an \
         event that is not listed. If a section says \"not measured\", treat it as unknown rather than healthy.\n\
         - Separate measured facts from inference. Rank competing causes and give each a confidence (high / medium / \
         low) plus the evidence that supports it and any that contradicts it.\n\
         - Quantify: name the metric, its value and how far it sits outside a healthy range. Values marked \
         [elevated] / [critical] are already scored by KikuLink; use them as a starting point, then look for the \
         cause that explains several of them at once.\n\
         - Prefer the smallest fix that addresses the shared cause, and say which metric should improve and roughly \
         by how much.\n\
         - Do not restate the telemetry and do not pad. A dense answer of 350-600 words is better than a long one.\n\
         Structure the answer in Markdown with exactly these sections:\n\
         ## Verdict - health in one or two sentences: the single most likely root cause and the confidence.\n\
         ## Evidence - up to 6 bullets, each a quoted number plus what it rules in or out.\n\
         ## Ranked causes - 1 to 3 numbered causes with confidence and supporting / contradicting evidence.\n\
         ## Fix plan - ordered steps, each naming the exact KikuLink control or setting (AFH policy, Wireless Guard, \
         codec / bitrate / ABR, capture source, USB port or extension, room placement, buffer / latency preset) and the \
         metric it should move.\n\
         ## Next check - the measurement or log line that would confirm or reject the top cause.",
        language_instruction(lang)
    );

    let mut report = String::with_capacity(4096);
    let _ = writeln!(report, "Active Diagnostics Tab: {}", ctx.active_tab);
    let _ = writeln!(report, "KikuLink analysis mode: full telemetry (stream, codec, link, radio, room, flow, logs)");

    // 1. Session, codec and source
    let _ = writeln!(report, "\n## Stream, Codec & Source");
    let _ = writeln!(report, "- Stream state: {:?}", ctx.stream.state);
    if let Some(profile) = ctx.stream.profile.as_deref() {
        let _ = writeln!(report, "- Profile: {}", redact_name(profile, ctx.mask, "none"));
    }
    if let Some(info) = ctx.stream.info.as_ref() {
        let bitrate = if info.abr { "adaptive (ABR)".to_owned() } else { format!("{} kbps", info.bitrate_kbps) };
        let bits = if info.bits > 0 { format!(" | {} bit", info.bits) } else { String::new() };
        let _ = writeln!(
            report,
            "- Codec: {} | {} Hz | {} ch{bits} | {} | source {} Hz / {} ch / {} bit",
            info.codec,
            info.sample_rate,
            info.channels,
            bitrate,
            info.source_sample_rate,
            info.source_channels,
            info.source_bits
        );
        if let Some(source) = info.source.as_ref() {
            let name = if source.name.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", redact_name(&source.name, ctx.mask, "unnamed"))
            };
            let waiting = if source.waiting { " (waiting for audio)" } else { "" };
            let _ = writeln!(report, "- Capture source: {}{name}{waiting}", source.kind);
        }
        let mut flags: Vec<&str> = Vec::new();
        if info.abr {
            flags.push("ABR on");
        }
        if info.bitrate_capped {
            flags.push("bitrate capped by device");
        }
        if info.hi_res_set {
            flags.push("Hi-Res enabled");
        }
        if info.low_latency {
            flags.push("low latency configuration");
        }
        if !info.requested_in_use && info.requested_codec.is_some() {
            flags.push("requested codec NOT in use (fallback)");
        }
        if !flags.is_empty() {
            let _ = writeln!(report, "- Codec flags: {}", flags.join(", "));
        }
        if let Some(requested) = info.requested_codec.as_deref().filter(|_| !info.requested_in_use) {
            let _ = writeln!(report, "- Requested codec (device refused): {requested}");
        }
        if let Some(details) = info.details.as_deref() {
            let gearing = details
                .frames_per_packet
                .map_or_else(|| "n/a frames/packet".to_owned(), |f| format!("{f} frame(s)/packet"));
            let frame =
                details.frame_bytes.map_or_else(|| "variable frame length".to_owned(), |b| format!("{b} B/frame"));
            let _ = writeln!(
                report,
                "- Packetisation: MTU {} B | RTP {} | media header {} B | {frame}, {gearing}, {} PCM frames/frame",
                details.mtu,
                if details.rtp { "yes" } else { "no" },
                details.media_header,
                details.frame_samples
            );
            if let Some(sbc) = details.sbc.as_ref() {
                let _ = writeln!(
                    report,
                    "- SBC: {} | {} blocks | {} subbands | {} allocation | bitpool {}",
                    sbc.channel_mode, sbc.blocks, sbc.subbands, sbc.allocation, sbc.bitpool
                );
            }
            if let Some(adaptive) = details.aptx_adaptive {
                let _ = writeln!(
                    report,
                    "- aptX Adaptive: {} | {}",
                    if adaptive.r2 { "R2" } else { "R1" },
                    if adaptive.source_timed { "source-timed" } else { "host-timed" }
                );
            }
        }
        if let Some(le) = info.le.as_ref() {
            let _ = writeln!(
                report,
                "- LE Audio: {} | frame {} us | {} octets/frame | {} CIS | {} device(s) | presentation delay {:.1} ms",
                le.summary,
                le.frame_us,
                le.octets,
                le.cis,
                le.devices,
                f64::from(le.presentation_delay_us) / 1000.0
            );
        }
    }
    if let Some(voice) = ctx.stream.voice.as_ref() {
        let _ = writeln!(
            report,
            "- Voice uplink: {} {} at {} Hz (playback is call quality while this runs)",
            voice.link, voice.codec, voice.rate
        );
    }
    if let Some(slow) = ctx.stream.slow_link {
        let _ = writeln!(report, "- Link slowed after microphone use: codec lowered to {slow} kbps");
    }
    if let Some(stop) = ctx.stream.codec_stop.as_ref() {
        let _ = writeln!(report, "- Codec error: {} ({:?})", stop.codec, stop.kind);
    }
    if let Some(broadcast) = ctx.stream.broadcast.as_deref() {
        let _ = writeln!(report, "- Auracast broadcast: {}", redact_name(broadcast, ctx.mask, "unnamed"));
    }
    if let Some(volume) = ctx.stream.volume {
        let _ = writeln!(report, "- Headphone volume: {volume}/127");
    }
    if let Some(battery) = ctx.stream.battery {
        let _ = writeln!(report, "- Headphone battery: {battery}%");
    }
    if let Some(buds) = ctx.stream.buds.as_ref() {
        let bud = |b: Option<ipc::BudBattery>| {
            b.map_or_else(
                || "n/a".to_owned(),
                |b| format!("{}%{}", b.percent, if b.charging { " (charging)" } else { "" }),
            )
        };
        let _ = writeln!(
            report,
            "- Buds: L {} | R {} | case {} | mode {:?} | in ear: {}",
            bud(buds.left),
            bud(buds.right),
            bud(buds.case),
            buds.noise,
            buds.ear.len()
        );
    }
    if let Some(adapter) = ctx.adapter {
        know_name(&adapter.display_name);
        let chip = adapter.chip.as_deref().unwrap_or("unknown chip");
        let bt = adapter.bt_version.as_deref().unwrap_or("?");
        let _ = writeln!(
            report,
            "- USB adapter: {} (vendor {}, chip {}, BT {}, VID:PID {:04X}:{:04X})",
            adapter.display_name, adapter.vendor, chip, bt, adapter.vid, adapter.pid
        );
    }
    let _ = writeln!(report, "- AFH policy setting: {}", ctx.afh_policy);

    // 2. Live Performance Score & findings
    let _ = writeln!(report, "\n## KikuLink Performance Score");
    if ctx.stream.state == StreamState::Streaming && !ctx.link_samples.is_empty() {
        let findings = analyze_performance(ctx.link_samples, ctx.fallback_rate);
        let breakdown = performance_breakdown(&findings);
        let _ = writeln!(
            report,
            "- Live score: {}/100 (penalty -{}, status {:?})",
            breakdown.score, breakdown.total_penalty, breakdown.status
        );
        if breakdown.issues.is_empty() {
            let _ = writeln!(report, "- Scoring issues: none");
        } else {
            for f in &breakdown.issues {
                let _ = writeln!(
                    report,
                    "  - [{:?} -{}pt] {}: {} ({})",
                    f.severity,
                    f.penalty(),
                    english_text(&Msg::new(f.key)),
                    f.value,
                    english_text(&Msg::new(f.cause_key))
                );
            }
        }
        for n in &breakdown.notes {
            let _ = writeln!(report, "  - [Note] {}: {}", english_text(&Msg::new(n.key)), n.value);
        }
    } else {
        let _ = writeln!(report, "- Live score: not streaming");
    }

    // 3. Link statistics over the window
    let _ = writeln!(report, "\n## Link Statistics (last window)");
    if let Some(st) = link_window_stats(ctx.link_samples, ctx.fallback_rate) {
        let _ = writeln!(report, "- Window: {:.1} s over {} samples (4 per second)", st.window_s, st.samples);
        if st.samples > 1 {
            let _ = writeln!(
                report,
                "- RSSI: avg {} | min {} | max {} | trend {} over the window{}",
                or_na(st.rssi_avg, " dBm", 1),
                or_na(st.rssi_min, " dBm", 0),
                or_na(st.rssi_max, " dBm", 0),
                st.rssi_trend_db.map_or_else(|| "n/a".to_owned(), |v| format!("{v:+.1} dB")),
                st.rssi_avg.map_or("", |v| if v <= -80.0 {
                    " [critical]"
                } else if v <= -70.0 {
                    " [elevated]"
                } else {
                    ""
                })
            );
            if let Some(lq) = st.link_quality_avg {
                let _ = writeln!(
                    report,
                    "- Controller link quality: {lq:.0}/255{}",
                    if lq < 110.0 { " [elevated]" } else { "" }
                );
            }
            if st.failed_contacts_stream.unwrap_or(0) > 0 {
                let _ =
                    writeln!(report, "- Failed contacts since stream start: {}", or_na_u(st.failed_contacts_stream));
            }
            let _ = writeln!(
                report,
                "- Air time: p50 {} | p95 {} | max {}{}",
                or_na(st.airtime_p50_pct, "%", 1),
                or_na(st.airtime_p95_pct, "%", 1),
                or_na(st.airtime_max_pct, "%", 1),
                health_hint(st.airtime_p95_pct, 70.0, 85.0, true)
            );
            let _ = writeln!(
                report,
                "- Send queue wait: p95 {} | max {}{} | depth max {} of {} | controller backlog max {}",
                or_na(st.queue_p95_ms, " ms", 0),
                or_na(st.queue_max_ms, " ms", 0),
                health_hint(st.queue_p95_ms, 100.0, 150.0, true),
                st.queue_depth_max.map_or_else(|| "n/a".to_owned(), |v| v.to_string()),
                st.queue_capacity.map_or_else(|| "n/a".to_owned(), |v| v.to_string()),
                st.controller_backlog_max.map_or_else(|| "n/a".to_owned(), |v| v.to_string())
            );
            let _ = writeln!(
                report,
                "- Link bandwidth used: p95 {}{} | packets/s avg {} | avg media packet {}{}",
                or_na(st.bandwidth_share_p95_pct, "%", 1),
                health_hint(st.bandwidth_share_p95_pct, 80.0, 95.0, true),
                or_na(st.packets_per_second_avg, "", 1),
                or_na(st.packet_bytes_avg, " B", 0),
                st.packet_bytes_avg.map_or("", |v| if v < 300.0 { " [small packets]" } else { "" })
            );
            let _ = writeln!(
                report,
                "- Encoder: load avg {} | peak {}{} | call avg {} | max {}",
                or_na(st.encoder_load_avg_pct, "%", 1),
                or_na(st.encoder_load_peak_pct, "%", 1),
                health_hint(st.encoder_load_peak_pct, 50.0, 80.0, true),
                or_na(st.encoder_avg_us, " us", 0),
                or_na(st.encoder_max_us, " us", 0)
            );
            if let Some(delay) = st.sink_delay_ms {
                let _ = writeln!(report, "- Device playout delay (AVDTP): {delay:.1} ms");
            }
            let _ = writeln!(
                report,
                "- Losses in window: sent {} packets | dropped {} | loss {}{}",
                or_na_u(st.sent_packets),
                or_na_u(st.dropped_packets),
                or_na(st.loss_pct, "%", 2),
                health_hint(st.loss_pct, 0.5, 2.0, true)
            );
            let _ = writeln!(
                report,
                "- Capture in window: frames dropped by the encoder {} | Windows gaps {} | audio lost {}",
                or_na_u(st.capture_dropped_frames),
                or_na_u(st.capture_gaps),
                or_na(st.capture_lost_ms, " ms", 1)
            );
            if let (Some(role), Some(sniff)) = (st.role_changes, st.sniff_entries)
                && (role > 0 || sniff > 0)
            {
                let _ = writeln!(report, "- Link role changes: {role} | sniff-mode entries: {sniff}");
            }
            if let (Some(underruns), Some(dropped), Some(silence)) =
                (st.iso_underruns, st.iso_dropped, st.iso_silence_sets)
                && (underruns + dropped + silence) > 0
            {
                let _ = writeln!(
                    report,
                    "- LE Audio jitter buffer: underruns {underruns} | sets dropped {dropped} | silence sets {silence}"
                );
            }
            if let Some(packets) = st.voice_packets
                && packets > 0
            {
                let _ = writeln!(
                    report,
                    "- Call link uplink: {packets} SCO packets | damaged on air {}{} | concealed {}",
                    or_na(st.voice_bad_pct, "%", 1),
                    health_hint(st.voice_bad_pct, 1.0, 5.0, true),
                    or_na(st.voice_concealed_pct, "%", 1)
                );
            }
        }
    } else {
        let _ = writeln!(report, "- No link samples yet (nothing streamed since the app started)");
    }

    if let Some(mic) = mic_performance_summary(ctx.link_samples) {
        let mic_findings = analyze_mic_performance(ctx.link_samples);
        let mic_bd = performance_breakdown(&mic_findings);
        let _ = writeln!(report, "\n## Microphone Stream Quality ({} {} @ {} Hz)", mic.link, mic.codec, mic.rate);
        let _ = writeln!(report, "- Mic live score: {}/100 ({:?})", mic_bd.score, mic_bd.status);
        write_mic_summary(&mut report, &mic);
    }

    // 4. Radio / 2.4 GHz Interference & Wireless Guard
    let aps_slice = ctx.wifi_aps.unwrap_or(&[]);
    let collision = analyze_collisions(ctx.link_samples, aps_slice, ctx.wireless_audit, ctx.afh_policy);
    let _ = writeln!(report, "\n## 2.4 GHz Radio, AFH & Wireless Guard");
    let _ = writeln!(
        report,
        "- Congestion: {}% (status {:?}) | BR/EDR usable: {} / 79 | BLE usable: {} / 37{}",
        collision.congestion_pct,
        collision.status,
        collision.br_usable.map_or_else(|| "n/a".into(), |n| n.to_string()),
        collision.ble_usable.map_or_else(|| "n/a".into(), |n| n.to_string()),
        if collision.congestion_pct >= 50 { " [elevated]" } else { "" }
    );
    if let Some(usable) = collision.br_usable {
        let _ = writeln!(
            report,
            "- AFH map excludes {} of 79 BR/EDR channels ({}% still usable)",
            79usize.saturating_sub(usable),
            usable * 100 / 79
        );
    }
    if !collision.hot_wifi_channels.is_empty() {
        let chs: Vec<String> = collision.hot_wifi_channels.iter().map(|c| c.to_string()).collect();
        let _ = writeln!(report, "- Hot 2.4 GHz Wi-Fi channels (1/6/11 grid): {}", chs.join(", "));
    }
    if let Some(rec) = collision.recommended_afh.as_deref() {
        let _ = writeln!(report, "- Recommended AFH setting: {rec}");
    }
    let mut worst: Vec<(usize, f32)> =
        collision.channel_heat.iter().copied().enumerate().filter(|(_, h)| *h > 0.35).collect();
    worst.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    if !worst.is_empty() {
        let top: Vec<String> = worst.iter().take(6).map(|(n, h)| format!("ch {n} ({:.2})", h)).collect();
        let _ = writeln!(report, "- Worst Bluetooth channels by interference heat: {}", top.join(", "));
    }
    if let Some(aps) = ctx.wifi_aps {
        let mut band24: Vec<&WifiAccessPoint> = aps.iter().filter(|a| a.mhz < 2500).collect();
        band24.sort_by_key(|a| std::cmp::Reverse(a.rssi));
        let _ = writeln!(report, "- Wi-Fi scan: {} total APs ({} on 2.4 GHz)", aps.len(), band24.len());
        for ap in band24.iter().take(6) {
            let ssid = if ctx.mask { "<wifi>".to_owned() } else { redact_name(&ap.ssid, false, "<hidden>") };
            let _ = writeln!(report, "  - ch {} ({} MHz), {} dBm, {}", ap.channel, ap.mhz, ap.rssi, ssid);
        }
    } else {
        let _ = writeln!(report, "- Wi-Fi scan: not measured (channel congestion comes from the controller only)");
    }
    if let Some(audit) = ctx.wireless_audit {
        let _ = writeln!(
            report,
            "- Wireless Guard audit: bt_on_usb3={}, other_bt_active={}, pc_wifi_24ghz_ch={:?}, detected_receivers={}",
            audit.bt_adapter_usb3,
            audit.other_bt_active,
            audit.wifi_connected_24ghz,
            audit.receivers.len()
        );
        for r in audit.receivers.iter().take(8) {
            know_name(&r.name);
            know_name(&r.vendor);
            let _ = writeln!(
                report,
                "  - [{} / {}] {} ({}, VID:PID {:04X}:{:04X}, same_hub={}, usb3={}): {}",
                risk_label(r.risk),
                receiver_kind_label(r.kind),
                r.name,
                r.vendor,
                r.vid,
                r.pid,
                r.same_hub_as_bt,
                r.on_usb3,
                r.reason
            );
        }
    } else {
        let _ = writeln!(report, "- Wireless Guard audit: not measured");
    }

    // 5. Proximity Radar & Room Heat Map
    let _ = writeln!(report, "\n## Bluetooth Proximity Radar & Room Heat Map");
    if ctx.radar.devices().is_empty() {
        let _ = writeln!(report, "- Proximity radar: not measured (no BLE survey recorded)");
    } else {
        let z = ctx.radar.zone_counts();
        let _ = writeln!(
            report,
            "- Proximity radar: {} nearby devices (immediate={}, near={}, medium={}, far={}), {} scans",
            ctx.radar.devices().len(),
            z.immediate,
            z.near,
            z.medium,
            z.far,
            ctx.radar.scans_completed
        );
        for d in ctx.radar.devices().iter().take(6) {
            let label = if ctx.mask {
                d.vendor.unwrap_or("BLE device").to_owned()
            } else if !d.name.is_empty() {
                d.name.clone()
            } else {
                d.vendor.unwrap_or(&d.address).to_owned()
            };
            let _ = writeln!(
                report,
                "  - {} | {:.1} dBm (min {}, max {}) | est. {:.1} m ({:?})",
                label, d.rssi_ema, d.rssi_min, d.rssi_max, d.distance_m, d.zone
            );
        }
    }
    let (_, stats) = ctx.room_map.compute_grid();
    if stats.sample_count > 0 {
        let (w, h) = ctx.room_map.dimensions_m();
        let _ = writeln!(
            report,
            "- Room coverage heat map ({w:.0}x{h:.0} m): {} walk-test points | strong {}%, fair {}%, weak/dead-zone {}%{}",
            stats.sample_count,
            stats.strong_pct,
            stats.fair_pct,
            stats.weak_pct,
            if stats.weak_pct >= 25 { " [elevated]" } else { "" }
        );
    } else {
        let _ = writeln!(report, "- Room coverage heat map: not measured");
    }

    // 6. Connection Flow
    if let Some(flow) = ctx.flow
        && flow.session > 0
    {
        let _ = writeln!(report, "\n## Connection Flow (session #{}, reconnects={})", flow.session, flow.reconnects);
        for step in &flow.steps {
            if step.status != "pending" {
                let elapsed = step.elapsed_ms.map_or_else(String::new, |ms| format!(" ({ms} ms)"));
                let detail = if step.detail.is_empty() { String::new() } else { format!(": {}", step.detail) };
                let _ = writeln!(report, "- {}: {}{}{}", step.step, step.status, elapsed, detail);
            }
        }
    }

    // 7. Recent Warning / Error logs (fallback to recent Info lines), with
    // repeated lines collapsed so the model sees distinct events
    let warn_err: Vec<&LogLine> =
        ctx.logs.iter().filter(|l| matches!(l.level, LogLevel::Warn | LogLevel::Error)).collect();
    let chosen: Vec<&LogLine> = if !warn_err.is_empty() {
        warn_err.into_iter().rev().take(25).collect::<Vec<_>>().into_iter().rev().collect()
    } else {
        ctx.logs.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect()
    };
    if !chosen.is_empty() {
        let _ = writeln!(report, "\n## Recent Core Logs");
        let mut i = 0;
        while i < chosen.len() {
            let line = chosen[i];
            let mut repeats = 1;
            while i + repeats < chosen.len()
                && chosen[i + repeats].message == line.message
                && chosen[i + repeats].target == line.target
            {
                repeats += 1;
            }
            let suffix = if repeats > 1 { format!(" (repeated {repeats}x)") } else { String::new() };
            let _ = writeln!(report, "- [{:?}] {}: {}{suffix}", line.level, line.target, line.message);
            i += repeats;
        }
    }

    // 8. What the model must not guess about
    let mut gaps: Vec<&str> = Vec::new();
    if ctx.wifi_aps.is_none() {
        gaps.push("Wi-Fi scan (2.4 GHz channel congestion)");
    }
    if ctx.wireless_audit.is_none() {
        gaps.push("Wireless Guard audit (USB 3 / neighbouring radio)");
    }
    if ctx.radar.devices().is_empty() {
        gaps.push("BLE proximity radar");
    }
    if stats.sample_count == 0 {
        gaps.push("room coverage walk test");
    }
    if ctx.flow.is_none_or(|f| f.session == 0) {
        gaps.push("connection flow");
    }
    if ctx.stream.state != StreamState::Streaming {
        gaps.push("live link statistics (not streaming)");
    }
    if !gaps.is_empty() {
        let _ = writeln!(report, "\n## Not Measured (treat as unknown, do not assume healthy)");
        let _ = writeln!(report, "- {}", gaps.join("; "));
    }

    let user = if ctx.mask { mask_identifiers(&report) } else { report };
    PromptPair { system, user }
}

/// Builds a prompt for interpreting Developer → Measurements audio test results
/// (delay/latency, codec bandwidth, frequency response ripple, L/R balance,
/// stereo correlation, and inter-channel phase lag).
///
/// The reference thresholds are part of the prompt so the verdict is anchored to
/// fixed numbers instead of the model's recollection.
pub fn build_measure_prompt(settings_lines: &[String], summary_line: &str, lang: &str, mask: bool) -> PromptPair {
    let system = format!(
        "You are a Bluetooth audio measurement and acoustics engineer reviewing a KikuLink measurement run.\n\
         {}\n\
         Reference thresholds (judge the numbers against these, and say when a value is only just inside or outside):\n\
         - End-to-end delay: <= 60 ms excellent, 60-150 ms good, 150-250 ms marginal for video, > 250 ms clearly \
         noticeable; a standard deviation above ~10% of the mean means unstable scheduling.\n\
         - Codec passband: audio above the codec's upper band is rolled off by the encoder, not by the headphones; \
         ripple inside the passband of +/-1 dB is excellent, +/-3 dB acceptable, more is a real coloration.\n\
         - L/R balance: within +/-1 dB is balanced, 1-3 dB audible, > 3 dB a channel or fit problem.\n\
         - Stereo correlation: > 0.9 normal stereo, 0.5-0.9 narrow image, near 0 mono-like, negative a phase \
         inversion.\n\
         - Phase lag between channels: within +/-0.5 ms (about +/-20 degrees at 100 Hz) normal; larger is a timing \
         or wiring problem.\n\
         - The recorder itself adds delay and its own frequency response: subtract the stated recorder delay before \
         blaming the Bluetooth path, and say so.\n\
         Rules: cite the measured numbers, separate measured facts from inference, and do not invent values that are \
         not in the summary. Structure the answer in Markdown:\n\
         ## Verdict - latency, fidelity and stereo quality in one or two sentences with the numbers.\n\
         ## Measured evidence - up to 6 bullets, each a quoted number and what it rules in or out.\n\
         ## Anomalies and likely cause - ranked, each with confidence and whether it is codec, link, analog or the \
         measurement setup itself.\n\
         ## Recommendations - ordered: codec / bitrate / sample rate choice, ABR, KikuLink parametric EQ bands with \
         frequency, gain and Q, and placement or fit changes; give the expected effect on the cited metric.\n\
         ## Next measurement - what to re-run and which setting to change to confirm the diagnosis.",
        language_instruction(lang)
    );
    let mut user = String::from("## Measurement Setup\n");
    for line in settings_lines {
        let _ = writeln!(user, "- {line}");
    }
    let _ = writeln!(user, "\n## Averaged Measurement Summary\n{summary_line}");
    let _ = writeln!(
        user,
        "\nNote: the summary is an average over the takes listed; treat delays as end-to-end unless the recorder \
         delay is stated."
    );
    if mask {
        user = mask_identifiers(&user);
    }
    PromptPair { system, user }
}

/// Builds a prompt requesting a KikuLink parametric EQ curve in strict
/// Equalizer APO syntax tailored to the user's natural-language sound request.
///
/// `facts` are the last Measurements run's figures: with them the model shapes
/// the curve against what the headphones measured, without them it is told the
/// voicing is a guess (and [`check_ai_eq`] still checks what comes back).
pub fn build_eq_prompt(
    user_request: &str,
    device_name: &str,
    current_bands: &[EqPoint],
    facts: Option<&MeasureFacts>,
    lang: &str,
) -> PromptPair {
    // The limits come from the same constants the editor and the core hold
    // points to (crate::eq), so the prompt cannot drift from what KikuLink
    // actually accepts.
    let system = format!(
        "You are a headphone acoustics & mastering engineer creating a parametric EQ for KikuLink.\n\
         KikuLink supports up to {bands} bands ({freq_min:.0}-{freq_max:.0} Hz, Gain {gain_neg:.1} to +{gain_max:.1} dB, Q {q_min:.1} to {q_max:.1}) using PK (Peaking), LSC (Low Shelf), and HSC (High Shelf).\n\
         IMPORTANT: KikuLink automatically applies negative headroom preamp equal to the maximum boost dB to prevent clipping. Therefore, ALWAYS use balanced boosts AND complementary cuts (typically 6-10 dB total tonal span) so the tonal change is clearly audible.\n\
         When measured data is given below, follow it: cut the measured peaks instead of guessing, never boost above the measured band edge or the codec's passband (both already roll off there), and keep the largest boost low enough that the automatic preamp does not noticeably lower the level.\n\
         Output 5 to {bands} active filter lines using EXACT Equalizer APO format, one per line:\n\
         Filter 1: ON LSC Fc 80 Hz Gain +3.5 dB Q 0.71\n\
         Filter 2: ON PK Fc 250 Hz Gain -2.0 dB Q 1.20\n\
         After the filter lines, add 1-2 short sentences explaining the sound signature.\n\
         {language}",
        bands = MAX_POINTS,
        freq_min = FREQ_MIN,
        freq_max = FREQ_MAX,
        gain_neg = -GAIN_LIMIT,
        gain_max = GAIN_LIMIT,
        q_min = Q_MIN,
        q_max = Q_MAX,
        language = language_instruction(lang),
    );

    let mut user = String::new();
    let _ = writeln!(user, "Target sound request: {}", user_request.trim());
    if !device_name.trim().is_empty() {
        know_name(device_name.trim());
        let _ = writeln!(user, "Headphone / device: {}", mask_identifiers(device_name.trim()));
    }
    if !current_bands.is_empty() {
        let _ = writeln!(user, "\nCurrent EQ curve:\n{}", eq_apo_text(current_bands).trim());
    }
    match facts.filter(|f| f.is_useful()) {
        Some(f) => {
            let _ = writeln!(user, "\n## Measured response of this headphone (Developer -> Measurements)");
            for line in f.prompt_lines() {
                let _ = writeln!(user, "- {line}");
            }
            let _ = writeln!(
                user,
                "\nShape the curve against these figures: cut what measured high, leave what measured flat alone."
            );
        }
        None => {
            let _ = writeln!(
                user,
                "\nNo measurement was run for this device yet: keep the curve conservative and say the voicing is a \
                 guess rather than a measured correction."
            );
        }
    }
    PromptPair { system, user }
}

/// Normalizes a single line from an LLM reply so minor markdown wrappers
/// (bullets, backticks, bold `**`, or attached units like `80Hz` / `+3dB`)
/// still parse cleanly with [`parse_eq_apo_text`].
fn normalize_filter_line(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    // Strip markdown list bullets / numbering / quotes / backticks / bold markers
    for prefix in ["- ", "* ", "• ", "> "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
        }
    }
    let cleaned = s.replace(['`', '*'], "");
    let trimmed = cleaned.trim();
    let idx = trimmed.to_ascii_lowercase().find("filter")?;
    let candidate = trimmed[idx..].trim();
    if !candidate.contains(':') {
        return None;
    }
    // Insert a space before attached units (`80Hz` -> `80 Hz`, `+3.5dB` -> `+3.5 dB`)
    let mut out = String::with_capacity(candidate.len() + 8);
    for token in candidate.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        let lower = token.to_ascii_lowercase();
        if lower.ends_with("khz") && token.len() > 3 {
            if let Ok(khz) = token[..token.len() - 3].replace(',', ".").parse::<f64>()
                && khz.is_finite()
            {
                let _ = write!(out, "{:.1} Hz", khz * 1000.0);
                continue;
            }
        } else if lower.ends_with("hz") && token.len() > 2 {
            let num = &token[..token.len() - 2];
            if num.replace(',', ".").parse::<f64>().is_ok() {
                out.push_str(num);
                out.push_str(" Hz");
                continue;
            }
        } else if lower.ends_with("db") && token.len() > 2 {
            let num = &token[..token.len() - 2];
            if num.replace(',', ".").parse::<f64>().is_ok() {
                out.push_str(num);
                out.push_str(" dB");
                continue;
            }
        }
        out.push_str(token);
    }
    Some(out)
}

/// Builds a focused LM Studio prompt for one telemetry assessment:
/// pipeline discontinuity (capture gaps from Windows Audio Stack) and
/// coexistence (2.4 GHz radio contention). The model receives the
/// programmatic findings plus the raw numbers, then ranks causes and
/// proposes concrete KikuLink settings to change.
pub fn build_telemetry_prompt(
    assessment: &crate::telemetry::TelemetryAssessment,
    lang: &str,
    mask: bool,
) -> PromptPair {
    let system = format!(
        "You are a senior Bluetooth audio pipeline and 2.4 GHz RF coexistence \
         engineer reviewing KikuLink telemetry.\n\
         {}\n\
         Rules:\n\
         - Ground every claim in a number from the assessment. Never invent \
          a value, device capability, or event.\n\
         - Separate measured findings from inference. Rank competing causes \
          with confidence (high / medium / low), supporting evidence and \
          contradicting evidence.\n\
         - Prefer the smallest fix that addresses the shared cause, and name \
          the exact KikuLink control (buffer preset, codec / bitrate / ABR, \
          Wireless Guard, AFH policy, USB port, dongle placement) plus the \
          metric it should move.\n\
         - Do not restate the telemetry and do not pad. 250-450 words.\n\
         Structure the answer in Markdown with exactly these sections:\n\
         ## Verdict - the single most likely root cause and confidence.\n\
         ## Findings - up to 5 bullets, each a quoted number plus what it rules in or out.\n\
         ## Ranked causes - 1 to 3 numbered causes with confidence and evidence.\n\
         ## Fix plan - ordered steps, each naming the exact KikuLink control \
         and the metric it should move.\n\
         ## Next check - the measurement or setting change that confirms or \
         rejects the top cause.",
        crate::ai::language_instruction(lang)
    );

    let mut report = String::with_capacity(2048);
    let _ = writeln!(report, "Overall health: {} ({})", assessment.health.label(), assessment.summary);

    if assessment.pipeline_discontinuous {
        let _ = writeln!(report, "\n## Audio Pipeline Discontinuity (capture side)");
        let _ = writeln!(report, "- Windows Audio Stack is dropping captured frames: the encoder may starve.");
    } else {
        let _ = writeln!(
            report,
            "\n## Audio Pipeline Discontinuity (capture side)\n- None detected: capture is continuous."
        );
    }

    if assessment.coexistence_issue {
        let _ = writeln!(report, "\n## Coexistence (2.4 GHz radio contention)");
        let _ = writeln!(report, "- Neighbouring Wi-Fi, Bluetooth or USB 3.x devices are contending for airtime.");
    } else {
        let _ = writeln!(report, "\n## Coexistence (2.4 GHz radio contention)\n- None detected: airtime is clear.");
    }

    if assessment.findings.is_empty() {
        let _ = writeln!(report, "\n## Findings\n- None above the warn threshold.");
    } else {
        let _ = writeln!(report, "\n## Findings");
        for f in &assessment.findings {
            let sev = if f.severity == crate::telemetry::IssueSeverity::Bad { "BAD" } else { "WARN" };
            let _ = writeln!(
                report,
                "- [{sev}] {} ({}): {}. Fix: {}",
                english_text(&Msg::new(f.key)),
                english_text(&Msg::new(f.cause_key)),
                f.value,
                f.fix
            );
        }
    }

    if mask {
        report = crate::format::mask_identifiers(&report);
    }

    PromptPair { system, user: report }
}

fn write_mic_summary(report: &mut String, mic: &MicPerformanceSummary) {
    let _ = writeln!(
        report,
        "- Air & decoder: {} pkts/SDUs | bad {}{} | decoded {} | PLC concealed {}{} | rx overflow {}",
        mic.packets,
        or_na(mic.air_loss_pct, "%", 1),
        health_hint(mic.air_loss_pct, 1.0, 5.0, true),
        mic.decoded_frames,
        or_na(mic.plc_pct, "%", 1),
        health_hint(mic.plc_pct, 1.5, 5.0, true),
        mic.rx_overflow
    );
    if mic.late_sdus.is_some() || mic.jitter_resyncs.is_some() || mic.decode_errors.is_some() {
        let _ = writeln!(
            report,
            "- LE Audio jitter buffer: late SDUs {} | resyncs {} | decode errors {}",
            mic.late_sdus.unwrap_or(0),
            mic.jitter_resyncs.unwrap_or(0),
            mic.decode_errors.unwrap_or(0)
        );
    }
    let _ = writeln!(
        report,
        "- Signal level: peak {} | avg RMS {} | clipped {} samples",
        or_na(mic.peak_db, " dBFS", 1),
        or_na(mic.avg_rms_db, " dBFS", 1),
        mic.clipped_samples
    );
    if mic.render_underruns.is_some() || mic.render_queued_ms_p95.is_some() {
        let _ = writeln!(
            report,
            "- Windows virtual mic render: underruns {} | overflow {} | silence {} | queue p95 {} | drift -{} / +{} frames",
            mic.render_underruns.unwrap_or(0),
            mic.render_overflow.unwrap_or(0),
            or_na(mic.render_silence_pct, "%", 1),
            or_na(mic.render_queued_ms_p95, " ms", 1),
            mic.render_drift_dropped.unwrap_or(0),
            mic.render_drift_duplicated.unwrap_or(0)
        );
    }
}

/// Builds a focused LM Studio prompt specifically for Microphone Stream Quality
/// assessment (HFP or LE Audio uplink RF, PLC, jitter, signal clipping, and
/// Windows virtual mic render health).
pub fn build_mic_telemetry_prompt(
    assessment: &MicTelemetryAssessment,
    summary: Option<&MicPerformanceSummary>,
    lang: &str,
    mask: bool,
) -> PromptPair {
    let system = format!(
        "You are a senior Bluetooth voice/headset-microphone audio engineer reviewing KikuLink mic telemetry.\n\
         {}\n\
         Rules:\n\
         - Ground every claim in a measured value from the assessment. Never invent numbers.\n\
         - Distinguish over-the-air Bluetooth packet/PLC loss vs LE jitter vs Windows virtual mic render underruns/overflow vs gain clipping.\n\
         - Recommend exact KikuLink controls (Headset mode, Call codec, Mic Processing pre-gain/NS, AFH policy, Wireless Guard, VB-Cable).\n\
         - Keep it tight and actionable (220-400 words).\n\
         Structure the answer in Markdown with:\n\
         ## Verdict\n\
         ## Findings\n\
         ## Ranked causes\n\
         ## Fix plan",
        crate::ai::language_instruction(lang)
    );
    let mut report = String::with_capacity(1536);
    let _ = writeln!(
        report,
        "Microphone stream health: {} ({}) | transport {} {} @ {} Hz",
        assessment.health.label(),
        assessment.summary,
        assessment.link,
        assessment.codec,
        assessment.rate
    );
    if let Some(m) = summary {
        let _ = writeln!(report, "\n## 60s Microphone Telemetry");
        write_mic_summary(&mut report, m);
    }
    if assessment.findings.is_empty() {
        let _ = writeln!(report, "\n## Findings\n- None above warn thresholds.");
    } else {
        let _ = writeln!(report, "\n## Findings");
        for f in &assessment.findings {
            let sev = if f.severity == crate::telemetry::IssueSeverity::Bad { "BAD" } else { "WARN" };
            let _ = writeln!(
                report,
                "- [{sev}] {} ({}): {}. Fix: {}",
                english_text(&Msg::new(f.key)),
                english_text(&Msg::new(f.cause_key)),
                f.value,
                f.fix
            );
        }
    }
    if mask {
        report = crate::format::mask_identifiers(&report);
    }
    PromptPair { system, user: report }
}

/// Extracts Equalizer APO filter bands and trailing explanatory notes from an
/// LM Studio reply.
pub fn extract_ai_eq_bands(reply: &str) -> Result<AiEqResult, EqImportError> {
    let mut filter_block = String::new();
    let mut note_lines: Vec<String> = Vec::new();
    for raw in reply.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            continue;
        }
        if trimmed.to_ascii_lowercase().starts_with("preamp:") {
            continue;
        }
        if let Some(norm) = normalize_filter_line(trimmed)
            && parse_eq_apo_text(&norm).is_ok()
        {
            filter_block.push_str(&norm);
            filter_block.push('\n');
            continue;
        }
        note_lines.push(trimmed.to_owned());
    }
    let bands = parse_eq_apo_text(&filter_block)?;
    let notes = note_lines.join("\n").trim().to_owned();
    Ok(AiEqResult { bands, notes })
}

#[cfg(test)]
mod tests {
    use ipc::{
        EncodeLoad, EqBandType, IsoCounters, LinkCounters, LinkDetails, LinkSample, LinkTotals, LogLevel, LogLine,
        StreamInfo, StreamState, StreamStatus, VoiceRxCounters,
    };

    use super::*;
    use crate::heatmap::{RadarTracker, RoomHeatMap};

    #[test]
    fn eq_prompt_states_the_limits_kikulink_really_accepts() {
        let p = build_eq_prompt("more bass, softer treble", "Test Headphones", &[], None, "en");
        let limits = format!(
            "up to {MAX_POINTS} bands ({FREQ_MIN:.0}-{FREQ_MAX:.0} Hz, Gain -{GAIN_LIMIT:.1} to +{GAIN_LIMIT:.1} dB, Q {Q_MIN:.1} to {Q_MAX:.1})"
        );
        assert!(p.system.contains(&limits), "prompt was:\n{}", p.system);
        assert!(p.system.contains(&format!("Output 5 to {MAX_POINTS} active filter lines")));
        // The old hard-coded limits must not come back
        assert!(!p.system.contains("up to 10 bands"));
        assert!(!p.system.contains("Q 0.40"));
    }

    fn point(band_type: EqBandType, frequency: f64, gain: f64, q: f64) -> EqPoint {
        EqPoint { band_type, frequency: frequency as f32, gain: gain as f32, q: q as f32 }
    }

    fn measured() -> MeasureFacts {
        MeasureFacts {
            takes: 120,
            seconds: 60.0,
            setup: Some("LDAC 96000 Hz 2 ch 990 kbps".into()),
            codec_high_hz: Some(22_050.0),
            edge_db: 10,
            band_low: Some(Edge::At(45.0)),
            band_high: Some(Edge::At(18_500.0)),
            ripple: Some((1.2, -1.8)),
            gain_db: Some(-0.4),
            balance_db: Some(0.3),
            correlation: Some(0.98),
            lag_ms: Some(0.02),
        }
    }

    #[test]
    fn eq_prompt_carries_the_measured_facts() {
        let facts = measured();
        let p = build_eq_prompt("more bass, softer treble", "Test Headphones", &[], Some(&facts), "en");
        assert!(p.user.contains("## Measured response of this headphone"));
        assert!(p.user.contains("120 analyses over 60 s of a LDAC 96000 Hz 2 ch 990 kbps stream"));
        assert!(p.user.contains("band within -10 dB of the middle"));
        assert!(p.user.contains("45 Hz - 18.5 kHz"));
        assert!(p.user.contains("ripple inside that band: +1.2 / -1.8 dB"));
        assert!(p.user.contains("left/right balance (L - R): +0.3 dB"));
        assert!(p.user.contains("output channels' correlation: +0.98"));
        assert!(p.system.contains("never boost above the measured band edge"));
    }

    #[test]
    fn eq_prompt_says_when_nothing_was_measured() {
        let p = build_eq_prompt("more bass", "Test Headphones", &[], None, "en");
        assert!(!p.user.contains("## Measured response"));
        assert!(p.user.contains("No measurement was run for this device"));
        // A summary without enough analysis is not facts either
        let empty = MeasureFacts::default();
        let p = build_eq_prompt("more bass", "Test Headphones", &[], Some(&empty), "en");
        assert!(p.user.contains("No measurement was run for this device"));
    }

    #[test]
    fn check_ai_eq_holds_points_and_reports_them() {
        let bands = vec![point(EqBandType::Peaking, 100.0, 20.0, 1.0)];
        let check = check_ai_eq(&bands, None);
        assert_eq!(check.bands.len(), 1);
        assert!((check.bands[0].gain - GAIN_LIMIT as f32).abs() < 0.01);
        assert!(check.warnings.iter().any(|(k, _)| *k == "eq.ai_clamped"), "{:?}", check.warnings);
        assert!(check.max_boost_db <= GAIN_LIMIT + 0.01, "{}", check.max_boost_db);
    }

    #[test]
    fn check_ai_eq_warns_about_boosting_above_the_measured_band() {
        let facts = measured();
        let bands = vec![point(EqBandType::HighShelf, 16_000.0, 5.0, 0.71)];
        let check = check_ai_eq(&bands, Some(&facts));
        assert!(check.warnings.iter().any(|(k, _)| *k == "eq.ai_warn_band"), "{:?}", check.warnings);
        assert!(!check.warnings.iter().any(|(k, _)| *k == "eq.ai_warn_boost"), "{:?}", check.warnings);
    }

    #[test]
    fn check_ai_eq_warns_about_a_large_boost() {
        let bands = vec![point(EqBandType::Peaking, 60.0, 9.0, 1.0)];
        let check = check_ai_eq(&bands, None);
        assert!(check.warnings.iter().any(|(k, _)| *k == "eq.ai_warn_boost"), "{:?}", check.warnings);
    }

    #[test]
    fn check_ai_eq_keeps_a_small_curve_quiet() {
        let bands = vec![point(EqBandType::Peaking, 100.0, 3.0, 1.0), point(EqBandType::Peaking, 3_000.0, -2.0, 1.2)];
        let check = check_ai_eq(&bands, None);
        assert!(check.warnings.is_empty(), "{:?}", check.warnings);
        assert!((check.max_boost_db - 3.0).abs() < 0.3, "{}", check.max_boost_db);
    }

    #[test]
    fn check_ai_eq_drops_points_past_the_maximum() {
        let bands: Vec<EqPoint> =
            (0..MAX_POINTS + 3).map(|i| point(EqBandType::Peaking, 100.0 + i as f64 * 500.0, 0.0, 1.0)).collect();
        let check = check_ai_eq(&bands, None);
        assert_eq!(check.bands.len(), MAX_POINTS);
        assert!(check.warnings.iter().any(|(k, v)| *k == "eq.ai_clamped" && v == "3"), "{:?}", check.warnings);
    }

    #[test]
    fn diagnostics_prompt_respects_thai_and_masks_sensitive_data() {
        let info: StreamInfo = serde_json::from_value(serde_json::json!({
            "codec": "LDAC",
            "bitrate_kbps": 990,
            "sample_rate": 96000,
            "channels": 2,
            "source_sample_rate": 48000,
            "source_channels": 2,
            "source_bits": 32,
            "requested_codec": null,
            "requested_in_use": true
        }))
        .unwrap();
        let stream = StreamStatus {
            state: StreamState::Streaming,
            profile: Some("Sony WH-1000XM5 | LDAC".into()),
            info: Some(info),
            ..Default::default()
        };
        let logs = vec![LogLine {
            time_ms: 1000,
            level: LogLevel::Warn,
            target: "bt_host".into(),
            message: "link dropped on AC:80:0A:12:34:56 at C:\\Users\\alice\\AppData\\Local\\KikuLink\\logs\\a.log"
                .into(),
            seq: Some(1),
            session: Some(1),
        }];
        let radar = RadarTracker::default();
        let room_map = RoomHeatMap::default();
        let samples = vec![LinkSample { time_ms: 1000, packets_per_second: 120.0, ..Default::default() }];

        let masked = build_diagnostics_prompt(
            &DiagAiContext {
                active_tab: "radio",
                stream: &stream,
                adapter: None,
                afh_policy: "auto",
                link_samples: &samples,
                fallback_rate: Some(48_000),
                wifi_aps: None,
                wireless_audit: None,
                radar: &radar,
                room_map: &room_map,
                flow: None,
                logs: &logs,
                mask: true,
            },
            "th",
        );

        assert!(masked.system.contains("ภาษาไทย"));
        assert!(!masked.user.contains("AC:80:0A:12:34:56"));
        assert!(!masked.user.contains("alice"));
        assert!(!masked.user.contains("Sony WH-1000XM5"));
        assert!(masked.user.contains("LDAC"));
        assert!(masked.user.contains("96000 Hz"));
    }

    fn stats_sample(time_ms: u64, rssi: i8, queue_ms: u32, airtime: f64) -> LinkSample {
        LinkSample {
            time_ms,
            rssi: Some(rssi),
            airtime,
            queue_ms: Some(queue_ms),
            queue_depth: 3,
            queue_capacity: Some(64),
            bandwidth_share: Some(0.42),
            packets_per_second: 250.0,
            avg_packet_bytes: Some(670.0),
            encode: Some(Box::new(EncodeLoad { load: 0.18, avg_us: 240.0, max_us: 900.0 })),
            sink_delay_ms: Some(120.0),
            source_rate: Some(48_000),
            counters: Some(LinkCounters {
                total: LinkTotals {
                    packets: time_ms / 4,
                    bytes: 0,
                    dropped: time_ms / 1000,
                    capture_frames: 0,
                    capture_dropped: 2,
                    capture_discontinuities: 1,
                    capture_lost: 96,
                },
                stream_start: LinkTotals::default(),
                stream_starts: 1,
            }),
            iso: Some(IsoCounters {
                cis: 2,
                sdu_sets: 100,
                silence: 0,
                underruns: 1 + time_ms / 1000,
                dropped: 0,
                prefill: 3,
                transport_latency_us: Some(10_000),
            }),
            voice_rx: Some(VoiceRxCounters { packets: 100, bad: 2, concealed: 1 }),
            link_details: Some(Box::new(LinkDetails {
                role: None,
                role_changes: 0,
                mode: None,
                sniff_interval_ms: None,
                sniff_entries: 1,
                encryption_key_size: None,
                supervision_timeout_ms: None,
                failed_contacts: Some(1),
                failed_contacts_stream: Some(4),
                failed_contacts_per_second: None,
                link_quality: Some(190),
            })),
            ..Default::default()
        }
    }

    #[test]
    fn window_stats_aggregate_percentiles_trend_and_counters() {
        let samples: Vec<LinkSample> = (0..8)
            .map(|i| {
                // RSSI falls over the window; queue wait rises
                stats_sample(i as u64 * 1000, 55 - (i as i8 * 2), 10 + i as u32 * 20, 0.2 + i as f64 * 0.05)
            })
            .collect();
        let st = link_window_stats(&samples, Some(48_000)).unwrap();

        assert_eq!(st.samples, 8);
        assert!((st.window_s - 7.0).abs() < 0.001);
        assert!((st.rssi_avg.unwrap() - 48.0).abs() < 0.001);
        assert!((st.rssi_trend_db.unwrap() + 8.0).abs() < 0.001);
        assert!(st.airtime_p95_pct.unwrap() > 50.0);
        assert_eq!(st.queue_max_ms, Some(150.0));
        assert_eq!(st.queue_capacity, Some(64));
        assert!((st.bandwidth_share_p95_pct.unwrap() - 42.0).abs() < 0.001);
        assert_eq!(st.encoder_load_peak_pct, Some(18.0));
        assert_eq!(st.sink_delay_ms, Some(120.0));
        // Counters: 7000 ms window -> 1750 sent, 7 dropped
        assert_eq!(st.dropped_packets, Some(7));
        assert!(st.loss_pct.unwrap() > 0.0 && st.loss_pct.unwrap() < 1.0);
        assert_eq!(st.capture_gaps, Some(0));
        assert_eq!(st.capture_dropped_frames, Some(0));
        assert_eq!(st.iso_underruns, Some(7));
        assert_eq!(st.sniff_entries, Some(1));
        assert_eq!(st.voice_packets, Some(0));
        assert_eq!(st.voice_bad_pct, None);
    }

    #[test]
    fn extract_ai_eq_handles_markdown_fences_bullets_and_attached_units() {
        let reply = r#"
Here is your warm vocal curve:
```txt
Preamp: -4.0 dB
- `Filter 1: ON LSC Fc 80Hz Gain +3.5dB Q 0.71`
* **Filter 2:** ON PK Fc 250 Hz Gain -2.5 dB Q 1.2
Filter 3: ON PK Fc 2.5kHz Gain +3.0 dB Q 1.4
Filter 4: ON HSC Fc 10000 Hz Gain -1.5 dB Q 0.71
```
เสียงเบสแน่นขึ้น ลดเสียงขุ่นย่านกลางต่ำ และดันเสียงร้องให้ชัดโดยไม่บาดหู
"#;
        let res = extract_ai_eq_bands(reply).unwrap();
        assert_eq!(res.bands.len(), 4);
        assert_eq!(res.bands[0].band_type, EqBandType::LowShelf);
        assert!((res.bands[0].frequency - 80.0).abs() < 0.1);
        assert!((res.bands[0].gain - 3.5).abs() < 0.1);
        assert!((res.bands[2].frequency - 2500.0).abs() < 1.0);
        assert!(res.notes.contains("เสียงเบสแน่นขึ้น"));
        assert!(!res.notes.contains("Filter 1"));
    }

    #[test]
    fn extract_ai_eq_returns_no_filters_for_prose_only() {
        assert_eq!(extract_ai_eq_bands("Just boost the bass a bit!"), Err(EqImportError::NoFilters));
    }

    #[test]
    fn measure_prompt_includes_summary_language_and_reference_thresholds() {
        let p = build_measure_prompt(
            &["signal: pink -12 dB".into(), "stream: LDAC 96000 Hz 2 ch 990 kbps".into()],
            "delay 145.2 ms, ripple +0.8 / -1.1 dB",
            "th",
            false,
        );
        assert!(p.system.contains("ภาษาไทย"));
        assert!(p.system.contains("<= 60 ms excellent"));
        assert!(p.system.contains("## Next measurement"));
        assert!(p.user.contains("145.2 ms"));
        assert!(p.user.contains("LDAC 96000 Hz"));
    }

    #[test]
    fn window_stats_need_at_least_one_sample() {
        assert!(link_window_stats(&[], None).is_none());
    }

    #[test]
    fn diagnostics_prompt_includes_statistics_and_coverage_gaps() {
        let stream = StreamStatus { state: StreamState::Streaming, ..Default::default() };
        let samples: Vec<LinkSample> = (0..12).map(|i| stats_sample(i as u64 * 250, 60, 40, 0.5)).collect();
        let radar = RadarTracker::default();
        let room_map = RoomHeatMap::default();
        let p = build_diagnostics_prompt(
            &DiagAiContext {
                active_tab: "stream",
                stream: &stream,
                adapter: None,
                afh_policy: "auto",
                link_samples: &samples,
                fallback_rate: Some(48_000),
                wifi_aps: None,
                wireless_audit: None,
                radar: &radar,
                room_map: &room_map,
                flow: None,
                logs: &[],
                mask: false,
            },
            "en",
        );

        assert!(p.system.contains("## Ranked causes"));
        assert!(p.system.contains("Ground every claim in a number"));
        assert!(p.user.contains("## Link Statistics"));
        assert!(p.user.contains("RSSI: avg"));
        assert!(p.user.contains("Air time: p50"));
        assert!(p.user.contains("Send queue wait"));
        assert!(p.user.contains("Link bandwidth used"));
        assert!(p.user.contains("Device playout delay"));
        assert!(p.user.contains("Losses in window"));
        assert!(p.user.contains("## Not Measured"));
        assert!(p.user.contains("room coverage walk test"));
        // The statistics section already carries these: no duplicated summary line
        assert!(!p.user.contains("60 s totals"));
        // Keep the prompt small enough for any local model's context window
        assert!(p.system.len() < 4_000, "system prompt {} chars", p.system.len());
        assert!(p.user.len() < 8_000, "user prompt {} chars", p.user.len());
    }

    #[test]
    fn mic_telemetry_prompt_reports_signal_and_render_counters() {
        let mut s0 = stats_sample(10_000, 55, 10, 0.2);
        let mut s1 = stats_sample(20_000, 55, 10, 0.2);
        s0.mic = Some(Box::new(ipc::MicSample {
            link: "hfp".into(),
            codec: "msbc".into(),
            rate: 16_000,
            packets: 100,
            bad_packets: 0,
            decoded_frames: 100,
            concealed_frames: 0,
            rx_overflow: 0,
            late_sdus: None,
            jitter_resyncs: None,
            decode_errors: None,
            peak_db: Some(-10.0),
            rms_db: Some(-20.0),
            clipped_samples: 0,
            render_queued_ms: Some(40.0),
            render: Some(ipc::MicRenderCounters {
                frames_written: 16_000,
                silence_frames: 0,
                underruns: 0,
                overflow: 0,
                drift_dropped: 0,
                drift_duplicated: 0,
            }),
        }));
        s1.mic = Some(Box::new(ipc::MicSample {
            link: "hfp".into(),
            codec: "msbc".into(),
            rate: 16_000,
            packets: 300,
            bad_packets: 14,
            decoded_frames: 280,
            concealed_frames: 20,
            rx_overflow: 0,
            late_sdus: None,
            jitter_resyncs: None,
            decode_errors: None,
            peak_db: Some(-1.0),
            rms_db: Some(-16.0),
            clipped_samples: 8,
            render_queued_ms: Some(30.0),
            render: Some(ipc::MicRenderCounters {
                frames_written: 48_000,
                silence_frames: 640,
                underruns: 3,
                overflow: 0,
                drift_dropped: 4,
                drift_duplicated: 1,
            }),
        }));
        let samples = vec![s0, s1];
        let assess = crate::telemetry::assess_mic(&samples).unwrap();
        let summary = crate::view::diagnostics::mic_performance_summary(&samples);
        let prompt = build_mic_telemetry_prompt(&assess, summary.as_ref(), "th", true);
        assert!(prompt.system.contains("ภาษาไทย"));
        assert!(prompt.user.contains("underruns 3"));
        assert!(prompt.user.contains("clipped 8 samples"));
    }
}
