//! The command line on other systems than Windows: the options that need
//! Windows are refused before anything starts ([`unavailable`]), so what
//! belongs to them here is never reached.

use std::sync::{Arc, Mutex};

use bluecaster_core::Service;
use ipc::socket::SocketFile;
use tokio::net::UnixListener;

use super::Args;
#[cfg(target_os = "linux")]
use crate::system::bt_paired;

/// The transport's names in the output
pub const USB_TRANSPORT: &str = "USB";
pub const USB_DRIVER: &str = "USB";

/// What `--help` says about options this system lacks. The first lines are
/// Linux', where BlueZ tells its paired devices.
macro_rules! usage_note {
    ($paired:literal, $tray:literal) => {
        concat!(
            $paired,
            "
Without --cli, BlueCaster keeps running until you stop it, and other programs
can control it.",
            $tray,
            "

  bluecaster-core            start BlueCaster (Ctrl+C stops it)
                             -u chooses the adapter for this run,
                             --adapter-way how to use it
  bluecaster-core --quit     stop the running BlueCaster and wait until it has stopped
  bluecaster-core --resync   restart the sound of the running BlueCaster to clear a
                             delay that has built up in the headphones
"
        )
    };
}

#[cfg(target_os = "linux")]
pub const USAGE_NOTE: &str = usage_note!(
    "
On Linux, -l lists the devices paired in your system's Bluetooth settings (BlueZ).
Use --scan to list nearby devices.

Not available on this system yet: --session-agent, --hid-inject and
--hid-helper-record.
",
    " On a desktop with a system tray, BlueCaster shows an icon there."
);
#[cfg(not(target_os = "linux"))]
pub const USAGE_NOTE: &str = usage_note!(
    "
Not available on this system yet: -l, --session-agent, --hid-inject and
--hid-helper-record. Use -d to choose the device to stream to. --scan lists nearby devices.
",
    " There is no tray icon on this system."
);

/// The option of `a` this system cannot do
pub fn unavailable(a: &Args) -> Option<&'static str> {
    [
        (a.list && !cfg!(target_os = "linux"), "-l"),
        (a.session_agent, "--session-agent"),
        (a.hid.helper_record, "--hid-helper-record"),
        (a.hci_socket.is_some() && !cfg!(target_os = "linux"), "--hci-socket"),
        // Over --hci-tcp the input is only counted, as on Windows
        (a.hid.inject && a.hci_tcp.is_none(), "--hid-inject"),
    ]
    .into_iter()
    .find_map(|(asked, option)| asked.then_some(option))
}

/// -l; the exit code
#[cfg(target_os = "linux")]
pub fn list_paired() -> i32 {
    match bt_paired::paired_devices() {
        Ok(devices) => {
            super::print_paired(&devices);
            outln!("\nDone.");
            0
        }
        Err(e) => {
            eoutln!("Couldn't read the list of paired devices: {e}");
            1
        }
    }
}

/// -l is refused before this
#[cfg(not(target_os = "linux"))]
pub fn list_paired() -> i32 {
    2
}

/// Without -d: the first audio device paired with BlueZ, with its name.
/// None: what to do was printed.
#[cfg(target_os = "linux")]
pub fn first_paired() -> Option<([u8; 6], String)> {
    let devices = bt_paired::paired_devices().unwrap_or_else(|e| {
        eoutln!("Couldn't read the list of paired devices: {e}");
        Vec::new()
    });
    super::print_paired(&devices);
    let Some(d) = bt_paired::first_a2dp_sink(&devices) else { return no_device() };
    outln!("Auto-selected device: {} ({})", d.name, d.address_string());
    Some((d.address, d.name.clone()))
}

/// Without -d: the system's paired devices are not read here
#[cfg(not(target_os = "linux"))]
pub fn first_paired() -> Option<([u8; 6], String)> {
    no_device()
}

fn no_device() -> Option<([u8; 6], String)> {
    eoutln!(
        "No device was given.\n\
         Use -d XX:XX:XX:XX:XX:XX to specify the device address.\n\
         Use --scan to list nearby devices."
    );
    None
}

pub fn use_session_agent() -> Result<(), String> {
    Err("--session-agent is not available on this system yet".into())
}

/// --ipc: this instance's socket, for the run. It is gone once the result is
/// dropped; None when it could not be made, and why was printed.
pub fn serve_ipc(service: Arc<Service>, sampler: bool) -> Option<SocketFile> {
    let (listener, file) = match ipc::socket::bind(&crate::headless::socket_path()) {
        Ok(bound) => bound,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            eoutln!("IPC server: BlueCaster is already running as this instance");
            return None;
        }
        Err(e) => {
            eoutln!("IPC server: {e}");
            return None;
        }
    };
    let owner = file.owner();
    let spawned = std::thread::Builder::new().name("ipc".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
            Ok(rt) => rt,
            Err(e) => return eoutln!("IPC runtime: {e}"),
        };
        rt.block_on(async {
            match UnixListener::from_std(listener) {
                Ok(listener) => crate::server::serve(super::ipc_state(service, sampler), listener, owner).await,
                Err(e) => eoutln!("IPC server: {e}"),
            }
        });
    });
    if let Err(e) = spawned {
        eoutln!("IPC thread: {e}");
        return None;
    }
    Some(file)
}

pub fn record_input_helper(_service: &Service) -> Result<Arc<Mutex<Vec<String>>>, i32> {
    Err(2)
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::unavailable;

    fn refused(line: &str) -> Option<&'static str> {
        let args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        unavailable(&parse(&args).unwrap())
    }

    #[test]
    fn options_that_need_windows_are_refused() {
        assert_eq!(refused("--cli -l"), (!cfg!(target_os = "linux")).then_some("-l"));
        assert_eq!(refused("--cli -d 00:A2:D0:00:00:02 --ipc"), None);
        assert_eq!(refused("--cli --test-tone --session-agent"), Some("--session-agent"));
        let inject = "--cli --hid-test 5 --hid-device 00:A2:D0:00:00:03 --hid-inject";
        assert_eq!(refused(inject), Some("--hid-inject"));
        assert_eq!(refused(&format!("{inject} --hci-tcp 127.0.0.1:9510")), None);
        assert_eq!(refused("--cli -d 00:A2:D0:00:00:02 --test-tone"), None);
        let linux_only = refused("--cli -d 00:A2:D0:00:00:02 --test-tone --hci-socket hci0");
        assert_eq!(linux_only, (!cfg!(target_os = "linux")).then_some("--hci-socket"));
    }
}
