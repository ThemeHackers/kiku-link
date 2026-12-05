//! The Measurements tab's last figures, kept for the AI EQ generator: the
//! Measurements tab (Developer) and the Equalizer dialog are different
//! screens, so what one measured and the other shapes a curve against meets
//! here. The figures are read afresh as the summary moves on, and dropped when
//! a run starts again under new settings.

use gpui_kit::{App, BorrowAppContext as _, Global};
use ui_model::ai::MeasureFacts;

#[derive(Default)]
struct Store(Option<MeasureFacts>);

impl Global for Store {}

/// The figures of the last measurement run: `None` before one, while a run
/// under new settings has not reached its minimum takes, and after the app
/// restarts
pub fn get(cx: &App) -> Option<MeasureFacts> {
    cx.try_global::<Store>().and_then(|s| s.0.clone())
}

/// Replaces them; `None` as a measurement run starts again
pub fn set(cx: &mut App, facts: Option<MeasureFacts>) {
    if !cx.has_global::<Store>() {
        cx.set_global(Store::default());
    }
    cx.update_global::<Store, _>(|s, _| s.0 = facts);
}
