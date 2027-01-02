//! kikulink-core: KikuLink's core as a program. On Windows
//! (windows/start.rs) it is the resident process (core service, tray, IPC
//! for the UI), and `--cli` runs the command line instead (same core, no
//! tray, and the IPC only with `--ipc`). On other systems
//! (portable/start.rs) the resident process shows a tray icon on Linux
//! (portable/tray.rs), and none on macOS.
//!
//! A module declared for Windows alone below belongs to the tray, the
//! session agent or the Windows service. What the other modules need of
//! Windows is in `system`, or in a module with a twin in portable/.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

mod alerts;
mod adapter_switch;
mod bundle;
mod classic;
mod cli;
mod client;
mod crashes;
mod diagnostics;
#[cfg_attr(not(windows), path = "portable/driver.rs")]
mod driver;
mod gaia;
mod gatt;
mod handover;
#[cfg_attr(not(windows), path = "portable/headless.rs")]
mod headless;
#[cfg(not(target_os = "linux"))]
#[cfg_attr(not(windows), path = "portable/hotkeys.rs")]
mod hotkeys;
mod idle_listen;
mod logging;
mod os;
mod pairing;
mod processes;
mod play_record;
mod quit;
mod resync;
mod rfcomm;
#[cfg_attr(not(windows), path = "portable/rules.rs")]
mod rules;
mod running;
mod sampler;
mod server;
mod settings_backup;
#[cfg_attr(windows, path = "windows/start.rs")]
#[cfg_attr(not(windows), path = "portable/start.rs")]
mod start;
// The parts for the tray, the start with the system and the service are
// Windows' own
#[cfg(windows)]
mod setup_package;
#[cfg_attr(not(windows), allow(dead_code))]
mod state;
mod stream_requests;
#[cfg_attr(windows, path = "windows/system.rs")]
#[cfg_attr(not(windows), path = "portable/system.rs")]
mod system;
mod uninstall;
#[cfg_attr(not(windows), path = "portable/usbip.rs")]
mod usbip;
#[cfg_attr(not(windows), path = "portable/vb_cable.rs")]
mod vb_cable;
mod verify;
mod worker;
mod zip;

#[cfg(windows)]
mod agent;
#[cfg(windows)]
mod agent_shell;
#[cfg(windows)]
mod request;
#[cfg(windows)]
mod resident;
#[cfg(windows)]
mod service_host;
#[cfg(windows)]
mod service_setup;
#[cfg(windows)]
mod tray_image;
mod tray_menu;

#[cfg(target_os = "linux")]
#[path = "portable/desktop_keys.rs"]
mod desktop_keys;
#[cfg(target_os = "linux")]
#[path = "portable/tray.rs"]
mod tray;

use pipeline::path_thread;

fn main() {
    // What the core and the crates below it take from the system, before
    // anything uses them (every mode of this program)
    os::install();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The two processes for a second adapter run on a thread for audio paths:
    // they may build one, and this thread has whatever stack the linker gave it.
    //
    // The A2DP sink tool on a second adapter (developer mode), started by a
    // core: logs to its stderr, which that core writes into its own log
    if args.first().map(String::as_str) == Some(kikulink_core::sink_child::CHILD_ARG) {
        logging::init_child();
        std::process::exit(path_thread::run("sink-host", || kikulink_core::sink_child::run_child(&args[1..])));
    }
    // An Auracast broadcast's assistants on a second adapter (developer
    // mode), started by a core: logs to its stderr, as the sink tool's
    if args.first().map(String::as_str) == Some(kikulink_core::assist_child::CHILD_ARG) {
        logging::init_child();
        std::process::exit(path_thread::run("assist-host", || kikulink_core::assist_child::run_child(&args[1..])));
    }
    std::process::exit(start::run(&args));
}

/// The saved devices' names, for the HCI capture to mask wherever they
/// appear (it learns the others from the packets that name a device)
pub(crate) fn know_saved_names(capture: &bt_hci::capture::HciCapture, config: &std::path::Path) {
    let profiles = kikulink_core::profiles::load(config);
    let devices = kikulink_core::devices::load(config).into_iter().chain(kikulink_core::devices::load_le(config));
    let names: Vec<String> = profiles.into_iter().map(|p| p.device_name).chain(devices.map(|d| d.name)).collect();
    capture.know_names(names.iter().map(String::as_str));
}
