//! What the peer's input reports stand for. Written from the layout of the
//! reports and the scan code tables, not from BlueCaster's decoder, so that
//! it can judge that decoder.
//!
//! Report 1 is a keyboard (modifiers, a reserved byte, six keys), report 2 a
//! mouse (buttons, x, y, wheel), report 3 the volume and playback keys.

use std::collections::BTreeSet;

/// The first of the eight modifier keys
const FIRST_MODIFIER: u8 = 0xE0;
const BUTTONS: [&str; 5] = ["Left", "Right", "Middle", "X1", "X2"];
/// Windows' virtual key by the bit of report 3
const PLAYBACK_KEYS: [u8; 4] = [0xAF, 0xAE, 0xAD, 0xB3];
/// Pause cannot be injected by its scan code
const PAUSE: (u8, u8) = (0x48, 0x13);

/// PS/2 set 1 scan codes from usage 0x04 on. 0xE000: an extended one
#[rustfmt::skip]
const SCAN_CODES: [u16; 80] = [
    0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, // A to M
    0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, // N to Z
    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, // 1 to 0
    0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, // Enter to '
    0x29, 0x33, 0x34, 0x35, 0x3A, // ` to Caps Lock
    0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, // F1 to F12
    0xE037, 0x46, 0, // Print Screen, Scroll Lock, Pause (PAUSE)
    0xE052, 0xE047, 0xE049, 0xE053, 0xE04F, 0xE051, // Insert to Page Down
    0xE04D, 0xE04B, 0xE050, 0xE048, 0xE045, // the arrows, Num Lock
];
const MODIFIER_SCAN_CODES: [u16; 8] = [0x1D, 0x2A, 0x38, 0xE05B, 0xE01D, 0x36, 0xE038, 0xE05C];
const MENU: (u8, u16) = (0x65, 0xE05D);

fn key_line(usage: u8, direction: &str) -> Result<String, String> {
    if usage == PAUSE.0 {
        return Ok(format!("vk 0x{:02x} {direction}", PAUSE.1));
    }
    let scan = match usage {
        _ if usage == MENU.0 => Some(MENU.1),
        FIRST_MODIFIER.. => MODIFIER_SCAN_CODES.get(usize::from(usage - FIRST_MODIFIER)).copied(),
        4.. => SCAN_CODES.get(usize::from(usage - 4)).copied(),
        _ => None,
    };
    let scan = scan.ok_or(format!("no scan code is known for the key 0x{usage:02X}"))?;
    Ok(format!("key 0x{:02x}{} {direction}", scan & 0xFF, if scan > 0xFF { " ext" } else { "" }))
}

fn keys(report: &[u8]) -> BTreeSet<u8> {
    let modifiers = (0..8).filter(|i| report[1] >> i & 1 == 1).map(|i| FIRST_MODIFIER + i);
    modifiers.chain(report[3..9].iter().copied().filter(|&k| k != 0)).collect()
}

/// The names of the bits of `now` that `before` lacks
fn new_bits(now: u8, before: u8, names: &[String]) -> impl Iterator<Item = &String> {
    names.iter().enumerate().filter(move |(i, _)| (now & !before) >> i & 1 == 1).map(|(_, name)| name)
}

/// The lines BlueCaster's recording input helper (`--hid-helper-record`)
/// writes for these input reports, given in hex
pub fn expected_record(reports: &[String]) -> Result<Vec<String>, String> {
    let buttons = BUTTONS.map(|b| format!("button {b}"));
    let playback = PLAYBACK_KEYS.map(|k| format!("vk 0x{k:02x}"));
    let (mut lines, mut held, mut bits) = (Vec::new(), BTreeSet::new(), [0u8; 4]);
    for hex in reports {
        let bad = || format!("not an input report of the peer: {hex}");
        let digits: String = hex.split_whitespace().collect();
        let bytes = (0..digits.len() / 2).map(|i| u8::from_str_radix(digits.get(2 * i..2 * i + 2)?, 16).ok());
        let report: Vec<u8> = bytes.collect::<Option<_>>().ok_or_else(bad)?;
        match (report.first(), report.len()) {
            (Some(1), 9) => {
                let now = keys(&report);
                // Keys go up before modifiers and down after them
                for &usage in held.difference(&now) {
                    lines.push(key_line(usage, "up")?);
                }
                let mut down: Vec<_> = now.difference(&held).copied().collect();
                down.sort_by_key(|&usage| (usage < FIRST_MODIFIER, usage));
                for usage in down {
                    lines.push(key_line(usage, "down")?);
                }
                held = now;
            }
            (Some(&id @ (2 | 3)), length) if length == if id == 2 { 7 } else { 2 } => {
                let names: &[String] = if id == 2 { &buttons } else { &playback };
                let (before, now) = (std::mem::replace(&mut bits[usize::from(id)], report[1]), report[1]);
                lines.extend(new_bits(before, now, names).map(|name| format!("{name} up")));
                lines.extend(new_bits(now, before, names).map(|name| format!("{name} down")));
                if id == 2 {
                    let [dx, dy] = [2, 4].map(|i| i16::from_le_bytes([report[i], report[i + 1]]));
                    if (dx, dy) != (0, 0) {
                        lines.push(format!("move {dx} {dy}"));
                    }
                    if report[6] != 0 {
                        lines.push(format!("wheel {}", i32::from(report[6] as i8) * 120));
                    }
                }
            }
            _ => return Err(bad()),
        }
    }
    Ok(lines)
}

/// The lines with moves that follow each other added up, and wheel turns
/// too: BlueCaster may join them while its input helper is busy
pub fn merge_moves(lines: &[String]) -> Vec<String> {
    let parts = |line: &str| -> Option<(String, Vec<i64>)> {
        let (kind @ ("move" | "wheel"), values) = line.split_once(' ')? else { return None };
        Some((kind.to_string(), values.split(' ').map(|v| v.parse().ok()).collect::<Option<_>>()?))
    };
    let mut merged: Vec<String> = Vec::new();
    for line in lines {
        let before = merged.last().and_then(|l| parts(l));
        match (before, parts(line)) {
            (Some((before, a)), Some((kind, b))) if before == kind => {
                merged.pop();
                let sums = a.iter().zip(&b).map(|(a, b)| (a + b).to_string());
                merged.push(std::iter::once(kind).chain(sums).collect::<Vec<_>>().join(" "));
            }
            _ => merged.push(line.clone()),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(reports: &[&str]) -> Result<Vec<String>, String> {
        expected_record(&reports.iter().map(|r| r.to_string()).collect::<Vec<_>>())
    }

    /// The same input as in tools/emu/peer/unit_tests.py
    #[test]
    fn reports_become_lines() {
        let lines = record(&[
            "01 03 00 04 00 00 00 00 00", // Ctrl+Shift+A
            "010000000000000000",
            "010000500000000000", // left arrow
            "010000000000000000",
            "010000480000000000", // Pause
            "010000000000000000",
            "02010000000000",
            "02000000000000",
            "02000300fcff00",
            "020000000000ff",
            "0301",
            "0300",
        ]);
        let expected = "key 0x1d down,key 0x2a down,key 0x1e down,key 0x1e up,key 0x1d up,key 0x2a up,\
                        key 0x4b ext down,key 0x4b ext up,vk 0x13 down,vk 0x13 up,button Left down,button Left up,\
                        move 3 -4,wheel -120,vk 0xaf down,vk 0xaf up";
        assert_eq!(lines.map(|l| l.join(",")).as_deref(), Ok(expected));
        assert!(record(&["0100"]).is_err() && record(&["xyz0"]).is_err() && record(&["04"]).is_err());
        assert!(record(&["010000010000000000"]).is_err(), "a key with no scan code");
    }

    #[test]
    fn every_key_has_its_place_in_the_table() {
        for (usage, line) in [
            (0x1D, "key 0x2c down"),
            (0x27, "key 0x0b down"),
            (0x39, "key 0x3a down"),
            (0x45, "key 0x58 down"),
            (0x46, "key 0x37 ext down"),
            (0x47, "key 0x46 down"),
            (0x49, "key 0x52 ext down"),
            (0x53, "key 0x45 ext down"),
            (0x65, "key 0x5d ext down"),
            (0xE7, "key 0x5c ext down"),
        ] {
            assert_eq!(key_line(usage, "down").as_deref(), Ok(line));
        }
        assert!(key_line(0x54, "down").is_err());
    }

    #[test]
    fn moves_in_a_row_are_added_up() {
        let lines = ["move 1 2", "move 3 -4", "wheel 120", "wheel -240", "key 0x1e down", "move 1 1"];
        let merged = merge_moves(&lines.map(String::from));
        assert_eq!(merged, ["move 4 -2", "wheel -120", "key 0x1e down", "move 1 1"]);
    }
}
