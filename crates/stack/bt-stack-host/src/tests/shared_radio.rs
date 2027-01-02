//! An adapter shared with Windows, with hci-transport's own shared radio on
//! the in-memory USB adapter: from the stack through the broker to the
//! endpoints. Nobody attaches the virtual controller here; the emulator's
//! suite "peer" has both hosts.

use std::sync::{Arc, Mutex};

use bt_api::{Adapter as _, Discovery as _};
use bt_hci::{HciBackend, TransportKind, TransportSource, UsbNeeds};
use hci_transport::shared::{SharedRadio, SharedRadioHook, SharedRadioState};

use super::*;

const ADAPTER_ID: (u16, u16) = (0x0A12, 0x0001);

/// What the shared radio told, in order
type States = Arc<Mutex<Vec<SharedRadioState>>>;

#[derive(Debug, Clone)]
pub struct SharedUsb {
    pub usb: UsbFake,
    pub states: States,
}

impl SharedUsb {
    pub fn new(how: Behaviour) -> SharedUsb {
        SharedUsb { usb: UsbFake::new(how), states: States::default() }
    }

    fn count(&self, entry: &str) -> usize {
        self.usb.state.log().iter().filter(|l| *l == entry).count()
    }
}

impl TransportSource for SharedUsb {
    fn kind(&self) -> TransportKind {
        TransportKind::SharedRadio
    }

    fn backend(&self, _needs: UsbNeeds) -> Box<dyn HciBackend> {
        let (usb, states) = (self.usb.clone(), self.states.clone());
        let hook: SharedRadioHook = Arc::new(move |s| states.lock().unwrap().push(s.state));
        let radio = SharedRadio::new("0A12:0001", &[], Some(hook)).with_voice(true);
        Box::new(radio.with_opener(Box::new(move |_| Box::new(usb.transport(true).with_sco_counts(true)))))
    }

    fn carries_sco(&self) -> bool {
        true
    }

    fn shared_adapter(&self) -> Option<(u16, u16)> {
        Some(ADAPTER_ID)
    }

    fn shared_adapter_backend(&self, needs: UsbNeeds) -> Option<Box<dyn HciBackend>> {
        Some(Box::new(self.usb.transport(needs.sco)))
    }
}

/// A Realtek chip that runs its firmware already: the loader asks, and is
/// done
fn realtek() -> Option<Firmware> {
    let chip = ChipFirmware::Realtek(Default::default());
    Some(Firmware { chip, dir: PathBuf::from("no such folder"), adapter: Some(ADAPTER_ID), progress: None })
}

const OPENED: &str = "open 0A12:0001";

#[test]
fn a_loader_then_a_stream_over_a_shared_adapter() {
    let shared = SharedUsb::new(Behaviour { le: true, ..paired() });
    let config = HostConfig { firmware: realtek(), ..config() };
    let host = StackHost::start(config, Box::new(shared.clone()), Arc::default()).unwrap();
    // The loader has the adapter first, by itself
    assert_eq!(shared.count(OPENED), 2);
    let log = shared.usb.state.log();
    let again = log.iter().rposition(|l| l == OPENED).unwrap();
    let asked = |log: &[String]| log.iter().filter(|l| *l == "command [01, 10, 00]").count();
    assert_eq!((asked(&log[..again]), asked(&log[again..])), (1, 1));

    // Windows is offered no more than the stack leaves: a quarter of 8
    assert_eq!(host.stack.controller().acl_packets, 6);
    play(&host);
    let mut media = host.take_media_sink().unwrap();
    for n in 1..=20 {
        assert!(media.send(&packet(true)));
        until("the audio", || shared.usb.fake.world().media == n);
    }
    host.return_media_sink(media);
    // Its scan is the one Windows' scans hear
    assert!(host.le_survey(2).is_some() && host.controller_responds(Duration::from_secs(2)));
    host.shutdown();
    assert_eq!(shared.states.lock().unwrap().last(), Some(&SharedRadioState::Stopped));

    // Without a loader it opens once
    let shared = SharedUsb::new(Behaviour { le: true, company: 0x000A, ..paired() });
    let host = StackHost::start(super::config(), Box::new(shared.clone()), Arc::default()).unwrap();
    assert_eq!(shared.count(OPENED), 1);
    host.shutdown();
}

/// Its firmware is missing: that is told as without sharing, and the shared
/// radio never opens
#[test]
fn an_adapter_without_its_firmware_is_not_shared() {
    let shared = SharedUsb::new(Behaviour { dead: true, ..paired() });
    let config = HostConfig { firmware: realtek(), ..config() };
    let failure = StackHost::start(config, Box::new(shared.clone()), Arc::default()).err();
    assert!(matches!(failure, Some(InitFailure::NoAnswer | InitFailure::FirmwareFailed)), "{failure:?}");
    assert_eq!(shared.count(OPENED), 1);
    assert!(shared.states.lock().unwrap().is_empty());
}
