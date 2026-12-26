//! BlueCaster addition (see SOURCE.txt): the thread that receives the
//! completions of all transfers on Linux. [`on_start`] has it run a given
//! function first (BlueCaster raises its priority). Without that it runs as
//! in upstream nusb.

use std::any::Any;
use std::sync::OnceLock;

/// What the function returns is kept for as long as the thread lives
pub type OnStart = fn() -> Option<Box<dyn Any>>;

static ON_START: OnceLock<OnStart> = OnceLock::new();

/// Sets the function, once per process: the first one stays. The thread
/// starts with the first device opened, so call this before.
pub fn on_start(run: OnStart) {
    let _ = ON_START.set(run);
}

pub(crate) fn started() -> Option<Box<dyn Any>> {
    ON_START.get().and_then(|run| run())
}
