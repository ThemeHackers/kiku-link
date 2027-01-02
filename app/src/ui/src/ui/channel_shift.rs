//! Tools > TWS: the shift between the left and the right earbud of the
//! LE Audio stream that plays, set by ear. Not a setting: how far apart
//! the earbuds start differs from one stream to the next, so it is back at
//! 0 when the stream is set up again (the core's, which says so).
//!
//! The same control for a TWS pair of More headphones ([`Target::Pair`]):
//! the shift between its two (outputs.tws), kept while the pair is added.

use std::time::{Duration, Instant};

use gpui_kit::component::Disableable as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Task, WeakEntity, Window, div, px,
};
use ipc::{LeStreamInfo, Method, Snapshot, StreamState};
use ui_model::i18n::t;
use ui_model::t;

use crate::app;
use crate::screens::auracast_mixer::AuracastMixer;
use crate::theme::{self, ActivePalette as _};
use crate::ui::{self, ButtonKind};

/// Either way (us)
const MAX: i32 = 100_000;
/// The slider's step and the fine buttons' (us): the ear notices a few
const FINE: i32 = 100;
/// Requests while dragging at most this often
const EVERY: Duration = Duration::from_millis(100);

/// The LE Audio stream to a device that plays
fn playing_le(snap: &Snapshot) -> Option<&LeStreamInfo> {
    let s = &snap.stream;
    let le = s.info.as_ref()?.le.as_ref()?;
    (s.state == StreamState::Streaming && s.broadcast.is_none()).then_some(le)
}

/// A classic (A2DP) stream to a device plays (not LE, not a broadcast): its
/// earbuds' shift is the TWS mixer's two delays, so the TWS tool's control
/// drives the mixer instead of the LE stream
fn playing_classic(snap: &Snapshot) -> bool {
    let s = &snap.stream;
    s.state == StreamState::Streaming && s.broadcast.is_none() && s.info.as_ref().is_some_and(|i| i.le.is_none())
}

/// Its shift (us; positive: the left channel later, the sound
/// moves to the right)
fn in_force(snap: &Snapshot) -> Option<i32> {
    playing_le(snap).map(|le| le.channel_shift_us)
}

/// `v` in the slider's steps
fn steps(v: i32) -> i32 {
    (f64::from(v) / f64::from(FINE)).round() as i32
}

/// "Left +5.0 ms", "Left +6.25 ms" between the slider's steps; 0: "0 ms"
fn text(v: i32) -> String {
    let ms = f64::from(v.abs()) / 1000.0;
    let ms = if v % FINE == 0 { format!("{ms:.1}") } else { format!("{ms:.2}") };
    match v {
        0 => "0 ms".to_owned(),
        1.. => t!("ui.dev.shift_left", ms),
        _ => t!("ui.dev.shift_right", ms),
    }
}

/// The size of `v` in the codec's frames ("1.0 frames"); without a stream
/// (`frame` 0) none
fn frames_text(v: i32, frame: i32) -> String {
    let n = if frame > 0 { f64::from(v.abs()) / f64::from(frame) } else { 0.0 };
    t!("ui.dev.shift_frames", format!("{n:.1}"))
}

/// Whose shift it sets
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The LE Audio stream's earbuds (stream.set_channel_shift)
    Le,
    /// More headphones' TWS pair (outputs.tws)
    Pair,
    /// Classic surround's front or rear pair (classic.shift; kept for the
    /// next start too)
    Classic { rear: bool },
}

/// The TWS pair of More headphones
fn pair(snap: &Snapshot) -> Option<ipc::OutputPair> {
    snap.outputs.iter().find_map(|o| o.tws)
}

pub struct ChannelShift {
    target: Target,
    /// Classic surround: its value as the core keeps it
    known: i32,
    /// Tools > TWS: the two-earbud mixer, so a classic (A2DP) stream's shift
    /// is set through it (its two outputs' delays). None elsewhere
    mix: Option<WeakEntity<AuracastMixer>>,
    slider: Entity<SliderState>,
    /// What was set here, until the core says the same
    held: Option<i32>,
    last_sent: Option<Instant>,
    pending: Option<Task<()>>,
    release: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl ChannelShift {
    /// Tools > TWS: an LE stream's shift as usual, a classic stream's through
    /// the two-earbud mixer `mix`
    pub fn for_tws(mix: WeakEntity<AuracastMixer>, cx: &mut Context<Self>) -> ChannelShift {
        let mut this = ChannelShift::for_target(Target::Le, cx);
        this.mix = Some(mix);
        this
    }

    pub fn for_target(target: Target, cx: &mut Context<Self>) -> ChannelShift {
        let slider =
            cx.new(|_| SliderState::new().min(steps(-MAX) as f32).max(steps(MAX) as f32).step(1.0).default_value(0.0));
        let subs = vec![
            cx.observe(&app::core(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&slider, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(v) => this.set(v.end().round() as i32 * FINE, cx),
                SliderEvent::Release(_) => {}
            }),
        ];
        ChannelShift {
            target,
            known: 0,
            mix: None,
            slider,
            held: None,
            last_sent: None,
            pending: None,
            release: None,
            _subs: subs,
        }
    }

    /// Classic surround: the shift as classic.status has it
    pub fn set_known(&mut self, v: i32, cx: &mut Context<Self>) {
        if self.known != v {
            self.known = v;
            cx.notify();
        }
    }

    /// Tools > TWS with a classic (A2DP) stream playing and the two-earbud
    /// mixer turned on: the control drives the mixer. None for an LE stream,
    /// a mixer that is off, or any other target.
    fn classic_mix(&self, cx: &gpui_kit::App) -> Option<Entity<AuracastMixer>> {
        if self.target != Target::Le {
            return None;
        }
        let snap = app::core(cx).read(cx).snap()?;
        playing_classic(snap).then_some(())?;
        let mix = self.mix.as_ref()?.upgrade()?;
        mix.read(cx).tws_pair_ready().then_some(mix)
    }

    fn shown(&self, cx: &gpui_kit::App) -> Option<i32> {
        if let Some(mix) = self.classic_mix(cx) {
            return Some(self.held.unwrap_or_else(|| mix.read(cx).pair_shift_us()));
        }
        let snap = app::core(cx).read(cx).snap()?;
        let now = match self.target {
            Target::Le => in_force(snap)?,
            Target::Pair => pair(snap)?.shift_us,
            Target::Classic { .. } => self.known,
        };
        Some(self.held.unwrap_or(now))
    }

    fn set(&mut self, v: i32, cx: &mut Context<Self>) {
        let v = v.clamp(-MAX, MAX);
        self.held = Some(v);
        cx.notify();
        // The core's value again once its answer is in: a stream set up
        // meanwhile is at 0
        self.release = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            let _ = this.update(cx, |this, cx| {
                this.held = None;
                cx.notify();
            });
        }));
        // A classic stream: through the TWS mixer's two delays (it debounces
        // and sends TwsMixSet itself)
        if let Some(mix) = self.classic_mix(cx) {
            mix.update(cx, |m, cx| m.set_pair_shift(v, cx));
            return;
        }
        let method = match self.target {
            Target::Le => Method::StreamSetChannelShift { shift_us: v },
            Target::Pair => Method::OutputsTws { swap: None, mono: None, shift_us: Some(v), linked: None },
            Target::Classic { rear } => {
                self.known = v;
                Method::ClassicShift { rear, shift_us: v }
            }
        };
        let go = move |this: &mut ChannelShift, cx: &mut Context<Self>| {
            this.last_sent = Some(cx.background_executor().now());
            // A failure shows as the slider coming back
            drop(app::request::<serde_json::Value>(method.clone(), cx));
        };
        self.pending = None;
        let now = cx.background_executor().now();
        let since = self.last_sent.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        let Some(wait) = EVERY.checked_sub(since).filter(|w| !w.is_zero()) else {
            go(self, cx);
            return;
        };
        self.pending = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| go(this, cx));
        }));
    }
}

impl Render for ChannelShift {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown(cx);
        let off = shown.is_none();
        let v = shown.unwrap_or(0);
        if self.slider.read(cx).value().end().round() as i32 != steps(v) {
            self.slider.update(cx, |s, cx| s.set_value(steps(v) as f32, window, cx));
        }
        let p = *cx.palette();
        let pair_target = self.target != Target::Le;
        let classic = self.classic_mix(cx);
        let is_classic = classic.is_some();
        let label = t(match self.target {
            Target::Le => "ui.dev.shift",
            Target::Pair => "ui.dev.multi_tws_shift",
            Target::Classic { rear: false } => "ui.dev.classic_front_shift",
            Target::Classic { rear: true } => "ui.dev.classic_rear_shift",
        });
        let step = |id: &'static str, text: String, by: i32, cx: &mut Context<Self>| {
            // A whole frame (or ms) that no longer fits is left out: not cut short
            let no = off || by == 0 || (by.abs() > FINE && (v + by).abs() > MAX);
            ui::button(id, text, ButtonKind::Default).disabled(no).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(v) = this.shown(cx) {
                    this.set(v + by, cx);
                }
            }))
        };
        let reset = ui::button("channel-shift-reset", t("ui.dev.shift_reset"), ButtonKind::Default)
            .disabled(v == 0)
            .on_click(cx.listener(|this, _, _, cx| this.set(0, cx)));
        // The big step: a classic stream's by a whole millisecond (its delays
        // are in ms), an LE stream's by a whole codec frame (earbuds often
        // start a frame apart)
        let frame = if pair_target {
            0
        } else {
            app::core(cx).read(cx).snap().and_then(playing_le).map_or(0, |le| le.frame_us as i32)
        };
        let big = if is_classic { 1000 } else { frame };
        let big_label =
            |sign: &str| if is_classic { t!("ui.dev.shift_ms_step", sign) } else { t!("ui.dev.shift_frame", sign) };
        let frame_less = step("channel-shift-frame-less", big_label("\u{2212}1"), -big, cx);
        let frame_more = step("channel-shift-frame-more", big_label("+1"), big, cx);
        let less = step("channel-shift-less", "\u{2212}0.1".into(), -FINE, cx);
        let more = step("channel-shift-more", "+0.1".into(), FINE, cx);
        // The same sound on both sides: the centre is easy to hear
        let snap = app::core(cx).read(cx).snap();
        let mono_on = if pair_target {
            snap.and_then(pair).is_some_and(|p| p.mono)
        } else if let Some(m) = &classic {
            m.read(cx).pair_mono()
        } else {
            snap.and_then(playing_le).is_some_and(|le| le.mono)
        };
        let mono_mix = classic.clone();
        let mono = ui::check("channel-shift-mono", t("ui.dev.auracast_mono"), mono_on, off, move |on, _, cx| {
            if pair_target {
                app::send(Method::OutputsTws { swap: None, mono: Some(*on), shift_us: None, linked: None }, cx);
            } else if let Some(m) = &mono_mix {
                m.update(cx, |m, cx| m.set_pair_mono(*on, cx));
            } else {
                app::send(Method::StreamSetMono { mono: *on }, cx);
            }
        });
        // The pair's Mono is with its other switches (ui::tws_pair)
        let actions = div().flex().items_center().gap(theme::S4).children((!pair_target).then_some(mono)).child(reset);
        let hint = if matches!(self.target, Target::Classic { .. }) {
            "ui.dev.classic_shift_hint"
        } else if pair_target {
            "ui.dev.multi_tws_shift_hint"
        } else if off {
            // A classic stream plays without the mixer (nothing to shift)
            if snap.is_some_and(playing_classic) { "ui.dev.tws_mixer_off" } else { "ui.dev.shift_off" }
        } else {
            "ui.dev.shift_hint"
        };
        ui::section(label.clone(), Some(actions.into_any_element()), cx).child(ui::hint(t(hint), cx)).child(
            div()
                .flex()
                .items_center()
                .gap(theme::S3)
                .children((!pair_target).then_some(frame_less))
                .child(less)
                .child(
                    div().flex_1().min_w_0().child(Slider::new(&self.slider).disabled(off).accessibility_label(label)),
                )
                .child(more)
                .children((!pair_target).then_some(frame_more))
                // Left-aligned and only as wide as the longest reading, so the
                // slider grows and +0.1 sits well to the right, the reading
                // right after it. A fixed width still keeps the slider steady.
                // The frames line is for an LE stream (a classic one shifts
                // by ms, so it shows none)
                .child(
                    div().w(px(144.)).text_color(p.text_2).child(text(v)).children(
                        (!pair_target && !is_classic)
                            .then(|| div().text_size(theme::FS_SMALL).child(frames_text(v, frame))),
                    ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[test]
    fn a_whole_frame_is_shown_as_it_is() {
        assert_eq!(text(6250), t!("ui.dev.shift_left", "6.25"));
        assert_eq!(text(-6300), t!("ui.dev.shift_right", "6.3"));
        assert_eq!(text(0), "0 ms");
        assert_eq!(frames_text(-6250, 6250), t!("ui.dev.shift_frames", "1.0"));
        assert_eq!(frames_text(15_000, 10_000), t!("ui.dev.shift_frames", "1.5"));
        assert_eq!(frames_text(0, 0), t!("ui.dev.shift_frames", "0.0"));
        assert_eq!((steps(MAX), steps(-6250)), (1000, -63));
    }

    #[gpui_kit::test]
    fn the_shift_is_the_running_le_streams_and_at_zero_for_the_next(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        let shift = cx.update(|cx| cx.new(|cx| ChannelShift::for_target(Target::Le, cx)));
        // Nothing plays
        assert_eq!(cx.read(|cx| shift.read(cx).shown(cx)), None);
        let stream = |us: i32| {
            serde_json::json!({
                "codec": "LC3", "bitrate_kbps": 192, "sample_rate": 48000, "channels": 2, "source_sample_rate": 48000,
                "source_channels": 2, "source_bits": 32, "requested_codec": null, "requested_in_use": false,
                "le": {"preset": "48_4_2", "frame_us": 10000, "octets": 120, "cis": 2, "devices": 1,
                       "low_latency": false, "summary": "", "channel_shift_us": us}})
        };
        h.edit(cx, |s| {
            s["stream"]["state"] = serde_json::json!("streaming");
            s["stream"]["info"] = stream(0);
        });
        assert_eq!(cx.read(|cx| shift.read(cx).shown(cx)), Some(0));
        // Set by ear: sent in us, within the range
        cx.update(|cx| shift.update(cx, |s, cx| s.set(140_000, cx)));
        h.settle(cx);
        assert!(h.methods().iter().any(|m| m == "stream.set_channel_shift"));
        h.edit(cx, |s| s["stream"]["info"] = stream(-5300));
        cx.update(|cx| shift.update(cx, |s, _| s.held = None));
        assert_eq!(cx.read(|cx| shift.read(cx).shown(cx)), Some(-5300));
        // The stream set up anew
        h.edit(cx, |s| s["stream"]["info"] = stream(0));
        assert_eq!(cx.read(|cx| shift.read(cx).shown(cx)), Some(0));
    }
}
