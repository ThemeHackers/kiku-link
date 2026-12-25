//! The keys and buttons held down by injected input, without Windows: the
//! rules of win_sys::hid_guard's `HeldSet`, whose shared memory form only
//! the Windows guard needs. A test on Windows compares the two.

use std::collections::BTreeSet;

use crate::input::{Inject, MouseButton};

/// Something that can be held, in the order it is let go within its group
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Scan {
        extended: bool,
        scan: u16,
    },
    VirtualKey(u16),
    /// Its place in [`BUTTONS`]
    Button(usize),
}

const BUTTONS: [MouseButton; 5] =
    [MouseButton::Left, MouseButton::Right, MouseButton::Middle, MouseButton::X1, MouseButton::X2];

/// What an input presses or lets go, and whether it goes up; None for moves
/// and wheel turns, which hold nothing
fn held(inject: Inject) -> Option<(Held, bool)> {
    match inject {
        Inject::Key { scan, extended, up } => Some((Held::Scan { extended, scan }, up)),
        Inject::VirtualKey { vk, up } => Some((Held::VirtualKey(vk), up)),
        Inject::Button { button, up } => {
            BUTTONS.iter().position(|b| *b == button).map(|index| (Held::Button(index), up))
        }
        Inject::Move { .. } | Inject::Wheel(_) | Inject::HWheel(_) => None,
    }
}

impl Held {
    fn release(self) -> Inject {
        match self {
            Held::Scan { extended, scan } => Inject::Key { scan, extended, up: true },
            Held::VirtualKey(vk) => Inject::VirtualKey { vk, up: true },
            Held::Button(index) => Inject::Button { button: BUTTONS[index], up: true },
        }
    }

    /// Keys first, then Ctrl, Shift, Alt and the Windows keys, then buttons
    fn group(self) -> u8 {
        match self {
            Held::Scan { scan: 0x1D | 0x38, .. }
            | Held::Scan { scan: 0x2A | 0x36, extended: false }
            | Held::Scan { scan: 0x5B | 0x5C, extended: true } => 1,
            Held::Scan { .. } | Held::VirtualKey(_) => 0,
            Held::Button(_) => 2,
        }
    }
}

/// The keys and buttons held down by injected input, one entry per key
/// whatever device pressed it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldSet {
    held: BTreeSet<Held>,
}

impl HeldSet {
    /// Follows inputs that were taken, in order; true when the set changed
    pub fn apply(&mut self, injected: &[Inject]) -> bool {
        let mut changed = false;
        for (key, up) in injected.iter().filter_map(|&i| held(i)) {
            changed |= if up { self.held.remove(&key) } else { self.held.insert(key) };
        }
        changed
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// The inputs that let go of everything held: keys first, then Ctrl,
    /// Shift, Alt and the Windows keys, then mouse buttons
    pub fn releases(&self) -> Vec<Inject> {
        let mut all: Vec<Held> = self.held.iter().copied().collect();
        all.sort_by_key(|h| h.group());
        all.into_iter().map(Held::release).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(scan: u16, extended: bool, up: bool) -> Inject {
        Inject::Key { scan, extended, up }
    }

    fn pressed() -> Vec<Inject> {
        let mut all: Vec<Inject> = BUTTONS.iter().map(|&button| Inject::Button { button, up: false }).collect();
        all.push(Inject::VirtualKey { vk: 0xB3, up: false });
        for scan in [0x5C, 0x5B, 0x38, 0x36, 0x2A, 0x1D, 0x1E] {
            all.extend([key(scan, true, false), key(scan, false, false)]);
        }
        all
    }

    #[test]
    fn keys_go_up_before_modifiers_and_buttons() {
        let mut set = HeldSet::default();
        assert!(set.apply(&[
            Inject::Button { button: MouseButton::Left, up: false },
            key(0x2A, false, false),
            key(0x1E, false, false),
            Inject::Move { dx: 1, dy: 1 },
        ]));
        // A repeat changes nothing
        assert!(!set.apply(&[key(0x1E, false, false), Inject::Wheel(120)]));
        assert_eq!(set.len(), 3);
        let releases = set.releases();
        assert_eq!(
            releases,
            [key(0x1E, false, true), key(0x2A, false, true), Inject::Button { button: MouseButton::Left, up: true }]
        );
        assert!(set.apply(&releases));
        assert!(set.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn it_answers_as_the_windows_set() {
        let (mut ours, mut windows) = (HeldSet::default(), win_sys::hid_guard::HeldSet::default());
        let all = pressed();
        assert_eq!(ours.apply(&all), windows.apply(&all));
        assert_eq!((ours.len(), ours.releases()), (windows.len(), windows.releases()));
        let half = [key(0x1E, true, true), key(0x1E, true, true), Inject::VirtualKey { vk: 0xB3, up: true }];
        for input in half {
            assert_eq!(ours.apply(&[input]), windows.apply(&[input]));
        }
        assert_eq!((ours.len(), ours.releases()), (windows.len(), windows.releases()));
    }

    #[test]
    fn everything_pressed_is_released_once() {
        let mut set = HeldSet::default();
        set.apply(&pressed());
        assert_eq!(set.len(), pressed().len());
        set.apply(&set.releases());
        assert!(set.is_empty());
    }
}
