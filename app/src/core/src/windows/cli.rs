//! The command line's options that need Windows: its list of paired devices,
//! the session agent, the IPC pipe and the input helper.
//! portable/cli.rs has the same functions for the other systems.

use std::sync::{Arc, Mutex};

use bluecaster_core::Service;
use win_sys::bt_paired::{self, PairedDevice};

use super::Args;

/// The transport's names in the output
pub const USB_TRANSPORT: &str = "USB (WinUSB)";
pub const USB_DRIVER: &str = "WinUSB";

/// What `--help` says about options this system lacks
pub const USAGE_NOTE: &str = "";

/// The option of `a` this system cannot do
pub fn unavailable(a: &Args) -> Option<&'static str> {
    a.hci_socket.is_some().then_some("--hci-socket")
}

/// -l; the exit code
pub fn list_paired() -> i32 {
    // Windows' list only: no service, no adapter
    match bt_paired::paired_devices() {
        Ok(devices) => {
            print_paired(&devices);
            outln!("\nDone.");
            0
        }
        Err(e) => {
            eoutln!("BluetoothFindFirstDevice failed: {e}");
            1
        }
    }
}

/// Without -d, v1: the first Windows-paired device that is an A2DP sink by
/// its class of device (works while the adapter has WinUSB: Windows
/// remembers its paired devices); its address and name. None: what to do
/// was printed.
pub fn first_paired() -> Option<([u8; 6], String)> {
    outln!("Scanning for Bluetooth audio devices...");
    let devices = match bt_paired::paired_devices() {
        Ok(devices) => devices,
        Err(e) => {
            eoutln!("BluetoothFindFirstDevice failed: {e}");
            Vec::new()
        }
    };
    print_paired(&devices);
    match bt_paired::first_a2dp_sink(&devices) {
        Some(d) => {
            outln!("Auto-selected device: {} ({})", d.name, d.address_string());
            Some((d.address, d.name.clone()))
        }
        None => {
            eoutln!(
                "No Bluetooth audio device found.\n\
                 Use -d XX:XX:XX:XX:XX:XX to specify the device address.\n\
                 (Find the address in Windows Settings > Bluetooth before switching to WinUSB,\n\
                 or list the devices nearby with --scan)"
            );
            None
        }
    }
}

/// v1's listing of the Windows-paired devices (BtDeviceDiscovery::
/// print_devices)
fn print_paired(devices: &[PairedDevice]) {
    if devices.is_empty() {
        outln!("No paired Bluetooth devices found");
        return;
    }
    for d in devices {
        outln!("  [{}] {} ({})", if d.is_a2dp_sink() { "A2DP" } else { "----" }, d.name, d.address_string());
    }
    outln!("Found {} devices ({} with A2DP Sink)", devices.len(), devices.iter().filter(|d| d.is_a2dp_sink()).count());
}

/// --session-agent: the session's work runs in the session agent
pub fn use_session_agent() -> Result<(), String> {
    crate::agent::use_agent()
}

/// --ipc: the IPC pipe of this test instance, for the run (the emulator's
/// RFCOMM passthrough and button cases)
pub fn serve_ipc(service: Arc<Service>, sampler: bool) {
    let spawned = std::thread::Builder::new().name("ipc".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
            Ok(rt) => rt,
            Err(e) => return eoutln!("IPC runtime: {e}"),
        };
        let sid = match win_sys::pipe::current_user_sid() {
            Ok(sid) => sid,
            Err(e) => return eoutln!("cannot read the user SID: {e}"),
        };
        let (name, old_name) = (ipc::pipe_name(&sid), ipc::old_pipe_name(&sid));
        let served =
            rt.block_on(async { crate::server::serve(super::ipc_state(service, sampler), name, old_name).await });
        if let Err(e) = served {
            eoutln!("IPC server: {e}");
        }
    });
    if let Err(e) = spawned {
        eoutln!("IPC thread: {e}");
    }
}

/// --hid-helper-record: the input goes through a real input helper that
/// only records it (debug builds). The lines it records, or the exit code
/// once why not was printed.
pub fn record_input_helper(service: &Service) -> Result<Arc<Mutex<Vec<String>>>, i32> {
    if !crate::agent::TEST_SWITCHES {
        eoutln!("--hid-helper-record is a test switch of debug builds");
        return Err(2);
    }
    helper_recorder(service).map_err(|e| {
        eoutln!("the input helper's record pipe failed: {e}");
        1
    })
}

/// A pipe the input helper records to (its write end inherited), read on
/// a thread into lines; the helper is enabled with it
fn helper_recorder(service: &Service) -> std::io::Result<Arc<Mutex<Vec<String>>>> {
    use std::io::BufRead;
    let (read, write) = win_sys::input_desktop::inheritable_pipe()?;
    let number = win_sys::input_desktop::handle_number(std::os::windows::io::AsHandle::as_handle(&write));
    // Kept open for the life of this process: each helper inherits it
    std::mem::forget(write);
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    std::thread::Builder::new().name("helper-record".into()).spawn(move || {
        for line in std::io::BufReader::new(read).lines().map_while(Result::ok) {
            sink.lock().unwrap_or_else(|e| e.into_inner()).push(line);
        }
    })?;
    let exe = std::env::current_exe()?;
    service.enable_input_helper(exe, Some(number));
    Ok(lines)
}
