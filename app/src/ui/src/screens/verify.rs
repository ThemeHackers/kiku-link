//! Developer > Verify: Real-Hardware Verification Runner, AFH Blend A/B Benchmark,
//! and Multi-Link Comparison Card.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AsyncApp, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Task, WeakEntity, Window, div, px,
};
use ipc::{AfhBenchmarkResult, AfhBenchmarkState, Method, Snapshot, StreamState, VerifyReport};
use ui_model::i18n::{t, tm};

use crate::app::{self, NoticeKind};
use crate::core::Core;
use crate::host;
use crate::theme::{self, ActivePalette as _};
use crate::ui::{self, BannerKind, ButtonKind, IconName, icon};

pub struct VerifyTab {
    core: Entity<Core>,
    report: Option<VerifyReport>,
    manual: HashMap<String, String>,
    verify_busy: bool,
    afh: Option<AfhBenchmarkState>,
    error: Option<String>,
    _poll: Task<()>,
}

impl VerifyTab {
    pub fn new(cx: &mut Context<Self>) -> VerifyTab {
        let core = app::core(cx);
        cx.observe(&core, |_, _, cx| cx.notify()).detach();
        let poll = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let active = this.update(cx, |this, _| this.afh.as_ref().is_some_and(|a| a.running)).unwrap_or(false);
                if active {
                    let Ok(task) =
                        this.update(cx, |_, cx| app::request::<AfhBenchmarkState>(Method::DevAfhBenchmarkStatus, cx))
                    else {
                        break;
                    };
                    if let Ok(st) = task.await
                        && this
                            .update(cx, |this, cx| {
                                this.afh = Some(st);
                                cx.notify();
                            })
                            .is_err()
                    {
                        break;
                    }
                }
            }
        });
        let mut this = VerifyTab {
            core,
            report: None,
            manual: HashMap::new(),
            verify_busy: false,
            afh: None,
            error: None,
            _poll: poll,
        };
        this.run_verify(cx);
        this.fetch_afh_status(cx);
        this
    }

    fn fetch_afh_status(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<AfhBenchmarkState>(Method::DevAfhBenchmarkStatus, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(st) = res {
                    this.afh = Some(st);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_verify(&mut self, cx: &mut Context<Self>) {
        self.verify_busy = true;
        self.error = None;
        cx.notify();
        let task = app::request::<VerifyReport>(Method::DevVerifyHardware, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.verify_busy = false;
                match res {
                    Ok(r) => {
                        this.report = Some(r);
                        this.error = None;
                    }
                    Err(e) => {
                        let msg = tm(Some(&e.message));
                        this.error = Some(msg.clone());
                        app::notify(msg, NoticeKind::Error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_afh_bench(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let task = app::request::<AfhBenchmarkState>(Method::DevAfhBenchmarkStart, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(st) => this.afh = Some(st),
                    Err(e) => {
                        let msg = tm(Some(&e.message));
                        this.error = Some(msg.clone());
                        app::notify(msg, NoticeKind::Error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_afh_bench(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<AfhBenchmarkState>(Method::DevAfhBenchmarkStop, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(st) => this.afh = Some(st),
                    Err(e) => {
                        let msg = tm(Some(&e.message));
                        this.error = Some(msg.clone());
                        app::notify(msg, NoticeKind::Error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn effective_report(&self) -> Option<VerifyReport> {
        let mut r = self.report.clone()?;
        for c in &mut r.checks {
            if c.status == "manual"
                && let Some(override_status) = self.manual.get(&c.id)
            {
                c.status = override_status.clone();
            }
        }
        Some(r)
    }

    fn status_badge(&self, status: &str, cx: &App) -> gpui_kit::Div {
        let p = *cx.palette();
        let (color, label) = match status {
            "pass" => (p.good_text, "PASS"),
            "warn" => (p.warn_text, "WARN"),
            "fail" => (p.bad_text, "FAIL"),
            _ => (p.text_2, "MANUAL"),
        };
        div().font_weight(FontWeight::SEMIBOLD).text_size(theme::FS_SMALL).text_color(color).child(label)
    }

    fn bench_card(&self, title: String, r: &AfhBenchmarkResult, cx: &App) -> gpui_kit::Div {
        let avg_wait = format!("{:.1}", r.avg_gap_ms);
        let max_wait = format!("{:.1}", r.max_gap_ms);
        let depth = format!("{:.1}", r.avg_usb_ms);
        ui::card(cx)
            .flex_1()
            .min_w(px(220.))
            .gap(theme::S1)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(ui::muted(
                ui_model::t!("ui.dev.afh_bench_metrics", r.samples, avg_wait, max_wait, r.total_drops, depth),
                cx,
            ))
    }

    fn multi_link_card(&self, snap: &Snapshot, cx: &App) -> gpui_kit::Div {
        let mut sec = ui::section(t("ui.dev.verify_multilink"), None, cx);
        let primary_info = if snap.stream.state == StreamState::Streaming {
            let codec = snap.stream.info.as_ref().map_or("-", |i| i.codec.as_str());
            let kbps = snap.stream.info.as_ref().map_or(0, |i| i.bitrate_kbps);
            ui_model::t!(
                "ui.dev.verify_primary_line",
                snap.stream.profile.as_deref().unwrap_or("-"),
                codec,
                kbps,
                snap.adapter.active.as_ref().map_or("Auto", |a| a.display_name.as_str())
            )
        } else {
            t("ui.dev.verify_primary_idle")
        };
        sec = sec.child(ui::card(cx).child(div().child(primary_info)));
        if snap.secondary_streams.is_empty() {
            sec = sec.child(ui::muted(t("ui.dev.verify_multilink_empty"), cx));
        } else {
            for s in &snap.secondary_streams {
                let state_text = match s.state.as_str() {
                    "streaming" => t("island.streaming"),
                    "connecting" => t("island.connecting"),
                    "error" => t("island.error"),
                    other => other.to_owned(),
                };
                sec = sec.child(ui::card(cx).child(div().child(ui_model::t!(
                    "ui.dev.verify_secondary_line",
                    s.id.as_str(),
                    s.device_name.as_str(),
                    s.adapter_name.as_str(),
                    s.codec.as_str(),
                    s.bitrate_kbps.unwrap_or(0),
                    state_text,
                    s.volume
                ))));
            }
        }
        sec
    }
}

impl Render for VerifyTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snap) = self.core.read(cx).snap().cloned() else { return div().into_any_element() };

        let mut verify_sec =
            ui::section(t("ui.dev.verify_title"), None, cx).child(ui::muted(t("ui.dev.verify_hint"), cx));
        let eff = self.effective_report();
        verify_sec = verify_sec.child(
            div()
                .flex()
                .flex_wrap()
                .gap(theme::S2)
                .child(
                    ui::button("verify-run", t("ui.dev.verify_run"), ButtonKind::Strong)
                        .icon(icon(IconName::CheckmarkCircle))
                        .loading(self.verify_busy)
                        .disabled(self.verify_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.run_verify(cx))),
                )
                .when_some(eff.as_ref(), |d, r| {
                    let json = serde_json::to_string_pretty(r).unwrap_or_default();
                    d.child(
                        ui::button("verify-copy", t("ui.dev.verify_copy_json"), ButtonKind::Default)
                            .icon(icon(IconName::Copy))
                            .on_click(move |_, _, cx| {
                                host::copy_text(json.clone(), cx);
                                app::notify(t("ui.diag.copied"), NoticeKind::Info, cx);
                            }),
                    )
                }),
        );

        if let Some(report) = &eff {
            for check in &report.checks {
                let id_p = check.id.clone();
                let id_f = check.id.clone();
                let is_manual = check.id.starts_with("manual_");
                verify_sec = verify_sec.child(
                    ui::card(cx)
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(theme::S3)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme::S2)
                                        .child(self.status_badge(&check.status, cx))
                                        .child(div().font_weight(FontWeight::SEMIBOLD).child(check.name.clone())),
                                )
                                .child(ui::muted(check.detail.clone(), cx)),
                        )
                        .when(is_manual, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .gap(theme::S1)
                                    .child(
                                        ui::button(
                                            SharedString::from(format!("manual-pass-{id_p}")),
                                            t("ui.dev.verify_pass"),
                                            ButtonKind::Default,
                                        )
                                        .on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                this.manual.insert(id_p.clone(), "pass".into());
                                                cx.notify();
                                            },
                                        )),
                                    )
                                    .child(
                                        ui::button(
                                            SharedString::from(format!("manual-fail-{id_f}")),
                                            t("ui.dev.verify_fail"),
                                            ButtonKind::Default,
                                        )
                                        .on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                this.manual.insert(id_f.clone(), "fail".into());
                                                cx.notify();
                                            },
                                        )),
                                    ),
                            )
                        }),
                );
            }
        }

        let running = self.afh.as_ref().is_some_and(|a| a.running);
        let streaming = snap.stream.state == StreamState::Streaming;
        let mut afh_sec =
            ui::section(t("ui.dev.afh_bench_title"), None, cx).child(ui::muted(t("ui.dev.afh_bench_hint"), cx));
        afh_sec = afh_sec.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::S2)
                .child(
                    ui::button("afh-bench-start", t("ui.dev.afh_bench_start"), ButtonKind::Default)
                        .loading(running)
                        .disabled(running || !streaming)
                        .on_click(cx.listener(|this, _, _, cx| this.start_afh_bench(cx))),
                )
                .when(running, |d| {
                    d.child(
                        ui::button("afh-bench-stop", t("ui.stream.disconnect"), ButtonKind::Danger)
                            .on_click(cx.listener(|this, _, _, cx| this.stop_afh_bench(cx))),
                    )
                })
                .when_some(self.afh.as_ref(), |d, a| {
                    let msg = if a.running {
                        ui_model::t!("ui.dev.afh_bench_left", a.phase.as_str(), a.remaining_s)
                    } else if let Some(err) = &a.error {
                        err.clone()
                    } else {
                        a.phase.clone()
                    };
                    d.child(ui::muted(msg, cx))
                }),
        );
        if let Some(st) = &self.afh
            && (st.auto_result.is_some() || st.blend_result.is_some())
        {
            afh_sec = afh_sec.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::S3)
                    .when_some(st.auto_result.as_ref(), |d, r| {
                        d.child(self.bench_card(t("ui.dev.afh_bench_auto"), r, cx))
                    })
                    .when_some(st.blend_result.as_ref(), |d, r| {
                        d.child(self.bench_card(t("ui.dev.afh_bench_blend"), r, cx))
                    }),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(theme::S6)
            .when_some(self.error.as_ref(), |d, err| {
                d.child(ui::banner(
                    BannerKind::Error,
                    None,
                    Some(div().child(err.clone()).into_any_element()),
                    None,
                    None,
                    cx,
                ))
            })
            .child(verify_sec)
            .child(afh_sec)
            .child(self.multi_link_card(&snap, cx))
            .into_any_element()
    }
}
