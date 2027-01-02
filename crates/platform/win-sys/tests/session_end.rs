//! What the resident core relies on when Windows ends the session (shutdown,
//! signing out): tao tells the event loop's handler (LoopDestroyed), waits
//! for it, and only then ends the process. The adapter is released there
//! (resident.rs of bluecaster-core-exe).
//!
//! Here because the messages need unsafe calls, which that crate has none of.
//!
//! The real core is not started here: it would refresh the user's own "start
//! with Windows" entry. A copy of this test program runs a bare event loop.

#![cfg(windows)]

use std::process::Command;
use std::time::Duration;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::EventLoopBuilderExtWindows;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, SendMessageW, WM_ENDSESSION, WM_QUERYENDSESSION};
use windows::core::BOOL;

const RELEASED: &str = "BLUECASTER_TEST_RELEASED";

#[test]
fn the_handler_finishes_before_the_process_ends() {
    let file = std::env::temp_dir().join(format!("bc-session-end-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_session_that_ends", "--ignored"])
        .env(RELEASED, &file)
        .status()
        .unwrap();
    let released = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    assert!(status.success());
    assert_eq!(released.unwrap(), "released");
}

/// Sends the messages of a session's end to this thread's windows, as
/// Windows does; the process ends in it
#[test]
#[ignore = "the other test runs it in a process of its own"]
fn a_session_that_ends() {
    let Some(file) = std::env::var_os(RELEASED) else { return };
    // SAFETY: plain call
    let thread = unsafe { GetCurrentThreadId() };
    EventLoopBuilder::<()>::with_user_event().with_any_thread(true).build().run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    // SAFETY: the callback matches the type and keeps nothing
                    let _ = unsafe { EnumThreadWindows(thread, Some(end_session), LPARAM(0)) };
                    // Not ended: the other test fails
                    std::process::exit(3);
                });
            }
            Event::LoopDestroyed => {
                // As long as an HCI Reset on close may take
                std::thread::sleep(Duration::from_millis(1500));
                std::fs::write(&file, "released").unwrap();
            }
            _ => {}
        }
    })
}

unsafe extern "system" fn end_session(window: windows::Win32::Foundation::HWND, _: LPARAM) -> BOOL {
    // SAFETY: a window of this process; the messages carry no pointers
    unsafe {
        SendMessageW(window, WM_QUERYENDSESSION, Some(WPARAM(0)), Some(LPARAM(0)));
        SendMessageW(window, WM_ENDSESSION, Some(WPARAM(1)), Some(LPARAM(0)));
    }
    true.into()
}
