//! An operating system without the service add-on. The service is a
//! Windows service, so elsewhere there is none to find and no pipe of one
//! to check: `check_service_pipe` exists on Windows only.

use std::path::PathBuf;

use crate::state::{ServiceRecord, ServiceState};

/// The core's program file, which has no suffix here
pub const CORE_EXE: &str = "bluecaster-core";

/// The program the real service may run: none, so no program is trusted as
/// the service's
pub fn service_core() -> Option<PathBuf> {
    None
}

/// The service's record: there is no service
pub fn service_record() -> ServiceRecord {
    ServiceRecord::NotInstalled
}

/// The service add-on's state: there is no service
pub fn service_state() -> ServiceState {
    ServiceState::NotInstalled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_no_service_and_no_program_to_trust() {
        assert_eq!(service_record(), ServiceRecord::NotInstalled);
        assert_eq!(service_state(), ServiceState::NotInstalled);
        assert_eq!(service_core(), None);
    }

    /// Clients look for this file beside their own program
    #[test]
    fn the_core_has_no_windows_suffix() {
        assert_eq!(std::path::Path::new(CORE_EXE).extension(), None);
    }
}
