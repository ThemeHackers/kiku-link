//! The Realtek chips of [`super::Loader`]: how each one's ROM code
//! identifies itself, its files, and the USB IDs

/// What Read Local Version says about a controller
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub hci_version: u8,
    pub hci_revision: u16,
    pub manufacturer: u16,
    pub lmp_subversion: u16,
}

impl Version {
    /// From the return parameters after the status; None: cut short
    pub fn parse(ret: &[u8]) -> Option<Version> {
        let &[hci_version, r0, r1, _lmp_version, m0, m1, s0, s1, ..] = ret else { return None };
        Some(Version {
            hci_version,
            hci_revision: u16::from_le_bytes([r0, r1]),
            manufacturer: u16::from_le_bytes([m0, m1]),
            lmp_subversion: u16::from_le_bytes([s0, s1]),
        })
    }
}

/// A chip of this loader
#[derive(Debug, PartialEq, Eq)]
pub struct Chip {
    pub name: &'static str,
    /// What its ROM code answers to Read Local Version. Loaded firmware
    /// answers its own version instead.
    pub lmp_subversion: u16,
    pub hci_revision: u16,
    pub hci_version: u8,
    /// The project ID its firmware file carries
    pub project: u8,
    /// Its firmware file's names, the first found and usable one is taken:
    /// linux-firmware's first, then the one BlueCaster's download saves or
    /// Realtek's Windows driver has
    pub firmware: &'static [&'static str],
    pub config: &'static [&'static str],
    /// The chip does not run without its config file
    pub config_required: bool,
    /// The largest image expected. A larger one is only told of in the log.
    pub usual_size: usize,
}

const BASE: Chip = Chip {
    name: "",
    lmp_subversion: 0,
    hci_revision: 0,
    hci_version: 0,
    project: 0,
    firmware: &[],
    config: &[],
    config_required: false,
    usual_size: 40960,
};

/// The chips this loader serves
pub const CHIPS: &[Chip] = &[
    Chip {
        name: "RTL8723B",
        lmp_subversion: 0x8723,
        hci_revision: 0x000B,
        hci_version: 0x06,
        project: 1,
        firmware: &["rtl8723b_fw.bin"],
        config: &["rtl8723b_config.bin"],
        usual_size: 24576,
        ..BASE
    },
    Chip {
        name: "RTL8723D",
        lmp_subversion: 0x8723,
        hci_revision: 0x000D,
        hci_version: 0x08,
        project: 9,
        firmware: &["rtl8723d_fw.bin", "rtl8723du_fw.bin"],
        config: &["rtl8723d_config.bin", "rtl8723du_config.bin"],
        config_required: true,
        ..BASE
    },
    Chip {
        name: "RTL8821A",
        lmp_subversion: 0x8821,
        hci_revision: 0x000A,
        hci_version: 0x06,
        project: 2,
        firmware: &["rtl8821a_fw.bin"],
        config: &["rtl8821a_config.bin"],
        usual_size: 24576,
        ..BASE
    },
    Chip {
        name: "RTL8821C",
        lmp_subversion: 0x8821,
        hci_revision: 0x000C,
        hci_version: 0x08,
        project: 10,
        firmware: &["rtl8821c_fw.bin", "rtl8821cu_fw.bin"],
        config: &["rtl8821c_config.bin", "rtl8821cu_config.bin"],
        ..BASE
    },
    Chip {
        name: "RTL8761A",
        lmp_subversion: 0x8761,
        hci_revision: 0x000A,
        hci_version: 0x06,
        project: 3,
        firmware: &["rtl8761a_fw.bin"],
        config: &["rtl8761a_config.bin"],
        usual_size: 24576,
        ..BASE
    },
    Chip {
        name: "RTL8761BU",
        lmp_subversion: 0x8761,
        hci_revision: 0x000B,
        hci_version: 0x0A,
        project: 14,
        firmware: &["rtl8761bu_fw.bin"],
        config: &["rtl8761bu_config.bin"],
        ..BASE
    },
    Chip {
        name: "RTL8822B",
        lmp_subversion: 0x8822,
        hci_revision: 0x000B,
        hci_version: 0x07,
        project: 8,
        firmware: &["rtl8822b_fw.bin", "rtl8822bu_fw.bin"],
        config: &["rtl8822b_config.bin", "rtl8822bu_config.bin"],
        config_required: true,
        usual_size: 25600,
    },
    Chip {
        name: "RTL8822C",
        lmp_subversion: 0x8822,
        hci_revision: 0x000C,
        hci_version: 0x0A,
        project: 13,
        firmware: &["rtl8822cu_fw.bin"],
        config: &["rtl8822cu_config.bin"],
        ..BASE
    },
    Chip {
        name: "RTL8852A",
        lmp_subversion: 0x8852,
        hci_revision: 0x000A,
        hci_version: 0x0B,
        project: 18,
        firmware: &["rtl8852au_fw.bin"],
        config: &["rtl8852au_config.bin"],
        usual_size: 71393,
        ..BASE
    },
    Chip {
        name: "RTL8852B",
        lmp_subversion: 0x8852,
        hci_revision: 0x000B,
        hci_version: 0x0B,
        project: 20,
        firmware: &["rtl8852bu_fw.bin"],
        config: &["rtl8852bu_config.bin"],
        usual_size: 67297,
        ..BASE
    },
    Chip {
        name: "RTL8852C",
        lmp_subversion: 0x8852,
        hci_revision: 0x000C,
        hci_version: 0x0C,
        project: 25,
        // The newer format, which has signed images too, before the older
        firmware: &["rtl8852cu_fw_v2.bin", "rtl8852cu_fw.bin"],
        config: &["rtl8852cu_config.bin"],
        usual_size: 78561,
        ..BASE
    },
    Chip {
        name: "RTL8852BT",
        lmp_subversion: 0x8852,
        hci_revision: 0x0087,
        hci_version: 0x0C,
        project: 47,
        firmware: &["rtl8852btu_fw.bin", "rtl8852bt_mp_chip_new.dat"],
        config: &["rtl8852btu_config.bin"],
        usual_size: 163857,
        ..BASE
    },
    Chip {
        name: "RTL8851B",
        lmp_subversion: 0x8851,
        hci_revision: 0x000B,
        hci_version: 0x0C,
        project: 36,
        firmware: &["rtl8851bu_fw.bin"],
        config: &["rtl8851bu_config.bin"],
        usual_size: 67297,
        ..BASE
    },
    Chip {
        name: "RTL8922A",
        lmp_subversion: 0x8922,
        hci_revision: 0x000A,
        hci_version: 0x0C,
        project: 44,
        firmware: &["rtl8922au_fw.bin", "rtl8922a_mp_chip_new.dat"],
        config: &["rtl8922au_config.bin"],
        usual_size: 145953,
        ..BASE
    },
];

/// The chip whose ROM code answers like this
pub fn rom_chip(v: &Version) -> Option<&'static Chip> {
    CHIPS.iter().find(|c| {
        (c.lmp_subversion, c.hci_revision, c.hci_version) == (v.lmp_subversion, v.hci_revision, v.hci_version)
    })
}

/// The chip of that name, if this loader serves it
pub fn named(name: &str) -> Option<&'static Chip> {
    CHIPS.iter().find(|c| c.name == name)
}

/// The chip whose firmware may have this file name
pub fn of_file(name: &str) -> Option<&'static Chip> {
    CHIPS.iter().find(|c| c.firmware.contains(&name))
}

/// The Realtek USB IDs beside `chips::OEM_TABLE`: VID, PID, firmware file
/// stem as `chips::REALTEK_CHIPS` names it. For recognising and naming an
/// adapter only: some IDs are used for two chips, so the loader goes by what
/// the ROM code says.
pub static USB_FIRMWARE: &[(u16, u16, &str)] = &[
    (0x0BDA, 0x8771, "rtl8761bu_fw"),
    (0x0BDA, 0xA761, "rtl8761a_fw"),
    (0x0BDA, 0xB761, "rtl8761a_fw"),
    (0x0BDA, 0x818B, "rtl8761a_fw"),
    (0x0BDA, 0x818C, "rtl8761a_fw"),
    (0x0BDA, 0x8760, "rtl8761a_fw"),
    (0x0BDA, 0x8761, "rtl8761a_fw"),
    (0x0BDA, 0x8A60, "rtl8761a_fw"),
    (0x0BDA, 0xB720, "rtl8723b_fw"),
    (0x0BDA, 0xB72A, "rtl8723b_fw"),
    (0x0BDA, 0xB728, "rtl8723b_fw"),
    (0x0BDA, 0xB723, "rtl8723b_fw"),
    (0x0BDA, 0xB72B, "rtl8723b_fw"),
    (0x0BDA, 0xB001, "rtl8723b_fw"),
    (0x0BDA, 0xB002, "rtl8723b_fw"),
    (0x0BDA, 0xB003, "rtl8723b_fw"),
    (0x0BDA, 0xB004, "rtl8723b_fw"),
    (0x0BDA, 0xB005, "rtl8723b_fw"),
    (0x0489, 0xE085, "rtl8723b_fw"),
    (0x0489, 0xE08B, "rtl8723b_fw"),
    (0x04F2, 0xB49F, "rtl8723b_fw"),
    (0x13D3, 0x3410, "rtl8723b_fw"),
    (0x13D3, 0x3416, "rtl8723b_fw"),
    (0x13D3, 0x3459, "rtl8723b_fw"),
    (0x13D3, 0x3494, "rtl8723b_fw"),
    (0x7392, 0xA611, "rtl8723b_fw"),
    (0x0BDA, 0xD720, "rtl8723du_fw"),
    (0x0BDA, 0xD723, "rtl8723du_fw"),
    (0x0BDA, 0xD739, "rtl8723du_fw"),
    (0x0BDA, 0xB009, "rtl8723du_fw"),
    (0x0BDA, 0x0231, "rtl8723du_fw"),
    (0x0BDA, 0x8821, "rtl8821a_fw"),
    (0x0BDA, 0x0821, "rtl8821a_fw"),
    (0x0BDA, 0x0823, "rtl8821a_fw"),
    (0x0B05, 0x17DC, "rtl8821a_fw"),
    (0x13D3, 0x3414, "rtl8821a_fw"),
    (0x13D3, 0x3458, "rtl8821a_fw"),
    (0x13D3, 0x3461, "rtl8821a_fw"),
    (0x13D3, 0x3462, "rtl8821a_fw"),
    (0x0BDA, 0xB820, "rtl8821cu_fw"),
    (0x0BDA, 0xC820, "rtl8821cu_fw"),
    (0x0BDA, 0xC821, "rtl8821cu_fw"),
    (0x0BDA, 0xC823, "rtl8821cu_fw"),
    (0x0BDA, 0xC824, "rtl8821cu_fw"),
    (0x0BDA, 0xC825, "rtl8821cu_fw"),
    (0x0BDA, 0xC827, "rtl8821cu_fw"),
    (0x0BDA, 0xC024, "rtl8821cu_fw"),
    (0x0BDA, 0xC025, "rtl8821cu_fw"),
    (0x0BDA, 0xC030, "rtl8821cu_fw"),
    (0x0BDA, 0xC032, "rtl8821cu_fw"),
    (0x0BDA, 0xB00A, "rtl8821cu_fw"),
    (0x0BDA, 0xB00E, "rtl8821cu_fw"),
    (0x0BDA, 0xC80C, "rtl8821cu_fw"),
    (0x0BDA, 0xB82C, "rtl8822bu_fw"),
    (0x0BDA, 0xC82C, "rtl8822cu_fw"),
    (0x0BDA, 0xC82E, "rtl8822cu_fw"),
    (0x0BDA, 0xC81D, "rtl8822cu_fw"),
    (0x0BDA, 0xC822, "rtl8822cu_fw"),
    (0x0BDA, 0xC82B, "rtl8822cu_fw"),
    (0x0BDA, 0xB00C, "rtl8822cu_fw"),
    (0x0BDA, 0xB00D, "rtl8822cu_fw"),
    (0x0BDA, 0xC123, "rtl8822cu_fw"),
    // C125 and C127: also on RTL8852A adapters
    (0x0BDA, 0xC125, "rtl8822cu_fw"),
    (0x0BDA, 0xC126, "rtl8822cu_fw"),
    (0x0BDA, 0xC127, "rtl8822cu_fw"),
    (0x0BDA, 0xC128, "rtl8822cu_fw"),
    (0x0BDA, 0xC129, "rtl8822cu_fw"),
    (0x0BDA, 0xC131, "rtl8822cu_fw"),
    (0x0BDA, 0xC136, "rtl8822cu_fw"),
    (0x0BDA, 0xC82F, "rtl8822cu_fw"),
    (0x0BDA, 0xC02F, "rtl8822cu_fw"),
    (0x0BDA, 0xC03F, "rtl8822cu_fw"),
    (0x0BDA, 0x885A, "rtl8852au_fw"),
    (0x0BDA, 0x8852, "rtl8852au_fw"),
    (0x0BDA, 0xA852, "rtl8852au_fw"),
    (0x0BDA, 0x2852, "rtl8852au_fw"),
    (0x0BDA, 0x385A, "rtl8852au_fw"),
    (0x0BDA, 0x3852, "rtl8852au_fw"),
    (0x0BDA, 0x1852, "rtl8852au_fw"),
    (0x0BDA, 0x4852, "rtl8852au_fw"),
    (0x0BDA, 0x588A, "rtl8852au_fw"),
    (0x0BDA, 0x589A, "rtl8852au_fw"),
    (0x0BDA, 0x590A, "rtl8852au_fw"),
    (0x0BDA, 0xE852, "rtl8852au_fw"),
    (0x0BDA, 0xB852, "rtl8852au_fw"),
    (0x0BDA, 0xC852, "rtl8852au_fw"),
    (0x0BDA, 0xA85B, "rtl8852bu_fw"),
    (0x0BDA, 0xB85B, "rtl8852bu_fw"),
    (0x0BDA, 0xB85C, "rtl8852bu_fw"),
    (0x0BDA, 0x885B, "rtl8852bu_fw"),
    (0x0BDA, 0x886B, "rtl8852bu_fw"),
    (0x0BDA, 0x887B, "rtl8852bu_fw"),
    (0x0BDA, 0xB052, "rtl8852bu_fw"),
    (0x0BDA, 0xB152, "rtl8852bu_fw"),
    (0x0BDA, 0xB252, "rtl8852bu_fw"),
    (0x0BDA, 0x4853, "rtl8852bu_fw"),
    (0x0BDA, 0xC85A, "rtl8852cu_fw"),
    (0x0BDA, 0x0852, "rtl8852cu_fw"),
    (0x0BDA, 0x5852, "rtl8852cu_fw"),
    (0x0BDA, 0xC85C, "rtl8852cu_fw"),
    (0x0BDA, 0x885C, "rtl8852cu_fw"),
    (0x0BDA, 0x886C, "rtl8852cu_fw"),
    (0x0BDA, 0x887C, "rtl8852cu_fw"),
    (0x0BDA, 0xB851, "rtl8851bu_fw"),
];

/// USB IDs of Realtek chips this loader must not touch. Some of them answer
/// like a chip of [`CHIPS`] but take other firmware, or do not answer Read
/// Local Version before they have any.
const NOT_SERVED: &[(u16, u16, &str)] = &[
    (0x0BDA, 0x1724, "RTL8723A"),
    (0x0BDA, 0x8723, "RTL8723A"),
    (0x0BDA, 0xA723, "RTL8723A"),
    (0x0BDA, 0x0723, "RTL8723A"),
    (0x0BDA, 0x0724, "RTL8723A"),
    (0x0BDA, 0x8725, "RTL8723A"),
    (0x0BDA, 0x872A, "RTL8723A"),
    (0x0BDA, 0x872B, "RTL8723A"),
    (0x0930, 0x021D, "RTL8723A"),
    (0x13D3, 0x3394, "RTL8723A"),
    (0x0BDA, 0xB733, "RTL8723F"),
    (0x0BDA, 0xB73A, "RTL8723F"),
    (0x0BDA, 0xF72B, "RTL8723F"),
    (0x0BDA, 0xA725, "RTL8725A"),
    (0x0BDA, 0xA72A, "RTL8725A"),
    (0x0BDA, 0xD820, "RTL8821D"),
    (0x0BDA, 0xE822, "RTL8822E"),
    (0x0BDA, 0xA82A, "RTL8822E"),
    (0x0BDA, 0x8851, "RTL8851A"),
];

/// The chip of a USB ID that has no loader here
pub fn not_served(vid: u16, pid: u16) -> Option<&'static str> {
    if let Some(c) = NOT_SERVED.iter().find(|c| (c.0, c.1) == (vid, pid)) {
        return Some(c.2);
    }
    crate::chips::realtek_other_chip(vid, pid).filter(|c| !c.built_in_firmware).map(|c| c.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chips::{self, ChipVendor, REALTEK_CHIPS};

    #[test]
    fn each_rom_is_one_chip() {
        for (i, c) in CHIPS.iter().enumerate() {
            let v = Version {
                hci_version: c.hci_version,
                hci_revision: c.hci_revision,
                manufacturer: 0x005D,
                lmp_subversion: c.lmp_subversion,
            };
            assert_eq!(rom_chip(&v), Some(c));
            assert_eq!(rom_chip(&Version { hci_version: 0x0E, ..v }), None, "{}", c.name);
            assert!(CHIPS[i + 1..].iter().all(|o| o.project != c.project && o.name != c.name), "{}", c.name);
            assert!(!c.firmware.is_empty() && !c.config.is_empty() && c.project != 0);
            assert!(c.firmware.iter().all(|f| of_file(f) == Some(c)), "{}", c.name);
        }
        assert_eq!(Version::parse(&[10, 0x0B, 0, 10, 0x5D, 0, 0x61]), None);
    }

    /// Every ID once, taken for Realtek and for no other vendor's
    #[test]
    fn usb_ids_are_realteks_alone() {
        for (i, &(vid, pid, fw)) in USB_FIRMWARE.iter().enumerate() {
            let id = format!("{vid:04X}:{pid:04X}");
            assert!(USB_FIRMWARE[i + 1..].iter().all(|o| (o.0, o.1) != (vid, pid)), "{id} twice");
            assert!(chips::OEM_TABLE.iter().all(|o| (o.vid, o.pid) != (vid, pid)), "{id} is in the OEM table");
            assert_eq!(not_served(vid, pid), None, "{id}");
            assert!(crate::realtek_btnic::chip(vid, pid).is_none(), "{id} is the driver loader's");
            assert!(chips::realtek_other_chip(vid, pid).is_none(), "{id}");
            let without = chips::vendor_for_usb(vid, pid, None);
            assert!(matches!(without, ChipVendor::Unknown | ChipVendor::Realtek), "{id} is {without:?}'s");
            // The loader has the file the table names
            let file = format!("{fw}.bin");
            assert!(CHIPS.iter().any(|c| c.firmware.contains(&file.as_str())), "{fw}");
            let resolved = chips::resolve_realtek_pid(vid, pid, USB_FIRMWARE).unwrap();
            match REALTEK_CHIPS.iter().find(|c| c.fw_name == fw) {
                Some(c) => assert_eq!(resolved, c.pid, "{id}"),
                None => assert_eq!(resolved, pid, "{id}"),
            }
        }
        for c in REALTEK_CHIPS.iter().filter(|c| c.pid != chips::CUSTOM_CHIP_PID) {
            assert!(USB_FIRMWARE.contains(&(chips::REALTEK_VID, c.pid, c.fw_name)), "{}", c.chip_name);
        }
    }

    #[test]
    fn chips_without_a_loader() {
        assert_eq!(not_served(0x0BDA, 0xE822), Some("RTL8822E"));
        assert_eq!(not_served(0x0BDA, 0x88F1), Some("RTL8922D"));
        // Runs the firmware in its flash
        assert_eq!(not_served(0x0B05, 0x1D70), None);
        assert_eq!(not_served(0x2357, 0x0604), None);
        assert!(named("RTL8922A").is_some() && named("RTL8852BD").is_none());
    }
}
