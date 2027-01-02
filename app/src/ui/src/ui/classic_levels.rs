//! Tools > Multi-speaker, classic surround: the four speakers' volumes
//! and the delay between the fronts and the rear, as vertical sliders (FL,
//! FR with a link between them, the delay, RL, RR linked the same way), and
//! the pairs' mono and mute. The volumes are the speakers' own
//! (classic.volume, as the tray's); the rest is the Auracast mixer's
//! (delay_ms, mono_*, mute_out), sent to the rear's core with it. The
//! calibration sets the delay, and its slider follows.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, WeakEntity,
    Window, div, px,
};
use ipc::AuracastMix;
use ui_model::i18n::t;
use ui_model::t;

use crate::screens::auracast_mixer::AuracastMixer;
use crate::theme::{self, ActivePalette as _};
use crate::ui;

/// A speaker's volume (%)
const PCT_MAX: f32 = 100.0;
/// The fronts' delay against the rear's (ms; below 0 the rear's)
const DELAY_MAX: f32 = 400.0;
/// The delay slider's drag step (ms)
const STEP: f32 = 0.5;
/// The fine ±buttons' step (ms): finer than a slider drag, for a precise
/// front↔rear balance by ear
const FINE: f32 = 0.1;
const SLIDER_H: f32 = 160.0;
/// A pair's group (two sliders and their link) and the delay's, wide
/// enough for their options under them
const GROUP_W: f32 = 200.0;
const DELAY_W: f32 = 170.0;

/// The sliders, left to right
const FL: usize = 0;
const FR: usize = 1;
const DELAY: usize = 2;
const RL: usize = 3;
const RR: usize = 4;

/// The output (mixer row) of a level slider
fn lane(slider: usize) -> usize {
    match slider {
        FL => 0,
        FR => 1,
        RL => 2,
        _ => 3,
    }
}

/// A pair's delay: the less delayed of its two lanes (the other's more is
/// its shift within the pair)
fn pair_delay(mix: &AuracastMix, first: usize) -> f32 {
    let d = |i: usize| mix.delay_ms.get(i).copied().unwrap_or(0.0);
    d(first).min(d(first + 1))
}

/// The fronts' delay less the rear's (ms)
fn delay(mix: &AuracastMix) -> f32 {
    pair_delay(mix, 0) - pair_delay(mix, 2)
}

/// To the fine 0.1 ms step ([`FINE`]); `* 10 / 10` keeps a one-decimal value
/// exact (unlike `/ 0.1 * 0.1`)
fn snap(v: f32, lo: f32, hi: f32) -> f32 {
    ((v * 10.0).round() / 10.0).clamp(lo, hi)
}

/// `mix` with the delay at `v`: on the fronts (above 0) or the rear
fn with_delay(mix: &mut AuracastMix, v: f32) {
    mix.delay_ms.resize(mix.delay_ms.len().max(4), 0.0);
    let v = snap(v, -DELAY_MAX, DELAY_MAX);
    let (f, r) = if v >= 0.0 { (v, 0.0) } else { (0.0, -v) };
    // Each pair's shift within it (a stereo device's) kept
    for (first, to) in [(0, f), (2, r)] {
        let base = pair_delay(mix, first);
        for d in &mut mix.delay_ms[first..first + 2] {
            *d = *d - base + to;
        }
    }
}

/// Speaker `l` to `v` (%): its partner by as much when `linked` (it stops
/// at an end, the other keeps going); the volumes to set
pub(crate) fn moved(now: [Option<u8>; 4], l: usize, v: u8, linked: bool) -> Vec<(usize, u8)> {
    let mut out = vec![(l, v)];
    let other = l ^ 1;
    if linked && let (Some(was), Some(o)) = (now[l], now[other]) {
        let by = i16::from(v) - i16::from(was);
        out.push((other, (i16::from(o) + by).clamp(0, 100) as u8));
    }
    out
}

pub struct ClassicLevels {
    mixer: WeakEntity<AuracastMixer>,
    sliders: Vec<Entity<SliderState>>,
    link_front: bool,
    link_rear: bool,
    /// The speakers' volumes (%) as read (None: not known, or 4.0 off)
    volumes: [Option<u8>; 4],
    /// classic.status's configuration (the links are saved in it)
    config: Option<ipc::ClassicConfig>,
    /// Per speaker: the percent set here, when
    held: [Option<(u8, std::time::Instant)>; 4],
    sent: [Option<std::time::Instant>; 4],
    _subs: Vec<Subscription>,
}

impl ClassicLevels {
    pub fn new(mixer: &Entity<AuracastMixer>, cx: &mut Context<Self>) -> ClassicLevels {
        let sliders: Vec<_> = (0..5)
            .map(|i| {
                let (lo, hi, step) = if i == DELAY { (-DELAY_MAX, DELAY_MAX, STEP) } else { (0.0, PCT_MAX, 1.0) };
                cx.new(|_| SliderState::new().min(lo).max(hi).step(step).default_value(0.0))
            })
            .collect();
        let mut subs = vec![cx.observe(mixer, |_, _, cx| cx.notify())];
        for (i, s) in sliders.iter().enumerate() {
            subs.push(cx.subscribe(s, move |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(v) => this.set(i, v.end(), false, cx),
                SliderEvent::Release(v) => this.set(i, v.end(), true, cx),
            }));
        }
        ClassicLevels {
            mixer: mixer.downgrade(),
            sliders,
            link_front: true,
            link_rear: true,
            volumes: [None; 4],
            config: None,
            held: [None; 4],
            sent: [None; 4],
            _subs: subs,
        }
    }

    /// The speakers' volumes as classic.status read them (0..127), and its
    /// configuration (the pairs' links, kept there for the tray too)
    pub fn set_status(&mut self, v: [Option<u8>; 4], config: &ipc::ClassicConfig, cx: &mut Context<Self>) {
        let v = v.map(|v| v.map(crate::ui::classic_speakers::pct));
        let links = (!config.unlink_front, !config.unlink_rear);
        if self.volumes != v || (self.link_front, self.link_rear) != links || self.config.as_ref() != Some(config) {
            self.volumes = v;
            (self.link_front, self.link_rear) = links;
            self.config = Some(config.clone());
            cx.notify();
        }
    }

    /// The percent shown: the one set here a moment ago, else the speaker's
    fn shown(&self, l: usize) -> Option<u8> {
        if let Some((v, at)) = self.held[l]
            && at.elapsed() < crate::ui::classic_speakers::HELD
        {
            return Some(v);
        }
        self.volumes[l]
    }

    fn linked(&self, i: usize) -> bool {
        match i {
            FL | FR => self.link_front,
            RL | RR => self.link_rear,
            _ => false,
        }
    }

    fn mix(&self, cx: &gpui_kit::App) -> Option<AuracastMix> {
        self.mixer.upgrade()?.read(cx).state().map(|s| s.mix.clone())
    }

    fn set(&mut self, i: usize, v: f32, last: bool, cx: &mut Context<Self>) {
        if i == DELAY {
            let Some(mix) = self.mix(cx) else { return };
            if (delay(&mix) - v).abs() < FINE / 2.0 {
                return;
            }
            let _ = self.mixer.update(cx, |m, cx| m.edit(|mix| with_delay(mix, v), cx));
            return;
        }
        let l = lane(i);
        let v = v.round().clamp(0.0, PCT_MAX) as u8;
        let main = self.config.as_ref().is_some_and(|c| c.main_speaker().is_some());
        let v = if main { v.clamp(1, 99) } else { v };
        if self.shown(l) == Some(v) && !last {
            return;
        }
        let now = [0, 1, 2, 3].map(|k| self.shown(k));
        let at = std::time::Instant::now();
        let set = moved(now, l, v, self.linked(i));
        for (k, pct) in &set {
            self.held[*k] = Some((*pct, at));
        }
        cx.notify();
        if !last && self.sent[l].is_some_and(|t| at.duration_since(t) < crate::ui::classic_speakers::EVERY) {
            return;
        }
        self.sent[l] = Some(at);
        for (k, pct) in set {
            let m =
                ipc::Method::ClassicVolume { speaker: Some(k as u8), volume: crate::ui::classic_speakers::avrcp(pct) };
            drop(crate::app::request::<serde_json::Value>(m, cx));
        }
    }

    fn edit(&self, f: impl FnOnce(&mut AuracastMix), cx: &mut gpui_kit::App) {
        let _ = self.mixer.update(cx, |m, cx| m.edit(f, cx));
    }

    /// The fronts↔rear delay by `by` ms (the ±0.1 buttons): the fine step the
    /// slider's own drag does not reach. Bypasses `set`'s coarse guard.
    fn nudge_delay(&mut self, by: f32, cx: &mut Context<Self>) {
        let Some(mix) = self.mix(cx) else { return };
        let v = delay(&mix) + by;
        self.edit(|m| with_delay(m, v), cx);
        cx.notify();
    }
}

impl Render for ClassicLevels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let mix = self.mix(cx);
        let off = mix.is_none();
        let mix = mix.unwrap_or_default();
        // 1..99 % while a main speaker's buttons move the others
        let (lo, hi) =
            if self.config.as_ref().is_some_and(|c| c.main_speaker().is_some()) { (1., 99.) } else { (0., PCT_MAX) };
        for (i, s) in self.sliders.iter().enumerate() {
            if i != DELAY && (s.read(cx).min_value() != lo || s.read(cx).max_value() != hi) {
                s.update(cx, |s, cx| {
                    *s = SliderState::new().min(lo).max(hi).step(1.);
                    cx.notify();
                });
            }
        }
        let shown = [0, 1, 2, 3].map(|l| self.shown(l));
        let value = |i: usize| {
            if i == DELAY { Some(delay(&mix)) } else { shown[lane(i)].map(f32::from) }
        };
        for (i, s) in self.sliders.iter().enumerate() {
            // The delay tracks the fine (0.1 ms) buttons, the levels their step
            let thr = if i == DELAY { FINE / 4.0 } else { STEP / 4.0 };
            if let Some(v) = value(i)
                && (s.read(cx).value().end() - v).abs() > thr
            {
                s.update(cx, |s, cx| s.set_value(v, window, cx));
            }
        }
        let column = |i: usize, name: String, text: String, off: bool| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(theme::S2)
                .w(px(if i == DELAY { DELAY_W } else { 72. }))
                .child(div().text_size(theme::FS_SMALL).text_color(p.text).child(text.clone()))
                .child(
                    Slider::new(&self.sliders[i])
                        .vertical()
                        .flex_none()
                        .h(px(SLIDER_H))
                        .disabled(off)
                        .accessibility_label(format!("{name}, {text}")),
                )
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(name))
        };
        // A speaker's volume, while 4.0 plays and it is known
        let db = |i: usize| {
            let v = shown[lane(i)];
            let text = v.map_or_else(|| "—".to_string(), |v| format!("{v}%"));
            column(i, ["FL", "FR", "", "RL", "RR"][i].to_string(), text, v.is_none())
        };
        let d = delay(&mix);
        let delay_text = match d {
            0.0 => "0 ms".to_string(),
            d if d > 0.0 => t!("ui.dev.classic_delay_front", format!("{d:.1}")),
            d => t!("ui.dev.classic_delay_rear", format!("{:.1}", -d)),
        };
        let link = |id: &'static str, on: bool, rear: bool, cx: &mut Context<Self>| {
            div().h(px(SLIDER_H)).flex().items_center().child(Checkbox::new(id).checked(on).disabled(off).on_change(
                cx.listener(move |this, v: &bool, _, cx| {
                    if rear {
                        this.link_rear = *v;
                    } else {
                        this.link_front = *v;
                    }
                    if let Some(c) = this.config.as_mut() {
                        c.unlink_front = !this.link_front;
                        c.unlink_rear = !this.link_rear;
                        crate::app::send(ipc::Method::ClassicSave { config: c.clone() }, cx);
                    }
                    cx.notify();
                }),
            ))
        };
        let me = cx.entity().downgrade();
        let option = |id: &'static str, label: &'static str, on: bool, f: fn(&mut AuracastMix, bool)| {
            let me = me.clone();
            Checkbox::new(id).label(t(label)).checked(on).disabled(off).on_change(move |v: &bool, _, cx| {
                let v = *v;
                let _ = me.update(cx, |this, cx| this.edit(|m| f(m, v), cx));
            })
        };
        let muted = |m: &AuracastMix, l: usize| m.mute_out.get(l).copied().unwrap_or(false);
        // Each group's sliders, its options under them
        let group = |w: f32, sliders: Vec<gpui_kit::AnyElement>, options: Vec<gpui_kit::AnyElement>| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(theme::S3)
                .w(px(w))
                .child(div().flex().items_end().justify_center().gap(theme::S2).children(sliders))
                .child(div().flex().flex_col().gap(theme::S2).children(options))
        };
        let front = group(
            GROUP_W,
            vec![
                db(FL).into_any_element(),
                link("classic-link-front", self.link_front, false, cx).into_any_element(),
                db(FR).into_any_element(),
            ],
            vec![
                option("classic-mono-front", "ui.dev.classic_mono_front", mix.mono_front, |m, v| m.mono_front = v)
                    .into_any_element(),
                option("classic-mute-front", "ui.dev.classic_mute_front", muted(&mix, 0), |m, v| {
                    m.mute_out.resize(m.mute_out.len().max(4), false);
                    m.mute_out[0] = v;
                    m.mute_out[1] = v;
                })
                .into_any_element(),
            ],
        );
        // The front↔rear delay's fine ±0.1 ms buttons (+0.1 toward the fronts,
        // −0.1 toward the rear); they sit to the right of the slider. The
        // slider's own drag stays at 0.5 ms.
        let fine = |id: &'static str, label: &'static str, by: f32, cx: &mut Context<Self>| {
            let past = (by > 0.0 && d >= DELAY_MAX) || (by < 0.0 && d <= -DELAY_MAX);
            ui::button(id, label, ui::ButtonKind::Default)
                .disabled(off || past)
                .on_click(cx.listener(move |this, _, _, cx| this.nudge_delay(by, cx)))
        };
        let delay_col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::S2)
            .w(px(DELAY_W))
            .child(div().text_size(theme::FS_SMALL).text_color(p.text).child(delay_text.clone()))
            .child(
                // The slider keeps the four level sliders' size and level; the
                // fine ±0.1 buttons sit to its right, out of the column's flow
                div()
                    .relative()
                    .flex()
                    .justify_center()
                    .w_full()
                    .h(px(SLIDER_H))
                    .child(
                        Slider::new(&self.sliders[DELAY])
                            .vertical()
                            .flex_none()
                            .h(px(SLIDER_H))
                            .disabled(off)
                            .accessibility_label(format!("{}, {delay_text}", t("ui.dev.classic_delay"))),
                    )
                    .child(
                        // Spread over the slider's full height, so +0.1's top
                        // is level with the slider's top and −0.1's bottom
                        // with the slider's bottom
                        div()
                            .absolute()
                            .top(px(0.))
                            .right(px(0.))
                            .h(px(SLIDER_H))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .child(fine("classic-delay-plus", "+0.1", FINE, cx))
                            .child(fine("classic-delay-minus", "\u{2212}0.1", -FINE, cx)),
                    ),
            )
            .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t("ui.dev.classic_delay")));
        let middle = group(
            DELAY_W,
            vec![delay_col.into_any_element()],
            vec![
                option("classic-mono-all", "ui.dev.classic_mono_all", mix.mono_all, |m, v| m.mono_all = v)
                    .into_any_element(),
                // The fronts and the rear at once again
                ui::button("classic-delay-reset", t("ui.dev.shift_reset"), ui::ButtonKind::Default)
                    .disabled(off || d.abs() < FINE / 2.0)
                    .on_click(cx.listener(|this, _, _, cx| this.set(DELAY, 0.0, true, cx)))
                    .into_any_element(),
            ],
        );
        let rear = group(
            GROUP_W,
            vec![
                db(RL).into_any_element(),
                link("classic-link-rear", self.link_rear, true, cx).into_any_element(),
                db(RR).into_any_element(),
            ],
            vec![
                option("classic-mono-rear", "ui.dev.classic_mono_rear", mix.mono_rear, |m, v| m.mono_rear = v)
                    .into_any_element(),
                option("classic-mute-rear", "ui.dev.classic_mute_rear", muted(&mix, 2), |m, v| {
                    m.mute_out.resize(m.mute_out.len().max(4), false);
                    m.mute_out[2] = v;
                    m.mute_out[3] = v;
                })
                .into_any_element(),
            ],
        );
        let body = div().flex().items_start().gap(theme::S6).child(front).child(middle).child(rear);
        ui::section(t("ui.dev.classic_levels"), None, cx)
            .child(ui::hint(t("ui.dev.classic_levels_hint"), cx))
            .when(off, |d| d.child(ui::muted(t("ui.dev.classic_levels_off"), cx)))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_volumes_move_together_and_the_delay_goes_to_one_side() {
        let now = [Some(50), Some(40), Some(30), Some(98)];
        assert_eq!(moved(now, 0, 60, true), vec![(0, 60), (1, 50)]);
        assert_eq!(moved(now, 1, 20, false), vec![(1, 20)]);
        // The partner stops at the end
        assert_eq!(moved(now, 2, 40, true), vec![(2, 40), (3, 100)]);
        // Not known: only the one moved
        assert_eq!(moved([None; 4], 3, 10, true), vec![(3, 10)]);
        let mut mix = AuracastMix::default();
        // Snapped to the fine 0.1 ms step (the ±0.1 buttons), not 0.5
        with_delay(&mut mix, 40.23);
        assert_eq!(&mix.delay_ms[..4], &[40.2, 40.2, 0.0, 0.0]);
        assert_eq!(delay(&mix), 40.2);
        with_delay(&mut mix, -12.0);
        assert_eq!(&mix.delay_ms[..4], &[0.0, 0.0, 12.0, 12.0]);
        assert_eq!(delay(&mix), -12.0);
        // A stereo device's shift within the pair (RL 2.5 ms later) stays
        mix.delay_ms[2] = 14.5;
        with_delay(&mut mix, 300.0);
        assert_eq!(&mix.delay_ms[..4], &[300.0, 300.0, 2.5, 0.0]);
        assert_eq!(delay(&mix), 300.0);
    }
}
