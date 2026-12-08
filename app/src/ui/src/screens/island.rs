//! What the KikuLink Island shows: a slim pill with the stream's state and
//! bit rate; the pointer over it expands it into a card with the bit rate,
//! a graph of it, the codec and the battery. The values come from the
//! settings' list (`island_metrics`).

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, IntoElement, ParentElement as _, SharedString, Styled as _, div, px, rgba};
use ipc::StreamState;
use ui_model::i18n::t;

use crate::island_window;
use crate::theme;

const TEXT: u32 = 0xF2F6FCFF;
const MUTED: u32 = 0x9AA7B8FF;
const ACCENT: u32 = 0x67E8F9FF;
const GOOD: u32 = 0x34D399FF;
const WARN: u32 = 0xFBBF24FF;
const BAD: u32 = 0xF87171FF;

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
    let state_text = state_text(state);
    let bitrate_text: SharedString = if state == StreamState::Streaming && bitrate > 0 {
        ui_model::t!("island.kbps", bitrate).into()
    } else {
        t("island.no_stream").into()
    };
    let battery_text = battery.map(|b| format!("{b}%")).unwrap_or_else(|| "—".into());
    let codec_text = if codec.is_empty() { "—".to_string() } else { codec };
    let profile_text = if profile.is_empty() { "KikuLink".to_string() } else { profile };
    let on = |key: &str| metrics.iter().any(|m| m == key);

    if !expanded {
        return div()
            .flex()
            .items_center()
            .gap(px(9.))
            .px(px(11.))
            .size_full()
            .child(logo())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .gap(px(1.))
                    .child(text(state_text, 10., rgba(MUTED)))
                    .child(text(bitrate_text, 12., rgba(TEXT))),
            )
            .when(on("battery"), |d| d.child(text(battery_text.clone(), 10., rgba(MUTED))))
            .child(dot(state))
            .into_any_element();
    }

    let samples = {
        let mut samples = island_window::history(cx);
        if samples.len() < 18 {
            let mut zeros = vec![0; 18 - samples.len()];
            zeros.extend(samples);
            samples = zeros;
        }
        samples
    };
    let top = div()
        .flex()
        .items_center()
        .gap(px(7.))
        .child(logo())
        .child(text("KikuLink", 12., rgba(TEXT)))
        .child(text(profile_text, 10., rgba(MUTED)))
        .child(div().flex_1())
        .child(dot(state))
        .child(text(state_text, 10., rgba(MUTED)));
    let main = div()
        .flex()
        .items_end()
        .justify_between()
        .w_full()
        .child(text(bitrate_text, 24., rgba(TEXT)))
        .when(on("codec"), |d| d.child(text(codec_text, 11., rgba(MUTED))));
    let footer =
        div().flex().items_center().gap(px(10.)).when(on("battery"), |d| d.child(text(battery_text, 10., rgba(MUTED))));
    div()
        .flex()
        .flex_col()
        .size_full()
        .px(px(13.))
        .py(px(10.))
        .gap(px(6.))
        .child(top)
        .child(main)
        .when(on("graph"), |d| d.child(graph(&samples)))
        .child(footer)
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

fn text(value: impl Into<SharedString>, size: f32, color: gpui_kit::Rgba) -> gpui_kit::Div {
    div().text_size(px(size)).text_color(color).font_family(theme::FONT).child(value.into())
}

fn dot(state: StreamState) -> gpui_kit::Div {
    let color = match state {
        StreamState::Streaming => GOOD,
        StreamState::Connecting | StreamState::Reconnecting => WARN,
        StreamState::Error => BAD,
        StreamState::Idle => MUTED,
    };
    div().w(px(7.)).h(px(7.)).rounded_full().bg(rgba(color))
}

fn logo() -> impl IntoElement {
    div()
        .flex()
        .items_end()
        .gap(px(2.))
        .h(px(14.))
        .child(div().w(px(3.)).h(px(7.)).rounded_full().bg(rgba(ACCENT)))
        .child(div().w(px(3.)).h(px(14.)).rounded_full().bg(rgba(ACCENT)))
        .child(div().w(px(3.)).h(px(10.)).rounded_full().bg(rgba(ACCENT)))
}

/// The bit rates' bars, oldest to newest, scaled to the highest
fn graph(samples: &[u32]) -> impl IntoElement {
    let max = samples.iter().copied().max().unwrap_or(0).max(1);
    let bars = samples
        .iter()
        .map(move |&v| {
            let height = if v == 0 { 2. } else { (v as f32 / max as f32 * 28.).max(3.) };
            div().flex_1().h(px(height)).rounded(px(1.)).bg(rgba(0x67E8F9CC))
        })
        .collect::<Vec<_>>();
    div().flex().items_end().gap(px(2.)).h(px(28.)).w_full().children(bars)
}
