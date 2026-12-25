//! What is the same on every system but Windows: the answers about things
//! only Windows has, the clock, and how a system's own tools are asked. Free
//! functions, which each system's type calls. Std only; the tests run on
//! Windows too. The secrets are in `secret_store`.

use std::io;
use std::process::{Command, Stdio};
use std::time::Duration;
#[cfg(not(target_os = "macos"))]
use std::time::Instant;

use os_api::OsError;
use os_api::power::{PlanUsb, SleepSetup};
use os_api::system::{Hive, RegValue, SecurityProduct, WindowsVersion};

// ---- What is not there yet -----------------------------------------------

/// The code of a call that is not there yet: os-api's codes are HRESULTs,
/// and this is E_NOTIMPL
pub(crate) const NOT_IMPLEMENTED: u32 = 0x8000_4001;

pub(crate) fn not_yet(what: &str) -> OsError {
    OsError { code: NOT_IMPLEMENTED, text: format!("{what}: not implemented on {} yet", std::env::consts::OS) }
}

/// IMAGE_FILE_MACHINE_*, as os-api names a processor architecture
pub(crate) const MACHINE_X64: u16 = 0x8664;
pub(crate) const MACHINE_ARM64: u16 = 0xAA64;

// ---- The system's own tools ----------------------------------------------

/// What a tool of the system prints; None if it does not run or reports an
/// error. Give its full path, so that nothing in PATH takes its place.
#[cfg_attr(target_os = "linux", expect(dead_code, reason = "Linux answers from files"))]
pub(crate) fn ask(tool: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(tool).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The first line of a tool's answer without the space around it; None if
/// that leaves nothing
pub(crate) fn one_line(text: &str) -> Option<String> {
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

// ---- The clock -----------------------------------------------------------

/// os-api's `steady_moment`, except on macOS, where mac-sys asks the clock
/// itself. `Instant` is the right clock already: std reads CLOCK_MONOTONIC on
/// Linux, which every process shares and nobody can set. Std gives out no
/// number for it except in its `Debug` text, so that is read, until a crate
/// with unsafe code can ask the clock itself.
///
/// Should a later Rust word it differently, the date's clock stands in.
/// Every process of one build then does the same, but their times drift
/// apart when that clock is set, or the computer sleeps, between their
/// starts. This module's test fails in that case.
#[cfg(not(target_os = "macos"))]
pub(crate) fn steady_moment() -> (Instant, u64) {
    let now = Instant::now();
    let us = instant_us(&format!("{now:?}")).unwrap_or_else(|| {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros().try_into().unwrap_or(0))
    });
    (now, us)
}

/// The clock reading in microseconds of an `Instant` as its `Debug` prints
/// it on macOS and Linux
/// (`Instant { tv_sec: 5, tv_nsec: 250000000 }`)
#[cfg(any(not(target_os = "macos"), test))]
pub(crate) fn instant_us(debug: &str) -> Option<u64> {
    let field = |name: &str| -> Option<u64> {
        let rest = debug.split_once(name)?.1;
        rest[..rest.find([',', ' ', '}'])?].parse().ok()
    };
    field("tv_sec: ")?.checked_mul(1_000_000)?.checked_add(field("tv_nsec: ")? / 1_000)
}

// ---- What only Windows has -----------------------------------------------

/// Only Windows has Ctrl+Alt+Del as a protected key
pub(crate) fn software_sas_policy() -> Option<u32> {
    None
}

pub(crate) fn send_sas_as_service() -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "only Windows has Ctrl+Alt+Del as a protected key"))
}

/// Power plans
pub(crate) fn plan_usb() -> PlanUsb {
    PlanUsb::default()
}

/// Fast startup and Modern Standby
pub(crate) fn sleep_setup() -> SleepSetup {
    SleepSetup::default()
}

/// A timer resolution that programs change for each other
pub(crate) fn timer_resolution() -> Option<Duration> {
    None
}

/// The session Windows keeps for services
pub(crate) fn in_service_session() -> bool {
    false
}

/// This is not Windows: every field stays empty
pub(crate) fn windows_version() -> WindowsVersion {
    WindowsVersion::default()
}

pub(crate) fn reg_key_exists(_hive: Hive, _key: &str) -> bool {
    false
}

pub(crate) fn reg_string(_hive: Hive, _key: &str, _name: &str) -> RegValue<()> {
    RegValue::Missing
}

/// Windows Security's list
pub(crate) fn security_products() -> Result<Vec<SecurityProduct>, String> {
    Err("only Windows keeps a list of them".to_owned())
}

/// A setting of Microsoft Defender
pub(crate) fn controlled_folder_access() -> RegValue<u32> {
    RegValue::Missing
}

/// A setting of Windows
pub(crate) fn memory_integrity() -> RegValue<u32> {
    RegValue::Missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tools_one_line_answer() {
        assert_eq!(one_line("My Mac\n").as_deref(), Some("My Mac"));
        assert_eq!(one_line("\n"), None);
        assert_eq!(one_line(""), None);
    }

    #[test]
    fn the_reading_of_a_clock() {
        assert_eq!(instant_us("Instant { tv_sec: 5, tv_nsec: 250000999 }"), Some(5_250_000));
        // Another system's, or a later Rust's
        assert_eq!(instant_us("Instant { t: 12.5s }"), None);
    }

    /// The number comes from the clock every process shares, not from the
    /// stand-in
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn the_moment_is_read_from_the_steady_clock() {
        let (at, us) = steady_moment();
        assert_eq!(instant_us(&format!("{at:?}")), Some(us));
    }
}
