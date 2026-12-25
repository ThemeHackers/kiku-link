//! Text, key names and mouse actions as input reports.
//!
//! Characters are placed as on a US keyboard. A keyboard sends key
//! positions, so the layout set on the PC decides which character appears.

use serde_json::{Value, json};

use crate::reports::{keyboard, media, mouse};

const MODIFIERS: [&str; 8] = ["ctrl", "shift", "alt", "win", "rctrl", "rshift", "ralt", "rwin"];
const MODIFIER_USAGE: u8 = 0xE0;
const SHIFT: u8 = 1 << 1;
const KEYS: [(&str, u8); 20] = [
    ("enter", 0x28),
    ("esc", 0x29),
    ("backspace", 0x2A),
    ("tab", 0x2B),
    ("space", 0x2C),
    ("capslock", 0x39),
    ("printscreen", 0x46),
    ("scrolllock", 0x47),
    ("pause", 0x48),
    ("insert", 0x49),
    ("home", 0x4A),
    ("pageup", 0x4B),
    ("delete", 0x4C),
    ("end", 0x4D),
    ("pagedown", 0x4E),
    ("right", 0x4F),
    ("left", 0x50),
    ("down", 0x51),
    ("up", 0x52),
    ("numlock", 0x53),
];
const MENU: u8 = 0x65;
/// Characters in the order of their keys, without and with Shift, and the
/// first key
const ROWS: [(&str, &str, u8); 4] = [
    ("abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ", 0x04),
    ("1234567890", "!@#$%^&*()", 0x1E),
    ("-=[]\\", "_+{}|", 0x2D),
    (";'`,./", ":\"~<>?", 0x33),
];
const BUTTONS: [&str; 5] = ["left", "right", "middle", "back", "forward"];
const MEDIA: [&str; 4] = ["volume_up", "volume_down", "mute", "play_pause"];
/// Keys a report has room for
const MOST_KEYS: usize = 6;

/// The modifier bits and the key of a character
fn character(c: char) -> Option<(u8, u8)> {
    match c {
        '\n' => return Some((0, 0x28)),
        '\t' => return Some((0, 0x2B)),
        ' ' => return Some((0, 0x2C)),
        _ => {}
    }
    ROWS.iter().find_map(|(plain, shifted, first)| {
        let at = |row: &str| row.find(c).map(|i| first + i as u8);
        at(plain).map(|key| (0, key)).or_else(|| at(shifted).map(|key| (SHIFT, key)))
    })
}

/// The modifier bits, and the key or 0. A key is a character, a name, a
/// usage number (4 or "0x04"), or several joined with "+" ("ctrl+shift+a").
pub fn parse_key(key: &Value) -> Result<(u8, u8), String> {
    let wrong = || format!("not a key: {key}");
    let usage = match key {
        Value::Number(n) => n.as_u64(),
        Value::String(text) => match parse_name(text)? {
            Named::Key(bits, key) => return Ok((bits, key)),
            Named::Usage(n) => n,
        },
        _ => None,
    };
    let usage = usage.and_then(|n| u8::try_from(n).ok()).ok_or_else(wrong)?;
    match usage {
        0..=3 | 0xE8.. => Err(wrong()),
        MODIFIER_USAGE.. => Ok((1 << (usage - MODIFIER_USAGE), 0)),
        _ => Ok((0, usage)),
    }
}

enum Named {
    Key(u8, u8),
    Usage(Option<u64>),
}

fn parse_name(text: &str) -> Result<Named, String> {
    let mut characters = text.chars();
    if let (Some(c), None) = (characters.next(), characters.next())
        && let Some((bits, key)) = character(c)
    {
        return Ok(Named::Key(bits, key));
    }
    // The last part may be "+" itself
    let joined = text.char_indices().next_back().and_then(|(last, _)| text[..last].rfind('+'));
    if let Some(plus) = joined {
        let (mut bits, key) = parse_key(&Value::from(&text[plus + 1..]))?;
        for name in text[..plus].split('+') {
            bits |= 1 << modifier(name).ok_or_else(|| format!("not a modifier: {name:?}"))?;
        }
        return Ok(Named::Key(bits, key));
    }
    if let Some(bit) = modifier(text) {
        return Ok(Named::Key(1 << bit, 0));
    }
    let name = text.to_lowercase();
    if name == "menu" {
        return Ok(Named::Key(0, MENU));
    }
    if let Some((_, key)) = KEYS.iter().find(|(n, _)| *n == name) {
        return Ok(Named::Key(0, *key));
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=12).contains(n)) {
        return Ok(Named::Key(0, 0x39 + n));
    }
    Ok(Named::Usage(name.strip_prefix("0x").and_then(|digits| u64::from_str_radix(digits, 16).ok())))
}

fn modifier(name: &str) -> Option<usize> {
    MODIFIERS.iter().position(|m| *m == name.to_lowercase())
}

fn pick(names: &[&str], name: &str, what: &str) -> Result<u8, String> {
    let found = names.iter().position(|n| *n == name).map(|bit| 1 << bit);
    found.ok_or_else(|| format!("{what} must be one of {}, not {name:?}", names.join(", ")))
}

fn names(all: &[&str], bits: u8) -> Vec<String> {
    let held = all.iter().enumerate().filter(|(i, _)| bits >> i & 1 != 0);
    held.map(|(_, name)| name.to_string()).collect()
}

type Reports = Result<Vec<Vec<u8>>, String>;

/// What the keyboard and mouse hold down. Each action returns its reports,
/// in order.
#[derive(Debug, Clone, Default)]
pub struct InputState {
    modifiers: u8,
    keys: Vec<u8>,
    buttons: u8,
    media: u8,
}

impl InputState {
    pub fn held(&self) -> Value {
        json!({
            "modifiers": names(&MODIFIERS, self.modifiers),
            "keys": self.keys,
            "buttons": names(&BUTTONS, self.buttons),
            "consumer": names(&MEDIA, self.media),
        })
    }

    pub fn key_down(&mut self, key: &Value) -> Reports {
        let (bits, key) = parse_key(key)?;
        if key != 0 && !self.keys.contains(&key) {
            self.room_for_one()?;
            self.keys.push(key);
        }
        self.modifiers |= bits;
        Ok(vec![keyboard(self.modifiers, &self.keys)])
    }

    fn room_for_one(&self) -> Result<(), String> {
        let room = self.keys.len() < MOST_KEYS;
        if room { Ok(()) } else { Err("the keyboard reports six keys at once, and six are held".into()) }
    }

    /// None: every key and modifier
    pub fn key_up(&mut self, key: Option<&Value>) -> Reports {
        match key.map(parse_key).transpose()? {
            None => (self.modifiers, self.keys) = (0, Vec::new()),
            Some((bits, key)) => {
                self.modifiers &= !bits;
                self.keys.retain(|k| *k != key);
            }
        }
        Ok(vec![keyboard(self.modifiers, &self.keys)])
    }

    /// Each key pressed and released, on top of what is held
    pub fn type_keys(&self, keys: &[Value]) -> Reports {
        let mut reports = Vec::new();
        for key in keys {
            let (bits, key) = parse_key(key)?;
            let mut held = self.keys.clone();
            if key != 0 {
                self.room_for_one()?;
                if held.contains(&key) {
                    return Err(format!("the key 0x{key:02X} is held already"));
                }
                held.push(key);
            }
            reports.push(keyboard(self.modifiers | bits, &held));
            reports.push(keyboard(self.modifiers, &self.keys));
        }
        Ok(reports)
    }

    pub fn type_text(&self, text: &str) -> Reports {
        self.type_keys(&text.chars().map(|c| Value::from(c.to_string())).collect::<Vec<Value>>())
    }

    /// The pointer moved in `steps` reports whose sum is exact
    pub fn move_by(&self, dx: i64, dy: i64, steps: i64) -> Reports {
        if !(1..=10_000).contains(&steps) {
            return Err("steps must be from 1 to 10000".into());
        }
        let far = || "one report moves by 32767 at most: use more steps".to_string();
        let mut reports = Vec::new();
        let (mut x, mut y) = (0, 0);
        for i in 1..=steps {
            let at = |d: i64| d.checked_mul(i).map(|d| d / steps).ok_or_else(far);
            let (next_x, next_y) = (at(dx)?, at(dy)?);
            let step = |to: i64, from: i64| i16::try_from(to - from).ok().filter(|d| *d != i16::MIN).ok_or_else(far);
            reports.push(mouse(self.buttons, step(next_x, x)?, step(next_y, y)?, 0));
            (x, y) = (next_x, next_y);
        }
        Ok(reports)
    }

    pub fn button(&mut self, button: &str, action: &str) -> Reports {
        let bit = pick(&BUTTONS, button, "button")?;
        let states = press(&mut self.buttons, bit, action)?;
        Ok(states.into_iter().map(|buttons| mouse(buttons, 0, 0, 0)).collect())
    }

    /// `delta` notches, positive away from the user
    pub fn wheel(&self, delta: i64) -> Reports {
        let delta = i8::try_from(delta).ok().filter(|d| *d != 0 && *d != i8::MIN);
        let delta = delta.ok_or("delta must be from -127 to 127 and not 0")?;
        Ok(vec![mouse(self.buttons, 0, 0, delta)])
    }

    pub fn media_key(&mut self, key: &str, action: &str) -> Reports {
        let bit = pick(&MEDIA, key, "key")?;
        Ok(press(&mut self.media, bit, action)?.into_iter().map(media).collect())
    }
}

/// Changes a bit, and returns the states on the way
fn press(state: &mut u8, bit: u8, action: &str) -> Result<Vec<u8>, String> {
    let states = match action {
        "down" => vec![*state | bit],
        "up" => vec![*state & !bit],
        "click" => vec![*state | bit, *state & !bit],
        _ => return Err(format!("action must be down, up or click, not {action:?}")),
    };
    *state = *states.last().expect("at least one");
    Ok(states)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_becomes_exact_reports() {
        let expected = [
            vec![1, 0, 0, 4, 0, 0, 0, 0, 0],
            vec![1, 0, 0, 0, 0, 0, 0, 0, 0],
            vec![1, 2, 0, 5, 0, 0, 0, 0, 0],
            vec![1, 0, 0, 0, 0, 0, 0, 0, 0],
        ];
        assert_eq!(InputState::default().type_text("aB").unwrap(), expected);
    }

    #[test]
    fn a_held_key_stays_in_the_reports() {
        let mut s = InputState::default();
        s.key_down(&json!("shift")).unwrap();
        let reports = [s.type_text("a").unwrap(), s.button("left", "click").unwrap()].concat();
        assert_eq!(reports.iter().map(|r| r[1]).collect::<Vec<u8>>(), [2, 2, 1, 0]);
        assert_eq!(s.held()["modifiers"], json!(["shift"]));
        for key in ["a", "b", "c", "d", "e", "f"] {
            s.key_down(&json!(key)).unwrap();
        }
        assert!(s.key_down(&json!("g")).is_err());
        assert!(s.type_text("g").is_err());
        assert_eq!(s.key_up(None).unwrap(), [vec![1, 0, 0, 0, 0, 0, 0, 0, 0]]);
    }

    #[test]
    fn keys_have_many_names() {
        assert_eq!(parse_key(&json!("ctrl++")), Ok((1 | 2, 0x2E)));
        assert_eq!(parse_key(&json!("Ctrl+Shift+Esc")), Ok((1 | 2, 0x29)));
        assert_eq!(parse_key(&json!("0x04")), Ok((0, 4)));
        assert_eq!(parse_key(&json!(0xE5)), Ok((1 << 5, 0)));
        assert_eq!(parse_key(&json!("f12")), Ok((0, 0x45)));
        assert_eq!(parse_key(&json!("+")), Ok((2, 0x2E)));
        let wrong = [json!(""), json!("nokey"), json!("x+a"), json!(3), json!(true), Value::Null];
        for wrong in wrong.iter().chain(&[json!("é"), json!("0xzz"), json!("f13"), json!("ctrl+"), json!(0xE8)]) {
            assert!(parse_key(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn steps_add_up() {
        let reports = InputState::default().move_by(100, -7, 9).unwrap();
        assert_eq!(reports.len(), 9);
        let sum = |at: usize| reports.iter().map(|r| i32::from(i16::from_le_bytes([r[at], r[at + 1]]))).sum::<i32>();
        assert_eq!((sum(2), sum(4)), (100, -7));
        assert!(InputState::default().move_by(40000, 0, 1).is_err());
        assert!(InputState::default().move_by(i64::MAX, 0, 9).is_err());
    }

    #[test]
    fn actions_are_checked() {
        let mut s = InputState::default();
        assert_eq!(s.media_key("volume_up", "click").unwrap(), [[3, 1], [3, 0]]);
        assert_eq!(s.button("right", "down").unwrap(), [[2, 2, 0, 0, 0, 0, 0]]);
        assert!(s.button("right", "hold").is_err());
        assert!(s.media_key("eject", "click").is_err());
        assert_eq!(s.wheel(-2).unwrap(), [[2, 2, 0, 0, 0, 0, 0xFE]]);
        assert!(s.wheel(0).is_err() && s.wheel(128).is_err());
    }
}
