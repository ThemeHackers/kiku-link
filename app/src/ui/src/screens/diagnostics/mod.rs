//! Diagnostics: live graphs of the stream, the radio and the audio capture
//! (an LE Audio stream's ISO counters on the stream tab), the headset
//! microphone test, the eleven-step connection flow, the log with level,
//! text and attempt filters, HCI capture, "copy diagnostic info", verbose
//! logging, the diagnostic bundle (one .zip of logs, captures and crash
//! reports for a report). The receiver test is on the Developer screen. Each
//! tab is its own file here, and its own view: made when the tab is chosen
//! and dropped when another is, so what it asks the core for ends with it.

pub mod analysis_panel;
pub mod capture_panel;
pub mod channel_map;
pub mod flow_panel;
pub mod heatmap_panel;
pub mod log_panel;
pub mod mic_panel;
pub mod radio_panel;
pub mod receiving_panel;
pub mod shared;
pub mod sharing_panel;
pub mod stream_panel;

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, AsyncApp, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, WeakEntity, Window, div, px,
};
use ipc::{CaptureState, DiagBundle, DiagBundleParams, DiagInfo, DiagInfoParams, LogLine, Method};
use ui_model::ai::{DiagAiContext, build_diagnostics_prompt};
use ui_model::i18n::t;
use ui_model::links::{BugReport, base_name};
use ui_model::linkstats::format_bytes;
use ui_model::t;
use ui_model::view::charts::Status;
use ui_model::view::diagnostics::{
    DASH, Finding, GITHUB_ATTACHMENT_LIMIT, IpcPing, IssueSeverity, PerformanceBreakdown, VerboseChoice,
    analyze_performance, performance_breakdown, ping_text, verbose_choice, verbose_help, verbose_level,
};
use ui_model::view::receiving::receiving_shown;
use ui_model::view::shared_radio::sharing_tab_shown;
use ui_model::view::stream::bug_report_for;

use self::analysis_panel::AnalysisPanel;
use self::capture_panel::CapturePanel;
use self::flow_panel::{FlowPanel, OnJump};
use self::heatmap_panel::HeatMapPanel;
use self::log_panel::{JUMP_WAIT, LogPanel, LogView};
use self::mic_panel::MicPanel;
use self::radio_panel::RadioPanel;
use self::receiving_panel::ReceivingPanel;
use self::shared::{DiagShared, observe_core_time, record_sharing, shared, update_shared};
use self::sharing_panel::SharingPanel;
use self::stream_panel::StreamPanel;
use crate::app::{self, NoticeKind};
use crate::core::{self, Core, CoreEvent, WantKind};
use crate::host::{self, LmStudioRequest};
use crate::theme::{self, ActivePalette as _};
use crate::ui::ai;
use crate::ui::dialog::{self, Question};
use crate::ui::{self, BannerKind, ButtonKind, Choice, IconName, icon};

/// How often the page pings the core: end to end, through the real pipe
const PING_EVERY: Duration = Duration::from_secs(1);

/// The Welcome feature of [`Method::AppPing`] (a newer core's)
const APP_PING: &str = "app_ping";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Stream,
    Analysis,
    Radio,
    HeatMap,
    /// Developer mode, while sharing is on (Adapter > Share with Windows)
    Sharing,
    /// Developer mode, while the A2DP sink tool is on
    Receiving,
    Capture,
    Mic,
    Flow,
    Log,
}

pub struct Diagnostics {
    core: Entity<Core>,
    tab: Tab,
    /// The chosen tab's view
    panel: AnyView,
    cap_busy: bool,
    bundle_busy: bool,
    reporting: bool,
    log_view: Entity<LogView>,
    connected: bool,
    /// The IPC round trips measured while this screen is open
    ipc_ping: IpcPing,
    jump_wait: Option<Task<()>>,
}

impl Diagnostics {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Diagnostics {
        if !cx.has_global::<DiagShared>() {
            cx.set_global(DiagShared::default());
        }
        let core = app::core(cx);
        cx.observe_global::<DiagShared>(|_, cx| cx.notify()).detach();
        cx.observe_in(&core, window, |this, core, window, cx| {
            let c = core.read(cx);
            // The adapters' own addresses: <adapter> in masked copies
            if let Some(s) = c.snap() {
                ui_model::format::know_adapters(s.adapter.adapters.iter().map(|a| a.address.as_deref()));
            }
            let connected = c.connected();
            let receiving = c.snap().is_some_and(receiving_shown);
            let (sharing, status) = c
                .snap()
                .map(|s| {
                    (sharing_tab_shown(&s.settings, s.adapter.shared_radio.as_ref()), s.adapter.shared_radio.clone())
                })
                .unwrap_or_default();
            if this.connected && !connected {
                update_shared(cx, |s| s.epoch = None);
            }
            this.connected = connected;
            // The shared radio's report (once a second): the Sharing tab's
            // history, kept while the tab is not shown; the tab goes with sharing
            record_sharing(status.as_ref(), cx);
            if (this.tab == Tab::Sharing && !sharing) || (this.tab == Tab::Receiving && !receiving) {
                this.select(Tab::Stream, window, cx);
            }
            cx.notify();
        })
        .detach();
        // Live samples while the screen is open: the clock for the time of
        // day, and the link history; info lines so a step's line is there to jump to
        core::want(WantKind::Link, cx);
        core::want(WantKind::Logs(ipc::LogLevel::Info), cx);
        cx.subscribe(&core, |_, core, ev: &CoreEvent, cx| {
            if *ev == CoreEvent::Link
                && let Some(last) = core.read(cx).store.link().back()
            {
                let time = last.time_ms;
                observe_core_time(time, cx);
            }
        })
        .detach();
        if let Some(s) = core.read(cx).snap() {
            ui_model::format::know_adapters(s.adapter.adapters.iter().map(|a| a.address.as_deref()));
        }
        let (sharing, status) = core
            .read(cx)
            .snap()
            .map(|s| (sharing_tab_shown(&s.settings, s.adapter.shared_radio.as_ref()), s.adapter.shared_radio.clone()))
            .unwrap_or_default();
        record_sharing(status.as_ref(), cx);
        let connected = core.read(cx).connected();
        let log_view = cx.new(|_| LogView::default());
        let panel = cx.new(|cx| StreamPanel::new(window, cx)).into();
        #[cfg_attr(not(debug_assertions), allow(unused_mut))]
        let mut this = Diagnostics {
            core,
            tab: Tab::Stream,
            panel,
            cap_busy: false,
            bundle_busy: false,
            reporting: false,
            log_view,
            connected,
            ipc_ping: IpcPing::default(),
            jump_wait: None,
        };
        // For looking at one screen (demo env var or one-shot jump like Mic Check): open another tab first
        let requested = shared(cx).requested_tab;
        if requested.is_some() {
            update_shared(cx, |s| s.requested_tab = None);
        }
        if let Some(name) = requested.map(str::to_owned).or_else(crate::demo::diag_tab) {
            let tab = match name.as_str() {
                "analysis" => Tab::Analysis,
                "radio" => Tab::Radio,
                "heatmap" => Tab::HeatMap,
                "sharing" if sharing => Tab::Sharing,
                "receiving" => Tab::Receiving,
                "capture" => Tab::Capture,
                "mic" => Tab::Mic,
                "flow" => Tab::Flow,
                "log" => Tab::Log,
                _ => Tab::Stream,
            };
            this.select(tab, window, cx);
        }
        this.start_ping(cx);
        this
    }

    /// Measures the IPC round trip from this window to the core while the
    /// screen is open: the answer to app.ping comes back through the real
    /// pipe, the UI host and this window's executor
    fn start_ping(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                match this.update(cx, |_, cx| {
                    let core = app::core(cx);
                    let core = core.read(cx);
                    core.connected() && core.supports(APP_PING)
                }) {
                    Ok(true) => {}
                    // An older core: nothing to measure until it restarts
                    Ok(false) => {
                        cx.background_executor().timer(PING_EVERY).await;
                        continue;
                    }
                    Err(_) => break,
                }
                let started = Instant::now();
                let Ok(task) = this.update(cx, |_, cx| app::request::<serde_json::Value>(Method::AppPing, cx)) else {
                    // The screen closed
                    break;
                };
                let answered = task.await.is_ok();
                let us = started.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                let updated = this.update(cx, |this, cx| {
                    if answered {
                        this.ipc_ping.record(us);
                    } else {
                        this.ipc_ping.failed();
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
                cx.background_executor().timer(PING_EVERY).await;
            }
        })
        .detach();
    }

    /// Opens a tab: its view is made now, the last one's dropped
    fn select(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == self.tab {
            return;
        }
        self.tab = tab;
        self.panel = match tab {
            Tab::Stream => cx.new(|cx| StreamPanel::new(window, cx)).into(),
            Tab::Analysis => cx.new(|cx| AnalysisPanel::new(window, cx)).into(),
            Tab::Radio => cx.new(|cx| RadioPanel::new(window, cx)).into(),
            Tab::HeatMap => cx.new(|cx| HeatMapPanel::new(window, cx)).into(),
            Tab::Sharing => cx.new(|cx| SharingPanel::new(window, cx)).into(),
            Tab::Receiving => cx.new(|cx| ReceivingPanel::new(window, cx)).into(),
            Tab::Capture => cx.new(|cx| CapturePanel::new(window, cx)).into(),
            Tab::Mic => cx.new(|cx| MicPanel::new(window, cx)).into(),
            Tab::Flow => {
                let this = cx.entity().downgrade();
                let on_jump: OnJump = Rc::new(move |seq, window, cx| {
                    let _ = this.update(cx, |this, cx| this.jump_to(seq, window, cx));
                });
                cx.new(|cx| FlowPanel::new(on_jump, window, cx)).into()
            }
            Tab::Log => {
                let view = self.log_view.clone();
                cx.new(|cx| LogPanel::new(view, window, cx)).into()
            }
        };
        cx.notify();
    }

    fn toggle_capture(&mut self, cx: &mut Context<Self>) {
        let running = self.core.read(cx).snap().and_then(|s| s.capture.clone());
        self.cap_busy = true;
        cx.notify();
        if running.is_none() {
            update_shared(cx, |s| s.saved_capture = None);
        }
        let stop = running.is_some();
        let task = if stop {
            app::request::<Option<CaptureState>>(Method::DiagCaptureStop, cx)
        } else {
            let start = app::request::<serde_json::Value>(Method::DiagCaptureStart, cx);
            cx.background_spawn(async move { start.await.map(|_| None) })
        };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.cap_busy = false;
                match result {
                    Ok(done) if stop => {
                        if let Some(done) = done.or(running) {
                            app::notify(
                                t!("ui.diag.capture_saved", format!("{} ({})", done.path, format_bytes(done.bytes))),
                                NoticeKind::Info,
                                cx,
                            );
                            update_shared(cx, |s| s.saved_capture = Some(done));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => app::notify(t!("debug.capture_failed", app::error_text(&e)), NoticeKind::Error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_info(cx: &mut App) {
        let task = app::request::<DiagInfo>(Method::DiagInfo(Some(DiagInfoParams { mask: Some(shared(cx).mask) })), cx);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let result = task.await;
            cx.update(|cx| match result {
                Ok(info) => {
                    host::copy_text(info.text, cx);
                    app::notify(t("ui.diag.copied"), NoticeKind::Info, cx);
                }
                Err(e) => app::notify(app::error_text(&e), NoticeKind::Error, cx),
            });
        })
        .detach();
    }

    fn analyze_with_ai(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (tab_id, tab_key) = match self.tab {
            Tab::Stream => ("stream", "quality.section_stream"),
            Tab::Analysis => ("analysis", "ui.diag.tab_analysis"),
            Tab::Radio => ("radio", "ui.diag.tab_radio"),
            Tab::HeatMap => ("heatmap", "ui.diag.tab_heatmap"),
            Tab::Sharing => ("sharing", "ui.diag.tab_sharing"),
            Tab::Receiving => ("receiving", "ui.diag.tab_receiving"),
            Tab::Capture => ("capture", "ui.diag.tab_capture"),
            Tab::Mic => ("mic", "ui.diag.tab_mic"),
            Tab::Flow => ("flow", "dbgc.section_flow"),
            Tab::Log => ("log", "dbgc.section_log"),
        };
        let ai_cfg = ai::settings_config(cx);
        let link = self::shared::Link::read(cx);
        let (adapter, afh_policy, live_audit, logs, flow) = {
            let core = self.core.read(cx);
            let adapter = core.snap().and_then(|s| s.adapter.active.clone());
            let afh = core.snap().map(|s| s.settings.afh.clone()).unwrap_or_else(|| "auto".into());
            let live_audit = core.snap().and_then(|s| s.wireless_audit.clone());
            let logs: Vec<LogLine> = core.store.logs().iter().cloned().collect();
            let flow = core.flow.clone();
            (adapter, afh, live_audit, logs, flow)
        };
        let s = shared(cx);
        let prompt = build_diagnostics_prompt(
            &DiagAiContext {
                active_tab: tab_id,
                stream: &link.stream,
                adapter: adapter.as_ref(),
                afh_policy: &afh_policy,
                link_samples: &link.samples,
                fallback_rate: (link.rate > 0).then_some(link.rate),
                wifi_aps: s.scan.as_deref(),
                wireless_audit: live_audit.as_ref().or(s.wireless_audit.as_ref()),
                radar: &s.radar,
                room_map: &s.room_map,
                flow: flow.as_ref(),
                logs: &logs,
                mask: s.mask,
            },
            &ai_cfg.lang,
        );
        let req = LmStudioRequest {
            base_url: ai_cfg.base_url,
            api_key: ai_cfg.api_key,
            model: ai_cfg.model,
            system: prompt.system,
            user: prompt.user,
            // Root-cause analysis: keep sampling low and give the longer,
            // evidence-per-section answer room to finish
            temperature: 0.2,
            max_tokens: 2048,
        };
        ai::open_analysis_dialog(t("ai.diag_title"), Some(t!("ai.diag_subtitle", t(tab_key))), req, window, cx);
    }

    fn change_verbose(v: VerboseChoice, cx: &mut App) {
        app::send(Method::DiagSetVerbose { level: verbose_level(v) }, cx);
    }

    /// -> whether it was saved (the dialog then closes; it stays after a failure)
    fn save_bundle(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        self.bundle_busy = true;
        cx.notify();
        let s = shared(cx);
        let params = DiagBundleParams { mask: Some(s.mask), hci: Some(s.with_hci) };
        let task = app::request::<DiagBundle>(Method::DiagBundle(Some(params)), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = task.await;
            let saved = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                this.bundle_busy = false;
                match result {
                    Ok(b) => update_shared(cx, |s| s.saved_bundle = Some(b)),
                    Err(e) => app::notify(t!("ui.diag.bundle_failed", app::error_text(&e)), NoticeKind::Error, cx),
                }
                cx.notify();
            });
            saved
        })
    }

    /// The bundle's options first: no bundle until Save in the dialog
    fn ask_bundle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let busy = dialog::busy_state(cx);
        dialog::ask_run(
            |_, _| Question::new(t("ui.diag.bundle")).confirm(t("ui.diag.bundle_save")),
            busy,
            |_, cx| {
                let s = shared(cx);
                let (hci, mask) = (s.with_hci, s.mask);
                let p = cx.palette();
                let hint = |key: &str| {
                    div().ml(px(28.)).mb(theme::S2).text_size(theme::FS_SMALL).text_color(p.text_2).child(t(key))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S3)
                    .child(div().child(t("ui.diag.bundle_dialog_text")))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::S1)
                            .child(ui::check("bundle-hci", t("ui.diag.bundle_hci"), hci, false, |v, window, cx| {
                                let v = *v;
                                update_shared(cx, |s| s.with_hci = v);
                                window.refresh();
                            }))
                            .child(hint("ui.diag.bundle_hci_hint"))
                            .child(ui::check("bundle-mask", t("dbgc.mask"), mask, false, |v, window, cx| {
                                let v = *v;
                                update_shared(cx, |s| s.mask = v);
                                window.refresh();
                            }))
                            .child(hint("ui.diag.bundle_mask_hint")),
                    )
                    .into_any_element()
            },
            move |_, cx| this.update(cx, |this, cx| this.save_bundle(cx)).unwrap_or_else(|_| Task::ready(false)),
            window,
            cx,
        );
    }

    /// A prefilled GitHub issue in the browser, the bundle shown in Explorer
    /// to drag into it, the diagnostic info on the clipboard (a report is
    /// public: addresses masked)
    fn report(&mut self, b: DiagBundle, cx: &mut Context<Self>) {
        self.reporting = true;
        cx.notify();
        let task = app::request::<DiagInfo>(Method::DiagInfo(Some(DiagInfoParams { mask: Some(true) })), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.reporting = false;
                match result {
                    Ok(info) => {
                        let snap = this.core.read(cx).snap().cloned();
                        if let Some(snap) = snap {
                            let extra = BugReport { bundle: Some(base_name(&b.path).to_owned()), ..Default::default() }
                                .with_facts(info.facts.as_ref());
                            let url = bug_report_for(&snap, &info.text, extra);
                            host::reveal_path(&b.path, cx);
                            host::open_url(&url, cx);
                            // Only a convenience: the issue has the text already (when it fit)
                            host::copy_text(info.text, cx);
                            app::notify(t("ui.diag.report_opened"), NoticeKind::Info, cx);
                        }
                    }
                    Err(e) => app::notify(app::error_text(&e), NoticeKind::Error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn jump_to(&mut self, seq: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.log_view.update(cx, |v, cx| {
            v.jump = Some(seq);
            cx.notify();
        });
        self.select(Tab::Log, window, cx);
        let view = self.log_view.clone();
        self.jump_wait = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor().timer(JUMP_WAIT).await;
            cx.update(|cx| {
                if view.read(cx).jump != Some(seq) {
                    return;
                }
                view.update(cx, |v, cx| {
                    v.jump = None;
                    cx.notify();
                });
                app::notify(t("ui.diag.line_gone"), NoticeKind::Error, cx);
            });
        }));
    }

    /// The live performance score card: score, point deductions, and what caused
    /// the score to drop below 100% (or why there is no score yet)
    fn analysis_card(
        &self,
        analysis: Option<PerformanceBreakdown>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let Some(breakdown) = analysis else {
            return ui::card(cx)
                .id("perf-card")
                .role(Role::Group)
                .aria_label(t("perf.not_streaming"))
                .py(theme::S3)
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_3).child(ui::text(t("perf.not_streaming"))))
                .test_support()
                .into_any_element();
        };

        let (score_icon, score_color, card_border) = match breakdown.status {
            Status::Good => (IconName::CheckmarkCircle, p.good_text, p.border),
            Status::Warn => (IconName::Warning, p.warn_text, p.warn_line),
            Status::Bad => (IconName::ErrorCircle, p.bad_text, p.bad_line),
        };

        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(theme::S2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .text_color(score_color)
                    .child(div().flex_none().child(icon(score_icon)))
                    .child(
                        div()
                            .text_size(theme::FS_BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ui::text(t!("perf.score", breakdown.score))),
                    ),
            )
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
            });

        let finding_row = |f: &Finding| {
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
                                .child(
                                    div()
                                        .text_size(theme::FS_SMALL)
                                        .text_color(p.text_2)
                                        .child(ui::mono(f.value.clone())),
                                ),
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
        };

        let mut card = ui::card(cx)
            .id("perf-card")
            .role(Role::Group)
            .aria_label(t!("perf.score", breakdown.score))
            .py(theme::S3)
            .border_color(card_border)
            .child(header);
        if !breakdown.issues.is_empty() {
            card = card.child(
                div()
                    .id("perf-reasons")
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
                    .children(breakdown.issues.iter().map(finding_row))
                    .test_support(),
            );
        }
        if !breakdown.notes.is_empty() {
            card = card.child(
                div()
                    .id("perf-notes")
                    .role(Role::Group)
                    .aria_label(t("perf.notes_heading"))
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .child(
                        div().text_size(theme::FS_SMALL).text_color(p.text_3).child(ui::text(t("perf.notes_heading"))),
                    )
                    .children(breakdown.notes.iter().map(finding_row))
                    .test_support(),
            );
        }
        card.test_support().into_any_element()
    }

    /// The end-to-end IPC ping: the last round trip and the spread of the
    /// ones before it
    fn ping_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.core.read(cx).connected() || !self.core.read(cx).supports(APP_PING) {
            return None;
        }
        let figure = |id: &'static str, us: Option<u32>| {
            let text = us.map_or_else(|| DASH.to_owned(), ping_text);
            div().id(id).role(Role::Group).aria_label(text.clone()).child(ui::mono(text)).test_support()
        };
        Some(
            ui::section(t("ui.diag.ipc_ping"), None, cx)
                .id("ipc-ping")
                .role(Role::Group)
                .aria_label(t("ui.diag.ipc_ping"))
                .child(ui::hint(t("ui.diag.ipc_ping_help"), cx))
                .child(
                    ui::setting_cells(cx)
                        .child(ui::cell(t("ui.diag.ipc_last"), None, figure("ipc-ping-last", self.ipc_ping.last()), cx))
                        .child(ui::cell(t("ui.diag.ipc_avg"), None, figure("ipc-ping-avg", self.ipc_ping.avg()), cx))
                        .child(ui::cell(t("ui.diag.ipc_min"), None, figure("ipc-ping-min", self.ipc_ping.min()), cx))
                        .child(ui::cell(t("ui.diag.ipc_max"), None, figure("ipc-ping-max", self.ipc_ping.max()), cx)),
                )
                .when(self.ipc_ping.last().is_none(), |d| d.child(ui::hint(t("ui.diag.ipc_waiting"), cx)))
                .when(self.ipc_ping.failures > 0, |d| {
                    d.child(
                        div()
                            .text_size(theme::FS_SMALL)
                            .text_color(cx.palette().warn_text)
                            .child(t!("ui.diag.ipc_failed", self.ipc_ping.failures)),
                    )
                })
                .test_support()
                .into_any_element(),
        )
    }

    fn head(&self, recording: bool, hci_pipe: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let mask = shared(cx).mask;
        let capture = ui::button(
            "capture",
            if recording { t("debug.capture_stop") } else { t("debug.capture_start") },
            ButtonKind::Default,
        )
        .icon(icon(if recording { IconName::Stop } else { IconName::Record }))
        .loading(self.cap_busy)
        .disabled(self.cap_busy)
        .when(recording, |b| b.text_color(p.bad_text).border_color(p.bad_text))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_capture(cx)));
        let pipe_open = hci_pipe.is_some();
        let pipe_copy_val = hci_pipe.map(str::to_owned);
        let pipe_btn = ui::button(
            "hci-pipe",
            if pipe_open { t("ui.diag.hci_pipe_stop") } else { t("ui.diag.hci_pipe_start") },
            ButtonKind::Default,
        )
        .icon(icon(if pipe_open { IconName::Stop } else { IconName::Pulse }))
        .when(pipe_open, |b| b.text_color(p.bad_text).border_color(p.bad_text))
        .on_click(move |_, _, cx| {
            if pipe_open {
                app::send(Method::DiagHciPipeStop, cx);
            } else {
                let task = app::request::<String>(Method::DiagHciPipeStart, cx);
                cx.spawn(async move |cx: &mut AsyncApp| match task.await {
                    Ok(path) => cx.update(|cx| {
                        host::copy_text(path.clone(), cx);
                        app::notify(t!("ui.diag.hci_pipe_copied", path), NoticeKind::Info, cx);
                    }),
                    Err(e) => cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx)),
                })
                .detach();
            }
        });
        div()
            .flex()
            // Actions too long for the title's line (German) go below it
            .flex_wrap()
            .items_center()
            .gap(theme::S3)
            .min_h(px(36.))
            .child(
                div()
                    .flex_1()
                    .font_family(theme::FONT_DISPLAY)
                    .text_size(theme::FS_PAGE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("ui.nav.diagnostics")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::S2)
                    .child(div().id("mask-tip").tooltip(|w, cx| Tooltip::new(t("dbgc.mask_tip")).build(w, cx)).child(
                        ui::check("mask", t("dbgc.mask"), mask, false, |v, _, cx| {
                            let v = *v;
                            update_shared(cx, |s| s.mask = v);
                        }),
                    ))
                    .child(capture)
                    .child(pipe_btn)
                    .when_some(pipe_copy_val, |d, path| {
                        d.child(
                            ui::button("hci-pipe-copy", t("ui.diag.hci_pipe_copy"), ButtonKind::Default)
                                .icon(icon(IconName::Copy))
                                .on_click(move |_, _, cx| {
                                    host::copy_text(path.clone(), cx);
                                    app::notify(t("ui.diag.copied"), NoticeKind::Info, cx);
                                }),
                        )
                    })
                    .child(
                        ui::button("copy-diag", t("dbgc.copy_diag"), ButtonKind::Default)
                            .icon(icon(IconName::Copy))
                            .on_click(|_, _, cx| Self::copy_info(cx)),
                    )
                    .child(
                        ui::button("diag-ai-analyze", t("ai.analyze_button"), ButtonKind::Strong)
                            .icon(icon(IconName::Beaker))
                            .on_click(cx.listener(|this, _, window, cx| this.analyze_with_ai(window, cx))),
                    ),
            )
    }

    fn report_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let verbose = self.core.read(cx).snap().and_then(|s| s.verbose);
        let choice = verbose_choice(verbose.as_ref());
        let saved = shared(cx).saved_bundle.clone();
        let select = div().flex_none().flex().justify_end().child(ui::select_labelled(
            "verbose",
            t("ui.diag.verbose"),
            &choice,
            vec![
                Choice::new(VerboseChoice::Off, t("ui.diag.verbose_off")),
                Choice::new(VerboseChoice::Debug, t("ui.diag.verbose_debug")),
                Choice::new(VerboseChoice::Trace, t("ui.diag.verbose_trace")),
            ],
            false,
            |v: &VerboseChoice, _, cx| Self::change_verbose(*v, cx),
        ));
        let bundle_button = ui::button("bundle", t("ui.diag.bundle_button"), ButtonKind::Default)
            .icon(icon(IconName::ArrowDownload))
            .loading(self.bundle_busy)
            .disabled(self.bundle_busy)
            .on_click(cx.listener(|this, _, window, cx| this.ask_bundle(window, cx)));
        ui::section(t("ui.diag.report"), None, cx)
            .child(ui::field(t("ui.diag.verbose"), Some(verbose_help(verbose.as_ref()).into()), None, select, cx))
            .child(ui::field(t("ui.diag.bundle_title"), Some(t("ui.diag.bundle_tip").into()), None, bundle_button, cx))
            .when_some(saved, |d, b| d.child(self.bundle_saved(b, cx)))
    }

    fn bundle_saved(&self, b: DiagBundle, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let too_big = b.bytes > GITHUB_ATTACHMENT_LIMIT;
        let path = b.path.clone();
        let body: AnyElement = div()
            .flex()
            .flex_col()
            .gap(theme::S1)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .child(ui::mono(base_name(&b.path).to_owned()))
                    .child(div().text_color(p.text_2).child(format!(" \u{b7} {}", format_bytes(b.bytes)))),
            )
            .child(div().child(if too_big { t("ui.diag.bundle_too_big") } else { t("ui.diag.bundle_attach") }))
            .into_any_element();
        let actions: AnyElement = ui::inline()
            .child(
                ui::button("report-github", t("ui.diag.report_github"), ButtonKind::Strong)
                    .icon(icon(IconName::Open))
                    .loading(self.reporting)
                    .disabled(self.reporting)
                    .on_click(cx.listener(move |this, _, _, cx| this.report(b.clone(), cx))),
            )
            .child(
                ui::button("bundle-reveal", t("ui.diag.show_in_explorer"), ButtonKind::Subtle)
                    .icon(icon(IconName::FolderOpen))
                    .on_click(move |_, _, cx| host::reveal_path(&path, cx)),
            )
            .child(
                ui::button("bundle-close", t("modal.close"), ButtonKind::Subtle)
                    .icon(icon(IconName::Dismiss))
                    .on_click(|_, _, cx| update_shared(cx, |s| s.saved_bundle = None)),
            )
            .into_any_element();
        div().mt(theme::S2).child(ui::banner(
            if too_big { BannerKind::Warn } else { BannerKind::Good },
            Some(t("ui.diag.bundle_saved_title").into()),
            Some(body),
            Some(actions),
            None,
            cx,
        ))
    }

    /// The running capture (its size), or the file saved last
    fn capture_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = *cx.palette();
        let snap = self.core.read(cx).snap()?;
        let line = || div().flex().items_center().gap(theme::S2).text_size(theme::FS_SMALL).text_color(p.text_2);
        let path = |text: String| div().min_w_0().truncate().font_family(theme::FONT_MONO).child(text);
        if let Some(c) = &snap.capture {
            return Some(
                line()
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(p.bad))
                    .child(t("ui.diag.capturing"))
                    .child(path(c.path.clone()))
                    .child(div().flex_none().text_color(p.text_3).child(format_bytes(c.bytes)))
                    .into_any_element(),
            );
        }
        let saved = shared(cx).saved_capture.clone()?;
        let service = snap.service_mode;
        let reveal = saved.path.clone();
        Some(
            line()
                .flex_wrap()
                .child(div().text_color(p.good_text).child(icon(IconName::CheckmarkCircle)))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(theme::S1)
                        .min_w_0()
                        .child(t!("ui.diag.capture_saved", ""))
                        .child(path(saved.path.clone()))
                        .child(
                            div().flex_none().text_color(p.text_3).child(format!("({})", format_bytes(saved.bytes))),
                        ),
                )
                // A core that runs as a service keeps the capture in its
                // protected folder: the user gets it in a diagnostic bundle
                .when(!service, |d| {
                    d.child(
                        ui::button("capture-reveal", t("ui.diag.show_in_explorer"), ButtonKind::Subtle)
                            .icon(icon(IconName::FolderOpen))
                            .on_click(move |_, _, cx| host::reveal_path(&reveal, cx)),
                    )
                })
                .child(
                    ui::icon_button("capture-close", IconName::Dismiss, t("modal.close"))
                        .on_click(|_, _, cx| update_shared(cx, |s| s.saved_capture = None)),
                )
                .into_any_element(),
        )
    }
}

impl Render for Diagnostics {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((recording, hci_pipe, sharing)) = self.core.read(cx).snap().map(|s| {
            (s.capture.is_some(), s.hci_pipe.clone(), sharing_tab_shown(&s.settings, s.adapter.shared_radio.as_ref()))
        }) else {
            return div().into_any_element();
        };
        let this = cx.entity().downgrade();
        let mut tabs = vec![
            Choice::new(Tab::Stream, t("quality.section_stream")).icon(IconName::Pulse),
            Choice::new(Tab::Analysis, t("ui.diag.tab_analysis")).icon(IconName::Pulse),
            Choice::new(Tab::Radio, t("ui.diag.tab_radio")).icon(IconName::Bluetooth),
            Choice::new(Tab::HeatMap, t("ui.diag.tab_heatmap")).icon(IconName::Layer),
        ];
        if sharing {
            tabs.push(Choice::new(Tab::Sharing, t("ui.diag.tab_sharing")).icon(IconName::WindowApps));
        }
        if self.core.read(cx).snap().is_some_and(receiving_shown) {
            tabs.push(Choice::new(Tab::Receiving, t("ui.diag.tab_receiving")).icon(IconName::DesktopSpeaker));
        }
        tabs.extend([
            Choice::new(Tab::Capture, t("ui.diag.tab_capture")).icon(IconName::Speaker2),
            Choice::new(Tab::Mic, t("ui.diag.tab_mic")).icon(IconName::Mic),
            Choice::new(Tab::Flow, t("dbgc.section_flow")).icon(IconName::CheckmarkCircle),
            Choice::new(Tab::Log, t("dbgc.section_log")).icon(IconName::PeopleList),
        ]);
        let head = self.head(recording, hci_pipe.as_deref(), cx);
        let ping = self.ping_card(cx);
        let report = self.report_card(cx);
        let capture = self.capture_line(cx);
        // The analysis of the live sample: a sample left from the last stream
        // would show a score for audio that is no longer playing
        let link = self::shared::Link::read(cx);
        let analysis = link.live().map(|_| {
            let findings = analyze_performance(&link.samples, Some(link.rate));
            performance_breakdown(&findings)
        });
        let analysis_card = self.analysis_card(analysis, cx);
        div()
            .id("diagnostics")
            .size_full()
            .flex()
            .flex_col()
            .gap(theme::S4)
            .p(theme::S6)
            .overflow_y_scrollbar()
            .child(head)
            .children(ping)
            .child(report)
            .children(capture)
            .child(analysis_card)
            .child(ui::tab_bar("diag-tabs", &self.tab, tabs, move |tab: &Tab, window, cx| {
                let tab = *tab;
                let _ = this.update(cx, |this, cx| this.select(tab, window, cx));
            }))
            .child(self.panel.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use serde_json::json;

    use super::*;
    use crate::testing::{Harness, snapshot};

    fn streaming_snapshot() -> serde_json::Value {
        let mut snap = snapshot();
        snap["stream"]["state"] = json!("streaming");
        snap
    }

    #[gpui_kit::test]
    fn analysis_card_shows_causes_when_score_is_below_100(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, streaming_snapshot());
        let (w, _) = h.open_sized(cx, (1000., 1200.), |window, cx| cx.new(|cx| Diagnostics::new(window, cx)));

        // Healthy sample: score 100%, no reasons section
        h.event(
            cx,
            json!({
                "kind": "link",
                "value": {
                    "time_ms": 1000,
                    "afh_avoided": "",
                    "bytes_per_second": 120000.0,
                    "packets_per_second": 100.0,
                    "queue_depth": 1,
                    "queue_ms": 10,
                    "dropped": 0,
                    "capture_dropped": 0,
                    "airtime": 0.35
                }
            }),
        );
        h.on(cx, w, |window, _| {
            assert_eq!(window.find("perf-card").label(), Some(t!("perf.score", 100).as_str()));
            assert!(window.try_find("perf-reasons").is_none());
            assert!(window.try_find("perf-notes").is_none());
        });

        // Degraded sample: queue overloaded (-25), airtime high (-10), AFH avoiding (Info)
        h.event(
            cx,
            json!({
                "kind": "link",
                "value": {
                    "time_ms": 1250,
                    "afh_usable": 60,
                    "afh_in_use": 40,
                    "afh_avoided": "",
                    "bytes_per_second": 120000.0,
                    "packets_per_second": 100.0,
                    "queue_depth": 40,
                    "queue_ms": 160,
                    "dropped": 0,
                    "capture_dropped": 0,
                    "airtime": 0.88
                }
            }),
        );
        h.on(cx, w, |window, _| {
            assert_eq!(window.find("perf-card").label(), Some(t!("perf.score", 65).as_str()));
            assert_eq!(window.find("perf-reasons").label(), Some(t("perf.reasons_below_100").as_str()));
            assert_eq!(
                window.find("perf.cause.queue_overloaded").label(),
                Some(t("perf.cause.queue_overloaded").as_str())
            );
            assert_eq!(window.find("perf.cause.airtime_high").label(), Some(t("perf.cause.airtime_high").as_str()));
            assert_eq!(window.find("perf-notes").label(), Some(t("perf.notes_heading").as_str()));
            assert_eq!(window.find("perf.cause.afh_avoiding").label(), Some(t("perf.cause.afh_avoiding").as_str()));
        });
    }

    #[gpui_kit::test]
    fn analyze_with_ai_opens_dialog_and_displays_reply(cx: &mut TestAppContext) {
        let seen_user = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen_clone = seen_user.clone();
        let _guard = host::mock_lm_studio(
            None,
            Some(Box::new(move |req| {
                *seen_clone.lock().unwrap() = req.user.clone();
                Ok(host::LmStudioReply {
                    model: "qwen2.5-7b-instruct".into(),
                    content: "## Root Cause\n2.4 GHz congestion detected.".into(),
                })
            })),
        );
        let mut h = Harness::start(cx, streaming_snapshot());
        let (w, _) = h.open_sized(cx, (1000., 1200.), |window, cx| cx.new(|cx| Diagnostics::new(window, cx)));
        h.on(cx, w, |window, cx| window.click("diag-ai-analyze", cx));
        h.on(cx, w, |window, _| {
            assert_eq!(
                window.find("ai-analysis-result").label(),
                Some(t!("ai.model_used", "qwen2.5-7b-instruct").as_str())
            );
        });
        assert!(seen_user.lock().unwrap().contains("Active Diagnostics Tab: stream"));
    }

    #[gpui_kit::test]
    fn the_ipc_ping_measures_from_the_open_screen(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        let (w, _) = h.open_sized(cx, (1000., 1200.), |window, cx| cx.new(|cx| Diagnostics::new(window, cx)));
        assert!(!h.calls("app.ping").is_empty(), "the screen pings the core");
        h.on(cx, w, |window, _| {
            assert_eq!(window.find("ipc-ping").label(), Some(t("ui.diag.ipc_ping").as_str()));
            let last = window.find("ipc-ping-last");
            let last = last.label().unwrap_or_default();
            assert!(last.ends_with("µs") || last.ends_with("ms"), "last: {last}");
        });
    }
    /// The stream, radio and capture tabs draw with the rows everyone sees,
    /// and with developer mode's rows too
    #[gpui_kit::test]
    fn the_link_tabs_draw_with_and_without_developer_mode(cx: &mut TestAppContext) {
        for developer in [false, true] {
            let mut snap = snapshot();
            snap["settings"]["developer_mode"] = json!(developer);
            let mut h = Harness::start(cx, snap);
            let (w, d) = h.open_sized(cx, (1000., 1200.), |window, cx| cx.new(|cx| Diagnostics::new(window, cx)));
            for tab in [Tab::Radio, Tab::Capture, Tab::Stream] {
                h.on(cx, w, |window, cx| d.update(cx, |d, cx| d.select(tab, window, cx)));
                assert_eq!(cx.read(|cx| d.read(cx).tab), tab);
                h.on(cx, w, |_, _| ());
            }
        }
    }
}
