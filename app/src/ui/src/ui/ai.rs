//! Shared LM Studio UI helpers: localized error formatting, active settings
//! lookup, and the reusable scrollable AI analysis modal dialog used by
//! Diagnostics and Developer → Measurements.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, WeakEntity, Window, div, px,
};
use ui_model::i18n::t;
use ui_model::t;

use crate::app::{self, NoticeKind};
use crate::host::{self, LM_STUDIO_DEFAULT_URL, LmStudioError, LmStudioReply, LmStudioRequest};
use crate::theme::{self, ActivePalette as _};
use crate::ui::{self, BannerKind, ButtonKind, IconName, dialog, icon};

/// Translates an [`LmStudioError`] into a user-facing message in the active UI language.
pub fn error_text(err: &LmStudioError) -> String {
    match err {
        LmStudioError::InvalidUrl(u) => t!("ai.err_invalid_url", u),
        LmStudioError::Unreachable(detail) => t!("ai.err_unreachable", detail),
        LmStudioError::NoModelLoaded => t("ai.err_no_model"),
        LmStudioError::HttpStatus { status, detail } => {
            if detail.is_empty() {
                t!("ai.err_http_plain", *status)
            } else {
                t!("ai.err_http", *status, detail)
            }
        }
        LmStudioError::BadResponse(detail) => t!("ai.err_bad_response", detail),
        LmStudioError::EmptyReply => t("ai.err_empty"),
    }
}

/// Active OpenAI-compatible AI configuration from Settings.
pub struct AiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub lang: String,
}

/// Active AI endpoint configuration from Settings.
pub fn settings_config(cx: &App) -> AiConfig {
    let snap = app::core(cx).read(cx).snap();
    let Some(s) = snap.map(|s| &s.settings) else {
        return AiConfig {
            base_url: LM_STUDIO_DEFAULT_URL.to_owned(),
            api_key: String::new(),
            model: String::new(),
            lang: "en".to_owned(),
        };
    };
    let base_url = if s.lm_studio_url.trim().is_empty() {
        LM_STUDIO_DEFAULT_URL.to_owned()
    } else {
        s.lm_studio_url.trim().to_owned()
    };
    let lang = if s.language.trim().is_empty() { "en".to_owned() } else { s.language.clone() };
    AiConfig {
        base_url,
        api_key: s.lm_studio_api_key.trim().to_owned(),
        model: s.lm_studio_model.trim().to_owned(),
        lang,
    }
}

/// Opens a modal dialog that runs `req` against LM Studio and displays the
/// formatted analysis with Copy and Re-run actions.
pub fn open_analysis_dialog(
    title: String,
    subtitle: Option<String>,
    req: LmStudioRequest,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| AiAnalysisView::new(req, cx));
    let mut question = dialog::Question::new(title);
    if let Some(sub) = subtitle {
        question = question.subtitle(sub);
    }
    dialog::ask(question, move |_, _| view.clone().into_any_element(), |_, _| {}, window, cx);
}

struct AiAnalysisView {
    req: LmStudioRequest,
    loading: bool,
    result: Option<Result<LmStudioReply, LmStudioError>>,
    task: Option<Task<()>>,
}

impl AiAnalysisView {
    fn new(req: LmStudioRequest, cx: &mut Context<Self>) -> Self {
        let mut this = AiAnalysisView { req, loading: false, result: None, task: None };
        this.run(cx);
        this
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.result = None;
        cx.notify();
        let req = self.req.clone();
        let call = host::lm_studio_chat(req, cx);
        self.task = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = call.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.result = Some(outcome);
                cx.notify();
            });
        }));
    }
}

/// Renders plain / lightly structured Markdown text cleanly inside GPUI
/// (headings, numbered items, bullets, and code lines without raw `#`/`**` noise).
fn render_markdown_lines(text: &str, cx: &App) -> Div {
    let p = *cx.palette();
    let mut container = div().flex().flex_col().gap(theme::S1);
    let mut in_code = false;
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if trimmed.is_empty() {
            container = container.child(div().h(theme::S1));
            continue;
        }
        if in_code {
            container = container.child(
                div()
                    .px(theme::S2)
                    .py(px(1.))
                    .bg(p.surface)
                    .rounded(theme::RADIUS)
                    .text_size(theme::FS_SMALL)
                    .text_color(p.text)
                    .child(ui::mono(raw.to_owned())),
            );
            continue;
        }
        if let Some(heading) =
            trimmed.strip_prefix("### ").or_else(|| trimmed.strip_prefix("## ")).or_else(|| trimmed.strip_prefix("# "))
        {
            let clean = heading.replace("**", "");
            container = container.child(
                div()
                    .mt(theme::S2)
                    .text_size(theme::FS_BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(ui::text(clean)),
            );
            continue;
        }
        if trimmed.starts_with("**") && trimmed.ends_with("**") && trimmed.len() > 4 {
            let clean = trimmed.trim_matches('*').trim().to_owned();
            container = container.child(
                div()
                    .mt(theme::S1)
                    .text_size(theme::FS_BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(ui::text(clean)),
            );
            continue;
        }
        let clean = trimmed.replace("**", "");
        let is_bullet = clean.starts_with("- ") || clean.starts_with("* ") || clean.starts_with("• ");
        container = container.child(
            div()
                .when(is_bullet, |d| d.pl(theme::S3))
                .text_size(theme::FS_BODY)
                .text_color(p.text)
                .child(ui::text(clean)),
        );
    }
    container
}

impl Render for AiAnalysisView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let target = if self.req.model.is_empty() {
            format!("{} ({})", self.req.base_url, t("ai.model_auto"))
        } else {
            format!("{} \u{b7} {}", self.req.base_url, self.req.model)
        };

        if self.loading {
            return div()
                .id("ai-analysis-loading")
                .role(Role::Group)
                .aria_label(t("ai.analyzing"))
                .min_w(px(520.))
                .flex()
                .flex_col()
                .gap(theme::S3)
                .py(theme::S4)
                .child(div().flex().items_center().gap(theme::S2).child(
                    ui::button("ai-spinner", t("ai.analyzing"), ButtonKind::Subtle).loading(true).disabled(true),
                ))
                .child(ui::hint(target, cx).font_family(theme::FONT_MONO))
                .child(ui::hint(t("ai.wait_hint"), cx))
                .test_support()
                .into_any_element();
        }

        match &self.result {
            Some(Ok(reply)) => {
                let copy_text = reply.content.clone();
                let model_badge = t!("ai.model_used", &reply.model);
                div()
                    .id("ai-analysis-result")
                    .role(Role::Group)
                    .aria_label(model_badge.clone())
                    .min_w(px(540.))
                    .max_w(px(720.))
                    .flex()
                    .flex_col()
                    .gap(theme::S3)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(theme::S2)
                            .child(
                                div()
                                    .px(theme::S2)
                                    .py(px(2.))
                                    .rounded(theme::RADIUS)
                                    .bg(p.surface_2)
                                    .border_1()
                                    .border_color(p.border)
                                    .text_size(theme::FS_SMALL)
                                    .text_color(p.text_2)
                                    .child(ui::mono(model_badge)),
                            )
                            .child(
                                ui::inline()
                                    .child(
                                        ui::button("ai-copy", t("ai.copy"), ButtonKind::Default)
                                            .icon(icon(IconName::Copy))
                                            .on_click(move |_, _, cx| {
                                                host::copy_text(copy_text.clone(), cx);
                                                app::notify(t("ai.copied"), NoticeKind::Info, cx);
                                            }),
                                    )
                                    .child(
                                        ui::button("ai-rerun", t("ai.rerun"), ButtonKind::Subtle)
                                            .icon(icon(IconName::ArrowSync))
                                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("ai-response-body")
                            .max_h(px(420.))
                            .p(theme::S4)
                            .rounded(theme::RADIUS)
                            .bg(p.surface_2)
                            .border_1()
                            .border_color(p.border)
                            .overflow_y_scrollbar()
                            .child(render_markdown_lines(&reply.content, cx)),
                    )
                    .test_support()
                    .into_any_element()
            }
            Some(Err(err)) => {
                let msg = error_text(err);
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(theme::S2)
                    .child(ui::text(msg))
                    .child(ui::hint(t("ai.connect_hint"), cx))
                    .into_any_element();
                let actions = ui::inline()
                    .child(
                        ui::button("ai-retry", t("ai.retry"), ButtonKind::Strong)
                            .icon(icon(IconName::ArrowSync))
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                    )
                    .into_any_element();
                div()
                    .id("ai-analysis-error")
                    .min_w(px(500.))
                    .child(ui::banner(
                        BannerKind::Error,
                        Some(t("ai.failed_title").into()),
                        Some(body),
                        Some(actions),
                        None,
                        cx,
                    ))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }
}
