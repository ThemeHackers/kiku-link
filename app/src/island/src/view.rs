//! What the KikuLink Island shows: a slim pill with the stream's state and
//! bit rate (plus compact media artwork when playing); pointing/pulling expands
//! it into a card, and clicking the Media Card expands it symmetrically from
//! the center into macOS-style Dual-Wing Split or Full Media Stage controls.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Div, FontFeatures, FontWeight, Image,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ObjectFit, ParentElement as _, Pixels,
    SharedString, Stateful, Styled as _, StyledImage as _, canvas, div, img, linear_color_stop, linear_gradient, px,
    relative, rgba,
};
use ipc::{BudBattery, BudsStatus, MixerApp, NoiseMode, StreamState, StreamStatus};
use ui_model::i18n::t;
use ui_model::telemetry::{IssueSeverity, SmartHealthHint};
use win_sys::media_session::{MediaNowPlaying, format_duration_ms, format_remaining_ms, unix_now_ms};

use crate::theme;
use crate::window::{self as island_window, MediaLayout, SnapZone};

const TEXT: u32 = 0xF3F7FBFF;
const MUTED: u32 = 0x94A1B5FF;
const GOOD: u32 = 0x34D399FF;
const WARN: u32 = 0xFBBF24FF;
const BAD: u32 = 0xF87171FF;
const PILL: u32 = 0xFFFFFF12;
const MEDIA_CARD_BG: u32 = 0xFFFFFF0B;
const MEDIA_CARD_HOVER: u32 = 0xFFFFFF14;
const MEDIA_CARD_BORDER: u32 = 0xFFFFFF18;

fn accent_color(cx: &App) -> u32 {
    island_window::accent_color(cx)
}

fn accent_pill_color(cx: &App) -> u32 {
    (accent_color(cx) & 0xFFFFFF00) | 0x24
}

/// Whether the island currently shows active Windows SMTC media playback.
pub fn has_media_strip(cx: &App) -> bool {
    let Some(s) = crate::state::snapshot(cx) else { return false };
    s.settings.island_media && crate::state::media_now_playing(cx).is_some()
}

/// Whether the expanded card currently shows the compact earbuds strip
/// (per-bud battery, ANC mode, or Game Mode in either state)
pub fn has_buds_strip(cx: &App) -> bool {
    let Some(s) = crate::state::snapshot(cx) else { return false };
    has_buds_strip_for(s.stream.buds.as_ref(), &s.settings.island_metrics)
}

fn has_buds_strip_for(buds: Option<&BudsStatus>, metrics: &[String]) -> bool {
    let Some(b) = buds else { return false };
    let show_battery = metrics.iter().any(|m| m == "battery") && (b.left.is_some() || b.right.is_some());
    show_battery || b.noise.is_some() || b.low_latency.is_some()
}

/// The earbuds' read-only detail items (LDAC, wear, sleep, multipoint, EQ
/// preset, firmware, read source, raw ANC) as the shared model words them.
fn bud_detail_items(b: &BudsStatus) -> Vec<String> {
    ui_model::view::stream::bud_details(&StreamStatus { buds: Some(b.clone()), ..StreamStatus::default() })
}

/// Whether the expanded card currently shows the earbuds' detail row
pub fn has_buds_details(cx: &App) -> bool {
    let Some(s) = crate::state::snapshot(cx) else { return false };
    s.stream.buds.as_ref().is_some_and(has_buds_details_for)
}

fn has_buds_details_for(b: &BudsStatus) -> bool {
    !bud_detail_items(b).is_empty()
}

/// Whether a part of the battery is at the critical level: an earbud that is
/// not charging (or the one battery) below `critical_percent`. False while
/// the setting is off (0) and when every part is charging.
fn battery_critical(stream: &StreamStatus, critical_percent: u8) -> bool {
    if critical_percent == 0 {
        return false;
    }
    if let Some(b) = stream.buds.as_ref() {
        let parts: Vec<&BudBattery> = [b.left.as_ref(), b.right.as_ref()].into_iter().flatten().collect();
        if !parts.is_empty() {
            if parts.iter().all(|p| p.charging) {
                return false;
            }
            return parts.iter().any(|p| !p.charging && p.percent < critical_percent);
        }
    }
    stream.battery.is_some_and(|b| b < critical_percent)
}

struct StreamViewData {
    state: StreamState,
    bitrate: u32,
    codec: String,
    sample_rate: u32,
    bits: u32,
    battery: Option<u8>,
    /// Some part of the battery is at the critical level (settings)
    battery_critical: bool,
    /// Settings.battery_critical_percent (0: never)
    critical_percent: u8,
    volume: Option<u8>,
    buds: Option<BudsStatus>,
    profile: String,
    metrics: Vec<String>,
    source_text: Option<String>,
    mic_muted: bool,
    secondary_active: usize,
}

impl StreamViewData {
    fn read(cx: &App) -> Self {
        let Some(s) = crate::state::snapshot(cx) else {
            return Self {
                state: StreamState::Idle,
                bitrate: 0,
                codec: String::new(),
                sample_rate: 0,
                bits: 0,
                battery: None,
                battery_critical: false,
                critical_percent: 0,
                volume: None,
                buds: None,
                profile: String::new(),
                metrics: Vec::new(),
                source_text: None,
                mic_muted: false,
                secondary_active: 0,
            };
        };
        let source_text = match s.stream.info.as_ref().and_then(|i| i.source.as_ref()) {
            Some(src) if src.kind == "app" && !src.name.is_empty() => {
                Some(ui_model::t!("island.from_app", src.name.clone()))
            }
            _ => s.active_app_rule.clone().filter(|r| !r.is_empty()).map(|r| ui_model::t!("island.from_app", r)),
        };
        let active = s.stream.profile.clone().or_else(|| s.active_profile.clone());
        let mic_muted =
            s.profiles.iter().find(|p| Some(&p.name) == active.as_ref()).map(|p| p.mic_muted).unwrap_or(false);
        let effective_battery = s.stream.buds.as_ref().and_then(ipc::buds_level).or(s.stream.battery);
        let critical_percent = s.settings.battery_critical_percent;
        let battery_critical = battery_critical(&s.stream, critical_percent);
        let secondary_active = s.secondary_streams.iter().filter(|st| st.state != "error").count();
        let (bitrate, codec, sample_rate, bits) = match s.stream.info.as_ref() {
            Some(i) => (i.bitrate_kbps, i.codec.clone(), i.sample_rate, i.bits),
            None => (0, String::new(), 0, 0),
        };
        Self {
            state: s.stream.state,
            bitrate,
            codec,
            sample_rate,
            bits,
            battery: effective_battery,
            battery_critical,
            critical_percent,
            volume: s.stream.volume,
            buds: s.stream.buds,
            profile: s.stream.profile.or(s.active_profile).unwrap_or_default(),
            metrics: s.settings.island_metrics,
            source_text,
            mic_muted,
            secondary_active,
        }
    }
}

/// The island's page: folded pill, compact expanded card, action menu,
/// or large macOS-style expanded media controls (`Split` or `Stage`).
pub fn view(cx: &mut App) -> AnyElement {
    let data = StreamViewData::read(cx);
    let profile = profile_label(&data.profile, &data.codec);
    let live = crate::state::live_bitrate_kbps(cx);
    let bitrate = live.unwrap_or(data.bitrate);
    let expanded = island_window::is_expanded(cx);
    let on = |key: &str| data.metrics.iter().any(|m| m == key);
    let state_text = state_text(data.state);
    let streaming = data.state == StreamState::Streaming && (live.is_some() || bitrate > 0);
    let fallback_text: SharedString =
        if data.state == StreamState::Idle { t("island.no_stream").into() } else { state_text.clone() };
    let bitrate_text: SharedString =
        if streaming { ui_model::t!("island.kbps", bitrate).into() } else { fallback_text.clone() };
    let battery_text: SharedString = data.battery.map(|b| format!("{b}%")).unwrap_or_else(|| "—".to_owned()).into();
    let codec_text: SharedString = if data.codec.is_empty() { "—".into() } else { data.codec.to_uppercase().into() };
    let accent = accent_color(cx);
    let accent_pill = accent_pill_color(cx);
    let media_tint = island_window::media_accent_color(cx);
    let media_tint_pill = (media_tint & 0xFFFFFF00) | 0x24;
    let vol_flash = island_window::volume_flash(cx);
    let snap_zone = island_window::dragging_snap_zone(cx);
    let health_hint = crate::state::smart_health_hint(cx);
    let media_now = if on_media_enabled(cx) { crate::state::media_now_playing(cx) } else { None };
    let media_art = if media_now.is_some() { crate::state::media_artwork(cx) } else { None };
    let anim_phase = island_window::media_anim_phase(cx);
    let reduce_motion = cx.reduce_motion();

    if !expanded {
        if let Some(ref m) = media_now {
            let sev = crate::state::drops_severity(cx);
            let title_text: SharedString = if let Some(sz) = snap_zone {
                snap_label(sz).into()
            } else if let Some(pct) = vol_flash {
                ui_model::t!("island.volume", pct).into()
            } else if !m.title.is_empty() {
                m.title.clone().into()
            } else {
                m.artist.clone().into()
            };
            let title_color = if snap_zone.is_some() {
                accent
            } else if vol_flash.is_some() {
                media_tint
            } else {
                TEXT
            };
            let title_weight =
                if snap_zone.is_some() || vol_flash.is_some() { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM };
            return fade(
                "island-pill-media",
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(10.))
                    .size_full()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .flex_1()
                            .min_w(px(0.))
                            .child(artwork_card(media_art.as_ref(), 22., 6., None, media_tint))
                            .child(text(title_text, 11.5, title_color).font_weight(title_weight).truncate()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .child(eq_bars(m.playing, anim_phase, reduce_motion, EqSpec::PILL, media_tint))
                            .when(streaming && on("bitrate") && vol_flash.is_none() && snap_zone.is_none(), |d| {
                                d.child(text(format!("{bitrate}k"), 10., MUTED))
                            })
                            .when(on("battery") && data.battery.is_some() && snap_zone.is_none(), |d| {
                                d.child(text(
                                    battery_text.clone(),
                                    10.,
                                    if data.battery_critical { BAD } else { MUTED },
                                ))
                            })
                            .child(dot(data.state, 6.5))
                            .when(sev != crate::state::DropSeverity::None, |d| d.child(drop_dot(sev))),
                    ),
            );
        }

        let value: SharedString = if let Some(sz) = snap_zone {
            snap_label(sz).into()
        } else if let Some(pct) = vol_flash {
            ui_model::t!("island.volume", pct).into()
        } else if on("bitrate") {
            bitrate_text.clone()
        } else {
            state_text.clone()
        };
        let value_size =
            if snap_zone.is_some() || vol_flash.is_some() || (streaming && bitrate >= 1000) { 11.5 } else { 13. };
        let value_color = if snap_zone.is_some() || vol_flash.is_some() { accent } else { TEXT };
        return fade(
            "island-pill",
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .px(px(14.))
                .size_full()
                .child(div().flex_1().flex().justify_start().child(logo(13., accent)))
                .child(
                    div()
                        .min_w(px(64.))
                        .flex()
                        .justify_center()
                        .child(text(value, value_size, value_color).font_weight(FontWeight::SEMIBOLD)),
                )
                .when(streaming && on("graph") && vol_flash.is_none() && snap_zone.is_none(), |d| {
                    let samples = island_window::history(cx);
                    d.child(sparkline(&samples, island_window::peak_kbps(cx), accent))
                })
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_end()
                        .items_center()
                        .gap(px(7.))
                        .when(on("battery") && data.battery.is_some() && snap_zone.is_none(), |d| {
                            d.child(text(battery_text, 10., if data.battery_critical { BAD } else { MUTED }))
                        })
                        .child(dot(data.state, 7.))
                        .child(drop_dot(crate::state::drops_severity(cx))),
                ),
        );
    }

    let samples = {
        let mut samples = island_window::history(cx);
        if samples.len() < island_window::GRAPH_SAMPLES {
            let mut zeros = vec![0; island_window::GRAPH_SAMPLES - samples.len()];
            zeros.extend(samples);
            samples = zeros;
        }
        samples
    };

    let has_profile = !profile.is_empty();
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.))
        .child(logo(14., accent))
        .child(text("KikuLink", 11.5, TEXT).font_weight(FontWeight::SEMIBOLD))
        .when(has_profile, |d| d.child(text(profile.clone(), 10., MUTED).flex_1().min_w(px(0.)).truncate()))
        .when(!has_profile, |d| d.child(div().flex_1()))
        .when_some(snap_zone, |d, sz| d.child(pill_badge(snap_label(sz), true, accent, accent_pill)))
        .when_some(vol_flash, |d, pct| {
            d.child(text(ui_model::t!("island.volume", pct), 9.5, accent).font_weight(FontWeight::SEMIBOLD))
        })
        .child(drop_dot(crate::state::drops_severity(cx)))
        .child(dot(data.state, 6.))
        .child(text(state_text.clone(), 10., MUTED))
        .into_any_element();

    if island_window::actions_open(cx) {
        let mut items = div().flex().flex_col().gap(px(4.));
        for id in island_window::menu_actions(cx) {
            items = items.child(action_row(id, menu_label(id, data.mic_muted)));
        }
        // Under the rows: what the whole app's processes use now (the
        // menu's footer; fetched when the menu opens)
        let card = div()
            .flex()
            .flex_col()
            .size_full()
            .px(px(16.))
            .py(px(13.))
            .gap(px(7.))
            .child(header)
            .child(items)
            .when_some(crate::state::process_totals(cx), |d, (cpu, ram, count)| {
                d.child(text(
                    ui_model::t!(
                        "island.process_totals",
                        ui_model::view::processes::format_cpu_percent(Some(cpu)),
                        ui_model::view::processes::format_total_memory(ram),
                        count
                    ),
                    9.5,
                    MUTED,
                ))
            });
        return fade("island-card", card);
    }

    let latency = crate::state::latency_ms(cx);
    let loss = crate::state::loss_percent(cx);
    let show_codec_badge = on("codec") && !data.codec.is_empty();
    let effective_vol = island_window::volume_preview(cx).or(data.volume);
    let app_mixer_mode = island_window::is_app_mixer_mode(cx);
    let mixer_apps = if app_mixer_mode { crate::state::mixer_apps(cx) } else { Vec::new() };
    let selected_app = island_window::selected_mixer_app(cx);
    let app_vol_preview = island_window::app_volume_preview(cx);

    if island_window::is_media_expanded(cx)
        && let Some(ref m) = media_now
    {
        let active_mixer = if app_mixer_mode {
            crate::state::pick_mixer_app(&mixer_apps, selected_app.as_deref(), Some(m)).map(|(_, a)| {
                let mut entry = a.clone();
                if let Some((ref pk, pv)) = app_vol_preview
                    && pk.eq_ignore_ascii_case(&entry.key)
                {
                    entry.volume = pv;
                }
                entry
            })
        } else {
            None
        };
        let stage_ctx = LargeMediaCtx {
            media: m,
            art: media_art.as_ref(),
            profile: &profile,
            state: data.state,
            state_text: &state_text,
            fallback_text: &fallback_text,
            streaming,
            bitrate,
            codec_text: &codec_text,
            show_codec_badge,
            sample_rate: data.sample_rate,
            bits: data.bits,
            battery: data.battery,
            show_battery: on("battery"),
            battery_critical: data.battery_critical,
            buds: data.buds.as_ref(),
            secondary_active: data.secondary_active,
            latency,
            loss,
            show_latency: on("latency"),
            show_loss: on("loss"),
            show_graph: on("graph"),
            samples: &samples,
            peak_kbps: island_window::peak_kbps(cx),
            effective_vol,
            app_mixer_mode,
            active_mixer,
            health_hint: health_hint.as_ref(),
            scrub_preview_ms: island_window::scrub_preview_ms(cx),
            anim_phase,
            reduce_motion,
            accent,
            accent_pill,
            media_tint,
            media_tint_pill,
            peek_frac: island_window::peek_remaining(cx),
        };
        return match island_window::media_layout(cx) {
            MediaLayout::Split => fade("island-media-split", render_macos_split_wings(&stage_ctx)),
            MediaLayout::Stage => fade("island-media-stage", render_macos_stage(&stage_ctx)),
        };
    }

    let hero = div()
        .flex()
        .flex_none()
        .items_end()
        .justify_between()
        .w_full()
        .child(if streaming && on("bitrate") {
            div()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .child(text(bitrate.to_string(), 28., TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(text(t("island.kbps_unit"), 10., MUTED))
                .into_any_element()
        } else {
            text(fallback_text.clone(), 16., MUTED).into_any_element()
        })
        .when(show_codec_badge || data.secondary_active > 0, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .when(data.secondary_active > 0, |b| {
                        b.child(secondary_badge(data.secondary_active, accent, accent_pill))
                    })
                    .when(show_codec_badge, |b| b.child(codec_badge(codec_text))),
            )
        });

    let show_bud_batteries = on("battery") && data.buds.as_ref().is_some_and(|b| b.left.is_some() || b.right.is_some());
    let buds_row = data
        .buds
        .as_ref()
        .filter(|b| has_buds_strip_for(Some(b), &data.metrics))
        .map(|b| buds_strip(b, show_bud_batteries, data.critical_percent, accent, accent_pill));
    let buds_details_row = data.buds.as_ref().filter(|b| has_buds_details_for(b)).map(bud_details_row);
    let media_row = media_now.as_ref().map(|m| render_media_card(m, media_art.as_ref(), media_tint, media_tint_pill));

    let battery_left = data.battery.and_then(|_| crate::state::battery_minutes_left(cx)).map(battery_left_text);
    let battery_alert: Option<String> = data.battery_critical.then(|| t("island.battery_critical"));
    let show_footer_battery = on("battery") && data.battery.is_some() && !show_bud_batteries;
    let show_footer_left_only =
        on("battery") && show_bud_batteries && (battery_left.is_some() || battery_alert.is_some());
    let footer_left: Option<String> = health_hint
        .as_ref()
        .map(|h| t(h.key))
        .or_else(|| data.source_text.clone())
        .or_else(|| media_now.as_ref().map(|_| t("island.media_expand_hint")));
    let show_footer = footer_left.is_some()
        || show_footer_battery
        || show_footer_left_only
        || (on("latency") && latency.is_some())
        || (on("loss") && loss.is_some());
    let footer_hint_color =
        health_hint.as_ref().map_or(MUTED, |h| if h.severity == IssueSeverity::Bad { BAD } else { WARN });
    let footer = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .h(px(16.))
        .child(match footer_left {
            Some(s) if health_hint.is_some() => div()
                .id("island-footer-health")
                .flex_1()
                .min_w(px(0.))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                    island_window::open_diagnostics(cx);
                })
                .child(text(s, 9.5, footer_hint_color).font_weight(FontWeight::MEDIUM).truncate())
                .into_any_element(),
            Some(s) => text(s, 9.5, MUTED).flex_1().min_w(px(0.)).truncate().into_any_element(),
            None => div().into_any_element(),
        })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .when(on("latency") && latency.is_some(), |d| {
                    d.child(text(format!("{:.0} ms", latency.unwrap()), 10., MUTED))
                })
                .when(on("loss") && loss.is_some(), |d| {
                    let v = loss.unwrap();
                    d.child(text(format!("{v:.1}%"), 10., if v >= 1. { WARN } else { MUTED }))
                })
                .when(show_footer_left_only, |d| {
                    let label: SharedString = match (&battery_left, &battery_alert) {
                        (Some(left), Some(alert)) => format!("{left} · {alert}").into(),
                        (Some(left), None) => left.clone().into(),
                        (None, Some(alert)) => alert.clone().into(),
                        (None, None) => SharedString::default(),
                    };
                    d.child(text(label, 10., if data.battery_critical { BAD } else { MUTED }))
                })
                .when(show_footer_battery, |d| {
                    let mut parts = vec![battery_text.to_string()];
                    if let Some(left) = &battery_left {
                        parts.push(left.clone());
                    }
                    if let Some(alert) = &battery_alert {
                        parts.push(alert.clone());
                    }
                    let label: SharedString = parts.join(" · ").into();
                    d.child(battery_cell(data.battery.unwrap_or(0), label, data.battery_critical))
                }),
        );

    let body = div().flex().flex_col().flex_1().min_h(px(0.)).justify_center().gap(px(8.)).child(hero).when(
        on("graph"),
        |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(2.))
                    .child(div().flex_1().min_h(px(20.)).child(graph(
                        &samples,
                        island_window::peak_kbps(cx),
                        2.,
                        accent,
                    )))
                    .child(div().h(px(13.)).when(island_window::hovered(cx), |d| match graph_stats(&samples) {
                        Some((min, avg, max)) => {
                            d.child(text(ui_model::t!("island.graph_stats", min, avg, max), 9.5, MUTED))
                        }
                        None => d,
                    })),
            )
        },
    );

    let card = div()
        .flex()
        .flex_col()
        .size_full()
        .px(px(16.))
        .py(px(13.))
        .gap(px(7.))
        .child(header)
        .child(body)
        .when_some(buds_row, |d, row| d.child(row))
        .when_some(buds_details_row, |d, row| d.child(row))
        .when_some(media_row, |d, row| d.child(row))
        .when(show_footer, |d| d.child(footer))
        .when_some(peek_bar(island_window::peek_remaining(cx), accent), |d, bar| d.child(bar));

    fade("island-card", card)
}

fn on_media_enabled(cx: &App) -> bool {
    crate::state::snapshot(cx).is_some_and(|s| s.settings.island_media)
}

fn peek_bar(frac: Option<f32>, accent: u32) -> Option<Div> {
    let frac = frac?;
    if frac < 0.02 {
        return None;
    }
    Some(
        div()
            .w_full()
            .h(px(3.))
            .rounded(px(1.5))
            .bg(rgba(0xFFFFFF14))
            .child(div().h_full().w(relative(frac)).rounded(px(1.5)).bg(rgba(accent))),
    )
}

/// Cross-fades the pill/card content in over the morph, so the text settles
/// into place instead of popping in while the window is still growing
fn fade(id: &'static str, el: Div) -> AnyElement {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(240)).with_easing(|t| 1. - (1. - t).powi(3)),
        |el, delta| el.opacity(delta),
    )
    .into_any_element()
}

fn profile_label(profile: &str, codec: &str) -> String {
    let profile = profile.trim();
    let codec = codec.trim();
    if codec.is_empty() {
        return profile.to_owned();
    }
    match profile.rfind(" | ") {
        Some(at) if profile[at + 3..].trim().eq_ignore_ascii_case(codec) => profile[..at].trim_end().to_owned(),
        _ => profile.to_owned(),
    }
}

fn state_text(state: StreamState) -> SharedString {
    match state {
        StreamState::Idle => t("island.idle").into(),
        StreamState::Connecting => t("island.connecting").into(),
        StreamState::Streaming => t("island.streaming").into(),
        StreamState::Reconnecting => t("island.reconnecting").into(),
        StreamState::Error => t("island.error").into(),
    }
}

fn text(value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(relative(1.4))
        .text_color(rgba(color))
        .font_family(theme::FONT)
        .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
        .child(value.into())
}

fn svg_icon(svg: &'static [u8], sz: f32, color: u32) -> Icon {
    Icon::default().data(svg).w(px(sz)).h(px(sz)).text_color(rgba(color))
}

fn drop_dot(severity: crate::state::DropSeverity) -> Div {
    use crate::state::DropSeverity;
    div().w(px(10.)).h(px(10.)).flex().items_center().justify_center().when(severity != DropSeverity::None, |d| {
        let color = if severity == DropSeverity::Heavy { BAD } else { WARN };
        d.child(div().w(px(5.)).h(px(5.)).rounded_full().bg(rgba(color)))
    })
}

fn sparkline(samples: &[u32], peak: f64, accent: u32) -> Div {
    let shown = &samples[samples.len().saturating_sub(14)..];
    let max = peak.max(1.);
    let n = shown.len().max(1) as f32;
    let bars = shown
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let height = if v == 0 { 1.5 } else { (v as f64 / max * 9.).max(2.) as f32 };
            let alpha = 0.35 + 0.65 * (i as f32 / n);
            div().flex_1().h(px(height)).rounded(px(1.)).bg(rgba(accent).opacity(alpha))
        })
        .collect::<Vec<_>>();
    div().flex().flex_none().items_end().gap(px(1.)).w(px(40.)).h(px(11.)).children(bars)
}

fn graph_stats(samples: &[u32]) -> Option<(u32, u32, u32)> {
    let mut iter = samples.iter().copied().filter(|v| *v > 0);
    let first = iter.next()?;
    let (min, max, sum, count) = iter.fold((first, first, u64::from(first), 1u64), |(min, max, sum, count), v| {
        (min.min(v), max.max(v), sum + u64::from(v), count + 1)
    });
    Some((min, (sum / count) as u32, max))
}

fn battery_left_text(mins: u32) -> String {
    let (h, m) = (mins / 60, mins % 60);
    if h > 0 && m > 0 {
        ui_model::t!("island.battery_left_hm", h.to_string(), m.to_string())
    } else if h > 0 {
        ui_model::t!("island.battery_left_h", h.to_string())
    } else {
        ui_model::t!("island.battery_left_m", m.to_string())
    }
}

fn menu_label(id: &str, mic_muted: bool) -> String {
    match id {
        "main" => t("island.menu_main"),
        "diagnostics" => t("island.menu_diagnostics"),
        "settings" => t("island.menu_settings"),
        "codecs" => t("island.menu_codecs"),
        "devices" => t("island.menu_devices"),
        "processes" => t("island.menu_processes"),
        "flyout" => t("island.menu_flyout"),
        "eq_next" => t("island.menu_eq_cycle"),
        "noise_cycle" => t("island.menu_noise_cycle"),
        "low_latency" => t("island.menu_low_latency"),
        "mic_toggle" => t(if mic_muted { "island.menu_unmute_mic" } else { "island.menu_mute_mic" }),
        "disconnect" => t("island.menu_disconnect"),
        "reconnect" => t("island.menu_reconnect"),
        "resync" => t("island.menu_resync"),
        "output_next" => t("island.menu_output_next"),
        "volume_mixer" => t("island.menu_volume_mixer"),
        "peek_toggle" => t("island.menu_peek_toggle"),
        "click_through" => t("island.menu_click_through"),
        "island_top" => t("island.menu_top_center"),
        "restart_island" => t("island.menu_restart_island"),
        _ => t("island.menu_off"),
    }
}

fn action_row(id: &'static str, label: String) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("island-action-{id}")))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(8.))
        .hover(|d| d.bg(rgba(PILL)))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            island_window::run_action(id, cx);
        })
        .child(text(label, 12., TEXT))
}

fn dot(state: StreamState, size: f32) -> Div {
    let color = match state {
        StreamState::Streaming => GOOD,
        StreamState::Connecting | StreamState::Reconnecting => WARN,
        StreamState::Error => BAD,
        StreamState::Idle => MUTED,
    };
    div().w(px(size)).h(px(size)).rounded_full().bg(rgba(color))
}

fn logo(height: f32, accent: u32) -> impl IntoElement {
    let bar = |h: f32| div().w(px(height / 5.5)).h(px(h)).rounded_full().bg(rgba(accent));
    div()
        .flex()
        .items_end()
        .gap(px(1.5))
        .h(px(height))
        .child(bar(height * 0.5))
        .child(bar(height))
        .child(bar(height * 0.72))
}

fn pill_badge(label: impl Into<SharedString>, highlight: bool, accent: u32, accent_pill: u32) -> Div {
    let (bg, fg) = if highlight { (accent_pill, accent) } else { (PILL, TEXT) };
    div()
        .flex_none()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(rgba(bg))
        .child(text(label, 9.5, fg).font_weight(FontWeight::MEDIUM))
}

fn codec_badge(codec: SharedString) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(999.))
        .bg(rgba(PILL))
        .child(text(codec, 10., TEXT).font_weight(FontWeight::SEMIBOLD))
}

fn secondary_badge(count: usize, accent: u32, accent_pill: u32) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(rgba(accent_pill))
        .child(text(format!("+{count}"), 9.5, accent).font_weight(FontWeight::SEMIBOLD))
}

fn battery_color(level: u8) -> u32 {
    let level = level.min(100);
    if level <= 20 {
        BAD
    } else if level <= 40 {
        WARN
    } else {
        GOOD
    }
}

fn anc_label(mode: NoiseMode) -> String {
    match mode {
        NoiseMode::Off => t("island.anc_off"),
        NoiseMode::NoiseCancellation => t("island.anc_on"),
        NoiseMode::Transparency => t("island.anc_transparency"),
        NoiseMode::Adaptive => t("island.anc_adaptive"),
    }
}

fn bud_item(side: &'static str, b: BudBattery, critical_percent: u8) -> Div {
    let level = b.percent.min(100);
    let critical = !b.charging && critical_percent > 0 && level < critical_percent;
    // A charging bud is in its case, not worn: muted like a disconnected
    // side's neighbors, told apart by the dot rather than by full color
    let pct_color = if b.charging {
        MUTED
    } else if critical {
        BAD
    } else if level <= 40 {
        battery_color(level)
    } else {
        TEXT
    };
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .child(text(side, 9.5, MUTED).font_weight(FontWeight::MEDIUM))
        .child(text(format!("{level}%"), 9.5, pct_color).font_weight(FontWeight::MEDIUM))
        .when(b.charging, |d| d.child(div().w(px(4.)).h(px(4.)).rounded_full().bg(rgba(GOOD))))
}

fn status_chip(label: String, highlight: bool, accent: u32, accent_pill: u32) -> Div {
    let (bg, fg) = if highlight { (accent_pill, accent) } else { (PILL, TEXT) };
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.5))
        .rounded(px(999.))
        .bg(rgba(bg))
        .child(text(label, 9.5, fg).font_weight(FontWeight::MEDIUM))
}

fn interactive_anc_chip(id: &'static str, b: &BudsStatus, accent: u32, accent_pill: u32) -> Option<AnyElement> {
    let mode = b.noise?;
    let chip = if !b.read_only && b.noise_modes.len() >= 2 {
        status_chip(anc_label(mode), false, accent, accent_pill)
            .id(id)
            .cursor_pointer()
            .hover(move |d| d.bg(rgba(accent_pill)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
                crate::state::cycle_noise_control(cx);
            })
            .into_any_element()
    } else {
        status_chip(anc_label(mode), false, accent, accent_pill).into_any_element()
    };
    Some(chip)
}

fn interactive_game_chip(id: &'static str, b: &BudsStatus, accent: u32, accent_pill: u32) -> Option<AnyElement> {
    let on = b.low_latency?;
    let label = format!("{} {}", t("island.game_mode"), t(if on { "ui.home.bud_on" } else { "ui.home.bud_off" }));
    let chip = if !b.read_only {
        status_chip(label, on, accent, accent_pill)
            .id(id)
            .cursor_pointer()
            .hover(move |d| d.bg(rgba(accent_pill)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
                crate::state::toggle_low_latency(cx);
            })
            .into_any_element()
    } else {
        status_chip(label, on, accent, accent_pill).into_any_element()
    };
    Some(chip)
}

fn buds_strip(b: &BudsStatus, show_battery: bool, critical_percent: u8, accent: u32, accent_pill: u32) -> Div {
    let mut left_group = div().flex().items_center().gap(px(7.));
    if show_battery {
        if let Some(left) = b.left {
            left_group = left_group.child(bud_item("L", left, critical_percent));
        }
        if let Some(right) = b.right {
            left_group = left_group.child(bud_item("R", right, critical_percent));
        }
        if let Some(case) = b.case {
            left_group = left_group.child(bud_item("C", case, critical_percent));
        }
    }
    let mut right_group = div().flex().items_center().gap(px(5.));
    if let Some(chip) = interactive_anc_chip("island-chip-anc", b, accent, accent_pill) {
        right_group = right_group.child(chip);
    }
    if let Some(chip) = interactive_game_chip("island-chip-game", b, accent, accent_pill) {
        right_group = right_group.child(chip);
    }
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .h(px(18.))
        .child(left_group)
        .child(right_group)
}

const SVG_MEDIA_PREV: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><rect x="2.2" y="3" width="2" height="10" rx="1"/><path d="M13.2 3.45a.85.85 0 0 0-1.32-.7L5.6 7.3a.85.85 0 0 0 0 1.4l6.28 4.55a.85.85 0 0 0 1.32-.7V3.45Z"/></svg>"#;
const SVG_MEDIA_PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M4.3 2.9a.95.95 0 0 1 1.45-.8l8 5.1a.95.95 0 0 1 0 1.6l-8 5.1a.95.95 0 0 1-1.45-.8V2.9Z"/></svg>"#;
const SVG_MEDIA_PAUSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><rect x="3.5" y="2.8" width="3" height="10.4" rx="1.1"/><rect x="9.5" y="2.8" width="3" height="10.4" rx="1.1"/></svg>"#;
const SVG_MEDIA_NEXT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M2.8 3.45a.85.85 0 0 1 1.32-.7L10.4 7.3a.85.85 0 0 1 0 1.4l-6.28 4.55a.85.85 0 0 1-1.32-.7V3.45Z"/><rect x="11.8" y="3" width="2" height="10" rx="1"/></svg>"#;
const SVG_MEDIA_EXPAND: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M9.75 2a.75.75 0 0 0 0 1.5h1.69L8.22 6.72a.75.75 0 0 0 1.06 1.06l3.22-3.22v1.69a.75.75 0 0 0 1.5 0V2.75A.75.75 0 0 0 13.25 2h-3.5Zm-3.5 12a.75.75 0 0 0 0-1.5H4.56l3.22-3.22a.75.75 0 1 0-1.06-1.06L3.5 11.44V9.75a.75.75 0 0 0-1.5 0v3.5c0 .41.34.75.75.75h3.5Z"/></svg>"#;
const SVG_MEDIA_COLLAPSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M13.78 2.22a.75.75 0 0 0-1.06 0L9.5 5.44V3.75a.75.75 0 0 0-1.5 0v3.5c0 .41.34.75.75.75h3.5a.75.75 0 0 0 0-1.5h-1.69l3.22-3.22a.75.75 0 0 0 0-1.06ZM2.22 13.78a.75.75 0 0 0 1.06 0l3.22-3.22v1.69a.75.75 0 0 0 1.5 0v-3.5a.75.75 0 0 0-.75-.75h-3.5a.75.75 0 0 0 0 1.5h1.69l-3.22 3.22a.75.75 0 0 0 0 1.06Z"/></svg>"#;
const SVG_MEDIA_TO_SPLIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M3 2.5h10a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2Zm.2 1.4h4.3a.8.8 0 0 1 .8.8v6.6a.8.8 0 0 1-.8.8H3.2a.8.8 0 0 1-.8-.8V4.7a.8.8 0 0 1 .8-.8Zm7.3 0h2.3a.8.8 0 0 1 .8.8v6.6a.8.8 0 0 1-.8.8h-2.3a.8.8 0 0 1-.8-.8V4.7a.8.8 0 0 1 .8-.8Z"/></svg>"#;
const SVG_MEDIA_TO_STAGE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M3 2.5h10a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2Zm.2 1.4h9.6a.8.8 0 0 1 .8.8v6.6a.8.8 0 0 1-.8.8H3.2a.8.8 0 0 1-.8-.8V4.7a.8.8 0 0 1 .8-.8Z"/><rect x="3.5" y="4.9" width="3.2" height="3.2" rx="0.7"/><rect x="3.5" y="9.4" width="9" height="1.4" rx="0.7"/></svg>"#;
const SVG_MEDIA_MUSIC: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" fill="currentColor"><path d="M15.35 2.52a1 1 0 0 1 .65.94v9.29a2.75 2.75 0 1 1-1.5-2.45V6.72L8 8.35v6.4a2.75 2.75 0 1 1-1.5-2.45V5.75a1 1 0 0 1 .76-.97l7.5-1.88a1 1 0 0 1 .59-.38Z"/></svg>"#;
const SVG_MEDIA_SPEAKER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M7.56 2.66A.75.75 0 0 1 8.5 3.2v9.6a.75.75 0 0 1-1.26.55L4.4 10.75H2.5A1.5 1.5 0 0 1 1 9.25v-2.5a1.5 1.5 0 0 1 1.5-1.5H4.4l2.84-2.6a.75.75 0 0 1 .32.01Zm3.15 2.02a.65.65 0 0 1 .92.04 5 5 0 0 1 0 6.56.65.65 0 1 1-.96-.88 3.7 3.7 0 0 0 0-4.8.65.65 0 0 1 .04-.92Z"/></svg>"#;
const SVG_MEDIA_MUTED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M7.56 2.66A.75.75 0 0 1 8.5 3.2v9.6a.75.75 0 0 1-1.26.55L4.4 10.75H2.5A1.5 1.5 0 0 1 1 9.25v-2.5a1.5 1.5 0 0 1 1.5-1.5H4.4l2.84-2.6a.75.75 0 0 1 .32.01Zm2.66 3.56a.65.65 0 0 1 .92 0L12.5 7.58l1.36-1.36a.65.65 0 1 1 .92.92L13.42 8.5l1.36 1.36a.65.65 0 1 1-.92.92L12.5 9.42l-1.36 1.36a.65.65 0 1 1-.92-.92L11.58 8.5l-1.36-1.36a.65.65 0 0 1 0-.92Z"/></svg>"#;
const SVG_MEDIA_OPEN_WIN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M9 2.25a.75.75 0 0 0 0 1.5h2.19L7.22 7.72a.75.75 0 1 0 1.06 1.06l3.97-3.97V7a.75.75 0 0 0 1.5 0V3a.75.75 0 0 0-.75-.75H9Z"/><path d="M4.25 3.75A2 2 0 0 0 2.25 5.75v6a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2V9.5a.75.75 0 0 0-1.5 0v2.25a.5.5 0 0 1-.5.5h-6a.5.5 0 0 1-.5-.5v-6a.5.5 0 0 1 .5-.5H6.5a.75.75 0 0 0 0-1.5H4.25Z"/></svg>"#;

fn snap_label(zone: SnapZone) -> String {
    match zone {
        SnapZone::TopCenter => t("island.snap_top_center"),
        SnapZone::EdgeOrCorner => t("island.snap_dock"),
    }
}

fn source_switcher_pill(id: &'static str, m: &MediaNowPlaying, accent: u32, accent_pill: u32) -> Option<AnyElement> {
    if m.sessions.len() <= 1 {
        return None;
    }
    let pos = m.sessions.iter().position(|s| s.source_app.eq_ignore_ascii_case(&m.source_app)).unwrap_or(0) + 1;
    let label = format!("{} · {pos}/{} ⇄", m.source_badge(), m.sessions.len());
    Some(
        div()
            .id(id)
            .flex_none()
            .px(px(6.))
            .py(px(1.5))
            .rounded(px(999.))
            .bg(rgba(accent_pill))
            .border_1()
            .border_color(rgba((accent & 0xFFFFFF00) | 0x44))
            .cursor_pointer()
            .hover(|d| d.bg(rgba(0xFFFFFF24)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
                crate::state::media_cycle_session(cx);
            })
            .child(text(label, 9., accent).font_weight(FontWeight::SEMIBOLD))
            .into_any_element(),
    )
}

fn artwork_card(art: Option<&Arc<Image>>, sz: f32, radius: f32, badge: Option<&str>, accent: u32) -> Div {
    let second = if (accent >> 8) == 0x67E8F9 { 0x4338CAFF } else { 0x1E293BFF };
    let first = if (accent >> 8) == 0x67E8F9 { 0x06B6D4FF } else { accent };
    let bg = linear_gradient(135., linear_color_stop(rgba(first), 0.), linear_color_stop(rgba(second), 1.));
    let note_sz = (sz * 0.42).round();
    div()
        .relative()
        .flex_none()
        .w(px(sz))
        .h(px(sz))
        .rounded(px(radius))
        .border_1()
        .border_color(rgba(0xFFFFFF2A))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(svg_icon(SVG_MEDIA_MUSIC, note_sz, 0xFFFFFFE6))
        .when_some(art.cloned(), |d, img_data| {
            d.child(
                img(img_data)
                    .absolute()
                    .size_full()
                    .rounded(px(radius))
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(|| div().size_full().into_any_element()),
            )
        })
        .when_some(badge, |d, b| {
            d.child(
                div()
                    .absolute()
                    .right(px(5.))
                    .bottom(px(5.))
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(999.))
                    .bg(rgba(0x090D16D8))
                    .border_1()
                    .border_color(rgba(0xFFFFFF24))
                    .child(text(b.to_owned(), 8., TEXT).font_weight(FontWeight::SEMIBOLD)),
            )
        })
}

fn interactive_video_artwork(
    id: &'static str,
    art: Option<&Arc<Image>>,
    sz: f32,
    radius: f32,
    badge: &str,
    accent: u32,
) -> Stateful<Div> {
    artwork_card(art, sz, radius, Some(badge), accent)
        .id(id)
        .cursor_pointer()
        .hover(move |d| d.border_color(rgba(accent)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::touch_interaction(cx);
            crate::state::focus_media_video_window(cx);
        })
        .child(
            div()
                .absolute()
                .right(px(5.))
                .top(px(5.))
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(rgba(0x090D16C8))
                .border_1()
                .border_color(rgba(0xFFFFFF2A))
                .flex()
                .items_center()
                .justify_center()
                .child(svg_icon(SVG_MEDIA_OPEN_WIN, 9., TEXT)),
        )
}

fn open_video_chip(id: &'static str, accent: u32, accent_pill: u32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.5))
        .px(px(6.))
        .py(px(1.5))
        .rounded(px(999.))
        .bg(rgba(accent_pill))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0xFFFFFF24)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::touch_interaction(cx);
            crate::state::focus_media_video_window(cx);
        })
        .child(svg_icon(SVG_MEDIA_OPEN_WIN, 8.5, accent))
        .child(text(t("island.media_open_video"), 9., accent).font_weight(FontWeight::SEMIBOLD))
}

#[derive(Clone, Copy)]
struct EqSpec {
    count: usize,
    bar_w: f32,
    max_h: f32,
    gap: f32,
}

impl EqSpec {
    const PILL: Self = Self { count: 5, bar_w: 2., max_h: 12., gap: 1.5 };
    const STAGE: Self = Self { count: 7, bar_w: 3.2, max_h: 34., gap: 2.5 };
    const SPLIT: Self = Self { count: 5, bar_w: 2.5, max_h: 13., gap: 2. };
}

fn eq_bars(playing: bool, phase: u64, reduce_motion: bool, spec: EqSpec, accent: u32) -> Div {
    const BASE_PATTERN: [f32; 7] = [0.42, 0.88, 0.62, 1.0, 0.56, 0.84, 0.66];
    let bars = (0..spec.count).map(|i| {
        let frac = if !playing {
            0.22 + (i % 2) as f32 * 0.08
        } else if reduce_motion {
            BASE_PATTERN[i % BASE_PATTERN.len()]
        } else {
            let p = ((phase as f32) * 0.65) + (i as f32) * 1.15;
            let wave = (p.sin() * 0.28 + (p * 0.57 + 1.1).cos() * 0.16).abs();
            (0.32 + wave + (BASE_PATTERN[i % BASE_PATTERN.len()] * 0.48)).clamp(0.24, 1.0)
        };
        let color = if playing { accent } else { MUTED };
        let alpha = if playing { 0.48 + 0.52 * ((i + 1) as f32 / spec.count.max(1) as f32) } else { 0.45 };
        div()
            .w(px(spec.bar_w))
            .h(px((spec.max_h * frac).max(3.)))
            .rounded(px(spec.bar_w / 2.))
            .bg(rgba(color).opacity(alpha))
    });
    div().flex().flex_none().items_end().gap(px(spec.gap)).h(px(spec.max_h)).children(bars)
}

fn transport_btn(
    id: &'static str,
    svg: &'static [u8],
    enabled: bool,
    hero: bool,
    sz: f32,
    glyph_sz: f32,
    on_press: fn(&mut App),
) -> AnyElement {
    let (bg, fg, hover_bg) = if hero { (0xFFFFFFFF, 0x090D16FF, 0xFFFFFFE2) } else { (0xFFFFFF16, TEXT, 0xFFFFFF2A) };
    let base = div()
        .id(id)
        .flex_none()
        .w(px(sz))
        .h(px(sz))
        .rounded_full()
        .bg(rgba(bg))
        .flex()
        .items_center()
        .justify_center()
        .when(!enabled, |d| d.opacity(0.4))
        .child(svg_icon(svg, glyph_sz, if enabled || hero { fg } else { MUTED }));
    if enabled {
        base.cursor_pointer()
            .hover(move |d| d.bg(rgba(hover_bg)))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
                on_press(cx);
            })
            .into_any_element()
    } else {
        base.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::touch_interaction(cx);
        })
        .into_any_element()
    }
}

/// Upgraded clickable 52 px Media Card on the compact expanded card.
fn render_media_card(m: &MediaNowPlaying, art: Option<&Arc<Image>>, accent: u32, accent_pill: u32) -> Stateful<Div> {
    let play_svg = if m.playing { SVG_MEDIA_PAUSE } else { SVG_MEDIA_PLAY };
    let primary_title = if m.title.is_empty() { m.artist.as_str() } else { m.title.as_str() };
    let subtitle = m.subtitle();
    div()
        .id("island-media-card")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.))
        .h(px(52.))
        .px(px(9.))
        .rounded(px(14.))
        .bg(rgba(MEDIA_CARD_BG))
        .border_1()
        .border_color(rgba(MEDIA_CARD_BORDER))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(MEDIA_CARD_HOVER)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::set_media_expanded(true, cx);
        })
        .child(artwork_card(art, 34., 8., None, accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .child(text(primary_title.to_owned(), 11., TEXT).font_weight(FontWeight::SEMIBOLD).truncate())
                .when(!subtitle.is_empty(), |d| d.child(text(subtitle, 9.5, MUTED).truncate())),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .child(transport_btn(
                    "island-media-prev",
                    SVG_MEDIA_PREV,
                    m.can_previous,
                    false,
                    22.,
                    10.,
                    crate::state::media_previous,
                ))
                .child(transport_btn(
                    "island-media-toggle",
                    play_svg,
                    m.can_play_pause,
                    true,
                    24.,
                    10.5,
                    crate::state::media_toggle_play_pause,
                ))
                .child(transport_btn(
                    "island-media-next",
                    SVG_MEDIA_NEXT,
                    m.can_next,
                    false,
                    22.,
                    10.,
                    crate::state::media_next,
                ))
                .child(
                    div()
                        .id("island-media-expand")
                        .ml(px(2.))
                        .w(px(22.))
                        .h(px(22.))
                        .rounded_full()
                        .bg(rgba(accent_pill))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|d| d.bg(rgba(0xFFFFFF28)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                            island_window::set_media_expanded(true, cx);
                        })
                        .child(svg_icon(SVG_MEDIA_EXPAND, 10.5, accent)),
                ),
        )
}

fn scrubber(m: &MediaNowPlaying, preview_ms: Option<u64>, accent: u32, interactive: bool) -> Div {
    let now_ms = unix_now_ms();
    let duration_ms = m.duration_ms;
    let pos_ms = preview_ms.unwrap_or_else(|| m.live_position_ms(now_ms));
    let seekable = interactive && m.can_seek && duration_ms > 0;
    let (progress, left_label, right_label) = if duration_ms > 0 {
        let clamped = pos_ms.min(duration_ms);
        let frac = (clamped as f64 / duration_ms as f64).clamp(0., 1.) as f32;
        (frac, format_duration_ms(clamped), format_remaining_ms(clamped, duration_ms))
    } else {
        (if m.playing { 1. } else { 0. }, format_duration_ms(pos_ms), t("island.media_live"))
    };

    let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let bounds_paint = Rc::clone(&bounds_cell);
    let bounds_click = Rc::clone(&bounds_cell);

    let track = div()
        .id("island-media-scrubber")
        .relative()
        .flex_1()
        .h(px(12.))
        .flex()
        .items_center()
        .when(seekable, |d| d.cursor_pointer())
        .child(
            div()
                .w_full()
                .h(px(4.5))
                .rounded(px(999.))
                .bg(rgba(0xFFFFFF1E))
                .child(div().h_full().w(relative(progress)).rounded(px(999.)).bg(rgba(accent))),
        )
        .when(duration_ms > 0, |d| {
            d.child(
                div()
                    .absolute()
                    .left(relative(progress))
                    .ml(px(-5.))
                    .w(px(10.))
                    .h(px(10.))
                    .rounded_full()
                    .bg(rgba(0xFFFFFFFF)),
            )
        })
        .child(
            canvas(
                move |bounds, _, _| {
                    bounds_paint.set(bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .when(seekable, |d| {
            d.on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                island_window::begin_scrub_drag(bounds_click.get(), duration_ms, ev.position.x, cx);
            })
        })
        .when(!seekable, |d| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
            })
        });

    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.))
        .w_full()
        .child(text(left_label, 10., MUTED).min_w(px(28.)))
        .child(track)
        .child(div().min_w(px(32.)).flex().justify_end().child(text(right_label, 10., MUTED)))
}

fn control_volume_bar(c: &LargeMediaCtx<'_>, width: f32) -> Div {
    let target_pill = |id: &'static str, label: String, active: bool, accent: u32, accent_pill: u32| {
        let (bg, fg, border) =
            if active { (accent_pill, accent, (accent & 0xFFFFFF00) | 0x44) } else { (PILL, MUTED, 0xFFFFFF1E) };
        div()
            .id(id)
            .flex_none()
            .px(px(6.))
            .py(px(1.5))
            .rounded(px(999.))
            .bg(rgba(bg))
            .border_1()
            .border_color(rgba(border))
            .cursor_pointer()
            .hover(|d| d.bg(rgba(0xFFFFFF24)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
                island_window::toggle_volume_target(cx);
            })
            .child(text(label, 8.5, fg).font_weight(FontWeight::SEMIBOLD))
    };

    if c.app_mixer_mode {
        if let Some(ref app) = c.active_mixer {
            let app_key_mute = app.key.clone();
            let app_key_drag = app.key.clone();
            let currently_muted = app.muted;
            let short_name: String = app.name.chars().take(7).collect();
            let frac = if app.muted { 0. } else { (f32::from(app.volume.min(100)) / 100.).clamp(0., 1.) };
            let pct_text = format!("{}%", app.volume.min(100));
            let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
            let bounds_paint = Rc::clone(&bounds_cell);
            let bounds_click = Rc::clone(&bounds_cell);
            let fill_color = if app.muted { MUTED } else { c.media_tint };
            let bar = div()
                .id("island-app-mixer-slider")
                .relative()
                .w(px((width - 14.).max(32.)))
                .h(px(12.))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded(px(999.))
                        .bg(rgba(0xFFFFFF1E))
                        .child(div().h_full().w(relative(frac)).rounded(px(999.)).bg(rgba(fill_color))),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(frac))
                        .ml(px(-3.5))
                        .w(px(7.))
                        .h(px(7.))
                        .rounded_full()
                        .bg(rgba(0xFFFFFFFF)),
                )
                .child(
                    canvas(
                        move |bounds, _, _| {
                            bounds_paint.set(bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    island_window::begin_app_volume_drag(bounds_click.get(), app_key_drag.clone(), ev.position.x, cx);
                });
            let mute_btn = div()
                .id("island-app-mixer-mute")
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|d| d.bg(rgba(0xFFFFFF1C)))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    island_window::touch_interaction(cx);
                    crate::state::request_app_volume_set(&app_key_mute, None, Some(!currently_muted), cx);
                })
                .child(svg_icon(
                    if currently_muted { SVG_MEDIA_MUTED } else { SVG_MEDIA_SPEAKER },
                    11.5,
                    if currently_muted { BAD } else { TEXT },
                ));
            let app_cycle_chip = div()
                .id("island-app-mixer-pick")
                .flex_none()
                .max_w(px(48.))
                .px(px(5.5))
                .py(px(1.5))
                .rounded(px(999.))
                .bg(rgba(c.media_tint_pill))
                .border_1()
                .border_color(rgba((c.media_tint & 0xFFFFFF00) | 0x44))
                .cursor_pointer()
                .hover(|d| d.bg(rgba(0xFFFFFF24)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                    island_window::cycle_selected_mixer_app(cx);
                })
                .child(text(short_name, 8.5, c.media_tint).font_weight(FontWeight::SEMIBOLD).truncate());
            return div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .child(target_pill(
                    "island-vol-bt-back",
                    t("island.vol_headphones"),
                    false,
                    c.media_tint,
                    c.media_tint_pill,
                ))
                .child(app_cycle_chip)
                .child(mute_btn)
                .child(bar)
                .child(div().min_w(px(26.)).flex().justify_end().child(text(pct_text, 9.5, MUTED)));
        }
        return div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .child(target_pill(
                "island-vol-bt-back",
                t("island.vol_headphones"),
                false,
                c.media_tint,
                c.media_tint_pill,
            ))
            .child(text(t("island.vol_app_none"), 9.5, MUTED));
    }

    let (frac, pct_text, active) = match c.effective_vol {
        Some(v) => {
            let clamped = v.min(127);
            let frac = (f32::from(clamped) / 127.).clamp(0., 1.);
            let pct = (frac * 100.).round() as u8;
            (frac, format!("{pct}%"), true)
        }
        None => (0., "—".to_owned(), false),
    };
    let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let bounds_paint = Rc::clone(&bounds_cell);
    let bounds_click = Rc::clone(&bounds_cell);
    let fill_color = if c.effective_vol.is_some() { 0xFFFFFFFF } else { MUTED };

    let bar = div()
        .id("island-media-volume")
        .relative()
        .w(px(width))
        .h(px(12.))
        .flex()
        .items_center()
        .when(active, |d| d.cursor_pointer())
        .when(c.effective_vol.is_none(), |d| d.opacity(0.45))
        .child(
            div()
                .w_full()
                .h(px(4.))
                .rounded(px(999.))
                .bg(rgba(0xFFFFFF1E))
                .child(div().h_full().w(relative(frac)).rounded(px(999.)).bg(rgba(fill_color))),
        )
        .when(c.effective_vol.is_some(), |d| {
            d.child(
                div()
                    .absolute()
                    .left(relative(frac))
                    .ml(px(-3.5))
                    .w(px(7.))
                    .h(px(7.))
                    .rounded_full()
                    .bg(rgba(0xFFFFFFFF)),
            )
        })
        .child(
            canvas(
                move |bounds, _, _| {
                    bounds_paint.set(bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .when(active, |d| {
            d.on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                island_window::begin_volume_drag(bounds_click.get(), ev.position.x, cx);
            })
        })
        .when(!active, |d| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::touch_interaction(cx);
            })
        });

    let vol_icon = div()
        .id("island-vol-target-toggle")
        .flex()
        .items_center()
        .gap(px(3.))
        .px(px(4.))
        .py(px(2.))
        .rounded(px(999.))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(PILL)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::toggle_volume_target(cx);
        })
        .child(svg_icon(SVG_MEDIA_SPEAKER, 11.5, MUTED))
        .child(text(t("island.vol_headphones"), 8.5, MUTED).font_weight(FontWeight::MEDIUM));

    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .child(vol_icon)
        .child(bar)
        .child(div().min_w(px(26.)).flex().justify_end().child(text(pct_text, 10., MUTED)))
}

struct LargeMediaCtx<'a> {
    media: &'a MediaNowPlaying,
    art: Option<&'a Arc<Image>>,
    profile: &'a str,
    state: StreamState,
    state_text: &'a SharedString,
    fallback_text: &'a SharedString,
    streaming: bool,
    bitrate: u32,
    codec_text: &'a SharedString,
    show_codec_badge: bool,
    sample_rate: u32,
    bits: u32,
    battery: Option<u8>,
    show_battery: bool,
    battery_critical: bool,
    buds: Option<&'a BudsStatus>,
    secondary_active: usize,
    latency: Option<f64>,
    loss: Option<f64>,
    show_latency: bool,
    show_loss: bool,
    show_graph: bool,
    samples: &'a [u32],
    peak_kbps: f64,
    effective_vol: Option<u8>,
    app_mixer_mode: bool,
    active_mixer: Option<MixerApp>,
    health_hint: Option<&'a SmartHealthHint>,
    scrub_preview_ms: Option<u64>,
    anim_phase: u64,
    reduce_motion: bool,
    accent: u32,
    accent_pill: u32,
    media_tint: u32,
    media_tint_pill: u32,
    peek_frac: Option<f32>,
}

fn format_khz(rate_hz: u32) -> String {
    if rate_hz == 0 {
        return String::new();
    }
    if rate_hz.is_multiple_of(1000) {
        format!("{} kHz", rate_hz / 1000)
    } else {
        format!("{:.1} kHz", rate_hz as f32 / 1000.)
    }
}

fn layout_switch_btn(id: &'static str, svg: &'static [u8], label: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(6.5))
        .py(px(2.))
        .rounded(px(999.))
        .bg(rgba(PILL))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0xFFFFFF24)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::toggle_media_layout(cx);
        })
        .child(svg_icon(svg, 9.5, TEXT))
        .child(text(label, 9.5, TEXT).font_weight(FontWeight::MEDIUM))
}

fn collapse_media_btn(id: &'static str, label: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(7.))
        .py(px(2.))
        .rounded(px(999.))
        .bg(rgba(PILL))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0xFFFFFF24)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
            island_window::set_media_expanded(false, cx);
        })
        .child(svg_icon(SVG_MEDIA_COLLAPSE, 9.5, TEXT))
        .child(text(label, 9.5, TEXT).font_weight(FontWeight::MEDIUM))
}

fn compact_battery_summary(buds: Option<&BudsStatus>, battery: Option<u8>) -> Option<String> {
    if let Some(b) = buds {
        match (b.left, b.right) {
            (Some(l), Some(r)) => return Some(format!("L {}% · R {}%", l.percent.min(100), r.percent.min(100))),
            (Some(l), None) => return Some(format!("L {}%", l.percent.min(100))),
            (None, Some(r)) => return Some(format!("R {}%", r.percent.min(100))),
            (None, None) => {}
        }
    }
    battery.map(|b| format!("{}%", b.min(100)))
}

/// Option A: Full-width center-expanded macOS Dynamic Island Media Stage (460 x 238 px).
fn render_macos_stage(c: &LargeMediaCtx<'_>) -> Div {
    let badge = c.media.source_badge();
    let rate_pill_text: String = if c.streaming {
        if c.show_codec_badge {
            format!("{} · {} kbps", c.codec_text, c.bitrate)
        } else {
            format!("{} kbps", c.bitrate)
        }
    } else {
        c.state_text.to_string()
    };
    let bat_summary = if c.show_battery { compact_battery_summary(c.buds, c.battery) } else { None };

    let top_bar = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .h(px(22.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .flex_1()
                .child(logo(13., c.accent))
                .child(text("KikuLink", 11., TEXT).font_weight(FontWeight::SEMIBOLD))
                .when(!c.profile.is_empty(), |d| {
                    d.child(text(format!("· {}", c.profile), 10., MUTED).flex_1().min_w(px(0.)).truncate())
                }),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .child(pill_badge(rate_pill_text, c.streaming, c.accent, c.accent_pill))
                .when_some(bat_summary, |d, bat| d.child(pill_badge(bat, c.battery_critical, c.accent, c.accent_pill)))
                .child(layout_switch_btn("island-stage-to-split", SVG_MEDIA_TO_SPLIT, t("island.media_switch_split")))
                .child(collapse_media_btn("island-stage-collapse", t("island.media_collapse"))),
        );

    let title = if c.media.title.is_empty() { c.media.artist.clone() } else { c.media.title.clone() };
    let subtitle = c.media.subtitle();
    let audio_spec = if c.streaming && c.sample_rate > 0 && c.bits > 0 {
        Some(format!("{}-bit · {}", c.bits, format_khz(c.sample_rate)))
    } else {
        None
    };

    let mut chips = div().mt(px(2.)).flex().items_center().gap(px(6.));
    chips = chips.child(open_video_chip("island-stage-video", c.media_tint, c.media_tint_pill));
    if let Some(switcher) = source_switcher_pill("island-stage-source", c.media, c.media_tint, c.media_tint_pill) {
        chips = chips.child(switcher);
    }
    if let Some(b) = c.buds {
        if let Some(chip) = interactive_anc_chip("island-stage-anc", b, c.accent, c.accent_pill) {
            chips = chips.child(chip);
        }
        if let Some(chip) = interactive_game_chip("island-stage-game", b, c.accent, c.accent_pill) {
            chips = chips.child(chip);
        }
    }
    if let Some(spec) = audio_spec {
        chips = chips.child(text(spec, 10., MUTED));
    }

    let hero = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(14.))
        .child(interactive_video_artwork("island-stage-art", c.art, 76., 16., &badge, c.media_tint))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(3.))
                .child(text(title, 15., TEXT).font_weight(FontWeight::SEMIBOLD).truncate())
                .when(!subtitle.is_empty(), |d| d.child(text(subtitle, 11.5, MUTED).truncate()))
                .child(chips),
        )
        .child(eq_bars(c.media.playing, c.anim_phase, c.reduce_motion, EqSpec::STAGE, c.media_tint));

    let (link_dot_color, link_summary, link_clickable) = match c.health_hint {
        Some(h) => (if h.severity == IssueSeverity::Bad { BAD } else { WARN }, t(h.key), true),
        None => {
            let mut parts: Vec<String> = Vec::new();
            if c.show_latency
                && let Some(ms) = c.latency
            {
                parts.push(format!("{ms:.0} ms"));
            }
            if c.show_loss
                && let Some(l) = c.loss
            {
                parts.push(format!("{l:.1}%"));
            }
            let summary = if parts.is_empty() { c.state_text.to_string() } else { parts.join(" · ") };
            let c_dot = match c.state {
                StreamState::Streaming => GOOD,
                StreamState::Connecting | StreamState::Reconnecting => WARN,
                StreamState::Error => BAD,
                StreamState::Idle => MUTED,
            };
            (c_dot, summary, false)
        }
    };

    let left_status = if link_clickable {
        div()
            .id("island-stage-health")
            .flex_1()
            .min_w(px(72.))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
                island_window::open_diagnostics(cx);
            })
            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(rgba(link_dot_color)))
            .child(text(link_summary, 9.5, link_dot_color).font_weight(FontWeight::MEDIUM).truncate())
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w(px(72.))
            .flex()
            .items_center()
            .gap(px(5.))
            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(rgba(link_dot_color)))
            .child(text(link_summary, 10., MUTED).truncate())
            .into_any_element()
    };

    let play_svg = if c.media.playing { SVG_MEDIA_PAUSE } else { SVG_MEDIA_PLAY };
    let right_vol_min = if c.app_mixer_mode { 176. } else { 128. };
    let controls = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .h(px(46.))
        .child(left_status)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .child(transport_btn(
                    "island-stage-prev",
                    SVG_MEDIA_PREV,
                    c.media.can_previous,
                    false,
                    32.,
                    14.,
                    crate::state::media_previous,
                ))
                .child(transport_btn(
                    "island-stage-play",
                    play_svg,
                    c.media.can_play_pause,
                    true,
                    42.,
                    16.,
                    crate::state::media_toggle_play_pause,
                ))
                .child(transport_btn(
                    "island-stage-next",
                    SVG_MEDIA_NEXT,
                    c.media.can_next,
                    false,
                    32.,
                    14.,
                    crate::state::media_next,
                )),
        )
        .child(div().flex_1().min_w(px(right_vol_min)).flex().justify_end().child(control_volume_bar(c, 48.)));

    div()
        .flex()
        .flex_col()
        .justify_between()
        .size_full()
        .px(px(18.))
        .py(px(13.))
        .gap(px(8.))
        .child(top_bar)
        .child(hero)
        .child(scrubber(c.media, c.scrub_preview_ms, c.media_tint, true))
        .child(controls)
        .when_some(peek_bar(c.peek_frac, c.accent), |d, bar| d.child(bar))
}

/// Option B: Dual-Wing Split macOS Island (556 x 214 px) — Media Player left + KikuLink telemetry right.
fn render_macos_split_wings(c: &LargeMediaCtx<'_>) -> Div {
    let badge = c.media.source_badge();
    let title = if c.media.title.is_empty() { c.media.artist.clone() } else { c.media.title.clone() };
    let subtitle = c.media.subtitle();
    let player_label = if c.media.player_name.is_empty() { badge.clone() } else { c.media.player_name.clone() };
    let status_line = if c.media.playing {
        ui_model::t!("island.media_playing_via", player_label)
    } else {
        ui_model::t!("island.media_paused_via", player_label)
    };
    let play_svg = if c.media.playing { SVG_MEDIA_PAUSE } else { SVG_MEDIA_PLAY };

    let left_media = div()
        .flex()
        .flex_col()
        .justify_between()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(interactive_video_artwork("island-split-art", c.art, 58., 13., &badge, c.media_tint))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(text(title, 14.5, TEXT).font_weight(FontWeight::SEMIBOLD).truncate())
                        .when(!subtitle.is_empty(), |d| d.child(text(subtitle, 11., MUTED).truncate()))
                        .child(
                            div()
                                .mt(px(3.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(eq_bars(
                                    c.media.playing,
                                    c.anim_phase,
                                    c.reduce_motion,
                                    EqSpec::SPLIT,
                                    c.media_tint,
                                ))
                                .child(text(status_line, 9.5, MUTED).flex_1().min_w(px(0.)).truncate())
                                .child(
                                    div()
                                        .id("island-split-video")
                                        .flex_none()
                                        .w(px(18.))
                                        .h(px(18.))
                                        .rounded_full()
                                        .bg(rgba(c.media_tint_pill))
                                        .border_1()
                                        .border_color(rgba((c.media_tint & 0xFFFFFF00) | 0x44))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|d| d.bg(rgba(0xFFFFFF24)))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                            island_window::touch_interaction(cx);
                                            crate::state::focus_media_video_window(cx);
                                        })
                                        .child(svg_icon(SVG_MEDIA_OPEN_WIN, 9., c.media_tint)),
                                )
                                .when_some(
                                    source_switcher_pill(
                                        "island-split-source",
                                        c.media,
                                        c.media_tint,
                                        c.media_tint_pill,
                                    ),
                                    |d, sw| d.child(sw),
                                ),
                        ),
                ),
        )
        .child(scrubber(c.media, c.scrub_preview_ms, c.media_tint, true))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .child(transport_btn(
                            "island-split-prev",
                            SVG_MEDIA_PREV,
                            c.media.can_previous,
                            false,
                            28.,
                            12.5,
                            crate::state::media_previous,
                        ))
                        .child(transport_btn(
                            "island-split-play",
                            play_svg,
                            c.media.can_play_pause,
                            true,
                            36.,
                            14.5,
                            crate::state::media_toggle_play_pause,
                        ))
                        .child(transport_btn(
                            "island-split-next",
                            SVG_MEDIA_NEXT,
                            c.media.can_next,
                            false,
                            28.,
                            12.5,
                            crate::state::media_next,
                        )),
                )
                .child(control_volume_bar(c, 44.)),
        );

    let mini_slice = &c.samples[c.samples.len().saturating_sub(16)..];
    let bat_text: Option<String> = if c.show_battery {
        if let Some(b) = c.buds
            && (b.left.is_some() || b.right.is_some())
        {
            let mut parts: Vec<String> = Vec::new();
            if let Some(l) = b.left {
                parts.push(format!("L {}%", l.percent.min(100)));
            }
            if let Some(r) = b.right {
                parts.push(format!("R {}%", r.percent.min(100)));
            }
            if let Some(case) = b.case {
                parts.push(format!("C {}%", case.percent.min(100)));
            }
            Some(parts.join(" · "))
        } else {
            c.battery.map(|b| format!("{}%", b.min(100)))
        }
    } else {
        None
    };
    let bat_text = bat_text
        .map(|text| if c.battery_critical { format!("{text} · {}", t("island.battery_critical")) } else { text });

    let mut buds_chips = div().flex().items_center().gap(px(4.)).overflow_hidden();
    let mut has_buds_chips = false;
    if let Some(b) = c.buds {
        if let Some(chip) = interactive_anc_chip("island-split-anc", b, c.accent, c.accent_pill) {
            buds_chips = buds_chips.child(chip);
            has_buds_chips = true;
        }
        if let Some(chip) = interactive_game_chip("island-split-game", b, c.accent, c.accent_pill) {
            buds_chips = buds_chips.child(chip);
            has_buds_chips = true;
        }
    }

    let right_stream = div()
        .flex()
        .flex_col()
        .justify_between()
        .flex_none()
        .w(px(216.))
        .h_full()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(logo(12., c.accent))
                        .child(text("KikuLink", 10.5, TEXT).font_weight(FontWeight::SEMIBOLD))
                        .child(dot(c.state, 5.)),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .child(layout_switch_btn(
                            "island-split-to-stage",
                            SVG_MEDIA_TO_STAGE,
                            t("island.media_switch_stage"),
                        ))
                        .child(collapse_media_btn("island-split-collapse", t("island.media_back"))),
                ),
        )
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(4.))
                .child(if c.streaming {
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .child(text(c.bitrate.to_string(), 22., TEXT).font_weight(FontWeight::SEMIBOLD))
                        .child(text(t("island.kbps_unit"), 9.5, MUTED))
                        .into_any_element()
                } else {
                    text(c.fallback_text.clone(), 14., MUTED).truncate().into_any_element()
                })
                .when(c.show_codec_badge || c.secondary_active > 0, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .when(c.secondary_active > 0, |b| {
                                b.child(secondary_badge(c.secondary_active, c.accent, c.accent_pill))
                            })
                            .when(c.show_codec_badge, |b| {
                                b.child(pill_badge(c.codec_text.clone(), c.streaming, c.accent, c.accent_pill))
                            }),
                    )
                }),
        )
        .when(c.show_graph, |d| d.child(div().h(px(22.)).w_full().child(graph(mini_slice, c.peak_kbps, 2., c.accent))))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .when(bat_text.is_some() || (c.show_latency && c.latency.is_some()), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(match bat_text {
                                Some(bt) => text(bt, 9.5, if c.battery_critical { BAD } else { TEXT })
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .into_any_element(),
                                None => div().into_any_element(),
                            })
                            .when(c.show_latency && c.latency.is_some(), |l| {
                                l.child(text(format!("{:.0} ms", c.latency.unwrap()), 9.5, MUTED))
                            }),
                    )
                })
                .when(has_buds_chips, |d| d.child(buds_chips)),
        );

    div()
        .flex()
        .flex_col()
        .size_full()
        .px(px(18.))
        .py(px(14.))
        .gap(px(6.))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .items_stretch()
                .gap(px(14.))
                .child(left_media)
                .child(div().flex_none().w(px(1.)).my(px(4.)).bg(rgba(MEDIA_CARD_BORDER)))
                .child(right_stream),
        )
        .when_some(peek_bar(c.peek_frac, c.accent), |d, bar| d.child(bar))
}

fn bud_details_row(b: &BudsStatus) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(7.))
        .gap_y(px(2.))
        .children(bud_detail_items(b).into_iter().map(|item| text(item, 9.5, MUTED)))
}

fn battery_cell(level: u8, label: SharedString, critical: bool) -> Div {
    let level = level.min(100);
    let color = if critical { BAD } else { battery_color(level) };
    let cell = div().w(px(16.)).h(px(8.)).p(px(1.5)).rounded(px(2.5)).bg(rgba(0xFFFFFF14));
    div().flex().items_center().gap(px(5.)).child(text(label, 10., if critical { BAD } else { MUTED })).child(
        if level == 0 {
            cell
        } else {
            cell.child(div().h_full().w(px(13. * level as f32 / 100.)).rounded(px(1.)).bg(rgba(color)))
        },
    )
}

fn graph(samples: &[u32], peak: f64, gap: f32, accent: u32) -> impl IntoElement {
    let max = peak.max(1.);
    let last = samples.len().saturating_sub(1).max(1) as f32;
    let bars = samples
        .iter()
        .enumerate()
        .map(move |(i, &v)| {
            let height = if v == 0 { 2. } else { (v as f64 / max * 30.).max(3.) as f32 };
            let alpha = 0.28 + 0.72 * (i as f32 / last);
            div().flex_1().h(px(height)).rounded(px(1.5)).bg(rgba(accent).opacity(alpha))
        })
        .collect::<Vec<_>>();
    div().flex().items_end().gap(px(gap)).h_full().w_full().children(bars)
}

#[cfg(test)]
mod tests {
    use ipc::{BudBattery, BudsStatus, NoiseMode};

    use super::{anc_label, format_khz, graph_stats, has_buds_details_for, has_buds_strip_for, profile_label};

    #[test]
    fn the_codec_suffix_comes_off_the_header_name() {
        assert_eq!(profile_label("iSUPER SOUND PRO Ultra | LDAC", "ldac"), "iSUPER SOUND PRO Ultra");
        assert_eq!(profile_label("EarFun | LDAC", "LDAC"), "EarFun");
        assert_eq!(profile_label("WH | aptX HD", "aptx hd"), "WH");
        assert_eq!(profile_label("EarFun | LDAC", "aac"), "EarFun | LDAC");
        assert_eq!(profile_label("WH", "ldac"), "WH");
        assert_eq!(profile_label("EarFun | LDAC", ""), "EarFun | LDAC");
        assert_eq!(profile_label("", "ldac"), "");
    }

    #[test]
    fn sample_rates_format_without_trailing_zero() {
        assert_eq!(format_khz(48_000), "48 kHz");
        assert_eq!(format_khz(96_000), "96 kHz");
        assert_eq!(format_khz(44_100), "44.1 kHz");
        assert_eq!(format_khz(0), "");
    }

    #[test]
    fn the_graph_stats_skip_the_zero_padding() {
        assert_eq!(graph_stats(&[0, 0, 990, 328, 990]), Some((328, 769, 990)));
        assert_eq!(graph_stats(&[0, 0]), None);
        assert_eq!(graph_stats(&[]), None);
        assert_eq!(graph_stats(&[500]), Some((500, 500, 500)));
    }

    #[test]
    fn buds_strip_shows_only_for_key_earbud_states() {
        let with_bat = vec!["battery".to_owned()];
        let no_bat: Vec<String> = Vec::new();
        assert!(!has_buds_strip_for(None, &with_bat));
        let secondary_only = BudsStatus {
            firmware: Some("3.0.9".into()),
            eq_preset: Some(2),
            sleep_mode: Some(false),
            wear_detection: Some(true),
            read_only: true,
            ..Default::default()
        };
        assert!(!has_buds_strip_for(Some(&secondary_only), &with_bat));
        assert!(has_buds_details_for(&secondary_only));
        assert!(!has_buds_details_for(&BudsStatus::default()));
        let with_buds = BudsStatus {
            left: Some(BudBattery { percent: 85, charging: false }),
            right: Some(BudBattery { percent: 90, charging: false }),
            ..Default::default()
        };
        assert!(has_buds_strip_for(Some(&with_buds), &with_bat));
        assert!(!has_buds_strip_for(Some(&with_buds), &no_bat));
        let anc = BudsStatus { noise: Some(NoiseMode::Adaptive), ..Default::default() };
        assert!(has_buds_strip_for(Some(&anc), &no_bat));
        let game = BudsStatus { low_latency: Some(true), ..Default::default() };
        assert!(has_buds_strip_for(Some(&game), &no_bat));
        let game_off = BudsStatus { low_latency: Some(false), ..Default::default() };
        assert!(has_buds_strip_for(Some(&game_off), &no_bat));
        assert!(!anc_label(NoiseMode::NoiseCancellation).is_empty());
        assert!(!anc_label(NoiseMode::Adaptive).is_empty());
    }
}
