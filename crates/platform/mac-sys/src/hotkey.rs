//! Shortcut keys that work in every application, and the characters on the
//! keyboard's keys.
//!
//! RegisterEventHotKey asks for no permission, unlike an event tap or a
//! global monitor: the application learns of its own keys only. It is part
//! of what Carbon still offers to 64-bit programs. The presses come through
//! the run loop of the main thread, which the application runs.
//!
//! Not run on a Mac yet.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use objc2::MainThreadMarker;

use crate::Error;

/// The modifiers of [`HotKeys::register`] (Events.h: cmdKey, shiftKey,
/// optionKey, controlKey)
pub const COMMAND: u32 = 1 << 8;
pub const SHIFT: u32 = 1 << 9;
pub const OPTION: u32 = 1 << 11;
pub const CONTROL: u32 = 1 << 12;

const fn four(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

/// The keys are this program's (EventHotKeyID)
const SIGNATURE: u32 = four(b"BCas");
const EVENT_CLASS_KEYBOARD: u32 = four(b"keyb");
const EVENT_HOT_KEY_PRESSED: u32 = 5;
const PARAM_DIRECT_OBJECT: u32 = four(b"----");
const TYPE_HOT_KEY_ID: u32 = four(b"hkid");
const NO_ERR: i32 = 0;
const EVENT_NOT_HANDLED: i32 = -9874;

const KEY_ACTION_DOWN: u16 = 0;
const NO_DEAD_KEYS: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

type EventHandler = unsafe extern "C" fn(call: *mut c_void, event: *mut c_void, data: *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;

    fn GetEventDispatcherTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandler,
        types: usize,
        list: *const EventTypeSpec,
        data: *mut c_void,
        installed: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(handler: *mut c_void) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        wanted: u32,
        actual: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        registered: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(key: *mut c_void) -> i32;

    fn TISCopyCurrentKeyboardLayoutInputSource() -> *const c_void;
    fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        max: usize,
        length: *mut usize,
        text: *mut u16,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

fn check(call: &'static str, status: i32) -> Result<(), Error> {
    if status == NO_ERR { Ok(()) } else { Err(Error { call, code: status }) }
}

type Pressed = Box<dyn Fn(u32)>;

/// Tells of the presses of the registered keys until it is dropped. Bound to
/// the main thread (not `Send`).
pub struct HotKeys {
    handler: *mut c_void,
    /// From Box::into_raw: the handler reads it
    pressed: *mut Pressed,
}

impl HotKeys {
    /// `pressed` gets the id of the key pressed, on the main thread, once
    /// however long the key is held
    pub fn new(pressed: impl Fn(u32) + 'static) -> Result<HotKeys, Error> {
        MainThreadMarker::new().ok_or(Error { call: "MainThreadMarker::new", code: 0 })?;
        let pressed: *mut Pressed = Box::into_raw(Box::new(Box::new(pressed)));
        let mut handler = ptr::null_mut();
        let kind = EventTypeSpec { class: EVENT_CLASS_KEYBOARD, kind: EVENT_HOT_KEY_PRESSED };
        // SAFETY: on the main thread. `kind` is one entry and is copied.
        // `pressed` stays until the handler is removed (Drop).
        let status = unsafe {
            InstallEventHandler(GetEventDispatcherTarget(), on_event, 1, &raw const kind, pressed.cast(), &mut handler)
        };
        // On an error the drop frees `pressed`
        let keys = HotKeys { handler, pressed };
        check("InstallEventHandler", status).map(|()| keys)
    }

    /// Registers the key with the code `code` (kVK_*) and `modifiers`
    /// ([`COMMAND`], ...), known as `id` until the result is dropped
    pub fn register(&self, id: u32, code: u32, modifiers: u32) -> Result<HotKey, Error> {
        let mut key = ptr::null_mut();
        let id = EventHotKeyID { signature: SIGNATURE, id };
        // SAFETY: on the main thread, as `self` is not Send; the call writes
        // one pointer to `key`
        let status = unsafe { RegisterEventHotKey(code, modifiers, id, GetEventDispatcherTarget(), 0, &mut key) };
        check("RegisterEventHotKey", status)?;
        Ok(HotKey { key, _main_thread: PhantomData })
    }
}

impl Drop for HotKeys {
    fn drop(&mut self) {
        // SAFETY: the handler is ours, or null when it was not installed.
        // Without it nothing reads `pressed`, which came from Box::into_raw.
        // The handler does not run now: both belong to the main thread.
        unsafe {
            if !self.handler.is_null() {
                RemoveEventHandler(self.handler);
            }
            drop(Box::from_raw(self.pressed));
        }
    }
}

/// A registered key until it is dropped
pub struct HotKey {
    key: *mut c_void,
    _main_thread: PhantomData<*const ()>,
}

impl Drop for HotKey {
    fn drop(&mut self) {
        // SAFETY: the key is ours and registered; on the main thread
        unsafe { UnregisterEventHotKey(self.key) };
    }
}

unsafe extern "C" fn on_event(_call: *mut c_void, event: *mut c_void, data: *mut c_void) -> i32 {
    let mut id = EventHotKeyID { signature: 0, id: 0 };
    // SAFETY: the event is valid during this call, and an EventHotKeyID is
    // what a parameter of this type is
    let status = unsafe {
        GetEventParameter(
            event,
            PARAM_DIRECT_OBJECT,
            TYPE_HOT_KEY_ID,
            ptr::null_mut(),
            size_of::<EventHotKeyID>(),
            ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != NO_ERR || id.signature != SIGNATURE {
        return EVENT_NOT_HANDLED;
    }
    // SAFETY: HotKeys::new gave it, and Drop removes the handler first
    let pressed = unsafe { &*data.cast::<Pressed>() };
    // A panic must not unwind into Carbon. Its hook has reported it.
    let _ = catch_unwind(AssertUnwindSafe(|| pressed(id.id)));
    NO_ERR
}

/// What a key types in the keyboard layout chosen now
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCharacter {
    /// kVK_*
    pub code: u16,
    pub plain: char,
    /// With Shift
    pub shifted: char,
}

/// The keys that type a character, without the numeric keypad's. `command`:
/// as while Command is held, which some layouts change (Dvorak - QWERTY). A
/// layout without Latin letters has them only then, so they are read that
/// way for every shortcut. Empty off the main thread.
pub fn characters(command: bool) -> Vec<KeyCharacter> {
    /// The highest code of a key
    const LAST: u16 = 127;
    /// The keypad (kVK_ANSI_Keypad*)
    const KEYPAD: std::ops::RangeInclusive<u16> = 65..=92;
    if MainThreadMarker::new().is_none() {
        return Vec::new();
    }
    // SAFETY: on the main thread, which these calls ask for. The source is
    // ours (Copy) and keeps the layout's data until it is released below.
    let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
    if source.is_null() {
        return Vec::new();
    }
    // SAFETY: the source is valid; the key is a constant of the system
    let data = unsafe { TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) };
    let mut keys = Vec::new();
    if !data.is_null() {
        // SAFETY: the property is a CFData that holds a UCKeyboardLayout
        let layout = unsafe { CFDataGetBytePtr(data) };
        let translate = |code: u16, command: bool, shift: bool| {
            let modifiers = (if command { COMMAND } else { 0 } | if shift { SHIFT } else { 0 }) >> 8;
            let (mut dead_keys, mut length, mut text) = (0u32, 0usize, [0u16; 4]);
            // SAFETY: the layout is valid (above). The call writes at most
            // `text.len()` units to `text`.
            let status = unsafe {
                UCKeyTranslate(
                    layout,
                    code,
                    KEY_ACTION_DOWN,
                    modifiers,
                    LMGetKbdType().into(),
                    NO_DEAD_KEYS,
                    &mut dead_keys,
                    text.len(),
                    &mut length,
                    text.as_mut_ptr(),
                )
            };
            let text = text.get(..length).filter(|_| status == NO_ERR)?;
            let mut characters = char::decode_utf16(text.iter().copied());
            let character = characters.next()?.ok()?;
            characters.next().is_none().then_some(character)
        };
        // Key 0 is A on the American keyboard
        let command = command || translate(0, false, false).is_some_and(|c| !c.is_ascii());
        keys.extend((0..=LAST).filter(|code| !KEYPAD.contains(code)).filter_map(|code| {
            let plain = translate(code, command, false).filter(|c| !c.is_control() && *c != ' ')?;
            Some(KeyCharacter { code, plain, shifted: translate(code, command, true).unwrap_or(plain) })
        }));
    }
    // SAFETY: the source is ours, and nothing uses it any more
    unsafe { CFRelease(source) };
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    // Both need the main thread, which runs no tests
    #[test]
    fn another_thread_gets_nothing() {
        std::thread::spawn(|| {
            assert!(HotKeys::new(|_| {}).is_err());
            assert!(characters(false).is_empty());
        })
        .join()
        .unwrap();
    }
}
