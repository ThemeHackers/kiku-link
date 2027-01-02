//! What the core's state and its requests need of Windows (win-sys), under
//! one path. portable/system.rs has the same names for the other systems.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use tokio::net::windows::named_pipe::NamedPipeClient;
pub(crate) use win_sys::{autostart, bt_paired, bt_radios, dpapi, driver, process, usb_adapters, wlan};

/// The system's version, for the diagnostic bundle
pub(crate) fn version() -> String {
    format!("Windows build {}", audio_capture::windows_build())
}

/// `cmd` opens no console window
pub(crate) fn no_window(cmd: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// `cmd` runs on when this process and its console end
pub(crate) fn detach(cmd: &mut Command) {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

/// Where this user's core of `instance` is reached: its pipe, which does not
/// depend on the core's data folder
pub(crate) fn core_address(_data_dir: &Path, instance: &str) -> Result<String, String> {
    let sid = win_sys::pipe::current_user_sid().map_err(|e| format!("user SID: {e}"))?;
    Ok(format!(r"\\.\pipe\bluecaster-{sid}-{instance}"))
}

/// Connects to the core at `address` ([`core_address`])
pub(crate) async fn open_core(address: &str) -> io::Result<NamedPipeClient> {
    win_sys::pipe_peer::open_client(address)
}

/// The window that is started next may come to the front: after a click on
/// the tray's menu or a shortcut key, which let this process do so
pub(crate) fn allow_foreground() {
    win_sys::notify::allow_foreground_for_click();
}
