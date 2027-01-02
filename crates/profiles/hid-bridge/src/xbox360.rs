//! The wired Xbox 360 controller Windows has a driver for: its input report
//! and the rumble in its output reports.

use crate::pads::{PadState, Rumble};

pub const INPUT_LEN: usize = 20;

/// Buttons as they are in the input report (bytes 2 and 3)
pub mod button {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const L3: u16 = 0x0040;
    pub const R3: u16 = 0x0080;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

pub fn input(s: &PadState) -> [u8; INPUT_LEN] {
    let mut r = [0; INPUT_LEN];
    r[1] = INPUT_LEN as u8;
    r[2..4].copy_from_slice(&s.buttons.to_le_bytes());
    (r[4], r[5]) = (s.lt, s.rt);
    for (i, axis) in [s.lx, s.ly, s.rx, s.ry].into_iter().enumerate() {
        r[6 + 2 * i..8 + 2 * i].copy_from_slice(&axis.to_le_bytes());
    }
    r
}

/// The rumble of an output report; None: another one (the ring of lights)
pub fn rumble(report: &[u8]) -> Option<Rumble> {
    match *report {
        [0x00, 0x08, _, big, small, ..] => Some(Rumble { big, small }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports() {
        let s = PadState { buttons: button::A | button::UP, lt: 1, rt: 2, lx: 0x1234, ly: -2, rx: 0, ry: i16::MAX };
        assert_eq!(input(&s), [0, 20, 0x01, 0x10, 1, 2, 0x34, 0x12, 0xFE, 0xFF, 0, 0, 0xFF, 0x7F, 0, 0, 0, 0, 0, 0]);
        assert_eq!(rumble(&[0, 8, 0, 200, 100, 0, 0, 0]), Some(Rumble { big: 200, small: 100 }));
        assert_eq!(rumble(&[1, 3, 6]), None);
        assert_eq!(rumble(&[]), None);
    }
}
