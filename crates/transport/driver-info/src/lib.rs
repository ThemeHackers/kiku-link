//! What Windows' driver setup says about a USB adapter, as plain data and
//! rules over it:
//!
//! - [`inf`]: a driver package's INF, parsed
//! - [`generated_package`]: the packages a tool (Zadig) made for one device
//! - [`DriverInfo`]: the driver installed on a device, and which kind it is
//!   ([`DriverKind`])
//! - [`binding`]: how BlueCaster takes an adapter over from Windows
//! - [`usb`]: a present USB device with its IDs, classes and driver
//! - [`version`]: which of two builds of BlueCaster's own driver is newer
//! - [`node`]: Device Manager's status of a device, and the functions of a
//!   composite one
//!
//! win-sys reads these from Windows and re-exports them at their old paths
//! (`win_sys::inf`, `win_sys::driver::DriverInfo`,
//! `win_sys::usb_adapters::UsbDevice` ...). bt-chips tells an adapter's chip
//! from them, and the core decides what it does with an adapter.
//!
//! Never add here: a call into Windows, or anything that reads the disk or
//! the registry. The caller hands the text over.

#![forbid(unsafe_code)]

pub mod binding;
pub mod generated_package;
pub mod inf;
mod kind;
pub mod node;
pub mod usb;
pub mod version;

pub use kind::DriverKind;

/// The driver installed on a device (empty strings where Windows has none)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriverInfo {
    /// Service name: BTHUSB, WINUSB, a vendor's
    pub service: String,
    /// INF name in %SystemRoot%\INF: `bth.inf`, `winusb.inf`, `oem12.inf`
    pub inf_name: String,
    pub inf_section: String,
    /// `10.0.26100.1`
    pub version: String,
    /// The date of its `DriverVer`; None where Windows tells none
    pub date: Option<version::DriverDate>,
    pub provider: String,
    pub description: String,
    /// Setup class name: Bluetooth, USBDevice, USB
    pub class_name: String,
    /// Setup class GUID, `{...}`
    pub class_guid: String,
    /// Filter drivers of this device (UpperFilters, LowerFilters): service
    /// names, as a vendor's driver adds them over Windows' own
    pub upper_filters: Vec<String>,
    pub lower_filters: Vec<String>,
    /// Filter drivers of its setup class, on every device of the class
    pub class_upper_filters: Vec<String>,
    pub class_lower_filters: Vec<String>,
}

impl DriverInfo {
    /// The filter drivers in one line ("lower filters RtkBtFilter; class
    /// upper filters ..."); empty when there are none
    pub fn filters_text(&self) -> String {
        [
            ("upper filters", &self.upper_filters),
            ("lower filters", &self.lower_filters),
            ("class upper filters", &self.class_upper_filters),
            ("class lower filters", &self.class_lower_filters),
        ]
        .iter()
        .filter(|(_, list)| !list.is_empty())
        .map(|(name, list)| format!("{name} {}", list.join(" ")))
        .collect::<Vec<_>>()
        .join("; ")
    }
}
