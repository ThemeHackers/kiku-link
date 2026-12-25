//! Names BlueCaster's older versions (A2DP Windows Bridge) gave Windows, to
//! find what they left. `bluecaster_core::compat` lists them all, with when
//! each can go.

/// The mutex v1 holds while its GUI runs (also listed in bluecaster_core::compat;
/// keep while v1 users may still update: 6–12 months after 3.0.0)
pub const V1_MUTEX_NAME: &str = "A2DPWB_SingleInstance";

/// The value name v1 (A2DPWB.exe) and 2.0.x (a2dpwb-core.exe) used. The core
/// moves an entry of its own (or of v1) under it to the new name
/// (win_sys::autostart::VALUE_NAME) at start and leaves any other program's
/// alone. Can be removed 6–12 months after 3.0.0.
pub const OLD_VALUE_NAME: &str = "A2DPWB";

/// The key A2DPWB 2.0.x's installer wrote SetupLanguage to; still read
/// when the new key (win_sys::locale::REGISTRY_KEY) has none (an install
/// before 3.0.0). Can be removed 6–12 months after 3.0.0.
pub const OLD_REGISTRY_KEY: &str = r"Software\A2DPWB";
