//! Settings > Shortcut keys (issue #867): what each row says, and the key a
//! press records. The rows themselves are Settings::shortcuts.

use std::collections::BTreeMap;

use ipc::{HotkeyAction, StreamStatus};
use ui_model::i18n::t;
pub use ui_model::view::developer::search_words;
use ui_model::view::developer::{search_hit, search_texts};

use crate::hotkey::normalize;
pub use crate::hotkey::spec_of;
use crate::offers::Offers;

/// The row's label (translated)
pub fn action_label(action: HotkeyAction) -> String {
    t(action.label_key())
}

/// The heading the row is under in Settings; None: the first rows have none
pub fn heading_key(action: HotkeyAction) -> Option<&'static str> {
    if action.is_adapter() {
        Some("ui.settings.keys_adapter")
    } else if action.is_noise() {
        Some("ui.home.noise_control")
    } else {
        None
    }
}

/// Whether the search finds the row: every word of `words`
/// ([`search_words`]) is in its label, its heading (both as shown and in
/// English) or its shortcut, as saved ("ctrl+alt+r") or as shown
pub fn found(action: HotkeyAction, keys: &BTreeMap<String, String>, words: &[String]) -> bool {
    let mut texts = search_texts(action.label_key()).to_vec();
    if let Some(heading) = heading_key(action) {
        texts.extend(search_texts(heading));
    }
    if let Some(key) = keys.get(action.as_str()).filter(|k| !k.is_empty()) {
        texts.extend([key.clone(), key_label(key)]);
    }
    search_hit(words, &texts)
}

/// Whether this system has what the action works on: a row for the others
/// would record a key that does nothing
pub fn action_offered(action: HotkeyAction, offers: &Offers) -> bool {
    match action {
        HotkeyAction::MuteOutput => offers.windows_tools,
        HotkeyAction::OpenFlyout => offers.tray && !offers.desktop_tray,
        a if a.is_adapter() => offers.adapter_drivers,
        _ => true,
    }
}

/// The output mute's row shows only where its key can work: with the volume
/// mixer (`mixer`: on, in developer mode), whose switch it is, or once the
/// row has a shortcut to remove
pub fn mute_output_key_shown(mixer: bool, keys: &BTreeMap<String, String>) -> bool {
    mixer || keys.get(HotkeyAction::MuteOutput.as_str()).is_some_and(|k| !k.trim().is_empty())
}

/// The noise control rows show only where their keys can work: in
/// developer mode, while the earbuds connected have noise control (another
/// app's included), or once one of the rows has a shortcut to remove
pub fn noise_keys_shown(developer_mode: bool, keys: &BTreeMap<String, String>, stream: &StreamStatus) -> bool {
    developer_mode
        || stream.buds.as_ref().is_some_and(|b| !b.noise_modes.is_empty() || (b.read_only && b.noise.is_some()))
        || HotkeyAction::ALL
            .into_iter()
            .any(|a| a.is_noise() && keys.get(a.as_str()).is_some_and(|k| !k.trim().is_empty()))
}

/// "ctrl+alt+pageup" as this system writes it: "Ctrl+Alt+Page Up"; on macOS
/// with the signs of its menus
pub fn key_label(spec: &str) -> String {
    #[cfg(target_os = "macos")]
    return crate::hotkey::label(spec);
    #[cfg(not(target_os = "macos"))]
    words(spec)
}

/// What the row's button says: the key saved, or on Linux the one that the
/// desktop put it on instead (`desktop`, Snapshot::desktop_keys), in the
/// desktop's words
pub fn key_in_force(action: HotkeyAction, saved: &str, desktop: Option<&BTreeMap<String, String>>) -> String {
    let label = key_label(saved);
    // "Press Ctrl+Alt+R" and "ctrl + alt + r" are the same key
    let plain = |s: &str| s.replace(' ', "").to_lowercase();
    let same = |other: &str| plain(other).strip_suffix(&plain(&label)).is_some_and(|before| !before.ends_with('+'));
    match desktop.and_then(|keys| keys.get(action.as_str())) {
        Some(other) if !same(other) => other.clone(),
        _ => label,
    }
}

/// Why a key does not work that no other row has. On Linux the desktop does
/// not say, and it may have been the user.
pub fn failed_reason() -> String {
    t(if cfg!(target_os = "linux") { "ui.settings.key_not_active" } else { "ui.settings.key_in_use" })
}

/// What the row says while it records a key: the keys that can be held
pub fn recording_hint() -> String {
    if cfg!(target_os = "macos") {
        t("ui.settings.key_recording_hint_mac")
    } else if cfg!(target_os = "linux") {
        t("ui.settings.key_recording_hint_linux")
    } else {
        t("ui.settings.key_recording_hint")
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn words(spec: &str) -> String {
    spec.split('+')
        .map(|p| match p.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "win" => if cfg!(target_os = "linux") { "Super" } else { "Win" }.to_owned(),
            "pageup" => "Page Up".to_owned(),
            "pagedown" => "Page Down".to_owned(),
            "nummultiply" => "Num *".to_owned(),
            "numadd" => "Num +".to_owned(),
            "numsubtract" => "Num -".to_owned(),
            "numdecimal" => "Num .".to_owned(),
            "numdivide" => "Num /".to_owned(),
            key if key.len() == 4 && key.starts_with("num") => format!("Num {}", &key[3..]),
            key if key.len() == 1 => key.to_ascii_uppercase(),
            key if key.starts_with('f') && key[1..].parse::<u8>().is_ok() => key.to_ascii_uppercase(),
            // space, home, end, insert, delete, up, down, left, right
            key => {
                let mut c = key.chars();
                c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The action before `action` in [`HotkeyAction::ALL`] that has the same key
/// in `keys` (Settings.hotkeys): that one keeps it
pub fn earlier_with_same_key(
    keys: &std::collections::BTreeMap<String, String>,
    action: HotkeyAction,
) -> Option<HotkeyAction> {
    let norm = |a: HotkeyAction| keys.get(a.as_str()).and_then(|s| normalize(s));
    let mine = norm(action)?;
    HotkeyAction::ALL.into_iter().take_while(|&a| a != action).find(|&a| norm(a).as_deref() == Some(&mine))
}

/// Whether `action` in `Settings.hotkeys` binds the same normalized key as an
/// active KikuLink Island summon shortcut (`Settings.island_hotkey`)
pub fn conflicts_with_island(
    keys: &std::collections::BTreeMap<String, String>,
    action: HotkeyAction,
    island_hotkey: &str,
    island_enabled: bool,
) -> bool {
    if !island_enabled {
        return false;
    }
    let Some(island) = win_sys::hotkey::normalize(island_hotkey) else { return false };
    keys.get(action.as_str()).and_then(|s| win_sys::hotkey::normalize(s)).as_deref() == Some(island.as_str())
}

/// The first action in [`HotkeyAction::ALL`] whose binding matches
/// `Settings.island_hotkey`
pub fn island_conflict_action(
    keys: &std::collections::BTreeMap<String, String>,
    island_hotkey: &str,
) -> Option<HotkeyAction> {
    let island = win_sys::hotkey::normalize(island_hotkey)?;
    HotkeyAction::ALL
        .into_iter()
        .find(|&a| keys.get(a.as_str()).and_then(|s| win_sys::hotkey::normalize(s)).as_deref() == Some(island.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_the_desktop_changed_shows_as_it_is_there() {
        let held = |key: &str| BTreeMap::from([("resync".to_owned(), key.to_owned())]);
        let shown = |keys: Option<&BTreeMap<String, String>>| key_in_force(HotkeyAction::Resync, "ctrl+f9", keys);
        let own = key_label("ctrl+f9");
        assert_eq!(shown(None), own);
        assert_eq!(shown(Some(&BTreeMap::new())), own);
        assert_eq!(shown(Some(&held(&format!("Press {own}")))), own);
        for other in ["Meta+R", "Ctrl+F9+F10", "Alt+Ctrl+F9", "Ctrl+F99"] {
            assert_eq!(shown(Some(&held(other))), other);
        }
    }

    #[test]
    fn keys_read_as_the_system_writes_them() {
        assert_eq!(words("ctrl+alt+r"), "Ctrl+Alt+R");
        let win = if cfg!(target_os = "linux") { "Super" } else { "Win" };
        assert_eq!(words("alt+win+pagedown"), format!("Alt+{win}+Page Down"));
        assert_eq!(words("ctrl+shift+f12"), "Ctrl+Shift+F12");
        assert_eq!(words("ctrl+space"), "Ctrl+Space");
        assert_eq!(words("alt+win+1"), format!("Alt+{win}+1"));
        assert_eq!(words("alt+win+num1"), format!("Alt+{win}+Num 1"));
        assert_eq!(words("ctrl+alt+num0"), "Ctrl+Alt+Num 0");
        assert_eq!(words("ctrl+numadd"), "Ctrl+Num +");
        assert_eq!(words("ctrl+numsubtract"), "Ctrl+Num -");
        assert_eq!(words("ctrl+nummultiply"), "Ctrl+Num *");
        assert_eq!(words("ctrl+numdivide"), "Ctrl+Num /");
        assert_eq!(words("ctrl+numdecimal"), "Ctrl+Num .");
        assert_eq!(words("ctrl+alt+end"), "Ctrl+Alt+End");
    }

    #[test]
    fn the_first_action_with_a_key_keeps_it() {
        let keys = [("noise_cancellation", "win+alt+n"), ("noise_transparency", "Alt+Win+N"), ("resync", "ctrl+alt+r")]
            .iter()
            .map(|(a, k)| ((*a).to_owned(), (*k).to_owned()))
            .collect();
        assert_eq!(
            earlier_with_same_key(&keys, HotkeyAction::NoiseTransparency),
            Some(HotkeyAction::NoiseCancellation)
        );
        assert_eq!(earlier_with_same_key(&keys, HotkeyAction::NoiseCancellation), None);
        assert_eq!(earlier_with_same_key(&keys, HotkeyAction::MicMute), None);
    }

    #[test]
    fn island_hotkey_conflicts_are_detected_both_ways() {
        let keys = [("resync", "Alt+Ctrl+I"), ("mic_mute", "ctrl+alt+m")]
            .iter()
            .map(|(a, k)| ((*a).to_owned(), (*k).to_owned()))
            .collect();
        assert!(conflicts_with_island(&keys, HotkeyAction::Resync, "ctrl+alt+i", true));
        assert!(!conflicts_with_island(&keys, HotkeyAction::Resync, "ctrl+alt+i", false));
        assert!(!conflicts_with_island(&keys, HotkeyAction::MicMute, "ctrl+alt+i", true));
        assert_eq!(island_conflict_action(&keys, "ctrl+alt+i"), Some(HotkeyAction::Resync));
        assert_eq!(island_conflict_action(&keys, "ctrl+shift+i"), None);
    }

    #[test]
    fn the_search_reads_the_label_the_heading_and_the_shortcut() {
        let keys = BTreeMap::from([("resync".to_owned(), "ctrl+alt+r".to_owned())]);
        let hits = |query: &str| -> Vec<HotkeyAction> {
            HotkeyAction::ALL.into_iter().filter(|a| found(*a, &keys, &search_words(query))).collect()
        };
        assert_eq!(hits("").len(), HotkeyAction::ALL.len());
        assert_eq!(hits("audio DELAY"), [HotkeyAction::Resync]);
        // By the shortcut, as saved and as shown
        assert_eq!(hits("ctrl+alt"), [HotkeyAction::Resync]);
        assert_eq!(hits(&key_label("ctrl+alt+r")), [HotkeyAction::Resync]);
        // A heading finds its rows
        assert_eq!(hits("bluetooth adapter"), [HotkeyAction::AdapterConnect, HotkeyAction::AdapterToWindows]);
        assert!(hits("noise control").iter().all(|a| a.is_noise()) && hits("noise control").len() == 5);
        assert!(hits("zzzz").is_empty());
    }

    #[test]
    fn a_row_shows_only_where_its_action_exists() {
        assert!(HotkeyAction::ALL.into_iter().all(|a| action_offered(a, &Offers::WINDOWS)));
        // No tray window and no driver to change
        let missing: Vec<HotkeyAction> =
            HotkeyAction::ALL.into_iter().filter(|a| !action_offered(*a, &Offers::PORTABLE)).collect();
        assert_eq!(
            missing,
            [
                HotkeyAction::MuteOutput,
                HotkeyAction::OpenFlyout,
                HotkeyAction::AdapterConnect,
                HotkeyAction::AdapterToWindows
            ]
        );
    }

    #[test]
    fn the_output_mute_row_needs_the_volume_mixer_or_a_key() {
        let none = BTreeMap::new();
        assert!(mute_output_key_shown(true, &none) && !mute_output_key_shown(false, &none));
        let set = BTreeMap::from([("mute_output".to_owned(), "ctrl+alt+m".to_owned())]);
        assert!(mute_output_key_shown(false, &set));
        assert!(!mute_output_key_shown(false, &BTreeMap::from([("mute_output".to_owned(), " ".to_owned())])));
    }

    #[test]
    fn the_noise_rows_show_only_where_they_can_work() {
        use ipc::{BudsStatus, NoiseMode};
        let none = BTreeMap::new();
        let idle = StreamStatus::default();
        assert!(!noise_keys_shown(false, &none, &idle));
        assert!(noise_keys_shown(true, &none, &idle));
        // A key set earlier stays in reach, to be removed
        let off_key: BTreeMap<String, String> = [("noise_off".to_owned(), "win+alt+0".to_owned())].into();
        assert!(noise_keys_shown(false, &off_key, &idle));
        let other_key: BTreeMap<String, String> = [("resync".to_owned(), "ctrl+alt+r".to_owned())].into();
        assert!(!noise_keys_shown(false, &other_key, &idle));
        // Earbuds with noise control, or another app controlling it
        let buds = |b: BudsStatus| StreamStatus { buds: Some(b), ..StreamStatus::default() };
        let offered =
            buds(BudsStatus { noise_modes: vec![NoiseMode::Off, NoiseMode::NoiseCancellation], ..Default::default() });
        assert!(noise_keys_shown(false, &none, &offered));
        let read_only = buds(BudsStatus { noise: Some(NoiseMode::Off), read_only: true, ..Default::default() });
        assert!(noise_keys_shown(false, &none, &read_only));
        assert!(!noise_keys_shown(false, &none, &buds(BudsStatus::default())));
    }
}
