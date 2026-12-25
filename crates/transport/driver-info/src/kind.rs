//! Which kind of driver owns a device

use crate::binding::{BindingMethod, OWN_DRIVER_SERVICE};

/// Which kind of driver owns a device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverKind {
    /// WINUSB: BlueCaster can use the adapter
    WinUsb,
    /// BlueCaster's own driver (OWN_DRIVER_SERVICE): BlueCaster can use the
    /// adapter
    OwnDriver,
    /// BTHUSB or another driver of the Bluetooth class: Windows uses it
    Bluetooth,
    /// Some other driver (a vendor driver, usbccgp for a composite device)
    Other,
    /// No driver installed
    None,
}

impl DriverKind {
    /// From the device's service name and setup class name
    pub fn classify(service: &str, class_name: &str) -> DriverKind {
        if service.eq_ignore_ascii_case("WinUSB") {
            DriverKind::WinUsb
        } else if service.eq_ignore_ascii_case(OWN_DRIVER_SERVICE) {
            DriverKind::OwnDriver
        } else if service.eq_ignore_ascii_case("BTHUSB") || class_name.eq_ignore_ascii_case("Bluetooth") {
            DriverKind::Bluetooth
        } else if service.is_empty() {
            DriverKind::None
        } else {
            DriverKind::Other
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DriverKind::WinUsb => "winusb",
            DriverKind::OwnDriver => "own_driver",
            DriverKind::Bluetooth => "bluetooth",
            DriverKind::Other => "other",
            DriverKind::None => "none",
        }
    }

    /// Bound to BlueCaster by either method: BlueCaster can use the adapter,
    /// and a restore gives it back to Windows
    pub fn is_bluecaster(self) -> bool {
        self.method().is_some()
    }

    /// The binding method of a device on this driver, None for Windows'
    /// and other drivers
    pub fn method(self) -> Option<BindingMethod> {
        match self {
            DriverKind::WinUsb => Some(BindingMethod::WinUsb),
            DriverKind::OwnDriver => Some(BindingMethod::OwnDriver),
            _ => None,
        }
    }

    /// The kind a device has once bound by `method`
    pub fn of_method(method: BindingMethod) -> DriverKind {
        match method {
            BindingMethod::WinUsb => DriverKind::WinUsb,
            BindingMethod::OwnDriver => DriverKind::OwnDriver,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_drivers() {
        assert_eq!(DriverKind::classify("WINUSB", "USBDevice"), DriverKind::WinUsb);
        assert_eq!(DriverKind::classify("WinUSB", "Bluetooth"), DriverKind::WinUsb);
        assert_eq!(DriverKind::classify("BTHUSB", "Bluetooth"), DriverKind::Bluetooth);
        assert_eq!(DriverKind::classify("ibtusb", "Bluetooth"), DriverKind::Bluetooth);
        assert_eq!(DriverKind::classify("usbccgp", "USB"), DriverKind::Other);
        assert_eq!(DriverKind::classify("", ""), DriverKind::None);
        // BlueCaster's own driver, whatever class its INF gives the device
        assert_eq!(DriverKind::classify("BlueCasterUsb", "USBDevice"), DriverKind::OwnDriver);
        assert_eq!(DriverKind::classify("bluecasterusb", "Bluetooth"), DriverKind::OwnDriver);
        assert_eq!(DriverKind::OwnDriver.as_str(), "own_driver");
    }
}
