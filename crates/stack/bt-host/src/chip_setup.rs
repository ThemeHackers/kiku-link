//! Which chip setup runs before HCI init, and on which controllers: the
//! same for an adapter of this stack's own and for one it shares with
//! Windows.

use std::path::Path;

use bt_hci::{TransportKind, TransportSource};

use crate::{HostConfig, broadcom, realtek_btnic};

/// What the controller behind the transport is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Controller {
    /// A real USB adapter this stack opens: its chip is set up here
    Adapter,
    /// Set up by someone else, or nothing to set up: the emulator's (also
    /// behind an emulated shared radio), or one the system's driver runs
    Ready,
}

impl Controller {
    pub fn of(transport: &dyn TransportSource) -> Controller {
        match transport.kind() {
            TransportKind::Usb => Controller::Adapter,
            TransportKind::SharedRadio if transport.shared_adapter().is_some() => Controller::Adapter,
            TransportKind::SharedRadio | TransportKind::Tcp | TransportKind::SystemDriver => Controller::Ready,
        }
    }

    pub fn is_adapter(self) -> bool {
        self == Controller::Adapter
    }
}

/// A firmware loader that needs the adapter for itself before HCI init
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirmwareLoader {
    /// Boots into a bootloader and needs ibt-*.sfi / .ddc
    Intel,
    /// The ROM refuses HCI until its RAM code is downloaded and Bluetooth
    /// switched on
    MediaTek,
    /// The ROM needs its rampatch and NVM, sent with USB requests
    Qualcomm,
    /// The AR30xx ROM needs its patch and system configuration, sent with
    /// USB requests
    Atheros,
    /// The ROM needs the firmware of Realtek's Windows driver, sent in that
    /// driver's own sequence
    RealtekDriver { chip: &'static str, file: &'static str },
    /// The ROM takes the patch of Broadcom's Windows driver
    Broadcom,
}

/// The loader `config` asks for; None: HCI init starts at once, and any
/// setup left (BTstack's Realtek download, a Broadcom .hcd of the firmware
/// folder) runs during it
pub(crate) fn firmware_loader(
    controller: Controller,
    config: &HostConfig,
    firmware_dir: &Path,
) -> Option<FirmwareLoader> {
    if !controller.is_adapter() {
        return None;
    }
    if config.intel_loader {
        return Some(FirmwareLoader::Intel);
    }
    if config.mediatek_loader {
        return Some(FirmwareLoader::MediaTek);
    }
    if config.qualcomm_loader {
        return Some(FirmwareLoader::Qualcomm);
    }
    if config.atheros_loader {
        return Some(FirmwareLoader::Atheros);
    }
    if let Some((vid, pid)) = config.realtek_driver_chip
        && let Some((chip, file)) = realtek_btnic::adapter_chip(vid, pid, crate::realtek_usb_firmware())
    {
        return Some(FirmwareLoader::RealtekDriver { chip, file });
    }
    if config.broadcom_ids.iter().any(|&(vid, pid)| broadcom::patch_files(vid, pid).is_some()) {
        if crate::app::find_bcm_hcd(firmware_dir, &config.broadcom_ids).is_none() {
            return Some(FirmwareLoader::Broadcom);
        }
        tracing::info!("Broadcom adapter: the firmware folder's .hcd is used instead of Broadcom's driver's patch");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use bt_hci::{HciBackend, UsbNeeds};

    #[derive(Debug)]
    struct Source(TransportKind, Option<(u16, u16)>);

    impl TransportSource for Source {
        fn kind(&self) -> TransportKind {
            self.0
        }
        fn backend(&self, _: UsbNeeds) -> Box<dyn HciBackend> {
            unreachable!("only asked what it is")
        }
        fn shared_adapter(&self) -> Option<(u16, u16)> {
            self.1
        }
    }

    #[test]
    fn a_shared_adapter_is_set_up_as_an_own_one() {
        let of = |kind, adapter| Controller::of(&Source(kind, adapter));
        assert_eq!(of(TransportKind::Usb, None), Controller::Adapter);
        assert_eq!(of(TransportKind::SharedRadio, Some((0x0BDA, 0x8771))), Controller::Adapter);
        // The emulator, alone and shared, and a controller of the system
        assert_eq!(of(TransportKind::SharedRadio, None), Controller::Ready);
        assert_eq!(of(TransportKind::Tcp, None), Controller::Ready);
        assert_eq!(of(TransportKind::SystemDriver, None), Controller::Ready);
    }

    #[test]
    fn each_family_gets_its_loader() {
        let none = std::env::temp_dir().join("bluecaster-no-such-firmware-folder");
        let loader = |change: &dyn Fn(&mut HostConfig)| {
            let mut c = HostConfig::new(crate::A2dpSetup::default());
            change(&mut c);
            assert_eq!(firmware_loader(Controller::Ready, &c, &none), None);
            firmware_loader(Controller::Adapter, &c, &none)
        };
        assert_eq!(loader(&|c| c.intel_loader = true), Some(FirmwareLoader::Intel));
        assert_eq!(loader(&|c| c.mediatek_loader = true), Some(FirmwareLoader::MediaTek));
        assert_eq!(loader(&|c| c.qualcomm_loader = true), Some(FirmwareLoader::Qualcomm));
        assert_eq!(loader(&|c| c.atheros_loader = true), Some(FirmwareLoader::Atheros));
        let driver_chip = loader(&|c| c.realtek_driver_chip = Some((0x0BDA, 0x8922)));
        assert!(matches!(driver_chip, Some(FirmwareLoader::RealtekDriver { .. })), "{driver_chip:?}");
        // ASUS USB-BT400, and a Broadcom adapter without a patch
        assert_eq!(loader(&|c| c.broadcom_ids = vec![(0x0B05, 0x17CB)]), Some(FirmwareLoader::Broadcom));
        assert_eq!(loader(&|c| c.broadcom_ids = vec![(0x03F0, 0x231D)]), None);
        // Set up during HCI init, or running from ROM
        assert_eq!(loader(&|c| c.realtek_pid = 0x8771), None);
        assert_eq!(loader(&|_| ()), None);
    }

    #[test]
    fn a_hcd_of_the_firmware_folder_leaves_the_patch_to_hci_init() {
        let dir = std::env::temp_dir().join(format!("bluecaster-hcd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("BCM20702A1-0b05-17cb.hcd"), [0]).unwrap();
        let mut c = HostConfig::new(crate::A2dpSetup::default());
        c.broadcom_ids = vec![(0x0B05, 0x17CB)];
        let loader = firmware_loader(Controller::Adapter, &c, &dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(loader, None);
    }
}
