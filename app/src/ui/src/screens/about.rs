//! About: application version, runtime & updater details, software updates and
//! downloads via the KikuLink web portal (`https://dashsecurity.kpltgroup.com/kikulink`),
//! quick documentation/folder links, and third-party software credits + virtual
//! audio devices dialog (issue #86).

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, AsyncApp, Context, Div, Entity, FontWeight, Image, ImageFormat, IntoElement, ParentElement as _,
    Render, Styled as _, WeakEntity, Window, div, img, px,
};
use ipc::{AudioDevice, Method};
use ui_model::i18n::t;
use ui_model::links::{LINKS, portal_download_url, wireless_docs_url};
use ui_model::t;
use ui_model::view::about::{
    Licenses, UpdateChannel, VersionSummary, arch_label, format_version_summary, licenses, version_tag,
};

use crate::app::{self, NoticeKind};
use crate::core::Core;
use crate::host::{self, ServiceState, UpdatePhase, UpdateUnavailable};
use crate::theme::{self, ActivePalette as _};
use crate::ui::cable_notes::{CablesDialog, Reload};
use crate::ui::update;
use crate::ui::{self, BannerKind, ButtonKind, IconName, icon};

const APP_ICON: &[u8] = include_bytes!("../../resources/app-icon.png");

pub struct About {
    core: Entity<Core>,
    icon: Arc<Image>,
    /// The cables' dialog, with Windows' outputs read when it opens
    cables: Entity<CablesDialog>,
    cables_open: bool,
    devices_key: String,
    service_state: Option<ServiceState>,
}

impl About {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> About {
        let core = app::core(cx);
        let devices_key = ui::audio_devices_key(core.read(cx).snap());
        cx.observe(&core, |this, core, cx| {
            let key = ui::audio_devices_key(core.read(cx).snap());
            if key != this.devices_key {
                this.devices_key = key;
                if this.cables_open {
                    this.load_devices(cx);
                }
            }
            cx.notify();
        })
        .detach();
        cx.observe(&host::state(cx), |_, _, cx| cx.notify()).detach();
        let service_task = host::service_state(cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let state = service_task.await;
            let _ = this.update(cx, |this, cx| {
                this.service_state = Some(state);
                cx.notify();
            });
        })
        .detach();
        let weak = cx.weak_entity();
        let reload: Reload = Rc::new(move |cx| {
            let _ = weak.update(cx, |this: &mut About, cx| this.load_devices(cx));
        });
        let cables = cx.new(|cx| CablesDialog::new(reload, cx));
        About {
            core,
            icon: Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON.to_vec())),
            cables,
            cables_open: false,
            devices_key,
            service_state: None,
        }
    }

    fn load_devices(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<Vec<AudioDevice>>(Method::AudioDevices, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(list) = task.await else { return };
            let _ = this.update(cx, |this, cx| this.cables.update(cx, |d, cx| d.set_devices(Some(&list), cx)));
        })
        .detach();
    }

    fn open_cables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cables.update(cx, |d, cx| d.set_devices(None, cx));
        self.load_devices(cx);
        self.cables_open = true;
        let weak = cx.weak_entity();
        CablesDialog::open(
            &self.cables,
            move |_, cx| {
                let _ = weak.update(cx, |this, _| this.cables_open = false);
            },
            window,
            cx,
        );
    }
}

/// The licence texts shipped next to the programs; a development build
/// has none, so the release's copy online
fn open_licenses(cx: &mut gpui_kit::App) {
    match licenses(host::licenses_dir(), host::VERSION) {
        Licenses::Folder(dir) => host::open_folder(&dir, cx),
        Licenses::Online(url) => host::open_url(&url, cx),
    }
}

/// Subtle button opening a web page in the default browser.
fn page_button(id: &'static str, label: String, url: &'static str) -> Button {
    ui::button(id, label, ButtonKind::Subtle)
        .icon(icon(IconName::Open))
        .on_click(move |_, _, cx| host::open_url(url, cx))
}

/// Label-value summary line styled seamlessly inside a card.
fn info_row(label: impl Into<gpui_kit::SharedString>, value: impl IntoElement, cx: &gpui_kit::App) -> Div {
    let p = cx.palette();
    ui::setting_row(cx)
        .child(div().text_color(p.text_2).child(label.into()))
        .child(div().text_color(p.text).font_weight(FontWeight::MEDIUM).child(value))
}

/// Human-readable runtime installation / service mode for the About summary rows.
fn runtime_mode_label(phase: &UpdatePhase, service: Option<&ServiceState>) -> String {
    if matches!(phase, UpdatePhase::Unavailable { reason: UpdateUnavailable::Portable }) {
        return t("ui.about.mode_portable");
    }
    match service {
        Some(ServiceState::Running { version }) if !version.is_empty() => t!("ui.about.mode_service_running", version),
        Some(ServiceState::Stopped { version }) if !version.is_empty() => t!("ui.about.mode_service_stopped", version),
        Some(ServiceState::NeedsUpdate { version }) if !version.is_empty() => {
            t!("ui.about.mode_service_update", version)
        }
        Some(ServiceState::AppOlder { version }) if !version.is_empty() => t!("ui.about.mode_service_older", version),
        _ => t("ui.about.mode_installed"),
    }
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let snap = self.core.read(cx).snap();
        let (core_version, update_state, channel, include_prereleases, lang, config_dir, log_dir) = match snap {
            Some(s) => (
                s.update.current_version.clone(),
                Some(s.update.clone()),
                UpdateChannel::from_settings(&s.settings),
                s.settings.include_prereleases,
                s.settings.language.clone(),
                s.config_dir.clone(),
                s.log_dir.clone(),
            ),
            None => {
                (String::new(), None, UpdateChannel::Stable, false, String::from("en"), String::new(), String::new())
            }
        };

        let phase = host::state(cx).read(cx).update.clone();
        let run_mode = runtime_mode_label(&phase, self.service_state.as_ref());
        let updater_mode = update::updater_mode_label(&phase);
        let channel_label = t(channel.label_key());
        let arch = arch_label(std::env::consts::ARCH);

        let core_display = if core_version.is_empty() { host::VERSION } else { core_version.as_str() };
        let version_line =
            format!("{} {} · {}", t("help.version"), host::VERSION, t!("ui.settings.core_version", core_display));
        let version_mismatch = host::backend(cx).is_some() && !core_version.is_empty() && core_version != host::VERSION;

        let summary_text = format_version_summary(&VersionSummary {
            ui_version: host::VERSION,
            core_version: core_display,
            arch: std::env::consts::ARCH,
            run_mode: &run_mode,
            updater_mode: &updater_mode,
            channel: &channel_label,
        });

        let checking = update_state.as_ref().is_some_and(|u| u.checking);
        let check_error = (!checking).then(|| update_state.as_ref().and_then(|u| u.error.as_ref())).flatten();
        let available = update_state.as_ref().and_then(|u| u.available.as_ref());
        let current_ver = if core_version.is_empty() { host::VERSION } else { core_version.as_str() };

        let unavailable = matches!(phase, UpdatePhase::Unavailable { .. });
        let can_install = matches!(phase, UpdatePhase::Idle | UpdatePhase::Failed { .. });
        let busy = matches!(
            phase,
            UpdatePhase::Downloading { .. } | UpdatePhase::Waiting { .. } | UpdatePhase::Installing { .. }
        );
        let phase_status = update::phase_text(&phase);

        let portal_dl_url = portal_download_url(
            available.map(|u| u.version.as_str()),
            Some(available.map_or(include_prereleases, |u| u.prerelease)),
        );
        let portal_dl_url_btn = portal_dl_url.clone();
        let wireless_url = wireless_docs_url(&lang);
        let cfg_open = config_dir.clone();
        let log_open = log_dir.clone();

        let about_actions = ui::button("about-copy-info", t("ui.about.copy_info"), ButtonKind::Subtle)
            .icon(icon(IconName::Copy))
            .on_click(move |_, _, cx| {
                host::copy_text(summary_text.clone(), cx);
                app::notify(t("ui.pairing.copied"), NoticeKind::Info, cx);
            });

        let updates_header_actions = ui::inline().child(update::channel_pill(channel, cx)).child(
            ui::button("about-update-settings", t("ui.about.update_settings"), ButtonKind::Subtle)
                .icon(icon(IconName::Settings))
                .on_click(|_, _, cx| app::update_settings(cx)),
        );

        let updates_card =
            ui::section(t("ui.about.updates_title"), Some(updates_header_actions.into_any_element()), cx)
                .when(checking, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .text_color(p.text_2)
                            .child(icon(IconName::ArrowSync))
                            .child(div().child(t("ui.about.checking"))),
                    )
                })
                .when_some(check_error, |d, msg| d.child(update::check_failed_banner(msg, "about", cx)))
                .when_some(available, |d, u| {
                    let manifest = u.manifest_url.clone();
                    let banner_dl_url = portal_dl_url.clone();
                    let body = div()
                        .flex()
                        .flex_col()
                        .gap(theme::S2)
                        .child(div().child(t!("ui.settings.update_available", &u.version, current_ver)))
                        .when_some(update::release_notes_list(&u.notes, cx), |d, list| d.child(list))
                        .when(!phase_status.is_empty(), |d| d.child(ui::hint(phase_status.clone(), cx)))
                        .when_some(update::progress_bar(&phase, cx), |d, bar| d.child(bar));

                    let dl_kind = if unavailable { ButtonKind::Default } else { ButtonKind::Subtle };
                    let actions = ui::inline()
                        .when(!unavailable && (can_install || busy), |d| {
                            d.child(
                                ui::button("about-install-update", t("ui.update.install"), ButtonKind::Strong)
                                    .icon(icon(IconName::ArrowDownload))
                                    .disabled(!can_install)
                                    .on_click(move |_, _, cx| host::update_install(&manifest, cx)),
                            )
                        })
                        .child(
                            ui::button("about-download-available", t("ui.about.download_portal"), dl_kind)
                                .icon(icon(IconName::Open))
                                .on_click(move |_, _, cx| host::open_url(&banner_dl_url, cx)),
                        );

                    d.child(ui::banner(
                        BannerKind::Info,
                        Some(format!("{} · v{}", t("update.available_title"), u.version).into()),
                        Some(body.into_any_element()),
                        Some(actions.into_any_element()),
                        None,
                        cx,
                    ))
                })
                .when(available.is_none() && !checking, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::S2)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme::S2)
                                    .child(div().text_color(p.good_text).child(icon(IconName::CheckmarkCircle)))
                                    .child(
                                        div().font_weight(FontWeight::MEDIUM).child(t!("update.uptodate", current_ver)),
                                    ),
                            )
                            .when(!unavailable && !phase_status.is_empty(), |d| {
                                d.child(ui::hint(phase_status.clone(), cx))
                            })
                            .when_some(update::progress_bar(&phase, cx).filter(|_| !unavailable), |d, bar| d.child(bar))
                            .child(ui::hint(t("ui.about.portal_hint"), cx)),
                    )
                })
                .child(
                    ui::inline()
                        .child(
                            ui::button("about-check-updates", t("update.check"), ButtonKind::Default)
                                .icon(icon(IconName::ArrowSync))
                                .loading(checking)
                                .disabled(checking)
                                .on_click(|_, _, cx| update::check_now(cx)),
                        )
                        .child(
                            ui::button(
                                "about-download-portal",
                                t("ui.about.download_portal"),
                                if available.is_none() { ButtonKind::Default } else { ButtonKind::Subtle },
                            )
                            .icon(icon(IconName::ArrowDownload))
                            .on_click(move |_, _, cx| host::open_url(&portal_dl_url_btn, cx)),
                        )
                        .child(page_button("about-changelog", t("ui.about.changelog"), LINKS.changelog)),
                )
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_3).child(ui::mono(LINKS.portal)));

        let resources_card = ui::section(t("ui.about.resources_title"), None, cx)
            .child(ui::hint(t("ui.about.resources_hint"), cx))
            .child(
                ui::inline()
                    .child(page_button("about-setup-guide", t("ui.setup.guide"), LINKS.setup_guide))
                    .child(
                        ui::button("about-wireless-guide", t("ui.about.wireless_guide"), ButtonKind::Subtle)
                            .icon(icon(IconName::Open))
                            .on_click(move |_, _, cx| host::open_url(&wireless_url, cx)),
                    )
                    .child(
                        ui::button("about-config-folder", t("ui.settings.open_config_folder"), ButtonKind::Subtle)
                            .icon(icon(IconName::FolderOpen))
                            .disabled(config_dir.is_empty())
                            .on_click(move |_, _, cx| host::open_folder(&cfg_open, cx)),
                    )
                    .child(
                        ui::button("about-logs-folder", t("ui.diag.open_logs"), ButtonKind::Subtle)
                            .icon(icon(IconName::FolderOpen))
                            .disabled(log_dir.is_empty())
                            .on_click(move |_, _, cx| host::open_folder(&log_open, cx)),
                    ),
            );

        ui::page("about", t("ui.nav.about"))
            .child(
                ui::section(t("help.about_title"), Some(about_actions.into_any_element()), cx)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(theme::S3)
                            .child(img(self.icon.clone()).w(px(64.)).h(px(64.)).rounded(px(12.)).flex_none())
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
                                            .child(
                                                div()
                                                    .text_size(theme::FS_LARGE)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(t("help.full_name")),
                                            )
                                            .when_some(version_tag(host::VERSION), |d, tag| {
                                                d.child(update::pill_badge(tag, true, cx))
                                            }),
                                    )
                                    .child(ui::muted(version_line, cx).font_family(theme::FONT_MONO))
                                    .when(version_mismatch, |d| {
                                        d.child(div().text_size(theme::FS_SMALL).text_color(p.warn_text).child(t!(
                                            "ui.about.version_mismatch",
                                            host::VERSION,
                                            &core_version
                                        )))
                                    })
                                    .child(ui::muted(t("help.author"), cx))
                                    .child(ui::hint(t("help.fork_notice"), cx)),
                            ),
                    )
                    .child(info_row(t("ui.about.arch_label"), ui::mono(arch), cx))
                    .child(info_row(t("ui.about.runtime_label"), run_mode, cx))
                    .child(info_row(t("ui.about.updater_label"), updater_mode, cx))
                    .child(ui::hint(t("help.license"), cx))
                    .child(ui::hint(t("ui.settings.icons_license"), cx))
                    .child(
                        ui::inline()
                            .child(
                                ui::button("about-portal", t("ui.about.website"), ButtonKind::Default)
                                    .icon(icon(IconName::Open))
                                    .on_click(|_, _, cx| host::open_url(LINKS.portal, cx)),
                            )
                            .child(page_button("github", t("help.github"), LINKS.repo))
                            .child(page_button("report-issue", t("menu.help.report_issue"), LINKS.issues))
                            .child(
                                ui::button("report-works", t("menu.help.report_works"), ButtonKind::Subtle)
                                    .icon(icon(IconName::Open))
                                    .on_click(|_, _, cx| crate::ui::stream::open_device_report(cx)),
                            )
                            .child(page_button("original", t("help.original_project"), LINKS.original))
                            .child(page_button("sponsor", t("help.sponsor"), LINKS.sponsor)),
                    ),
            )
            .child(updates_card)
            .child(resources_card)
            .child(
                ui::section(t("help.third_party_title"), None, cx)
                    .child(ui::hint(t("help.binary_license"), cx))
                    .child(ui::hint(t("help.third_party"), cx))
                    .child(
                        ui::inline()
                            .child(
                                ui::button("licenses", t("help.third_party_link"), ButtonKind::Subtle)
                                    .icon(icon(IconName::Open))
                                    .on_click(|_, _, cx| open_licenses(cx)),
                            )
                            .when(host::offers(cx).cables, |d| {
                                d.child(
                                    ui::button("cables", t("cables.title"), ButtonKind::Subtle)
                                        .on_click(cx.listener(|this, _, window, cx| this.open_cables(window, cx))),
                                )
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{SharedString, TestAppContext};
    use serde_json::json;
    use ui_host::update::Phase;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[gpui_kit::test]
    fn renders_complete_about_sections_and_checks_updates(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        let (w, _about) = h.open_sized(cx, (900., 960.), |window, cx| cx.new(|cx| About::new(window, cx)));

        for id in [
            "about-copy-info",
            "about-portal",
            "about-update-settings",
            "about-check-updates",
            "about-download-portal",
            "about-changelog",
            "about-setup-guide",
            "about-wireless-guide",
            "about-config-folder",
            "about-logs-folder",
            "github",
            "report-issue",
            "original",
            "sponsor",
            "licenses",
            "cables",
        ] {
            assert_eq!(h.on(cx, w, |window, _| window.find_all(SharedString::from(id)).len()), 1, "missing {id}");
        }

        h.on(cx, w, |window, cx| window.click("about-check-updates", cx));
        h.settle(cx);
        assert_eq!(h.calls("app.check_update").len(), 1);
    }

    #[gpui_kit::test]
    fn renders_available_update_banner_notes_and_progress(cx: &mut TestAppContext) {
        let mut s = snapshot();
        s["update"] = json!({
            "checking": false,
            "current_version": "0.4.0-beta.3",
            "available": {
                "version": "0.4.0-beta.4",
                "url": "https://dashsecurity.kpltgroup.com/kikulink?version=0.4.0-beta.4&channel=beta#downloads",
                "prerelease": true,
                "manifest_url": "https://kikulink-releases.themehackers.workers.dev/v0.4.0-beta.4/latest.json",
                "notes": "- Faster AVDTP startup\n- Complete About portal integration"
            }
        });
        let mut h = Harness::start(cx, s);
        let (w, _about) = h.open_sized(cx, (900., 960.), |window, cx| cx.new(|cx| About::new(window, cx)));

        assert_eq!(h.on(cx, w, |window, _| window.find_all(SharedString::from("about-download-available")).len()), 1);

        cx.update(|cx| {
            host::on_update_phase(
                Phase::Downloading {
                    version: "0.4.0-beta.4".into(),
                    downloaded: 15 * 1_048_576,
                    total: Some(30 * 1_048_576),
                },
                cx,
            );
        });
        h.settle(cx);
        assert!(update::phase_text(&cx.read(|cx| host::state(cx).read(cx).update.clone())).contains("50%"));
    }
}
