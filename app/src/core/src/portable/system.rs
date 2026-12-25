//! What windows/system.rs has, for the other systems: from os-host where it
//! answers for them, otherwise what only Windows has is not there. A read
//! finds nothing, and nothing is changed.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use tokio::net::UnixStream;

/// The system's name, for the diagnostic bundle
pub(crate) fn version() -> String {
    std::env::consts::OS.into()
}

/// No program opens a console window here
pub(crate) fn no_window(_cmd: &mut Command) {}

/// `cmd` runs on when this process and its terminal end
pub(crate) fn detach(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}

/// Where this user's core of `instance` with the data folder `data_dir` is
/// reached: its socket
pub(crate) fn core_address(data_dir: &Path, instance: &str) -> Result<PathBuf, String> {
    Ok(ipc::socket::path(data_dir, &format!("-{instance}")))
}

/// Connects to the core at `address` ([`core_address`])
pub(crate) async fn open_core(address: &Path) -> io::Result<UnixStream> {
    ipc::socket::connect(address).await
}

/// The start with the system: Windows' entry for it. session-host refuses to
/// write one here.
pub(crate) mod autostart {
    use std::path::{Path, PathBuf};

    pub(crate) use os_api::old_names::OLD_VALUE_NAME;

    pub(crate) const VALUE_NAME: &str = "BlueCaster";

    pub(crate) fn command_line(exe: &Path, args: &str) -> String {
        format!("\"{}\" {args}", exe.display())
    }

    /// The quoted program of a [`command_line`]
    pub(crate) fn program_of(command: &str) -> Option<PathBuf> {
        command.trim().strip_prefix('"')?.split_once('"').map(|(program, _)| program.into())
    }
}

/// The devices paired with the system's own Bluetooth: not read here
pub(crate) mod bt_paired {
    use std::convert::Infallible;

    pub(crate) struct PairedDevice {
        pub address: [u8; 6],
        pub name: String,
        pub class_of_device: u32,
        pub connected: bool,
        pub remembered: bool,
        pub authenticated: bool,
        /// No value of this type exists
        never: Infallible,
    }

    impl PairedDevice {
        pub(crate) fn is_a2dp_sink(&self) -> bool {
            match self.never {}
        }

        pub(crate) fn address_string(&self) -> String {
            match self.never {}
        }
    }

    pub(crate) fn paired_devices() -> std::io::Result<Vec<PairedDevice>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn paired_through(_instance_id: &str) -> Vec<PairedDevice> {
        Vec::new()
    }

    pub(crate) fn devices_through(_instance_id: &str) -> Vec<PairedDevice> {
        Vec::new()
    }

    pub(crate) fn le_of_classic_through(_instance_id: &str) -> Vec<([u8; 6], [u8; 6])> {
        Vec::new()
    }
}

/// The system's own Bluetooth
pub(crate) mod bt_radios {
    use os_api::Radios as _;
    pub(crate) use os_api::radios::WindowsRadio;

    pub(crate) fn radios() -> Vec<WindowsRadio> {
        crate::os::host().radios()
    }

    pub(crate) fn switched_on() -> Option<bool> {
        crate::os::host().radios_switched_on()
    }

    /// What Windows keeps on a radio's device node
    pub(crate) fn device_radio(_instance_id: &str) -> Option<WindowsRadio> {
        None
    }
}

/// The secret files
pub(crate) mod dpapi {
    use std::io;
    use std::path::Path;

    use os_api::Secrets as _;
    #[cfg(test)]
    pub(crate) use os_api::secrets::MAGIC;
    pub(crate) use os_api::secrets::is_encrypted;

    pub(crate) fn read_secret(path: &Path) -> io::Result<Vec<u8>> {
        crate::os::host().read_secret(path)
    }
}

pub(crate) mod driver {
    pub(crate) use driver_info::DriverKind;
    pub(crate) use driver_info::version::DriverVer;
}

/// Processes and their priority, which is not raised here
pub(crate) mod process {
    use std::io;

    /// The process that started this one. When it ends, the system gives this
    /// one another parent.
    #[derive(Debug)]
    pub(crate) struct ProcessWatch(u32);

    impl ProcessWatch {
        /// None when `pid` is not this process's parent (any more)
        pub(crate) fn open(pid: u32) -> Option<ProcessWatch> {
            let watch = ProcessWatch(pid);
            (!watch.exited()).then_some(watch)
        }

        pub(crate) fn exited(&self) -> bool {
            std::os::unix::process::parent_id() != self.0
        }
    }

    /// Not read here
    pub(crate) fn priority_class() -> &'static str {
        "Unknown"
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Boost {
        High,
        Realtime,
    }

    #[derive(Default)]
    pub(crate) struct PriorityBoost(());

    impl PriorityBoost {
        pub(crate) fn boost(&self) -> Option<Boost> {
            None
        }

        /// Refuses every boost, so none is saved as chosen
        pub(crate) fn set(&mut self, boost: Option<Boost>) -> io::Result<()> {
            if boost.is_some() { Err(io::ErrorKind::Unsupported.into()) } else { Ok(()) }
        }
    }
}

pub(crate) mod usb_adapters {
    pub(crate) use driver_info::usb::UsbDevice;
    use os_api::Adapters as _;

    pub(crate) fn enumerate(probe_winusb: bool) -> Result<Vec<UsbDevice>, os_api::OsError> {
        crate::os::host().usb_devices(probe_winusb)
    }
}

pub(crate) mod wlan {
    use std::time::Duration;

    use os_api::Wifi as _;
    pub(crate) use os_api::wifi::{AccessPoint, ScanError};

    pub(crate) fn scan(wait: Duration) -> Result<Vec<AccessPoint>, ScanError> {
        crate::os::host().wifi_scan_24ghz(wait)
    }
}
