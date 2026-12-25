//! What BlueCaster keeps of a device after pairing with it and after a look
//! at its Bluetooth LE side.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::{SINK_ADDRESS, os, read_text, regex};

/// The record of a look at a classic device's Bluetooth LE side
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Done,
    /// One failed try
    Tried,
}

/// The tags of BlueCaster's file of LE keys and their values. The last entry
/// of a tag counts; an empty one deletes it
fn tags(data: &[u8]) -> BTreeMap<u32, Vec<u8>> {
    let mut tags = BTreeMap::new();
    if !data.starts_with(b"BTstack") {
        return tags;
    }
    let mut rest = data.get(8..).unwrap_or_default();
    while let Some((head, after)) = rest.split_at_checked(8) {
        let number = |b: &[u8]| b.iter().fold(0u32, |n, &b| n << 8 | u32::from(b));
        let (tag, size) = (number(&head[..4]), number(&head[4..]) as usize);
        let value = &after[..size.min(after.len())];
        if size == 0 {
            tags.remove(&tag);
        } else {
            tags.insert(tag, value.to_vec());
        }
        rest = after.get(size..).unwrap_or_default();
    }
    tags
}

fn hex(bytes: impl Iterator<Item = u8>) -> String {
    bytes.map(|b| format!("{b:02x}")).collect()
}

fn address(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The LE keys BlueCaster keeps of the headphones are the ones they have: LTK
/// and IRK (kept with the highest byte first, given in the order of the air)
/// and the identity address. Also, no classic link key was kept for that
/// identity address
pub fn check_le_keys(out: &Path) -> Vec<String> {
    match le_keys(out) {
        Ok(failures) => failures,
        Err(failure) => vec![failure],
    }
}

fn le_keys(out: &Path) -> Result<Vec<String>, String> {
    let given = regex(r"CTKD: keys LTK ([0-9a-f]{32}) IRK ([0-9a-f]{32}) identity ([0-9A-F:]{17})");
    let sink_log = read_text(&out.join("sink.log"));
    let [ltk, irk, identity] = given.captures(&sink_log).ok_or("sink.log: no CTKD keys")?.extract().1;

    let pairing = out.join("config").join("pairing");
    let link_keys = String::from_utf8_lossy(&os::read_secret(&pairing.join("link_keys.txt"))?).into_owned();
    let lines = link_keys.lines().filter(|l| !l.starts_with('#'));
    let keys: Vec<_> = lines.filter_map(|l| l.split_whitespace().next()).collect();
    if keys != [SINK_ADDRESS.replace(':', "-")] {
        return Err(format!("link_keys.txt holds {keys:?}"));
    }

    // One file per adapter, and the case has one adapter
    let files = std::fs::read_dir(&pairing).map_err(|e| format!("{}: {e}", pairing.display()))?;
    let bonds: Vec<_> = files
        .flatten()
        .filter(|f| {
            let name = f.file_name().to_string_lossy().into_owned();
            name.starts_with("le_audio_bonds_") && name.ends_with(".tlv")
        })
        .map(|f| f.path())
        .collect();
    let [path] = &bonds[..] else {
        return Err(format!("{} files le_audio_bonds_*.tlv, expected the one of the adapter", bonds.len()));
    };
    let tags = tags(&os::read_secret(path)?);
    let tag = |name: &[u8; 3], index: u32| u32::from_be_bytes([0, name[0], name[1], name[2]]) << 8 | index;
    // The "AWK" note of the classic address names the "BTD" entry
    for (&number, note) in &tags {
        if number >> 8 != tag(b"AWK", 0) >> 8 || note.len() < 13 || address(&note[..6]) != SINK_ADDRESS {
            continue;
        }
        let index = number & 0xFF;
        let Some(entry) = tags.get(&tag(b"BTD", index)).filter(|e| e.len() >= 46) else {
            return Err(format!("no LE bond {index} for the note of {SINK_ADDRESS}"));
        };
        let mut failures = Vec::new();
        let kept = address(&entry[8..14]);
        if kept != identity || note[7..13] != entry[8..14] {
            failures.push(format!("identity {kept} kept, the sink gave {identity}"));
        }
        if hex(entry[14..30].iter().rev().copied()) != irk {
            failures.push("the IRK kept is not the sink's".to_string());
        }
        if hex(entry[30..46].iter().rev().copied()) != ltk {
            failures.push("the LTK kept is not the sink's".to_string());
        }
        return Ok(failures);
    }
    Err(format!("no LE keys noted for {SINK_ADDRESS} in {}", path.display()))
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&read_text(path)).unwrap_or_default()
}

/// After the look at the headphones' LE side: whether that side is saved with
/// the classic address (then BlueCaster still connects over classic first),
/// and the record of the look
pub fn check_le_side(out: &Path, saved: bool, look: Look) -> Vec<String> {
    let mut failures = Vec::new();
    let config = out.join("config");
    let devices = config.join("devices");
    let entry = format!("{SINK_ADDRESS}|");
    let listed = read_text(&devices.join("le_audio_devices.txt")).lines().any(|l| l.to_uppercase().starts_with(&entry));
    if listed != saved {
        let what = if saved { "missing" } else { "saved" };
        failures.push(format!("le_audio_devices.txt: the LE Audio side {what}"));
    }
    let modes = &json(&config.join("settings.json"))["device_modes"][SINK_ADDRESS];
    if saved && modes["default"] != "classic" {
        failures.push(format!("settings.json: device_modes of the sink {modes}, expected classic first"));
    }
    let got = &json(&devices.join("device_codecs.json"))[SINK_ADDRESS]["le_gatt_checked"];
    let (right, expected) = match look {
        Look::Done => (got["done"] == true, "done"),
        Look::Tried => (got["tries"] == 1, "one failed try"),
    };
    if !right {
        failures.push(format!("device_codecs.json: le_gatt_checked {got}, expected {expected}"));
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tag: &[u8; 4], value: &[u8]) -> Vec<u8> {
        [tag, &(value.len() as u32).to_be_bytes()[..], value].concat()
    }

    #[test]
    fn the_last_entry_of_a_tag_counts() {
        let file = [
            &b"BTstack\0"[..],
            &entry(b"BTD0", b"a"),
            &entry(b"BTD1", b"b"),
            &entry(b"BTD0", b"c"),
            &entry(b"BTD1", b""),
        ]
        .concat();
        assert_eq!(tags(&file), BTreeMap::from([(u32::from_be_bytes(*b"BTD0"), b"c".to_vec())]));
        assert!(tags(b"something else").is_empty());
    }

    /// Each value in its place, then one wrong at a time
    #[test]
    fn wrong_keys_are_told_apart() {
        let out = std::env::temp_dir().join(format!("bc-emu-test-keys-{}", std::process::id()));
        let pairing = out.join("config").join("pairing");
        std::fs::create_dir_all(&pairing).expect("a folder");
        let (ltk, irk) = ("00112233445566778899aabbccddeeff", "0f0e0d0c0b0a09080706050403020100");
        let sink = |ltk: &str, irk: &str, identity: &str| {
            let line = format!("CTKD: keys LTK {ltk} IRK {irk} identity {identity}\n");
            std::fs::write(out.join("sink.log"), line).expect("sink.log");
        };
        let link_keys = |text: &str| std::fs::write(pairing.join("link_keys.txt"), text).expect("link_keys.txt");
        let classic = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02];
        let bytes = |hex: &str| -> Vec<u8> {
            (0..16).rev().map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex")).collect()
        };
        let bond = [&[0; 8][..], &classic, &bytes(irk), &bytes(ltk)].concat();
        let note = [&classic[..], &[0], &classic].concat();
        let file = [&b"BTstack\0"[..], &entry(b"AWK\x01", &note), &entry(b"BTD\x01", &bond)].concat();
        std::fs::write(pairing.join("le_audio_bonds_x.tlv"), file).expect("bonds");

        link_keys("# address key type\n00-A2-D0-00-00-02 00 4\n");
        sink(ltk, irk, SINK_ADDRESS);
        assert_eq!(check_le_keys(&out), Vec::<String>::new());
        sink(irk, irk, SINK_ADDRESS);
        assert_eq!(check_le_keys(&out), ["the LTK kept is not the sink's"]);
        sink(ltk, ltk, SINK_ADDRESS);
        assert_eq!(check_le_keys(&out), ["the IRK kept is not the sink's"]);
        sink(ltk, irk, "00:A2:D0:00:00:09");
        assert_eq!(check_le_keys(&out), [format!("identity {SINK_ADDRESS} kept, the sink gave 00:A2:D0:00:00:09")]);
        link_keys("00-A2-D0-00-00-02 00 4\n00-A2-D0-00-00-09 00 4\n");
        assert!(check_le_keys(&out)[0].starts_with("link_keys.txt holds"));
        std::fs::remove_dir_all(&out).expect("removed");
    }
}
