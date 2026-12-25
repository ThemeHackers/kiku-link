//! The guard beside [`LocalSink`](crate::local::LocalSink): a process that
//! releases the held keys in Windows if this one dies with keys held
//! (win_sys::hid_guard)

use std::io;
use std::path::Path;
use std::sync::Arc;

/// The held keys, as the sink writes them and the guard reads them
pub use win_sys::hid_guard::HeldSection;

/// A guard process and the held keys it reads. Dropping it tells the guard
/// to exit without releasing anything.
pub struct HeldGuard {
    section: Arc<HeldSection>,
    process: win_sys::hid_guard::Guard,
}

impl HeldGuard {
    /// Starts `exe` as this process's guard, with a new section
    pub fn start(exe: &Path) -> io::Result<HeldGuard> {
        let section = HeldSection::create()?;
        let process = win_sys::hid_guard::Guard::spawn(exe, None, &section, None)?;
        Ok(HeldGuard { section: Arc::new(section), process })
    }

    /// Whether the guard process still runs
    pub fn running(&mut self) -> bool {
        self.process.running()
    }

    /// The section for the sink of this process
    pub fn section(&self) -> Arc<HeldSection> {
        self.section.clone()
    }
}
