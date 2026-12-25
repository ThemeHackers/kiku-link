//! The Bluetooth radios Windows' own Bluetooth stack runs

/// Windows' own Bluetooth
pub trait Radios: Send + Sync {
    /// The present radios of Windows' Bluetooth (none if it runs none)
    fn radios(&self) -> Vec<WindowsRadio>;
    /// Windows' Bluetooth is switched on (Settings' switch, which leaves the
    /// radio's device in place); None if Windows would not say
    fn radios_switched_on(&self) -> Option<bool>;
}

/// A radio of Windows' Bluetooth stack
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsRadio {
    /// The radio's device node and its parents up to the root
    /// (`USB\VID_0E8D&PID_7925&MI_00\...`, `USB\VID_0E8D&PID_7925\...`, ...)
    pub instance_ids: Vec<String>,
    /// Device Manager's name ("MediaTek Bluetooth Adapter")
    pub name: String,
    /// "C0:E3:50:2E:00:09"; None if the radio could not be asked
    pub address: Option<String>,
    /// HCI version (12 = Bluetooth 5.3)
    pub hci_version: Option<u8>,
    /// LMP version (the same numbering)
    pub lmp_version: Option<u8>,
    /// The chip maker's Bluetooth SIG company ID (0x08E7 = Barrot)
    pub manufacturer: Option<u16>,
}

impl WindowsRadio {
    /// The radio sits on this device (itself or one of its parents)
    pub fn on_device(&self, instance_id: &str) -> bool {
        self.instance_ids.iter().any(|i| i.eq_ignore_ascii_case(instance_id))
    }
}

/// What Windows' stack stored on a radio's device node
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RadioProperties {
    /// BTH_ADDR
    pub address: Option<u64>,
    pub hci_version: Option<u8>,
    pub lmp_version: Option<u8>,
    pub manufacturer: Option<u16>,
}

impl RadioProperties {
    /// Windows stored none of them
    pub fn is_empty(&self) -> bool {
        self.address.is_none()
            && self.hci_version.is_none()
            && self.lmp_version.is_none()
            && self.manufacturer.is_none()
    }
}

impl WindowsRadio {
    /// The values the IOCTL did not give, from the device node's properties
    pub fn fill_from(&mut self, p: &RadioProperties) {
        if self.address.is_none() {
            self.address = p.address.map(format_address);
        }
        self.hci_version = self.hci_version.or(p.hci_version);
        self.lmp_version = self.lmp_version.or(p.lmp_version);
        self.manufacturer = self.manufacturer.or(p.manufacturer);
    }
}

/// "C0:E3:50:2E:00:09" from BTH_ADDR (the address in its low 48 bits)
pub fn format_address(addr: u64) -> String {
    (0..6).rev().map(|i| format!("{:02X}", (addr >> (i * 8)) & 0xFF)).collect::<Vec<_>>().join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_from_bth_addr() {
        assert_eq!(format_address(0xC0E3_502E_0009), "C0:E3:50:2E:00:09");
        assert_eq!(format_address(0x0000_0000_0001), "00:00:00:00:00:01");
    }

    #[test]
    fn properties_fill_what_the_ioctl_lacks() {
        let mut r = WindowsRadio {
            instance_ids: Vec::new(),
            name: "MediaTek Bluetooth Adapter".into(),
            address: None,
            hci_version: None,
            lmp_version: Some(12),
            manufacturer: None,
        };
        r.fill_from(&RadioProperties {
            address: Some(0xC0E3_502E_0009),
            hci_version: Some(13),
            lmp_version: Some(13),
            manufacturer: Some(0x0046),
        });
        assert_eq!(r.address.as_deref(), Some("C0:E3:50:2E:00:09"));
        assert_eq!(r.hci_version, Some(13));
        assert_eq!(r.manufacturer, Some(0x0046));
        // What the IOCTL read stays
        assert_eq!(r.lmp_version, Some(12));
        assert!(RadioProperties::default().is_empty());
    }

    #[test]
    fn radio_on_its_usb_device() {
        let r = WindowsRadio {
            instance_ids: vec![r"USB\VID_0E8D&PID_7925&MI_00\7&1".into(), r"USB\VID_0E8D&PID_7925\000000000".into()],
            name: "MediaTek Bluetooth Adapter".into(),
            address: None,
            hci_version: None,
            lmp_version: None,
            manufacturer: None,
        };
        assert!(r.on_device(r"usb\vid_0e8d&pid_7925\000000000"));
        assert!(!r.on_device(r"USB\VID_0BDA&PID_A729\00E04C000001"));
    }
}
