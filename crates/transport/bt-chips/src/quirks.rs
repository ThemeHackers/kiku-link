//! Controllers that do not do what they say of themselves

/// Actions ATS2851 dongles ("Actions general adapter")
const ATS2851: (u16, u16) = (0x10D7, 0xB012);
/// CSR8510 A10 dongles, many of them clones
const CSR8510: (u16, u16) = (0x0A12, 0x0001);

/// The commands an adapter lists and answers wrongly, as octet and bit of
/// Read Local Supported Commands. A stack treats them as missing.
///
/// - ATS2851: Write Default Erroneous Data Reporting, Read Encryption Key
///   Size, LE Set Address Resolution Enable, LE Set Extended Advertising
///   Enable (refused).
/// - CSR8510: Write Synchronous Flow Control Enable gets no answer, and the
///   controller then answers nothing, not even HCI Reset, until it is
///   unplugged (#569); Write Default Erroneous Data Reporting.
///
/// btstack-sys has the same list for BTstack (transport.rs).
pub fn broken_command_bits(vid: u16, pid: u16) -> &'static [(usize, u8)] {
    match (vid, pid) {
        ATS2851 => &[(18, 3), (20, 4), (35, 1), (36, 5)],
        CSR8510 => &[(10, 4), (18, 3)],
        _ => &[],
    }
}

/// A Realtek adapter still runs its ROM code, which connects to nothing. The
/// ROM code gives the chip's name as LMP subversion (0x8761: RTL8761B), the
/// firmware its own number. An RTL8761B with built-in firmware has the name
/// too, at a newer HCI version than the ROM code's 10 (issue #808).
pub fn realtek_without_firmware(company: u16, lmp_subversion: u16, hci_version: u8) -> bool {
    company == 0x005D && matches!(lmp_subversion >> 8, 0x87 | 0x88) && !(lmp_subversion == 0x8761 && hci_version > 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_adapters_seen_to_do_it() {
        assert!(broken_command_bits(0x10D7, 0xB012).contains(&(20, 4)));
        assert!(!broken_command_bits(0x0A12, 0x0001).contains(&(20, 4)));
        assert!(broken_command_bits(0x0BDA, 0x8771).is_empty());
    }

    #[test]
    fn a_realtek_rom_is_told_from_its_firmware() {
        assert!(realtek_without_firmware(0x005D, 0x8761, 10));
        assert!(realtek_without_firmware(0x005D, 0x8852, 11));
        assert!(!realtek_without_firmware(0x005D, 0x8761, 14), "built-in firmware");
        assert!(!realtek_without_firmware(0x005D, 0xDFC6, 10), "loaded firmware");
        assert!(!realtek_without_firmware(0x000F, 0x8761, 10), "not Realtek");
    }
}
