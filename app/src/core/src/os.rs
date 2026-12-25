//! What the core takes from the system (os-api), handed in from os-host

use std::sync::Arc;

/// The first step of every mode of this program (and of its tests that use
/// the core), before anything uses the core or the crates below it
pub(crate) fn install() {
    bluecaster_core::os_hooks::install(Arc::new(host()));
}

/// The system this program runs on
#[cfg(any(windows, not(test)))]
pub(crate) fn host() -> os_host::HostOs {
    os_host::HostOs {}
}

/// Off Windows the unit tests run on the stand-in. Pairing files written on
/// the real system would leave a key in the user's keystore under the app's
/// own name. macOS ties the key to the program that made it, so the app would
/// then have to ask the user for access to it.
#[cfg(all(test, not(windows)))]
pub(crate) fn host() -> os_api::fake::FakeOs {
    os_api::fake::FakeOs::default()
}

#[cfg(all(test, not(windows)))]
mod stand_in_tests {
    #[test]
    fn the_tests_leave_the_users_keystore_alone() {
        super::install();
        let dir = std::env::temp_dir().join(format!("bluecaster-os-test-{}", std::process::id()));
        let file = dir.join("keys");
        bt_store::link_keys::store(&file, &[1, 2, 3, 4, 5, 6], &[7; 16], 4);
        // The stand-in's mark. The real system writes KEYSTORE_MAGIC, or plain
        // text without a keystore.
        assert!(std::fs::read(&file).unwrap().starts_with(os_api::secrets::MAGIC.as_slice()));
        assert!(crate::system::dpapi::read_secret(&file).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, windows))]
mod tests {
    /// Both cores of classic surround compare these times
    #[test]
    fn the_clicks_run_on_the_clock_every_process_shares() {
        super::install();
        for _ in 0..100 {
            let before = win_sys::perf::steady_us();
            let now = pipeline::clicks::now_us();
            let after = win_sys::perf::steady_us();
            // The two reads the clocks were tied by are a moment apart
            assert!(before <= now + 50 && now <= after + 50, "{before} {now} {after}");
        }
    }
}
