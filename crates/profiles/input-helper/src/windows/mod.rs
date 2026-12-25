//! The Windows side: what `src/portable/` has under the same names for the
//! systems that take no input yet

pub mod helper_process;
mod inject;
pub mod pipe;
mod session;

/// The injector of `LocalSink::new`
pub use inject::WindowsInjector as SystemInjector;
pub use inject::{SendInputInjector, Win32, WindowsInjector, lock_keys};
pub use session::{NO_SESSION, SessionLauncher};
pub use win_sys::hid_guard::HeldSet;
