//! App Processes screen: real-time process monitor, lifecycle controls, Windows Service
//! management, and OS performance/background behavior settings.

use std::time::Duration;

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Task, WeakEntity, Window, div, px,
};
use ipc::{
    AppProcessInfo, AppProcessesReport, Method, ProcessCleanupResult, ProcessPriority, ProcessRole, ServiceStatusInfo,
    Snapshot,
};
use ui_model::i18n::t;
use ui_model::t;
use ui_model::view::about::{SetupOutcome, setup_error};
use ui_model::view::processes::{
    PerfPreset, PerfPresetValues, ProcessSummary, ServiceControls, format_bytes_mb, format_cpu_percent,
    format_total_memory, format_uptime, idle_exit_label_key, priority_key, role_key, service_state_key,
};

use crate::app::{self, NoticeKind};
use crate::core::Core;
use crate::host::{self, ServiceAction, ServiceOutcome, ServiceState};
use crate::theme::{self, ActivePalette as _};
use crate::ui::dialog::Question;
use crate::ui::{self, BannerKind, ButtonKind, Choice, IconName, dialog, icon};

pub struct Processes {
    core: Entity<Core>,
    report: Option<AppProcessesReport>,
    service_route: Option<ServiceState>,
    refreshing: bool,
    action_busy: bool,
    service_busy: bool,
    service_error: Option<String>,
    scroll: ScrollHandle,
    _poll: Task<()>,
}

impl Processes {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Processes {
        let core = app::core(cx);
        cx.observe(&core, |_, _, cx| cx.notify()).detach();
        let poll = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let alive = this.update(cx, |this, cx| {
                    if !this.refreshing {
                        this.refresh(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut this = Processes {
            core,
            report: None,
            service_route: None,
            refreshing: false,
            action_busy: false,
            service_busy: false,
            service_error: None,
            scroll: ScrollHandle::new(),
            _poll: poll,
        };
        this.refresh(cx);
        this.refresh_service_route(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshing = true;
        cx.notify();
        let task = app::request::<AppProcessesReport>(Method::AppProcesses, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                if let Ok(r) = res {
                    this.report = Some(r);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_service_route(&mut self, cx: &mut Context<Self>) {
        let task = host::service_state(cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let st = task.await;
            let _ = this.update(cx, |this, cx| {
                this.service_route = Some(st);
                cx.notify();
            });
        })
        .detach();
    }

    fn restart_core(&mut self, cx: &mut Context<Self>) {
        self.action_busy = true;
        cx.notify();
        let task = app::run(app::request::<serde_json::Value>(Method::AppRestartCore, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            if res.is_some() {
                cx.update(|cx| app::notify(t("ui.processes.core_restarted"), NoticeKind::Info, cx));
                cx.background_executor().timer(Duration::from_millis(750)).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.action_busy = false;
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn restart_bt(&mut self, cx: &mut Context<Self>) {
        self.action_busy = true;
        cx.notify();
        let task = app::run(app::request::<serde_json::Value>(Method::AdapterRestart, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            if res.is_some() {
                cx.update(|cx| app::notify(t("ui.processes.bt_restarted"), NoticeKind::Info, cx));
            }
            let _ = this.update(cx, |this, cx| {
                this.action_busy = false;
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn cleanup_orphans(&mut self, cx: &mut Context<Self>) {
        self.action_busy = true;
        cx.notify();
        let task = app::run(app::request::<ProcessCleanupResult>(Method::AppCleanupOrphans, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Some(res) = task.await {
                cx.update(|cx| {
                    let count = res.terminated_pids.len().to_string();
                    app::notify(t!("ui.processes.cleanup_done", count), NoticeKind::Info, cx);
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.action_busy = false;
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn restart_worker(&mut self, id: String, cx: &mut Context<Self>) {
        self.action_busy = true;
        cx.notify();
        let task = app::run(app::request::<serde_json::Value>(Method::SecondaryRestart { id }, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if task.await.is_some() {
                cx.update(|cx| app::notify(t("ui.processes.worker_restarted"), NoticeKind::Info, cx));
            }
            let _ = this.update(cx, |this, cx| {
                this.action_busy = false;
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_worker(&mut self, id: String, cx: &mut Context<Self>) {
        self.action_busy = true;
        cx.notify();
        let task = app::run(app::request::<serde_json::Value>(Method::SecondaryStop { id }, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = task.await;
            let _ = this.update(cx, |this, cx| {
                this.action_busy = false;
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn terminate_pid(&mut self, pid: u32, cx: &mut Context<Self>) {
        self.action_busy = true;
        cx.notify();
        let task = app::run(app::request::<ProcessCleanupResult>(Method::AppTerminateProcess { pid }, cx), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Some(res) = task.await
                && !res.terminated_pids.is_empty()
            {
                cx.update(|cx| app::notify(t("ui.processes.terminated_one"), NoticeKind::Info, cx));
            }
            let _ = this.update(cx, |this, cx| {
                this.action_busy = false;
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn run_service_action(&mut self, action: ServiceAction, remove_data: bool, cx: &mut Context<Self>) {
        self.service_busy = true;
        self.service_error = None;
        cx.notify();
        let task = host::service_setup(action, remove_data, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.service_busy = false;
                this.service_route = Some(res.service.clone());
                let mapped = match &res.outcome {
                    ServiceOutcome::Done => SetupOutcome::Done,
                    ServiceOutcome::Declined => SetupOutcome::Declined,
                    ServiceOutcome::Failed { code } => SetupOutcome::Failed(*code),
                    ServiceOutcome::NotStarted { .. } => SetupOutcome::NotStarted,
                };
                this.service_error = setup_error(mapped);
                if res.outcome == ServiceOutcome::Done {
                    app::notify(t("ui.processes.svc_action_done"), NoticeKind::Info, cx);
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_quit(window: &mut Window, cx: &mut App) {
        dialog::ask(
            Question::new(t("ui.processes.quit_confirm_title")).warn().confirm(t("ui.processes.quit_btn")),
            |_, _| div().child(t("ui.processes.quit_confirm_body")).into_any_element(),
            |_, cx| {
                app::run(app::request::<serde_json::Value>(Method::AppQuit, cx), cx).detach();
            },
            window,
            cx,
        );
    }

    fn confirm_terminate(this: Entity<Self>, pid: u32, exe_name: String, window: &mut Window, cx: &mut App) {
        let body = t!("ui.processes.terminate_confirm_body", exe_name, pid.to_string());
        dialog::ask(
            Question::new(t("ui.processes.terminate_confirm_title")).warn().confirm(t("ui.processes.terminate_btn")),
            move |_, _| div().child(body.clone()).into_any_element(),
            move |_, cx| {
                this.update(cx, |s, cx| s.terminate_pid(pid, cx));
            },
            window,
            cx,
        );
    }

    fn confirm_stop_service(this: Entity<Self>, window: &mut Window, cx: &mut App) {
        dialog::ask(
            Question::new(t("ui.processes.svc_stop_title")).warn().confirm(t("ui.processes.svc_stop")),
            |_, _| div().child(t("ui.processes.svc_stop_body")).into_any_element(),
            move |_, cx| {
                this.update(cx, |s, cx| s.run_service_action(ServiceAction::Stop, false, cx));
            },
            window,
            cx,
        );
    }

    fn confirm_remove_service(this: Entity<Self>, window: &mut Window, cx: &mut App) {
        let remove_data = cx.new(|_| false);
        let data_for_body = remove_data.clone();
        let data_for_confirm = remove_data;
        dialog::ask(
            Question::new(t("ui.service.remove_title")).warn().confirm(t("ui.service.remove")),
            move |_, cx| {
                let checked = *data_for_body.read(cx);
                let data_entity = data_for_body.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S3)
                    .child(t("ui.service.remove_text"))
                    .child(ui::check(
                        "processes-service-remove-data",
                        t("ui.service.remove_data"),
                        checked,
                        false,
                        move |v, _, cx| {
                            let v = *v;
                            data_entity.update(cx, |d, cx| {
                                *d = v;
                                cx.notify();
                            });
                        },
                    ))
                    .into_any_element()
            },
            move |_window, cx| {
                let delete_data = *data_for_confirm.read(cx);
                this.update(cx, |s, cx| s.run_service_action(ServiceAction::Remove, delete_data, cx));
            },
            window,
            cx,
        );
    }

    fn effective_service_info(&self, snap: &Snapshot) -> (ServiceStatusInfo, bool) {
        if let Some(report) = &self.report {
            let needs_update = matches!(self.service_route, Some(ServiceState::NeedsUpdate { .. }));
            return (report.service.clone(), needs_update);
        }
        let fallback = match &self.service_route {
            Some(ServiceState::Running { .. }) => ServiceStatusInfo {
                installed: true,
                state: "running".into(),
                pid: None,
                start_type: "auto".into(),
                service_name: "KikuLink".into(),
                binary_path: None,
                running_as_service: snap.service_mode,
            },
            Some(ServiceState::Stopped { .. }) => ServiceStatusInfo {
                installed: true,
                state: "stopped".into(),
                pid: None,
                start_type: "auto".into(),
                service_name: "KikuLink".into(),
                binary_path: None,
                running_as_service: snap.service_mode,
            },
            Some(ServiceState::NeedsUpdate { .. }) => ServiceStatusInfo {
                installed: true,
                state: "stopped".into(),
                pid: None,
                start_type: "auto".into(),
                service_name: "KikuLink".into(),
                binary_path: None,
                running_as_service: snap.service_mode,
            },
            _ => ServiceStatusInfo {
                installed: snap.service_mode,
                state: if snap.service_mode { "running" } else { "not_installed" }.into(),
                pid: None,
                start_type: if snap.service_mode { "auto" } else { "none" }.into(),
                service_name: "KikuLink".into(),
                binary_path: None,
                running_as_service: snap.service_mode,
            },
        };
        let needs_update = matches!(self.service_route, Some(ServiceState::NeedsUpdate { .. }));
        (fallback, needs_update)
    }

    fn kpi_row(&self, snap: &Snapshot, svc: &ServiceStatusInfo, cx: &App) -> gpui_kit::Div {
        let summary = self.report.as_ref().map(ProcessSummary::from_report);
        let proc_val = summary.as_ref().map_or_else(|| "—".into(), |s| s.process_count.to_string());
        let proc_sub = match summary.as_ref() {
            Some(s) if s.orphan_count > 0 => t!("ui.processes.kpi_orphans", s.orphan_count.to_string()),
            Some(s) if s.worker_count > 0 => t!("ui.processes.kpi_workers", s.worker_count.to_string()),
            _ => t("ui.processes.kpi_healthy"),
        };
        let cpu_val = summary.as_ref().map_or_else(|| "—".into(), |s| format!("{:.1}%", s.total_cpu_percent));
        let mem_val = summary.as_ref().map_or_else(|| "—".into(), |s| format_total_memory(s.total_memory_bytes));
        let mode_val = t(service_state_key(&svc.state));
        let mode_sub = if snap.service_mode { t("ui.processes.mode_service") } else { t("ui.processes.mode_user") };

        div()
            .flex()
            .flex_wrap()
            .gap(theme::S3)
            .child(kpi_card("kpi-procs", t("ui.processes.kpi_running"), proc_val, proc_sub, cx))
            .child(kpi_card("kpi-cpu", t("ui.processes.kpi_cpu"), cpu_val, t("ui.processes.kpi_cpu_sub"), cx))
            .child(kpi_card("kpi-ram", t("ui.processes.kpi_memory"), mem_val, t("ui.processes.kpi_memory_sub"), cx))
            .child(kpi_card("kpi-service", t("ui.processes.kpi_service"), mode_val, mode_sub, cx))
    }

    fn lifecycle_section(&self, snap: &Snapshot, cx: &mut Context<Self>) -> gpui_kit::Div {
        let busy = self.action_busy || self.service_busy;
        let core_restart_label = if snap.service_mode {
            t("ui.processes.restart_core_service_hint")
        } else {
            t("ui.processes.lifecycle_hint")
        };

        ui::section(t("ui.processes.lifecycle_title"), None, cx).child(ui::muted(core_restart_label, cx)).child(
            div()
                .flex()
                .flex_wrap()
                .gap(theme::S2)
                .child(
                    ui::button("proc-restart-core", t("ui.processes.restart_core"), ButtonKind::Default)
                        .icon(icon(IconName::ArrowSync))
                        .disabled(busy || snap.service_mode)
                        .on_click(cx.listener(|this, _, _, cx| this.restart_core(cx))),
                )
                .child(
                    ui::button("proc-restart-ui", t("ui.processes.restart_ui"), ButtonKind::Default)
                        .icon(icon(IconName::WindowApps))
                        .disabled(busy)
                        .on_click(|_, _, cx| host::restart_ui(cx)),
                )
                .child(
                    ui::button("proc-restart-bt", t("ui.processes.restart_bt"), ButtonKind::Default)
                        .icon(icon(IconName::Bluetooth))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.restart_bt(cx))),
                )
                .child(
                    ui::button("proc-quit-app", t("ui.processes.quit_btn"), ButtonKind::Danger)
                        .icon(icon(IconName::Power))
                        .disabled(busy || snap.service_mode)
                        .on_click(|_, window, cx| Processes::confirm_quit(window, cx)),
                ),
        )
    }

    fn service_section(&self, svc: &ServiceStatusInfo, needs_update: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
        let entity = cx.entity();
        let controls = ServiceControls::from_status(svc, needs_update, self.service_busy || self.action_busy);
        let mut status_parts = vec![
            format!("{}: {}", t("ui.processes.svc_name_label"), svc.service_name),
            format!("{}: {}", t("ui.processes.svc_state_label"), t(service_state_key(&svc.state))),
        ];
        if let Some(pid) = svc.pid {
            status_parts.push(format!("PID {pid}"));
        }
        if svc.installed {
            status_parts.push(format!("{}: {}", t("ui.processes.svc_startup"), svc.start_type));
        }

        let mut sec = ui::section(t("ui.processes.svc_title"), None, cx)
            .child(ui::muted(t("ui.processes.svc_uac_hint"), cx))
            .when_some(self.service_error.as_ref(), |d, err_msg| {
                d.child(ui::banner(BannerKind::Error, Some(err_msg.clone().into()), None, None, None, cx))
            })
            .child(
                ui::card(cx)
                    .gap(theme::S2)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(theme::S2)
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(status_parts.join("  •  ")))
                            .when_some(svc.binary_path.clone(), |d, path| {
                                d.child(
                                    ui::icon_button("svc-copy-path", IconName::Copy, t("ui.processes.copy_path"))
                                        .on_click(move |_, _, cx| {
                                            host::copy_text(path.clone(), cx);
                                            app::notify(t("ui.diag.copied"), NoticeKind::Info, cx);
                                        }),
                                )
                            }),
                    )
                    .when_some(svc.binary_path.as_ref(), |d, path| {
                        d.child(ui::mono(path.clone()).text_color(cx.palette().text_2))
                    }),
            );

        let e_start = entity.clone();
        let e_stop = entity.clone();
        let e_restart = entity.clone();
        let e_install = entity.clone();
        let e_update = entity.clone();
        let e_remove = entity;

        sec = sec.child(
            div()
                .flex()
                .flex_wrap()
                .gap(theme::S2)
                .child(
                    ui::button("svc-start", t("ui.processes.svc_start"), ButtonKind::Strong)
                        .icon(icon(IconName::Play))
                        .loading(self.service_busy)
                        .disabled(!controls.can_start)
                        .on_click(move |_, _, cx| {
                            e_start.update(cx, |s, cx| s.run_service_action(ServiceAction::Start, false, cx));
                        }),
                )
                .child(
                    ui::button("svc-stop", t("ui.processes.svc_stop"), ButtonKind::Default)
                        .icon(icon(IconName::Stop))
                        .disabled(!controls.can_stop)
                        .on_click(move |_, window, cx| Processes::confirm_stop_service(e_stop.clone(), window, cx)),
                )
                .child(
                    ui::button("svc-restart", t("ui.processes.svc_restart"), ButtonKind::Default)
                        .icon(icon(IconName::ArrowSync))
                        .disabled(!controls.can_restart)
                        .on_click(move |_, _, cx| {
                            e_restart.update(cx, |s, cx| s.run_service_action(ServiceAction::Restart, false, cx));
                        }),
                )
                .when(!svc.installed, |d| {
                    d.child(
                        ui::button("svc-install", t("ui.processes.svc_install"), ButtonKind::Default)
                            .icon(icon(IconName::Shield))
                            .disabled(!controls.can_install)
                            .on_click(move |_, _, cx| {
                                e_install.update(cx, |s, cx| s.run_service_action(ServiceAction::Install, false, cx));
                            }),
                    )
                })
                .when(svc.installed, |d| {
                    d.child(
                        ui::button("svc-update", t("ui.processes.svc_update"), ButtonKind::Default)
                            .icon(icon(IconName::ArrowDownload))
                            .disabled(!controls.can_update)
                            .on_click(move |_, _, cx| {
                                e_update.update(cx, |s, cx| s.run_service_action(ServiceAction::Update, false, cx));
                            }),
                    )
                    .child(
                        ui::button("svc-remove", t("ui.processes.svc_remove"), ButtonKind::Subtle)
                            .icon(icon(IconName::Delete))
                            .disabled(!controls.can_remove)
                            .on_click(move |_, window, cx| {
                                Processes::confirm_remove_service(e_remove.clone(), window, cx)
                            }),
                    )
                }),
        );
        sec
    }

    fn performance_section(&self, snap: &Snapshot, cx: &mut Context<Self>) -> gpui_kit::Div {
        let p = *cx.palette();
        let s = &snap.settings;
        let priority_choices = vec![
            Choice::new(ProcessPriority::BelowNormal, t(priority_key(ProcessPriority::BelowNormal))),
            Choice::new(ProcessPriority::Normal, t(priority_key(ProcessPriority::Normal))),
            Choice::new(ProcessPriority::AboveNormal, t(priority_key(ProcessPriority::AboveNormal))),
            Choice::new(ProcessPriority::High, t(priority_key(ProcessPriority::High))),
        ];
        const STANDARD_IDLE_CHOICES: &[u32] = &[0, 1, 3, 5, 10, 15, 30];
        let mut idle_choices: Vec<Choice<u32>> =
            STANDARD_IDLE_CHOICES.iter().map(|&m| Choice::new(m, t(idle_exit_label_key(m)))).collect();
        if !STANDARD_IDLE_CHOICES.contains(&s.ui_idle_exit_minutes) {
            idle_choices.push(Choice::new(
                s.ui_idle_exit_minutes,
                t!("ui.processes.idle_custom_m", s.ui_idle_exit_minutes.to_string()),
            ));
            idle_choices.sort_by_key(|c| c.value);
        }
        let selected_idle = s.ui_idle_exit_minutes;

        let current_values = PerfPresetValues {
            process_priority: s.process_priority,
            ui_priority: s.ui_priority,
            disable_power_throttling: s.disable_power_throttling,
            background_eco_qos: s.background_eco_qos,
            dynamic_streaming_boost: s.dynamic_streaming_boost,
            battery_eco_mode: s.battery_eco_mode,
            ui_idle_exit_minutes: s.ui_idle_exit_minutes,
        };
        let active_preset = PerfPreset::detect(current_values);
        let apply_preset = |preset: PerfPreset, cx: &mut App| {
            if let Some(v) = preset.values() {
                app::save_settings(
                    move |s| {
                        s.process_priority = v.process_priority;
                        s.ui_priority = v.ui_priority;
                        s.disable_power_throttling = v.disable_power_throttling;
                        s.background_eco_qos = v.background_eco_qos;
                        s.dynamic_streaming_boost = v.dynamic_streaming_boost;
                        s.battery_eco_mode = v.battery_eco_mode;
                        s.ui_idle_exit_minutes = v.ui_idle_exit_minutes;
                    },
                    cx,
                );
            }
        };

        let on_battery = win_sys::process::on_battery_power();
        let streaming_active = matches!(
            snap.stream.state,
            ipc::StreamState::Connecting | ipc::StreamState::Streaming | ipc::StreamState::Reconnecting
        );
        let audio_qos_text =
            if s.disable_power_throttling { t("ui.processes.qos_off") } else { t("ui.processes.qos_default") };
        let ui_qos_text = if s.background_eco_qos || (s.battery_eco_mode && on_battery) {
            t("ui.processes.summary_eco_when_hidden")
        } else {
            t("ui.processes.qos_default")
        };
        let mut summary_parts = vec![
            format!(
                "{}: {} · {}",
                t("ui.processes.summary_audio"),
                t(priority_key(s.process_priority)),
                audio_qos_text
            ),
            format!("{}: {} · {}", t("ui.processes.summary_ui"), t(priority_key(s.ui_priority)), ui_qos_text),
        ];
        if s.dynamic_streaming_boost {
            summary_parts.push(t(if streaming_active {
                "ui.processes.summary_boost_active"
            } else {
                "ui.processes.summary_boost_idle"
            }));
        }
        if s.battery_eco_mode {
            summary_parts.push(t(if on_battery {
                "ui.processes.summary_power_battery_eco"
            } else {
                "ui.processes.summary_power_ac"
            }));
        }

        ui::section(t("ui.processes.perf_title"), None, cx)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(theme::S2)
                            .child(
                                div()
                                    .text_size(theme::FS_SMALL)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_2)
                                    .child(t("ui.processes.preset_title")),
                            )
                            .when(active_preset == PerfPreset::Custom, |d| {
                                d.child(
                                    div()
                                        .px(theme::S2)
                                        .py(px(2.))
                                        .rounded(px(999.))
                                        .bg(p.accent_fill)
                                        .text_color(p.on_accent)
                                        .text_size(theme::FS_SMALL)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(t("ui.processes.preset_custom")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(theme::S2)
                            .child(
                                ui::button(
                                    "preset-lite",
                                    t("ui.processes.preset_lite"),
                                    if active_preset == PerfPreset::Lite {
                                        ButtonKind::Strong
                                    } else {
                                        ButtonKind::Default
                                    },
                                )
                                .on_click(move |_, _, cx| apply_preset(PerfPreset::Lite, cx)),
                            )
                            .child(
                                ui::button(
                                    "preset-balanced",
                                    t("ui.processes.preset_balanced"),
                                    if active_preset == PerfPreset::Balanced {
                                        ButtonKind::Strong
                                    } else {
                                        ButtonKind::Default
                                    },
                                )
                                .on_click(move |_, _, cx| apply_preset(PerfPreset::Balanced, cx)),
                            )
                            .child(
                                ui::button(
                                    "preset-performance",
                                    t("ui.processes.preset_performance"),
                                    if active_preset == PerfPreset::Full {
                                        ButtonKind::Strong
                                    } else {
                                        ButtonKind::Default
                                    },
                                )
                                .on_click(move |_, _, cx| apply_preset(PerfPreset::Full, cx)),
                            ),
                    )
                    .child(ui::card(cx).gap(px(4.)).child(ui::muted(t(active_preset.description_key()), cx)).child(
                        div().text_size(theme::FS_SMALL).text_color(p.text_2).child(summary_parts.join("  •  ")),
                    )),
            )
            .when(s.process_priority == ProcessPriority::High, |d| {
                d.child(ui::banner(
                    BannerKind::Warn,
                    Some(t("ui.processes.warn_high_priority").into()),
                    None,
                    None,
                    None,
                    cx,
                ))
            })
            .when(!s.disable_power_throttling, |d| {
                d.child(ui::banner(
                    BannerKind::Warn,
                    Some(t("ui.processes.warn_throttling_allowed").into()),
                    None,
                    None,
                    None,
                    cx,
                ))
            })
            .child(ui::field(
                t("ui.processes.priority"),
                Some(t("ui.processes.priority_hint").into()),
                None,
                ui::select_labelled(
                    "proc-priority",
                    t("ui.processes.priority"),
                    &s.process_priority,
                    priority_choices.clone(),
                    false,
                    |v: &ProcessPriority, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.process_priority = v, cx);
                    },
                ),
                cx,
            ))
            .child(ui::field(
                t("ui.processes.ui_priority"),
                Some(t("ui.processes.ui_priority_hint").into()),
                None,
                ui::select_labelled(
                    "proc-ui-priority",
                    t("ui.processes.ui_priority"),
                    &s.ui_priority,
                    priority_choices,
                    false,
                    |v: &ProcessPriority, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.ui_priority = v, cx);
                    },
                ),
                cx,
            ))
            .child(ui::toggle(
                "proc-power-throttling",
                t("ui.processes.disable_throttling"),
                Some(t("ui.processes.disable_throttling_hint").into()),
                s.disable_power_throttling,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.disable_power_throttling = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "proc-background-eco-qos",
                t("ui.processes.background_eco_qos"),
                Some(t("ui.processes.background_eco_qos_hint").into()),
                s.background_eco_qos,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.background_eco_qos = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "proc-dynamic-boost",
                t("ui.processes.dynamic_streaming_boost"),
                Some(t("ui.processes.dynamic_streaming_boost_hint").into()),
                s.dynamic_streaming_boost,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.dynamic_streaming_boost = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "proc-battery-eco",
                t("ui.processes.battery_eco_mode"),
                Some(t("ui.processes.battery_eco_mode_hint").into()),
                s.battery_eco_mode,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.battery_eco_mode = v, cx);
                },
                cx,
            ))
            .child(ui::field(
                t("ui.processes.ui_idle_exit"),
                Some(t("ui.processes.ui_idle_exit_hint").into()),
                None,
                ui::select_labelled(
                    "proc-ui-idle",
                    t("ui.processes.ui_idle_exit"),
                    &selected_idle,
                    idle_choices,
                    false,
                    |v: &u32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.ui_idle_exit_minutes = v, cx);
                    },
                ),
                cx,
            ))
    }

    fn process_list_section(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let orphan_count = self.report.as_ref().map_or(0, |r| r.orphan_count);
        let cleanup_label = if orphan_count > 0 {
            t!("ui.processes.cleanup_orphans_count", orphan_count.to_string())
        } else {
            t("ui.processes.cleanup_orphans")
        };
        let header_actions = div()
            .flex()
            .flex_wrap()
            .gap(theme::S2)
            .child(
                ui::button("proc-refresh", t("ui.processes.refresh"), ButtonKind::Default)
                    .icon(icon(IconName::ArrowSync))
                    .loading(self.refreshing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh(cx);
                        this.refresh_service_route(cx);
                    })),
            )
            .child(
                ui::button("proc-cleanup-orphans", cleanup_label, ButtonKind::Subtle)
                    .icon(icon(IconName::Delete))
                    .disabled(self.action_busy || orphan_count == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.cleanup_orphans(cx))),
            )
            .into_any_element();

        let mut sec = ui::section(t("ui.processes.list_title"), Some(header_actions), cx)
            .child(ui::muted(t("ui.processes.list_hint"), cx));

        let Some(report) = &self.report else {
            return sec.child(ui::muted(t("ui.processes.loading"), cx));
        };
        if report.processes.is_empty() {
            return sec.child(ui::muted(t("ui.processes.empty"), cx));
        }

        for proc_info in &report.processes {
            sec = sec.child(self.process_card(proc_info, report.service_mode, cx));
        }
        sec
    }

    fn process_card(&self, p_info: &AppProcessInfo, service_mode: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
        let pal = *cx.palette();
        let entity = cx.entity();
        let pid = p_info.pid;
        let role_color = match p_info.role {
            ProcessRole::Core | ProcessRole::CoreService => pal.good_text,
            ProcessRole::Orphan => pal.bad_text,
            ProcessRole::StreamWorker | ProcessRole::SessionAgent | ProcessRole::Island => pal.warn_text,
            _ => pal.text_2,
        };

        let mut metrics = vec![
            format!("PID {}  (PPID {})", p_info.pid, p_info.parent_pid),
            format!("CPU {}", format_cpu_percent(p_info.cpu_percent)),
            format!("RAM {}", format_bytes_mb(p_info.working_set_bytes)),
            format!("{}: {}", t("ui.processes.threads"), p_info.threads),
            format!("{}: {}", t("ui.processes.uptime"), format_uptime(p_info.uptime_secs)),
            format!(
                "{}: {}",
                t("ui.processes.priority_short"),
                p_info.priority.map_or_else(|| "—".to_string(), |pr| t(priority_key(pr)))
            ),
            format!(
                "EcoQoS: {}",
                match p_info.power_throttling_eco_qos {
                    Some(true) => t("ui.processes.qos_eco"),
                    _ => match p_info.power_throttling_disabled {
                        Some(true) => t("ui.processes.qos_off"),
                        Some(false) => t("ui.processes.qos_default"),
                        None => "—".into(),
                    },
                }
            ),
        ];
        if p_info.role == ProcessRole::Island {
            let restarts = crate::island_supervisor::restart_count();
            if restarts > 0 {
                metrics.push(t!("ui.processes.island_restarts", restarts.to_string()));
            }
        }

        let mut actions = div().flex().flex_wrap().items_center().gap(theme::S1);
        if let Some(img) = p_info.image_path.clone() {
            let copy_img = img.clone();
            actions = actions
                .child(
                    ui::icon_button(
                        SharedString::from(format!("proc-copy-{pid}")),
                        IconName::Copy,
                        t("ui.processes.copy_path"),
                    )
                    .on_click(move |_, _, cx| {
                        host::copy_text(copy_img.clone(), cx);
                        app::notify(t("ui.diag.copied"), NoticeKind::Info, cx);
                    }),
                )
                .child(
                    ui::icon_button(
                        SharedString::from(format!("proc-reveal-{pid}")),
                        IconName::FolderOpen,
                        t("ui.processes.reveal"),
                    )
                    .on_click(move |_, _, cx| host::reveal_path(&img, cx)),
                );
        }

        if let Some(wid) = p_info.worker_id.clone() {
            let wid_restart = wid.clone();
            let wid_stop = wid;
            let e_r = entity.clone();
            let e_s = entity.clone();
            actions = actions
                .child(
                    ui::button(
                        SharedString::from(format!("proc-worker-restart-{pid}")),
                        t("ui.processes.restart_short"),
                        ButtonKind::Default,
                    )
                    .disabled(self.action_busy)
                    .on_click(move |_, _, cx| {
                        let wid = wid_restart.clone();
                        e_r.update(cx, |s, cx| s.restart_worker(wid, cx));
                    }),
                )
                .child(
                    ui::button(
                        SharedString::from(format!("proc-worker-stop-{pid}")),
                        t("ui.processes.stop_short"),
                        ButtonKind::Danger,
                    )
                    .disabled(self.action_busy)
                    .on_click(move |_, _, cx| {
                        let wid = wid_stop.clone();
                        e_s.update(cx, |s, cx| s.stop_worker(wid, cx));
                    }),
                );
        } else if p_info.role == ProcessRole::Island && p_info.can_restart {
            // The island is the window's child process: stopping and
            // starting it again is the supervisor's job, not a terminate
            actions = actions.child(
                ui::button(
                    SharedString::from(format!("proc-island-restart-{pid}")),
                    t("ui.processes.restart_short"),
                    ButtonKind::Default,
                )
                .disabled(self.action_busy)
                .on_click(|_, _, _| crate::island_supervisor::restart()),
            );
        } else if p_info.role == ProcessRole::Ui && p_info.can_restart {
            actions = actions.child(
                ui::button(
                    SharedString::from(format!("proc-row-restart-{pid}")),
                    t("ui.processes.restart_short"),
                    ButtonKind::Default,
                )
                .disabled(self.action_busy)
                .on_click(|_, _, cx| host::restart_ui(cx)),
            );
        } else if p_info.role == ProcessRole::Core && p_info.can_restart && !service_mode {
            let e_r = entity.clone();
            actions = actions.child(
                ui::button(
                    SharedString::from(format!("proc-row-restart-{pid}")),
                    t("ui.processes.restart_short"),
                    ButtonKind::Default,
                )
                .disabled(self.action_busy)
                .on_click(move |_, _, cx| {
                    e_r.update(cx, |s, cx| s.restart_core(cx));
                }),
            );
        }

        // An older core still reports the running session agent as closable:
        // the service starts a new one at once, so the button would only ask
        // for an administrator and then fail to report the replacement
        let service_agent = p_info.role == ProcessRole::SessionAgent && !p_info.is_orphan;
        if p_info.can_terminate && p_info.worker_id.is_none() && !service_agent {
            let e_t = entity;
            let exe = p_info.exe_name.clone();
            actions = actions.child(
                ui::button(
                    SharedString::from(format!("proc-terminate-{pid}")),
                    t("ui.processes.terminate_btn"),
                    ButtonKind::Danger,
                )
                .disabled(self.action_busy)
                .on_click(move |_, window, cx| Processes::confirm_terminate(e_t.clone(), pid, exe.clone(), window, cx)),
            );
        } else if p_info.is_primary || service_agent {
            actions = actions.child(
                div()
                    .px(theme::S2)
                    .py(px(2.))
                    .text_size(theme::FS_SMALL)
                    .text_color(pal.text_2)
                    .child(t("ui.processes.protected")),
            );
        }

        ui::card(cx)
            .gap(theme::S2)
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
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(theme::FS_SMALL)
                                    .text_color(role_color)
                                    .child(t(role_key(p_info.role))),
                            )
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(p_info.exe_name.clone()))
                            .when_some(p_info.worker_id.as_ref(), |d, wid| d.child(ui::muted(format!("[{wid}]"), cx)))
                            .when_some(p_info.session_id, |d, sid| d.child(ui::muted(format!("Session {sid}"), cx))),
                    )
                    .child(actions),
            )
            .child(ui::muted(metrics.join("  •  "), cx))
            .when_some(p_info.args_summary.as_ref(), |d, args| d.child(ui::mono(args.clone()).text_color(pal.text_2)))
    }
}

fn kpi_card(id: impl Into<SharedString>, label: String, value: String, sub: String, cx: &App) -> gpui_kit::Div {
    let p = cx.palette();
    ui::card(cx)
        .flex_1()
        .min_w(px(165.))
        .gap(px(2.))
        .child(div().id(id.into()).text_size(theme::FS_SMALL).text_color(p.text_2).child(label))
        .child(div().text_size(theme::FS_TITLE).font_weight(FontWeight::SEMIBOLD).child(value))
        .child(ui::muted(sub, cx))
}

impl Render for Processes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snap) = self.core.read(cx).snap().cloned() else {
            return ui::page("processes", t("ui.nav.processes")).into_any_element();
        };
        let (svc, needs_update) = self.effective_service_info(&snap);
        ui::page("processes", t("ui.nav.processes"))
            .scroll(self.scroll.clone())
            .child(self.kpi_row(&snap, &svc, cx))
            .child(self.lifecycle_section(&snap, cx))
            .child(self.process_list_section(cx))
            .child(self.service_section(&svc, needs_update, cx))
            .child(self.performance_section(&snap, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, MouseButton, TestAppContext};
    use serde_json::json;

    use crate::app::{self, RouteName};
    use crate::testing::{Answer, Harness, press_at, release_at};

    fn press_scrolled(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, id: &'static str) {
        let pos = h.on(cx, w, |window, _| window.find(id).bounds().center());
        h.on(cx, w, |window, cx| {
            press_at(window, pos, MouseButton::Left, 1, cx);
            release_at(window, pos, MouseButton::Left, 1, cx);
        });
        for _ in 0..2 {
            h.on(cx, w, |window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            });
        }
        h.settle(cx);
    }

    fn sample_processes() -> serde_json::Value {
        json!({
            "timestamp_ms": 1700000000000u64,
            "core_pid": 14200,
            "service_mode": false,
            "service": {
                "installed": false,
                "state": "not_installed",
                "pid": null,
                "start_type": "none",
                "service_name": "KikuLink",
                "binary_path": null,
                "running_as_service": false
            },
            "processes": [
                {
                    "pid": 31000,
                    "parent_pid": 8196,
                    "exe_name": "kikulink-core.exe",
                    "role": "session_agent",
                    "is_primary": false,
                    "is_orphan": false,
                    "can_terminate": true,
                    "can_restart": false,
                    "session_id": 1,
                    "threads": 30,
                    "working_set_bytes": 47000000,
                    "private_bytes": 30000000,
                    "cpu_percent": 0.1,
                    "cpu_time_ms": 900,
                    "uptime_secs": 686,
                    "priority": "normal",
                    "power_throttling_disabled": false,
                    "image_path": "C:\\Program Files\\KikuLink Service\\kikulink-core.exe",
                    "args_summary": "--agent --child --service-pipe"
                },
                {
                    "pid": 14200,
                    "parent_pid": 1200,
                    "exe_name": "kikulink-core.exe",
                    "role": "core",
                    "is_primary": true,
                    "is_orphan": false,
                    "can_terminate": false,
                    "can_restart": true,
                    "session_id": 1,
                    "threads": 12,
                    "working_set_bytes": 42000000,
                    "private_bytes": 24000000,
                    "cpu_percent": 1.2,
                    "cpu_time_ms": 12000,
                    "uptime_secs": 300,
                    "priority": "normal",
                    "power_throttling_disabled": true,
                    "image_path": "C:\\Program Files\\KikuLink\\kikulink-core.exe",
                    "args_summary": "--background"
                },
                {
                    "pid": 20010,
                    "parent_pid": 9999,
                    "exe_name": "kikulink-core.exe",
                    "role": "orphan",
                    "is_primary": false,
                    "is_orphan": true,
                    "can_terminate": true,
                    "can_restart": false,
                    "session_id": 1,
                    "threads": 4,
                    "working_set_bytes": 12000000,
                    "private_bytes": 8000000,
                    "cpu_percent": 0.0,
                    "cpu_time_ms": 100,
                    "uptime_secs": 90,
                    "priority": "normal",
                    "power_throttling_disabled": false,
                    "image_path": "C:\\Program Files\\KikuLink\\kikulink-core.exe",
                    "args_summary": "--stream-worker"
                }
            ],
            "total_working_set_bytes": 54000000,
            "total_cpu_percent": 1.2,
            "orphan_count": 1
        })
    }

    #[gpui_kit::test]
    fn processes_page_loads_cleans_orphans_and_saves_tuning(cx: &mut TestAppContext) {
        // The Processes page is a developer-mode surface now
        let mut snap = crate::testing::snapshot();
        snap["settings"]["developer_mode"] = serde_json::json!(true);
        let mut h = Harness::start(cx, snap);
        h.answer("app.processes", Answer::Ok(sample_processes()));
        h.answer("app.cleanup_orphans", Answer::Ok(json!({"terminated_pids": [20010], "failed_pids": []})));
        h.answer("settings.set", Answer::Ok(json!({"le_audio_deferred": false})));

        cx.update(|cx| app::navigate(RouteName::Processes, cx));
        let (w, _) =
            h.open_sized(cx, (960., 700.), |window, cx| cx.new(|cx| crate::shell::MainWindow::new(window, cx)));
        h.settle(cx);

        assert!(h.methods().iter().any(|m| m == "app.processes"));

        // The service's session agent cannot be closed from here: the service
        // starts another one straight away
        assert!(h.on(cx, w, |window, _| window.try_find("proc-copy-31000").is_some()));
        assert!(h.on(cx, w, |window, _| window.try_find("proc-terminate-31000").is_none()));

        // Click Clean Up Orphans and verify RPC.
        press_scrolled(&mut h, cx, w, "proc-cleanup-orphans");
        assert!(h.methods().iter().any(|m| m == "app.cleanup_orphans"));

        // Toggle Disable Power Throttling -> settings.set carries disable_power_throttling = false.
        press_scrolled(&mut h, cx, w, "proc-power-throttling");
        let saved = h.calls("settings.set").into_iter().last().expect("settings.set called");
        assert_eq!(saved["settings"]["disable_power_throttling"], false);

        // Apply Lite then Balanced -> Balanced resets all fields including ui_idle_exit_minutes.
        press_scrolled(&mut h, cx, w, "preset-lite");
        let lite = h.calls("settings.set").into_iter().last().expect("lite settings.set");
        assert_eq!(lite["settings"]["process_priority"], "below_normal");
        assert_eq!(lite["settings"]["ui_priority"], "below_normal");
        assert_eq!(lite["settings"]["dynamic_streaming_boost"], true);
        assert_eq!(lite["settings"]["battery_eco_mode"], true);
        assert_eq!(lite["settings"]["ui_idle_exit_minutes"], 1);

        press_scrolled(&mut h, cx, w, "preset-balanced");
        let bal = h.calls("settings.set").into_iter().last().expect("balanced settings.set");
        assert_eq!(bal["settings"]["process_priority"], "normal");
        assert_eq!(bal["settings"]["ui_priority"], "normal");
        assert_eq!(bal["settings"]["disable_power_throttling"], true);
        assert_eq!(bal["settings"]["background_eco_qos"], true);
        assert_eq!(bal["settings"]["dynamic_streaming_boost"], false);
        assert_eq!(bal["settings"]["battery_eco_mode"], false);
        assert_eq!(bal["settings"]["ui_idle_exit_minutes"], 3);

        // Toggle new independent switches.
        press_scrolled(&mut h, cx, w, "proc-background-eco-qos");
        let bg = h.calls("settings.set").into_iter().last().expect("background eco qos");
        assert_eq!(bg["settings"]["background_eco_qos"], false);
    }
}
