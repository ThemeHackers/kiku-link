//! The tray flyout (420 wide): everyday control without the main window.
//! As Home's card (issue #86): the ring, and beside it the device chooser
//! in the title's place, battery and state (and headset mode in developer
//! mode), the codec (chosen right there) and link quality; then, as on
//! Home, the earbuds' own rows while they report them (each bud and the
//! case, the listening mode, low latency, and the read-only details:
//! LDAC, wear, sleep, multipoint, EQ preset, firmware, beacon-only);
//! then the volume, the big Connect / Disconnect with "Open KikuLink" beside it. No close
//! button: the flyout hides on Escape and when it loses the focus. Its
//! window is as tall as the page (issue #86: no empty space), so the page
//! keeps its natural height (flyout_window.rs measures it).
//!
//! Which parts show, the error shown and where a fix leads:
//! `ui_model::view::flyout`, with the tests.

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use ipc::{ErrorInfo, StreamState};
use ui_model::i18n::t;
use ui_model::profile::{audio_entries, entry_of};
use ui_model::view::flyout::{FixTarget, FlyoutError, FlyoutParts, fix_target, flyout_error, flyout_parts};
use ui_model::view::stream::{bud_parts, shows_battery, stream_active, stream_status_text};

use crate::app;
use crate::core::{self, Core, WantKind};
use crate::screens::home::codec_picker;
use crate::screens::status::capture_sign_to;
use crate::shell;
use crate::theme::{self, ActivePalette as _};
use crate::ui::device_switcher::device_switcher;
use crate::ui::mixer::MixerList;
use crate::ui::stream::{
    CodecBadge, ConnectButton, LinkSparkline, QualityIndicator, VolumeControl, adapter_drivers, battery_level,
    bud_batteries, bud_details_row, codec_badge, copy_error, current_profile, dot, error_message, fix_for, fix_icon,
    is_app_fault, low_latency_row, mic_row, noise_row, report_error, ring_sized, run_fix, state_colors,
};
use crate::ui::{self, ButtonKind, IconName, icon};
use crate::windows;

/// The ring's size (`.fly-head .ring-small`: 3.5rem)
const FLY_RING: f32 = 56.;

/// Makes the flyout's page
pub fn open(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Flyout::new(window, cx)).into()
}

/// In the flyout a fix that needs a screen opens the main window there
/// (it closes the flyout)
fn open_main(route: Option<&str>, cx: &mut App) {
    windows::show_main(route.map(app::parse_route), true, cx);
}

pub struct Flyout {
    core: Entity<Core>,
    connect: Entity<ConnectButton>,
    volume: Entity<VolumeControl>,
    quality: Entity<QualityIndicator>,
    /// The live bit rate's sparkline while a device is in use, as on Home
    /// (the codec badge's figure is the configured rate)
    spark: Entity<LinkSparkline>,
    /// While the mixer shows (developer mode's volume mixer, issue #223)
    mixer: Option<Entity<MixerList>>,
    /// A failed Connect / Disconnect
    req_error: Option<ErrorInfo>,
    /// What clears it: the stream's state moving on, an adapter's driver
    /// changing (as on Home)
    seen: Option<(StreamState, String)>,
    /// While an Auracast broadcast runs: its receivers (auracast.receivers)
    receivers: Vec<ipc::AuracastReceiverStatus>,
    /// Classic surround (developer mode) while a stream runs: its speakers
    classic: Option<ipc::ClassicStatus>,
    classic_tray: Entity<crate::ui::classic_speakers::ClassicTray>,
    rx_list: Entity<crate::ui::receivers::ReceiverList>,
    /// More headphones' TWS pair, while there is one
    tws: Entity<crate::ui::tws_pair::TwsPairControls>,
    _poll: gpui_kit::Task<()>,
}

/// The receivers' list at most (logical px): six rows, then it scrolls
const RX_LIST_MAX_HEIGHT: f32 = 580.;

/// How often the receivers are read while a broadcast runs
const RECEIVERS_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// An Auracast broadcast runs or starts
fn broadcasting(core: &Core) -> bool {
    core.snap().is_some_and(|s| s.stream.broadcast.is_some() && stream_active(s.stream.state))
}

impl Flyout {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Flyout {
        let core = app::core(cx);
        cx.observe(&core, |this: &mut Self, core, cx| {
            let now = core.read(cx).snap().map(|s| (s.stream.state, adapter_drivers(s)));
            // No state for a moment (a new connection) is no change
            if now.is_some() && this.seen != now {
                // As on Home: until the state moves on or an adapter's driver changes
                if this.seen.is_some() {
                    this.req_error = None;
                }
                this.seen = now;
            }
            cx.notify();
        })
        .detach();
        cx.observe(&app::state(cx), |_, _, cx| cx.notify()).detach();
        core::want(WantKind::Link, cx);
        let me = cx.weak_entity();
        let connect = cx.new(|cx| {
            ConnectButton::new(true, window, cx).on_error(move |e, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.req_error = Some(e);
                    cx.notify();
                });
            })
        });
        let volume = cx.new(|cx| VolumeControl::new(false, window, cx));
        let quality = cx.new(|cx| QualityIndicator::new(window, cx));
        let spark = cx.new(|cx| LinkSparkline::new(window, cx));
        let seen = core.read(cx).snap().map(|s| (s.stream.state, adapter_drivers(s)));
        let poll = cx.spawn(async move |this: gpui_kit::WeakEntity<Self>, cx: &mut gpui_kit::AsyncApp| {
            loop {
                let Ok(task) = this.update(cx, |this, cx| {
                    if broadcasting(this.core.read(cx)) {
                        Some(app::request::<ipc::AuracastReceivers>(ipc::Method::AuracastReceivers, cx))
                    } else {
                        if !this.receivers.is_empty() {
                            this.receivers.clear();
                            cx.notify();
                        }
                        None
                    }
                }) else {
                    return;
                };
                // Classic surround: its four speakers, while a stream runs
                let Ok(classic) = this.update(cx, |this, cx| {
                    let s = this.core.read(cx).snap();
                    let on = s.is_some_and(|s| {
                        s.settings.developer_mode && s.stream.broadcast.is_none() && stream_active(s.stream.state)
                    });
                    if on {
                        Some(app::request::<ipc::ClassicStatus>(ipc::Method::ClassicStatus { wake: false }, cx))
                    } else {
                        if this.classic.take().is_some() {
                            this.classic_tray.update(cx, |t, cx| t.set_status(None, Default::default(), cx));
                            cx.notify();
                        }
                        None
                    }
                }) else {
                    return;
                };
                if let Some(task) = classic {
                    let c = task.await.ok().filter(|c| c.on);
                    let gone = this
                        .update(cx, |this, cx| {
                            let names = c
                                .as_ref()
                                .map(|c| crate::ui::classic_speakers::names(c, this.core.read(cx).snap()))
                                .unwrap_or_default();
                            let st = c.clone();
                            this.classic_tray.update(cx, |t, cx| t.set_status(st, names, cx));
                            if this.classic != c {
                                this.classic = c;
                                cx.notify();
                            }
                        })
                        .is_err();
                    if gone {
                        return;
                    }
                }
                if let Some(task) = task
                    && let Ok(r) = task.await
                    && this
                        .update(cx, |this, cx| {
                            if this.receivers != r.live {
                                this.receivers = r.live;
                                cx.notify();
                            }
                        })
                        .is_err()
                {
                    return;
                }
                cx.background_executor().timer(RECEIVERS_POLL).await;
            }
        });
        Flyout {
            core,
            connect,
            volume,
            quality,
            spark,
            mixer: None,
            req_error: None,
            seen,
            receivers: Vec::new(),
            classic: None,
            classic_tray: cx.new(crate::ui::classic_speakers::ClassicTray::new),
            rx_list: cx.new(|_| crate::ui::receivers::ReceiverList::new("fly-rx", true)),
            tws: cx.new(|cx| crate::ui::tws_pair::TwsPairControls::new("fly-tws", cx)),
            _poll: poll,
        }
    }

    /// As on Home (issue #86): no device yet, the way to add one
    fn no_device(&self, cx: &App) -> Div {
        let p = cx.palette();
        ui::card(cx)
            .items_center()
            .gap(theme::S3)
            .py(theme::S8)
            .px(theme::S4)
            .text_color(p.text_2)
            .text_center()
            .child(icon(IconName::Headphones).size(px(40.)))
            .child(div().min_w_0().child(t("ui.home.no_device")))
            .child(
                ui::button("fly-add-device", t("ui.home.add_device"), ButtonKind::Strong)
                    .icon(icon(IconName::Add))
                    .on_click(|_, _, cx| {
                        app::add_device(cx);
                        open_main(None, cx);
                    }),
            )
    }

    /// The ring, and beside it the device chooser, battery | state, the
    /// codec and the microphone's line
    fn head(&self, cx: &App) -> Option<Div> {
        let p = *cx.palette();
        let snap = self.core.read(cx).snap()?;
        let s = &snap.stream;
        let parts = flyout_parts(snap);
        let entries = audio_entries(snap);
        let entry = entry_of(&entries, current_profile(snap));
        let (dot_color, text_color) = state_colors(s.state, &p);
        // An Auracast broadcast (developer mode) is no device: its name in
        // the title's place, no battery, codec or microphone. While it runs
        // or starts only: one that ended in an error keeps its name until
        // the next stream, and Connect is for the device again
        // Or the last one, to start again (nothing ran after it)
        let again = crate::ui::stream::idle_broadcast(snap);
        let broadcast = s.broadcast.as_ref().filter(|_| stream_active(s.state)).or(again.as_ref());
        // Classic surround: as a broadcast, its name in the title's place
        let classic = self.classic.as_ref().filter(|c| c.on).map(|_| t("ui.dev.classic_on"));
        let parts =
            if broadcast.is_some() || classic.is_some() { FlyoutParts { battery: false, ..parts } } else { parts };
        let entry = entry.filter(|_| broadcast.is_none() && classic.is_none());

        // The device chooser is the title: the device once (issue #86)
        let title = if let Some(name) = classic {
            div()
                .text_size(theme::FS_LARGE)
                .font_family(theme::FONT_DISPLAY)
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(name)
        } else if let Some(name) = broadcast {
            div()
                .text_size(theme::FS_LARGE)
                .font_family(theme::FONT_DISPLAY)
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(format!("{} · {name}", t("ui.dev.auracast")))
        } else if parts.profile {
            device_switcher(cx)
        } else {
            div()
                .text_size(theme::FS_LARGE)
                .font_family(theme::FONT_DISPLAY)
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(t("profile.none_selected"))
        };
        // As on Home and in the sidebar: battery | state, the codec (issue #86);
        // each bud and the case, when the earbuds report them, go on their own
        // block below instead of the one battery (as on Home)
        let has_buds = !bud_parts(s).is_empty();
        let state = div()
            .flex()
            .items_center()
            .gap(theme::S3)
            .min_w_0()
            .text_size(theme::FS_SMALL)
            .when(parts.battery && !has_buds, |d| {
                d.child(battery_level("fly-battery", s.battery, false, cx)).child(div().text_color(p.text_2).child("|"))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .min_w_0()
                    .text_color(text_color)
                    // No red dot for an error, as on Home (issue #86)
                    .when(s.state != StreamState::Error, |d| d.child(dot(dot_color)))
                    .child(div().min_w_0().truncate().child(stream_status_text(s))),
            );
        // The codec chosen right there, as on Home (issue #86); the link
        // quality beside its details
        let chips = match entry {
            Some(e) if broadcast.is_none() => crate::ui::quick_chips::quick_chips(e, cx),
            _ => Vec::new(),
        };
        // Classic surround: each pair's codec and link, the window's width
        let classic_lines = self
            .classic
            .as_ref()
            .filter(|c| c.on)
            .map(|c| crate::ui::classic_speakers::pair_lines(s.info.as_ref(), c, cx));
        let codec = if classic_lines.is_some() {
            None
        } else {
            broadcast
                .is_none()
                .then(|| {
                    codec_badge(
                        CodecBadge {
                            aside: Some(self.quality.clone().into_any_element()),
                            picker: entry.map(|e| codec_picker(e, cx)),
                            stretch: true,
                            lead: entry.map(|e| crate::ui::media_eq::eq_chip(e, cx)),
                            ..CodecBadge::default()
                        },
                        cx,
                    )
                })
                .flatten()
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(theme::S3)
                        // The headphones' quick buttons under the ring, beside the
                        // codec's line
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(theme::S3)
                                .child(ring_sized(
                                    "fly-ring",
                                    s.state,
                                    s.volume,
                                    FLY_RING,
                                    true,
                                    icon(if broadcast.is_some() { IconName::Pulse } else { IconName::Headphones }),
                                    cx,
                                ))
                                .when(!chips.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .justify_center()
                                            .gap(theme::S2)
                                            .w(px(FLY_RING))
                                            .children(chips),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(theme::S2)
                                .child(title)
                                .child(state)
                                .children(codec)
                                // More headphones (developer mode): where the audio also goes
                                .children(
                                    broadcast.is_none().then(|| ui_model::view::multi::also_on(snap)).flatten().map(
                                        |a| div().min_w_0().text_size(theme::FS_SMALL).text_color(p.text_2).child(a),
                                    ),
                                )
                                .children(entry.and_then(|e| mic_row(e, cx))),
                        ),
                )
                .children(classic_lines),
        )
    }

    /// The earbuds in use, as on Home's card: each bud and the case, the
    /// read-only listening mode (for telemetry-only buds), low latency, and
    /// the read-only details (LDAC, wear, sleep, multipoint, EQ preset,
    /// firmware, beacon-only). Each row shows only when the earbuds report
    /// it, so a device without them (or an Auracast broadcast) adds nothing
    /// here.
    fn earbuds(&self, cx: &App) -> Option<AnyElement> {
        let snap = self.core.read(cx).snap()?;
        let s = &snap.stream;
        if s.state == StreamState::Idle {
            return None;
        }
        if s.broadcast.is_some() && stream_active(s.state) {
            return None;
        }
        let entries = audio_entries(snap);
        let key =
            entry_of(&entries, current_profile(snap)).map(|e| e.key.clone()).unwrap_or_else(|| "flyout".to_owned());
        // As on Home: the per-bud batteries only with a battery to show,
        // the rest while the device is in use
        let buds = shows_battery(s).then(|| bud_batteries(&key, s, cx)).flatten();
        let noise = ui_model::view::stream::noise_readonly(s).and_then(|_| noise_row(&key, s, cx));
        let low_latency = low_latency_row(&key, s, cx);
        let details = bud_details_row(s, cx);
        if buds.is_none() && noise.is_none() && low_latency.is_none() && details.is_none() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .min_w_0()
                .children(buds)
                .children(noise)
                .children(low_latency)
                .children(details)
                .into_any_element(),
        )
    }

    /// "Open KikuLink" beside Connect, as tall as it: no row of its own
    /// (issue #86)
    fn actions(&self, cx: &App) -> Div {
        let p = cx.palette();
        let square = |id: &'static str, glyph: IconName, label: String| {
            ui::icon_button(id, glyph, label)
                .flex_none()
                .w(px(52.))
                .h(px(52.))
                .rounded(theme::RADIUS_CARD)
                .border_1()
                .border_color(p.border)
                .bg(p.surface)
        };
        // A restart square mirrors the open-app square, on the other side of
        // Start/Stop, while a broadcast runs (auracast.restart re-syncs it)
        let restarting = broadcasting(app::core(cx).read(cx));
        div()
            .flex()
            .gap(theme::S2)
            .child(square("fly-open", IconName::Open, t("ui.flyout.open_app")).on_click(|_, _, cx| open_main(None, cx)))
            .child(div().flex_1().min_w_0().child(self.connect.clone()))
            .when(restarting, |d| {
                d.child(
                    square("fly-restart", IconName::ArrowReset, t("ui.dev.auracast_restart"))
                        .on_click(|_, _, cx| app::send(ipc::Method::AuracastRestart, cx)),
                )
            })
    }

    /// The message has the width to itself, the buttons go below it
    fn error(&self, e: FlyoutError, cx: &App) -> Div {
        let p = cx.palette();
        let code = e.code.clone();
        let fix = fix_for(code.as_deref(), &e.message.key, cx);
        let (copy_msg, copy_code) = (e.message.clone(), code.clone());
        let (report_msg, report_code) = (e.message.clone(), code.clone());
        let actions = div()
            .flex()
            .items_center()
            .gap(theme::S1)
            // The fix first, copy and report at the end
            .when_some(fix, |d, f| {
                let target = fix_target(code.as_deref(), &e.message.key, &f);
                d.child(div().min_w_0().child(
                    ui::button("fly-fix", f.label(), ButtonKind::Subtle).icon(icon(fix_icon(&f))).on_click(
                        move |_, window, cx| match target {
                            // Fixes that are a screen of the main window go there
                            FixTarget::Main(route) => open_main(Some(route), cx),
                            // A failure shows as a notice
                            FixTarget::Here => run_fix(&f, window, cx).detach(),
                        },
                    ),
                ))
            })
            .child(div().flex_1())
            .child(
                ui::icon_button("fly-copy", IconName::Copy, t("ui.error.copy"))
                    .on_click(move |_, _, cx| copy_error(&copy_msg, copy_code.as_deref(), cx)),
            )
            .when(is_app_fault(&e.message.key, code.as_deref()), |d| {
                d.child(
                    ui::icon_button("fly-report", IconName::Open, t("ui.diag.report_github"))
                        .on_click(move |_, _, cx| report_error(&report_msg, report_code.as_deref(), cx)),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(theme::S2)
            .p(theme::S2)
            .border_1()
            .border_color(p.bad_line)
            .rounded(p.radius)
            .text_size(theme::FS_SMALL)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(theme::S2)
                    .child(div().flex_none().mt(px(1.)).text_color(p.bad_text).child(icon(IconName::ErrorCircle)))
                    .child(div().flex_1().min_w_0().child(error_message(&e.message, cx))),
            )
            .child(actions)
    }

    /// Only when there is something to show: an update, or "Open
    /// KikuLink" with no Connect beside it
    fn footer(update: bool, open: bool) -> Div {
        div()
            .flex()
            .items_center()
            .justify_end()
            .when(update, |d| {
                d.child(
                    ui::button("fly-update", t("update.available_title"), ButtonKind::Subtle)
                        .icon(icon(IconName::ArrowSync))
                        .on_click(|_, _, cx| open_main(Some("settings"), cx)),
                )
                .child(div().flex_1())
            })
            .when(open, |d| {
                d.child(
                    ui::button("fly-open-app", t("ui.flyout.open_app"), ButtonKind::Default)
                        .icon(icon(IconName::Open))
                        .on_click(|_, _, cx| open_main(None, cx)),
                )
            })
    }
}

impl Render for Flyout {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let page = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(theme::S3)
            .p(theme::S4)
            .border_1()
            .border_color(p.border)
            .rounded(p.radius_card)
            .bg(p.bg)
            .overflow_hidden();
        let seen = {
            let core = self.core.read(cx);
            core.snap().filter(|_| core.ready()).map(|snap| {
                (
                    flyout_parts(snap),
                    app::mixer_shown(Some(&snap.settings), &crate::host::offers(cx)),
                    flyout_error(self.req_error.as_ref(), snap),
                    crate::ui::stream::slider_max(snap),
                )
            })
        };
        // The connection screen while the core is not ready (Gate compact)
        let Some((parts, mixer_shown, error, slider_max)) = seen else {
            self.mixer = None;
            let core = self.core.read(cx);
            return page.min_h(px(200.)).child(shell::connection_screen(&core.conn, true, cx)).into_any_element();
        };

        if !mixer_shown {
            self.mixer = None;
        } else if self.mixer.is_none() {
            self.mixer = Some(cx.new(|cx| MixerList::new(window, cx)));
        }

        let body: Vec<AnyElement> = if parts.no_device {
            vec![self.no_device(cx).into_any_element()]
        } else {
            let mut body: Vec<AnyElement> = self.head(cx).into_iter().map(IntoElement::into_any_element).collect();
            if parts.profile {
                // As on Home: the earbuds' rows, then the volume while a
                // device is in use
                body.extend(self.earbuds(cx));
                if parts.volume {
                    self.volume.update(cx, |v, cx| v.set_max_percent(slider_max, cx));
                    body.push(self.volume.clone().into_any_element());
                    // As on Home: the live rate under the volume while in use
                    body.push(div().px(theme::S1).child(self.spark.clone()).into_any_element());
                    // A broadcast: the controlling speaker's buttons move this volume
                    if broadcasting(self.core.read(cx)) {
                        let sync =
                            self.core.read(cx).snap().is_some_and(|s| s.settings.dev_debug.auracast_sync_master_volume);
                        body.push(
                            div()
                                .id("fly-sync-volume")
                                .tooltip(crate::ui::stream::tip(t("ui.dev.auracast_sync_master_volume_hint")))
                                .child(
                                    gpui_kit::component::checkbox::Checkbox::new("fly-sync-volume-box")
                                        .label(t("ui.dev.auracast_sync_master_volume"))
                                        .checked(sync)
                                        .on_change(|v: &bool, _, cx| {
                                            let v = *v;
                                            app::save_settings(
                                                move |s| s.dev_debug.auracast_sync_master_volume = v,
                                                cx,
                                            );
                                        }),
                                )
                                .into_any_element(),
                        );
                    }
                }
                body.push(self.actions(cx).into_any_element());
                // Classic surround: its four speakers, as a broadcast's receivers
                let classic = self.classic.as_ref().filter(|c| c.on);
                if classic.is_some() {
                    body.push(self.classic_tray.clone().into_any_element());
                }
                // More headphones' TWS pair: its two sides, their volumes
                if classic.is_none() && self.core.read(cx).snap().and_then(crate::ui::tws_pair::pair_output).is_some() {
                    body.push(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::S2)
                            .child(div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(t("ui.dev.multi_tws")))
                            .child(self.tws.clone())
                            .into_any_element(),
                    );
                }
                // A broadcast's receivers: what each does, its channels, Reconnect
                if !self.receivers.is_empty() && broadcasting(self.core.read(cx)) {
                    let rows = self.receivers.iter().map(|r| crate::ui::receivers::RxRow::live(r, None)).collect();
                    let sync =
                        self.core.read(cx).snap().is_some_and(|s| s.settings.dev_debug.auracast_sync_master_volume);
                    let (allowed, apart) = self
                        .core
                        .read(cx)
                        .snap()
                        .map(|s| {
                            (
                                s.settings.dev_debug.auracast_control_receivers.clone(),
                                s.settings.dev_debug.auracast_set_volume_apart,
                            )
                        })
                        .unwrap_or_default();
                    self.rx_list.update(cx, |l, cx| {
                        l.set_apart(apart, cx);
                        l.set_sync(sync, cx);
                        l.set(rows, true, cx);
                        l.set_allowed(&allowed, cx);
                    });
                    // Up to 5.1's six receivers; more scroll
                    body.push(
                        div()
                            .id("fly-rx")
                            .max_h(px(RX_LIST_MAX_HEIGHT))
                            .overflow_y_scrollbar()
                            .child(self.rx_list.clone())
                            .into_any_element(),
                    );
                }
            } else {
                body.push(ui::muted(t("profile.empty"), cx).into_any_element());
            }
            body
        };

        page.children(body)
            // One click from the taskbar (issue #223)
            .when_some(self.mixer.clone(), |d, mixer| d.child(div().id("fly-mixer").child(mixer)))
            // Kept simple: the capture source is chosen in the main window (issue #86)
            .when(parts.capture, |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap(theme::S2)
                        .min_w_0()
                        .text_size(theme::FS_SMALL)
                        .child(capture_sign_to(false, |cx| open_main(Some("diagnostics"), cx), cx)),
                )
            })
            .when_some(error, |d, e| d.child(self.error(e, cx)))
            .when(parts.footer, |d| d.child(Self::footer(parts.update, !parts.actions)))
            .child(shell::notice_line(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};
    use ipc::{ErrorInfo, Msg};
    use serde_json::{Value, json};

    use super::Flyout;
    use crate::testing::{Answer, Harness, click_at, device, profile, snapshot};

    const OFF: &str = "00:A2:D0:00:00:02";
    const ON: &str = "00:A2:D0:00:00:05";

    /// Two saved devices, the stream of the first one in `state`
    fn two_devices(state: &str, message: &str) -> Value {
        let mut s = snapshot();
        s["devices"] = json!([device(OFF, "Off"), device(ON, "On")]);
        s["profiles"] = json!([profile("Off", OFF, "Off", json!({})), profile("On", ON, "On", json!({}))]);
        s["active_profile"] = "Off".into();
        s["stream"] = json!({"state": state, "message": {"key": message, "args": []}, "profile": "Off"});
        s
    }

    fn choose(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle, entry: usize) {
        h.on(cx, w, |window, cx| window.click("device-switcher", cx));
        let at = h.on(cx, w, |window, _| window.find_all("choice")[entry].bounds().center());
        h.on(cx, w, |window, cx| click_at(window, at, cx));
    }

    fn device_shown(h: &mut Harness, cx: &mut TestAppContext, w: AnyWindowHandle) -> String {
        h.on(cx, w, |window, _| window.find("device-switcher").label().unwrap_or_default().to_owned())
    }

    /// The device that did not answer is left for another one, which
    /// connects at once (issue #1296)
    #[gpui_kit::test]
    fn another_device_is_chosen_after_a_failed_connection(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, two_devices("error", "error.connect_no_answer"));
        h.answer("stream.start", Answer::Ok(Value::Null));
        let (w, _) = h.open(cx, |window, cx| cx.new(|cx| Flyout::new(window, cx)));
        assert!(device_shown(&mut h, cx, w).ends_with("Off"));
        choose(&mut h, cx, w, 1);
        assert_eq!(h.calls("stream.start"), [json!({"profile": "On"})]);
        assert!(h.calls("profile.set_active").is_empty(), "stream.start makes it the active one");
        // What the core makes of it (CoreState::begin_stream)
        h.edit(cx, |s| {
            s["active_profile"] = "On".into();
            s["stream"] = json!({"state": "connecting", "message": {"key": "status.initializing", "args": []},
                "profile": "On"});
        });
        assert!(device_shown(&mut h, cx, w).ends_with("On"));
    }

    /// The device that did not answer, chosen again, is tried again. One
    /// that connects or streams is left alone.
    #[gpui_kit::test]
    fn the_device_that_failed_is_tried_again_when_chosen_again(cx: &mut TestAppContext) {
        for (state, message, calls) in [
            ("error", "error.connect_no_answer", vec![json!({"profile": "Off"})]),
            ("connecting", "status.connecting", vec![]),
            ("streaming", "status.connected", vec![]),
        ] {
            let mut h = Harness::start(cx, two_devices(state, message));
            h.answer("stream.start", Answer::Ok(Value::Null));
            let (w, _) = h.open(cx, |window, cx| cx.new(|cx| Flyout::new(window, cx)));
            choose(&mut h, cx, w, 0);
            assert_eq!(h.calls("stream.start"), calls, "{state}");
            assert!(h.calls("profile.set_active").is_empty(), "{state}");
        }
    }

    /// With nothing streaming and nothing failed, a device is only chosen:
    /// the big button connects it
    #[gpui_kit::test]
    fn another_device_is_only_chosen_while_idle(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, two_devices("idle", "status.ready"));
        h.answer("profile.set_active", Answer::Ok(Value::Null));
        h.answer("stream.start", Answer::Ok(Value::Null));
        let (w, _) = h.open(cx, |window, cx| cx.new(|cx| Flyout::new(window, cx)));
        choose(&mut h, cx, w, 1);
        assert_eq!(h.calls("profile.set_active"), [json!({"name": "On"})]);
        assert!(h.calls("stream.start").is_empty());
        h.edit(cx, |s| s["active_profile"] = "On".into());
        h.on(cx, w, |window, cx| window.click("connect", cx));
        assert_eq!(h.calls("stream.start"), [json!({"profile": "On"})]);
    }

    /// While KikuLink still tries one device, choosing another one
    /// connects to that one instead
    #[gpui_kit::test]
    fn another_device_is_chosen_while_connecting(cx: &mut TestAppContext) {
        for (state, message) in [("connecting", "status.connecting"), ("reconnecting", "status.connection_lost")] {
            let mut h = Harness::start(cx, two_devices(state, message));
            h.answer("stream.start", Answer::Ok(Value::Null));
            let (w, _) = h.open(cx, |window, cx| cx.new(|cx| Flyout::new(window, cx)));
            choose(&mut h, cx, w, 1);
            assert_eq!(h.calls("stream.start"), [json!({"profile": "On"})], "{state}");
            assert!(h.calls("profile.set_active").is_empty(), "{state}");
        }
    }

    /// A failed Connect shows until the stream moves on; a new connection to
    /// a core whose stream did not is no such change
    #[gpui_kit::test]
    fn an_error_stays_over_a_new_connection(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        let (_, f) = h.open(cx, |window, cx| cx.new(|cx| Flyout::new(window, cx)));
        f.update(cx, |f, _| {
            f.req_error = Some(ErrorInfo { code: "x.y".into(), message: Msg::new("status.error") });
        });
        h.reconnect(cx);
        h.push(cx, snapshot());
        assert!(f.read_with(cx, |f, _| f.req_error.is_some()));
        h.edit(cx, |s| s["stream"]["state"] = "connecting".into());
        assert!(f.read_with(cx, |f, _| f.req_error.is_none()));
    }
}
