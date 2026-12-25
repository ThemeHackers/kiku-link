//! A system that BlueCaster cannot pass input to yet: the names of
//! `src/windows/`, each answering "not supported" the way its caller
//! already handles a refusal

use std::io;
use std::path::Path;

use crate::client::{HelperProcess, Launcher};
use crate::input::Inject;
use crate::local::LocalInjector;

mod held;
pub mod helper_process;
pub mod pipe;

pub use held::HeldSet;

/// Why [`SessionLauncher::session`] names none, for the log
pub const NO_SESSION: &str = "not supported on this system";

/// The lock keys: not known, so none are sent to the keyboards
pub fn lock_keys() -> Option<u8> {
    None
}

/// The injector of `LocalSink::new`: takes nothing
pub struct SystemInjector;

impl LocalInjector for SystemInjector {
    fn send(&self, _batch: &[Inject]) -> Result<usize, (usize, String)> {
        Err((0, "not supported on this system".into()))
    }

    fn lock_keys(&self) -> Option<u8> {
        lock_keys()
    }

    fn tick(&self) -> Option<u32> {
        None
    }

    fn input_since(&self, _tick: u32) -> Option<bool> {
        None
    }
}

/// Starts no helper: there is no session one belongs in
pub struct SessionLauncher;

impl Launcher for SessionLauncher {
    fn session(&self) -> Option<u32> {
        None
    }

    fn launch(&self, _exe: &Path, _args: Vec<String>, _session: u32) -> io::Result<Box<dyn HelperProcess>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
