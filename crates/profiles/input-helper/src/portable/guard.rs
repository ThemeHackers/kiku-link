//! The guard beside [`LocalSink`](crate::local::LocalSink): none here, as
//! no input goes in that could stay held. Neither type can exist.

use std::convert::Infallible;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::os::HeldSet;

/// The held keys, as the sink writes them and the guard reads them
#[derive(Debug)]
pub struct HeldSection(Infallible);

impl HeldSection {
    pub fn store(&self, _set: &HeldSet) {
        match self.0 {}
    }
}

/// A guard process and the held keys it reads
pub struct HeldGuard(Infallible);

impl HeldGuard {
    /// Fails: not supported on this system
    pub fn start(_exe: &Path) -> io::Result<HeldGuard> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Whether the guard process still runs
    pub fn running(&mut self) -> bool {
        match self.0 {}
    }

    /// The section for the sink of this process
    pub fn section(&self) -> Arc<HeldSection> {
        match self.0 {}
    }
}
