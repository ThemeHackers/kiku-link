//! What the kernel's input devices report, and what they have to report for
//! the peer's input reports.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::peer::reports::expected_record;
use crate::read_text;

// linux/input-event-codes.h
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_WHEEL: u16 = 8;
/// Key codes by the PS/2 scan code of an extended key. Of the others the two
/// are the same
const EXTENDED: [(u16, u16); 16] = [
    (0x1D, 97),
    (0x37, 99),
    (0x38, 100),
    (0x47, 102),
    (0x48, 103),
    (0x49, 104),
    (0x4B, 105),
    (0x4D, 106),
    (0x4F, 107),
    (0x50, 108),
    (0x51, 109),
    (0x52, 110),
    (0x53, 111),
    (0x5B, 125),
    (0x5C, 126),
    (0x5D, 127),
];
/// By Windows' virtual key
const CONSUMER: [(u16, u16); 4] = [(0xAF, 115), (0xAE, 114), (0xAD, 113), (0xB3, 164)];
const BUTTONS: [(&str, u16); 5] = [("Left", 0x110), ("Right", 0x111), ("Middle", 0x112), ("X1", 0x113), ("X2", 0x114)];
/// struct input_event: the time, then type, code and value
const TIME: usize = 2 * size_of::<usize>();
const EVENT: usize = TIME + 8;
const O_NONBLOCK: i32 = 0o4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Event {
    Key { code: u16, down: bool },
    X(i32),
    Y(i32),
    Wheel(i32),
}

/// One list of events per input report that changes something, by report ID
pub type Groups = BTreeMap<u8, Vec<Vec<Event>>>;

fn code_of<T: PartialEq>(table: &[(T, u16)], key: &T) -> Option<u16> {
    table.iter().find(|(k, _)| k == key).map(|(_, code)| *code)
}

/// An event for a line of [`expected_record`]
fn events_of(line: &str) -> Option<Vec<Event>> {
    let words: Vec<&str> = line.split(' ').collect();
    let hex = |text: &str| u16::from_str_radix(text.strip_prefix("0x")?, 16).ok();
    let down = words.last() == Some(&"down");
    let key = |code: Option<u16>| Some(vec![Event::Key { code: code?, down }]);
    match words[..] {
        ["key", scan, "ext", _] => key(code_of(&EXTENDED, &hex(scan)?)),
        ["key", scan, _] => key(hex(scan)),
        ["vk", virtual_key, _] => key(code_of(&CONSUMER, &hex(virtual_key)?)),
        ["button", name, _] => key(code_of(&BUTTONS, &name)),
        ["move", x, y] => {
            let [x, y] = [x.parse().ok()?, y.parse().ok()?];
            Some([(x != 0).then_some(Event::X(x)), (y != 0).then_some(Event::Y(y))].into_iter().flatten().collect())
        }
        ["wheel", turns] => Some(vec![Event::Wheel(turns.parse::<i32>().ok()? / 120)]),
        _ => None,
    }
}

/// What the kernel's input devices have to report for these input reports
pub fn expected(reports: &[String]) -> Result<Groups, String> {
    let mut found = Groups::from([(1, Vec::new()), (2, Vec::new()), (3, Vec::new())]);
    for (i, report) in reports.iter().enumerate() {
        // The state before this report, then what it adds. A repeated movement
        // is a new one: only keys and buttons are states
        let same = |r: &&String| r[..2] == report[..2];
        let mut both: Vec<String> = reports[..i].iter().rfind(same).cloned().into_iter().collect();
        let before = expected_record(&both)?.len();
        both.push(report.clone());
        let mut group = Vec::new();
        for line in &expected_record(&both)?[before..] {
            group.extend(events_of(line).ok_or_else(|| format!("no event known for \"{line}\""))?);
        }
        group.sort_unstable();
        let id = u8::from_str_radix(&report[..2], 16).map_err(|e| format!("{report}: {e}"))?;
        if !group.is_empty() {
            found.entry(id).or_default().push(group);
        }
    }
    Ok(found)
}

/// The report ID that a group of events has
fn report_of(group: &[Event]) -> u8 {
    let any = |fits: fn(u16) -> bool| group.iter().any(|e| matches!(e, Event::Key { code, .. } if fits(*code)));
    let moved = group.iter().any(|e| !matches!(e, Event::Key { .. }));
    if moved || any(|code| BUTTONS.iter().any(|b| b.1 == code)) {
        2
    } else if any(|code| CONSUMER.iter().any(|c| c.1 == code)) {
        3
    } else {
        1
    }
}

/// The input devices, as files under /dev
pub fn devices() -> BTreeSet<String> {
    let names = |folder: &str, start: &str| {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let names = entries.map(|e| e.file_name().to_string_lossy().into_owned());
        names.filter(|n| n.starts_with(start)).map(|n| format!("{folder}/{n}")).collect::<Vec<_>>()
    };
    names("/dev", "hidraw").into_iter().chain(names("/dev/input", "event")).collect()
}

/// What arrived at the input devices
#[derive(Default)]
pub struct Heard {
    /// As the raw devices have it, in hex
    pub raw: Vec<String>,
    pub groups: Groups,
}

struct Device {
    file: File,
    raw: bool,
    /// The events of a report that is not complete
    group: Vec<Event>,
}

/// Reads input devices until it is asked for what it heard
pub struct Reader {
    pub names: Vec<String>,
    over: Arc<AtomicBool>,
    thread: JoinHandle<Heard>,
}

impl Reader {
    pub fn new(paths: impl IntoIterator<Item = String>) -> Result<Reader, String> {
        let (mut names, mut devices) = (Vec::new(), Vec::new());
        for path in paths {
            let file = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(&path);
            let raw = path.contains("hidraw");
            devices.push(Device { file: file.map_err(|e| format!("{path}: {e}"))?, raw, group: Vec::new() });
            if !raw {
                let name = Path::new("/sys/class/input").join(path.rsplit('/').next().unwrap_or_default());
                names.push(read_text(&name.join("device").join("name")).trim().to_string());
            }
        }
        names.sort();
        let over = Arc::new(AtomicBool::new(false));
        let copy = over.clone();
        Ok(Reader { names, over, thread: std::thread::spawn(move || read(devices, &copy)) })
    }

    pub fn finish(self) -> Heard {
        self.over.store(true, Ordering::Relaxed);
        self.thread.join().unwrap_or_default()
    }
}

/// Until it is over, or a device is gone
fn read(mut devices: Vec<Device>, over: &AtomicBool) -> Heard {
    let mut heard = Heard::default();
    let mut bytes = [0; 64 * EVENT];
    while !over.load(Ordering::Relaxed) {
        let mut idle = true;
        for device in &mut devices {
            match device.file.read(&mut bytes) {
                Ok(count) if device.raw => {
                    heard.raw.push(bytes[..count].iter().map(|b| format!("{b:02x}")).collect());
                    idle = false;
                }
                Ok(count) => {
                    device.take(&bytes[..count], &mut heard.groups);
                    idle = false;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return heard,
            }
        }
        if idle {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    heard
}

impl Device {
    fn take(&mut self, bytes: &[u8], groups: &mut Groups) {
        for event in bytes.as_chunks::<EVENT>().0 {
            let short = |i: usize| u16::from_ne_bytes([event[i], event[i + 1]]);
            let value = i32::from_ne_bytes([4, 5, 6, 7].map(|i| event[TIME + i]));
            match (short(TIME), short(TIME + 2), value) {
                // 2: the kernel's own repeat
                (EV_KEY, code, 0 | 1) => self.group.push(Event::Key { code, down: value == 1 }),
                (EV_REL, REL_X, x) => self.group.push(Event::X(x)),
                (EV_REL, REL_Y, y) => self.group.push(Event::Y(y)),
                (EV_REL, REL_WHEEL, turns) => self.group.push(Event::Wheel(turns)),
                (EV_SYN, _, _) if !self.group.is_empty() => {
                    let mut group = std::mem::take(&mut self.group);
                    group.sort_unstable();
                    groups.entry(report_of(&group)).or_default().push(group);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_become_events() {
        let key = |code, down| Event::Key { code, down };
        let reports = ["010000500000000000", "010000000000000000", "02010300fcff00", "02010300fcffff", "0301"];
        let groups = expected(&reports.map(String::from)).unwrap();
        assert_eq!(groups[&1], [[key(105, true)], [key(105, false)]]);
        let moved = [Event::X(3), Event::Y(-4)];
        let first = [&[key(0x110, true)][..], &moved].concat();
        assert_eq!(groups[&2], [first, [&moved[..], &[Event::Wheel(-1)]].concat()]);
        assert_eq!(groups[&3], [[key(115, true)]]);
    }

    #[test]
    fn events_of_a_device_are_put_together() {
        let event = |kind: u16, code: u16, value: i32| {
            let tail = [&kind.to_ne_bytes()[..], &code.to_ne_bytes(), &value.to_ne_bytes()].concat();
            [vec![0; TIME], tail].concat()
        };
        let file = File::open("/dev/null").unwrap();
        let mut device = Device { file, raw: false, group: Vec::new() };
        let mut groups = Groups::new();
        let bytes = [event(4, 4, 7), event(1, 30, 1), event(1, 30, 2), event(0, 0, 0), event(2, 8, -1)].concat();
        device.take(&bytes, &mut groups);
        assert_eq!(groups, Groups::from([(1, vec![vec![Event::Key { code: 30, down: true }]])]));
        device.take(&event(0, 0, 0), &mut groups);
        assert_eq!(groups[&2], [[Event::Wheel(-1)]]);
    }
}
