//! How BlueCaster takes a USB Bluetooth adapter over from Windows: the
//! binding method. Two exist side by side for a while:
//!
//! - WinUSB: Windows' own `winusb.inf` (Microsoft-signed, nothing to ship),
//!   what every release has used
//! - the own driver: BlueCaster's kernel driver, once its package is signed
//!   and ships beside the helper (`driver\` next to bluecaster-driver.exe)
//!
//! Everything around the switch (elevation, the records, restore, repair,
//! the port reset, turning Windows' Bluetooth off and the key handover) is
//! the same for both (win-sys::driver); only what is installed and how a
//! bound device is recognised differ, and those live here.

/// The service name of BlueCaster's own driver: a device whose service is
/// this one is bound to it (driver::DriverKind::OwnDriver)
pub const OWN_DRIVER_SERVICE: &str = driver_proto::SERVICE_NAME;

/// The device interface GUID BlueCaster's own driver registers for each
/// adapter it runs, the way BlueCaster finds and opens those adapters.
/// Distinct from driver::INTERFACE_GUID (the one written for WinUSB).
pub const OWN_DRIVER_INTERFACE_GUID: &str = driver_proto::INTERFACE_GUID_STR;

/// The folder beside bluecaster-driver.exe that holds the own driver's
/// package, and the package's INF in it (the names come from driver-proto,
/// the contract the driver is built against)
pub const OWN_DRIVER_FOLDER: &str = "driver";
pub const OWN_DRIVER_INF: &str = driver_proto::INF_NAME;

/// How an adapter is bound to BlueCaster
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BindingMethod {
    /// Windows' WinUSB driver (the default for everyone)
    #[default]
    WinUsb,
    /// BlueCaster's own kernel driver (developer mode, experimental)
    OwnDriver,
}

impl BindingMethod {
    /// "winusb" or "driver": the helper's `--method` and its JSON
    pub fn as_str(self) -> &'static str {
        match self {
            BindingMethod::WinUsb => "winusb",
            BindingMethod::OwnDriver => "driver",
        }
    }

    /// From `as_str` (case-insensitive); "own_driver" is taken too
    pub fn parse(text: &str) -> Option<BindingMethod> {
        match text.to_ascii_lowercase().as_str() {
            "winusb" => Some(BindingMethod::WinUsb),
            "driver" | "own_driver" => Some(BindingMethod::OwnDriver),
            _ => None,
        }
    }

    /// The method of an assignment record (the helper's `assign` result),
    /// from its "method" field: records written before there was a choice
    /// have none and are WinUSB
    pub fn of_record(method: Option<&str>) -> BindingMethod {
        method.and_then(BindingMethod::parse).unwrap_or_default()
    }

    /// The own driver's INF beside the helper `exe` (`<dir>\driver\
    /// bluecasterusb.inf`); None when `exe` has no folder
    pub fn own_driver_inf_beside(exe: &std::path::Path) -> Option<std::path::PathBuf> {
        Some(exe.parent()?.join(OWN_DRIVER_FOLDER).join(OWN_DRIVER_INF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_parse_and_print() {
        for m in [BindingMethod::WinUsb, BindingMethod::OwnDriver] {
            assert_eq!(BindingMethod::parse(m.as_str()), Some(m));
        }
        assert_eq!(BindingMethod::parse("WinUSB"), Some(BindingMethod::WinUsb));
        assert_eq!(BindingMethod::parse("own_driver"), Some(BindingMethod::OwnDriver));
        assert_eq!(BindingMethod::parse("libusb"), None);
        assert_eq!(BindingMethod::default(), BindingMethod::WinUsb);
    }

    #[test]
    fn old_records_are_winusb() {
        assert_eq!(BindingMethod::of_record(None), BindingMethod::WinUsb);
        assert_eq!(BindingMethod::of_record(Some("driver")), BindingMethod::OwnDriver);
        assert_eq!(BindingMethod::of_record(Some("winusb")), BindingMethod::WinUsb);
        assert_eq!(BindingMethod::of_record(Some("?")), BindingMethod::WinUsb);
    }

    #[test]
    fn own_driver_guid_is_its_own() {
        let inner = OWN_DRIVER_INTERFACE_GUID.trim_start_matches('{').trim_end_matches('}');
        let g = windows::core::GUID::try_from(inner).expect("valid GUID");
        assert_eq!(crate::usb_adapters::format_guid(&g), OWN_DRIVER_INTERFACE_GUID);
        assert!(!OWN_DRIVER_INTERFACE_GUID.eq_ignore_ascii_case(crate::driver::INTERFACE_GUID));
    }

    #[test]
    fn package_sits_beside_the_helper() {
        let inf = BindingMethod::own_driver_inf_beside(std::path::Path::new(r"C:\BC\bluecaster-driver.exe")).unwrap();
        assert_eq!(inf, std::path::PathBuf::from(r"C:\BC\driver\bluecasterusb.inf"));
    }
}
