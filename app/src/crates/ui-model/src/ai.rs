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

use crate::eq::{EqImportError, eq_apo_text, parse_eq_apo_text};
use crate::format::mask_identifiers;
use crate::heatmap::{RadarTracker, RoomHeatMap};
use crate::i18n::english_text;
use crate::radio::analyze_collisions;
use crate::view::diagnostics::{analyze_performance, performance_breakdown, performance_summary};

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

/// Maps a BlueCaster UI language code (`app/lang/*.json`) to an explicit reply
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

/// Builds a concise, high-signal Diagnostics prompt combining stream health,
/// performance score, 2.4 GHz Wireless Guard / AFH collision state, Bluetooth
/// proximity radar / room coverage heat map, 11-step connection flow, and
/// recent warning/error logs.
pub fn build_diagnostics_prompt(ctx: &DiagAiContext<'_>, lang: &str) -> PromptPair {
    let system = format!(
        "You are an expert Bluetooth audio, 2.4 GHz RF coexistence, and Windows audio pipeline engineer assisting a BlueCaster user.\n\
         {}\n\
         Analyze the telemetry concisely and structure your answer into 3 short sections:\n\
         1. Root Cause Summary (what is healthy vs what is degraded and why)\n\
         2. Key Evidence (cite exact numbers/channels/steps from the telemetry)\n\
         3. Actionable Fixes (prioritized steps using real BlueCaster controls: AFH channel avoidance, Wireless Guard, codec/bitrate, USB 2.0 port/extension cable, capture source, or room placement).\n\
         Do not invent telemetry that is not present; if a scan (Wi-Fi / Wireless Audit / Radar / Room Heat Map) has not been run yet, mention briefly only if relevant.",
        language_instruction(lang)
    );

    let mut report = String::with_capacity(2048);
    let _ = writeln!(report, "Active Diagnostics Tab: {}", ctx.active_tab);

    // 1. Stream & adapter
    let _ = writeln!(report, "\n## Stream & Adapter");
    let _ = writeln!(report, "- Stream state: {:?}", ctx.stream.state);
    if let Some(profile) = ctx.stream.profile.as_deref() {
        let _ = writeln!(report, "- Profile: {}", redact_name(profile, ctx.mask, "none"));
    }
    if let Some(info) = ctx.stream.info.as_ref() {
        let bitrate = if info.abr { "adaptive (ABR)".to_owned() } else { format!("{} kbps", info.bitrate_kbps) };
        let _ = writeln!(
            report,
            "- Codec: {} | {} Hz | {} ch | {} | source {} Hz",
            info.codec, info.sample_rate, info.channels, bitrate, info.source_sample_rate
        );
        if let Some(le) = info.le.as_ref() {
            let _ = writeln!(report, "- LE Audio: {}", le.summary);
        }
    }
    if let Some(voice) = ctx.stream.voice.as_ref() {
        let _ = writeln!(report, "- Voice uplink: {} {} {} Hz", voice.link, voice.codec, voice.rate);
    }
    if let Some(adapter) = ctx.adapter {
        let chip = adapter.chip.as_deref().unwrap_or("unknown chip");
        let bt = adapter.bt_version.as_deref().unwrap_or("?");
        let _ = writeln!(
            report,
            "- USB Adapter: {} (vendor {}, chip {}, BT {}, VID:PID {:04X}:{:04X})",
            adapter.display_name, adapter.vendor, chip, bt, adapter.vid, adapter.pid
        );
    }
    let _ = writeln!(report, "- AFH policy setting: {}", ctx.afh_policy);

    // 2. Live Performance Score & 60s summary
    let _ = writeln!(report, "\n## Performance & Link Health");
    if ctx.stream.state == StreamState::Streaming && !ctx.link_samples.is_empty() {
        let findings = analyze_performance(ctx.link_samples, ctx.fallback_rate);
        let breakdown = performance_breakdown(&findings);
        let _ = writeln!(
            report,
            "- Live performance score: {}/100 (penalty -{}, status {:?})",
            breakdown.score, breakdown.total_penalty, breakdown.status
        );
        if breakdown.issues.is_empty() {
            let _ = writeln!(report, "- Active score-lowering issues: none");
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
        let _ = writeln!(report, "- Live performance score: not streaming");
    }

    if let Some(sum) = performance_summary(ctx.link_samples, ctx.fallback_rate) {
        let loss = sum.packet_loss_pct.map_or_else(|| "n/a".into(), |p| format!("{p:.2}%"));
        let qp95 = sum.queue_wait_p95_ms.map_or_else(|| "n/a".into(), |ms| format!("{ms} ms"));
        let qmax = sum.queue_wait_max_ms.map_or_else(|| "n/a".into(), |ms| format!("{ms} ms"));
        let gaps = sum.capture_gaps.map_or_else(|| "n/a".into(), |g| g.to_string());
        let lost_ms = sum.capture_lost_ms.map_or_else(|| "n/a".into(), |ms| format!("{ms:.1} ms"));
        let enc = sum.peak_encoder_load_pct.map_or_else(|| "n/a".into(), |p| format!("{p:.1}%"));
        let air = sum.peak_airtime_pct.map_or_else(|| "n/a".into(), |p| format!("{p:.1}%"));
        let _ = writeln!(
            report,
            "- 60s summary: drops={}, loss={}, queue p95/max={}/{}, enc_drops={}, capture_gaps={} (lost {}), peak_enc={}, peak_airtime={}",
            sum.packet_drops, loss, qp95, qmax, sum.encoder_dropped_frames, gaps, lost_ms, enc, air
        );
    }

    // 3. Radio / 2.4 GHz Interference & Wireless Guard
    let aps_slice = ctx.wifi_aps.unwrap_or(&[]);
    let collision = analyze_collisions(ctx.link_samples, aps_slice, ctx.wireless_audit, ctx.afh_policy);
    let _ = writeln!(report, "\n## 2.4 GHz Radio, AFH & Wireless Guard");
    let _ = writeln!(
        report,
        "- Congestion: {}% (status {:?}) | BR/EDR usable: {} / 79 | BLE usable: {} / 37",
        collision.congestion_pct,
        collision.status,
        collision.br_usable.map_or_else(|| "n/a".into(), |n| n.to_string()),
        collision.ble_usable.map_or_else(|| "n/a".into(), |n| n.to_string()),
    );
    if !collision.hot_wifi_channels.is_empty() {
        let chs: Vec<String> = collision.hot_wifi_channels.iter().map(|c| c.to_string()).collect();
        let _ = writeln!(report, "- Hot 2.4 GHz Wi-Fi channels: {}", chs.join(", "));
    }
    if let Some(rec) = collision.recommended_afh.as_deref() {
        let _ = writeln!(report, "- Recommended AFH setting: {rec}");
    }
    if let Some(aps) = ctx.wifi_aps {
        let mut band24: Vec<&WifiAccessPoint> = aps.iter().filter(|a| a.mhz < 2500).collect();
        band24.sort_by_key(|a| std::cmp::Reverse(a.rssi));
        let _ = writeln!(report, "- Wi-Fi scan: {} total APs ({} on 2.4 GHz)", aps.len(), band24.len());
        for ap in band24.iter().take(5) {
            let ssid = if ctx.mask { "<wifi>".to_owned() } else { redact_name(&ap.ssid, false, "<hidden>") };
            let _ = writeln!(report, "  - ch {} ({} MHz), {} dBm, {}", ap.channel, ap.mhz, ap.rssi, ssid);
        }
    } else {
        let _ = writeln!(report, "- Wi-Fi scan: not run yet");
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
        let _ = writeln!(report, "- Wireless Guard audit: not run yet");
    }

    // 4. Proximity Radar & Room Heat Map
    let _ = writeln!(report, "\n## Bluetooth Proximity Radar & Room Heat Map");
    if ctx.radar.devices().is_empty() {
        let _ = writeln!(report, "- Proximity radar: no nearby BLE scan recorded yet");
    } else {
        let z = ctx.radar.zone_counts();
        let _ = writeln!(
            report,
            "- Proximity radar: {} nearby devices (immediate={}, near={}, medium={}, far={})",
            ctx.radar.devices().len(),
            z.immediate,
            z.near,
            z.medium,
            z.far
        );
        for d in ctx.radar.devices().iter().take(5) {
            let label = if ctx.mask {
                d.vendor.unwrap_or("BLE device").to_owned()
            } else if !d.name.is_empty() {
                d.name.clone()
            } else {
                d.vendor.unwrap_or(&d.address).to_owned()
            };
            let _ =
                writeln!(report, "  - {} | {:.1} dBm | est. {:.1} m ({:?})", label, d.rssi_ema, d.distance_m, d.zone);
        }
    }
    let (_, stats) = ctx.room_map.compute_grid();
    if stats.sample_count > 0 {
        let (w, h) = ctx.room_map.dimensions_m();
        let _ = writeln!(
            report,
            "- Room coverage heat map ({w:.0}x{h:.0} m): {} walk-test points | strong {}%, fair {}%, weak/dead-zone {}%",
            stats.sample_count, stats.strong_pct, stats.fair_pct, stats.weak_pct
        );
    }

    // 5. Connection Flow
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

    // 6. Recent Warning / Error logs (fallback to recent Info lines)
    let warn_err: Vec<&LogLine> =
        ctx.logs.iter().filter(|l| matches!(l.level, LogLevel::Warn | LogLevel::Error)).collect();
    let chosen: Vec<&LogLine> = if !warn_err.is_empty() {
        warn_err.into_iter().rev().take(15).collect::<Vec<_>>().into_iter().rev().collect()
    } else {
        ctx.logs.iter().rev().take(10).collect::<Vec<_>>().into_iter().rev().collect()
    };
    if !chosen.is_empty() {
        let _ = writeln!(report, "\n## Recent Core Logs");
        for l in chosen {
            let _ = writeln!(report, "- [{:?}] {}: {}", l.level, l.target, l.message);
        }
    }

    let user = if ctx.mask { mask_identifiers(&report) } else { report };
    PromptPair { system, user }
}

/// Builds a prompt for interpreting Developer → Measurements audio test results
/// (delay/latency, codec bandwidth, frequency response ripple, L/R balance,
/// stereo correlation, and inter-channel phase lag).
pub fn build_measure_prompt(settings_lines: &[String], summary_line: &str, lang: &str, mask: bool) -> PromptPair {
    let system = format!(
        "You are a Bluetooth audio measurement & acoustics engineer assisting a BlueCaster user.\n\
         {}\n\
         Interpret the measured Bluetooth audio stream results concisely in 3 short sections:\n\
         1. Audio Quality & Latency Verdict (how good the delay, bandwidth, flatness, L/R balance, and stereo phase are)\n\
         2. Anomalies / Bottlenecks Detected (note codec roll-off, delay jitter, channel imbalance, phase shift, or mic/acoustic artifacts)\n\
         3. Recommendations (codec choice, bitrate/sample rate, or parametric EQ tweaks in BlueCaster).",
        language_instruction(lang)
    );
    let mut user = String::from("## Measurement Setup\n");
    for line in settings_lines {
        let _ = writeln!(user, "- {line}");
    }
    let _ = writeln!(user, "\n## Averaged Measurement Summary\n{summary_line}");
    if mask {
        user = mask_identifiers(&user);
    }
    PromptPair { system, user }
}

/// Builds a prompt requesting a BlueCaster parametric EQ curve in strict
/// Equalizer APO syntax tailored to the user's natural-language sound request.
pub fn build_eq_prompt(user_request: &str, device_name: &str, current_bands: &[EqPoint], lang: &str) -> PromptPair {
    let system = format!(
        "You are a headphone acoustics & mastering engineer creating a parametric EQ for BlueCaster.\n\
         BlueCaster supports up to 10 bands (20-20000 Hz, Gain -12.0 to +12.0 dB, Q 0.40 to 10.0) using PK (Peaking), LSC (Low Shelf), and HSC (High Shelf).\n\
         IMPORTANT: BlueCaster automatically applies negative headroom preamp equal to the maximum boost dB to prevent clipping. Therefore, ALWAYS use balanced boosts AND complementary cuts (typically 6-10 dB total tonal span) so the tonal change is clearly audible.\n\
         Output 5 to 10 active filter lines using EXACT Equalizer APO format, one per line:\n\
         Filter 1: ON LSC Fc 80 Hz Gain +3.5 dB Q 0.71\n\
         Filter 2: ON PK Fc 250 Hz Gain -2.0 dB Q 1.20\n\
         After the filter lines, add 1-2 short sentences explaining the sound signature.\n\
         {}",
        language_instruction(lang)
    );

    let mut user = String::new();
    let _ = writeln!(user, "Target sound request: {}", user_request.trim());
    if !device_name.trim().is_empty() {
        let _ = writeln!(user, "Headphone / device: {}", device_name.trim());
    }
    if !current_bands.is_empty() {
        let _ = writeln!(user, "\nCurrent EQ curve:\n{}", eq_apo_text(current_bands).trim());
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
    use ipc::{EqBandType, LinkSample, LogLevel, LogLine, StreamInfo, StreamState, StreamStatus};

    use super::*;
    use crate::heatmap::{RadarTracker, RoomHeatMap};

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
            message: "link dropped on AC:80:0A:12:34:56 at C:\\Users\\alice\\AppData\\Local\\BlueCaster\\logs\\a.log"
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
    fn measure_prompt_includes_summary_and_language() {
        let p = build_measure_prompt(
            &["signal: pink -12 dB".into(), "stream: LDAC 96000 Hz 2 ch 990 kbps".into()],
            "delay 145.2 ms, ripple +0.8 / -1.1 dB",
            "th",
            false,
        );
        assert!(p.system.contains("ภาษาไทย"));
        assert!(p.user.contains("145.2 ms"));
        assert!(p.user.contains("LDAC 96000 Hz"));
    }
}
