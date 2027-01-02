//! The transports as a stack takes them ([`bt_hci::TransportSource`]):
//! [`TransportConfig`] says which one, [`Transport`] makes its backend.

use bt_hci::{HciBackend, TransportKind, TransportSource, UsbNeeds};

use crate::hci_socket::is_controller_name;
use crate::shared::{DeviceBook, SharedRadio, SharedRadioHook};
use crate::usb::link_carries_sco;
use crate::{HciSocketTransport, LinkMethod, TcpH4, UsbSelector, usb_backend};

/// How to reach the controller
#[derive(Debug, Clone)]
pub enum TransportConfig {
    /// A USB adapter; the selector's `link` says how it is reached (WinUSB
    /// or BlueCaster's driver)
    Usb(UsbSelector),
    /// H4 over TCP, "host:port" (bluecaster-emu)
    Tcp(String),
    /// A controller of the system's own driver, "hci0" (Linux only:
    /// elsewhere its backend refuses to open)
    SystemController(String),
    /// Classic audio and BLE peripherals of Windows' on the same USB
    /// adapter (experimental): the stack's host opens the adapter with a
    /// broker in front, and gives Windows a virtual controller over USB/IP.
    /// On Linux, the system gets one of the kernel's virtual controllers.
    /// Elsewhere its backend refuses to open.
    SharedRadio {
        /// The adapter, "VID:PID"; Linux: also its instance ID, or the
        /// controller of the system's own driver ("hci0")
        adapter: String,
        /// The peripherals Windows may connect to, "XX:XX:XX:XX:XX:XX"
        peers: Vec<String>,
        /// Windows may see and connect to all others too
        all: bool,
        /// Voice links, for both hosts
        voice: bool,
        /// How the adapter is reached: WinUSB or BlueCaster's driver, as
        /// the core picked for it (its firmware loader takes the same link)
        link: LinkMethod,
    },
    /// [`TransportConfig::SharedRadio`] in the emulator
    #[cfg(debug_assertions)]
    EmulatedShare(EmulatedShare),
}

impl TransportConfig {
    /// The adapter is shared with Windows (or its stand-in)
    pub fn is_shared_radio(&self) -> bool {
        match self {
            Self::SharedRadio { .. } => true,
            #[cfg(debug_assertions)]
            Self::EmulatedShare(_) => true,
            Self::Usb(_) | Self::Tcp(_) | Self::SystemController(_) => false,
        }
    }
}

/// The loopback port where a program takes the virtual controller in place of
/// an operating system, and how (`--shared-radio-emu`). 0: a free one, which
/// the log tells
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandIn {
    /// Over USB/IP, as Windows does
    UsbIp(u16),
    /// Whole H4 packets, as Linux does. These always include voice data
    Packets(u16),
}

impl std::str::FromStr for StandIn {
    type Err = std::num::ParseIntError;

    /// "9002", or "packets:9002"
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.strip_prefix("packets:") {
            Some(port) => port.parse().map(Self::Packets),
            None => text.parse().map(Self::UsbIp),
        }
    }
}

/// The emulator's shared radio (debug builds, bluecaster-core
/// --shared-radio-emu): the same broker and virtual controller, without
/// hardware and without Windows
#[cfg(debug_assertions)]
#[derive(Debug, Clone)]
pub struct EmulatedShare {
    /// The adapter's place: H4 over TCP, "host:port" (bluecaster-emu)
    pub controller: String,
    /// The adapter the settings name: never opened
    pub adapter: String,
    /// The peripherals the stand-in for Windows may connect to
    pub peers: Vec<String>,
    /// It may see and connect to all others too
    pub all: bool,
    /// Voice links over USB/IP too
    pub voice: bool,
    /// Who gets the virtual controller. None: the system, as with a real
    /// adapter
    pub stand_in: Option<StandIn>,
    /// Where the broker's trace goes
    pub trace: Option<std::path::PathBuf>,
}

/// The transport `config` names
pub struct Transport {
    pub config: TransportConfig,
    /// Told where the shared radio is ([`TransportConfig::SharedRadio`]),
    /// for the Adapters screen
    pub on_shared_radio: Option<SharedRadioHook>,
    /// Which devices are this host's and which Windows', for the shared radio
    pub devices: Option<std::sync::Arc<dyn DeviceBook>>,
}

/// The config alone, as the log has always shown it
impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.config.fmt(f)
    }
}

impl TransportSource for Transport {
    fn kind(&self) -> TransportKind {
        match self.config {
            TransportConfig::Usb(_) => TransportKind::Usb,
            TransportConfig::Tcp(_) => TransportKind::Tcp,
            TransportConfig::SystemController(_) => TransportKind::SystemDriver,
            TransportConfig::SharedRadio { .. } => TransportKind::SharedRadio,
            #[cfg(debug_assertions)]
            TransportConfig::EmulatedShare(_) => TransportKind::SharedRadio,
        }
    }

    fn backend(&self, needs: UsbNeeds) -> Box<dyn HciBackend> {
        match &self.config {
            TransportConfig::Tcp(addr) => Box::new(TcpH4::new(addr.clone())),
            TransportConfig::SystemController(name) => Box::new(HciSocketTransport::new(name.clone())),
            TransportConfig::SharedRadio { adapter, peers, all, voice, link } => Box::new(
                SharedRadio::new(adapter, peers, self.on_shared_radio.clone())
                    .with_devices(self.devices.clone())
                    .with_mediatek(needs.mediatek)
                    .with_all(*all)
                    .with_voice(*voice)
                    .with_link(*link),
            ),
            #[cfg(debug_assertions)]
            TransportConfig::EmulatedShare(share) => {
                Box::new(SharedRadio::emulated(share, self.on_shared_radio.clone()).with_devices(self.devices.clone()))
            }
            TransportConfig::Usb(sel) => {
                let mut sel = sel.clone();
                sel.known.extend(needs.known);
                // MediaTek modules under their maker's VID: the MediaTek
                // path for ISO data (#674)
                sel.mediatek.extend(needs.mediatek);
                usb_backend(sel, needs.sco)
            }
        }
    }

    fn carries_sco(&self) -> bool {
        match &self.config {
            TransportConfig::Usb(sel) => link_carries_sco(sel.link),
            TransportConfig::Tcp(_) => true,
            // The system's driver keeps SCO data to itself
            TransportConfig::SystemController(_) => false,
            TransportConfig::SharedRadio { adapter, voice, link, .. } => {
                *voice && link_carries_sco(*link) && !is_controller_name(adapter)
            }
            #[cfg(debug_assertions)]
            TransportConfig::EmulatedShare(_) => true,
        }
    }

    fn shared_adapter(&self) -> Option<(u16, u16)> {
        self.shared_selector()?.vid_pid
    }

    fn shared_adapter_backend(&self, needs: UsbNeeds) -> Option<Box<dyn HciBackend>> {
        let mut sel = self.shared_selector()?;
        sel.mediatek.extend(needs.mediatek);
        Some(usb_backend(sel, needs.sco))
    }
}

impl Transport {
    /// The shared radio's adapter, on the shared radio's link
    fn shared_selector(&self) -> Option<UsbSelector> {
        let TransportConfig::SharedRadio { adapter, link, .. } = &self.config else { return None };
        let sel = UsbSelector::from_arg(adapter).ok()?;
        Some(UsbSelector { link: *link, ..sel })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transport(config: TransportConfig) -> Transport {
        Transport { config, on_shared_radio: None, devices: None }
    }

    fn shared(adapter: &str) -> Transport {
        transport(TransportConfig::SharedRadio {
            adapter: adapter.into(),
            peers: Vec::new(),
            all: false,
            voice: false,
            link: LinkMethod::Driver,
        })
    }

    #[test]
    fn only_a_shared_radio_has_an_adapter_behind_it() {
        let own = transport(TransportConfig::Usb(UsbSelector::from_arg("8087:0032").unwrap()));
        assert_eq!(own.kind(), TransportKind::Usb);
        assert_eq!(own.shared_adapter(), None);
        assert!(own.shared_adapter_backend(UsbNeeds::default()).is_none());
        let radio = shared("8087:0032");
        assert_eq!(radio.kind(), TransportKind::SharedRadio);
        assert_eq!(radio.shared_adapter(), Some((0x8087, 0x0032)));
        assert_eq!(radio.shared_selector().unwrap().link, LinkMethod::Driver);
        assert_eq!(shared("nonsense").shared_adapter(), None);
    }

    #[test]
    fn where_the_headset_microphone_works() {
        assert!(transport(TransportConfig::Tcp("127.0.0.1:1".into())).carries_sco());
        assert!(!transport(TransportConfig::SystemController("hci0".into())).carries_sco());
        assert!(!shared("8087:0032").carries_sco());
        // With voice links turned on: as the adapter's link does
        for (adapter, link, carries) in [
            ("8087:0032", LinkMethod::WinUsb, link_carries_sco(LinkMethod::WinUsb)),
            ("8087:0032", LinkMethod::Driver, link_carries_sco(LinkMethod::Driver)),
            ("hci0", LinkMethod::WinUsb, false),
        ] {
            let (adapter, peers) = (adapter.into(), Vec::new());
            let shared = TransportConfig::SharedRadio { adapter, peers, all: false, voice: true, link };
            assert_eq!(transport(shared).carries_sco(), carries);
        }
        let usb = |link| transport(TransportConfig::Usb(UsbSelector { link, ..Default::default() }));
        assert_eq!(usb(LinkMethod::WinUsb).carries_sco(), cfg!(any(windows, target_os = "linux", target_os = "macos")));
        assert_eq!(usb(LinkMethod::Driver).carries_sco(), cfg!(windows));
        // The backends agree, as far as they can tell unopened
        for kind in [TransportConfig::SystemController("hci0".into()), TransportConfig::Usb(Default::default())] {
            assert!(!transport(kind).backend(UsbNeeds { sco: true, ..Default::default() }).carries_sco());
        }
    }

    /// Neither exists there: each says so when it is opened
    #[cfg(not(windows))]
    #[test]
    fn windows_only_transports_refuse_to_open() {
        struct Nowhere;
        impl bt_hci::UpstreamTap for Nowhere {
            fn deliver(&self, _: u8, _: &[u8]) {}
        }
        let own_driver = UsbSelector { link: LinkMethod::Driver, ..Default::default() };
        let mut refused = vec![transport(TransportConfig::Usb(own_driver))];
        // Linux has a virtual controller of its own
        if cfg!(not(target_os = "linux")) {
            refused.push(shared("8087:0032"));
        }
        for t in refused {
            let upstream = bt_hci::Upstream::for_test(std::sync::Arc::new(Nowhere));
            let e = t.backend(UsbNeeds::default()).open(upstream).unwrap_err();
            assert!(e.contains("not supported on this system"), "{e}");
        }
        assert_eq!(
            crate::usb::last_open_failure(),
            Some(crate::usb::OpenFailure::LinkUnavailable {
                method: LinkMethod::Driver,
                reason: crate::usb_link::Unavailable::NotSupported
            })
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_controller_of_the_systems_driver_is_for_linux() {
        struct Nowhere;
        impl bt_hci::UpstreamTap for Nowhere {
            fn deliver(&self, _: u8, _: &[u8]) {}
        }
        let t = transport(TransportConfig::SystemController("hci0".into()));
        assert_eq!(t.kind(), TransportKind::SystemDriver);
        let upstream = bt_hci::Upstream::for_test(std::sync::Arc::new(Nowhere));
        let e = t.backend(UsbNeeds::default()).open(upstream).unwrap_err();
        assert!(e.contains("not supported on this system"), "{e}");
    }

    #[test]
    fn the_log_shows_the_config_alone() {
        let config = TransportConfig::Tcp("127.0.0.1:1".into());
        assert_eq!(format!("{:?}", transport(config.clone())), format!("{config:?}"));
        assert_eq!(format!("{:?}", transport(config)), r#"Tcp("127.0.0.1:1")"#);
    }
}
