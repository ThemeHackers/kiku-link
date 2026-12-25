//! The input types under one name. They are hid-types'; on Windows win-sys,
//! which sends them, re-exports them.

#[cfg(not(windows))]
pub use hid_types::{Inject, MouseButton};
#[cfg(windows)]
pub use win_sys::input_inject::{Inject, MouseButton};
