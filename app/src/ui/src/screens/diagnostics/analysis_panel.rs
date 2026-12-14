//! A synchronized view of recent stream health, with per-minute summary stats
//! and programmatic telemetry assessment (pipeline discontinuity & 2.4 GHz
//! coexistence) plus focused LM Studio diagnosis.

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, px,
};
use ui_model::ai::{build_mic_telemetry_prompt, build_telemetry_prompt};
use ui_model::i18n::t;
use ui_model::linkstats::drops_per_sample;
use ui_model::series::{capture_drops_per_sample, capture_lost_per_sample};
use ui_model::telemetry::{
    self, IssueSeverity, MicTelemetryAssessment, TelemetryAssessment, TelemetryHealth, assess_mic,
};
use ui_model::view::charts::Status;
use ui_model::view::diagnostics::{
    MicPerformanceSummary, PerformanceSummary, capture_ms_text, count_text, mic_performance_summary, ms_text, pct_text,
    performance_summary,
};
use ui_model::view::stream::{QUALITY_QUEUE_BACKLOG_MS, voice_codec_name};

use super::shared::{
    DASH, Link, group, heading, link_charts, rows, shared, telemetry_check_tile, telemetry_finding_row, want_link,
};
use crate::host::LmStudioRequest;
use crate::theme::{self, ActivePalette as _};
use crate::ui::ai;
use crate::ui::charts::{ChartGroup, ChartHover, ChartRef, ChartSeries, RefKind, TimeChart};
use crate::ui::{self, ButtonKind, IconName, icon};

pub struct AnalysisPanel {
    hover: Entity<ChartHover>,
}

impl AnalysisPanel {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> AnalysisPanel {
        want_link(cx);
        AnalysisPanel { hover: ChartGroup::hover_for(cx) }
    }

    fn diagnose_telemetry(&self, assessment: TelemetryAssessment, window: &mut Window, cx: &mut Context<Self>) {
        let ai_cfg = ai::settings_config(cx);
        let prompt = build_telemetry_prompt(&assessment, &ai_cfg.lang, shared(cx).mask);
        let req = LmStudioRequest {
            base_url: ai_cfg.base_url,
            api_key: ai_cfg.api_key,
            model: ai_cfg.model,
            system: prompt.system,
            user: prompt.user,
            temperature: 0.2,
            max_tokens: 2048,
        };
        ai::open_analysis_dialog(t("telemetry.ai_title"), Some(assessment.summary), req, window, cx);
    }

    fn diagnose_mic_telemetry(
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

fn queue_status(ms: u32) -> Status {
    if ms >= QUALITY_QUEUE_BACKLOG_MS {
        Status::Bad
    } else if ms >= QUALITY_QUEUE_BACKLOG_MS / 2 {
        Status::Warn
    } else {
        Status::Good
    }
}

fn summary_rows(summary: &PerformanceSummary, cx: &gpui_kit::App) -> Vec<gpui_kit::Div> {
    use super::shared::row;

    let packet_status = if summary.packet_drops > 5 {
        Some(Status::Bad)
    } else if summary.packet_drops > 0 {
        Some(Status::Warn)
    } else {
        Some(Status::Good)
    };
    let queue_p95_status = summary.queue_wait_p95_ms.map(queue_status);
    let queue_max_status = summary.queue_wait_max_ms.map(queue_status);
    let encoder_status = (summary.encoder_dropped_frames > 0).then_some(Status::Warn);
    let capture_gap_status = summary.capture_gaps.filter(|&n| n > 0).map(|_| Status::Warn);
    let capture_lost_status = summary.capture_lost_ms.and_then(|ms| {
        if ms > 100.0 {
            Some(Status::Bad)
        } else if ms > 10.0 {
            Some(Status::Warn)
        } else {
            None
        }
    });
    let encoder_load_status = summary.peak_encoder_load_pct.map(|load| {
        if load > 80.0 {
            Status::Bad
        } else if load > 50.0 {
            Status::Warn
        } else {
            Status::Good
        }
    });
    let airtime_status = summary.peak_airtime_pct.filter(|&airtime| airtime > 80.0).map(|_| Status::Warn);

    vec![
        row(t("perf.packet_drops"), summary.packet_drops.to_string(), packet_status, None, cx),
        row(t("diag.analysis.packet_loss"), summary.packet_loss_pct.map_or(DASH.to_owned(), pct_text), None, None, cx),
        row(
            t("diag.analysis.queue_p95"),
            summary.queue_wait_p95_ms.map_or(DASH.to_owned(), |v| ms_text(v as f64)),
            queue_p95_status,
            None,
            cx,
        ),
        row(
            t("diag.analysis.queue_max"),
            summary.queue_wait_max_ms.map_or(DASH.to_owned(), |v| ms_text(v as f64)),
            queue_max_status,
            None,
            cx,
        ),
        row(t("perf.encoder_dropped_frames"), summary.encoder_dropped_frames.to_string(), encoder_status, None, cx),
        row(
            t("ui.diag.capture_gaps"),
            summary.capture_gaps.map_or(DASH.to_owned(), |v| v.to_string()),
            capture_gap_status,
            None,
            cx,
        ),
        row(
            t("perf.capture_lost"),
            summary.capture_lost_ms.map_or(DASH.to_owned(), capture_ms_text),
            capture_lost_status,
            None,
            cx,
        ),
        row(
            t("ui.diag.encode_load"),
            summary.peak_encoder_load_pct.map_or(DASH.to_owned(), pct_text),
            encoder_load_status,
            None,
            cx,
        ),
        row(t("quality.airtime"), summary.peak_airtime_pct.map_or(DASH.to_owned(), pct_text), airtime_status, None, cx),
    ]
}

impl Render for AnalysisPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link = Link::read(cx);
        let rate = link.rate;
        let fallback_rate_opt = (rate > 0).then_some(rate);
        let assessment = telemetry::assess(&link.samples, fallback_rate_opt);
        let has_telemetry = !link.samples.is_empty();
        let summary = performance_summary(&link.samples, Some(rate));
        let fallback_rate = rate;
        let encoder_drops: Vec<Option<f64>> =
            capture_drops_per_sample(&link.samples, rate).into_iter().map(Some).collect();
        let capture_lost = capture_lost_per_sample(&link.samples, rate);
        let packet_drops: Vec<Option<f64>> =
            drops_per_sample(&link.samples).into_iter().map(|n| Some(n as f64)).collect();
        let encoder_load = link.series(|s| s.encode.as_deref().map(|e| e.load * 100.0));
        let airtime = link.series(|s| (s.packets_per_second > 0.0).then_some(s.airtime * 100.0));
        let times = link.times.clone();
        let capture_format = move |v| if fallback_rate > 0 { capture_ms_text(v) } else { count_text(v) };
        let charts = vec![
            TimeChart::new(
                "analysis-queue-wait",
                t("ui.diag.queue_wait"),
                times.clone(),
                vec![ChartSeries::new(link.series(|s| s.queue_ms.map(f64::from)))],
                ms_text,
            )
            .min(0.0)
            .refs(vec![
                ChartRef { value: (QUALITY_QUEUE_BACKLOG_MS / 2) as f64, kind: RefKind::Limit },
                ChartRef { value: QUALITY_QUEUE_BACKLOG_MS as f64, kind: RefKind::Limit },
            ])
            .format_value(|v, _| ms_text(v)),
            TimeChart::new(
                "analysis-packet-drops",
                t("perf.packet_drops"),
                times.clone(),
                vec![ChartSeries::new(packet_drops)],
                count_text,
            )
            .min(0.0)
            .format_value(|v, _| count_text(v)),
            TimeChart::new(
                "analysis-capture-loss",
                t("diag.analysis.capture_timeline"),
                times.clone(),
                vec![
                    ChartSeries::labelled(t("quality.capture_dropped"), encoder_drops),
                    ChartSeries::labelled(t("ui.diag.capture_gaps"), capture_lost),
                ],
                capture_format,
            )
            .min(0.0)
            .format_value(move |v, _| capture_format(v)),
            TimeChart::new(
                "analysis-load",
                t("diag.analysis.load_timeline"),
                times,
                vec![
                    ChartSeries::labelled(t("ui.diag.encode_load"), encoder_load),
                    ChartSeries::labelled(t("quality.airtime"), airtime),
                ],
                pct_text,
            )
            .min(0.0)
            .max(Some(100.0))
            .refs(vec![ChartRef { value: 80.0, kind: RefKind::Limit }])
            .format_value(|v, _| pct_text(v)),
        ];

        let p = *cx.palette();
        let (health_icon, health_color, card_border) = if !has_telemetry {
            (IconName::Info, p.text_2, p.border)
        } else {
            match assessment.health {
                TelemetryHealth::Healthy => (IconName::CheckmarkCircle, p.good_text, p.good_line),
                TelemetryHealth::Degraded => (IconName::Warning, p.warn_text, p.warn_line),
                TelemetryHealth::AtRisk => (IconName::ErrorCircle, p.bad_text, p.bad_line),
            }
        };
        let ai_assessment = assessment.clone();
        let ai_button = ui::button("telemetry-ai-analyze", t("telemetry.ai_button"), ButtonKind::Default)
            .icon(icon(IconName::Beaker))
            .disabled(!has_telemetry)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.diagnose_telemetry(ai_assessment.clone(), window, cx);
            }));
        let telemetry_header = div()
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
                    .child(div().flex_none().text_color(health_color).child(icon(health_icon)))
                    .child(heading(t("telemetry.title")))
                    .when(has_telemetry, |d| {
                        let badge_label = t(assessment.health.badge_key());
                        d.child(
                            div()
                                .id("telemetry-health-badge")
                                .role(Role::Group)
                                .aria_label(badge_label.clone())
                                .px(theme::S2)
                                .py(px(2.))
                                .rounded(theme::RADIUS)
                                .bg(theme::mix(p.surface, health_color, 0.14))
                                .text_size(theme::FS_SMALL)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(health_color)
                                .child(ui::text(badge_label))
                                .test_support(),
                        )
                    }),
            )
            .child(ai_button);
        let pipeline_severe = assessment.findings.iter().any(|f| {
            f.severity == IssueSeverity::Bad
                && matches!(f.key, "telemetry.pipeline_discontinuous" | "telemetry.capture_lost_audio")
        });
        let coexistence_severe = assessment.findings.iter().any(|f| {
            f.severity == IssueSeverity::Bad
                && matches!(
                    f.key,
                    "telemetry.coexistence_airtime"
                        | "telemetry.coexistence_queue_backlog"
                        | "telemetry.coexistence_packet_loss"
                )
        });
        let telemetry_card = group(cx)
            .id("telemetry-card")
            .role(Role::Group)
            .aria_label(assessment.summary.clone())
            .border_color(card_border)
            .child(telemetry_header)
            .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::text(assessment.summary.clone())))
            .when(has_telemetry, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(theme::S2)
                        .child(telemetry_check_tile(
                            "telemetry-pipeline-status",
                            t("telemetry.check.pipeline"),
                            assessment.pipeline_discontinuous,
                            pipeline_severe,
                            cx,
                        ))
                        .child(telemetry_check_tile(
                            "telemetry-coexistence-status",
                            t("telemetry.check.coexistence"),
                            assessment.coexistence_issue,
                            coexistence_severe,
                            cx,
                        )),
                )
            })
            .when(!assessment.findings.is_empty(), |d| {
                d.child(
                    div()
                        .id("telemetry-findings")
                        .role(Role::Group)
                        .aria_label(t("telemetry.title"))
                        .flex()
                        .flex_col()
                        .gap(theme::S2)
                        .children(assessment.findings.iter().map(|f| telemetry_finding_row(f, cx)))
                        .test_support(),
                )
            })
            .test_support();

        let history_note = div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t("diag.analysis.caveat"));
        let summary_card = group(cx)
            .child(heading(t("diag.analysis.summary")))
            .child(div().mt(theme::S2).child(t("diag.analysis.window")))
            .child(div().mt(theme::S2).child(history_note));
        let summary_content = summary.as_ref().map_or_else(
            || div().mt(theme::S3).child(t("diag.analysis.no_data")),
            |summary| div().mt(theme::S3).child(rows(summary_rows(summary, cx))),
        );
        let summary_card = summary_card.child(summary_content);

        let performance_note =
            div().text_size(theme::FS_SMALL).text_color(p.text_3).child(t("diag.analysis.synced_charts"));

        let mic_card = assess_mic(&link.samples).map(|mic| {
            let mic_summary = mic_performance_summary(&link.samples);
            let (m_icon, m_color, m_border) = match mic.health {
                TelemetryHealth::Healthy => (IconName::CheckmarkCircle, p.good_text, p.good_line),
                TelemetryHealth::Degraded => (IconName::Warning, p.warn_text, p.warn_line),
                TelemetryHealth::AtRisk => (IconName::ErrorCircle, p.bad_text, p.bad_line),
            };
            let air_severe = mic.findings.iter().any(|f| {
                f.severity == IssueSeverity::Bad
                    && matches!(
                        f.key,
                        "mic.telemetry.air_loss"
                            | "mic.telemetry.plc"
                            | "mic.telemetry.jitter"
                            | "mic.telemetry.decode_errors"
                    )
            });
            let render_severe = mic
                .findings
                .iter()
                .any(|f| f.severity == IssueSeverity::Bad && matches!(f.key, "mic.telemetry.render_glitches"));
            let mic_ai = mic.clone();
            let mic_badge = t(mic.health.badge_key());
            let codec_pill = format!("{} {} kHz", voice_codec_name(&mic.codec), mic.rate / 1000);
            group(cx)
                .id("mic-telemetry-card")
                .role(Role::Group)
                .aria_label(mic.summary.clone())
                .border_color(m_border)
                .child(
                    div()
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
                                .child(div().flex_none().text_color(m_color).child(icon(m_icon)))
                                .child(heading(t("mic.telemetry.title")))
                                .child(
                                    div()
                                        .id("mic-telemetry-health-badge")
                                        .role(Role::Group)
                                        .aria_label(mic_badge.clone())
                                        .px(theme::S2)
                                        .py(px(2.))
                                        .rounded(theme::RADIUS)
                                        .bg(theme::mix(p.surface, m_color, 0.14))
                                        .text_size(theme::FS_SMALL)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(m_color)
                                        .child(ui::text(mic_badge))
                                        .test_support(),
                                )
                                .child(
                                    div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::text(codec_pill)),
                                ),
                        )
                        .child(
                            ui::button("mic-telemetry-ai-analyze", t("mic.telemetry.ai_button"), ButtonKind::Default)
                                .icon(icon(IconName::Beaker))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.diagnose_mic_telemetry(mic_ai.clone(), mic_summary.clone(), window, cx);
                                })),
                        ),
                )
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::text(mic.summary.clone())))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(theme::S2)
                        .child(telemetry_check_tile(
                            "mic-telemetry-air-status",
                            t("mic.telemetry.check.air"),
                            mic.air_jitter_issue,
                            air_severe,
                            cx,
                        ))
                        .child(telemetry_check_tile(
                            "mic-telemetry-render-status",
                            t("mic.telemetry.check.render"),
                            mic.render_signal_issue,
                            render_severe,
                            cx,
                        )),
                )
                .when(!mic.findings.is_empty(), |d| {
                    d.child(
                        div()
                            .id("mic-telemetry-findings")
                            .role(Role::Group)
                            .aria_label(t("mic.telemetry.title"))
                            .flex()
                            .flex_col()
                            .gap(theme::S2)
                            .children(mic.findings.iter().map(|f| telemetry_finding_row(f, cx)))
                            .test_support(),
                    )
                })
                .test_support()
        });

        div()
            .flex()
            .flex_col()
            .gap(theme::S4)
            .child(telemetry_card)
            .when_some(mic_card, |d, c| d.child(c))
            .child(summary_card)
            .child(performance_note)
            .child(link_charts(&link, &self.hover, charts))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;
    use ui_model::t;

    use super::*;
    use crate::host;
    use crate::testing::{Harness, snapshot};

    fn streaming_snapshot() -> serde_json::Value {
        let mut snap = snapshot();
        snap["stream"]["state"] = json!("streaming");
        snap
    }

    #[gpui_kit::test]
    fn telemetry_card_reports_health_findings_and_triggers_ai_diagnosis(cx: &mut TestAppContext) {
        let seen_user = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen_clone = seen_user.clone();
        let _guard = host::mock_lm_studio(
            None,
            Some(Box::new(move |req| {
                *seen_clone.lock().unwrap() = req.user.clone();
                Ok(host::LmStudioReply {
                    model: "qwen2.5-7b-instruct".into(),
                    content: "## Verdict\nPipeline discontinuity and 2.4 GHz congestion.".into(),
                })
            })),
        );

        let mut h = Harness::start(cx, streaming_snapshot());
        let (w, _) = h.open_sized(cx, (1000., 1200.), |window, cx| cx.new(|cx| AnalysisPanel::new(window, cx)));

        // Empty telemetry: summary says no telemetry yet, no status tiles or findings
        h.on(cx, w, |window, _| {
            assert_eq!(window.find("telemetry-card").label(), Some(t("telemetry.summary.none").as_str()));
            assert!(window.try_find("telemetry-health-badge").is_none());
            assert!(window.try_find("telemetry-findings").is_none());
        });

        // Push a baseline sample, then a degraded/at-risk sample with capture gaps and high airtime
        let zero_totals = json!({
            "packets": 0,
            "bytes": 0,
            "dropped": 0,
            "capture_frames": 0,
            "capture_dropped": 0,
            "capture_discontinuities": 0,
            "capture_lost": 0
        });
        h.event(
            cx,
            json!({
                "kind": "link",
                "value": {
                    "time_ms": 10000,
                    "afh_avoided": "",
                    "bytes_per_second": 120000.0,
                    "packets_per_second": 100.0,
                    "queue_depth": 1,
                    "queue_ms": 15,
                    "dropped": 0,
                    "capture_dropped": 0,
                    "capture_discontinuities": 0,
                    "capture_lost": 0,
                    "airtime": 0.30,
                    "source_rate": 48000,
                    "counters": {
                        "total": {
                            "packets": 1000,
                            "bytes": 0,
                            "dropped": 0,
                            "capture_frames": 1000,
                            "capture_dropped": 0,
                            "capture_discontinuities": 0,
                            "capture_lost": 0
                        },
                        "stream_start": zero_totals,
                        "stream_starts": 1
                    }
                }
            }),
        );
        h.event(
            cx,
            json!({
                "kind": "link",
                "value": {
                    "time_ms": 60000,
                    "afh_avoided": "",
                    "bytes_per_second": 120000.0,
                    "packets_per_second": 100.0,
                    "queue_depth": 10,
                    "queue_ms": 220,
                    "dropped": 0,
                    "capture_dropped": 0,
                    "capture_discontinuities": 12,
                    "capture_lost": 0,
                    "airtime": 0.90,
                    "source_rate": 48000,
                    "counters": {
                        "total": {
                            "packets": 2000,
                            "bytes": 0,
                            "dropped": 0,
                            "capture_frames": 2000,
                            "capture_dropped": 0,
                            "capture_discontinuities": 12,
                            "capture_lost": 0
                        },
                        "stream_start": zero_totals,
                        "stream_starts": 1
                    }
                }
            }),
        );

        h.on(cx, w, |window, _| {
            assert_eq!(window.find("telemetry-health-badge").label(), Some(t("telemetry.health.at_risk").as_str()));
            assert_eq!(
                window.find("telemetry-pipeline-status").label(),
                Some(format!("{}: {}", t("telemetry.check.pipeline"), t("telemetry.status.detected")).as_str())
            );
            assert_eq!(
                window.find("telemetry-coexistence-status").label(),
                Some(format!("{}: {}", t("telemetry.check.coexistence"), t("telemetry.status.detected")).as_str())
            );
            assert!(window.try_find("telemetry-findings").is_some());
            assert_eq!(
                window.find("telemetry.pipeline_discontinuous").label(),
                Some(t("telemetry.pipeline_discontinuous").as_str())
            );
            assert_eq!(
                window.find("telemetry.coexistence_airtime").label(),
                Some(t("telemetry.coexistence_airtime").as_str())
            );
        });

        // Clicking telemetry AI button calls build_telemetry_prompt and opens the AI dialog
        h.on(cx, w, |window, cx| window.click("telemetry-ai-analyze", cx));
        h.on(cx, w, |window, _| {
            assert_eq!(
                window.find("ai-analysis-result").label(),
                Some(t!("ai.model_used", "qwen2.5-7b-instruct").as_str())
            );
        });
        let sent = seen_user.lock().unwrap().clone();
        assert!(sent.contains("Overall health: at_risk"));
        assert!(sent.contains("Audio Pipeline Discontinuity"));
        assert!(sent.contains("Coexistence (2.4 GHz radio contention)"));
    }
}
