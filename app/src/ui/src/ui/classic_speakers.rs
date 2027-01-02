//! Classic surround's four speakers as they play: each one's name in its
//! state's colour (green playing, yellow on its way, red lost), the state
//! and codec in its tooltip, and Reconnect. On the Auracast tab and in the
//! tray (narrow), as the broadcast's receivers.

use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use ipc::{ClassicSpeaker, ClassicStatus, Method, Snapshot, StreamInfo};
use ui_model::i18n::t;

use crate::app;

/// The tray's lines in 4.0: each pair's codec and what it runs with, one
/// line each the window's width, then each pair's link quality
pub fn pair_lines(front: Option<&StreamInfo>, st: &ClassicStatus, cx: &App) -> gpui_kit::AnyElement {
    let p = *cx.palette();
    let label =
        |key: &str| div().flex_none().w(px(LINE_LABEL)).text_size(theme::FS_SMALL).text_color(p.text_2).child(t(key));
    // The rear's stereo device on this adapter: its codec as its output's
    let here = st.config.rear_here();
    let rear_alt = st.speakers.get(2).and_then(|s| s.codec.clone()).filter(|_| here);
    let line = |key: &str, info: Option<&StreamInfo>, alt: Option<String>| {
        let mut words: Vec<String> = Vec::new();
        if let Some(i) = info {
            words.push(format!("{} kbps", i.bitrate_kbps));
            words.push(ui_model::codecdetails::khz(i.sample_rate));
            if i.bits > 0 {
                words.push(t(&format!("bitdepth.{}", i.bits)));
            }
        }
        div().flex().items_center().gap(theme::S2).min_w_0().child(label(key)).child(
            div()
                .flex()
                .items_center()
                .gap_x(theme::S2)
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .h(px(24.))
                .px(theme::S2)
                .border_1()
                .border_color(p.border_strong)
                .rounded(theme::RADIUS)
                .bg(p.surface_2)
                .text_size(theme::FS_SMALL)
                .text_color(p.text_2)
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(info.map(ui_model::view::stream::codec_name).or(alt).unwrap_or_else(|| "—".into())),
                )
                .children(words.into_iter().map(|w| div().flex_none().child(w))),
        )
    };
    let front_q = crate::ui::stream::quality_now(cx);
    let rear_q = ui_model::view::stream::link_quality(&st.rear_link);
    let quality = div().flex().items_center().gap(theme::S2).child(label("ui.dev.classic_link")).child(
        div().flex_1().flex().items_center().gap(theme::S4).children([
            div()
                .flex()
                .items_center()
                .gap(theme::S1)
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t("ui.dev.classic_front")))
                .child(crate::ui::stream::quality_bars("fly-classic-q-front", front_q, cx)),
            div()
                .flex()
                .items_center()
                .gap(theme::S1)
                // On this adapter: the front's link is the rear's radio too
                .when(!here, |d| {
                    d.child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t("ui.dev.classic_rear")))
                        .child(crate::ui::stream::quality_bars("fly-classic-q-rear", rear_q, cx))
                }),
        ]),
    );
    div()
        .flex()
        .flex_col()
        .gap(theme::S1)
        .w_full()
        .min_w_0()
        .child(line("ui.dev.classic_front", front, None))
        .child(line("ui.dev.classic_rear", st.rear_info.as_ref(), rear_alt))
        .child(quality)
        .into_any_element()
}

/// The labels' width before the tray's codec lines
const LINE_LABEL: f32 = 40.;

/// Each speaker's channel in full (its button on the tab, its spoken name)
pub const FULL: [&str; 4] = ["ui.dev.classic_fl", "ui.dev.classic_fr", "ui.dev.classic_rl", "ui.dev.classic_rr"];

/// Speaker `i` says its channel: spoken by a voice of the app's
/// language, played once in place of its audio
pub fn say(i: usize, cx: &mut App) {
    use base64::Engine as _;
    let lang = ui_model::i18n::lang().to_string();
    let text = t(FULL[i]);
    let spoken = cx.background_spawn(async move { crate::speech::speak(&text, &lang) });
    cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| match spoken.await {
        Ok(s) => {
            let bytes: Vec<u8> = s.samples.iter().flat_map(|v| v.to_le_bytes()).collect();
            let pcm = base64::engine::general_purpose::STANDARD.encode(bytes);
            let m = Method::ClassicSay { speaker: i as u8, rate: s.rate, pcm };
            cx.update(|cx| app::run(app::request::<serde_json::Value>(m, cx), cx).detach());
        }
        Err(e) => {
            tracing::warn!("classic surround: the channel was not spoken: {e}");
            cx.update(|cx| app::notify(t("ui.dev.auracast_rx_say_failed"), crate::app::NoticeKind::Error, cx));
        }
    })
    .detach();
}

/// Speaker `i`'s channel as a button that says it: its full name (`full`,
/// the tab's, all as wide) or its short one in a square (the tray's). The
/// name alone, as wide, on a system without a voice
pub fn say_button(id: &str, i: usize, full: bool, on: bool, cx: &App) -> gpui_kit::AnyElement {
    let label = if full { t(FULL[i]) } else { SPEAKERS[i].to_string() };
    if !crate::host::offers(cx).voice {
        return div().w(px(if full { SAY_W } else { SAY_SQUARE })).child(label).into_any_element();
    }
    let b = ui::button(SharedString::from(format!("{id}-say-{i}")), label, ButtonKind::Default)
        .disabled(!on)
        .when(!full, |b| b.compact())
        .on_click(move |_, _, cx| say(i, cx));
    let b = if full { b.w(px(SAY_W)) } else { b.small().w(px(SAY_SQUARE)).h(px(SAY_SQUARE)) };
    // Its tooltip wraps (the tray is narrow)
    div()
        .id(SharedString::from(format!("{id}-say-tip-{i}")))
        .tooltip(crate::ui::stream::tip_narrow(format!("{}: {}", t(FULL[i]), t("ui.dev.auracast_rx_say_hint"))))
        .child(b)
        .into_any_element()
}

/// The tab's channel buttons' width, the tray's squares'
pub const SAY_W: f32 = 130.;
const SAY_SQUARE: f32 = 30.;

use crate::theme::{self, ActivePalette as _};
use crate::ui::receivers::square;
use crate::ui::{self, ButtonKind, IconName};

pub const SPEAKERS: [&str; 4] = ["FL", "FR", "RL", "RR"];

/// The speakers' names as the core that plays them knows them: this one's
/// (the fronts, a rear on this adapter), else the rear's core's (none: the
/// address)
pub fn names(st: &ClassicStatus, snap: Option<&Snapshot>) -> [String; 4] {
    let here = |a: &str| {
        snap.and_then(|s| s.devices.iter().find(|d| d.address.eq_ignore_ascii_case(a)))
            .map(|d| d.name.clone())
            .filter(|n| !n.trim().is_empty())
    };
    let there = |a: &str| {
        st.rear_devices
            .iter()
            .chain(st.rear_found.iter())
            .find(|d| d.address.eq_ignore_ascii_case(a))
            .map(|d| d.name.clone())
            .filter(|n| !n.trim().is_empty())
    };
    let front = |i: usize| {
        let a = st.config.front.get(i).cloned().unwrap_or_default();
        here(&a).unwrap_or(a)
    };
    let rear = |i: usize| {
        let a = st.config.rear.get(i).cloned().unwrap_or_default();
        // The name saved on the main adapter, else the rear's core's (saved or
        // found there), else one a scan found here (the picker names it the
        // same way), else the address
        let saved = snap
            .and_then(|s| s.devices.iter().find(|d| d.saved && !d.le_audio && d.address.eq_ignore_ascii_case(&a)))
            .map(|d| d.name.clone())
            .filter(|n| !n.trim().is_empty());
        let name = if st.config.rear_here() { here(&a) } else { saved.or_else(|| there(&a)).or_else(|| here(&a)) };
        name.unwrap_or(a)
    };
    [front(0), front(1), rear(0), rear(1)]
}

/// A picker's speakers from (address, name) pairs, by name: one entry per
/// address, with the first name known for it (none: the address)
pub fn choices<'a>(devices: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (address, name) in devices {
        let name = name.trim();
        match out.iter_mut().find(|(a, _)| a.eq_ignore_ascii_case(address)) {
            Some((_, n)) if n.is_empty() => *n = name.to_string(),
            Some(_) => {}
            None => out.push((address.to_string(), name.to_string())),
        }
    }
    for (address, name) in &mut out {
        if name.is_empty() {
            name.clone_from(address);
        }
    }
    out.sort_by_key(|(_, n)| n.to_lowercase());
    out
}

fn state_text(state: &str) -> String {
    t(match state {
        "playing" => "ui.dev.classic_sp_playing",
        "connecting" => "ui.dev.classic_sp_connecting",
        "waiting" => "ui.dev.classic_sp_waiting",
        "missing" => "ui.dev.classic_sp_missing",
        _ => "ui.dev.classic_sp_off",
    })
}

/// A codec as short as the tray has room for ("aptX, 48 kHz": "aptX")
fn short_codec(c: &str) -> &str {
    c.split(',').next().unwrap_or(c).trim()
}

/// One speaker's state as on the receivers' rows: its name in its state's
/// colour (the state, codec and battery in the tooltip), the codec and the
/// battery beside it, and Reconnect. `name` None: the state's words in the
/// name's place (the tab, whose picker shows the name).
pub fn state_parts(
    id: &'static str,
    i: usize,
    sp: &ClassicSpeaker,
    name: Option<&str>,
    narrow: bool,
    cx: &App,
) -> (gpui_kit::AnyElement, gpui_kit::AnyElement) {
    let p = *cx.palette();
    let color = match sp.state.as_str() {
        "playing" => p.good_text,
        "connecting" | "waiting" => p.warn_text,
        "missing" => p.bad_text,
        _ => p.text_2,
    };
    let playing = sp.state == "playing";
    let mut tip = format!("{}: {}", SPEAKERS[i], state_text(&sp.state));
    if let Some(c) = sp.codec.as_ref().filter(|_| playing) {
        tip = format!("{tip}, {c}");
    }
    let busy = sp.state == "connecting";
    let again = move |_: &_, _: &mut Window, cx: &mut App| {
        let m = Method::ClassicReconnect { speaker: i as u8 };
        app::run(app::request::<serde_json::Value>(m, cx), cx).detach();
    };
    let button = if narrow {
        square(format!("{id}-again-{i}"), IconName::ArrowSync, false, true)
            .disabled(busy)
            .accessibility_label(t("ui.dev.auracast_rx_again"))
            .tooltip(t("ui.dev.classic_again_hint"))
            .on_click(again)
            .into_any_element()
    } else {
        ui::button(SharedString::from(format!("{id}-again-{i}")), t("ui.dev.auracast_rx_again"), ButtonKind::Default)
            .disabled(busy)
            .tooltip(t("ui.dev.classic_again_hint"))
            .on_click(again)
            .into_any_element()
    };
    let codec = sp.codec.as_deref().filter(|_| playing).map(|c| if narrow { short_codec(c) } else { c }.to_string());
    let text = name.map_or_else(|| state_text(&sp.state), str::to_string);
    let status = div()
        .flex()
        .items_center()
        .gap(theme::S3)
        .flex_1()
        .min_w_0()
        .child(
            div()
                .id(SharedString::from(format!("{id}-name-{i}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(text)
                .tooltip(ui::stream::tip_narrow(tip)),
        )
        .when_some(codec, |d, c| d.child(div().flex_none().text_size(theme::FS_SMALL).text_color(p.text_2).child(c)))
        .when_some(sp.battery, |d, b| {
            d.child(div().flex_none().text_size(theme::FS_SMALL).child(ui::stream::battery_level(
                SharedString::from(format!("{id}-battery-{i}")),
                Some(b),
                true,
                cx,
            )))
        });
    (status.into_any_element(), button)
}

/// AVRCP 0..127 as percent and back
pub(crate) fn pct(v: u8) -> u8 {
    ((u32::from(v) * 100 + 63) / 127) as u8
}

pub(crate) fn avrcp(pct: u8) -> u8 {
    ((u32::from(pct.min(100)) * 127 + 50) / 100) as u8
}

/// How long a volume set here is shown over the one read back
pub(crate) const HELD: std::time::Duration = std::time::Duration::from_millis(1500);
/// Requests while dragging at most this often
pub(crate) const EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// The tray's speakers: each one's row (as [`list`]) and its own volume,
/// 0..100 %. The main speaker's label stands out: its volume moves the
/// others'.
pub struct ClassicTray {
    st: Option<ClassicStatus>,
    names: [String; 4],
    sliders: Vec<gpui_kit::Entity<SliderState>>,
    /// Per speaker: the percent set here, when
    held: [Option<(u8, std::time::Instant)>; 4],
    sent: [Option<std::time::Instant>; 4],
    _subs: Vec<gpui_kit::Subscription>,
}

impl ClassicTray {
    pub fn new(cx: &mut gpui_kit::Context<Self>) -> ClassicTray {
        let sliders: Vec<_> =
            (0..4).map(|_| cx.new(|_| SliderState::new().min(0.0).max(100.0).step(1.0).default_value(0.0))).collect();
        let subs = sliders
            .iter()
            .enumerate()
            .map(|(i, s)| {
                cx.subscribe(s, move |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
                    SliderEvent::Change(v) => this.set(i, v.end().round() as u8, false, cx),
                    SliderEvent::Release(v) => this.set(i, v.end().round() as u8, true, cx),
                })
            })
            .collect();
        ClassicTray { st: None, names: Default::default(), sliders, held: [None; 4], sent: [None; 4], _subs: subs }
    }

    /// classic.status read, and the speakers' names
    pub fn set_status(&mut self, st: Option<ClassicStatus>, names: [String; 4], cx: &mut gpui_kit::Context<Self>) {
        if self.st != st || self.names != names {
            self.st = st;
            self.names = names;
            cx.notify();
        }
    }

    fn set(&mut self, i: usize, pct: u8, last: bool, cx: &mut gpui_kit::Context<Self>) {
        if self.shown(i) == Some(pct) && !last {
            return;
        }
        let linked =
            self.st.as_ref().is_some_and(|s| if i < 2 { !s.config.unlink_front } else { !s.config.unlink_rear });
        let now = std::time::Instant::now();
        let shown = [0, 1, 2, 3].map(|k| self.shown(k));
        let set = crate::ui::classic_levels::moved(shown, i, pct, linked);
        for (k, v) in &set {
            self.held[*k] = Some((*v, now));
        }
        cx.notify();
        if !last && self.sent[i].is_some_and(|t| now.duration_since(t) < EVERY) {
            return;
        }
        self.sent[i] = Some(now);
        for (k, v) in set {
            let m = Method::ClassicVolume { speaker: Some(k as u8), volume: avrcp(v) };
            drop(app::request::<serde_json::Value>(m, cx));
        }
    }

    /// The percent shown: the one set here a moment ago, else the speaker's
    fn shown(&self, i: usize) -> Option<u8> {
        if let Some((v, at)) = self.held[i]
            && at.elapsed() < HELD
        {
            return Some(v);
        }
        self.st.as_ref()?.speakers.get(i)?.volume.map(pct)
    }
}

impl gpui_kit::Render for ClassicTray {
    fn render(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        let Some(st) = self.st.clone().filter(|s| s.on && s.speakers.len() >= 4) else {
            return div();
        };
        let p = *cx.palette();
        let main = st.config.main_speaker();
        // 1..99 % while a main speaker's buttons move the others
        let (lo, hi) = if main.is_some() { (1., 99.) } else { (0., 100.) };
        for s in &self.sliders {
            if s.read(cx).min_value() != lo || s.read(cx).max_value() != hi {
                s.update(cx, |s, cx| {
                    *s = SliderState::new().min(lo).max(hi).step(1.);
                    cx.notify();
                });
            }
        }
        let mut rows = Vec::new();
        for i in 0..4 {
            let sp = &st.speakers[i];
            let shown = self.shown(i);
            if let Some(v) = shown
                && (self.sliders[i].read(cx).value().end() - f32::from(v)).abs() >= 0.5
            {
                self.sliders[i].update(cx, |s, cx| s.set_value(f32::from(v), window, cx));
            }
            // A stereo side's right channel: its left one's device, its
            // volume its own (the mixer's)
            let (status, button) = if sp.state == "same" {
                let same = div()
                    .truncate()
                    .text_size(theme::FS_SMALL)
                    .text_color(p.text_2)
                    .child(t("ui.dev.classic_same_device"))
                    .into_any_element();
                (same, div().into_any_element())
            } else {
                state_parts("fly-classic", i, sp, Some(&self.names[i]), true, cx)
            };
            let label = div().flex_none().w(px(SAY_SQUARE)).child(say_button("fly-classic", i, false, true, cx));
            // Under FL and RL: the pair's link, between its two buttons
            let link = (i % 2 == 0).then(|| {
                let rear = i == 2;
                let on = if rear { !st.config.unlink_rear } else { !st.config.unlink_front };
                let config = st.config.clone();
                div()
                    .id(SharedString::from(format!("fly-classic-link-{i}")))
                    .tooltip(crate::ui::stream::tip_narrow(t("ui.dev.classic_link_hint")))
                    .child(
                        gpui_kit::component::checkbox::Checkbox::new(SharedString::from(format!(
                            "fly-classic-link-box-{i}"
                        )))
                        .checked(on)
                        .on_change(move |v: &bool, _, cx| {
                            let mut c = config.clone();
                            if rear {
                                c.unlink_rear = !*v;
                            } else {
                                c.unlink_front = !*v;
                            }
                            app::send(Method::ClassicSave { config: c }, cx);
                        }),
                    )
            });
            let volume = div()
                .flex()
                .items_center()
                .gap(theme::S3)
                .child(div().flex_none().w(px(SAY_SQUARE)).flex().justify_center().children(link))
                .child(div().flex_1().min_w_0().child(
                    Slider::new(&self.sliders[i]).disabled(shown.is_none()).accessibility_label(format!(
                        "{} {}",
                        SPEAKERS[i],
                        t("ui.dev.auracast_volume")
                    )),
                ))
                .child(
                    div()
                        .w(px(40.))
                        .text_right()
                        .text_size(theme::FS_SMALL)
                        .text_color(p.text_2)
                        .child(shown.map_or("—".to_string(), |v| format!("{v}%"))),
                );
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S1)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::S3)
                            .child(label)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when(main == Some(i), |d| d.font_weight(gpui_kit::FontWeight::SEMIBOLD))
                                    .child(status),
                            )
                            .child(button),
                    )
                    .child(volume),
            );
        }
        div().flex().flex_col().gap(theme::S3).children(rows)
    }
}

#[cfg(test)]
mod tests {
    use ipc::{ClassicConfig, ClassicDevice};

    use super::*;

    const A: &str = "00:00:00:00:00:0A";
    const B: &str = "00:00:00:00:00:0B";

    #[test]
    fn a_picker_lists_each_speaker_once_with_a_name_when_one_is_known() {
        let owned = |v: &[(&str, &str)]| v.iter().map(|(a, n)| (a.to_string(), n.to_string())).collect::<Vec<_>>();
        // Known without a name on one adapter, with one on the other
        let list = choices([(B, ""), (A, "shelf"), (B, "Desk"), (B, "Other")].into_iter());
        assert_eq!(list, owned(&[(B, "Desk"), (A, "shelf")]));
        // No name anywhere: the address; the case of an address does not count
        let list = choices([(A, " "), ("00:00:00:00:00:0a", "")].into_iter());
        assert_eq!(list, owned(&[(A, A)]));
    }

    #[test]
    fn a_rear_speakers_name_comes_from_either_adapter() {
        let snap = |saved: bool| -> Snapshot {
            let mut snap = crate::testing::snapshot();
            snap["devices"] = serde_json::json!([
                {"address": A, "name": "Main", "saved": saved, "audio": true, "rssi": -50}
            ]);
            serde_json::from_value(snap).expect("a snapshot")
        };
        let config = ClassicConfig { rear: vec![A.into(), B.into()], ..ClassicConfig::default() };
        let mut st = ClassicStatus { config, ..ClassicStatus::default() };
        assert_eq!(names(&st, Some(&snap(false)))[2..], ["Main", B]);
        let found = |a: &str, n: &str| ClassicDevice { address: a.into(), name: n.into(), ..ClassicDevice::default() };
        st.rear_found = vec![found(A, ""), found(B, "Found")];
        assert_eq!(names(&st, Some(&snap(false)))[2..], ["Main", "Found"]);
        // Saved on the main adapter: that name; only found there: the rear's
        st.rear_devices = vec![found(A, "Rear")];
        assert_eq!(names(&st, Some(&snap(true)))[2..], ["Main", "Found"]);
        assert_eq!(names(&st, Some(&snap(false)))[2..], ["Rear", "Found"]);
    }
}
