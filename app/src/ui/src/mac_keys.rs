//! Shortcut keys on macOS, apart from the system's calls
//! (os/macos/hotkey.rs), so that the tests run on every system.
//!
//! A key is saved as on Windows ("ctrl+alt+r", win_sys::hotkey), with "cmd"
//! for Command; "alt" is Option. The "win" of settings that come from
//! Windows counts as Command. A letter or digit is the key that types it in
//! the keyboard layout chosen.

use std::collections::BTreeMap;

use gpui_kit::Keystroke;
use ipc::HotkeyAction;

/// The modifiers of a shortcut, in the order macOS writes them
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

/// What a key types: its code (kVK_*), alone and with Shift
pub type Typed = (u16, char, char);

/// The keys that type no character of their own, or are on the keypad: how
/// they are saved, their codes (Events.h) and how macOS' menus write them.
/// GPUI names a keypad digit as the one above the letters, so a press never
/// records the keypad's; settings that come from Windows may have them.
const NAMED: [(&str, u16, &str); 46] = [
    ("space", 0x31, "Space"),
    ("up", 0x7E, "↑"),
    ("down", 0x7D, "↓"),
    ("left", 0x7B, "←"),
    ("right", 0x7C, "→"),
    ("insert", 0x72, "Help"),
    ("delete", 0x75, "⌦"),
    ("home", 0x73, "↖"),
    ("end", 0x77, "↘"),
    ("pageup", 0x74, "⇞"),
    ("pagedown", 0x79, "⇟"),
    ("f1", 0x7A, "F1"),
    ("f2", 0x78, "F2"),
    ("f3", 0x63, "F3"),
    ("f4", 0x76, "F4"),
    ("f5", 0x60, "F5"),
    ("f6", 0x61, "F6"),
    ("f7", 0x62, "F7"),
    ("f8", 0x64, "F8"),
    ("f9", 0x65, "F9"),
    ("f10", 0x6D, "F10"),
    ("f11", 0x67, "F11"),
    ("f12", 0x6F, "F12"),
    ("f13", 0x69, "F13"),
    ("f14", 0x6B, "F14"),
    ("f15", 0x71, "F15"),
    ("f16", 0x6A, "F16"),
    ("f17", 0x40, "F17"),
    ("f18", 0x4F, "F18"),
    ("f19", 0x50, "F19"),
    ("f20", 0x5A, "F20"),
    ("num0", 0x52, "Num 0"),
    ("num1", 0x53, "Num 1"),
    ("num2", 0x54, "Num 2"),
    ("num3", 0x55, "Num 3"),
    ("num4", 0x56, "Num 4"),
    ("num5", 0x57, "Num 5"),
    ("num6", 0x58, "Num 6"),
    ("num7", 0x59, "Num 7"),
    ("num8", 0x5B, "Num 8"),
    ("num9", 0x5C, "Num 9"),
    ("numdecimal", 0x41, "Num ."),
    ("nummultiply", 0x43, "Num *"),
    ("numadd", 0x45, "Num +"),
    ("numsubtract", 0x4E, "Num -"),
    ("numdivide", 0x4B, "Num /"),
];

fn named(key: &str) -> Option<&'static (&'static str, u16, &'static str)> {
    NAMED.iter().find(|(name, ..)| *name == key)
}

/// A letter or digit
fn typed(key: &str) -> Option<char> {
    let mut characters = key.chars();
    let c = characters.next().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())?;
    characters.next().is_none().then_some(c)
}

/// A combination that takes nothing from typing: Option types characters
/// too, as Shift does
fn usable(held: Held, key: &str) -> bool {
    held.control || held.command || ((held.option || held.shift) && typed(key).is_none())
}

/// Reads a saved key: its modifiers and its last part. None for a text that
/// is no shortcut.
fn parse(spec: &str) -> Option<(Held, String)> {
    let (mut held, mut key) = (Held::default(), None);
    for part in spec.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => held.control = true,
            "alt" => held.option = true,
            "shift" => held.shift = true,
            "cmd" | "win" => held.command = true,
            k if key.is_none() && (named(k).is_some() || typed(k).is_some()) => key = Some(part),
            _ => return None,
        }
    }
    let key = key?;
    usable(held, &key).then_some((held, key))
}

/// How a key is saved
fn write(held: Held, key: &str) -> String {
    let modifiers = [(held.control, "ctrl"), (held.option, "alt"), (held.shift, "shift"), (held.command, "cmd")];
    let mut parts: Vec<&str> = modifiers.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    parts.push(key);
    parts.join("+")
}

/// The same key always written the same way: "Win + Alt + N" -> "alt+cmd+n"
pub fn normalize(spec: &str) -> Option<String> {
    parse(spec).map(|(held, key)| write(held, &key))
}

/// The shortcut as macOS writes one, "⌃⌥R"; a text that is none stays
pub fn label(spec: &str) -> String {
    let Some((held, key)) = parse(spec) else { return spec.to_owned() };
    let signs = [(held.control, '⌃'), (held.option, '⌥'), (held.shift, '⇧'), (held.command, '⌘')];
    let mut label: String = signs.iter().filter(|(on, _)| *on).map(|(_, sign)| *sign).collect();
    match named(&key) {
        Some((_, _, name)) => label.push_str(name),
        None => label.push_str(&key.to_ascii_uppercase()),
    }
    label
}

/// The shortcut a key press records, as saved; None for a press that is
/// none. `keys`: what the keys type with the modifiers held.
///
/// GPUI gives a key that types no letter by its character with Shift, and
/// Shift as not held: "!" for Shift+1.
pub fn spec_of(k: &Keystroke, keys: &[Typed]) -> Option<String> {
    let m = &k.modifiers;
    let mut held = Held { control: m.control, option: m.alt, shift: m.shift, command: m.platform };
    let mut key = k.key.to_lowercase();
    if named(&key).is_none() && typed(&key).is_none() {
        let mut characters = key.chars();
        let (c, None) = (characters.next()?, characters.next()) else { return None };
        // The digits of a French keyboard are the ones with Shift
        let (_, plain, shifted) = keys.iter().find(|(_, plain, shifted)| *plain == c || *shifted == c)?;
        held.shift |= *shifted == c && *plain != c;
        key = [plain, shifted].into_iter().find(|c| c.is_ascii_digit())?.to_string();
    } else if let Some(c) = typed(&key).filter(char::is_ascii_digit) {
        let with_shift = keys.iter().any(|(_, plain, shifted)| *shifted == c && *plain != c);
        held.shift |= with_shift && !keys.iter().any(|(_, plain, _)| *plain == c);
    }
    normalize(&write(held, &key))
}

/// The code and the modifiers to register for a saved key. None if it is no
/// shortcut, or no key types it. `keys` as for [`spec_of`], for a shortcut
/// with Command or without.
pub fn registration(spec: &str, keys: impl Fn(bool) -> Vec<Typed>) -> Option<(u16, Held)> {
    let (held, key) = parse(spec)?;
    let code = match named(&key) {
        Some((_, code, _)) => *code,
        None => {
            let c = typed(&key)?;
            let keys = keys(held.command);
            let plain = keys.iter().find(|(_, plain, _)| *plain == c);
            plain.or_else(|| keys.iter().find(|(_, _, shifted)| *shifted == c))?.0
        }
    };
    Some((code, held))
}

/// The key each action should have, written one way, from `saved`
/// (Settings.hotkeys), and the actions whose key is none here or is the one
/// of an action before
pub fn wanted(saved: &BTreeMap<String, String>) -> (Vec<(HotkeyAction, String)>, Vec<HotkeyAction>) {
    let (mut keys, mut failed): (Vec<(HotkeyAction, String)>, _) = (Vec::new(), Vec::new());
    for action in HotkeyAction::ALL {
        let Some(spec) = saved.get(action.as_str()).filter(|s| !s.is_empty()) else { continue };
        match normalize(spec) {
            Some(spec) if keys.iter().all(|(_, s)| *s != spec) => keys.push((action, spec)),
            _ => failed.push(action),
        }
    }
    (keys, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few keys of the American keyboard
    const US: &[Typed] = &[(0x00, 'a', 'A'), (0x0F, 'r', 'R'), (0x12, '1', '!'), (0x2D, 'n', 'N')];
    /// And of the French one
    const FRENCH: &[Typed] = &[(0x00, 'q', 'Q'), (0x0C, 'a', 'A'), (0x12, '&', '1')];

    fn press(s: &'static str, keys: &[Typed]) -> Option<String> {
        spec_of(&Keystroke::parse(s).unwrap(), keys)
    }

    fn code(spec: &str, keys: &[Typed]) -> Option<u16> {
        registration(spec, |_| keys.to_vec()).map(|(code, _)| code)
    }

    #[test]
    fn a_press_records_a_key_with_a_modifier() {
        assert_eq!(press("ctrl-alt-r", US).as_deref(), Some("ctrl+alt+r"));
        assert_eq!(press("cmd-shift-n", US).as_deref(), Some("shift+cmd+n"));
        assert_eq!(press("alt-pageup", US).as_deref(), Some("alt+pageup"));
        assert_eq!(press("shift-f9", US).as_deref(), Some("shift+f9"));
        assert_eq!(press("ctrl-1", US).as_deref(), Some("ctrl+1"));
        for none in ["r", "f9", "ctrl-tab", "ctrl-enter", "ctrl-;", "escape"] {
            assert_eq!(press(none, US), None, "{none}");
        }
    }

    #[test]
    fn option_and_shift_alone_leave_the_characters_to_typing() {
        for typing in ["alt-r", "shift-r", "alt-shift-r", "alt-1", "alt-!"] {
            assert_eq!(press(typing, US), None, "{typing}");
        }
        assert_eq!(normalize("alt+r"), None);
        assert_eq!(normalize("alt+space").as_deref(), Some("alt+space"));
    }

    #[test]
    fn a_digit_is_the_same_key_with_shift_and_on_a_french_keyboard() {
        assert_eq!(press("ctrl-!", US).as_deref(), Some("ctrl+shift+1"));
        assert_eq!(press("ctrl-&", FRENCH).as_deref(), Some("ctrl+1"));
        assert_eq!(press("ctrl-1", FRENCH).as_deref(), Some("ctrl+shift+1"));
        assert_eq!(code("ctrl+1", US), Some(0x12));
        assert_eq!(code("ctrl+1", FRENCH), Some(0x12));
    }

    #[test]
    fn a_letter_is_the_key_that_types_it() {
        assert_eq!(code("ctrl+a", US), Some(0x00));
        assert_eq!(code("ctrl+a", FRENCH), Some(0x0C));
        assert_eq!(code("ctrl+r", FRENCH), None);
        assert_eq!(code("ctrl+f20", &[]), Some(0x5A));
        assert_eq!(code("no key", US), None);
    }

    #[test]
    fn command_reads_the_keys_as_while_it_is_held() {
        let keys = |command| if command { US.to_vec() } else { FRENCH.to_vec() };
        let all = Held { command: true, ..Held::default() };
        assert_eq!(registration("cmd+a", keys), Some((0x00, all)));
        assert_eq!(registration("ctrl+a", keys).unwrap().0, 0x0C);
    }

    #[test]
    fn a_key_reads_as_in_a_menu() {
        assert_eq!(label("ctrl+alt+r"), "⌃⌥R");
        assert_eq!(label("win+shift+pagedown"), "⇧⌘⇟");
        assert_eq!(label("cmd+num1"), "⌘Num 1");
        assert_eq!(label("ctrl+f25"), "ctrl+f25");
    }

    #[test]
    fn a_key_two_actions_share_stays_with_the_first() {
        let saved = [
            ("noise_cancellation", "Alt+Win+N"),
            ("noise_transparency", "cmd+alt+n"),
            ("resync", "ctrl+alt+r"),
            ("next_device", "ctrl+f24"),
            ("mic_mute", ""),
            ("from_a_newer_version", "ctrl+alt+x"),
        ];
        let saved = saved.map(|(a, k)| (a.to_owned(), k.to_owned())).into();
        let (keys, failed) = wanted(&saved);
        let resync = (HotkeyAction::Resync, "ctrl+alt+r".to_owned());
        assert_eq!(keys, [resync, (HotkeyAction::NoiseCancellation, "alt+cmd+n".to_owned())]);
        assert_eq!(failed, [HotkeyAction::NextDevice, HotkeyAction::NoiseTransparency]);
    }

    #[test]
    fn every_named_key_has_a_code_of_its_own() {
        let mut codes: Vec<u16> = NAMED.iter().map(|(_, code, _)| *code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), NAMED.len());
    }
}
