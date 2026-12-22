//! The mouse wheel over a volume slider moves the slider, as over Windows' own
//! (#1010): two percent a notch, up louder. The page under the slider does not
//! scroll as well; a disabled slider leaves the wheel to the page.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::{App, Entity, EntityId, ScrollDelta, ScrollEvent, Window};

/// What a wheel notch moves a volume slider, as in Windows' volume flyout
pub const PER_NOTCH: f32 = 2.;
/// Pixels of a precise scroll that count as one notch
const PIXELS_PER_NOTCH: f32 = 50.;

thread_local! {
    // The part of a notch not yet used, per slider (a touchpad's small steps)
    static REST: RefCell<HashMap<EntityId, f32>> = RefCell::new(HashMap::new());
}

/// Notches turned, up positive; `lines_per_notch` from the Mouse settings.
/// Only the vertical wheel counts: a tilt or Shift is left to the page.
pub fn notches(delta: ScrollDelta, lines_per_notch: u32) -> f32 {
    match delta {
        ScrollDelta::Lines(l) => l.y / lines_per_notch.max(1) as f32,
        ScrollDelta::Pixels(p) => f32::from(p.y) / PIXELS_PER_NOTCH,
    }
}

/// Adds `turned` to the part of a notch in `rest` and takes the whole
/// notches out; turning the other way starts over
pub fn take_whole(rest: &mut f32, turned: f32) -> f32 {
    if *rest != 0. && rest.signum() != turned.signum() {
        *rest = 0.;
    }
    *rest += turned;
    let whole = rest.trunc();
    *rest -= whole;
    whole
}

/// Moves `slider` by the wheel in `ev`, [`PER_NOTCH`] a notch, as a key
/// does: its Change then its Release. Nothing while `disabled`.
pub fn scroll_slider(
    slider: &Entity<SliderState>,
    disabled: bool,
    ev: &ScrollEvent,
    window: &mut Window,
    cx: &mut App,
) {
    if disabled {
        return;
    }
    cx.stop_propagation();
    let turned = notches(ev.delta, win_sys::window::wheel_scroll_lines());
    let id = slider.entity_id();
    let whole = REST.with_borrow_mut(|rest| take_whole(rest.entry(id).or_insert(0.), turned));
    if whole == 0. {
        return;
    }
    slider.update(cx, |s, cx| {
        let step = s.step_value().max(f32::EPSILON);
        let to = s.value().end() + whole * PER_NOTCH;
        let to = ((to / step).round() * step).clamp(s.min_value(), s.max_value());
        if to != s.value().end() {
            cx.emit(SliderEvent::Change(to.into()));
            cx.emit(SliderEvent::Release(to.into()));
            // After the owner has the events: a redraw before them would put
            // the owner's older value back on the slider
            cx.defer_in(window, move |s, window, cx| s.set_value(to, window, cx));
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px};

    use super::*;

    #[test]
    fn a_notch_is_one_whatever_the_lines_setting() {
        assert_eq!(notches(ScrollDelta::Lines(point(0., 3.)), 3), 1.);
        assert_eq!(notches(ScrollDelta::Lines(point(0., -1.)), 1), -1.);
        assert_eq!(notches(ScrollDelta::Lines(point(0., 2.)), 0), 2.);
        // Shift or a tilt: not ours
        assert_eq!(notches(ScrollDelta::Lines(point(3., 0.)), 3), 0.);
        assert_eq!(notches(ScrollDelta::Pixels(point(px(0.), px(-100.))), 3), -2.);
    }

    #[test]
    fn small_steps_add_up_and_turning_back_starts_over() {
        let mut rest = 0.;
        assert_eq!(take_whole(&mut rest, 0.4), 0.);
        assert_eq!(take_whole(&mut rest, 0.4), 0.);
        assert_eq!(take_whole(&mut rest, 0.4), 1.);
        assert_eq!(take_whole(&mut rest, -0.5), 0.);
        assert_eq!(take_whole(&mut rest, -0.5), -1.);
        assert_eq!(take_whole(&mut rest, 2.), 2.);
        assert_eq!(rest, 0.);
    }
}
