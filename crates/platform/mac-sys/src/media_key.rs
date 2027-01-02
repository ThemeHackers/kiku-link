//! The media keys of a keyboard, pressed by this process: whichever app
//! macOS counts as the one that plays gets them, as from a real keyboard.
//! With none, macOS may open Music for the play key.
//!
//! macOS lets only an application with the user's Accessibility permission
//! press keys ([`allowed`], [`ask`]). It drops the others' without an error.

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_graphics::{CGEvent, CGEventTapLocation, CGPreflightPostEventAccess, CGRequestPostEventAccess};
use objc2_foundation::NSPoint;

use crate::Error;

/// The subtype of a system event that carries a media key
/// (NX_SUBTYPE_AUX_CONTROL_BUTTONS in IOKit's IOLLEvent.h)
const AUX_CONTROL_BUTTONS: i16 = 8;

/// The states of a key (NX_KEYDOWN and NX_KEYUP in IOLLEvent.h)
const DOWN: isize = 10;
const UP: isize = 11;

/// A media key, with its number (NX_KEYTYPE_* in IOKit's ev_keymap.h)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    /// Plays, or pauses what plays
    Play = 16,
    Next = 17,
    Previous = 18,
}

/// Whether this application may press keys
pub fn allowed() -> bool {
    CGPreflightPostEventAccess()
}

/// Has macOS ask the user for the permission, unless there is an answer
/// already. True where it is there.
pub fn ask() -> bool {
    CGRequestPostEventAccess()
}

/// Presses and releases a media key
pub fn press(key: MediaKey) -> Result<(), Error> {
    autoreleasepool(|_| {
        let (down, up) = (event(key, DOWN)?, event(key, UP)?);
        for e in [&down, &up] {
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(e));
        }
        Ok(())
    })
}

/// What a system event says of a key: the key, then its state
fn data(key: MediaKey, state: isize) -> isize {
    (key as isize) << 16 | state << 8
}

fn event(key: MediaKey, state: isize) -> Result<objc2::rc::Retained<CGEvent>, Error> {
    NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::SystemDefined,
        NSPoint::new(0.0, 0.0),
        NSEventModifierFlags((state as usize) << 8),
        0.0,
        0,
        None,
        AUX_CONTROL_BUTTONS,
        data(key, state),
        -1,
    )
    .and_then(|e| e.CGEvent())
    .ok_or(Error { call: "NSEvent.otherEvent", code: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_and_its_state_make_one_number() {
        assert_eq!(data(MediaKey::Play, DOWN), 0x10_0A00);
        assert_eq!(data(MediaKey::Next, UP), 0x11_0B00);
        assert_eq!(data(MediaKey::Previous, DOWN), 0x12_0A00);
    }

    /// Made, not posted
    #[test]
    fn the_system_makes_the_events() {
        autoreleasepool(|_| {
            assert!(event(MediaKey::Play, DOWN).is_ok() && event(MediaKey::Play, UP).is_ok());
        });
    }
}
