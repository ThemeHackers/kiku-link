//! Audio Devices: what holds for every audio device (Windows Volume Sync, the
//! buttons, the remembered volume: one switch each, issue #86), then the
//! headphones and speakers KikuLink knows, each with its own settings (capture
//! source, default output switching), and a card to add one: scan for new
//! ones or type an address. Profiles then pick from this list.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollAnchor, ScrollHandle, Styled as _, WeakEntity, Window, div,
};
use ipc::{AudioDevice, Method, Settings};
use ui_model::i18n::t;

use crate::app;
use crate::core::Core;
use crate::theme::{self, ActivePalette as _};
use crate::ui::cable_notes::cable_notes;
use crate::ui::codec_dev::SettingsTab;
use crate::ui::device_picker::{DevicePicker, DevicePickerProps};
use crate::ui::{self, ButtonKind, IconName, icon};

pub struct Devices {
    core: Entity<Core>,
    /// Windows' outputs, for the cables it lacks (installed meanwhile: read
    /// again when the window comes back)
    devices: Option<Vec<AudioDevice>>,
    audio_key: String,
    picker: Entity<DevicePicker>,
    /// The page's scrolling: the picker scrolls it once to the device in
    /// use, else the one used last
    scroll: ScrollHandle,
    /// Adding devices, shown in a dialog
    add: Entity<AddDevices>,
    /// The tab of the card for every audio device (Settings outside
    /// developer mode, whatever this says)
    tab: SettingsTab,
}

/// The card to add devices of [`Devices`]' picker, drawn apart from its list
struct AddDevices {
    picker: Entity<DevicePicker>,
}

impl AddDevices {
    fn new(picker: Entity<DevicePicker>, cx: &mut Context<Self>) -> AddDevices {
        cx.observe(&picker, |_, _, cx| cx.notify()).detach();
        AddDevices { picker }
    }
}

impl Render for AddDevices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snap) = app::core(cx).read(cx).snap().cloned() else { return div() };
        self.picker.update(cx, |p, cx| p.add_card(&snap, window, cx))
    }
}

impl Devices {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Devices {
        let core = app::core(cx);
        let audio_key = ui::audio_devices_key(core.read(cx).snap());
        cx.observe(&core, |this: &mut Self, core, cx| {
            let key = ui::audio_devices_key(core.read(cx).snap());
            if key != this.audio_key {
                this.audio_key = key;
                this.load(cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.load(cx);
            }
        })
        .detach();
        // "Add device" on another screen leads here with the dialog open:
        // asked for before this screen was made, or while it shows
        cx.observe_in(&app::state(cx), window, |this, _, window, cx| this.open_asked_add(window, cx)).detach();
        let me = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = me.update(cx, |this, cx| this.open_asked_add(window, cx));
        });
        let props = DevicePickerProps { manage: true, settings: true, add_apart: true, ..Default::default() };
        let scroll = ScrollHandle::new();
        let anchor = ScrollAnchor::for_handle(scroll.clone());
        let picker = cx.new(|cx| {
            let mut p = DevicePicker::new(props, window, cx);
            p.scroll_to_focus(anchor);
            p
        });
        let add = cx.new(|cx| AddDevices::new(picker.clone(), cx));
        let mut this = Devices { core, devices: None, audio_key, picker, scroll, add, tab: SettingsTab::default() };
        this.load(cx);
        this
    }

    /// Shows `tab` of the card for every audio device
    pub fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    /// Scanning for devices and adding one, in a dialog; closed, a scan
    /// still running stops (as the picker's Stop does)
    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let add = self.add.clone();
        let picker = self.picker.downgrade();
        ui::dialog::ask(
            ui::dialog::Question::new(t("ui.devices.add_title")).on_cancel(move |_, cx| {
                let _ = picker.update(cx, |p, cx| p.stop_scanning(cx));
            }),
            move |_, _| add.clone().into_any_element(),
            |_, _| {},
            window,
            cx,
        );
    }

    fn open_asked_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if app::state(cx).update(cx, |s, _| s.take_add_device()) {
            self.open_add(window, cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<Vec<AudioDevice>>(Method::AudioDevices, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Ok(list) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.devices = Some(list);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

/// The choices for the output that plays when the headphones disconnect:
/// none, the saved device even while it is missing (named), then every output
fn fallback_output_choices(
    fallback_id: &str,
    fallback_name: &str,
    outputs: Option<&[(String, String)]>,
) -> Vec<ui::Choice<String>> {
    let mut fallback_choices = vec![ui::Choice::new(String::new(), t("ui.devices.fallback_none"))];
    let list = outputs.unwrap_or(&[]);
    if !fallback_id.is_empty() && !list.iter().any(|(id, _)| id == fallback_id) {
        let name = if fallback_name.is_empty() { fallback_id.to_string() } else { fallback_name.to_string() };
        let label = if outputs.is_some() { ui_model::t!("capture.volume_sync_missing", &name) } else { name };
        fallback_choices.push(ui::Choice::new(fallback_id.to_string(), label));
    }
    fallback_choices.extend(list.iter().map(|(id, name)| ui::Choice::new(id.clone(), name.clone())));
    fallback_choices
}

/// The settings shared by every audio device (Settings, saved at once; a
/// Volume Sync or output mute change starts the profile in use again in the
/// core). Developer mode adds a Developer tab: reconnecting headphones out of
/// range.
fn all_devices(
    s: &Settings,
    tab: SettingsTab,
    on_select: impl Fn(SettingsTab, &mut Window, &mut gpui_kit::App) + 'static,
    devices: Option<&[AudioDevice]>,
    cx: &gpui_kit::App,
) -> gpui_kit::Div {
    let p = *cx.palette();
    let tab = if s.developer_mode { tab } else { SettingsTab::Settings };
    let names: Vec<(String, String)> =
        devices.unwrap_or_default().iter().map(|d| (d.id.clone(), d.name.clone())).collect();
    let fallback_choices =
        fallback_output_choices(&s.fallback_output_id, &s.fallback_output_name, devices.map(|_| names.as_slice()));
    ui::card(cx)
        .child(
            div()
                .text_size(theme::FS_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_2)
                .child(t("ui.devices.all_title")),
        )
        .when(s.developer_mode, |d| d.child(tabs(tab, on_select)))
        .map(|d| {
            let rows: Vec<gpui_kit::Div> = match tab {
                SettingsTab::Settings => all_settings(s, names, fallback_choices, cx),
                SettingsTab::Developer => away_reconnect(s, cx).into(),
            };
            // Under the tabs' own line: no second line above the first row
            let tabs = s.developer_mode;
            d.children(rows.into_iter().enumerate().map(|(i, r)| if tabs && i == 0 { ui::first_row(r) } else { r }))
        })
}

/// The Settings and Developer tabs over [`all_devices`]' rows
fn tabs(
    current: SettingsTab,
    on_select: impl Fn(SettingsTab, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    let bar = TabBar::new("devices-tab-bar")
        .underline()
        .selected_index(usize::from(current == SettingsTab::Developer))
        .child(Tab::new().label(t("ui.nav.settings")))
        .child(Tab::new().label(t("ui.nav.developer")))
        .on_click(move |i: &usize, window, cx| {
            on_select(if *i == 1 { SettingsTab::Developer } else { SettingsTab::Settings }, window, cx);
        });
    div().id("devices-settings-tabs").test_support().child(bar)
}

/// The Settings tab, everyone's: the volume indicator under Volume Sync,
/// which it needs
fn all_settings(
    s: &Settings,
    names: Vec<(String, String)>,
    fallback_choices: Vec<ui::Choice<String>>,
    cx: &gpui_kit::App,
) -> Vec<gpui_kit::Div> {
    let offers = crate::host::offers(cx);
    let p = *cx.palette();
    let rows = [
        (
            offers.volume_sync,
            ui::toggle(
                "volume-sync",
                t("capture.volume_sync"),
                None,
                s.volume_sync,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.volume_sync = v, cx);
                },
                cx,
            ),
        ),
        (
            offers.volume_indicator,
            ui::indented(
                "volume-indicator-row",
                ui::toggle(
                    "volume-indicator",
                    t("capture.volume_indicator"),
                    None,
                    s.volume_sync && s.volume_indicator,
                    !s.volume_sync,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.volume_indicator = v, cx);
                    },
                    cx,
                ),
            ),
        ),
        (
            true,
            ui::field(
                t("ui.dev.auracast_volume_limit"),
                None,
                None,
                crate::ui::stream::volume_limit("volume-limit", s, false),
                cx,
            ),
        ),
        (
            offers.calls_output,
            ui::toggle(
                "switch-calls-output",
                t("capture.switch_calls_output"),
                None,
                s.switch_calls_output,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.switch_calls_output = v, cx);
                },
                cx,
            ),
        ),
        (
            offers.media_keys || offers.media_keys_feature && ui_model::view::developer::media_keys(s),
            ui::toggle(
                "media-keys",
                t("settings.media_keys"),
                None,
                s.media_keys,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.media_keys = v, cx);
                },
                cx,
            ),
        ),
        (
            true,
            ui::toggle(
                "auto-connect-paired",
                t("ui.devices.auto_connect_paired"),
                Some(t("ui.devices.auto_connect_paired_hint").into()),
                s.auto_connect_paired,
                !s.auto_reconnect,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.auto_connect_paired = v, cx);
                },
                cx,
            ),
        ),
        (
            true,
            div()
                .flex()
                .flex_col()
                .gap(theme::S2)
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t("ui.devices.fallback_output")))
                .child(ui::select_labelled(
                    "fallback-output",
                    t("ui.devices.fallback_output"),
                    &s.fallback_output_id,
                    fallback_choices,
                    false,
                    move |id: &String, _, cx| {
                        let id = id.clone();
                        let name = names.iter().find(|(i, _)| i == &id).map(|(_, n)| n.clone()).unwrap_or_default();
                        app::save_settings(
                            move |s| {
                                s.fallback_output_id = id.clone();
                                s.fallback_output_name = name.clone();
                            },
                            cx,
                        );
                    },
                ))
                .child(
                    div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t("ui.devices.fallback_output_hint")),
                ),
        ),
        (
            true,
            ui::toggle(
                "auto-reconnect",
                t("settings.auto_reconnect"),
                None,
                s.auto_reconnect,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.auto_reconnect = v, cx);
                },
                cx,
            ),
        ),
        (
            true,
            ui::toggle(
                "connect-at-startup",
                t("settings.connect_at_startup"),
                None,
                s.connect_at_startup,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.connect_at_startup = v, cx);
                },
                cx,
            ),
        ),
    ];
    rows.into_iter().filter_map(|(offered, row)| offered.then_some(row)).collect()
}

/// The Developer tab: the pages for headphones out of range after the quick
/// attempts (everyone else gets about 9 minutes of them, as the core keeps);
/// how often and how many times under the mode they belong to
fn away_reconnect(s: &Settings, cx: &gpui_kit::App) -> [gpui_kit::Div; 4] {
    let off = !s.auto_reconnect;
    let mode = s.away_reconnect_mode.clone();
    let modes = [
        ("repeat", "settings.away_reconnect_repeat"),
        ("unlimited", "settings.away_reconnect_unlimited"),
        ("off", "settings.away_reconnect_off"),
    ]
    .into_iter()
    .map(|(v, key)| ui::Choice::new(v.to_string(), t(key)))
    .collect();
    let minutes = [1u32, 2, 3, 5, 10, 15, 30, 60]
        .into_iter()
        .map(|m| ui::Choice::new(m, ui_model::t!("settings.away_reconnect_minutes_n", m)))
        .collect();
    let counts = [3u32, 5, 10, 20, 30, 60].into_iter().map(|n| ui::Choice::new(n, n.to_string())).collect();
    [
        ui::field(
            t("settings.away_reconnect"),
            None,
            None,
            ui::select_labelled(
                "away-reconnect",
                t("settings.away_reconnect"),
                &mode,
                modes,
                off,
                |v: &String, _, cx| {
                    let v = v.clone();
                    app::save_settings(move |s| s.away_reconnect_mode = v, cx);
                },
            ),
            cx,
        ),
        ui::indented(
            "away-reconnect-minutes-row",
            ui::field(
                t("settings.away_reconnect_interval"),
                None,
                None,
                ui::select_labelled(
                    "away-reconnect-minutes",
                    t("settings.away_reconnect_interval"),
                    &s.away_reconnect_minutes,
                    minutes,
                    off || mode == "off",
                    |v: &u32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.away_reconnect_minutes = v, cx);
                    },
                ),
                cx,
            ),
        ),
        ui::indented(
            "away-reconnect-count-row",
            ui::field(
                t("settings.away_reconnect_count"),
                None,
                None,
                ui::select_labelled(
                    "away-reconnect-count",
                    t("settings.away_reconnect_count"),
                    &s.away_reconnect_count,
                    counts,
                    off || mode != "repeat",
                    |v: &u32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.away_reconnect_count = v, cx);
                    },
                ),
                cx,
            ),
        ),
        // Recovery for a stuck LE device: briefly reset it over classic, then
        // retry LE (a developer-mode toggle; defaults on).
        ui::toggle(
            "le-relink-via-classic",
            t("settings.le_relink_via_classic"),
            Some(t("settings.le_relink_via_classic_hint").into()),
            s.le_relink_via_classic,
            false,
            |v, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.le_relink_via_classic = v, cx);
            },
            cx,
        ),
    ]
}

impl Render for Devices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = self.core.read(cx).snap().map(|s| s.settings.clone()) else {
            return div().into_any_element();
        };
        let weak = cx.entity().downgrade();
        let me = weak.clone();
        ui::page("devices", t("ui.nav.devices"))
            .scroll(self.scroll.clone())
            .child(cable_notes(self.devices.as_deref(), move |cx| {
                let _ = weak.update(cx, |this, cx| this.load(cx));
            }))
            .child(all_devices(
                &settings,
                self.tab,
                move |tab, _, cx| {
                    let _ = me.update(cx, |this, cx| this.select_tab(tab, cx));
                },
                self.devices.as_deref(),
                cx,
            ))
            .child(self.picker.clone())
            // The page's width, its text in the middle
            .child(
                ui::button("devices-add", t("ui.home.add_device"), ButtonKind::Default)
                    .icon(icon(IconName::Add))
                    .w_full()
                    .h(gpui_kit::px(40.))
                    .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
mod fallback_tests {
    use super::*;

    #[test]
    fn fallback_output_choices_preserves_missing_device_name() {
        // While audio devices are still loading, show saved name without "(not connected)"
        let loading = fallback_output_choices("{missing}", "USB Speakers", None);
        assert_eq!(loading.len(), 2);
        assert_eq!(loading[1].value, "{missing}");
        assert_eq!(loading[1].label, "USB Speakers");

        // Once loaded and absent, mark as not connected
        let outputs = [("{spk}".into(), "Realtek".into())];
        let loaded = fallback_output_choices("{missing}", "USB Speakers", Some(&outputs));
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[1].value, "{missing}");
        assert_eq!(loaded[1].label, "USB Speakers (not connected)");
        assert_eq!(loaded[2].value, "{spk}");
    }
}
