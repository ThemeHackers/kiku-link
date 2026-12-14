//! Microphone stream quality tab: separates headset microphone diagnostics
//! from playback streaming across Classic HFP (CVSD / mSBC / LC3-SWB) and
//! LE Audio (LC3 / vendor Game mic) — air link packets, PLC concealment,
//! LE jitter buffer health, live decoded signal level (dBFS & clipping),
//! and the Windows virtual mic render pipeline & clock drift.

use gpui_kit::component::Disableable as _;
use gpui_kit::{
    App, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, px,
};
use ipc::MicSample;
use ui_model::ai::build_mic_telemetry_prompt;
use ui_model::format::kbps;
use ui_model::i18n::t;
use ui_model::linkstats::ms_fine;
use ui_model::t;
use ui_model::telemetry::{MicTelemetryAssessment, assess_mic};
use ui_model::view::charts::Status;
use ui_model::view::diagnostics::{
    MicLossStats, MicPerformanceSummary, analyze_mic_performance, count_text, db_text, fixed, khz_text,
    mic_delta_series, mic_loss_stats, mic_performance_summary, mic_rate_series, ms_text, packets_text, pct_text,
    performance_breakdown, round, take_mic_baseline, trailing_mic_run,
};
use ui_model::view::stream::{current_profile, voice_codec_name};

use super::shared::{
    DASH, Link, finding_row, group, groups, heading, link_charts, row, rows, shared, time_text, update_shared,
    want_link,
};
use crate::app;
use crate::host::LmStudioRequest;
use crate::theme::{self, ActivePalette as _};
use crate::ui::ai;
use crate::ui::charts::{ChartGroup, ChartHover, ChartRef, ChartSeries, RefKind, TimeChart};
use crate::ui::{self, ButtonKind, IconName, icon};

pub struct MicStreamPanel {
    hover: Entity<ChartHover>,
}

impl MicStreamPanel {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> MicStreamPanel {
        want_link(cx);
        MicStreamPanel { hover: ChartGroup::hover_for(cx) }
    }

    fn diagnose_mic(
        &self,
        assessment: MicTelemetryAssessment,
        summary: Option<MicPerformanceSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ai_cfg = ai::settings_config(cx);
        let prompt = build_mic_telemetry_prompt(&assessment, summary.as_ref(), &ai_cfg.lang, shared(cx).mask);
        let req = LmStudioRequest {
            base_url: ai_cfg.base_url,
            api_key: ai_cfg.api_key,
            model: ai_cfg.model,
            system: prompt.system,
            user: prompt.user,
            temperature: 0.2,
            max_tokens: 2048,
        };
        ai::open_analysis_dialog(t("mic.telemetry.ai_title"), Some(assessment.summary), req, window, cx);
    }
}

fn delta_status(v: f64) -> Status {
    if v == 0.0 {
        Status::Good
    } else if v < 3.0 {
        Status::Warn
    } else {
        Status::Bad
    }
}

fn mic_transport_label(link: &str) -> String {
    match link {
        "hfp" => t("ui.diag.mic_link_hfp"),
        "le" => t("ui.diag.mic_link_le"),
        other if !other.is_empty() => other.to_owned(),
        _ => DASH.to_owned(),
    }
}

fn mic_codec_detail(m: &MicSample, frame_us: u32) -> String {
    let codec = voice_codec_name(&m.codec);
    if m.link == "le" && frame_us > 0 {
        t!("ui.diag.mic_codec_le_value", codec, khz_text(f64::from(m.rate)), fixed(f64::from(frame_us) / 1000.0, 1))
    } else if m.rate > 0 {
        t!("ui.diag.voice_codec_value", codec, f64::from(m.rate) / 1000.0)
    } else {
        codec
    }
}

fn resolve_mic_device_name(link: &Link, cx: &App) -> String {
    let snap = app::core(cx).read(cx).snap();
    if let Some(profile) = snap.as_ref().and_then(|s| current_profile(s))
        && !profile.mic_device_name.is_empty()
    {
        return profile.mic_device_name.clone();
    }
    if let Some(v) = link.stream.voice.as_ref()
        && !v.mic_device_id.is_empty()
    {
        return v.mic_device_id.clone();
    }
    DASH.to_owned()
}

fn score_banner(
    link: &Link,
    latest: Option<&MicSample>,
    assessment: Option<MicTelemetryAssessment>,
    summary: Option<MicPerformanceSummary>,
    panel: &MicStreamPanel,
    cx: &mut Context<MicStreamPanel>,
) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let Some(latest) = latest else {
        return ui::card(cx)
            .id("mic-perf-card")
            .role(Role::Group)
            .aria_label(t("ui.diag.mic_stream_idle"))
            .py(theme::S3)
            .child(div().text_size(theme::FS_SMALL).text_color(p.text_3).child(ui::text(t("ui.diag.mic_stream_idle"))))
            .test_support()
            .into_any_element();
    };

    let findings = analyze_mic_performance(&link.samples);
    let breakdown = performance_breakdown(&findings);
    let (score_icon, score_color, card_border) = match breakdown.status {
        Status::Good => (IconName::CheckmarkCircle, p.good_text, p.border),
        Status::Warn => (IconName::Warning, p.warn_text, p.warn_line),
        Status::Bad => (IconName::ErrorCircle, p.bad_text, p.bad_line),
    };
    let live_voice = link.stream.voice.as_ref().filter(|_| link.streaming());
    let frame_us = live_voice.map_or(0, |v| v.frame_us);
    let badge_text = format!("{} · {}", mic_transport_label(&latest.link), mic_codec_detail(latest, frame_us));
    let can_ai = assessment.is_some();
    let ai_btn = ui::button("mic-telemetry-ai", t("mic.telemetry.ai_button"), ButtonKind::Default)
        .icon(icon(IconName::Beaker))
        .disabled(!can_ai)
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(a) = assessment.clone() {
                this.diagnose_mic(a, summary.clone(), window, cx);
            }
        }));

    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(theme::S2)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::S2)
                .child(div().flex_none().text_color(score_color).child(icon(score_icon)))
                .child(
                    div()
                        .text_size(theme::FS_BODY)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(score_color)
                        .child(ui::text(t!("mic.perf.score", breakdown.score))),
                )
                .child(
                    div()
                        .px(theme::S2)
                        .py(px(2.))
                        .rounded(theme::RADIUS)
                        .bg(p.surface_2)
                        .text_size(theme::FS_SMALL)
                        .text_color(p.text_2)
                        .child(ui::text(badge_text)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::S3)
                .child(if breakdown.issues.is_empty() {
                    div()
                        .text_size(theme::FS_SMALL)
                        .text_color(p.good_text)
                        .child(ui::text(t("perf.no_issues")))
                        .into_any_element()
                } else {
                    div()
                        .px(theme::S2)
                        .py(px(2.))
                        .rounded(theme::RADIUS)
                        .bg(theme::mix(p.surface, score_color, 0.14))
                        .text_size(theme::FS_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(score_color)
                        .child(ui::text(t!("perf.penalty", breakdown.total_penalty)))
                        .into_any_element()
                })
                .child(ai_btn),
        );

    let mut card = ui::card(cx)
        .id("mic-perf-card")
        .role(Role::Group)
        .aria_label(t!("mic.perf.score", breakdown.score))
        .py(theme::S3)
        .border_color(card_border)
        .child(header);
    if !breakdown.issues.is_empty() {
        card = card.child(
            div()
                .id("mic-perf-reasons")
                .role(Role::Group)
                .aria_label(t("perf.reasons_below_100"))
                .flex()
                .flex_col()
                .gap(theme::S2)
                .child(
                    div()
                        .text_size(theme::FS_SMALL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_2)
                        .child(ui::text(t("perf.reasons_below_100"))),
                )
                .children(breakdown.issues.iter().map(|f| finding_row(f, cx)))
                .test_support(),
        );
    }
    if !breakdown.notes.is_empty() {
        card = card.child(
            div()
                .id("mic-perf-notes")
                .role(Role::Group)
                .aria_label(t("perf.notes_heading"))
                .flex()
                .flex_col()
                .gap(theme::S2)
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_3).child(ui::text(t("perf.notes_heading"))))
                .children(breakdown.notes.iter().map(|f| finding_row(f, cx)))
                .test_support(),
        );
    }
    let _ = panel;
    card.test_support().into_any_element()
}

fn build_charts(link: &Link, has_le: bool) -> Vec<TimeChart> {
    let times = link.times.clone();
    let pkt_rate = mic_rate_series(&link.samples, |m| Some(m.packets));
    let dec_rate = mic_rate_series(&link.samples, |m| Some(m.decoded_frames));
    let bad_delta = mic_delta_series(&link.samples, |m| Some(m.bad_packets));
    let plc_delta = mic_delta_series(&link.samples, |m| Some(m.concealed_frames));
    let late_delta = mic_delta_series(&link.samples, |m| m.late_sdus);
    let underrun_delta = mic_delta_series(&link.samples, |m| m.render.map(|r| r.underruns));
    let overflow_delta =
        mic_delta_series(&link.samples, |m| Some(m.rx_overflow.saturating_add(m.render.map_or(0, |r| r.overflow))));
    let resync_delta = mic_delta_series(&link.samples, |m| m.jitter_resyncs);
    let clip_series = link.series(|s| s.mic.as_deref().map(|m| m.clipped_samples as f64));

    let mut air_loss_series = vec![
        ChartSeries::labelled(t("ui.diag.mic_damaged"), bad_delta),
        ChartSeries::labelled(t("ui.diag.mic_concealed"), plc_delta),
    ];
    if has_le {
        air_loss_series.push(ChartSeries::labelled(t("ui.diag.mic_late_sdus"), late_delta));
    }

    let mut pipeline_series = vec![
        ChartSeries::labelled(t("ui.diag.mic_underruns"), underrun_delta),
        ChartSeries::labelled(t("ui.diag.mic_overflow"), overflow_delta),
        ChartSeries::labelled(t("ui.diag.mic_clipped"), clip_series),
    ];
    if has_le {
        pipeline_series.push(ChartSeries::labelled(t("ui.diag.mic_resyncs"), resync_delta));
    }

    vec![
        TimeChart::new(
            "mic-level",
            t("ui.diag.mic_level_chart"),
            times.clone(),
            vec![
                ChartSeries::labelled(t("ui.diag.mic_peak"), link.series(|s| s.mic.as_deref().and_then(|m| m.peak_db))),
                ChartSeries::labelled(t("ui.diag.mic_rms"), link.series(|s| s.mic.as_deref().and_then(|m| m.rms_db))),
            ],
            |v| format!("{} dB", round(v)),
        )
        .min(-90.0)
        .max(Some(0.0))
        .refs(vec![ChartRef { value: -60.0, kind: RefKind::Limit }, ChartRef { value: -1.0, kind: RefKind::Limit }])
        .format_value(|v, _| db_text(v)),
        TimeChart::new(
            "mic-packet-rate",
            t("ui.diag.mic_rate_chart"),
            times.clone(),
            vec![
                ChartSeries::labelled(t("ui.diag.mic_received"), pkt_rate),
                ChartSeries::labelled(t("ui.diag.mic_decoded"), dec_rate),
            ],
            |v| format!("{} /s", round(v)),
        )
        .min(0.0),
        TimeChart::new("mic-air-loss", t("ui.diag.mic_air_loss_chart"), times.clone(), air_loss_series, count_text)
            .min(0.0)
            .status(delta_status),
        TimeChart::new(
            "mic-render-issues",
            t("ui.diag.mic_pipeline_chart"),
            times.clone(),
            pipeline_series,
            count_text,
        )
        .min(0.0)
        .status(delta_status),
        TimeChart::new(
            "mic-render-queue",
            t("ui.diag.mic_render_queue_chart"),
            times,
            vec![ChartSeries::new(link.series(|s| s.mic.as_deref().and_then(|m| m.render_queued_ms)))],
            ms_text,
        )
        .min(0.0)
        .refs(vec![ChartRef { value: 40.0, kind: RefKind::Target }])
        .status(|v| {
            if v >= 100.0 {
                Status::Bad
            } else if v >= 75.0 || v == 0.0 {
                Status::Warn
            } else {
                Status::Good
            }
        }),
    ]
}

fn link_card(link: &Link, latest: Option<&MicSample>, cx: &App) -> Div {
    let live_voice = link.stream.voice.as_ref().filter(|_| link.streaming());
    let device_name = resolve_mic_device_name(link, cx);
    let link_name = latest
        .map(|m| mic_transport_label(&m.link))
        .or_else(|| live_voice.map(|v| mic_transport_label(&v.link)))
        .unwrap_or_else(|| DASH.to_owned());
    let frame_us = live_voice.map_or(0, |v| v.frame_us);
    let codec_val = latest.map(|m| mic_codec_detail(m, frame_us)).unwrap_or_else(|| DASH.to_owned());
    let sending = link.sending();
    let hfp_tx = latest.is_some_and(|m| m.link == "hfp");
    group(cx).child(heading(t("ui.diag.mic_transport_title"))).child(rows(
        [
            Some(row(t("ui.diag.mic_transport_link"), link_name, None, None, cx)),
            Some(row(t("quality.codec"), codec_val, None, None, cx)),
            Some(row(t("ui.mic_output"), device_name, None, None, cx)),
            hfp_tx.then(|| {
                row(
                    t("ui.diag.mic_hfp_uplink"),
                    sending.as_ref().map_or(DASH.into(), |s| {
                        format!("{} ({})", t!("quality.bitrate_value", kbps(s.bytes_per_second)), packets_text(Some(s)))
                    }),
                    None,
                    None,
                    cx,
                )
            }),
        ]
        .into_iter()
        .flatten(),
    ))
}

fn air_decoder_card(link: &Link, stats: Option<&MicLossStats>, has_le: bool, cx: &App) -> Div {
    let title = match (stats, shared(cx).mic_reset_base) {
        (Some(s), Some(base)) if s.since_reset => t!("ui.diag.loss_since_reset", time_text(base.time_ms, cx)),
        _ => t("ui.diag.mic_air_title"),
    };
    let reset_sample = trailing_mic_run(&link.samples).last().cloned();
    let reset_btn = ui::button("lq-mic-loss-reset", t("quality.reset"), ButtonKind::Subtle)
        .icon(icon(IconName::ArrowReset))
        .disabled(reset_sample.is_none())
        .on_click(move |_, _, cx| {
            let base = take_mic_baseline(reset_sample.as_ref());
            update_shared(cx, |s| s.mic_reset_base = base);
        });

    let body = match stats {
        Some(s) => rows(
            [
                Some(row(t("ui.diag.mic_received"), s.packets.to_string(), None, None, cx)),
                Some(row(
                    t("ui.diag.mic_damaged"),
                    format!("{} ({}%)", s.bad_packets, fixed(s.bad_pct, 1)),
                    if s.bad_pct > 5.0 {
                        Some(Status::Bad)
                    } else if s.bad_packets > 0 {
                        Some(Status::Warn)
                    } else {
                        Some(Status::Good)
                    },
                    None,
                    cx,
                )),
                Some(row(t("ui.diag.mic_decoded"), s.decoded_frames.to_string(), None, None, cx)),
                Some(row(
                    t("ui.diag.mic_concealed"),
                    format!("{} ({}%)", s.concealed_frames, fixed(s.conceal_pct, 1)),
                    if s.conceal_pct > 5.0 {
                        Some(Status::Bad)
                    } else if s.conceal_pct > 1.5 {
                        Some(Status::Warn)
                    } else {
                        Some(Status::Good)
                    },
                    None,
                    cx,
                )),
                Some(row(
                    t("ui.diag.mic_rx_overflow"),
                    s.rx_overflow.to_string(),
                    (s.rx_overflow > 0).then_some(Status::Warn),
                    None,
                    cx,
                )),
                has_le.then(|| {
                    row(
                        t("ui.diag.mic_late_sdus"),
                        s.late_sdus.map_or(DASH.into(), |v| v.to_string()),
                        s.late_sdus.filter(|&v| v > 3).map(|_| Status::Warn),
                        None,
                        cx,
                    )
                }),
                has_le.then(|| {
                    row(
                        t("ui.diag.mic_resyncs"),
                        s.jitter_resyncs.map_or(DASH.into(), |v| v.to_string()),
                        s.jitter_resyncs.and_then(|v| {
                            if v >= 3 {
                                Some(Status::Bad)
                            } else if v > 0 {
                                Some(Status::Warn)
                            } else {
                                None
                            }
                        }),
                        None,
                        cx,
                    )
                }),
                has_le.then(|| {
                    row(
                        t("ui.diag.mic_decode_errors"),
                        s.decode_errors.map_or(DASH.into(), |v| v.to_string()),
                        s.decode_errors.filter(|&v| v > 0).map(|_| Status::Warn),
                        None,
                        cx,
                    )
                }),
            ]
            .into_iter()
            .flatten(),
        ),
        None => rows([row(t("ui.diag.mic_received"), DASH, None, None, cx)]),
    };

    group(cx)
        .child(div().flex().justify_between().items_center().gap(theme::S3).child(heading(title)).child(reset_btn))
        .child(body)
        .child(ui::hint(t("ui.diag.mic_help"), cx))
}

fn render_drift_card(
    latest: Option<&MicSample>,
    stats: Option<&MicLossStats>,
    summary: Option<&MicPerformanceSummary>,
    cx: &App,
) -> Div {
    let underruns = stats.and_then(|s| s.underruns);
    let overflow = stats.and_then(|s| s.render_overflow);
    let drift_text = match (stats.and_then(|s| s.drift_dropped), stats.and_then(|s| s.drift_duplicated)) {
        (Some(d), Some(dup)) => t!("ui.diag.mic_drift_value", d, dup),
        _ => DASH.to_owned(),
    };
    let queue_text = match (latest.and_then(|m| m.render_queued_ms), summary.and_then(|s| s.render_queued_ms_p95)) {
        (Some(cur), Some(p95)) => format!("{} (p95 {})", ms_fine(cur), ms_fine(p95)),
        (Some(cur), None) => ms_fine(cur),
        (None, Some(p95)) => format!("p95 {}", ms_fine(p95)),
        (None, None) => DASH.to_owned(),
    };
    let silence_text = match (stats.and_then(|s| s.silence_frames), stats.and_then(|s| s.silence_pct)) {
        (Some(f), Some(pct)) => format!("{f} ({}%)", fixed(pct, 1)),
        (Some(f), None) => f.to_string(),
        _ => DASH.to_owned(),
    };

    group(cx)
        .child(heading(t("ui.diag.mic_render_title")))
        .child(rows([
            row(
                t("ui.diag.mic_frames_written"),
                stats.and_then(|s| s.frames_written).map_or(DASH.into(), |v| v.to_string()),
                None,
                None,
                cx,
            ),
            row(t("ui.diag.mic_silence_frames"), silence_text, None, None, cx),
            row(
                t("ui.diag.mic_underruns"),
                underruns.map_or(DASH.into(), |v| v.to_string()),
                underruns.map(|v| {
                    if v >= 3 {
                        Status::Bad
                    } else if v > 0 {
                        Status::Warn
                    } else {
                        Status::Good
                    }
                }),
                None,
                cx,
            ),
            row(
                t("ui.diag.mic_render_overflow"),
                overflow.map_or(DASH.into(), |v| v.to_string()),
                overflow.filter(|&v| v > 0).map(|_| Status::Warn),
                None,
                cx,
            ),
            row(t("ui.diag.mic_render_queue_chart"), queue_text, None, None, cx),
            row(t("ui.diag.mic_clock_drift"), drift_text, None, None, cx),
        ]))
        .child(ui::hint(t("ui.diag.mic_render_help"), cx))
}

fn summary_card(latest: Option<&MicSample>, summary: Option<&MicPerformanceSummary>, cx: &App) -> Div {
    let peak = latest.and_then(|m| m.peak_db).or_else(|| summary.and_then(|s| s.peak_db)).map_or(DASH.into(), db_text);
    let rms = latest.and_then(|m| m.rms_db).or_else(|| summary.and_then(|s| s.avg_rms_db)).map_or(DASH.into(), db_text);
    let clipped = summary.map(|s| s.clipped_samples);
    let air_loss = summary.and_then(|s| s.air_loss_pct);
    let plc_pct = summary.and_then(|s| s.plc_pct);

    group(cx).child(heading(t("ui.diag.mic_signal_summary_title"))).child(rows([
        row(t("ui.diag.mic_peak"), peak, None, None, cx),
        row(t("ui.diag.mic_rms"), rms, None, None, cx),
        row(
            t("ui.diag.mic_clipped"),
            clipped.map_or(DASH.into(), |v| v.to_string()),
            clipped.filter(|&v| v >= 5).map(|_| Status::Warn),
            None,
            cx,
        ),
        row(
            t("ui.diag.mic_60s_air_loss"),
            air_loss.map_or(DASH.into(), pct_text),
            air_loss.map(|v| {
                if v >= 5.0 {
                    Status::Bad
                } else if v >= 1.0 {
                    Status::Warn
                } else {
                    Status::Good
                }
            }),
            None,
            cx,
        ),
        row(
            t("ui.diag.mic_60s_plc"),
            plc_pct.map_or(DASH.into(), pct_text),
            plc_pct.map(|v| {
                if v >= 5.0 {
                    Status::Bad
                } else if v >= 1.5 {
                    Status::Warn
                } else {
                    Status::Good
                }
            }),
            None,
            cx,
        ),
    ]))
}

impl Render for MicStreamPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link = Link::read(cx);
        let run = trailing_mic_run(&link.samples);
        let latest = run.last().and_then(|s| s.mic.as_deref()).cloned();
        let has_le = run.iter().any(|s| s.mic.as_deref().is_some_and(|m| m.link == "le" || m.late_sdus.is_some()));
        let loss = mic_loss_stats(&link.samples, shared(cx).mic_reset_base.as_ref());
        let summary = mic_performance_summary(&link.samples);
        let assessment = assess_mic(&link.samples);
        let charts = build_charts(&link, has_le);
        let cards = [
            link_card(&link, latest.as_ref(), cx),
            air_decoder_card(&link, loss.as_ref(), has_le, cx),
            render_drift_card(latest.as_ref(), loss.as_ref(), summary.as_ref(), cx),
            summary_card(latest.as_ref(), summary.as_ref(), cx),
        ];

        div()
            .flex()
            .flex_col()
            .gap(theme::S4)
            .child(score_banner(&link, latest.as_ref(), assessment, summary, self, cx))
            .child(link_charts(&link, &self.hover, charts))
            .child(groups(cards))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[gpui_kit::test]
    fn mic_stream_panel_renders_idle_and_live_metrics(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        let (w, _) = h.open_sized(cx, (1000., 1200.), |window, cx| cx.new(|cx| MicStreamPanel::new(window, cx)));
        h.on(cx, w, |window, _| {
            assert_eq!(window.find("mic-perf-card").label(), Some(t("ui.diag.mic_stream_idle").as_str()));
        });

        let sample = |t_ms: u64, pkt: u64, bad: u64, plc: u64, underruns: u64| {
            json!({
                "kind": "link",
                "value": {
                    "time_ms": t_ms,
                    "afh_avoided": "",
                    "bytes_per_second": 64000.0,
                    "packets_per_second": 100.0,
                    "queue_depth": 0,
                    "dropped": 0,
                    "capture_dropped": 0,
                    "airtime": 0.0,
                    "voice": true,
                    "mic": {
                        "link": "hfp",
                        "codec": "msbc",
                        "rate": 16000,
                        "packets": pkt,
                        "bad_packets": bad,
                        "decoded_frames": pkt.saturating_sub(plc),
                        "concealed_frames": plc,
                        "rx_overflow": 0,
                        "peak_db": -12.0,
                        "rms_db": -24.0,
                        "clipped_samples": 0,
                        "render_queued_ms": 40.0,
                        "render": {
                            "frames_written": pkt * 160,
                            "silence_frames": underruns * 160,
                            "underruns": underruns,
                            "overflow": 0,
                            "drift_dropped": 1,
                            "drift_duplicated": 0
                        }
                    }
                }
            })
        };
        h.event(cx, sample(1000, 100, 0, 0, 0));
        h.event(cx, sample(1250, 200, 10, 14, 2));
        h.on(cx, w, |window, _| {
            let label = window.find("mic-perf-card").label().unwrap_or_default().to_owned();
            assert!(!label.contains(&t("ui.diag.mic_stream_idle")));
            assert!(window.try_find("mic-perf-reasons").is_some());
        });
    }
}
