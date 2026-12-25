//! What the core takes from Windows: its calls by role, one trait each, and
//! their data types. The core keeps them as `Arc<dyn Os>` ([`Os`]: all roles
//! together), which the program hands in at start
//! (`bluecaster_core::os_hooks::install`).
//!
//! - [`adapters`]: the present USB devices, their place in the USB tree and
//!   their power settings, role [`Adapters`]
//! - [`input`]: the volume key and Ctrl+Alt+Del, role [`Input`]
//! - [`names`]: the computer's name and the user's languages, role [`Names`]
//! - [`old_names`]: names older versions left in Windows
//! - [`power`]: sleep and resume, the power settings, role [`Power`]
//! - [`process`]: this process: its clock, its cost, its priority, role
//!   [`Process`]
//! - [`radios`]: Windows' own Bluetooth, role [`Radios`]
//! - [`secrets`]: the encrypted files, role [`Secrets`]
//! - [`system`]: what Windows is and what runs on it, role [`System`]
//! - [`wifi`]: the PC's Wi-Fi channels, role [`Wifi`]
//!
//! os-host implements the traits on win-sys, which uses these data types in
//! its own calls and re-exports them at their old paths.
//!
//! Never add here: a call into Windows, a dependency on win-sys, windows or
//! wasapi, or unsafe code. Nor a call that a stream makes for every packet or
//! audio block: that stays a direct call in the crate that owns the device.

#![forbid(unsafe_code)]

pub mod adapters;
#[cfg(feature = "fake")]
pub mod fake;
pub mod input;
pub mod names;
pub mod old_names;
pub mod power;
pub mod process;
pub mod radios;
pub mod secrets;
pub mod system;
pub mod wifi;

pub use adapters::Adapters;
pub use input::Input;
pub use names::Names;
pub use power::Power;
pub use process::Process;
pub use radios::Radios;
pub use secrets::Secrets;
pub use system::System;
pub use wifi::Wifi;

/// Everything the core takes from Windows: all roles together. Implemented
/// for every type that has the roles. Code that needs one role takes that
/// role's trait.
pub trait Os: Adapters + Input + Names + Power + Process + Radios + Secrets + System + Wifi {}

impl<T> Os for T where T: Adapters + Input + Names + Power + Process + Radios + Secrets + System + Wifi {}

/// A call Windows refused
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsError {
    /// Windows' error code (an HRESULT)
    pub code: u32,
    /// The error as the log shows it
    pub text: String,
}

impl std::fmt::Display for OsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for OsError {}
