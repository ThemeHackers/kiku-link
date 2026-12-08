//! Developer > Tools > A2DP sink: the PC as a Bluetooth speaker for a phone
//! or another PC (sink.start / sink.stop; the core's crate::sink). One
//! switch turns it on, the output it plays to, what is connected and the
//! stream's figures (Snapshot.sink, about once a second while on). While a
//! stream sends the received audio on (its source is Bluetooth receive),
//! a line says the output does not play it.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    WeakEntity, Window, div,
};
use ipc::{AudioDevice, Method, SinkState};
use ui_model::i18n::t;
use ui_model::t;
use ui_model::view::sink::{headphones_adapter_name, sink_adapter_choices, sink_adapter_value};

use crate::app;
use crate::core::Core;
use crate::theme;
use crate::ui::{self, BannerKind, Choice};

pub struct Sink {
    core: Entity<Core>,
    outputs: Vec<AudioDevice>,
    /// The output chosen ("" the default one)
    output: String,
    /// The adapter to receive on ("" the one of the stream to headphones)
    adapter: String,
    /// A start or stop is under way
    busy: bool,
}

impl Sink {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Sink {
        let core = app::core(cx);
        cx.observe(&core, |_, _, cx| cx.notify()).detach();
        let running = core.read(cx).snap().and_then(|s| s.sink.clone()).unwrap_or_default();
        let this = Sink { core, outputs: Vec::new(), output: running.output, adapter: running.adapter, busy: false };
        let task = app::request::<Vec<AudioDevice>>(Method::AudioDevices, cx);
        cx.spawn(async move |this: WeakEntity<Sink>, cx: &mut AsyncApp| {
            if let Ok(list) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.outputs = list;
                    cx.notify();
                });
            }
        })
        .detach();
        this
    }

    fn state(&self, cx: &App) -> Option<SinkState> {
        self.core.read(cx).snap().and_then(|s| s.sink.clone())
    }

    /// sink.start with the chosen output (also to change it while on), or
    /// sink.stop
    fn switch(&mut self, on: bool, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let method = if on {
            Method::SinkStart { output: self.output.clone(), adapter: self.adapter.clone() }
        } else {
            Method::SinkStop
        };
        let task = app::run(app::request::<serde_json::Value>(method, cx), cx);
        cx.spawn(async move |this: WeakEntity<Sink>, cx: &mut AsyncApp| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_output(&mut self, id: String, cx: &mut Context<Self>) {
        self.output = id;
        if self.state(cx).is_some() {
            self.switch(true, cx);
        }
        cx.notify();
    }

    /// Another adapter: while on, the tool starts again there
    fn set_adapter(&mut self, id: String, cx: &mut Context<Self>) {
        self.adapter = id;
        if self.state(cx).is_some() {
            self.switch(true, cx);
        }
        cx.notify();
    }

    fn status_line(s: &SinkState) -> String {
        match (s.connected, s.remote_name.as_deref()) {
            (true, Some(name)) => t!("ui.dev.sink_connected", name),
            (true, None) => t("ui.dev.sink_connected_unnamed"),
            (false, _) => t("ui.dev.sink_waiting"),
        }
    }

    fn figures(s: &SinkState, cx: &App) -> AnyElement {
        let dash = || "\u{2013}".to_string();
        let rows: Vec<(String, String)> = vec![
            (t("quality.codec"), s.codec.clone().unwrap_or_else(dash)),
            (t("ui.dev.sink_bitrate"), s.kbps.map_or_else(dash, |k| format!("{k} kbps"))),
            (t("volume.label"), s.volume.map_or_else(dash, |v| format!("{v} %"))),
            (t("receiver.row_buffer"), s.buffer_ms.map_or_else(dash, |b| format!("{b} ms"))),
            (t("quality.packets"), s.packets.to_string()),
            (t("receiver.row_loss"), s.lost.to_string()),
            (t("ui.dev.sink_late"), s.late.to_string()),
            (t("ui.dev.sink_errors"), s.errors.to_string()),
            (t("ui.dev.sink_drift"), s.drift_ppm.map_or_else(dash, |p| format!("{p:+} ppm"))),
        ];
        div()
            .flex()
            .flex_col()
            .children(
                rows.into_iter()
                    .map(|(label, value)| ui::setting_row(cx).child(div().child(label)).child(ui::mono(value))),
            )
            .into_any_element()
    }
}

impl Render for Sink {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let on = state.is_some();
        let this = cx.weak_entity();
        let toggle = ui::toggle(
            "sink-on",
            t("ui.dev.sink_on"),
            Some(SharedString::from(t("ui.dev.sink_on_hint"))),
            on,
            self.busy,
            move |v, _, cx| {
                let v = *v;
                let _ = this.update(cx, |this, cx| this.switch(v, cx));
            },
            cx,
        );
        let this = cx.weak_entity();
        let choices: Vec<Choice<String>> = std::iter::once(Choice::new(String::new(), t("ui.dev.sink_default_output")))
            .chain(self.outputs.iter().map(|d| Choice::new(d.id.clone(), d.name.clone())))
            .collect();
        let select = ui::select("sink-output", &self.output, choices, self.busy, move |id: &String, _, cx| {
            let id = id.clone();
            let _ = this.update(cx, |this, cx| this.set_output(id, cx));
        });
        // The adapter to receive on, shown while a second one is there; and
        // the headphones' one while the tool receives on its own
        let receiving_on = state.as_ref().map(|s| s.adapter.clone()).unwrap_or_default();
        let (adapters, headphones) = self.core.read(cx).snap().map_or((None, None), |s| {
            let (list, chosen, active) = (&s.adapter.adapters, &s.settings.adapter_id, s.adapter.active.as_ref());
            (
                sink_adapter_choices(list, chosen, active, &receiving_on, &s.settings.adapter_labels),
                headphones_adapter_name(list, chosen, active, &s.settings.adapter_labels),
            )
        });
        let adapter = adapters.map(|options| {
            let value = sink_adapter_value(&options, &self.adapter);
            let this = cx.weak_entity();
            let choices = options.into_iter().map(|(v, l)| Choice::new(v, l)).collect();
            let select = ui::select("sink-adapter", &value, choices, self.busy, move |id: &String, _, cx| {
                let id = id.clone();
                let _ = this.update(cx, |this, cx| this.set_adapter(id, cx));
            });
            ui::field(t("ui.dev.sink_adapter"), None, None, select, cx)
        });
        let headphones = (!receiving_on.is_empty()).then(|| {
            ui::setting_row(cx)
                .child(div().child(t("ui.dev.sink_adapter_headphones")))
                .child(ui::mono(headphones.unwrap_or_else(|| "\u{2013}".to_string())))
        });
        let section = ui::section(t("ui.dev.sink"), None, cx)
            .child(toggle)
            .children(adapter)
            .children(headphones)
            .child(ui::field(t("ui.mixer.output"), None, None, select, cx))
            .when_some(state.as_ref(), |d, s| {
                d.child(ui::setting_row(cx).child(div().child(Self::status_line(s))))
                    .when(s.relaying, |d| d.child(ui::setting_row(cx).child(div().child(t("ui.dev.sink_relaying")))))
                    .when(s.codec.is_some(), |d| d.child(Self::figures(s, cx)))
            });
        let stopped = state
            .as_ref()
            .and_then(|s| s.output_error.as_ref())
            .map(|_| ui::banner(BannerKind::Warn, Some(t("ui.dev.sink_output_stopped").into()), None, None, None, cx));
        div().flex().flex_col().gap(theme::S4).children(stopped).child(section)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[gpui_kit::test]
    fn the_switch_starts_with_the_output_chosen_and_the_figures_follow_the_core(cx: &mut TestAppContext) {
        let mut s = snapshot();
        s["settings"]["developer_mode"] = json!(true);
        let mut h = Harness::start(cx, s);
        let (w, sink) = h.open_sized(cx, (900., 900.), |window, cx| cx.new(|cx| Sink::new(window, cx)));
        // Off: a choice of output only remembers it
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.set_output("{out-1}".into(), cx)));
        assert!(h.calls("sink.start").is_empty());
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.switch(true, cx)));
        h.settle(cx);
        assert_eq!(h.calls("sink.start").last().unwrap()["output"], "{out-1}");
        // On (the core's state): another output starts it again with that one
        h.edit(cx, |s| {
            s["sink"] = json!({"visible": true, "connected": true, "remote_name": "Phone", "codec": "AAC, 44.1 kHz, stereo",
                "streaming": true, "volume": 50, "kbps": 256, "packets": 120, "lost": 2, "errors": 0, "late": 1,
                "buffer_ms": 150, "output": "{out-1}"})
        });
        let state = cx.read(|cx| sink.read(cx).state(cx)).unwrap();
        assert_eq!(Sink::status_line(&state), "Connected to Phone");
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.set_output(String::new(), cx)));
        h.settle(cx);
        assert_eq!(h.calls("sink.start").last().unwrap()["output"], "");
        assert_eq!(h.calls("sink.start").last().unwrap()["adapter"], "");
        // Another adapter while on: the tool starts again there
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.set_adapter("USB\\B".into(), cx)));
        h.settle(cx);
        assert_eq!(h.calls("sink.start").last().unwrap()["adapter"], "USB\\B");
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.switch(false, cx)));
        h.settle(cx);
        assert_eq!(h.calls("sink.stop").len(), 1);
    }
}
