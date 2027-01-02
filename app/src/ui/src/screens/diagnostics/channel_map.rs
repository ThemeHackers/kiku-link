//! Diagnostics > Radio, below the link figures: the channels the link hops
//! over (the controller's AFH map) on the 2.4 GHz band, the Wi-Fi channels
//! drawn under it, a few tips, and in developer mode a Wi-Fi scan: its
//! 2.4 GHz access points drawn over the same band, the table filtered by band.

use std::collections::BTreeSet;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AsyncApp, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, WeakEntity, Window, div, px, relative,
};
use ipc::{
    InterferenceRisk, LinkSample, Method, StreamState, WifiAccessPoint, WirelessAudit, WirelessReceiver,
    WirelessReceiverKind,
};
use ui_model::i18n::{lang, t};
use ui_model::links::wireless_docs_url;
use ui_model::radio::{
    BLE_CHANNELS, BT_CHANNELS, BT_FIRST_MHZ, WIFI_CLEAR_CHANNELS, WIFI_HALF_WIDTH_MHZ, analyze_collisions, ap_level,
    busiest_wifi_channel, channels_in_use, parse_wifi_channels, wifi_center_mhz, wifi_covers,
};
use ui_model::t;
use ui_model::view::charts::Status;
use ui_model::view::diagnostics::{BandFilter, band_of, near, scan_empty_key, shown};

use super::shared::{group, heading, shared, update_shared, want_link};
use crate::app;
use crate::host;
use crate::theme::{self, ActivePalette as _, Palette};
use crate::ui::charts::{Mark, ViewBox, gauge, plot, status_text};
use crate::ui::{self, BannerKind, ButtonKind, Choice, IconName, icon};

// The drawing: 10 units per MHz, 2400-2490 MHz
const X0: f64 = 2400.0;
const W: f64 = 900.0;
const AP_TOP: f64 = 4.0;
const AP_H: f64 = 56.0;
const STRIP_Y: f64 = AP_TOP + AP_H + 4.0;
const STRIP_H: f64 = 28.0;
const AXIS_Y: f64 = STRIP_Y + STRIP_H + 16.0;
const H: f64 = AXIS_Y + 6.0;

fn x(mhz: f64) -> f64 {
    (mhz - X0) * 10.0
}

pub struct ChannelMap {
    busy: bool,
    audit_busy: bool,
}

impl ChannelMap {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> ChannelMap {
        want_link(cx);
        cx.observe_global::<super::shared::DiagShared>(|_, cx| cx.notify()).detach();
        let mut this = ChannelMap { busy: false, audit_busy: false };
        let has_live = app::core(cx).read(cx).snap().and_then(|s| s.wireless_audit.as_ref()).is_some();
        if !has_live && shared(cx).wireless_audit.is_none() {
            this.run_audit(cx);
        }
        // For looking at one screen: scan at once
        if crate::demo::diag_scan() {
            this.run_scan(cx);
        }
        this
    }

    fn run_audit(&mut self, cx: &mut Context<Self>) {
        self.audit_busy = true;
        let started_ms =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        update_shared(cx, |s| {
            s.audit_error = None;
            s.audit_progress = Some(t("ui.radio.audit_starting"));
            s.audit_started_ms = Some(started_ms);
        });
        cx.notify();
        let task = app::request::<WirelessAudit>(Method::DiagWirelessAudit, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.audit_busy = false;
                update_shared(cx, |s| {
                    s.audit_progress = None;
                    s.audit_started_ms = None;
                });
                match result {
                    Ok(report) => update_shared(cx, |s| s.wireless_audit = Some(report)),
                    Err(e) => update_shared(cx, |s| {
                        s.audit_error = Some(app::error_text(&e));
                    }),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_audit(&mut self, cx: &mut Context<Self>) {
        self.audit_busy = false;
        update_shared(cx, |s| {
            s.audit_progress = None;
            s.audit_started_ms = None;
        });
        cx.notify();
    }

    fn run_scan(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        update_shared(cx, |s| s.scan_error = None);
        cx.notify();
        let task = app::request::<Vec<WifiAccessPoint>>(Method::DiagWifiScan, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(list) => update_shared(cx, |s| s.scan = Some(list)),
                    Err(e) => update_shared(cx, |s| {
                        s.scan = None;
                        s.scan_error = Some(app::error_text(&e));
                    }),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The band: access points of the last scan (louder ones higher), the 79
/// channels (with interference heat tint), Wi-Fi channels 1-13 under the strip (those avoided highlighted)
fn band(
    in_use: Option<&[bool]>,
    avoided_wifi: &[u32],
    avoided: &BTreeSet<usize>,
    heat: &[f32; BT_CHANNELS],
    aps: &[&WifiAccessPoint],
    p: &Palette,
) -> Div {
    // Room above the strip only for access points to draw
    let top = if aps.is_empty() { STRIP_Y - 4.0 } else { 0.0 };
    let mut marks = Vec::new();
    for ap in aps {
        let c = wifi_center_mhz(ap.channel as u32) as f64;
        let y = AP_TOP + AP_H * (1.0 - ap_level(ap.rssi as f64));
        let l = x(c - WIFI_HALF_WIDTH_MHZ as f64);
        let r = x(c + WIFI_HALF_WIDTH_MHZ as f64);
        marks.push(Mark::Shape {
            points: vec![(l, STRIP_Y - 2.0), (l + 30.0, y), (r - 30.0, y), (r, STRIP_Y - 2.0)],
            fill: gpui_kit::Hsla { a: 0.18, ..p.chart_2 },
            stroke: Some((p.chart_2, 1.5)),
        });
    }
    for n in 0..BT_CHANNELS {
        let h = heat[n];
        let fill = match in_use.map(|u| u[n]) {
            None => {
                if h >= 0.45 {
                    gpui_kit::Hsla { a: (0.25 + 0.55 * h).min(0.85), ..p.bad }
                } else if h >= 0.2 {
                    gpui_kit::Hsla { a: 0.35, ..p.warn }
                } else {
                    p.surface_3
                }
            }
            Some(true) => {
                if h >= 0.5 {
                    theme::mix(p.chart_1, p.warn, 0.5)
                } else {
                    p.chart_1
                }
            }
            Some(false) if avoided.contains(&n) => avoided_fill(p),
            Some(false) => gpui_kit::Hsla { a: (0.45 + 0.45 * h).min(0.9), ..p.bad },
        };
        marks.push(Mark::Rect {
            x: x((BT_FIRST_MHZ as usize + n) as f64) + 1.0,
            y: STRIP_Y,
            w: 8.0,
            h: STRIP_H,
            fill,
            stroke: avoided.contains(&n).then_some((p.text_2, 1.5)),
        });
    }
    let view = ViewBox::new(0.0, top, W, H - top);
    let labels = (1u32..=13).map(|ch| {
        let chosen = avoided_wifi.contains(&ch);
        let strong = chosen || WIFI_CLEAR_CHANNELS.contains(&ch);
        let cx_frac = (x(wifi_center_mhz(ch) as f64) + 5.0) / W;
        div()
            .absolute()
            .left(relative(cx_frac as f32))
            .ml(px(-12.))
            .w(px(24.))
            .top(relative(((AXIS_Y - 13.0 - top) / (H - top)) as f32))
            .flex()
            .justify_center()
            .text_size(theme::FS_SMALL)
            .text_color(if strong { p.text } else { p.text_3 })
            .when(strong, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(chosen, |d| d.rounded(theme::RADIUS).bg(p.surface_3))
            .child(ch.to_string())
    });
    div()
        .relative()
        .w_full()
        .aspect_ratio((W / (H - top)) as f32)
        .child(plot(view, marks, None).size_full())
        .children(labels)
}

/// Bluetooth channels left out because KikuLink asked for it
fn avoided_fill(p: &Palette) -> gpui_kit::Hsla {
    gpui_kit::Hsla { a: 0.35, ..p.text_3 }
}

fn swatch(color: gpui_kit::Hsla) -> Div {
    div().w(px(12.)).h(px(12.)).rounded(px(2.)).bg(color)
}

impl Render for ChannelMap {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let core = app::core(cx).read(cx);
        let snap = core.snap();
        let current_afh = snap.map(|s| s.settings.afh.clone()).unwrap_or_default();
        let developer = snap.is_some_and(|s| s.settings.developer_mode);
        let samples: Vec<LinkSample> = core.store.link().iter().cloned().collect();
        // The last reading while audio is sent
        let sample: Option<LinkSample> =
            snap.filter(|s| s.stream.state == StreamState::Streaming).and_then(|_| samples.last().cloned());
        let state = shared(cx);
        let scan = state.scan.clone();
        let scan_error = state.scan_error.clone();
        let filter = state.band_filter;
        let live_audit = snap.and_then(|s| s.wireless_audit.clone());
        let is_live = live_audit.is_some();
        let audit = live_audit.or_else(|| state.wireless_audit.clone());
        let audit_error = state.audit_error.clone();

        let in_use = channels_in_use(sample.as_ref().and_then(|s| s.afh_map.as_deref()));
        let used = in_use.as_ref().map_or(0, |u| u.iter().filter(|b| **b).count());
        // Bluetooth channels KikuLink asked the adapter to avoid (Wi-Fi
        // channels of the AFH setting)
        let avoided_wifi = match &sample {
            Some(s) if s.afh_usable.is_some() => parse_wifi_channels(&s.afh_avoided),
            _ => Vec::new(),
        };
        let avoided: BTreeSet<usize> = avoided_wifi.iter().copied().flat_map(wifi_covers).collect();
        let busiest = busiest_wifi_channel(in_use.as_deref(), &avoided);
        let scan_list = scan.clone().unwrap_or_default();
        let aps = near(&scan_list);
        let collision = analyze_collisions(&samples, &scan_list, audit.as_ref(), &current_afh);
        let has_heat = collision.channel_heat.iter().any(|&h| h >= 0.2);

        let channel_summary = match (collision.br_usable, collision.ble_usable) {
            (Some(br), Some(ble)) => {
                Some(format!("{} · {}", t!("ui.radio.in_use", br), t!("ui.radio.ble_in_use", ble, BLE_CHANNELS)))
            }
            _ if in_use.is_some() => Some(t!("ui.radio.in_use", used)),
            _ => None,
        };

        let map = group(cx)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap(theme::S3)
                    .child(heading(t("ui.radio.channels")))
                    .when_some(channel_summary, |d, text| d.child(ui::muted(text, cx))),
            )
            .when(in_use.is_none() && !has_heat, |d| d.child(ui::muted(t("quality.not_streaming"), cx)))
            .when(in_use.is_some() || !aps.is_empty() || has_heat, |d| {
                d.child(band(in_use.as_deref(), &avoided_wifi, &avoided, &collision.channel_heat, &aps, &p))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x(theme::S4)
                            .gap_y(theme::S2)
                            .text_size(theme::FS_SMALL)
                            .when(in_use.is_some(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme::S1)
                                        .child(swatch(p.chart_1))
                                        .child(t("ui.radio.legend_on")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme::S1)
                                        .child(swatch(gpui_kit::Hsla { a: 0.55, ..p.bad }))
                                        .child(t("ui.radio.legend_off")),
                                )
                            })
                            .when(!avoided.is_empty() && in_use.is_some(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme::S1)
                                        .child(swatch(avoided_fill(&p)).border_1().border_color(p.text_2))
                                        .child(t("ui.radio.legend_avoided")),
                                )
                            })
                            .when(!aps.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme::S1)
                                        .child(swatch(p.chart_2))
                                        .child(t("ui.radio.scan_title")),
                                )
                            })
                            .child(div().text_color(p.text_2).child(t("ui.radio.axis"))),
                    )
                    .when(!avoided.is_empty() && in_use.is_some(), |d| d.child(ui::hint(t("ui.radio.avoid_width"), cx)))
                    .when_some(busiest, |d, b| d.child(ui::hint(t!("ui.radio.busy_near", b), cx)))
            });

        let collision_card = wireless_guard_card(
            &collision,
            audit.as_ref(),
            audit_error.as_deref(),
            state.audit_progress.as_deref(),
            state.audit_started_ms,
            self.audit_busy,
            is_live,
            cx.listener(|this, _, _, cx| this.run_audit(cx)),
            cx.listener(|this, _, _, cx| this.cancel_audit(cx)),
            cx,
        );

        let docs_url = wireless_docs_url(lang());
        let tips = group(cx)
            .child(heading(t("ui.radio.tips")))
            .child(
                div().flex().flex_col().gap(theme::S1).children(
                    ["ui.radio.tip_usb", "ui.radio.tip_dongles", "ui.radio.tip_wifi", "ui.radio.tip_one_link"]
                        .into_iter()
                        .map(|k| {
                            div().flex().gap(theme::S2).child("\u{2022}").child(div().flex_1().min_w_0().child(t(k)))
                        }),
                ),
            )
            .child(
                div().flex().child(
                    ui::button("radio-more", t("ui.radio.more"), ButtonKind::Subtle)
                        .icon(icon(IconName::Open))
                        .on_click(move |_, _, cx| host::open_url(&docs_url, cx)),
                ),
            );

        let p2 = p;
        let scan_part = developer.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .pt(theme::S3)
                .border_t_1()
                .border_color(p2.border)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap(theme::S3)
                        .child(heading(t("ui.radio.scan_title")))
                        .child(
                            ui::button("wifi-scan", t("ui.radio.scan"), ButtonKind::Default)
                                .icon(icon(IconName::Search))
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.run_scan(cx))),
                        ),
                )
                .child(ui::muted(t("ui.radio.scan_notice"), cx))
                .when_some(scan_error, |d, e| {
                    d.child(ui::banner(
                        BannerKind::Error,
                        None,
                        Some(div().child(e).into_any_element()),
                        None,
                        None,
                        cx,
                    ))
                })
                .when_some(scan, |d, list| {
                    if list.is_empty() {
                        return d.child(ui::muted(t("ui.radio.scan_none"), cx));
                    }
                    let rows = shown(&list, filter);
                    d.child(div().flex().child(ui::segmented(
                        "wifi-band",
                        &filter,
                        vec![
                            Choice::new(BandFilter::G2_4, "2.4 GHz"),
                            Choice::new(BandFilter::G5, "5 GHz"),
                            Choice::new(BandFilter::G6, "6 GHz"),
                            Choice::new(BandFilter::All, t("ui.radio.band_all")),
                        ],
                        |v: &BandFilter, _, cx| {
                            let v = *v;
                            update_shared(cx, |s| s.band_filter = v);
                        },
                    )))
                    .child(if rows.is_empty() {
                        ui::muted(t(scan_empty_key(filter)), cx)
                    } else {
                        scan_table(&rows, cx)
                    })
                })
        });

        // The scan in the channels' box, below the band it is drawn over;
        // the Wireless Guard card next, and the tips last
        div().flex().flex_col().gap(theme::S4).child(map.children(scan_part)).child(collision_card).child(tips)
    }
}

/// Wireless Receiver & 2.4 GHz Channel Collision Guard card
#[allow(clippy::too_many_arguments)]
fn wireless_guard_card(
    collision: &ui_model::radio::CollisionAnalysis,
    audit: Option<&WirelessAudit>,
    audit_error: Option<&str>,
    audit_progress: Option<&str>,
    audit_started_ms: Option<i64>,
    busy: bool,
    is_live: bool,
    on_refresh: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = *cx.palette();
    let status_label = match collision.status {
        Status::Good => t("ui.radio.collision_clean"),
        Status::Warn => t("ui.radio.collision_moderate"),
        Status::Bad => t("ui.radio.collision_high"),
    };
    let recommended = collision.recommended_afh.clone();
    let wifi_24 = audit
        .map(|a| a.wifi_connected_24ghz.iter().map(u8::to_string).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    let live_color = status_text(Status::Good, &p);

    // Elapsed seconds since audit started
    let elapsed_s = audit_started_ms.map(|started| {
        let now =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        (now - started) / 1000
    });

    let mut card = group(cx)
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(theme::S3)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(theme::S2)
                        .child(heading(t("ui.radio.wireless_guard_title")))
                        .when(is_live, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .px(px(7.))
                                    .py(px(1.))
                                    .rounded(theme::RADIUS)
                                    .bg(theme::mix(p.surface_2, live_color, 0.14))
                                    .text_size(theme::FS_SMALL)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(live_color)
                                    .child(div().w(px(6.)).h(px(6.)).rounded(px(99.)).bg(live_color))
                                    .child(t("ui.radio.live_monitor")),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::S2)
                        .when(busy, |d| {
                            d.child(
                                ui::button("wireless-audit-cancel", t("ui.radio.audit_cancel"), ButtonKind::Subtle)
                                    .icon(icon(IconName::Dismiss))
                                    .on_click(on_cancel),
                            )
                        })
                        .when(!busy, |d| {
                            d.child(
                                ui::button("wireless-audit-scan", t("ui.radio.audit_scan"), ButtonKind::Default)
                                    .icon(icon(IconName::ArrowSync))
                                    .loading(busy)
                                    .disabled(busy)
                                    .on_click(on_refresh),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme::S1)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_baseline()
                        .gap(theme::S2)
                        .child(
                            div()
                                .text_size(theme::FS_SMALL)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(status_text(collision.status, &p))
                                .child(format!("{status_label} ({}%)", collision.congestion_pct)),
                        )
                        .when(!wifi_24.is_empty(), |d| {
                            d.child(ui::muted(t!("ui.radio.wifi_24_connected", wifi_24), cx))
                        }),
                )
                .child(gauge(Some(f64::from(collision.congestion_pct) / 100.0), Some(collision.status), cx)),
        )
        .when_some(audit_progress, |d, msg| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .child(div().w(px(16.)).h(px(16.)).rounded(px(99.)).bg(p.surface_2))
                    .child(ui::muted(msg, cx))
                    .when_some(elapsed_s, |d, secs| d.child(ui::muted(format!("{}s", secs), cx))),
            )
        })
        .when_some(elapsed_s.filter(|_| audit_progress.is_none() && busy), |d, secs| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::S2)
                    .child(div().w(px(16.)).h(px(16.)).rounded(px(99.)).bg(p.surface_2))
                    .child(ui::muted(t!("ui.radio.audit_running", secs), cx)),
            )
        })
        .when_some(recommended, |d, rec| {
            let rec_btn = rec.clone();
            d.child(ui::banner(
                BannerKind::Warn,
                Some(t("ui.radio.recommend_afh_title").into()),
                Some(div().child(t!("ui.radio.recommend_afh_body", rec.clone())).into_any_element()),
                Some(
                    ui::inline()
                        .child(
                            ui::button("apply-recommended-afh", t("ui.radio.apply_afh"), ButtonKind::Strong)
                                .icon(icon(IconName::Shield))
                                .on_click(move |_, _, cx| {
                                    let next = rec_btn.clone();
                                    app::save_settings(move |s| s.afh = next, cx);
                                }),
                        )
                        .into_any_element(),
                ),
                None,
                cx,
            ))
        })
        .when_some(audit_error, |d, e| {
            d.child(ui::banner(
                BannerKind::Error,
                None,
                Some(div().child(e.to_owned()).into_any_element()),
                None,
                None,
                cx,
            ))
        });

    if let Some(a) = audit {
        if a.receivers.is_empty() {
            card = card.child(ui::muted(t("ui.radio.no_receivers"), cx));
        } else {
            card = card.child(
                div().flex().flex_col().gap(theme::S2).children(a.receivers.iter().map(|r| receiver_row(r, cx))),
            );
        }
    }
    card.child(ui::hint(t("ui.radio.wireless_guard_hint"), cx))
}

fn receiver_row(r: &WirelessReceiver, cx: &App) -> Div {
    let p = cx.palette();
    let (status, badge_text) = match r.risk {
        InterferenceRisk::High => (Status::Bad, t("ui.radio.risk_high")),
        InterferenceRisk::Medium => (Status::Warn, t("ui.radio.risk_medium")),
        InterferenceRisk::Low => (Status::Good, t("ui.radio.risk_low")),
    };
    let color = status_text(status, p);
    // A second adapter plugged in beside KikuLink's, not a radio Windows runs
    let plugged_in = r.reason == "usb_bluetooth_adapter";
    let kind_label = match r.kind {
        WirelessReceiverKind::Dongle24ghz => t("ui.radio.kind_dongle"),
        WirelessReceiverKind::BluetoothRadio if plugged_in => t("ui.radio.kind_bt_adapter"),
        WirelessReceiverKind::BluetoothRadio => t("ui.radio.kind_bt_radio"),
        WirelessReceiverKind::Usb3Interference => t("ui.radio.kind_usb3"),
    };
    let advice = if r.same_hub_as_bt && r.kind == WirelessReceiverKind::Dongle24ghz {
        t("ui.radio.advice_same_hub")
    } else if plugged_in {
        t("ui.radio.advice_bt_adapter")
    } else {
        match r.kind {
            WirelessReceiverKind::Dongle24ghz => t("ui.radio.advice_dongle"),
            WirelessReceiverKind::BluetoothRadio => t("ui.radio.advice_bt_radio"),
            WirelessReceiverKind::Usb3Interference => t("ui.radio.advice_usb3"),
        }
    };
    let mut meta = format!("{} · {}", r.vendor, kind_label);
    if r.vid != 0 || r.pid != 0 {
        meta.push_str(&format!(" ({:04X}:{:04X})", r.vid, r.pid));
    }
    if r.same_hub_as_bt && r.kind == WirelessReceiverKind::Dongle24ghz {
        meta.push_str(&format!(" · {}", t("ui.radio.same_hub_tag")));
    }

    div()
        .flex()
        .flex_col()
        .gap(theme::S1)
        .px(theme::S3)
        .py(theme::S2)
        .bg(p.surface_2)
        .border_1()
        .border_color(match status {
            Status::Bad => p.bad_line,
            Status::Warn => p.warn_line,
            Status::Good => p.border,
        })
        .rounded(theme::RADIUS)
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
                        .items_center()
                        .gap(theme::S2)
                        .min_w_0()
                        .child(div().text_color(color).child(icon(if plugged_in {
                            IconName::UsbStick
                        } else {
                            match r.kind {
                                WirelessReceiverKind::Dongle24ghz => IconName::UsbStick,
                                WirelessReceiverKind::BluetoothRadio => IconName::Bluetooth,
                                WirelessReceiverKind::Usb3Interference => IconName::Warning,
                            }
                        })))
                        .child(
                            div().text_size(theme::FS_SMALL).font_weight(FontWeight::SEMIBOLD).child(r.name.clone()),
                        ),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(theme::RADIUS)
                        .bg(theme::mix(p.surface_2, color, 0.16))
                        .text_size(theme::FS_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(badge_text),
                ),
        )
        .child(div().text_size(theme::FS_SMALL).text_color(p.text_3).child(meta))
        .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(advice))
}

/// The scan's access points (`.table`)
fn scan_table(rows: &[&WifiAccessPoint], cx: &App) -> Div {
    let p = cx.palette();
    let cell = |text: String, muted: bool| {
        div()
            .flex_1()
            .min_w_0()
            .px(theme::S2)
            .py(theme::S1)
            .truncate()
            .when(muted, |d| d.text_color(p.text_2))
            .child(text)
    };
    let line = || div().flex().border_b_1().border_color(p.border);
    div()
        .flex()
        .flex_col()
        .text_size(theme::FS_SMALL)
        .child(
            line()
                .font_weight(FontWeight::SEMIBOLD)
                .child(cell(t("ui.radio.network"), false))
                .child(cell(t("ui.radio.band"), false))
                .child(cell(t("ui.radio.channel"), false))
                .child(cell(t("ui.radio.signal"), false)),
        )
        // Many networks: the rows scroll under the header
        .child(div().id("wifi-scan-rows").flex().flex_col().max_h(px(240.)).overflow_y_scrollbar().children(
            rows.iter().map(|ap| {
                let name = if ap.ssid.is_empty() { t("ui.radio.hidden") } else { ap.ssid.clone() };
                line()
                    .child(cell(name, ap.ssid.is_empty()))
                    .child(cell(format!("{} GHz", band_of(ap.mhz).as_str()), false))
                    .child(cell(ap.channel.to_string(), false))
                    .child(cell(format!("{} dBm", ap.rssi), false))
            }),
        ))
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::testing::{Answer, Harness, snapshot};

    struct FrameRoot(gpui_kit::Entity<ChannelMap>);

    impl Render for FrameRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone()).child(ui::frame_drawn())
        }
    }

    #[gpui_kit::test]
    fn wireless_guard_audits_receivers_and_applies_recommended_afh(cx: &mut TestAppContext) {
        let mut snap = snapshot();
        snap["settings"]["afh"] = json!("off");
        let mut h = Harness::start(cx, snap);
        h.answer(
            "diag.wireless_audit",
            Answer::Ok(json!({
                "receivers": [
                    {
                        "name": "Logitech Unifying Receiver",
                        "vendor": "Logitech",
                        "vid": 0x046D,
                        "pid": 0xC52B,
                        "kind": "dongle24ghz",
                        "same_hub_as_bt": true,
                        "on_usb3": true,
                        "risk": "high",
                        "reason": "logitech_unifying"
                    }
                ],
                "bt_adapter_usb3": true,
                "wifi_connected_24ghz": [6],
                "other_bt_active": false
            })),
        );
        let (w, _) = h.open_sized(cx, (900., 1100.), |window, cx| {
            let view = cx.new(|cx| ChannelMap::new(window, cx));
            cx.new(|_| FrameRoot(view))
        });
        assert_eq!(h.calls("diag.wireless_audit").len(), 1);
        assert!(cx.read(|cx| shared(cx).wireless_audit.as_ref().is_some_and(|a| a.receivers.len() == 1)));

        // Connected 2.4 GHz Wi-Fi with AFH off offers Apply Recommended AFH -> sets "auto"
        h.on(cx, w, |window, cx| window.click("apply-recommended-afh", cx));
        let sets = h.calls("settings.set");
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0]["settings"]["afh"], "auto");
    }

    #[gpui_kit::test]
    fn wireless_guard_updates_live_on_wireless_audit_event(cx: &mut TestAppContext) {
        let mut snap = snapshot();
        snap["settings"]["afh"] = json!("off");
        snap["wireless_audit"] = json!({
            "receivers": [],
            "bt_adapter_usb3": false,
            "wifi_connected_24ghz": [],
            "other_bt_active": false
        });
        let mut h = Harness::start(cx, snap);
        let (w, _) = h.open_sized(cx, (900., 1100.), |window, cx| {
            let view = cx.new(|cx| ChannelMap::new(window, cx));
            cx.new(|_| FrameRoot(view))
        });
        // Live snapshot already has wireless_audit -> no redundant manual RPC on mount
        assert_eq!(h.calls("diag.wireless_audit").len(), 0);

        // Simulate real-time Core push when a 2.4 GHz dongle is plugged in and Wi-Fi moves to ch 6
        let msg = ipc::ServerMessage::Event {
            rev: 2,
            event: Box::new(ipc::Event::WirelessAudit(WirelessAudit {
                receivers: vec![WirelessReceiver {
                    name: "Razer HyperSpeed Dongle".into(),
                    vendor: "Razer".into(),
                    vid: 0x1532,
                    pid: 0x00B3,
                    kind: WirelessReceiverKind::Dongle24ghz,
                    same_hub_as_bt: true,
                    on_usb3: true,
                    risk: InterferenceRisk::High,
                    reason: "razer_hyperspeed".into(),
                }],
                bt_adapter_usb3: false,
                wifi_connected_24ghz: vec![6],
                other_bt_active: false,
            })),
        };
        let core = h.core.clone();
        cx.update(|cx| core.update(cx, |c, cx| c.on_message(msg, cx)));
        h.settle(cx);

        // Without clicking Scan Receivers, the live card now offers Apply Recommended AFH
        h.on(cx, w, |window, cx| window.click("apply-recommended-afh", cx));
        let sets = h.calls("settings.set");
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0]["settings"]["afh"], "auto");
        assert_eq!(h.calls("diag.wireless_audit").len(), 0);
    }
}
