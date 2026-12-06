//! A codec's own developer overrides, in a tab of its settings on Codecs
//! (developer mode): AAC's encoder switches, LDAC's and LHDC V5's ABR, LE
//! Audio's presets. Overrides every codec takes stay on Developer > Codecs.
//! While one is set, the codec's settings button and its Developer tab
//! show it in the warning colour.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, Window,
    div, px,
};
use ipc::Settings;
use ui_model::i18n::t;
use ui_model::le_presets;
use ui_model::view::developer::{CodecOverrides, MEDIA_PRESETS, MIC_PRESETS, codec_overridden, codec_overrides};

use super::Choice;
use crate::app;
use crate::theme::{self, ActivePalette as _};

/// The tabs of a codec's settings dialog
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Settings,
    Developer,
}

/// The codec's settings have a Developer tab: developer mode, and the
/// codec has overrides of its own
pub fn has_tab(card: &str, s: &Settings) -> bool {
    s.developer_mode && codec_overrides(card).is_some()
}

/// The tabs over the settings of `card` (None: no Developer tab). The
/// Developer tab's name is in the warning colour, with a dot, while one of
/// its overrides is set.
pub fn tabs(
    card: &str,
    current: SettingsTab,
    s: &Settings,
    on_select: impl Fn(SettingsTab, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    if !has_tab(card, s) {
        return None;
    }
    let warn = cx.palette().warn_text;
    let set = codec_overridden(card, s);
    let name = t("ui.nav.developer");
    let developer = if set {
        Tab::new()
            .aria_label(name.clone())
            .child(div().text_color(warn).child(name))
            .suffix(div().size(px(6.)).rounded_full().bg(warn).ml(theme::S1))
    } else {
        Tab::new().label(name)
    };
    let index = usize::from(current == SettingsTab::Developer);
    let bar = TabBar::new("codec-tab-bar")
        .underline()
        .selected_index(index)
        .child(Tab::new().label(t("ui.nav.settings")))
        .child(developer)
        .on_click(move |i: &usize, window, cx| {
            on_select(if *i == 1 { SettingsTab::Developer } else { SettingsTab::Settings }, window, cx);
        });
    Some(div().id("codec-settings-tabs").test_support().child(bar).into_any_element())
}

/// An LC3 preset as a list shows it: "48 kHz · 10 ms · 96 kbps · music
/// (48_4_1)"
pub fn preset_label(name: &str) -> String {
    match le_presets::find(name) {
        Some(p) => format!("{} \u{b7} {} ({name})", p.label(), t(p.kind_key())),
        None => name.to_owned(),
    }
}

/// A switch saved straight into the settings
fn toggle(id: &'static str, key: &str, hint: Option<&str>, value: bool, set: fn(&mut Settings, bool), cx: &App) -> Div {
    super::toggle(
        id,
        t(key),
        hint.map(|h| t(h).into()),
        value,
        false,
        move |v, _, cx| {
            let v = *v;
            app::save_settings(move |s| set(s, v), cx);
        },
        cx,
    )
}

/// The Developer tab of `card`'s settings. `aac_bitrate`: AAC's bit rate
/// field, kept by the dialog so what is typed stays.
pub fn panel(card: &str, s: &Settings, aac_bitrate: Option<&Entity<InputState>>, cx: &App) -> Div {
    let (o, d) = (&s.dev_overrides, &s.dev_debug);
    let body = div().flex().flex_col().gap(theme::S3).child(super::hint(t("ui.codecs.dev_hint"), cx));
    match codec_overrides(card) {
        Some(CodecOverrides::Aac) => body
            .child(toggle(
                "dev-aac-latm-v0",
                "ui.dev.aac_latm_v0",
                Some("ui.dev.aac_latm_v0_hint"),
                o.aac_latm_v0,
                |s, v| s.dev_overrides.aac_latm_v0 = v,
                cx,
            ))
            .child(toggle(
                "dev-aac-config-bitrate0",
                "ui.dev.aac_config_bitrate0",
                Some("ui.dev.aac_config_bitrate0_hint"),
                o.aac_config_bitrate0,
                |s, v| s.dev_overrides.aac_config_bitrate0 = v,
                cx,
            ))
            .when_some(aac_bitrate, |d, input| {
                d.child(super::field(
                    t("ui.dev.aac_bitrate"),
                    Some(t("ui.dev.aac_bitrate_hint").into()),
                    None,
                    div().w(px(140.)).child(Input::new(input).aria_label(t("ui.dev.aac_bitrate"))),
                    cx,
                ))
            })
            .child(toggle(
                "dev-aac-no-peak",
                "ui.dev.aac_no_peak",
                None,
                o.aac_no_peak,
                |s, v| s.dev_overrides.aac_no_peak = v,
                cx,
            ))
            .child(toggle(
                "dev-aac-no-afterburner",
                "ui.dev.aac_no_afterburner",
                None,
                o.aac_no_afterburner,
                |s, v| s.dev_overrides.aac_no_afterburner = v,
                cx,
            )),
        Some(CodecOverrides::Abr) => body.child(toggle(
            "dev-abr-extended",
            "ui.dev.abr_extended",
            Some("ui.dev.abr_extended_hint"),
            o.abr_extended,
            |s, v| s.dev_overrides.abr_extended = v,
            cx,
        )),
        Some(CodecOverrides::Le) => {
            let presets = |names: &[&str]| -> Vec<Choice<String>> {
                std::iter::once(Choice::new(String::new(), t("codec.auto")))
                    .chain(names.iter().map(|n| Choice::new((*n).to_owned(), preset_label(n))))
                    .collect()
            };
            let select = |id: &'static str, key: &str, value: &str, names: &[&str], set: fn(&mut Settings, String)| {
                super::field(
                    t(key),
                    None,
                    None,
                    super::select_labelled(
                        id,
                        t(key),
                        &value.to_owned(),
                        presets(names),
                        false,
                        move |v: &String, _, cx| {
                            let v = v.clone();
                            app::save_settings(move |s| set(s, v), cx);
                        },
                    ),
                    cx,
                )
            };
            body.child(super::hint(t("ui.codecs.dev_le_hint"), cx))
                .child(select(
                    "dev-le-media-preset",
                    "ui.dev.le_media_preset",
                    &d.le_media_preset,
                    &MEDIA_PRESETS,
                    |s, v| {
                        s.dev_debug.le_media_preset = v;
                    },
                ))
                .child(select("dev-le-mic-preset", "ui.dev.le_mic_preset", &d.le_mic_preset, &MIC_PRESETS, |s, v| {
                    s.dev_debug.le_mic_preset = v;
                }))
                // Both presets: the media one with the Game context next to
                // the microphone's (issue #743)
                .child(super::toggle(
                    "dev-le-game-context",
                    t("ui.dev.le_game_context"),
                    Some(t("ui.dev.le_game_context_hint").into()),
                    d.le_game_context,
                    d.le_media_preset.trim().is_empty() || d.le_mic_preset.trim().is_empty(),
                    |v: &bool, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.dev_debug.le_game_context = v, cx);
                    },
                    cx,
                ))
        }
        None => body,
    }
}
