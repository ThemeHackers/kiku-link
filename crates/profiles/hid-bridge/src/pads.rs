//! Controllers whose own reports are known: PlayStation 4 and 5, the Switch
//! Pro Controller and Xbox controllers, over Bluetooth. Which one a device
//! is comes from its Device ID alone, never from its name.
//!
//! Report layouts as in SDL's HIDAPI drivers (zlib licence). None of this
//! was tried with a real controller yet.

use std::time::Duration;

use crate::xbox360::button as b;

/// A controller's sticks (up and right positive), triggers and buttons
/// ([`b`])
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u16,
    pub lt: u8,
    pub rt: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

/// Strength of the low-frequency (big) and the high-frequency motor
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rumble {
    pub big: u8,
    pub small: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    DualShock4,
    DualSense,
    SwitchPro,
    /// `share`: the button at the end of its report is Share, not View
    Xbox {
        share: bool,
    },
}

impl Model {
    /// By the Device ID's vendor and product
    pub fn of(vendor: u16, product: u16) -> Option<Model> {
        Some(match (vendor, product) {
            (0x054C, 0x05C4 | 0x09CC) => Model::DualShock4,
            (0x054C, 0x0CE6 | 0x0DF2) => Model::DualSense,
            (0x057E, 0x2009) => Model::SwitchPro,
            (0x045E, 0x02E0 | 0x02FD | 0x0B00 | 0x0B05 | 0x0B20 | 0x0B21 | 0x0B22) => Model::Xbox { share: false },
            (0x045E, 0x0B12 | 0x0B13) => Model::Xbox { share: true },
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::DualShock4 => "PlayStation 4",
            Model::DualSense => "PlayStation 5",
            Model::SwitchPro => "Switch Pro",
            Model::Xbox { .. } => "Xbox",
        }
    }

    /// Rumble stops by itself unless it is sent again this often
    pub fn repeat(self) -> Option<Duration> {
        (self == Model::SwitchPro).then_some(Duration::from_millis(50))
    }
}

/// What one controller's reports and ours are read and written with
#[derive(Debug)]
pub struct Pad {
    pub model: Model,
    state: PadState,
    /// The guide button came in a report of its own (older Xbox firmware)
    guide: bool,
    /// Number of our next report (Switch)
    count: u8,
}

/// 0 is left or up
fn stick8(v: u8) -> i16 {
    (i32::from(v) * 257 - 32768) as i16
}

fn stick16(d: &[u8], at: usize) -> i16 {
    (i32::from(u16::from_le_bytes([d[at], d[at + 1]])) - 32768) as i16
}

/// A Switch stick's 12 bits around their usual middle and range (the
/// controller's own calibration is not read)
fn stick12(v: u16) -> i16 {
    ((i32::from(v) - 2048) * 32767 / 1500).clamp(-32768, 32767) as i16
}

/// Up to down: the devices count downwards, [`PadState`] upwards
fn flip(v: i16) -> i16 {
    !v
}

/// Eight directions, clockwise from up; others: none
fn hat(v: u8) -> u16 {
    const DIRECTIONS: [u16; 8] =
        [b::UP, b::UP | b::RIGHT, b::RIGHT, b::DOWN | b::RIGHT, b::DOWN, b::DOWN | b::LEFT, b::LEFT, b::UP | b::LEFT];
    DIRECTIONS.get(usize::from(v)).copied().unwrap_or(0)
}

/// The buttons of `map` whose bit is set in `v`
fn mapped(v: u8, map: &[(u8, u16)]) -> u16 {
    map.iter().filter(|(bit, _)| v & bit != 0).fold(0, |all, (_, button)| all | button)
}

fn digital(on: bool) -> u8 {
    if on { 0xFF } else { 0 }
}

const PS_1: &[(u8, u16)] = &[(0x10, b::X), (0x20, b::A), (0x40, b::B), (0x80, b::Y)];
const PS_2: &[(u8, u16)] =
    &[(0x01, b::LB), (0x02, b::RB), (0x10, b::BACK), (0x20, b::START), (0x40, b::L3), (0x80, b::R3)];
const PS_3: &[(u8, u16)] = &[(0x01, b::GUIDE)];

/// By position, as on an Xbox controller: Nintendo's B is A
const SWITCH_SIMPLE_1: &[(u8, u16)] =
    &[(0x01, b::A), (0x02, b::B), (0x04, b::X), (0x08, b::Y), (0x10, b::LB), (0x20, b::RB)];
const SWITCH_SHARED: &[(u8, u16)] =
    &[(0x01, b::BACK), (0x02, b::START), (0x04, b::L3), (0x08, b::R3), (0x10, b::GUIDE)];
const SWITCH_RIGHT: &[(u8, u16)] = &[(0x01, b::X), (0x02, b::Y), (0x04, b::A), (0x08, b::B), (0x40, b::RB)];
const SWITCH_MIDDLE: &[(u8, u16)] =
    &[(0x01, b::BACK), (0x02, b::START), (0x04, b::R3), (0x08, b::L3), (0x10, b::GUIDE)];
const SWITCH_LEFT: &[(u8, u16)] = &[(0x01, b::DOWN), (0x02, b::UP), (0x04, b::RIGHT), (0x08, b::LEFT), (0x40, b::LB)];

const XBOX_1: &[(u8, u16)] = &[(0x01, b::A), (0x02, b::B), (0x08, b::X), (0x10, b::Y), (0x40, b::LB), (0x80, b::RB)];
const XBOX_2: &[(u8, u16)] = &[(0x04, b::BACK), (0x08, b::START), (0x10, b::GUIDE), (0x20, b::L3), (0x40, b::R3)];
/// The first Bluetooth firmware's
const XBOX_OLD_1: &[(u8, u16)] = &[
    (0x01, b::A),
    (0x02, b::B),
    (0x04, b::X),
    (0x08, b::Y),
    (0x10, b::LB),
    (0x20, b::RB),
    (0x40, b::BACK),
    (0x80, b::START),
];
const XBOX_OLD_2: &[(u8, u16)] = &[(0x01, b::L3), (0x02, b::R3)];

/// Sticks, triggers and the three button bytes of a PlayStation controller
fn playstation(sticks: &[u8], triggers: &[u8], buttons: &[u8]) -> PadState {
    PadState {
        buttons: hat(buttons[0] & 0x0F)
            | mapped(buttons[0], PS_1)
            | mapped(buttons[1], PS_2)
            | mapped(buttons[2], PS_3),
        lt: triggers[0],
        rt: triggers[1],
        lx: stick8(sticks[0]),
        ly: flip(stick8(sticks[1])),
        rx: stick8(sticks[2]),
        ry: flip(stick8(sticks[3])),
    }
}

impl Pad {
    pub fn new(model: Model) -> Pad {
        Pad { model, state: PadState::default(), guide: false, count: 0 }
    }

    /// An input report (without its ID): the controller's state after it.
    /// None: a report that says nothing of sticks or buttons.
    pub fn read(&mut self, id: u8, d: &[u8]) -> Option<PadState> {
        let state = match (self.model, id) {
            // The short report both start with
            (Model::DualShock4 | Model::DualSense, 0x01) if d.len() >= 9 => playstation(&d[..4], &d[7..9], &d[4..7]),
            // The long ones they send once they were sent something
            (Model::DualShock4, 0x11) if d.len() >= 11 => playstation(&d[2..6], &d[9..11], &d[6..9]),
            (Model::DualSense, 0x31) if d.len() >= 11 => playstation(&d[1..5], &d[5..7], &d[8..11]),
            (Model::SwitchPro, 0x3F) if d.len() >= 11 => PadState {
                buttons: mapped(d[0], SWITCH_SIMPLE_1) | mapped(d[1], SWITCH_SHARED) | hat(d[2]),
                lt: digital(d[0] & 0x40 != 0),
                rt: digital(d[0] & 0x80 != 0),
                lx: stick16(d, 3),
                ly: flip(stick16(d, 5)),
                rx: stick16(d, 7),
                ry: flip(stick16(d, 9)),
            },
            (Model::SwitchPro, 0x30) if d.len() >= 11 => {
                let low = |at: usize| stick12(u16::from(d[at]) | (u16::from(d[at + 1]) & 0x0F) << 8);
                let high = |at: usize| stick12(u16::from(d[at]) >> 4 | u16::from(d[at + 1]) << 4);
                PadState {
                    buttons: mapped(d[2], SWITCH_RIGHT) | mapped(d[3], SWITCH_MIDDLE) | mapped(d[4], SWITCH_LEFT),
                    lt: digital(d[4] & 0x80 != 0),
                    rt: digital(d[2] & 0x80 != 0),
                    lx: low(5),
                    ly: high(6),
                    rx: low(8),
                    ry: high(9),
                }
            }
            (Model::Xbox { share }, 0x01) if d.len() >= 15 => {
                // 10 bits
                let trigger = |at: usize| (u16::from_le_bytes([d[at], d[at + 1]]).min(1023) >> 2) as u8;
                let buttons = match d.get(15) {
                    None => mapped(d[13], XBOX_OLD_1) | mapped(d[14], XBOX_OLD_2),
                    Some(last) => {
                        let view = if last & 1 != 0 && !share { b::BACK } else { 0 };
                        mapped(d[13], XBOX_1) | mapped(d[14], XBOX_2) | view
                    }
                };
                PadState {
                    buttons: buttons | hat(d[12].wrapping_sub(1)) | if self.guide { b::GUIDE } else { 0 },
                    lt: trigger(8),
                    rt: trigger(10),
                    lx: stick16(d, 0),
                    ly: flip(stick16(d, 2)),
                    rx: stick16(d, 4),
                    ry: flip(stick16(d, 6)),
                }
            }
            (Model::Xbox { .. }, 0x02) if !d.is_empty() => {
                self.guide = d[0] & 1 != 0;
                let buttons = self.state.buttons & !b::GUIDE | if self.guide { b::GUIDE } else { 0 };
                PadState { buttons, ..self.state }
            }
            _ => return None,
        };
        self.state = state;
        Some(state)
    }

    /// Reports it needs once Windows has it: their ID, and the rest
    pub fn greeting(&mut self) -> Vec<(u8, Vec<u8>)> {
        match self.model {
            // Rumble on, and the first player's light instead of all
            // blinking. It stays with its short reports, whose sticks it
            // calibrates itself.
            Model::SwitchPro => [(0x48, 1), (0x30, 1)]
                .into_iter()
                .map(|(command, value)| {
                    let mut r = self.switch_rumble(Rumble::default());
                    r.extend([command, value]);
                    r.resize(SWITCH_REPORT - 1, 0);
                    (0x01, r)
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The output report that sets its motors: its ID, and the rest
    pub fn rumble(&mut self, r: Rumble) -> (u8, Vec<u8>) {
        match self.model {
            Model::DualShock4 => {
                let mut d = vec![0; 77];
                // Reports with a checksum; of the effects only the motors
                d[0] = 0xC0;
                d[2] = 0x01;
                (d[5], d[6]) = (r.small, r.big);
                (0x11, with_crc(0x11, d))
            }
            Model::DualSense => {
                let mut d = vec![0; 77];
                d[1] = 0x10;
                // The motors instead of the audio haptics; of the effects
                // only these. This way of driving them is twice as strong.
                d[2] = 0x03;
                (d[4], d[5]) = (r.small / 2, r.big / 2);
                (0x31, with_crc(0x31, d))
            }
            Model::SwitchPro => {
                let mut d = self.switch_rumble(r);
                d.resize(SWITCH_REPORT - 1, 0);
                (0x10, d)
            }
            Model::Xbox { .. } => {
                let percent = |v: u8| (u16::from(v) * 100).div_ceil(255) as u8;
                // All four motors are set, the triggers' to none, for 2.55 s
                // and 235 times more
                (0x03, vec![0x0F, 0, 0, percent(r.big), percent(r.small), 0xFF, 0, 0xEB])
            }
        }
    }

    fn switch_rumble(&mut self, r: Rumble) -> Vec<u8> {
        let count = self.count;
        self.count = (count + 1) & 0x0F;
        let side = switch_motor(r);
        [&[count][..], &side, &side].concat()
    }
}

/// A Switch controller's reports over Bluetooth, with their ID
const SWITCH_REPORT: usize = 49;

/// One side's motor: a high band at 320 Hz and a low one at 160 Hz, whose
/// strengths count in logarithmic steps of 0 to 100
fn switch_motor(r: Rumble) -> [u8; 4] {
    if r == Rumble::default() {
        return [0x00, 0x01, 0x40, 0x40];
    }
    let step = |v: u8| {
        let a = f32::from(v) / 255.;
        let steps = if a > 0.23 { (a * 8.7).log2() * 32. } else { (a * 17.).log2() * 16. };
        if v == 0 { 0 } else { steps.round().clamp(1., 100.) as u8 }
    };
    let (high, low) = (step(r.small), step(r.big));
    [0x74, high * 2, 0x3D | (low & 1) << 7, 0x40 + low / 2]
}

/// The checksum at the end of a Sony report (`data` without its ID): over
/// the Bluetooth header and everything before it
fn with_crc(id: u8, mut data: Vec<u8>) -> Vec<u8> {
    let end = data.len() - 4;
    let crc = crc32([0xA2, id].iter().chain(&data[..end]));
    data[end..].copy_from_slice(&crc.to_le_bytes());
    data
}

fn crc32<'a>(data: impl Iterator<Item = &'a u8>) -> u32 {
    !data.fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| if c & 1 != 0 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: PadState = PadState { buttons: 0, lt: 0, rt: 0, lx: 128, ly: -129, rx: 128, ry: -129 };

    #[test]
    fn models_by_id() {
        assert_eq!(Model::of(0x054C, 0x09CC), Some(Model::DualShock4));
        assert_eq!(Model::of(0x045E, 0x0B13), Some(Model::Xbox { share: true }));
        // The wired Xbox 360 controller, and someone else's product 09CC
        assert_eq!(Model::of(0x045E, 0x028E), None);
        assert_eq!(Model::of(0x1234, 0x09CC), None);
    }

    /// Both PlayStation controllers: the short report and each one's long
    /// one say the same
    #[test]
    fn playstation_reports() {
        // Cross and right, R1 and options, PS; R2 halfway, left stick up
        let short = [0x80, 0x00, 0x80, 0x80, 0x22, 0x22, 0x01, 0x00, 0x80];
        let pressed =
            PadState { buttons: b::A | b::RIGHT | b::RB | b::START | b::GUIDE, rt: 0x80, ly: i16::MAX, ..REST };
        for model in [Model::DualShock4, Model::DualSense] {
            assert_eq!(Pad::new(model).read(0x01, &short), Some(pressed));
            assert_eq!(Pad::new(model).read(0x01, &short[..8]), None);
        }
        let long4 = [&[0xC0, 0x00][..], &short, &[0; 66]].concat();
        assert_eq!(Pad::new(Model::DualShock4).read(0x11, &long4), Some(pressed));
        let long5 = [0x01, 0x80, 0x00, 0x80, 0x80, 0x00, 0x80, 0x07, 0x22, 0x22, 0x01, 0, 0];
        assert_eq!(Pad::new(Model::DualSense).read(0x31, &long5), Some(pressed));
        // Nothing pressed: the hat's 8
        assert_eq!(Pad::new(Model::DualSense).read(0x01, &[0x80, 0x80, 0x80, 0x80, 8, 0, 0, 0, 0]), Some(REST));
    }

    #[test]
    fn switch_reports() {
        let mut pad = Pad::new(Model::SwitchPro);
        // B (south), ZR, home, hat left; left stick right, right stick down
        let short = [0x81, 0x10, 6, 0xFF, 0xFF, 0x00, 0x80, 0x00, 0x80, 0xFF, 0xFF];
        let s = pad.read(0x3F, &short).unwrap();
        assert_eq!(s.buttons, b::A | b::GUIDE | b::LEFT);
        assert_eq!((s.lt, s.rt, s.lx, s.ly, s.rx, s.ry), (0, 255, i16::MAX, -1, 0, i16::MIN));
        // The long one: B, minus, up, ZL; left stick up, right stick left
        let long = [0, 0, 0x04, 0x01, 0x82, 0x00, 0x08, 0xFF, 0x00, 0x00, 0x80, 0];
        let s = pad.read(0x30, &long).unwrap();
        assert_eq!(s.buttons, b::A | b::BACK | b::UP);
        assert_eq!((s.lt, s.rt, s.lx, s.ly, s.rx, s.ry), (255, 0, 0, i16::MAX, i16::MIN, 0));
        // The answer to a command
        assert_eq!(pad.read(0x21, &[0; 48]), None);
    }

    #[test]
    fn xbox_reports() {
        let middle = [0x00, 0x80].repeat(4);
        let report = |rest: &[u8]| [&middle[..], &[0xFF, 0x03, 0, 0, 1], rest].concat();
        // X, menu, and the last button: View or Share
        let d = report(&[0x08, 0x08, 0x01]);
        let old = Pad::new(Model::Xbox { share: false }).read(0x01, &d).unwrap();
        assert_eq!(old.buttons, b::X | b::START | b::BACK | b::UP);
        assert_eq!((old.lt, old.rt, old.lx, old.ly), (255, 0, 0, -1));
        assert_eq!(Pad::new(Model::Xbox { share: true }).read(0x01, &d).unwrap().buttons, b::X | b::START | b::UP);
        // The first firmware: other bits, the guide button on its own
        let mut pad = Pad::new(Model::Xbox { share: false });
        assert_eq!(pad.read(0x01, &report(&[0x44, 0x01])).unwrap().buttons, b::X | b::BACK | b::L3 | b::UP);
        assert_eq!(pad.read(0x02, &[1]).unwrap().buttons, b::X | b::BACK | b::L3 | b::UP | b::GUIDE);
        assert_eq!(pad.read(0x01, &report(&[0, 0])).unwrap().buttons, b::UP | b::GUIDE);
        assert_eq!(pad.read(0x02, &[0]).unwrap().buttons, b::UP);
    }

    #[test]
    fn rumble_reports() {
        let r = Rumble { big: 255, small: 100 };
        let (id, d) = Pad::new(Model::DualShock4).rumble(r);
        assert_eq!((id, d.len(), &d[..7]), (0x11, 77, &[0xC0, 0, 1, 0, 0, 100, 255][..]));
        let (id, d) = Pad::new(Model::DualSense).rumble(r);
        assert_eq!((id, d.len(), &d[..6]), (0x31, 77, &[0, 0x10, 3, 0, 50, 127][..]));
        let (id, d) = Pad::new(Model::Xbox { share: true }).rumble(r);
        assert_eq!((id, &d[..]), (3, &[0x0F, 0, 0, 100, 40, 0xFF, 0, 0xEB][..]));
        // Numbered, both sides the same; full strength is step 100
        let mut switch = Pad::new(Model::SwitchPro);
        let greeting = switch.greeting();
        assert_eq!((greeting.len(), &greeting[0].1[9..11]), (2, &[0x48, 1][..]));
        let (id, d) = switch.rumble(r);
        assert_eq!((id, d.len(), d[0], d[4]), (0x10, 48, 2, 0x40 + 50));
        assert_eq!(d[1..5], d[5..9]);
        assert_eq!(switch.rumble(Rumble::default()).1[1..5], [0x00, 0x01, 0x40, 0x40]);
    }

    /// CRC-32's check value, and where a Sony report has it
    #[test]
    fn checksum() {
        assert_eq!(crc32(b"123456789".iter()), 0xCBF4_3926);
        let d = with_crc(0x11, vec![0; 77]);
        assert_eq!(d[73..], crc32([0xA2, 0x11].iter().chain(&[0; 73])).to_le_bytes());
    }
}
