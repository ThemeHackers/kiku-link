//! Shared update checks, download progress, release notes, and web-portal helpers
//! used across About, Settings > Updates, and update dialogs.

use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AsyncApp, Div, FontWeight, IntoElement as _, ParentElement as _, SharedString, Stateful, Styled as _, div, px,
    relative,
};
use ipc::{Method, Msg, UpdateInfo, UpdateState};
use ui_model::i18n::{t, tm};
use ui_model::links::{LINKS, portal_download_url};
use ui_model::t;
use ui_model::view::about::{UpdateChannel, download_progress_ratio, format_download_size};
use ui_model::view::stream::note_lines;

use crate::app::{self, NoticeKind};
use crate::host::{self, UpdatePhase, UpdateUnavailable};
use crate::theme::{self, ActivePalette as _};
use crate::ui::{self, BannerKind, ButtonKind, IconName, icon};

/// Starts a manual update check through the core and notifies when already current.
pub fn check_now(cx: &App) {
    let task = app::request::<UpdateState>(Method::AppCheckUpdate, cx);
    cx.spawn(async move |cx: &mut AsyncApp| match task.await {
        Ok(u) if u.available.is_none() => {
            cx.update(|cx| app::notify(t!("update.uptodate", &u.current_version), NoticeKind::Info, cx));
        }
        Ok(_) => {}
        Err(e) => {
            cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx));
        }
    })
    .detach();
}

/// Opens the official KikuLink release portal focused on the active release/channel downloads.
pub fn open_portal_download(available: Option<&UpdateInfo>, include_prereleases: bool, cx: &mut App) {
    let url = match available {
        Some(u) => portal_download_url(Some(&u.version), Some(u.prerelease)),
        None => portal_download_url(None, Some(include_prereleases)),
    };
    host::open_url(&url, cx);
}

/// Reads the current snapshot and opens the matching KikuLink web portal download link.
pub fn open_portal_for_snapshot(cx: &mut App) {
    let (available, prerelease) = {
        let core = app::core(cx);
        let snap = core.read(cx).snap();
        (snap.and_then(|s| s.update.available.clone()), snap.is_some_and(|s| s.settings.include_prereleases))
    };
    open_portal_download(available.as_ref(), prerelease, cx);
}

/// Human-readable status text for the current updater phase.
pub fn phase_text(phase: &UpdatePhase) -> String {
    match phase {
        UpdatePhase::Unavailable { reason: UpdateUnavailable::Portable } => t("ui.update.portable"),
        UpdatePhase::Unavailable { reason: UpdateUnavailable::Unsigned } => t("ui.update.unsigned"),
        UpdatePhase::Idle => String::new(),
        UpdatePhase::Downloading { version, downloaded, total } => {
            let size = format_download_size(*downloaded, *total);
            t!("ui.update.downloading", version, size)
        }
        UpdatePhase::Waiting { version } => t!("ui.update.waiting", version),
        UpdatePhase::Installing { version } => t!("ui.update.installing", version),
        UpdatePhase::Failed { code, .. } => t!("ui.update.failed", code),
    }
}

/// Short description of the updater trust/installation capability shown on About.
pub fn updater_mode_label(phase: &UpdatePhase) -> String {
    match phase {
        UpdatePhase::Unavailable { reason: UpdateUnavailable::Portable } => t("ui.about.updater_portable"),
        UpdatePhase::Unavailable { reason: UpdateUnavailable::Unsigned } => t("ui.about.updater_unsigned"),
        _ => t("ui.about.updater_signed"),
    }
}

/// Horizontal progress bar shown while an in-app update is downloading or waiting to install.
pub fn progress_bar(phase: &UpdatePhase, cx: &App) -> Option<Div> {
    let p = cx.palette();
    let (ratio, fill) = match phase {
        UpdatePhase::Downloading { downloaded, total, .. } => {
            let ratio = download_progress_ratio(*downloaded, *total).unwrap_or(0.35);
            (ratio, p.accent_fill)
        }
        UpdatePhase::Waiting { .. } => (1.0, p.warn),
        UpdatePhase::Installing { .. } => (1.0, p.good),
        _ => return None,
    };
    Some(
        div()
            .w_full()
            .h(px(6.))
            .rounded(px(3.))
            .bg(p.surface_3)
            .overflow_hidden()
            .child(div().h_full().w(relative(ratio)).rounded(px(3.)).bg(fill)),
    )
}

/// Renders structured release notes cleanly with bullet indentation.
pub fn release_notes_list(notes: &str, cx: &App) -> Option<Div> {
    if notes.trim().is_empty() {
        return None;
    }
    let p = cx.palette();
    Some(div().flex().flex_col().gap(theme::S1).children(note_lines(notes).into_iter().map(|l| {
        div()
            .flex()
            .gap(theme::S2)
            .text_size(theme::FS_SMALL)
            .text_color(p.text_2)
            .when(l.bullet, |d| d.child(div().flex_none().text_color(p.text_3).child("•")))
            .child(div().flex_1().min_w_0().child(l.text))
    })))
}

/// Compact pill badge used for active update channel and pre-release labels.
pub fn pill_badge(label: impl Into<SharedString>, accent: bool, cx: &App) -> Div {
    let p = cx.palette();
    let bg = if accent { theme::mix(p.surface_2, p.accent_fill, 0.14) } else { p.surface_2 };
    let border = if accent { theme::mix(p.border_strong, p.accent_fill, 0.45) } else { p.border_strong };
    div()
        .px(theme::S2)
        .py(px(2.))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(theme::FS_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text)
        .child(label.into())
}

/// Renders the active update channel badge (`Stable`, `Beta`, or `Alpha`).
pub fn channel_pill(channel: UpdateChannel, cx: &App) -> Div {
    let label = format!("{}: {}", t("ui.about.channel_label"), t(channel.label_key()));
    pill_badge(label, channel != UpdateChannel::Stable, cx)
}

/// Banner shown when the latest update check failed, with direct portal download fallback.
pub fn check_failed_banner(message: &Msg, id_prefix: &str, cx: &App) -> Stateful<Div> {
    let text = tm(Some(message));
    let text = if text.is_empty() { t("update.error") } else { text };
    let portal_btn_id = format!("{id_prefix}-error-portal");
    let actions = ui::inline().child(
        ui::button(portal_btn_id, t("ui.about.download_portal"), ButtonKind::Default)
            .icon(icon(IconName::Open).small())
            .on_click(|_, _, cx| host::open_url(LINKS.portal, cx)),
    );
    ui::banner(BannerKind::Warn, Some(text.into()), None, Some(actions.into_any_element()), None, cx)
}
