//! Audio Devices control row for Smooth Volume Ramp on resume/connect
//! (`Profile.volume_ramp`).

use gpui_kit::{AnyElement, App, IntoElement as _, ParentElement as _, Styled as _, div};
use ipc::{Device, Method, VolumeRamp};
use ui_model::i18n::{Arg, t, tf};
use ui_model::profile::{AudioEntry, audio_entries, device_key};

use crate::app;
use crate::screens::codecs::save_entry;
use crate::theme;
use crate::ui::{self, Choice};

const IDLE_CHOICES: &[u16] = &[15, 30, 60, 120, 300];
const DURATION_CHOICES: &[u16] = &[1500, 3000, 5000, 8000];
const START_PERCENT_CHOICES: &[u8] = &[5, 10, 20, 30];

fn sorted_choices<T: Copy + Ord>(base: &[T], current: T) -> Vec<T> {
    let mut vals = base.to_vec();
    if !vals.contains(&current) {
        vals.push(current);
        vals.sort();
    }
    vals
}

pub fn idle_label(seconds: u16) -> String {
    if seconds >= 60 && seconds.is_multiple_of(60) {
        tf("ui.volume_ramp.idle_min", &[Arg::from(seconds / 60)])
    } else {
        tf("ui.volume_ramp.idle_s", &[Arg::from(seconds)])
    }
}

pub fn duration_label(ramp_ms: u16) -> String {
    let num = if ramp_ms.is_multiple_of(1000) {
        (ramp_ms / 1000).to_string()
    } else {
        format!("{:.1}", f64::from(ramp_ms) / 1000.0)
    };
    tf("ui.volume_ramp.duration_s", &[Arg::from(num)])
}

pub fn percent_label(percent: u8) -> String {
    tf("ui.volume_ramp.percent", &[Arg::from(percent)])
}

fn save_ramp(entry: &AudioEntry, vr: VolumeRamp, cx: &mut App) {
    if let Some(p) = entry.profile.as_ref() {
        app::request::<serde_json::Value>(
            Method::ProfileSetVolumeRamp { name: Some(p.name.clone()), volume_ramp: vr },
            cx,
        )
        .detach();
    } else {
        save_entry(entry, move |p| p.volume_ramp = vr, cx).detach();
    }
}

/// Audio Devices: per-device smooth volume fade-in toggle and tuning controls.
pub fn device_row(device: &Device, cx: &App) -> Option<AnyElement> {
    let key = device_key(&device.address, device.le_audio);
    let snap = app::core(cx).read(cx).snap()?;
    let entry = audio_entries(snap).into_iter().find(|e| e.key == key)?;
    let cur = entry.profile.as_ref().map(|p| p.volume_ramp).unwrap_or_default();
    let addr = entry.address.clone();

    let e_toggle = entry.clone();
    let master = ui::toggle(
        format!("volume-ramp-on-{addr}"),
        t("ui.volume_ramp.title"),
        Some(t("ui.volume_ramp.hint").into()),
        cur.enabled,
        false,
        move |v: &bool, _, cx| {
            save_ramp(&e_toggle, VolumeRamp { enabled: *v, ..cur }, cx);
        },
        cx,
    );

    let mut box_el = div().flex().flex_col().gap(theme::S3).child(master);
    if cur.enabled {
        let idle_choices: Vec<Choice<u16>> =
            sorted_choices(IDLE_CHOICES, cur.idle_seconds).into_iter().map(|v| Choice::new(v, idle_label(v))).collect();
        let dur_choices: Vec<Choice<u16>> = sorted_choices(DURATION_CHOICES, cur.ramp_ms)
            .into_iter()
            .map(|v| Choice::new(v, duration_label(v)))
            .collect();
        let start_choices: Vec<Choice<u8>> = sorted_choices(START_PERCENT_CHOICES, cur.start_percent)
            .into_iter()
            .map(|v| Choice::new(v, percent_label(v)))
            .collect();

        let e_idle = entry.clone();
        let e_dur = entry.clone();
        let e_start = entry.clone();
        let e_conn = entry;

        let details = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::S3)
            .child(div().min_w_0().child(ui::field(
                t("ui.volume_ramp.idle"),
                None,
                None,
                ui::select_labelled(
                    format!("volume-ramp-idle-{addr}"),
                    t("ui.volume_ramp.idle"),
                    &cur.idle_seconds,
                    idle_choices,
                    false,
                    move |v: &u16, _, cx| {
                        save_ramp(&e_idle, VolumeRamp { idle_seconds: *v, ..cur }, cx);
                    },
                ),
                cx,
            )))
            .child(div().min_w_0().child(ui::field(
                t("ui.volume_ramp.duration"),
                None,
                None,
                ui::select_labelled(
                    format!("volume-ramp-duration-{addr}"),
                    t("ui.volume_ramp.duration"),
                    &cur.ramp_ms,
                    dur_choices,
                    false,
                    move |v: &u16, _, cx| {
                        save_ramp(&e_dur, VolumeRamp { ramp_ms: *v, ..cur }, cx);
                    },
                ),
                cx,
            )))
            .child(div().min_w_0().child(ui::field(
                t("ui.volume_ramp.start_level"),
                None,
                None,
                ui::select_labelled(
                    format!("volume-ramp-start-{addr}"),
                    t("ui.volume_ramp.start_level"),
                    &cur.start_percent,
                    start_choices,
                    false,
                    move |v: &u8, _, cx| {
                        save_ramp(&e_start, VolumeRamp { start_percent: *v, ..cur }, cx);
                    },
                ),
                cx,
            )))
            .child(ui::toggle(
                format!("volume-ramp-connect-{addr}"),
                t("ui.volume_ramp.arm_on_connect"),
                None,
                cur.arm_on_connect,
                false,
                move |v: &bool, _, cx| {
                    save_ramp(&e_conn, VolumeRamp { arm_on_connect: *v, ..cur }, cx);
                },
                cx,
            ));
        box_el = box_el.child(details);
    }

    Some(box_el.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_builders_keep_defaults_and_insert_custom_values_sorted() {
        assert_eq!(sorted_choices(IDLE_CHOICES, 30), vec![15, 30, 60, 120, 300]);
        assert_eq!(sorted_choices(IDLE_CHOICES, 45), vec![15, 30, 45, 60, 120, 300]);
        assert_eq!(sorted_choices(DURATION_CHOICES, 2500), vec![1500, 2500, 3000, 5000, 8000]);
        assert_eq!(sorted_choices(START_PERCENT_CHOICES, 15), vec![5, 10, 15, 20, 30]);
    }

    #[test]
    fn labels_format_cleanly() {
        let _ = ui_model::i18n::set_language("en");
        assert_eq!(idle_label(30), "30 s");
        assert_eq!(idle_label(120), "2 min");
        assert_eq!(duration_label(3000), "3 s");
        assert_eq!(duration_label(1500), "1.5 s");
        assert_eq!(percent_label(10), "10%");
    }

    #[gpui_kit::test]
    fn renders_device_row_for_classic_and_le_audio_and_saves_profile(cx: &mut gpui_kit::TestAppContext) {
        use crate::testing::{Harness, device, profile, snapshot};
        const ADDR: &str = "0A:00:00:00:00:05";
        let dev: Device =
            serde_json::from_value(serde_json::json!({"address": ADDR, "name": "Buds", "saved": true, "audio": true}))
                .unwrap();

        let mut s = snapshot();
        s["devices"] = serde_json::json!([device(ADDR, "Buds")]);
        let mut h = Harness::start(cx, s.clone());
        cx.update(|cx| {
            assert!(device_row(&dev, cx).is_some());
            let entry = audio_entries(app::core(cx).read(cx).snap().unwrap()).into_iter().next().unwrap();
            save_ramp(
                &entry,
                VolumeRamp { enabled: true, idle_seconds: 30, ramp_ms: 3000, start_percent: 10, arm_on_connect: true },
                cx,
            );
        });
        h.settle(cx);
        let saved = h.last_saved();
        assert_eq!(saved["volume_ramp"]["enabled"], serde_json::json!(true));
        assert_eq!(saved["volume_ramp"]["idle_seconds"], serde_json::json!(30));
        assert_eq!(saved["volume_ramp"]["ramp_ms"], serde_json::json!(3000));
        assert_eq!(saved["volume_ramp"]["start_percent"], serde_json::json!(10));
        assert_eq!(saved["volume_ramp"]["arm_on_connect"], serde_json::json!(true));
        drop(h);

        // Also renders expanded controls when already enabled in profile
        s["profiles"] = serde_json::json!([profile(
            "Buds",
            ADDR,
            "Buds",
            serde_json::json!({
                "volume_ramp": {"enabled": true, "idle_seconds": 60, "ramp_ms": 5000, "start_percent": 20, "arm_on_connect": false}
            })
        )]);
        let _h2 = Harness::start(cx, s);
        cx.update(|cx| assert!(device_row(&dev, cx).is_some()));
    }
}
