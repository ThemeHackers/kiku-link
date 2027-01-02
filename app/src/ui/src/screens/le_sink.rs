//! Developer > Tools > LE Audio sink: the PC as a Bluetooth LE Audio speaker
//! for a phone or another LE Audio source (le_sink.start / le_sink.stop; the
//! core's crate::le_sink). One switch turns it on, the output it plays to,
//! what is connected and the stream's figures (Snapshot.le_sink, about once
//! a second while on).

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AsyncApp, Context, Div, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    WeakEntity, Window, div,
};
use ipc::{AudioDevice, LeSinkState, Method};
use ui_model::i18n::t;

use crate::app;
use crate::core::Core;
use crate::theme;
use crate::ui::{self, BannerKind, Choice};

pub struct LeSink {
    core: Entity<Core>,
    outputs: Vec<AudioDevice>,
    /// The output chosen ("" the default one)
    output: String,
    /// A start or stop is under way
    busy: bool,
    /// The last start failed
    failed: bool,
}

impl LeSink {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> LeSink {
        let core = app::core(cx);
        cx.observe(&core, |_, _, cx| cx.notify()).detach();
        let output = core.read(cx).snap().and_then(|s| s.le_sink.clone()).map(|s| s.output).unwrap_or_default();
        let this = LeSink { core, outputs: Vec::new(), output, busy: false, failed: false };
        let task = app::request::<Vec<AudioDevice>>(Method::AudioDevices, cx);
        cx.spawn(async move |this: WeakEntity<LeSink>, cx: &mut AsyncApp| {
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

    fn state(&self, cx: &App) -> Option<LeSinkState> {
        self.core.read(cx).snap().and_then(|s| s.le_sink.clone())
    }

    /// le_sink.start with the chosen output (also to change it while on), or
    /// le_sink.stop
    fn switch(&mut self, on: bool, cx: &mut Context<Self>) {
        self.busy = true;
        self.failed = false;
        cx.notify();
        let method = if on { Method::LeSinkStart { output: self.output.clone() } } else { Method::LeSinkStop };
        let task = app::request::<serde_json::Value>(method, cx);
        cx.spawn(async move |this: WeakEntity<LeSink>, cx: &mut AsyncApp| {
            let ok = task.await.is_ok();
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.failed = on && !ok;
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

    fn status_line(s: &LeSinkState) -> String {
        match (s.connected, s.streaming) {
            (false, _) => t("ui.dev.sink_waiting"),
            (true, false) => t("ui.dev.sink_connected_unnamed"),
            (true, true) => t("ui.dev.le_sink_streaming"),
        }
    }

    /// The stream's figures: lines of the card itself
    fn figures(s: &LeSinkState, cx: &App) -> Vec<Div> {
        let dash = || "\u{2013}".to_string();
        let rows: Vec<(String, String)> = vec![
            (t("ui.dev.measure_sum_codec"), s.codec.clone().unwrap_or_else(dash)),
            (t("ui.diag.mic_received"), s.packets.to_string()),
            (t("ui.dev.le_sink_frames"), s.frames.to_string()),
            (t("ui.dev.le_sink_dropped"), s.dropped.to_string()),
            (t("ui.dev.le_sink_concealed"), s.concealed.to_string()),
            (t("ui.dev.sink_errors"), s.errors.to_string()),
        ];
        rows.into_iter()
            .map(|(label, value)| ui::setting_row(cx).child(div().child(label)).child(ui::mono(value)))
            .collect()
    }
}

impl Render for LeSink {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state(cx);
        let on = state.is_some();
        let this = cx.weak_entity();
        let toggle = ui::toggle(
            "le-sink-on",
            t("ui.dev.sink_on"),
            Some(SharedString::from(t("ui.dev.le_sink_on_hint"))),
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
        let select = ui::select("le-sink-output", &self.output, choices, self.busy, move |id: &String, _, cx| {
            let id = id.clone();
            let _ = this.update(cx, |this, cx| this.set_output(id, cx));
        });
        let section = ui::section(t("ui.dev.le_sink"), None, cx)
            .child(toggle)
            .child(ui::field(t("ui.mixer.output"), None, None, select, cx))
            .when_some(state.as_ref(), |d, s| {
                d.child(ui::setting_row(cx).child(div().child(Self::status_line(s))))
                    .when(s.codec.is_some(), |d| d.children(Self::figures(s, cx)))
            });
        let failed = self
            .failed
            .then(|| ui::banner(BannerKind::Warn, Some(t("ui.dev.le_sink_error").into()), None, None, None, cx));
        div().flex().flex_col().gap(theme::S4).children(failed).child(section)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[gpui_kit::test]
    fn the_switch_starts_with_the_output_chosen_and_follows_the_core(cx: &mut TestAppContext) {
        let mut s = snapshot();
        s["settings"]["developer_mode"] = json!(true);
        let mut h = Harness::start(cx, s);
        let (w, sink) = h.open_sized(cx, (900., 900.), |window, cx| cx.new(|cx| LeSink::new(window, cx)));
        // Off: a choice of output only remembers it
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.set_output("{out-1}".into(), cx)));
        assert!(h.calls("le_sink.start").is_empty());
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.switch(true, cx)));
        h.settle(cx);
        assert_eq!(h.calls("le_sink.start").last().unwrap()["output"], "{out-1}");
        // On (the core's state): another output starts it again with that one
        h.edit(cx, |s| {
            s["le_sink"] = json!({"visible": true, "connected": true, "streaming": true,
                "codec": "LC3 48 kHz, 10 ms, 1 stream(s)", "sample_rate": 48000, "frame_us": 10000, "streams": 1,
                "packets": 100, "bytes": 20000, "dropped": 0, "frames": 98, "concealed": 0, "errors": 0,
                "output": "{out-1}"})
        });
        let state = cx.read(|cx| sink.read(cx).state(cx)).unwrap();
        assert_eq!(LeSink::status_line(&state), "Receiving audio");
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.set_output(String::new(), cx)));
        h.settle(cx);
        assert_eq!(h.calls("le_sink.start").last().unwrap()["output"], "");
        h.on(cx, w, |_, cx| sink.update(cx, |s, cx| s.switch(false, cx)));
        h.settle(cx);
        assert_eq!(h.calls("le_sink.stop").len(), 1);
    }
}
