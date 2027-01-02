//! The USB devices of this PC, among them the Bluetooth adapters

use std::time::Duration;

use driver_info::usb::{UsbDevice, UsbNode};

use crate::OsError;

/// The present USB devices. Nothing here changes a device or its driver.
pub trait Adapters: Send + Sync {
    /// All present USB devices (hubs included; filter with
    /// `looks_like_bluetooth` and the chip table). With `probe_winusb`, each
    /// WinUSB-bound device is opened for a moment to read interface 0; one
    /// in use by another program cannot be opened and says so in `probe`.
    fn usb_devices(&self, probe_winusb: bool) -> Result<Vec<UsbDevice>, OsError>;
    /// The Bluetooth address of a WinUSB adapter no program has open
    /// (`device_path`: [`UsbDevice::device_path`]), in the order it is
    /// written. The error starts with "open failed" when another program
    /// has it.
    fn read_bd_addr(&self, device_path: &str, timeout: Duration) -> Result<[u8; 6], String>;
    /// Every present USB device with a VID:PID, with its hub
    fn usb_nodes(&self) -> Vec<UsbNode>;
    /// The power values Windows keeps for the device that decide whether it
    /// may be suspended or wake the PC, by name; empty if they cannot be read
    fn device_power(&self, instance_id: &str) -> Vec<(&'static str, u32)>;
    /// Tells `callback` when a USB device arrives or leaves (on Linux also
    /// when the system's driver has a controller ready), until the watch
    /// is dropped. It runs on a thread of the system: only pass the event on
    /// (send on a channel), and never drop the watch in it, which waits for
    /// the callbacks that run. Ok(None): this system sends no such
    /// notifications.
    fn watch_adapters(&self, callback: AdapterCallback) -> Result<Option<Box<dyn AdapterWatch>>, OsError> {
        drop(callback);
        Ok(None)
    }
    /// The Bluetooth controllers the system's own driver runs and lets a
    /// program have (Linux); none on a system that lets no program have one
    fn system_controllers(&self) -> Vec<SystemController> {
        Vec::new()
    }
    /// Whether the user may open the USB device `instance_id`
    /// ([`UsbDevice::instance_id`]), asked without opening it. None: not
    /// known before it is opened.
    fn may_open(&self, instance_id: &str) -> Option<bool> {
        let _ = instance_id;
        None
    }
    /// The serial number each USB device tells, by its instance ID, on a
    /// system whose instance IDs name the port alone (Linux, macOS). For
    /// telling a device that moved: never for the log.
    fn usb_serials(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// What [`Adapters::watch_adapters`] calls
pub type AdapterCallback = Box<dyn Fn(AdapterEvent) + Send + Sync>;

/// A running [`Adapters::watch_adapters`]; dropping it ends the calls
pub trait AdapterWatch: Send + Sync {}

/// A USB device arrived or left. One plug can send several events.
#[derive(Clone, PartialEq, Eq)]
pub struct AdapterEvent {
    /// It arrived; false: it left
    pub arrived: bool,
    /// Sent for a driver BlueCaster bound an adapter to (WinUSB or its own):
    /// the device is an adapter. Otherwise it is any USB device.
    pub bound: bool,
    /// It arrived with the system's driver: one of
    /// [`Adapters::system_controllers`]. An adapter opened directly comes
    /// back to that driver each time it is closed.
    pub system_driver: bool,
    /// The device ([`UsbDevice::instance_id`]), of a composite device maybe
    /// one function; empty if not known. Not for the log: it often ends in
    /// the adapter's Bluetooth address.
    pub instance_id: String,
}

impl std::fmt::Debug for AdapterEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdapterEvent")
            .field("arrived", &self.arrived)
            .field("bound", &self.bound)
            .field("system_driver", &self.system_driver)
            .finish_non_exhaustive()
    }
}

/// One of [`Adapters::system_controllers`]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemController {
    /// The system's name for it, "hci0"
    pub id: String,
    /// The same adapter's [`UsbDevice::instance_id`] in
    /// [`Adapters::usb_devices`]; None: not a USB one
    pub usb_instance_id: Option<String>,
    /// Where the system has it ("serial0-0"). It stays when `id` changes.
    pub place: String,
    /// Turned off by the system's wireless switch (airplane mode)
    pub blocked: bool,
}

impl SystemController {
    /// As the adapter list names it: its USB device, or its place for one
    /// that is no USB device
    pub fn instance_id(&self) -> String {
        self.usb_instance_id.clone().unwrap_or_else(|| format!(r"HCI\{}", self.place))
    }
}
