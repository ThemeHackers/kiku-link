//! Tools > TWS: the loudness balance between the left and the right earbud of
//! the stream that plays, set by ear. Sits under the earbud shift
//! ([`crate::ui::channel_shift`]). Like the shift it is not a setting: it finds
//! out which side is quieter, and is back at 0 for other earbuds (the core
//! says so).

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

/// Either way (millidecibels): ±12 dB
const MAX: i32 = 12_000;
/// The slider's step and the fine buttons' (mdB): 0.1 dB
const FINE: i32 = 100;
/// The coarse buttons' step (mdB): 1 dB
const DB: i32 = 1_000;
/// Requests while dragging at most this often
const EVERY: Duration = Duration::from_millis(100);

/// The LE Audio stream to a device that plays
fn playing_le(snap: &Snapshot) -> Option<&LeStreamInfo> {
    let s = &snap.stream;
    let le = s.info.as_ref()?.le.as_ref()?;
    (s.state == StreamState::Streaming && s.broadcast.is_none()).then_some(le)
}

/// Its balance (mdB; positive: the right channel louder)
fn in_force(snap: &Snapshot) -> Option<i32> {
    playing_le(snap).map(|le| le.channel_balance_mdb)
}

/// A classic (A2DP) stream to a device plays (not LE, not a broadcast): its
/// balance is the TWS mixer's two output levels
fn playing_classic(snap: &Snapshot) -> bool {
    let s = &snap.stream;
    s.state == StreamState::Streaming && s.broadcast.is_none() && s.info.as_ref().is_some_and(|i| i.le.is_none())
}

/// `v` in the slider's steps
fn steps(v: i32) -> i32 {
    (f64::from(v) / f64::from(FINE)).round() as i32
}

/// "Right +1.5 dB", "Left +0.3 dB"; 0: "0 dB"
fn text(v: i32) -> String {
    let db = f64::from(v.abs()) / 1000.0;
    let db = if v % DB == 0 { format!("{db:.0}") } else { format!("{db:.1}") };
    match v {
        0 => "0 dB".to_owned(),
        1.. => t!("ui.dev.balance_right", db),
        _ => t!("ui.dev.balance_left", db),
    }
}

pub struct ChannelBalance {
    slider: Entity<SliderState>,
    /// Tools > TWS: the two-earbud mixer, so a classic (A2DP) stream's balance
    /// is set through it (its two outputs' levels). None until given
    mix: Option<WeakEntity<AuracastMixer>>,
    /// What was set here, until the core says the same
    held: Option<i32>,
    last_sent: Option<Instant>,
    pending: Option<Task<()>>,
    release: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl ChannelBalance {
    pub fn new(cx: &mut Context<Self>) -> ChannelBalance {
        let slider =
            cx.new(|_| SliderState::new().min(steps(-MAX) as f32).max(steps(MAX) as f32).step(1.0).default_value(0.0));
        let subs = vec![
            cx.observe(&app::core(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&slider, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(v) => this.set(v.end().round() as i32 * FINE, cx),
                SliderEvent::Release(_) => {}
            }),
        ];
        ChannelBalance { slider, mix: None, held: None, last_sent: None, pending: None, release: None, _subs: subs }
    }

    /// Tools > TWS: an LE stream's balance as usual, a classic stream's through
    /// the two-earbud mixer `mix`
    pub fn for_tws(mix: WeakEntity<AuracastMixer>, cx: &mut Context<Self>) -> ChannelBalance {
        let mut this = ChannelBalance::new(cx);
        this.mix = Some(mix);
        this
    }

    /// Tools > TWS with a classic (A2DP) stream playing and the two-earbud
    /// mixer turned on: the control drives the mixer. None for an LE stream,
    /// a mixer that is off, or no mixer.
    fn classic_mix(&self, cx: &gpui_kit::App) -> Option<Entity<AuracastMixer>> {
        let snap = app::core(cx).read(cx).snap()?;
        playing_classic(snap).then_some(())?;
        let mix = self.mix.as_ref()?.upgrade()?;
        mix.read(cx).tws_pair_ready().then_some(mix)
    }

    fn shown(&self, cx: &gpui_kit::App) -> Option<i32> {
        if let Some(mix) = self.classic_mix(cx) {
            return Some(self.held.unwrap_or_else(|| mix.read(cx).pair_balance_mdb()));
        }
        let snap = app::core(cx).read(cx).snap()?;
        let now = in_force(snap)?;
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
        // A classic stream: through the TWS mixer's two output levels (it
        // debounces and sends TwsMixSet itself)
        if let Some(mix) = self.classic_mix(cx) {
            mix.update(cx, |m, cx| m.set_pair_balance(v, cx));
            return;
        }
        let method = Method::StreamSetChannelBalance { balance_mdb: v };
        let go = move |this: &mut ChannelBalance, cx: &mut Context<Self>| {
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

impl Render for ChannelBalance {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown(cx);
        let off = shown.is_none();
        let v = shown.unwrap_or(0);
        if self.slider.read(cx).value().end().round() as i32 != steps(v) {
            self.slider.update(cx, |s, cx| s.set_value(steps(v) as f32, window, cx));
        }
        let p = *cx.palette();
        let label = t("ui.dev.balance");
        let step = |id: &'static str, text: String, by: i32, cx: &mut Context<Self>| {
            let no = off || by == 0 || (by.abs() > FINE && (v + by).abs() > MAX);
            ui::button(id, text, ButtonKind::Default).disabled(no).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(v) = this.shown(cx) {
                    this.set(v + by, cx);
                }
            }))
        };
        let reset = ui::button("channel-balance-reset", t("ui.dev.shift_reset"), ButtonKind::Default)
            .disabled(v == 0)
            .on_click(cx.listener(|this, _, _, cx| this.set(0, cx)));
        let db_less = step("channel-balance-db-less", t!("ui.dev.balance_db", "\u{2212}1"), -DB, cx);
        let db_more = step("channel-balance-db-more", t!("ui.dev.balance_db", "+1"), DB, cx);
        let less = step("channel-balance-less", "\u{2212}0.1".into(), -FINE, cx);
        let more = step("channel-balance-more", "+0.1".into(), FINE, cx);
        let hint = if !off {
            "ui.dev.balance_hint"
        } else if app::core(cx).read(cx).snap().is_some_and(playing_classic) {
            // A classic stream plays without the mixer (nothing to trim)
            "ui.dev.tws_mixer_off"
        } else {
            "ui.dev.shift_off"
        };
        ui::section(label.clone(), Some(div().child(reset).into_any_element()), cx).child(ui::hint(t(hint), cx)).child(
            div()
                .flex()
                .items_center()
                .gap(theme::S3)
                .child(db_less)
                .child(less)
                .child(
                    div().flex_1().min_w_0().child(Slider::new(&self.slider).disabled(off).accessibility_label(label)),
                )
                .child(more)
                .child(db_more)
                // Wide enough for both sides' texts: the slider keeps its width
                .child(div().w(px(170.)).text_right().text_color(p.text_2).child(text(v))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_balance_reads_both_sides_and_whole_or_fractional_db() {
        assert_eq!(text(0), "0 dB");
        assert_eq!(text(1500), t!("ui.dev.balance_right", "1.5"));
        assert_eq!(text(-1000), t!("ui.dev.balance_left", "1"));
        assert_eq!(text(-300), t!("ui.dev.balance_left", "0.3"));
        assert_eq!((steps(MAX), steps(-1500)), (120, -15));
    }
}
