//! Settings: the general ones only: language, theme, startup, notifications,
//! updates, developer mode, the settings folder. (A device's buttons and
//! remembered volume are on Audio Devices; LE Audio and its GMAP low latency
//! are chosen per profile.)

use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, WeakEntity, Window, div, px,
};
use ipc::{Method, Msg, SIGNAL_ALERT_THRESHOLDS, Settings as CoreSettings, Snapshot, UpdateState};
use ui_model::i18n::{LANGUAGES, t, tm};
use ui_model::t;

use crate::app::{self, NoticeKind};
use crate::core::Core;
use crate::host::{self, HostState, LM_STUDIO_DEFAULT_URL, UpdatePhase, UpdateUnavailable};
use crate::theme;
use crate::ui::ai;
use crate::ui::dialog::{self, Question};
use crate::ui::{self, BannerKind, ButtonKind, Choice, IconName, icon};
use std::path::{Path, PathBuf};

/// The theme, here and on the setup's last step
pub fn theme_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let choices = vec![
        Choice::new("system".to_owned(), t("settings.theme_system")),
        Choice::new("light".to_owned(), t("settings.theme_light")),
        Choice::new("dark".to_owned(), t("settings.theme_dark")),
    ];
    ui::setting_row(cx).child(div().child(t("settings.theme"))).child(ui::segmented(
        "theme",
        &settings.theme,
        choices,
        |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.theme = v, cx);
        },
    ))
}

/// The order of the saved devices on Home, in the side list and in Audio
/// Devices
fn device_order_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let choices = vec![
        Choice::new("name".to_owned(), t("settings.device_order_name")),
        Choice::new("added".to_owned(), t("settings.device_order_added")),
    ];
    let value = if settings.device_order == "added" { "added" } else { "name" }.to_owned();
    ui::setting_row(cx).child(div().child(t("settings.device_order"))).child(ui::segmented(
        "device-order",
        &value,
        choices,
        |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.device_order = v, cx);
        },
    ))
}

/// When the low battery notice comes, here and on the setup's last step
pub fn battery_low_choice(settings: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
    let mut choices: Vec<Choice<u8>> =
        [20u8, 10, 5].into_iter().map(|p| Choice::new(p, t!("ui.settings.battery_low_below", p))).collect();
    choices.push(Choice::new(0, t("ui.settings.battery_low_never")));
    ui::field(
        t("ui.settings.battery_low"),
        Some(t("ui.settings.battery_low_hint").into()),
        None,
        ui::select_labelled(
            "battery-low",
            t("ui.settings.battery_low"),
            &settings.battery_low_percent,
            choices,
            false,
            |v: &u8, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.battery_low_percent = v, cx);
            },
        ),
        cx,
    )
}

fn eq_preset_label(preset: u32) -> String {
    match preset {
        1 => t("ui.diag.eq_preset_1"),
        2 => t("ui.diag.eq_preset_2"),
        3 => t("ui.diag.eq_preset_3"),
        4 => t("ui.diag.eq_preset_4"),
        5 => t("ui.diag.eq_preset_5"),
        _ => t("ui.diag.eq_preset_0"),
    }
}

/// The keys offered for the stream restart (Settings > Shortcut keys); one
/// saved by hand that is not among them is offered too
const RESYNC_KEYS: &[&str] = &["ctrl+alt+r", "ctrl+alt+s", "ctrl+shift+f9", "ctrl+alt+f12"];

/// "ctrl+alt+r" as shown: "Ctrl+Alt+R"
fn key_label(spec: &str) -> String {
    spec.split('+')
        .map(|p| match p.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "win" => "Win".to_owned(),
            key => key.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The stream restart key (stream.resync): none or one of [`RESYNC_KEYS`]
fn resync_key_choice(settings: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
    let mut keys: Vec<&str> = RESYNC_KEYS.to_vec();
    let saved = settings.resync_hotkey.as_str();
    if !saved.is_empty() && !keys.contains(&saved) {
        keys.push(saved);
    }
    let mut choices = vec![Choice::new(String::new(), t("ui.settings.resync_key_none"))];
    choices.extend(keys.into_iter().map(|k| Choice::new(k.to_owned(), key_label(k))));
    ui::field(
        t("ui.settings.resync_key"),
        Some(t("ui.settings.resync_key_hint").into()),
        None,
        ui::select_labelled(
            "resync-key",
            t("ui.settings.resync_key"),
            &settings.resync_hotkey,
            choices,
            false,
            |v: &String, _, cx| {
                let v = v.clone();
                app::save_settings(move |s| s.resync_hotkey = v, cx);
            },
        ),
        cx,
    )
}

/// Where the flyout opens from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlyoutFrom {
    None,
    Tray,
    Quick,
}

pub struct Settings {
    core: Entity<Core>,
    host: Entity<HostState>,
    lm_url: Entity<InputState>,
    lm_url_synced: Option<String>,
    lm_models: Vec<String>,
    lm_testing: bool,
    lm_status: Option<Result<usize, String>>,
    _subs: Vec<Subscription>,
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Settings {
        let core = app::core(cx);
        let host = host::state(cx);
        let mut subs = vec![cx.observe(&core, |_, _, cx| cx.notify()), cx.observe(&host, |_, _, cx| cx.notify())];
        let lm_url = cx.new(|cx| InputState::new(window, cx).placeholder(LM_STUDIO_DEFAULT_URL));
        subs.push(cx.subscribe_in(&lm_url, window, |this: &mut Self, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.save_lm_url(cx);
            }
        }));
        Settings {
            core,
            host,
            lm_url,
            lm_url_synced: None,
            lm_models: Vec::new(),
            lm_testing: false,
            lm_status: None,
            _subs: subs,
        }
    }

    fn save_lm_url(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.lm_url.read(cx).value().trim().to_owned();
        let saved = self.core.read(cx).snap().map(|s| s.settings.lm_studio_url.clone()).unwrap_or_default();
        self.lm_url_synced = Some(trimmed.clone());
        if trimmed != saved {
            app::save_settings(move |s| s.lm_studio_url = trimmed, cx);
        }
    }

    fn test_lm_studio(&mut self, cx: &mut Context<Self>) {
        self.save_lm_url(cx);
        let url = self.lm_url.read(cx).value().trim().to_owned();
        self.lm_testing = true;
        self.lm_status = None;
        cx.notify();
        let task = host::lm_studio_models(url, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.lm_testing = false;
                match outcome {
                    Ok(models) => {
                        let count = models.len();
                        this.lm_models = models;
                        this.lm_status = Some(Ok(count));
                    }
                    Err(e) => {
                        this.lm_status = Some(Err(ai::error_text(&e)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn check_now(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<UpdateState>(Method::AppCheckUpdate, cx);
        cx.spawn(async move |_, cx: &mut AsyncApp| match task.await {
            Ok(u) if u.available.is_none() => {
                cx.update(|cx| app::notify(t!("update.uptodate", &u.current_version), NoticeKind::Info, cx));
            }
            Ok(_) => {}
            // A failed check stays in the section (UpdateState.error) with the
            // link to the releases page; other failures (no core) are a notice
            Err(e) if e.code != "update.failed" => {
                cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx));
            }
            Err(_) => {}
        })
        .detach();
    }

    fn quit(window: &mut Window, cx: &mut App) {
        dialog::ask(
            Question::new(t("ui.settings.quit")).confirm(t("ui.settings.quit")).danger(),
            |_, _| div().child(t("ui.settings.quit_confirm")).into_any_element(),
            |_, cx| {
                let quit = app::request::<serde_json::Value>(Method::AppQuit, cx);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    let Err(e) = quit.await else { return };
                    // A core that runs as a service stays: app.close closes
                    // the window and the tray icon instead
                    cx.update(|cx| {
                        if e.code == "ipc.not_in_service" {
                            app::send(Method::AppClose, cx);
                        } else {
                            app::notify(app::error_text(&e), NoticeKind::Error, cx);
                        }
                    });
                })
                .detach();
            },
            window,
            cx,
        );
    }

    fn appearance(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        let language =
            if LANGUAGES.iter().any(|(code, _)| *code == s.language) { s.language.clone() } else { "en".into() };
        let languages = LANGUAGES.iter().map(|(code, name)| Choice::new((*code).to_owned(), *name)).collect();
        ui::section(t("ui.settings.appearance"), None, cx)
            .child(ui::field(
                t("settings.language"),
                None,
                None,
                ui::select("language", &language, languages, false, |v: &String, _, cx| {
                    let v = v.clone();
                    app::save_settings(move |s| s.language = v, cx);
                }),
                cx,
            ))
            .child(theme_choice(s, cx))
            .child(device_order_choice(s, cx))
    }

    fn startup(&self, snap: &Snapshot, cx: &App) -> impl IntoElement + use<> {
        let s = &snap.settings;
        let from = if s.flyout_with_quick_settings {
            FlyoutFrom::Quick
        } else if s.tray_click_opens_window {
            FlyoutFrom::None
        } else {
            FlyoutFrom::Tray
        };
        let hint: Vec<String> = [
            (from != FlyoutFrom::Tray).then(|| t("ui.settings.flyout_from_hint")),
            (!host::mica()).then(|| t("ui.settings.flyout_from_win11")),
        ]
        .into_iter()
        .flatten()
        .collect();
        let hint = (!hint.is_empty()).then(|| SharedString::from(hint.join(" ")));
        ui::section(t("ui.settings.startup"), None, cx)
            // The service add-on starts with Windows whatever this says: on
            // and not changeable while connected to it
            .child(ui::toggle(
                "start-with-windows",
                t("settings.start_with_windows"),
                None,
                s.start_with_windows || snap.service_mode,
                snap.service_mode,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.start_with_windows = v, cx);
                },
                cx,
            ))
            // At logon: on starts KikuLink with --background (only the tray
            // icon), off opens the window; it applies only with Windows
            .child(ui::toggle(
                "start-minimized",
                t("ui.settings.start_minimized"),
                Some(t("ui.settings.start_minimized_logon").into()),
                s.start_minimized,
                !s.start_with_windows || snap.service_mode,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.start_minimized = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "minimize-to-tray",
                t("settings.minimize_to_tray"),
                None,
                s.minimize_to_tray,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.minimize_to_tray = v, cx);
                },
                cx,
            ))
            // Off the tray icon, the icon's click opens the main window.
            // Quick Settings are Windows 11's, as Mica is
            .child(ui::field(
                t("ui.settings.flyout_from"),
                hint,
                None,
                ui::select(
                    "flyout-from",
                    &from,
                    vec![
                        Choice::new(FlyoutFrom::None, t("ui.settings.flyout_from_none")),
                        Choice::new(FlyoutFrom::Tray, t("ui.settings.flyout_from_tray")),
                        Choice::new(FlyoutFrom::Quick, t("ui.settings.flyout_from_quick")).disabled(!host::mica()),
                    ],
                    false,
                    |v: &FlyoutFrom, _, cx| {
                        let v = *v;
                        app::save_settings(
                            move |s| {
                                s.tray_click_opens_window = v != FlyoutFrom::Tray;
                                s.flyout_with_quick_settings = v == FlyoutFrom::Quick;
                            },
                            cx,
                        );
                    },
                ),
                cx,
            ))
    }

    fn notifications(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        ui::section(t("ui.settings.notifications"), None, cx)
            .child(ui::toggle(
                "notify-connected",
                t("ui.settings.notify_connected"),
                None,
                s.notify_connected,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_connected = v, cx);
                },
                cx,
            ))
            .child(battery_low_choice(s, cx))
    }

    /// Weak-signal alerts and the game audio EQ (both apply to the stream,
    /// so they are general settings, not an audio device's)
    fn sound_and_alerts(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        let threshold = if SIGNAL_ALERT_THRESHOLDS.contains(&s.signal_alert_threshold) {
            s.signal_alert_threshold
        } else {
            SIGNAL_ALERT_THRESHOLDS[0]
        };
        let thresholds: Vec<Choice<i32>> =
            SIGNAL_ALERT_THRESHOLDS.iter().map(|v| Choice::new(*v, t!("ui.diag.signal_value", *v))).collect();
        let presets: Vec<Choice<u32>> = (0..=5).map(|p| Choice::new(p, eq_preset_label(p))).collect();
        ui::section(t("ui.settings.sound_and_alerts"), None, cx)
            .child(ui::toggle(
                "signal-alert-enabled",
                t("settings.signal_alert_enabled"),
                Some(t("settings.signal_alert_enabled_hint").into()),
                s.signal_alert_enabled,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.signal_alert_enabled = v, cx);
                },
                cx,
            ))
            .child(ui::field(
                t("settings.signal_alert_threshold"),
                None,
                None,
                ui::select_labelled(
                    "signal-alert-threshold",
                    t("settings.signal_alert_threshold"),
                    &threshold,
                    thresholds,
                    !s.signal_alert_enabled,
                    |v: &i32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.signal_alert_threshold = v, cx);
                    },
                ),
                cx,
            ))
            .child(ui::toggle(
                "eq-enabled",
                t("settings.eq_enabled"),
                Some(t("settings.eq_enabled_hint").into()),
                s.eq_enabled,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.eq_enabled = v, cx);
                },
                cx,
            ))
            .child(ui::field(
                t("settings.eq_preset"),
                None,
                None,
                ui::select_labelled(
                    "eq-preset",
                    t("settings.eq_preset"),
                    &s.eq_preset,
                    presets,
                    !s.eq_enabled,
                    |v: &u32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.eq_preset = v, cx);
                    },
                ),
                cx,
            ))
    }

    fn shortcuts(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        ui::section(t("ui.settings.shortcuts"), None, cx).child(resync_key_choice(s, cx))
    }

    fn updates(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (s, update) = (&snap.settings, &snap.update);
        let phase = self.host.read(cx).update.clone();
        let check = ui::button("check-update", t("update.check"), ButtonKind::Default)
            .icon(icon(IconName::ArrowSync))
            .loading(update.checking)
            .disabled(update.checking)
            .on_click(cx.listener(|this, _, _, cx| this.check_now(cx)));
        let failed = (!update.checking).then_some(update.error.as_ref()).flatten();
        ui::section(t("ui.settings.updates"), Some(check.into_any_element()), cx)
            .when_some(failed, |d, message| d.child(update_check_failed(message, cx)))
            .when_some(update.available.as_ref(), |d, u| {
                let can_install = matches!(phase, UpdatePhase::Idle | UpdatePhase::Failed { .. });
                let manifest = u.manifest_url.clone();
                let mb = |bytes: u64| format!("{:.1}", bytes as f64 / 1_048_576.);
                let progress = match &phase {
                    UpdatePhase::Unavailable { reason: UpdateUnavailable::Portable } => t("ui.update.portable"),
                    UpdatePhase::Unavailable { reason: UpdateUnavailable::Unsigned } => t("ui.update.unsigned"),
                    UpdatePhase::Idle => String::new(),
                    UpdatePhase::Downloading { version, downloaded, total } => {
                        let version = if version.is_empty() { &u.version } else { version };
                        let size = match total {
                            Some(total) => format!("{} / {} MB", mb(*downloaded), mb(*total)),
                            None => format!("{} MB", mb(*downloaded)),
                        };
                        t!("ui.update.downloading", version, size)
                    }
                    UpdatePhase::Waiting { version } => t!("ui.update.waiting", version),
                    UpdatePhase::Installing { version } => t!("ui.update.installing", version),
                    UpdatePhase::Failed { code, .. } => t!("ui.update.failed", code),
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(theme::S1)
                    .child(t!("ui.settings.update_available", &u.version, &update.current_version))
                    .when(!progress.is_empty(), |d| d.child(ui::hint(progress, cx)));
                let actions = ui::inline().when(can_install, |d| {
                    d.child(
                        ui::button("install-update", t("ui.update.install"), ButtonKind::Strong)
                            .icon(icon(IconName::ArrowSync))
                            .on_click(move |_, _, cx| host::update_install(&manifest, cx)),
                    )
                });
                d.child(ui::banner(
                    BannerKind::Info,
                    Some(t("update.available_title").into()),
                    Some(body.into_any_element()),
                    Some(actions.into_any_element()),
                    None,
                    cx,
                ))
            })
            .child(ui::toggle(
                "check-updates",
                t("settings.check_updates_on_startup"),
                None,
                s.check_updates_on_startup,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.check_updates_on_startup = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "include-prereleases",
                t("settings.include_prereleases"),
                None,
                s.include_prereleases,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.include_prereleases = v, cx);
                },
                cx,
            ))
    }

    fn ai_assistant(
        &mut self,
        s: &CoreSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if self.lm_url_synced.as_deref() != Some(s.lm_studio_url.as_str()) {
            let val = s.lm_studio_url.clone();
            self.lm_url.update(cx, |state, cx| state.set_value(val.clone(), window, cx));
            self.lm_url_synced = Some(val);
        }
        let test = ui::button("lm-studio-test", t("ui.settings.ai_test"), ButtonKind::Default)
            .icon(icon(IconName::ArrowSync))
            .loading(self.lm_testing)
            .disabled(self.lm_testing)
            .on_click(cx.listener(|this, _, _, cx| this.test_lm_studio(cx)));

        let mut model_choices = vec![Choice::new(String::new(), t("ai.model_auto"))];
        if !s.lm_studio_model.is_empty() && !self.lm_models.iter().any(|m| m == &s.lm_studio_model) {
            model_choices.push(Choice::new(s.lm_studio_model.clone(), s.lm_studio_model.clone()));
        }
        for m in &self.lm_models {
            model_choices.push(Choice::new(m.clone(), m.clone()));
        }
        let model_control = div()
            .flex()
            .items_center()
            .gap(theme::S2)
            .child(div().min_w(px(220.)).child(ui::select_labelled(
                "lm-studio-model",
                t("ui.settings.ai_model"),
                &s.lm_studio_model,
                model_choices,
                false,
                |v: &String, _, cx| {
                    let v = v.clone();
                    app::save_settings(move |s| s.lm_studio_model = v, cx);
                },
            )))
            .child(
                ui::icon_button("lm-studio-refresh", IconName::ArrowSync, t("ui.settings.ai_refresh"))
                    .disabled(self.lm_testing)
                    .on_click(cx.listener(|this, _, _, cx| this.test_lm_studio(cx))),
            );

        let status_banner = self.lm_status.as_ref().map(|res| match res {
            Ok(0) => ui::banner(
                BannerKind::Warn,
                Some(t("ai.connected_no_model").into()),
                Some(div().child(ui::hint(t("ai.connect_hint"), cx)).into_any_element()),
                None,
                None,
                cx,
            ),
            Ok(n) => ui::banner(BannerKind::Good, Some(t!("ai.connected_models", *n).into()), None, None, None, cx),
            Err(msg) => ui::banner(
                BannerKind::Error,
                Some(t("ai.failed_title").into()),
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::S1)
                        .child(ui::text(msg.clone()))
                        .child(ui::hint(t("ai.connect_hint"), cx))
                        .into_any_element(),
                ),
                None,
                None,
                cx,
            ),
        });

        ui::section(t("ui.settings.ai"), Some(test.into_any_element()), cx)
            .child(ui::hint(t("ui.settings.ai_hint"), cx))
            .child(ui::field(
                t("ui.settings.ai_url"),
                Some(t("ui.settings.ai_url_hint").into()),
                None,
                Input::new(&self.lm_url).aria_label(t("ui.settings.ai_url")).w(px(280.)),
                cx,
            ))
            .child(ui::field(
                t("ui.settings.ai_model"),
                Some(t("ui.settings.ai_model_hint").into()),
                None,
                model_control,
                cx,
            ))
            .children(status_banner)
    }

    fn advanced(&self, snap: &Snapshot, cx: &App) -> impl IntoElement + use<> {
        let config_dir = snap.config_dir.clone();
        ui::section(t("ui.settings.advanced"), None, cx)
            .child(ui::toggle(
                "developer-mode",
                t("ui.settings.developer_mode"),
                Some(t("ui.settings.developer_mode_hint").into()),
                snap.settings.developer_mode,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.developer_mode = v, cx);
                },
                cx,
            ))
            // A core that runs as a service keeps its folder protected
            .when(!snap.service_mode, |d| {
                let config_dir = config_dir.clone();
                d.child(
                    ui::setting_row(cx)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(t("ui.settings.config_folder"))
                                .child(ui::hint(config_dir.clone(), cx).font_family(theme::FONT_MONO)),
                        )
                        .child(
                            ui::button("open-config", t("ui.settings.open_config_folder"), ButtonKind::Default)
                                .icon(icon(IconName::FolderOpen))
                                .on_click(move |_, _, cx| host::open_folder(&config_dir, cx)),
                        ),
                )
            })
            .when(!snap.service_mode, |d| {
                let config_dir = config_dir.clone();
                d.child(
                    ui::setting_row(cx).child(div().child(t("ui.settings.clear_cache"))).child(
                        ui::button("clear-cache", t("ui.settings.clear_cache_button"), ButtonKind::Default)
                            .icon(icon(IconName::Wrench))
                            .on_click(move |_, window, cx| {
                                Self::clear_cache(window, cx, PathBuf::from(config_dir.clone()))
                            }),
                    ),
                )
            })
            .child(
                ui::setting_row(cx).child(div().child(t("ui.setup.title"))).child(
                    ui::button("run-setup", t("ui.settings.run_setup"), ButtonKind::Default)
                        .icon(icon(IconName::Play))
                        .on_click(|_, _, cx| app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx))),
                ),
            )
    }

    fn clear_cache(window: &mut Window, cx: &mut App, config_dir: PathBuf) {
        dialog::ask(
            dialog::Question::new(t("ui.settings.clear_cache_title"))
                .confirm(t("ui.settings.clear_cache_confirm"))
                .cancel(t("ui.settings.clear_cache_cancel"))
                .danger()
                .warn(),
            |_, _| div().child(t("ui.settings.clear_cache_body")).into_any_element(),
            move |_, cx| {
                let dir = config_dir.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| clear_cache_dirs(&dir)));
                    match result {
                        Ok(Ok(deleted)) => {
                            cx.update(|cx| {
                                app::notify(t!("ui.settings.clear_cache_done", deleted), NoticeKind::Info, cx)
                            });
                        }
                        Ok(Err(e)) => {
                            cx.update(|cx| app::notify(e.to_string(), NoticeKind::Error, cx));
                        }
                        Err(_) => {
                            cx.update(|cx| app::notify(t("ui.settings.clear_cache_failed"), NoticeKind::Error, cx));
                        }
                    }
                })
                .detach();
            },
            window,
            cx,
        );
    }
}

/// Deletes cache directories and files under `config_dir`, keeping user
/// data (settings, pairings, devices, adapters, backups). Returns how many
/// entries were deleted.
fn clear_cache_dirs(config_dir: &Path) -> std::io::Result<u64> {
    let mut deleted: u64 = 0;

    let cache_entries = ["logs", "firmware", "pairing/le_gatt_cache.txt"];

    for entry in cache_entries {
        let path = config_dir.join(entry);
        if path.is_dir() {
            let n = remove_dir_count(&path)?;
            deleted += n;
            std::fs::remove_dir_all(&path)?;
        } else if path.is_file() {
            std::fs::remove_file(&path)?;
            deleted += 1;
        }
    }

    // Clear subdirectories of logs (old day folders, hci, crash, probe,
    // bundles) but keep the logs dir itself
    if let Ok(entries) = std::fs::read_dir(config_dir.join("logs")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let n = remove_dir_count(&path)?;
                deleted += n;
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }

    let driver_progress = config_dir.join("adapters/driver-progress.json");
    if driver_progress.is_file() {
        std::fs::remove_file(&driver_progress)?;
        deleted += 1;
    }

    Ok(deleted)
}

/// Counts files recursively under `dir` (not the dir itself)
fn remove_dir_count(dir: &Path) -> std::io::Result<u64> {
    let mut n: u64 = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                n += remove_dir_count(&path)?;
            } else {
                n += 1;
            }
        }
    }
    Ok(n)
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snap) = self.core.read(cx).snap().cloned() else { return div().into_any_element() };
        ui::page("settings", t("settings.header"))
            .child(self.appearance(&snap.settings, cx))
            .child(self.startup(&snap, cx))
            .child(self.notifications(&snap.settings, cx))
            .child(self.sound_and_alerts(&snap.settings, cx))
            .child(self.shortcuts(&snap.settings, cx))
            .child(self.updates(&snap, cx))
            .child(self.ai_assistant(&snap.settings, window, cx))
            .child(self.advanced(&snap, cx))
            .child(
                div().flex().child(
                    ui::button("quit", t("ui.settings.quit"), ButtonKind::Danger)
                        .icon(icon(IconName::Power))
                        .on_click(|_, window, cx| Settings::quit(window, cx)),
                ),
            )
            .into_any_element()
    }
}

/// A failed update check (update.error). The server is checked directly;
/// no GitHub release page is opened or offered as a fallback.
pub fn update_check_failed(message: &Msg, cx: &App) -> impl IntoElement + use<> {
    let text = tm(Some(message));
    let text = if text.is_empty() { t("update.error") } else { text };
    let body: AnyElement = div().child(text).into_any_element();
    ui::banner(BannerKind::Error, Some(t("update.check").into()), Some(body), None, None, cx)
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[gpui_kit::test]
    fn lm_studio_settings_tests_connection_and_populates_models(cx: &mut TestAppContext) {
        let _guard = host::mock_lm_studio(
            Some(Box::new(|_| Ok(vec!["qwen2.5-7b-instruct".into(), "gemma-3-12b-it".into()]))),
            None,
        );
        let mut h = Harness::start(cx, snapshot());
        let (w, view) = h.open_sized(cx, (900., 1500.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
        h.on(cx, w, |window, cx| window.click("lm-studio-test", cx));
        cx.read(|cx| {
            let s = view.read(cx);
            assert!(!s.lm_testing);
            assert_eq!(s.lm_status, Some(Ok(2)));
            assert_eq!(s.lm_models, vec!["qwen2.5-7b-instruct", "gemma-3-12b-it"]);
        });
    }
}
