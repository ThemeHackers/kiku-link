//! Stereo L/R channel balance, mono downmix, and channel swap per device
//! (`Profile.channel_balance`). Applied live on the active stream.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, IntoElement as _, ParentElement as _, Styled as _, div};
use ipc::{ChannelBalance, Device, Method};
use ui_model::i18n::t;
use ui_model::profile::{AudioEntry, audio_entries, device_key};

use crate::app;
use crate::screens::codecs::save_entry;
use crate::theme;
use crate::ui::{self, Choice};

const PAN_STEPS: &[i8] = &[-100, -50, -25, 0, 25, 50, 100];

fn pan_label(v: i8) -> String {
    match v.cmp(&0) {
        std::cmp::Ordering::Less => format!("L {}%", v.unsigned_abs()),
        std::cmp::Ordering::Equal => t("ui.balance.center"),
        std::cmp::Ordering::Greater => format!("R {v}%"),
    }
}

fn save_balance(entry: &AudioEntry, bal: ChannelBalance, cx: &mut App) {
    if let Some(p) = entry.profile.as_ref() {
        app::request::<serde_json::Value>(
            Method::ProfileSetChannelBalance { name: Some(p.name.clone()), channel_balance: bal },
            cx,
        )
        .detach();
    } else {
        save_entry(entry, move |p| p.channel_balance = bal, cx).detach();
    }
}

fn pan_steps_for(current: i8) -> Vec<i8> {
    let mut vals: Vec<i8> = PAN_STEPS.to_vec();
    if !vals.contains(&current) {
        vals.push(current);
        vals.sort();
    }
    vals
}

/// Audio Devices: L/R balance, mono downmix, and L/R swap row for `device`.
pub fn device_row(device: &Device, cx: &App) -> Option<AnyElement> {
    let key = device_key(&device.address, device.le_audio);
    let snap = app::core(cx).read(cx).snap()?;
    let entry = audio_entries(snap).into_iter().find(|e| e.key == key)?;
    let cur = entry.profile.as_ref().map(|p| p.channel_balance).unwrap_or_default();
    let choices: Vec<Choice<i8>> =
        pan_steps_for(cur.balance).into_iter().map(|v| Choice::new(v, pan_label(v))).collect();
    let addr = entry.address.clone();
    let e_pan = entry.clone();
    let e_mono = entry.clone();
    let e_swap = entry.clone();
    let e_reset = entry.clone();

    let el = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::S3)
        .child(div().min_w_0().child(ui::field(
            t("ui.balance.title"),
            None,
            None,
            ui::select_labelled(
                format!("balance-pan-{addr}"),
                t("ui.balance.title"),
                &cur.balance,
                choices,
                false,
                move |v: &i8, _, cx| {
                    save_balance(&e_pan, ChannelBalance { balance: *v, ..cur }, cx);
                },
            ),
            cx,
        )))
        .child(ui::toggle(
            format!("balance-mono-{addr}"),
            t("ui.balance.mono"),
            None,
            cur.mono,
            false,
            move |v: &bool, _, cx| {
                save_balance(&e_mono, ChannelBalance { mono: *v, ..cur }, cx);
            },
            cx,
        ))
        .child(ui::toggle(
            format!("balance-swap-{addr}"),
            t("ui.balance.swap_lr"),
            None,
            cur.swap_lr,
            false,
            move |v: &bool, _, cx| {
                save_balance(&e_swap, ChannelBalance { swap_lr: *v, ..cur }, cx);
            },
            cx,
        ))
        .when(cur.balance != 0 || cur.mono || cur.swap_lr, |d| {
            d.child(
                ui::button(format!("balance-reset-{addr}"), t("ui.balance.reset"), ui::ButtonKind::Default).on_click(
                    move |_, _, cx| {
                        save_balance(&e_reset, ChannelBalance::default(), cx);
                    },
                ),
            )
        });

    Some(el.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_steps_and_labels_include_custom_offsets() {
        assert_eq!(pan_steps_for(0), PAN_STEPS);
        assert_eq!(pan_steps_for(-35), vec![-100, -50, -35, -25, 0, 25, 50, 100]);
        assert_eq!(pan_label(-50), "L 50%");
        assert_eq!(pan_label(100), "R 100%");
        assert!(!pan_label(0).is_empty());
    }
}
