//! What the KikuLink Island shows: a slim pill with the stream's state and
//! bit rate; the pointer over it expands it into a card with the bit rate,
//! a graph of it, the codec and the battery. The values come from the
//! settings' list (`island_metrics`).
//!
//! The look is the Dynamic Island's: an ink-black capsule that the page draws
//! itself, a centered pill while folded, and a wider card while the pointer
//! rests on it. The window underneath morphs around the same middle point
//! (island_window.rs), so the pill grows into the card instead of jumping to
//! a new place.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Div, FontFeatures, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, SharedString, Styled as _, div, px, relative, rgba,
};
use ipc::{BudBattery, BudsStatus, NoiseMode, StreamState, StreamStatus};
use ui_model::i18n::t;

use crate::theme;
use crate::window as island_window;

const TEXT: u32 = 0xF3F7FBFF;
const MUTED: u32 = 0x94A1B5FF;
const GOOD: u32 = 0x34D399FF;
const WARN: u32 = 0xFBBF24FF;
const BAD: u32 = 0xF87171FF;
const PILL: u32 = 0xFFFFFF12;

fn accent_color(cx: &App) -> u32 {
    island_window::accent_color(cx)
}

fn accent_pill_color(cx: &App) -> u32 {
    (accent_color(cx) & 0xFFFFFF00) | 0x24
}

/// Whether the expanded card shows the Windows SMTC Now Playing bar.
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
/// preset, firmware, read source, raw ANC) as the shared model words them:
/// the snapshot carries them on `BudsStatus`, the model's list is keyed on
/// the whole stream status, so it is handed a status holding just these buds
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

/// The island's page, folded or expanded
pub fn view(cx: &mut App) -> AnyElement {
    let (state, bitrate, codec, battery, buds, profile, metrics, source_text, mic_muted, secondary_active) = {
        match crate::state::snapshot(cx) {
            Some(s) => {
                // Where the audio comes from: the captured app, else the
                // app an auto-profile rule matched
                let source_text = match s.stream.info.as_ref().and_then(|i| i.source.as_ref()) {
                    Some(src) if src.kind == "app" && !src.name.is_empty() => {
                        Some(ui_model::t!("island.from_app", src.name.clone()))
                    }
                    _ => {
                        s.active_app_rule.clone().filter(|r| !r.is_empty()).map(|r| ui_model::t!("island.from_app", r))
                    }
                };
                let active = s.stream.profile.clone().or_else(|| s.active_profile.clone());
                let mic_muted =
                    s.profiles.iter().find(|p| Some(&p.name) == active.as_ref()).map(|p| p.mic_muted).unwrap_or(false);
                let effective_battery = s.stream.buds.as_ref().and_then(ipc::buds_level).or(s.stream.battery);
                let secondary_active = s.secondary_streams.iter().filter(|st| st.state != "error").count();
                (
                    s.stream.state,
                    s.stream.info.as_ref().map(|i| i.bitrate_kbps).unwrap_or(0),
                    s.stream.info.as_ref().map(|i| i.codec.clone()).unwrap_or_default(),
                    effective_battery,
                    s.stream.buds.clone(),
                    s.stream.profile.clone().or_else(|| s.active_profile.clone()).unwrap_or_default(),
                    s.settings.island_metrics.clone(),
                    source_text,
                    mic_muted,
                    secondary_active,
                )
            }
            None => (StreamState::Idle, 0, String::new(), None, None, String::new(), Vec::new(), None, false, 0),
        }
    };
    // Profile names carry their codec as a suffix ("EarFun | LDAC"): the
    // card already shows the codec as its badge, so the header drops it
    let profile = profile_label(&profile, &codec);
    // The live media rate when link samples are arriving (the diagnostics
    // chart's actual bitrate, silence and stalls included), else the
    // encoder's configured bitrate from the snapshot
    let live = crate::state::live_bitrate_kbps(cx);
    let bitrate = live.unwrap_or(bitrate);
    let expanded = island_window::is_expanded(cx);
    let on = |key: &str| metrics.iter().any(|m| m == key);
    let state_text = state_text(state);
    let streaming = state == StreamState::Streaming && (live.is_some() || bitrate > 0);
    // What stands in for the number when there is none: no stream while idle,
    // the state itself otherwise (an error must not read as "No stream")
    let fallback_text: SharedString =
        if state == StreamState::Idle { t("island.no_stream").into() } else { state_text.clone() };
    let bitrate_text: SharedString =
        if streaming { ui_model::t!("island.kbps", bitrate).into() } else { fallback_text.clone() };
    let battery_text: SharedString = battery.map(|b| format!("{b}%")).unwrap_or_else(|| "—".to_owned()).into();
    let codec_text: SharedString = if codec.is_empty() { "—".into() } else { codec.to_uppercase().into() };
    let accent = accent_color(cx);
    let accent_pill = accent_pill_color(cx);
    let vol_flash = island_window::volume_flash(cx);
    let media_now = if on_media_enabled(cx) { crate::state::media_now_playing(cx) } else { None };
    if !expanded {
        // The compact pill: a centered brand mark, one value and the state's
        // colour. It is not a tiny window with a card's layout in it.
        let value: SharedString = if let Some(pct) = vol_flash {
            ui_model::t!("island.volume", pct).into()
        } else if on("bitrate") {
            bitrate_text.clone()
        } else {
            state_text.clone()
        };
        // A four-digit figure (1200 kbps is a real lossy-rate ceiling) steps
        // down a notch so the fixed slot never wraps a digit below
        let value_size = if vol_flash.is_some() || (streaming && bitrate >= 1000) { 11.5 } else { 13. };
        let value_color = if vol_flash.is_some() { accent } else { TEXT };
        return fade(
            "island-pill",
            // Equal flex sides: the value's slot is the exact middle of the
            // pill however wide the mark and the indicators are, and the
            // battery figure joining the right side cannot push it off
            // center the way a centered cluster did (the mark side is
            // wider than the dot side, so the value sat left of center).
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .px(px(14.))
                .size_full()
                .child(div().flex_1().flex().justify_start().child(logo(13., accent)))
                // A fixed slot for the value: a live figure changes digits
                // ("990 kbps" -> "54 kbps") without the row breathing, and
                // longer texts (a state name) simply grow past it.
                .child(
                    div()
                        .min_w(px(64.))
                        .flex()
                        .justify_center()
                        .child(text(value, value_size, value_color).font_weight(FontWeight::SEMIBOLD)),
                )
                // A sparkline of the live rate (the card's graph in small):
                // the last samples as tiny bars, when the graph is shown
                .when(streaming && on("graph") && vol_flash.is_none(), |d| {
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
                        .when(on("battery") && battery.is_some(), |d| d.child(text(battery_text, 10., MUTED)))
                        .child(dot(state, 7.))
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
        // The profile takes whatever room is left and shortens only when it
        // has to; a fixed cap cut common names far too early
        .when(has_profile, |d| d.child(text(profile, 10., MUTED).flex_1().min_w(px(0.)).truncate()))
        .when(!has_profile, |d| d.child(div().flex_1()))
        .when_some(vol_flash, |d, pct| {
            d.child(text(ui_model::t!("island.volume", pct), 9.5, accent).font_weight(FontWeight::SEMIBOLD))
        })
        .child(drop_dot(crate::state::drops_severity(cx)))
        .child(dot(state, 6.))
        .child(text(state_text.clone(), 10., MUTED))
        .into_any_element();

    // Right-click (or long-press) menu: the same card, its values traded
    // for the actions (a tap on the pill opens the window directly, see
    // window.rs). The quick stream actions live here so a running stream
    // can be steered without opening the window.
    if island_window::actions_open(cx) {
        // The chosen buttons (Settings.island_menu), in the chosen order:
        // up to twenty of the catalog, those that fit the stream state
        let mut items = div().flex().flex_col().gap(px(4.));
        for id in island_window::menu_actions(cx) {
            items = items.child(action_row(id, menu_label(id, mic_muted)));
        }
        let card = div().flex().flex_col().size_full().px(px(16.)).py(px(13.)).gap(px(7.)).child(header).child(items);
        return fade("island-card", card);
    }

    let show_codec_badge = on("codec") && !codec.is_empty();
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
        .when(show_codec_badge || secondary_active > 0, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .when(secondary_active > 0, |b| b.child(secondary_badge(secondary_active, accent, accent_pill)))
                    .when(show_codec_badge, |b| b.child(codec_badge(codec_text))),
            )
        });

    // Compact read-only earbuds strip: L/R/C battery on the left, ANC mode and
    // Game Mode (either state) on the right; under it, the earbuds' other
    // reported details (LDAC, wear, sleep, multipoint, EQ preset, firmware,
    // read source, raw ANC) in one wrapping muted line — every value the
    // earbuds report, as on Home, just smaller.
    let show_bud_batteries = on("battery") && buds.as_ref().is_some_and(|b| b.left.is_some() || b.right.is_some());
    let buds_row = buds
        .as_ref()
        .filter(|b| has_buds_strip_for(Some(b), &metrics))
        .map(|b| buds_strip(b, show_bud_batteries, accent, accent_pill));
    let buds_details_row = buds.as_ref().filter(|b| has_buds_details_for(b)).map(bud_details_row);
    let media_row = media_now.map(|m| media_strip(&m, accent, accent_pill));

    // The footer's line: where the audio comes from on the left; latency,
    // loss share and the battery (with its time left) on the right.
    // When per-bud L/R/C battery is already shown in buds_row, skip duplicating
    // the single percentage cell and show only the time-left estimate if known.
    let latency = crate::state::latency_ms(cx);
    let loss = crate::state::loss_percent(cx);
    let battery_left = battery.and_then(|_| crate::state::battery_minutes_left(cx)).map(battery_left_text);
    let show_footer_battery = on("battery") && battery.is_some() && !show_bud_batteries;
    let show_footer_left_only = on("battery") && show_bud_batteries && battery_left.is_some();
    let show_footer = source_text.is_some()
        || show_footer_battery
        || show_footer_left_only
        || (on("latency") && latency.is_some())
        || (on("loss") && loss.is_some());
    let footer = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .h(px(16.))
        .child(match &source_text {
            Some(s) => text(s.clone(), 10., MUTED).truncate().into_any_element(),
            None => div().into_any_element(),
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .when(on("latency") && latency.is_some(), |d| {
                    d.child(text(format!("{:.0} ms", latency.unwrap()), 10., MUTED))
                })
                .when(on("loss") && loss.is_some(), |d| {
                    let v = loss.unwrap();
                    d.child(text(format!("{v:.1}%"), 10., if v >= 1. { WARN } else { MUTED }))
                })
                .when(show_footer_left_only, |d| d.child(text(battery_left.clone().unwrap_or_default(), 10., MUTED)))
                .when(show_footer_battery, |d| {
                    let label: SharedString = match &battery_left {
                        Some(left) => format!("{} · {}", battery_text, left).into(),
                        None => battery_text.clone(),
                    };
                    d.child(battery_cell(battery.unwrap_or(0), label))
                }),
        );

    // The values fill the card's middle, so the graph gets the room that is
    // left rather than the card leaving a hole when it is turned off. Under
    // the graph, the pointer resting on the card reads its min/avg/max
    // (the line's height is reserved either way, so nothing shifts)
    // min_h(0) on the body and its graph block: the graph is the filler
    // that shrinks when taller font lines (a Thai fallback, say) claim
    // their share, instead of the whole column overrunning the card and
    // pushing the footer — the battery chip — past its bottom edge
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
        // A live activity's last moments, counting down: the bar empties
        // as the card folds itself back (312 - 2*16 of card padding)
        .when_some(island_window::peek_remaining(cx), |d, frac| {
            if frac < 0.02 {
                d
            } else {
                d.child(
                    div()
                        .w_full()
                        .h(px(3.))
                        .rounded(px(1.5))
                        .bg(rgba(0xFFFFFF14))
                        .child(div().h_full().w(px(280. * frac)).rounded(px(1.5)).bg(rgba(accent))),
                )
            }
        });

    fade("island-card", card)
}

fn on_media_enabled(cx: &App) -> bool {
    crate::state::snapshot(cx).is_some_and(|s| s.settings.island_media)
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

/// A profile name for the header: a trailing " | <codec>" naming the very
/// codec the stream is running is cut (the badge already says it, and the
/// name gets the room back); any other name shows as saved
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
    // Tabular figures everywhere: a digit keeps its width when the figure
    // changes (990 -> 54 kbps), so the centered value never breathes or
    // crawls sideways as the live rate moves (the reference island's
    // font-feature-settings "tnum")
    div()
        .text_size(px(size))
        // The island's rows are fixed-height slots, so their line height
        // is capped: GPUI's default is the golden ratio (1.618x), which
        // alone made the 28 px hero 45 px tall and pushed the footer —
        // the battery chip — past the card's bottom edge. 1.4x keeps
        // Thai glyphs whole at a height the card budget can hold.
        .line_height(relative(1.4))
        .text_color(rgba(color))
        .font_family(theme::FONT)
        .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
        .child(value.into())
}

/// The drop dot: a small point while audio packets are being dropped
/// (state::drops_severity), amber for a light loss and red for a heavy
/// burst, in a slot that is always there so its appearing never shifts
/// the row — empty and invisible when nothing was lost
fn drop_dot(severity: crate::state::DropSeverity) -> Div {
    use crate::state::DropSeverity;
    div().w(px(10.)).h(px(10.)).flex().items_center().justify_center().when(severity != DropSeverity::None, |d| {
        let color = if severity == DropSeverity::Heavy { BAD } else { WARN };
        d.child(div().w(px(5.)).h(px(5.)).rounded_full().bg(rgba(color)))
    })
}

/// The pill's sparkline: the last samples as tiny bars under the same
/// decaying peak the card's graph uses, newest brightest at the right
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

/// The graph's min/avg/max over its real samples (the zero padding at its
/// start is no measurement): None until something was measured
fn graph_stats(samples: &[u32]) -> Option<(u32, u32, u32)> {
    let mut iter = samples.iter().copied().filter(|v| *v > 0);
    let first = iter.next()?;
    let (min, max, sum, count) = iter.fold((first, first, u64::from(first), 1u64), |(min, max, sum, count), v| {
        (min.min(v), max.max(v), sum + u64::from(v), count + 1)
    });
    Some((min, (sum / count) as u32, max))
}

/// A battery time-left in words ("≈3 h 20 m left"), from its minutes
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

/// A menu button's words (window.rs has the ids and what they do): the
/// microphone toggle reads by its current state, the rest are fixed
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

/// One row of the right-click menu: a tap runs its action (window.rs);
/// the press never starts a drag, the window code leaves clicks to the
/// rows while the menu is showing
fn action_row(id: &'static str, label: String) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("island-action-{id}")))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(8.))
        .hover(|d| d.bg(rgba(PILL)))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| island_window::run_action(id, cx))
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

/// The three bars of KikuLink's mark, sized to the row they sit in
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

/// Compact localized ANC label for the island's earbuds strip
fn anc_label(mode: NoiseMode) -> String {
    match mode {
        NoiseMode::Off => t("island.anc_off"),
        NoiseMode::NoiseCancellation => t("island.anc_on"),
        NoiseMode::Transparency => t("island.anc_transparency"),
        NoiseMode::Adaptive => t("island.anc_adaptive"),
    }
}

/// One compact bud battery item (`L 85%`, with a tiny green charging dot when charging)
fn bud_item(side: &'static str, b: BudBattery) -> Div {
    let level = b.percent.min(100);
    let pct_color = if level <= 40 { battery_color(level) } else { TEXT };
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .child(text(side, 9.5, MUTED).font_weight(FontWeight::MEDIUM))
        .child(text(format!("{level}%"), 9.5, pct_color).font_weight(FontWeight::MEDIUM))
        .when(b.charging, |d| d.child(div().w(px(4.)).h(px(4.)).rounded_full().bg(rgba(GOOD))))
}

/// Compact read-only pill for ANC mode or active Game Mode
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

/// The expanded card's slim earbuds strip (18 px): L/R/C battery on the left,
/// ANC mode and active Game Mode on the right (strictly read-only for iSUPER)
fn buds_strip(b: &BudsStatus, show_battery: bool, accent: u32, accent_pill: u32) -> Div {
    let mut left_group = div().flex().items_center().gap(px(7.));
    if show_battery {
        if let Some(left) = b.left {
            left_group = left_group.child(bud_item("L", left));
        }
        if let Some(right) = b.right {
            left_group = left_group.child(bud_item("R", right));
        }
        if let Some(case) = b.case {
            left_group = left_group.child(bud_item("C", case));
        }
    }
    let mut right_group = div().flex().items_center().gap(px(5.));
    if let Some(mode) = b.noise {
        let chip = if !b.read_only && b.noise_modes.len() >= 2 {
            status_chip(anc_label(mode), false, accent, accent_pill)
                .id("island-chip-anc")
                .cursor_pointer()
                .hover(move |d| d.bg(rgba(accent_pill)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                    crate::state::cycle_noise_control(cx);
                })
                .into_any_element()
        } else {
            status_chip(anc_label(mode), false, accent, accent_pill).into_any_element()
        };
        right_group = right_group.child(chip);
    }
    // Game Mode in either state: off is a value too, not an absence
    if let Some(on) = b.low_latency {
        let label = format!("{} {}", t("island.game_mode"), t(if on { "ui.home.bud_on" } else { "ui.home.bud_off" }));
        let chip = if !b.read_only {
            status_chip(label, on, accent, accent_pill)
                .id("island-chip-game")
                .cursor_pointer()
                .hover(move |d| d.bg(rgba(accent_pill)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                    crate::state::toggle_low_latency(cx);
                })
                .into_any_element()
        } else {
            status_chip(label, on, accent, accent_pill).into_any_element()
        };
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

fn media_btn(
    id: &'static str,
    svg: &'static [u8],
    enabled: bool,
    highlight: bool,
    accent: u32,
    accent_pill: u32,
    on_press: fn(&mut App),
) -> AnyElement {
    let (bg, fg) = if highlight { (accent_pill, accent) } else { (0xFFFFFF14, TEXT) };
    let glyph = Icon::default().data(svg).w(px(10.5)).h(px(10.5)).text_color(rgba(if enabled { fg } else { MUTED }));
    let base = div()
        .id(id)
        .flex_none()
        .w(px(22.))
        .h(px(22.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(bg))
        .when(!enabled, |d| d.opacity(0.4))
        .child(glyph);
    if enabled {
        base.cursor_pointer()
            .hover(move |d| d.bg(rgba(if highlight { accent_pill } else { 0xFFFFFF26 })))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                on_press(cx);
            })
            .into_any_element()
    } else {
        base.into_any_element()
    }
}

/// Compact Windows SMTC Now Playing row (28 px) with crisp SVG Previous / Play-Pause / Next controls.
fn media_strip(m: &win_sys::media_session::MediaNowPlaying, accent: u32, accent_pill: u32) -> Div {
    let summary = m.summary();
    let play_svg = if m.playing { SVG_MEDIA_PAUSE } else { SVG_MEDIA_PLAY };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(10.))
        .bg(rgba(0xFFFFFF0D))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_1()
                .min_w(px(0.))
                .child(div().flex_none().w(px(5.)).h(px(5.)).rounded_full().bg(rgba(if m.playing {
                    accent
                } else {
                    MUTED
                })))
                .child(text(summary, 9.5, TEXT).flex_1().min_w(px(0.)).truncate()),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .child(media_btn(
                    "island-media-prev",
                    SVG_MEDIA_PREV,
                    m.can_previous,
                    false,
                    accent,
                    accent_pill,
                    crate::state::media_previous,
                ))
                .child(media_btn(
                    "island-media-toggle",
                    play_svg,
                    m.can_play_pause,
                    m.playing,
                    accent,
                    accent_pill,
                    crate::state::media_toggle_play_pause,
                ))
                .child(media_btn(
                    "island-media-next",
                    SVG_MEDIA_NEXT,
                    m.can_next,
                    false,
                    accent,
                    accent_pill,
                    crate::state::media_next,
                )),
        )
}

/// The earbuds' read-only details as one wrapping muted line under the
/// strip; the window budgets extra height for it while it shows
/// (`has_buds_details`), as it does for the strip itself
fn bud_details_row(b: &BudsStatus) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(7.))
        .gap_y(px(2.))
        .children(bud_detail_items(b).into_iter().map(|item| text(item, 9.5, MUTED)))
}

/// A battery chip: the percentage and a small cell that fills with it. Shown
/// only with a level: an unknown battery is no badge at all, not a placeholder
fn battery_cell(level: u8, label: SharedString) -> Div {
    let level = level.min(100);
    let color = battery_color(level);
    // A faint track instead of an outline: the fill is the level, the track
    // is where it has not reached yet
    let cell = div().w(px(16.)).h(px(8.)).p(px(1.5)).rounded(px(2.5)).bg(rgba(0xFFFFFF14));
    div().flex().items_center().gap(px(5.)).child(text(label, 10., MUTED)).child(if level == 0 {
        cell
    } else {
        cell.child(div().h_full().w(px(13. * level as f32 / 100.)).rounded(px(1.)).bg(rgba(color)))
    })
}

/// The bit rates' bars, oldest to newest, scaled to the (slowly decaying)
/// peak. The newest ones are brightest, so the graph reads like a live
/// trace rather than a block of equal rectangles.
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

    use super::{anc_label, graph_stats, has_buds_details_for, has_buds_strip_for, profile_label};

    #[test]
    fn the_codec_suffix_comes_off_the_header_name() {
        assert_eq!(profile_label("iSUPER SOUND PRO Ultra | LDAC", "ldac"), "iSUPER SOUND PRO Ultra");
        assert_eq!(profile_label("EarFun | LDAC", "LDAC"), "EarFun");
        assert_eq!(profile_label("WH | aptX HD", "aptx hd"), "WH");
        // Not the running codec, no separator, no codec known: untouched
        assert_eq!(profile_label("EarFun | LDAC", "aac"), "EarFun | LDAC");
        assert_eq!(profile_label("WH", "ldac"), "WH");
        assert_eq!(profile_label("EarFun | LDAC", ""), "EarFun | LDAC");
        assert_eq!(profile_label("", "ldac"), "");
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
        // Secondary-only fields (FW, EQ, Sleep, Wear) make no strip, but they
        // do make the details row under it: every reported value shows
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
        // Per-bud battery shows when battery metric is on
        let with_buds = BudsStatus {
            left: Some(BudBattery { percent: 85, charging: false }),
            right: Some(BudBattery { percent: 90, charging: false }),
            ..Default::default()
        };
        assert!(has_buds_strip_for(Some(&with_buds), &with_bat));
        assert!(!has_buds_strip_for(Some(&with_buds), &no_bat));
        // ANC or Game Mode in either state always shows even if battery metric is hidden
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
