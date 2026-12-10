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

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Div, FontFeatures, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, SharedString, Styled as _, div, px, relative, rgba,
};
use ipc::StreamState;
use ui_model::i18n::t;

use crate::theme;
use crate::window as island_window;

const TEXT: u32 = 0xF3F7FBFF;
const MUTED: u32 = 0x94A1B5FF;
const ACCENT: u32 = 0x67E8F9FF;
const GOOD: u32 = 0x34D399FF;
const WARN: u32 = 0xFBBF24FF;
const BAD: u32 = 0xF87171FF;
const PILL: u32 = 0xFFFFFF12;

/// The island's page, folded or expanded
pub fn view(cx: &mut App) -> AnyElement {
    let (state, bitrate, codec, battery, profile, metrics, source_text, mic_muted) = {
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
                (
                    s.stream.state,
                    s.stream.info.as_ref().map(|i| i.bitrate_kbps).unwrap_or(0),
                    s.stream.info.as_ref().map(|i| i.codec.clone()).unwrap_or_default(),
                    s.stream.battery,
                    s.stream.profile.clone().or_else(|| s.active_profile.clone()).unwrap_or_default(),
                    s.settings.island_metrics.clone(),
                    source_text,
                    mic_muted,
                )
            }
            None => (StreamState::Idle, 0, String::new(), None, String::new(), Vec::new(), None, false),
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
    if !expanded {
        // The compact pill: a centered brand mark, one value and the state's
        // colour. It is not a tiny window with a card's layout in it.
        let value = if on("bitrate") { bitrate_text.clone() } else { state_text.clone() };
        // A four-digit figure (1200 kbps is a real lossy-rate ceiling) steps
        // down a notch so the fixed slot never wraps a digit below
        let value_size = if streaming && bitrate >= 1000 { 11.5 } else { 13. };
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
                .px(px(14.))
                .size_full()
                .child(div().flex_1().flex().justify_start().child(logo(13.)))
                // A fixed slot for the value: a live figure changes digits
                // ("990 kbps" -> "54 kbps") without the row breathing, and
                // longer texts (a state name) simply grow past it.
                .child(
                    div()
                        .min_w(px(64.))
                        .flex()
                        .justify_center()
                        .child(text(value, value_size, TEXT).font_weight(FontWeight::SEMIBOLD)),
                )
                // A sparkline of the live rate (the card's graph in small):
                // the last samples as tiny bars, when the graph is shown
                .when(streaming && on("graph"), |d| {
                    let samples = island_window::history(cx);
                    d.child(sparkline(&samples, island_window::peak_kbps(cx)))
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
        .child(logo(14.))
        .child(text("KikuLink", 11.5, TEXT).font_weight(FontWeight::SEMIBOLD))
        // The profile takes whatever room is left and shortens only when it
        // has to; a fixed cap cut common names far too early
        .when(has_profile, |d| d.child(text(profile, 10., MUTED).flex_1().min_w(px(0.)).truncate()))
        .when(!has_profile, |d| d.child(div().flex_1()))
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
                .child(text("kbps", 10., MUTED))
                .into_any_element()
        } else {
            text(fallback_text.clone(), 16., MUTED).into_any_element()
        })
        .when(on("codec") && !codec.is_empty(), |d| d.child(codec_badge(codec_text)));

    // The footer's line: where the audio comes from on the left; latency,
    // loss share and the battery (with its time left) on the right
    let latency = crate::state::latency_ms(cx);
    let loss = crate::state::loss_percent(cx);
    let battery_left = battery.and_then(|_| crate::state::battery_minutes_left(cx)).map(battery_left_text);
    let show_footer = source_text.is_some()
        || (on("battery") && battery.is_some())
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
                .when(on("battery") && battery.is_some(), |d| {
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
                    .child(div().flex_1().min_h(px(20.)).child(graph(&samples, island_window::peak_kbps(cx), 2.)))
                    .child(div().h(px(13.)).when(island_window::hovered(cx), |d| match graph_stats(&samples) {
                        Some((min, avg, max)) => {
                            d.child(text(format!("min {min} · avg {avg} · max {max}"), 9.5, MUTED))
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
                        .child(div().h_full().w(px(280. * frac)).rounded(px(1.5)).bg(rgba(ACCENT))),
                )
            }
        });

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
fn sparkline(samples: &[u32], peak: f64) -> Div {
    let shown = &samples[samples.len().saturating_sub(14)..];
    let max = peak.max(1.);
    let n = shown.len().max(1) as f32;
    let bars = shown
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let height = if v == 0 { 1.5 } else { (v as f64 / max * 9.).max(2.) as f32 };
            let alpha = 0.35 + 0.65 * (i as f32 / n);
            div().flex_1().h(px(height)).rounded(px(1.)).bg(rgba(ACCENT).opacity(alpha))
        })
        .collect::<Vec<_>>();
    div().flex().flex_none().items_end().gap(px(1.)).w(px(44.)).h(px(11.)).children(bars)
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
        "eq_toggle" => t("island.menu_eq_toggle"),
        "mic_toggle" => t(if mic_muted { "island.menu_unmute_mic" } else { "island.menu_mute_mic" }),
        "disconnect" => t("island.menu_disconnect"),
        "reconnect" => t("island.menu_reconnect"),
        "resync" => t("island.menu_resync"),
        "ll_toggle" => t("island.menu_low_latency"),
        "output_next" => t("island.menu_output_next"),
        "volume_mixer" => t("island.menu_volume_mixer"),
        "peek_toggle" => t("island.menu_peek_toggle"),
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

/// A battery chip: the percentage and a small cell that fills with it. Shown
/// only with a level: an unknown battery is no badge at all, not a placeholder
fn battery_cell(level: u8, label: SharedString) -> Div {
    let level = level.min(100);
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

/// The bit rates' bars, oldest to newest, scaled to the (slowly decaying)
/// peak. The newest ones are brightest, so the graph reads like a live
/// trace rather than a block of equal rectangles.
fn graph(samples: &[u32], peak: f64, gap: f32) -> impl IntoElement {
    let max = peak.max(1.);
    let last = samples.len().saturating_sub(1).max(1) as f32;
    let bars = samples
        .iter()
        .enumerate()
        .map(move |(i, &v)| {
            let height = if v == 0 { 2. } else { (v as f64 / max * 30.).max(3.) as f32 };
            let alpha = 0.28 + 0.72 * (i as f32 / last);
            div().flex_1().h(px(height)).rounded(px(1.5)).bg(rgba(ACCENT).opacity(alpha))
        })
        .collect::<Vec<_>>();
    div().flex().items_end().gap(px(gap)).h_full().w_full().children(bars)
}

#[cfg(test)]
mod tests {
    use super::{graph_stats, profile_label};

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
}
