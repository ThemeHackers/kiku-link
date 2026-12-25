//! What the sinks' seams call in Windows: `SendInput` and its companions
//! (win_sys::input_inject) and the input desktop (win_sys::input_desktop)

use std::io;

use win_sys::input_inject::Inject;

use crate::desktop::DesktopApi;
use crate::engine::{Injector, Refused};
use crate::local::LocalInjector;

/// Windows' lock keys (hid_input::leds mask)
pub fn lock_keys() -> Option<u8> {
    Some(win_sys::input_inject::lock_keys())
}

/// The real one: `SendInput`, `GetKeyState`, `GetLastInputInfo`
pub struct WindowsInjector;

impl LocalInjector for WindowsInjector {
    fn send(&self, batch: &[Inject]) -> Result<usize, (usize, String)> {
        win_sys::input_inject::send(batch).map_err(|e| {
            let why = e.to_string();
            let win_sys::input_inject::InjectError::Partial { inserted, .. } = e;
            (inserted, why)
        })
    }

    fn lock_keys(&self) -> Option<u8> {
        lock_keys()
    }

    fn tick(&self) -> Option<u32> {
        Some(win_sys::input_inject::tick_now())
    }

    fn input_since(&self, tick: u32) -> Option<bool> {
        win_sys::input_inject::input_since(tick)
    }
}

/// `SendInput` (win_sys::input_inject) on the injecting thread
pub struct SendInputInjector;

impl Injector for SendInputInjector {
    fn inject(&mut self, batch: &[Inject]) -> Result<usize, Refused> {
        win_sys::input_inject::send(batch).map_err(|e| {
            let access_denied = win_sys::input_desktop::is_access_denied(&e);
            let win_sys::input_inject::InjectError::Partial { inserted, .. } = e;
            Refused { taken: inserted, access_denied }
        })
    }

    fn lock_keys(&mut self) -> u8 {
        win_sys::input_inject::lock_keys()
    }

    fn tick(&mut self) -> Option<u32> {
        Some(win_sys::input_inject::tick_now())
    }

    fn input_since(&mut self, tick: u32) -> Option<bool> {
        win_sys::input_inject::input_since(tick)
    }
}

/// The real calls (win_sys::input_desktop)
pub struct Win32;

impl DesktopApi for Win32 {
    type Desktop = win_sys::input_desktop::InputDesktop;

    fn open_input(&mut self) -> io::Result<Self::Desktop> {
        win_sys::input_desktop::InputDesktop::open()
    }

    fn name(&self, d: &Self::Desktop) -> io::Result<String> {
        d.name()
    }

    fn attach(&mut self, d: &Self::Desktop) -> io::Result<()> {
        d.attach_current_thread()
    }
}
