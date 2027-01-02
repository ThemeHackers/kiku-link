//! What the Diagnostics tabs share: the window-wide view state (masking, the
//! losses' Reset baseline, the core's clock, the shared radio's history), the
//! link samples of the radio, stream and capture tabs, their charts' common
//! time axis, and the losses card.

use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AsyncApp, BorrowAppContext as _, Context, Div, Entity, FontWeight, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, TestSupportExt as _, div, px,
};
use ipc::{
    CaptureState, DiagBundle, LeStreamInfo, LinkSample, Method, NearbyBtDevice, SharedRadioStatus, StreamState,
    StreamStatus, WifiAccessPoint, WirelessAudit,
};
use ui_model::heatmap::{RadarTracker, RoomHeatMap};
use ui_model::i18n::t;
use ui_model::linkstats::{LinkBaseline, LossStats, loss_stats, take_baseline};
use ui_model::logview::{core_time_of_day, next_epoch, time_of_day};
use ui_model::store::LINK_KEEP;
use ui_model::t;
use ui_model::telemetry::{IssueSeverity as TelemetryIssueSeverity, TelemetryFinding};
use ui_model::view::charts::Status;
use ui_model::view::diagnostics::{BandFilter, Finding, IssueSeverity, MicBaseline};
use ui_model::view::shared_radio::SharingHistory;

use crate::app;
use crate::core::{self, CoreEvent, WantKind};
use crate::theme::{self, ActivePalette as _};
use crate::ui::charts::{ChartGroup, ChartHover, TimeChart, chart_grid, status_text};
use crate::ui::{self, ButtonKind, IconName, icon};

// ---- Window-wide view state (kept while the window lives, so it is still
// there when the user comes back to the screen) ----------------------------

pub struct DiagShared {
    /// Mask Bluetooth addresses in the log and in every copy
    pub mask: bool,
    /// The link counters when Reset was pressed
    pub reset_base: Option<LinkBaseline>,
    /// The microphone counters when Reset was pressed on the Mic Stream tab
    pub mic_reset_base: Option<MicBaseline>,
    /// Without the core's clock: the wall clock (ms since 1970) at the
    /// core's time 0, estimated from live samples
    pub epoch: Option<i64>,
    last_core_time: i64,
    // The Diagnostics screen's
    /// The capture stopped last (file size, "show in Explorer")
    pub saved_capture: Option<CaptureState>,
    /// The diagnostic bundle saved last
    pub saved_bundle: Option<DiagBundle>,
    /// The bundle's HCI captures: off unless asked for (they hold Bluetooth
    /// addresses and device names, and most reports do not need them)
    pub with_hci: bool,
    // The channel map's
    /// The last Wi-Fi scan
    pub scan: Option<Vec<WifiAccessPoint>>,
    pub scan_error: Option<String>,
    /// The table's band: 2.4 GHz first, the only one Bluetooth shares
    pub band_filter: BandFilter,
    /// Local 2.4 GHz wireless receiver & hub interference audit
    pub wireless_audit: Option<WirelessAudit>,
    pub audit_error: Option<String>,
    /// Current step message while the audit is running (e.g. "Scanning USB...")
    pub audit_progress: Option<String>,
    /// Wall-clock ms when the current audit started, for elapsed-time display
    pub audit_started_ms: Option<i64>,
    // The Heat Map tab's
    /// Smoothed Bluetooth proximity radar tracker
    pub radar: RadarTracker,
    pub radar_error: Option<String>,
    pub radar_duration: u32,
    pub radar_scanning: bool,
    pub radar_auto_scan: bool,
    radar_auto_task: Option<Task<()>>,
    /// Walk-test room signal coverage heat map
    pub room_map: RoomHeatMap,
    /// One-shot tab jump requested before navigating to Diagnostics (e.g., Mic check)
    pub requested_tab: Option<&'static str>,
    // The Sharing tab's
    /// The shared radio's last two minutes of reports
    pub sharing: SharingHistory,
}

impl Default for DiagShared {
    fn default() -> Self {
        DiagShared {
            mask: true,
            reset_base: None,
            mic_reset_base: None,
            epoch: None,
            last_core_time: -1,
            saved_capture: None,
            saved_bundle: None,
            with_hci: false,
            scan: None,
            scan_error: None,
            band_filter: BandFilter::default(),
            wireless_audit: None,
            audit_error: None,
            audit_progress: None,
            audit_started_ms: None,
            radar: RadarTracker::default(),
            radar_error: None,
            radar_duration: 5,
            radar_scanning: false,
            radar_auto_scan: false,
            radar_auto_task: None,
            room_map: RoomHeatMap::default(),
            requested_tab: None,
            sharing: SharingHistory::default(),
        }
    }
}

impl Global for DiagShared {}

const RADAR_AUTO_SCAN_WAIT: Duration = Duration::from_secs(6);

/// Starts one proximity radar BLE survey (no-op if one is already running).
pub fn run_radar_scan(cx: &mut App) {
    if shared(cx).radar_scanning {
        return;
    }
    let seconds = shared(cx).radar_duration;
    update_shared(cx, |s| {
        s.radar_scanning = true;
        s.radar_error = None;
    });
    let task = app::request::<Vec<NearbyBtDevice>>(Method::DiagBtSurvey { seconds }, cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = task.await;
        cx.update(|cx| {
            update_shared(cx, |s| {
                s.radar_scanning = false;
                match result {
                    Ok(list) => s.radar.ingest(&list),
                    // A failed round says why and waits for the next one: the
                    // switch stays as the user set it (the adapter may come
                    // back, the radio may be free again)
                    Err(e) => s.radar_error = Some(app::error_text(&e)),
                }
            });
            if shared(cx).radar_auto_scan {
                schedule_radar_auto_scan(cx);
            }
        });
    })
    .detach();
}

/// Toggles continuous 6 s BLE proximity scanning across the whole window
/// (kept running even while switching Diagnostics tabs or other menus).
pub fn set_radar_auto_scan(on: bool, cx: &mut App) {
    let was_scanning = shared(cx).radar_scanning;
    update_shared(cx, |s| {
        s.radar_auto_scan = on;
        s.radar_auto_task = None;
    });
    if on && !was_scanning {
        run_radar_scan(cx);
    }
}

#[cfg(test)]
pub fn has_radar_auto_task(cx: &App) -> bool {
    shared(cx).radar_auto_task.is_some()
}

fn schedule_radar_auto_scan(cx: &mut App) {
    let task = cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(RADAR_AUTO_SCAN_WAIT).await;
        cx.update(|cx| {
            if shared(cx).radar_auto_scan && !shared(cx).radar_scanning {
                run_radar_scan(cx);
            }
        });
    });
    update_shared(cx, |s| s.radar_auto_task = Some(task));
}

static DEFAULT: LazyLock<DiagShared> = LazyLock::new(DiagShared::default);

/// The window-wide state
pub fn shared(cx: &App) -> &DiagShared {
    cx.try_global::<DiagShared>().unwrap_or(&DEFAULT)
}

/// Changes the window-wide state; the views observing it draw again
pub fn update_shared(cx: &mut App, f: impl FnOnce(&mut DiagShared)) {
    if !cx.has_global::<DiagShared>() {
        cx.set_global(DiagShared::default());
    }
    cx.update_global::<DiagShared, _>(|s, _| f(s));
}

/// Mask Bluetooth addresses in the log and in every copy
pub fn mask(cx: &App) -> bool {
    shared(cx).mask
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A live sample's core time: the estimate of the core's time 0 gets better
pub fn observe_core_time(time_ms: u64, cx: &mut App) {
    update_shared(cx, |s| {
        // The core's clock went back: a new core process
        if (time_ms as i64) + 1000 < s.last_core_time {
            s.epoch = None;
        }
        s.last_core_time = time_ms as i64;
        s.epoch = Some(next_epoch(s.epoch, time_ms, now_ms()));
    });
}

/// The shared radio's report: the Sharing tab's history moves on (the same
/// report again, the snapshot changing elsewhere, changes nothing)
pub fn record_sharing(status: Option<&SharedRadioStatus>, cx: &mut App) {
    let Some(status) = status else { return };
    let mut history = shared(cx).sharing.clone();
    if history.record(now_ms() as f64, status) {
        update_shared(cx, |s| s.sharing = history);
    }
}

/// A core time as the time of day (v1): from the core's clock, else from
/// the estimate, else as the core's uptime until the clock is known
pub fn time_text(ms: u64, cx: &App) -> String {
    if let Some(c) = app::core(cx).read(cx).snap().and_then(|s| s.clock_ms) {
        return core_time_of_day(ms, c);
    }
    match shared(cx).epoch {
        Some(e) => time_of_day(ms, e),
        None => ui_model::format::clock(ms),
    }
}

// ---- Link samples ----------------------------------------------------------

pub use ui_model::view::diagnostics::DASH;

/// The time the charts show: every sample the store keeps (4 a second)
pub const CHART_SPAN_MS: f64 = LINK_KEEP as f64 * 250.0;

/// Asks for the link samples while the view `cx` belongs to lives (the
/// calling tab is open), and draws it again as they come
pub fn want_link<V: 'static>(cx: &mut Context<V>) {
    core::want(WantKind::Link, cx);
    let core = app::core(cx);
    cx.subscribe(&core, |_, _, ev: &CoreEvent, cx| {
        if *ev == CoreEvent::Link {
            cx.notify();
        }
    })
    .detach();
    cx.observe(&core, |_, _, cx| cx.notify()).detach();
}

/// The link samples and the stream, read for one drawing
pub struct Link {
    pub samples: Vec<LinkSample>,
    pub times: Rc<[f64]>,
    pub stream: StreamStatus,
    pub developer: bool,
    pub signal_alert_enabled: bool,
    pub eq_enabled: bool,
    pub eq_preset: u32,
    /// Capture drops in ms after the stream stopped: the last known rate
    pub rate: u32,
    reset: Option<LinkBaseline>,
}

impl Link {
    pub fn read(cx: &App) -> Link {
        let core = app::core(cx).read(cx);
        let samples: Vec<LinkSample> = core.store.link().iter().cloned().collect();
        let times: Rc<[f64]> = samples.iter().map(|s| s.time_ms as f64).collect();
        let (stream, developer, signal_alert_enabled, eq_enabled, eq_preset) = core
            .snap()
            .map(|s| {
                (
                    s.stream.clone(),
                    s.settings.developer_mode,
                    s.settings.signal_alert_enabled,
                    s.settings.eq_enabled,
                    s.settings.eq_preset,
                )
            })
            .unwrap_or_default();
        let rate = samples
            .iter()
            .rev()
            .find_map(|s| s.source_rate.filter(|&r| r != 0))
            .or_else(|| stream.info.as_ref().map(|i| i.source_sample_rate))
            .unwrap_or(0);
        Link {
            samples,
            times,
            stream,
            developer,
            signal_alert_enabled,
            eq_enabled,
            eq_preset,
            rate,
            reset: shared(cx).reset_base,
        }
    }

    pub fn streaming(&self) -> bool {
        self.stream.state == StreamState::Streaming
    }

    pub fn last(&self) -> Option<&LinkSample> {
        self.samples.last()
    }

    /// The last sample while streaming
    pub fn live(&self) -> Option<&LinkSample> {
        self.last().filter(|_| self.streaming())
    }

    /// The last sample while packets go out (the "last second" rows)
    pub fn sending(&self) -> Option<&LinkSample> {
        self.live().filter(|s| s.packets_per_second > 0.0)
    }

    /// LE Audio: the stream that was set up
    pub fn le(&self) -> Option<&LeStreamInfo> {
        self.stream.info.as_ref().and_then(|i| i.le.as_ref()).filter(|_| self.streaming())
    }

    /// Losses since the stream started or since Reset
    pub fn loss(&self) -> Option<LossStats> {
        self.last().and_then(|s| loss_stats(s, self.reset.as_ref(), Some(self.rate)))
    }

    /// One value per sample
    pub fn series(&self, pick: impl Fn(&LinkSample) -> Option<f64>) -> Vec<Option<f64>> {
        self.samples.iter().map(pick).collect()
    }
}

/// The charts of a tab: one time axis, one hover cursor
pub fn link_charts(link: &Link, hover: &Entity<ChartHover>, charts: Vec<TimeChart>) -> Div {
    let group = ChartGroup::new(link.last().map(|s| s.time_ms as f64), CHART_SPAN_MS, hover.clone());
    chart_grid(charts.into_iter().map(|c| c.group(&group)).collect())
}

pub fn not_streaming(link: &Link, cx: &App) -> Option<Div> {
    (!link.streaming()).then(|| ui::muted(t("quality.not_streaming"), cx))
}

/// A label and its value (`.lq-row`), the value in a status colour, with
/// something under it (a gauge)
pub fn row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    status: Option<Status>,
    under: Option<AnyElement>,
    cx: &App,
) -> Div {
    let p = cx.palette();
    div()
        .flex()
        .items_start()
        .gap(theme::S3)
        .child(
            div()
                .w(gpui_kit::relative(0.4))
                .min_w(px(128.))
                .flex_none()
                .pt(px(2.))
                .text_size(theme::FS_SMALL)
                .text_color(p.text_2)
                .child(label.into()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::S1)
                .text_color(status.map_or(p.text, |s| status_text(s, p)))
                .child(value.into())
                .children(under),
        )
}

/// The rows of a card (`.lq-rows`)
pub fn rows(children: impl IntoIterator<Item = Div>) -> Div {
    div().flex().flex_col().gap(theme::S2).children(children)
}

/// A card of rows (`.card.lq-group`)
pub fn group(cx: &App) -> Div {
    ui::card(cx).pt(theme::S3)
}

/// A card's heading (`.lq-group h2`)
pub fn heading(text: impl Into<SharedString>) -> Div {
    div().min_w_0().text_size(theme::FS_BODY).font_weight(FontWeight::SEMIBOLD).child(text.into())
}

/// The cards of a tab side by side, wrapping (`.lq-groups`: at least 22rem each)
pub fn groups(cards: impl IntoIterator<Item = Div>) -> Div {
    div().flex().flex_wrap().items_start().gap(theme::S4).children(
        cards.into_iter().map(|c| div().flex_grow(1.).flex_shrink(1.).flex_basis(px(352.)).min_w(px(300.)).child(c)),
    )
}

/// Losses since the stream started or since Reset (one baseline for every tab)
pub fn loss_card(
    link: &Link,
    id: &'static str,
    rows_of: impl FnOnce(&LossStats) -> Vec<Div>,
    fallback: Vec<Div>,
    hint: Option<String>,
    cx: &App,
) -> Div {
    let loss = link.loss();
    let title = match (&loss, shared(cx).reset_base) {
        (Some(l), Some(base)) if l.since_reset => t!("ui.diag.loss_since_reset", time_text(base.time_ms, cx)),
        _ => t("ui.diag.loss_since_stream"),
    };
    let last = link.last().cloned();
    let reset = ui::button(id, t("quality.reset"), ButtonKind::Subtle)
        .icon(icon(IconName::ArrowReset))
        .disabled(last.as_ref().is_none_or(|s| s.counters.is_none()))
        .on_click(move |_, _, cx| {
            let base = take_baseline(last.as_ref());
            update_shared(cx, |s| s.reset_base = base);
        });
    group(cx)
        .child(div().flex().justify_between().items_center().gap(theme::S3).child(heading(title)).child(reset))
        .child(rows(match &loss {
            Some(l) => rows_of(l),
            None => fallback,
        }))
        .when_some(hint, |d, h| d.child(ui::hint(h, cx)))
}

/// Renders a performance score finding card row shared between the live
/// diagnostics card and the Mic Stream score card.
pub(super) fn finding_row(f: &Finding, cx: &App) -> impl IntoElement {
    let p = *cx.palette();
    let (row_icon, title_color, border_color, badge_text) = match f.severity {
        IssueSeverity::Bad => (IconName::ErrorCircle, p.bad_text, p.bad_line, t!("perf.penalty", f.penalty())),
        IssueSeverity::Warn => (IconName::Warning, p.warn_text, p.warn_line, t!("perf.penalty", f.penalty())),
        IssueSeverity::Info => (IconName::Info, p.text_2, p.border, t("perf.info_badge")),
    };
    let badge_bg = if f.penalty() > 0 { theme::mix(p.surface_2, title_color, 0.16) } else { p.surface_3 };
    div()
        .flex()
        .flex_col()
        .gap(theme::S1)
        .px(theme::S3)
        .py(theme::S2)
        .bg(p.surface_2)
        .border_1()
        .border_color(border_color)
        .rounded(theme::RADIUS)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(theme::S3)
                .gap_y(theme::S1)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(theme::S2)
                        .min_w_0()
                        .child(div().flex_none().text_color(title_color).child(icon(row_icon).small()))
                        .child(
                            div()
                                .text_size(theme::FS_SMALL)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(title_color)
                                .child(ui::text(t(f.key))),
                        )
                        .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::mono(f.value.clone()))),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(theme::RADIUS)
                        .bg(badge_bg)
                        .text_size(theme::FS_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(title_color)
                        .child(ui::text(badge_text)),
                ),
        )
        .child(
            div()
                .id(f.cause_key)
                .role(Role::Group)
                .aria_label(t(f.cause_key))
                .min_w_0()
                .text_size(theme::FS_SMALL)
                .text_color(if f.penalty() > 0 { p.text_2 } else { p.text_3 })
                .child(ui::text(t(f.cause_key)))
                .test_support(),
        )
}

/// Compact pass/detected status tile shared by Telemetry Health cards.
pub(super) fn telemetry_check_tile(
    id: &'static str,
    label: String,
    detected: bool,
    severe: bool,
    cx: &App,
) -> impl IntoElement {
    let p = *cx.palette();
    let (status_key, status_icon, color, border) = if detected {
        if severe {
            ("telemetry.status.detected", IconName::ErrorCircle, p.bad_text, p.bad_line)
        } else {
            ("telemetry.status.detected", IconName::Warning, p.warn_text, p.warn_line)
        }
    } else {
        ("telemetry.status.clear", IconName::CheckmarkCircle, p.good_text, p.border)
    };
    let status = t(status_key);
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(format!("{label}: {status}"))
        .flex_1()
        .min_w(px(200.))
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::S2)
        .px(theme::S3)
        .py(theme::S2)
        .bg(p.surface_2)
        .border_1()
        .border_color(border)
        .rounded(theme::RADIUS)
        .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::text(label)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::S1)
                .text_size(theme::FS_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(div().flex_none().child(icon(status_icon).small()))
                .child(ui::text(status)),
        )
        .test_support()
}

/// Telemetry finding row with cause and actionable remediation hint.
pub(super) fn telemetry_finding_row(f: &TelemetryFinding, cx: &App) -> impl IntoElement {
    let p = *cx.palette();
    let (row_icon, title_color, border_color, badge_key) = match f.severity {
        TelemetryIssueSeverity::Bad => (IconName::ErrorCircle, p.bad_text, p.bad_line, "telemetry.severity.bad"),
        TelemetryIssueSeverity::Warn => (IconName::Warning, p.warn_text, p.warn_line, "telemetry.severity.warn"),
    };
    let badge_bg = theme::mix(p.surface_2, title_color, 0.16);
    div()
        .id(f.key)
        .role(Role::Group)
        .aria_label(t(f.key))
        .flex()
        .flex_col()
        .gap(theme::S1)
        .px(theme::S3)
        .py(theme::S2)
        .bg(p.surface_2)
        .border_1()
        .border_color(border_color)
        .rounded(theme::RADIUS)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(theme::S3)
                .gap_y(theme::S1)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(theme::S2)
                        .min_w_0()
                        .child(div().flex_none().text_color(title_color).child(icon(row_icon).small()))
                        .child(
                            div()
                                .text_size(theme::FS_SMALL)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(title_color)
                                .child(ui::text(t(f.key))),
                        )
                        .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::mono(f.value.clone()))),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(theme::RADIUS)
                        .bg(badge_bg)
                        .text_size(theme::FS_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(title_color)
                        .child(ui::text(t(badge_key))),
                ),
        )
        .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(ui::text(t(f.cause_key))))
        .child(div().text_size(theme::FS_SMALL).text_color(p.text_3).child(ui::text(t(f.fix_key))))
        .test_support()
}
