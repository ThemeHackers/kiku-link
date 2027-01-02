//! The volume of the headphones, which the client sets and a button changes:
//! the Volume Control Service (VCS 1.0).

use std::time::Duration;

use bluecaster_emu_host::Host;
use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};

const CONTROL: u16 = 0x1844;
const STATE: u16 = 0x2B7D;
const CONTROL_POINT: u16 = 0x2B7E;
const FLAGS: u16 = 0x2B7F;

/// By opcode
const OPERATIONS: [&str; 7] = [
    "RELATIVE_VOLUME_DOWN",
    "RELATIVE_VOLUME_UP",
    "UNMUTE_RELATIVE_VOLUME_DOWN",
    "UNMUTE_RELATIVE_VOLUME_UP",
    "SET_ABSOLUTE_VOLUME",
    "UNMUTE",
    "MUTE",
];
const SET_ABSOLUTE: u8 = 4;
/// Of the relative operations
const STEP: u8 = 16;

const INVALID_LENGTH: u8 = 0x0D;
const INVALID_COUNTER: u8 = 0x80;
const UNKNOWN_OPERATION: u8 = 0x81;

/// When a button is pressed around a write of the client
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Before,
    After,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Volume {
    pub level: u8,
    pub muted: bool,
    /// Buttons: how long after the first connection, and the volume then
    pub presses: Vec<(Duration, u8)>,
    /// One at the first Set Absolute Volume
    pub press_at_write: Option<(Press, u8)>,
    /// The counter changes this long after the client first read the volume,
    /// and nobody is told
    pub counter_jumps: Option<Duration>,
}

impl Volume {
    pub fn new(level: u8) -> Volume {
        Volume { level, muted: false, presses: Vec::new(), press_at_write: None, counter_jumps: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    level: u8,
    muted: bool,
    counter: u8,
}

impl State {
    fn value(self) -> [u8; 3] {
        [self.level, self.muted.into(), self.counter]
    }

    fn text(self) -> String {
        format!("volume {}, mute {}, counter {}", self.level, u8::from(self.muted), self.counter)
    }

    /// Returns whether it changed something
    fn write(&mut self, value: &[u8]) -> Result<bool, u8> {
        let (&operation, rest) = value.split_first().ok_or(INVALID_LENGTH)?;
        if usize::from(operation) >= OPERATIONS.len() {
            return Err(UNKNOWN_OPERATION);
        }
        let (counter, level) = match (operation, rest) {
            (SET_ABSOLUTE, &[counter, level]) => (counter, level),
            (SET_ABSOLUTE, _) => return Err(INVALID_LENGTH),
            (0 | 2, &[counter]) => (counter, self.level.saturating_sub(STEP)),
            (1 | 3, &[counter]) => (counter, self.level.saturating_add(STEP)),
            (_, &[counter]) => (counter, self.level),
            _ => return Err(INVALID_LENGTH),
        };
        if counter != self.counter {
            return Err(INVALID_COUNTER);
        }
        let muted = match operation {
            2 | 3 | 5 => false,
            6 => true,
            _ => self.muted,
        };
        let changed = (level, muted) != (self.level, self.muted);
        (self.level, self.muted) = (level, muted);
        self.counter = self.counter.wrapping_add(changed.into());
        Ok(changed)
    }

    fn press(&mut self, level: u8) {
        self.level = level;
        self.counter = self.counter.wrapping_add(1);
    }
}

/// The service and what it knows
pub struct Control {
    state: State,
    press_at_write: Option<(Press, u8)>,
    counter_jumps: Option<Duration>,
    value: u16,
    control_point: u16,
}

impl Control {
    pub fn offer(host: &mut Host, volume: &Volume) -> Control {
        let characteristic = |uuid, properties, value| Characteristic {
            uuid,
            properties,
            protected: true,
            value,
            descriptors: Vec::new(),
        };
        let state = State { level: volume.level, muted: volume.muted, counter: 0 };
        let characteristics = vec![
            characteristic(STATE, property::READ | property::NOTIFY, state.value().into()),
            characteristic(CONTROL_POINT, property::WRITE, Vec::new()),
            // The volume is one that was set before, not a default
            characteristic(FLAGS, property::READ, vec![1]),
        ];
        let handles = host.add_service(Service { uuid: CONTROL, characteristics });
        host.ask_before_writing(handles[1]);
        let Volume { press_at_write, counter_jumps, .. } = *volume;
        Control { state, press_at_write, counter_jumps, value: handles[0], control_point: handles[1] }
    }

    /// What there is to say if this was the volume, and when the counter jumps
    pub fn read(&mut self, handle: u16) -> Option<(String, Option<Duration>)> {
        let line = || format!("VCS: Volume State read: {}", self.state.text());
        (handle == self.value).then(line).map(|line| (line, self.counter_jumps.take()))
    }

    /// Returns None if the write is not for the volume
    pub fn write(&mut self, host: &mut Host, link: u16, handle: u16, value: &[u8]) -> Option<Vec<String>> {
        if handle != self.control_point {
            return None;
        }
        let mut lines = Vec::new();
        let press = self.press_at_write.take_if(|_| value.first() == Some(&SET_ABSOLUTE));
        if let Some((Press::Before, level)) = press {
            self.state.press(level);
            lines.push(self.pressed(" before the write"));
        }
        let result = self.state.write(value);
        let name = value.first().and_then(|o| OPERATIONS.get(usize::from(*o))).copied().unwrap_or("something else");
        let level = value.get(2).map(|level| format!(" {level}")).unwrap_or_default();
        let counter = value.get(1).map_or("none".into(), u8::to_string);
        let outcome = result.map_or_else(|e| format!("rejected, error 0x{e:02X}"), |_| self.state.text());
        lines.push(format!("VCS: BlueCaster wrote {name}{level} (counter {counter}): {outcome}"));
        host.answer_write(link, handle, result.map(drop));
        if result == Ok(true) || matches!(press, Some((Press::Before, _))) {
            host.set_value(self.value, &self.state.value());
        }
        if let Some((Press::After, level)) = press {
            lines.push(self.press(host, level, " after the write"));
        }
        Some(lines)
    }

    fn pressed(&self, when: &str) -> String {
        format!("VCS: button{when}: volume {}, counter {} (notified)", self.state.level, self.state.counter)
    }

    pub fn press(&mut self, host: &mut Host, level: u8, when: &str) -> String {
        self.state.press(level);
        host.set_value(self.value, &self.state.value());
        self.pressed(when)
    }

    pub fn jump(&mut self, host: &mut Host) -> String {
        self.state.counter = self.state.counter.wrapping_add(1);
        host.store_value(self.value, &self.state.value());
        format!("VCS: change counter bumped to {} without a notification", self.state.counter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_need_the_counter() {
        let mut state = State { level: 100, muted: true, counter: 255 };
        for (write, result, value) in [
            (&[4, 0, 181][..], Err(INVALID_COUNTER), [100, 1, 255]),
            (&[4, 255, 181], Ok(true), [181, 1, 0]),
            (&[4, 0, 181], Ok(false), [181, 1, 0]),
            (&[5, 0], Ok(true), [181, 0, 1]),
            (&[1, 1], Ok(true), [197, 0, 2]),
            (&[6, 2], Ok(true), [197, 1, 3]),
            (&[2, 3], Ok(true), [181, 0, 4]),
            (&[4, 4], Err(INVALID_LENGTH), [181, 0, 4]),
            (&[5, 4, 1], Err(INVALID_LENGTH), [181, 0, 4]),
            (&[7, 4], Err(UNKNOWN_OPERATION), [181, 0, 4]),
            (&[], Err(INVALID_LENGTH), [181, 0, 4]),
        ] {
            assert_eq!((state.write(write), state.value()), (result, value), "{write:?}");
        }
        state.press(40);
        assert_eq!(state.value(), [40, 0, 5]);
    }
}
