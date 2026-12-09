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

use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Div, FontWeight, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, px, rgba,
};
use ipc::StreamState;
use ui_model::i18n::t;

use crate::island_window;
use crate::theme;

const TEXT: u32 = 0xF3F7FBFF;
const MUTED: u32 = 0x94A1B5FF;
const ACCENT: u32 = 0x67E8F9FF;
const GOOD: u32 = 0x34D399FF;
const WARN: u32 = 0xFBBF24FF;
const BAD: u32 = 0xF87171FF;
const PILL: u32 = 0xFFFFFF12;

/// The island's page, folded or expanded
pub fn view(cx: &mut App) -> AnyElement {
    let (state, bitrate, codec, battery, profile, metrics) = {
        let core = crate::app::core(cx);
        let core = core.read(cx);
        match core.snap() {
            Some(s) => (
                s.stream.state,
                s.stream.info.as_ref().map(|i| i.bitrate_kbps).unwrap_or(0),
                s.stream.info.as_ref().map(|i| i.codec.clone()).unwrap_or_default(),
                s.stream.battery,
                s.stream.profile.clone().or_else(|| s.active_profile.clone()).unwrap_or_default(),
                s.settings.island_metrics.clone(),
            ),
            None => (StreamState::Idle, 0, String::new(), None, String::new(), Vec::new()),
        }
    };
    let expanded = island_window::is_expanded(cx);
    let on = |key: &str| metrics.iter().any(|m| m == key);
    let state_text = state_text(state);
    let streaming = state == StreamState::Streaming && bitrate > 0;
    let bitrate_text: SharedString =
        if streaming { ui_model::t!("island.kbps", bitrate).into() } else { t("island.no_stream").into() };
    let battery_text: SharedString = battery.map(|b| format!("{b}%")).unwrap_or_else(|| "—".to_owned()).into();
    let codec_text: SharedString = if codec.is_empty() { "—".into() } else { codec.to_uppercase().into() };

    if !expanded {
        // The compact pill: a centered brand mark, one value and the state's
        // colour. It is not a tiny window with a card's layout in it.
        let value = if on("bitrate") { bitrate_text.clone() } else { state_text.clone() };
        return fade(
            "island-pill",
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px(px(14.))
                .size_full()
                .child(logo(13.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(text(value, 13., TEXT).font_weight(FontWeight::SEMIBOLD))
                        .when(on("battery"), |d| d.child(text(battery_text, 10., MUTED))),
                )
                .child(dot(state, 7.)),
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
        .items_center()
        .gap(px(7.))
        .child(logo(14.))
        .child(text("KikuLink", 11.5, TEXT).font_weight(FontWeight::SEMIBOLD))
        // The profile takes whatever room is left and shortens only when it
        // has to; a fixed cap cut common names far too early
        .when(has_profile, |d| d.child(text(profile, 10., MUTED).flex_1().min_w(px(0.)).truncate()))
        .when(!has_profile, |d| d.child(div().flex_1()))
        .child(dot(state, 6.))
        .child(text(state_text.clone(), 10., MUTED));

    let hero = div()
        .flex()
        .items_end()
        .justify_between()
        .w_full()
        .child(if streaming {
            div()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .child(text(bitrate.to_string(), 28., TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(text("kbps", 10., MUTED))
                .into_any_element()
        } else {
            text(t("island.no_stream"), 16., MUTED).into_any_element()
        })
        .when(on("codec"), |d| d.child(codec_badge(codec_text)));

    let footer = div()
        .flex()
        .items_center()
        .justify_end()
        .h(px(16.))
        .when(on("battery"), |d| d.child(battery_cell(battery, battery_text.clone())));

    // The values fill the card's middle, so the graph gets the room that is
    // left rather than the card leaving a hole when it is turned off
    let body = div()
        .flex()
        .flex_col()
        .flex_1()
        .justify_center()
        .gap(px(8.))
        .child(hero)
        .when(on("graph"), |d| d.child(div().flex_1().min_h(px(28.)).child(graph(&samples))));

    let card = div()
        .flex()
        .flex_col()
        .size_full()
        .px(px(16.))
        .py(px(13.))
        .gap(px(7.))
        .child(header)
        .child(body)
        .when(on("battery"), |d| d.child(footer));

    fade("island-card", card)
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
    div().text_size(px(size)).text_color(rgba(color)).font_family(theme::FONT).child(value.into())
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
fn logo(height: f32) -> impl IntoElement {
    let bar = |h: f32| div().w(px(height / 5.5)).h(px(h)).rounded_full().bg(rgba(ACCENT));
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

/// A battery chip: the percentage and a small cell that fills with it. With no
/// level the label alone says so: an empty track beside it only looks like a
/// broken badge.
fn battery_cell(level: Option<u8>, label: SharedString) -> Div {
    let Some(level) = level.map(|level| level.min(100)) else {
        return div().flex().items_center().gap(px(5.)).child(text(label, 10., MUTED));
    };
    let color = if level <= 20 {
        BAD
    } else if level <= 40 {
        WARN
    } else {
        GOOD
    };
    // A faint track instead of an outline: the fill is the level, the track
    // is where it has not reached yet
    let cell = div().w(px(16.)).h(px(8.)).p(px(1.5)).rounded(px(2.5)).bg(rgba(0xFFFFFF14));
    div().flex().items_center().gap(px(5.)).child(text(label, 10., MUTED)).child(if level == 0 {
        cell
    } else {
        cell.child(div().h_full().w(px(13. * level as f32 / 100.)).rounded(px(1.)).bg(rgba(color)))
    })
}

/// The bit rates' bars, oldest to newest, scaled to the highest. The newest
/// ones are brightest, so the graph reads like a live trace rather than a
/// block of equal rectangles.
fn graph(samples: &[u32]) -> impl IntoElement {
    let max = samples.iter().copied().max().unwrap_or(0).max(1);
    let last = samples.len().saturating_sub(1).max(1) as f32;
    let bars = samples
        .iter()
        .enumerate()
        .map(move |(i, &v)| {
            let height = if v == 0 { 2. } else { (v as f32 / max as f32 * 30.).max(3.) };
            let alpha = 0.28 + 0.72 * (i as f32 / last);
            div().flex_1().h(px(height)).rounded(px(1.5)).bg(rgba(ACCENT).opacity(alpha))
        })
        .collect::<Vec<_>>();
    div().flex().items_end().gap(px(2.)).h_full().w_full().children(bars)
}
