//! A synchronized view of recent stream health, with per-minute summary stats.

use gpui_kit::{Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use ui_model::i18n::t;
use ui_model::linkstats::drops_per_sample;
use ui_model::series::{capture_drops_per_sample, capture_lost_per_sample};
use ui_model::view::charts::Status;
use ui_model::view::diagnostics::{
    PerformanceSummary, capture_ms_text, count_text, ms_text, pct_text, performance_summary,
};
use ui_model::view::stream::QUALITY_QUEUE_BACKLOG_MS;

use super::shared::{DASH, Link, group, heading, link_charts, rows, want_link};
use crate::theme::{self, ActivePalette as _};
use crate::ui::charts::{ChartGroup, ChartHover, ChartRef, ChartSeries, RefKind, TimeChart};

pub struct AnalysisPanel {
    hover: Entity<ChartHover>,
}

impl AnalysisPanel {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> AnalysisPanel {
        want_link(cx);
        AnalysisPanel { hover: ChartGroup::hover_for(cx) }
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

        let history_note =
            div().text_size(theme::FS_SMALL).text_color(cx.palette().text_2).child(t("diag.analysis.caveat"));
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
            div().text_size(theme::FS_SMALL).text_color(cx.palette().text_3).child(t("diag.analysis.synced_charts"));

        div().flex().flex_col().gap(theme::S4).child(summary_card).child(performance_note).child(link_charts(
            &link,
            &self.hover,
            charts,
        ))
    }
}
