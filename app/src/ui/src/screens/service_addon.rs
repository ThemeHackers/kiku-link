//! The service add-on (issue #413): an optional step for keyboards and mice
//! that makes them work on the sign-in screen and in administrator windows
//! too. Without it the feature works as before, in ordinary windows only.
//! Adding, updating and removing run the set-up tool as administrator
//! (Windows' own prompt; ui_host::service). Adding the service does not
//! turn keyboards and mice on: their switch on Tools > Peripherals does that.
//!
//! The window reaches the Tools screen only while a core serves it, so
//! "stopped" and "needs an update" show on the connection screen instead
//! ([`connection_notice`]), where no developer mode is needed.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, AsyncApp, AsyncWindowContext, Context, Entity, FontWeight,
    IntoElement, ParentElement as _, Render, RenderOnce, Styled as _, Task, Window, div, px,
};
use ui_model::i18n::t;
use ui_model::links::LINKS;
use ui_model::t;
use ui_model::view::about::{
    ServiceButton, ServiceKind, SetupOutcome, service_buttons, service_state_text, setup_error,
};
use ui_model::view::hid::hid_on;

use crate::app;
use crate::host::{self, ServiceAction, ServiceOutcome, ServiceState};
use crate::theme::{self, ActivePalette as _};
use crate::ui::dialog::{self, Question};
use crate::ui::{self, BannerKind, ButtonKind, IconName, icon};

fn kind(s: &ServiceState) -> ServiceKind {
    match s {
        ServiceState::NotAdded => ServiceKind::NotAdded,
        ServiceState::Running { .. } => ServiceKind::Running,
        ServiceState::Stopped { .. } => ServiceKind::Stopped,
        ServiceState::NeedsUpdate { .. } => ServiceKind::NeedsUpdate,
        ServiceState::AppOlder { .. } => ServiceKind::AppOlder,
    }
}

fn outcome(o: &ServiceOutcome) -> SetupOutcome {
    match o {
        ServiceOutcome::Done => SetupOutcome::Done,
        ServiceOutcome::DataLeft => SetupOutcome::DataLeft,
        ServiceOutcome::Declined => SetupOutcome::Declined,
        ServiceOutcome::Failed { code } => SetupOutcome::Failed(*code),
        ServiceOutcome::NotStarted { .. } => SetupOutcome::NotStarted,
    }
}

/// Runs one set-up at a time
pub struct ServiceSetup {
    state: Option<ServiceState>,
    busy: bool,
}

impl ServiceSetup {
    fn new() -> ServiceSetup {
        ServiceSetup { state: None, busy: false }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let task = host::service_state(cx);
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let state = task.await;
            let _ = this.update(cx, |s, cx| {
                s.state = Some(state);
                cx.notify();
            });
        })
        .detach();
    }

    /// An error goes to the window's own state ([`error_notice`]): the
    /// window connects anew when the service comes or goes, and what showed
    /// the set-up is gone by then
    fn run(this: &Entity<Self>, action: ServiceAction, remove_data: bool, cx: &mut App) -> Task<()> {
        this.update(cx, |s, cx| {
            s.busy = true;
            cx.notify();
        });
        app::state(cx).update(cx, |s, cx| s.set_service_error(None, cx));
        let task = host::service_setup(action, remove_data, cx);
        let this = this.downgrade();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let r = task.await;
            let error = setup_error(outcome(&r.outcome));
            cx.update(|cx| app::state(cx).update(cx, |s, cx| s.set_service_error(error, cx)));
            let _ = this.update(cx, |s, cx| {
                s.state = Some(r.service);
                s.busy = false;
                cx.notify();
            });
        })
    }
}

/// How the last set-up failed, until the user closes it or tries again.
/// Every screen of the main window shows it, the connection screen too.
pub fn error_notice(cx: &App) -> Option<AnyElement> {
    let error = app::state(cx).read(cx).service_error.clone()?;
    let dismiss: ui::ClickHandler =
        Box::new(|_, _, cx| app::state(cx).update(cx, |s, cx| s.set_service_error(None, cx)));
    let body = div().child(ui::text(error)).into_any_element();
    let close = Some(("service-error-dismiss".into(), dismiss));
    Some(ui::banner(BannerKind::Error, None, Some(body), None, close, cx).into_any_element())
}

/// Which question a dialog asks
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Add,
    Remove,
    /// Removing, offered because keyboards and mice are off
    Unneeded,
}

/// What adding the service means. The service starts without developer mode
/// (bluecaster_core::service_data), which would otherwise go off unannounced.
fn add_text(developer: bool) -> Vec<&'static str> {
    let mut text = vec!["ui.service.add_all_users", "ui.service.add_headphones"];
    if developer {
        text.push("ui.service.add_developer_mode");
    }
    text
}

/// Asks before adding (what the service means for this PC) or removing
/// (deleting the service's data is off unless chosen). The dialog stays,
/// busy, until the set-up ended, then closes however it ended.
fn ask(ask: Ask, setup: Entity<ServiceSetup>, window: &mut Window, cx: &mut App) {
    // Each opening starts with the data kept
    let data = cx.new(|_| false);
    let question = {
        let setup = setup.clone();
        move |_: &mut Window, cx: &mut App| {
            let q = match ask {
                Ask::Add => Question::new(t("ui.service.add_title")).confirm(t("ui.service.add")),
                Ask::Remove | Ask::Unneeded => {
                    Question::new(t("ui.service.remove_title")).warn().confirm(t("ui.service.remove"))
                }
            };
            q.confirm_icon(IconName::Shield).busy(setup.read(cx).busy)
        }
    };
    let body = {
        let (setup, data) = (setup.clone(), data.clone());
        move |_: &mut Window, cx: &mut App| {
            let busy = setup.read(cx).busy;
            let remove_data = *data.read(cx);
            match ask {
                Ask::Add => {
                    let developer = app::core(cx).read(cx).snap().is_some_and(|s| s.settings.developer_mode);
                    div().flex().flex_col().gap(theme::S3).children(add_text(developer).into_iter().map(t))
                }
                Ask::Remove | Ask::Unneeded => {
                    let data = data.clone();
                    let text = if ask == Ask::Unneeded { "ui.service.unneeded" } else { "ui.service.remove_text" };
                    div().flex().flex_col().gap(theme::S3).child(t(text)).child(ui::check(
                        "service-remove-data",
                        t("ui.service.remove_data"),
                        remove_data,
                        busy,
                        move |v, _, cx| {
                            let v = *v;
                            data.update(cx, |d, cx| {
                                *d = v;
                                cx.notify();
                            });
                        },
                    ))
                }
            }
            .into_any_element()
        }
    };
    // The dialog closes however the set-up ended
    let on_confirm = move |window: &mut Window, cx: &mut App| {
        if setup.read(cx).busy {
            return;
        }
        let task = match ask {
            Ask::Add => ServiceSetup::run(&setup, ServiceAction::Install, false, cx),
            Ask::Remove | Ask::Unneeded => ServiceSetup::run(&setup, ServiceAction::Remove, *data.read(cx), cx),
        };
        window
            .spawn(cx, async move |cx: &mut AsyncWindowContext| {
                task.await;
                let _ = cx.update(|window, cx| window.close_dialog(cx));
            })
            .detach();
    };
    dialog::show(question, body, on_confirm, window, cx);
}

/// Keyboards and mice were turned off: the service is there for them alone,
/// so its removal is offered while it is added (the row's own question,
/// with the reason). Headphones then connect without the service again.
pub fn offer_removal(window: AnyWindowHandle, cx: &mut App) {
    let state = host::service_state(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let state = state.await;
        if !service_buttons(kind(&state)).1 {
            return;
        }
        let _ = window.update(cx, |_, window, cx| {
            let setup = cx.new(|_| ServiceSetup { state: Some(state), busy: false });
            ask(Ask::Unneeded, setup, window, cx);
        });
    })
    .detach();
}

/// Tools > Peripherals: the optional service, by what it gives
pub struct ServiceRow {
    setup: Entity<ServiceSetup>,
}

impl ServiceRow {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> ServiceRow {
        let setup = cx.new(|cx| {
            let mut s = ServiceSetup::new();
            s.read(cx);
            s
        });
        cx.observe(&setup, |_, _, cx| cx.notify()).detach();
        // The row says when the service is not needed: keyboards and mice off
        cx.observe(&app::core(cx), |_, _, cx| cx.notify()).detach();
        ServiceRow { setup }
    }
}

impl Render for ServiceRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.setup.read(cx);
        let Some(state) = s.state.as_ref() else { return div().into_any_element() };
        let (busy, k) = (s.busy, kind(state));
        let (first, remove) = service_buttons(k);
        let unneeded = remove && !hid_on(app::core(cx).read(cx).snap().map(|s| &s.settings));
        let setup = self.setup.clone();
        ui::setting_row(cx)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(t("ui.service.row"))
                    .child(ui::hint(t(service_state_text(k)), cx))
                    .when(unneeded, |d| d.child(ui::hint(t("ui.service.unneeded"), cx))),
            )
            .child(
                ui::inline()
                    .when_some(first, |d, b| {
                        let button = match b {
                            ServiceButton::Add => ui::button("service-add", t("ui.service.add"), ButtonKind::Default)
                                .icon(icon(IconName::Shield))
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| ask(Ask::Add, this.setup.clone(), window, cx)),
                                ),
                            ServiceButton::Update | ServiceButton::Start => {
                                let label =
                                    if b == ServiceButton::Update { "ui.service.update" } else { "ui.service.start" };
                                let setup = setup.clone();
                                ui::button("service-update", t(label), ButtonKind::Default)
                                    .icon(icon(IconName::Shield))
                                    .loading(busy)
                                    .on_click(move |_, _, cx| {
                                        ServiceSetup::run(&setup, ServiceAction::Update, false, cx).detach();
                                    })
                            }
                        };
                        d.child(button)
                    })
                    .when(remove, |d| {
                        d.child(
                            ui::button("service-remove", t("ui.service.remove"), ButtonKind::Subtle)
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| ask(Ask::Remove, this.setup.clone(), window, cx)),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// A connection screen's heading
fn title(text: String) -> impl IntoElement {
    div().text_size(theme::FS_TITLE).font_weight(FontWeight::SEMIBOLD).child(text)
}

/// A connection screen's paragraph
fn para(text: String) -> impl IntoElement {
    div().max_w(px(34. * 16.)).child(text)
}

/// The app's and the service's versions, when both are known
fn versions(app: &str, version: &str, cx: &App) -> Option<impl IntoElement + use<>> {
    (!version.is_empty() && !app.is_empty())
        .then(|| ui::mono(t!("ui.service.versions", app, version)).text_color(cx.palette().text_2))
}

/// The connection screen while the service add-on is older or stopped: no
/// core serves this window until the service is updated or started
/// (`versions`: the service's and the app's)
pub fn connection_notice(stopped: bool, versions: Option<(&String, &String)>, _cx: &App) -> impl IntoElement + use<> {
    ServiceConnectionNotice {
        stopped,
        version: versions.map(|(v, _)| v.clone()).unwrap_or_default(),
        app: versions.map(|(_, a)| a.clone()).unwrap_or_default(),
    }
}

#[derive(IntoElement)]
struct ServiceConnectionNotice {
    stopped: bool,
    version: String,
    app: String,
}

impl RenderOnce for ServiceConnectionNotice {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let setup = window.use_keyed_state("service-connection-notice", cx, |_, _| ServiceSetup::new());
        let busy = setup.read(cx).busy;
        let head = if self.stopped {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(theme::S3)
                .child(title(t("ui.service.stopped_title")))
                .child(para(t("ui.service.stopped_body")))
        } else {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(theme::S3)
                .child(title(t("ui.service.outdated_title")))
                .child(para(t("ui.service.outdated_body")))
                .children(versions(&self.app, &self.version, cx))
        };
        let update = {
            let setup = setup.clone();
            ui::button(
                "service-update",
                if self.stopped { t("ui.service.start") } else { t("ui.service.update") },
                ButtonKind::Strong,
            )
            .icon(icon(IconName::Shield))
            .loading(busy)
            .on_click(move |_, _, cx| ServiceSetup::run(&setup, ServiceAction::Update, false, cx).detach())
        };
        let remove = ui::button("service-remove", t("ui.service.remove"), ButtonKind::Subtle)
            .disabled(busy)
            .on_click(move |_, window, cx| ask(Ask::Remove, setup.clone(), window, cx));
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::S3)
            .child(head)
            .child(ui::inline().justify_center().child(update).child(remove))
    }
}

/// The connection screen while the service is newer than the app: only
/// the app's update helps (setting the service up from here would take it
/// back to this older version for everyone)
pub fn newer_notice(version: &str, app: &str, cx: &App) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(theme::S3)
        .child(title(t("ui.service.newer_title")))
        .child(para(t("ui.service.newer_body")))
        .children(versions(app, version, cx))
        .child(
            ui::inline().justify_center().child(
                ui::button("open-download", t("ui.settings.open_download"), ButtonKind::Strong)
                    .icon(icon(IconName::Open))
                    .on_click(|_, _, cx| host::open_url(LINKS.releases, cx)),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_the_service_says_that_developer_mode_goes_off() {
        let said = |developer| add_text(developer).contains(&"ui.service.add_developer_mode");
        assert!(said(true) && !said(false));
        assert!(add_text(true).into_iter().all(|key| t(key) != key));
    }
}
