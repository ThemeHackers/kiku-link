//! Developer > Tools > More headphones: saved headphones that play the
//! stream's audio too, each on its own connection with its own codec
//! (outputs.add / outputs.remove / outputs.offset; the core's
//! crate::multi_out). Each one added shows its state, codec and delays
//! (Snapshot.outputs).

use gpui_kit::component::Disableable as _;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    WeakEntity, Window, div,
};
use ipc::{Device, Method, OutputState};
use ui_model::i18n::t;

use crate::app;
use crate::core::Core;
use crate::theme;
use crate::ui::{self, ButtonKind, Choice};

/// The developer offsets offered (ms)
const OFFSETS: [i32; 11] = [-200, -100, -50, -20, -10, 0, 10, 20, 50, 100, 200];
/// Further headphones at most (the core's multi_out::MAX_OUTPUTS)
const MAX_OUTPUTS: usize = 3;

pub struct MoreHeadphones {
    core: Entity<Core>,
    /// A request is under way
    busy: bool,
}

impl MoreHeadphones {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> MoreHeadphones {
        let core = app::core(cx);
        cx.observe(&core, |_, _, cx| cx.notify()).detach();
        MoreHeadphones { core, busy: false }
    }

    fn outputs(&self, cx: &App) -> Vec<OutputState> {
        self.core.read(cx).snap().map(|s| s.outputs.clone()).unwrap_or_default()
    }

    /// Saved audio devices, the ones added first
    fn devices(&self, cx: &App) -> Vec<Device> {
        self.core
            .read(cx)
            .snap()
            .map(|s| s.devices.iter().filter(|d| d.saved && d.audio).cloned().collect())
            .unwrap_or_default()
    }

    fn call(&mut self, method: Method, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let task = app::run(app::request::<serde_json::Value>(method, cx), cx);
        cx.spawn(async move |this: WeakEntity<MoreHeadphones>, cx: &mut AsyncApp| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn state_text(o: &OutputState) -> String {
        match o.state.as_str() {
            "connecting" => t("status.connecting"),
            "playing" => t("ui.dev.multi_playing"),
            "missing" => t("ui.dev.multi_missing"),
            _ => t("ui.dev.multi_waiting"),
        }
    }

    /// A headphone added: its figures and its offset
    fn details(&self, o: &OutputState, cx: &mut Context<Self>) -> AnyElement {
        let dash = || "\u{2013}".to_string();
        let rows: Vec<(String, String)> = vec![
            (t("quality.codec"), o.codec.clone().unwrap_or_else(dash)),
            (t("quality.sink_delay"), o.reported_ms.map_or_else(dash, |ms| format!("{ms} ms"))),
            (t("ui.dev.multi_sync"), format!("{} ms", o.added_ms)),
        ];
        let address = o.address.clone();
        let this = cx.weak_entity();
        let choices = OFFSETS.iter().map(|&ms| Choice::new(ms, format!("{ms:+} ms"))).collect();
        let offset =
            ui::select(format!("multi-offset-{address}"), &o.offset_ms, choices, self.busy, move |ms, _, cx| {
                let (ms, address) = (*ms, address.clone());
                let _ = this.update(cx, |this, cx| this.call(Method::OutputsOffset { address, ms }, cx));
            });
        div()
            .flex()
            .flex_col()
            .children(
                rows.into_iter()
                    .map(|(label, value)| ui::setting_row(cx).child(div().child(label)).child(ui::mono(value))),
            )
            .child(ui::field(t("ui.dev.multi_offset"), None, None, offset, cx))
            .into_any_element()
    }
}

impl Render for MoreHeadphones {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outputs = self.outputs(cx);
        let full = outputs.len() >= MAX_OUTPUTS;
        let mut section = ui::section(t("ui.dev.multi"), None, cx).child(ui::hint(t("ui.dev.multi_hint"), cx));
        for d in self.devices(cx) {
            let added = outputs.iter().find(|o| o.address.eq_ignore_ascii_case(&d.address)).cloned();
            let address = d.address.clone();
            let this = cx.weak_entity();
            let button = if added.is_some() {
                ui::button(
                    SharedString::from(format!("multi-remove-{address}")),
                    t("ui.dev.multi_remove"),
                    ButtonKind::Default,
                )
                .disabled(self.busy)
                .on_click(move |_, _, cx| {
                    let address = address.clone();
                    let _ = this.update(cx, |this, cx| this.call(Method::OutputsRemove { address }, cx));
                })
            } else {
                ui::button(
                    SharedString::from(format!("multi-add-{address}")),
                    t("ui.dev.multi_add"),
                    ButtonKind::Default,
                )
                .disabled(self.busy || full)
                .on_click(move |_, _, cx| {
                    let address = address.clone();
                    let _ = this.update(cx, |this, cx| this.call(Method::OutputsAdd { address }, cx));
                })
            };
            let name = if d.name.is_empty() { d.address.clone() } else { d.name.clone() };
            let label = match &added {
                Some(o) => ui::label_hint(name, Self::state_text(o), cx),
                None => div().child(name),
            };
            section = section.child(ui::setting_row(cx).child(label).child(button));
            if let Some(o) = added {
                let details = self.details(&o, cx);
                section = section.child(details);
            }
        }
        div().flex().flex_col().gap(theme::S4).child(section)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[gpui_kit::test]
    fn headphones_are_added_and_removed_and_show_their_state(cx: &mut TestAppContext) {
        let mut s = snapshot();
        s["settings"]["developer_mode"] = json!(true);
        let mut h = Harness::start(cx, s);
        let (w, more) = h.open_sized(cx, (900., 900.), |window, cx| cx.new(|cx| MoreHeadphones::new(window, cx)));
        h.on(cx, w, |_, cx| {
            more.update(cx, |m, cx| m.call(Method::OutputsAdd { address: "00:A2:D0:00:00:05".into() }, cx))
        });
        h.settle(cx);
        assert_eq!(h.calls("outputs.add").last().unwrap()["address"], "00:A2:D0:00:00:05");
        h.edit(cx, |s| {
            s["outputs"] = json!([{"address": "00:A2:D0:00:00:05", "state": "playing", "codec": "SBC, 48 kHz",
                "bitrate_kbps": 328, "reported_ms": 50, "offset_ms": 0, "added_ms": 100}])
        });
        let outputs = cx.read(|cx| more.read(cx).outputs(cx));
        assert_eq!(MoreHeadphones::state_text(&outputs[0]), "Playing");
        h.on(cx, w, |_, cx| {
            more.update(cx, |m, cx| m.call(Method::OutputsRemove { address: "00:A2:D0:00:00:05".into() }, cx))
        });
        h.settle(cx);
        assert_eq!(h.calls("outputs.remove").len(), 1);
    }
}
