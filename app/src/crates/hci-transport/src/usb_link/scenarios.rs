//! The transport's scenarios, run the same on both links: the WinUSB-style
//! fake link ([`super::fake`]) and the driver link over the in-memory
//! driver ([`super::fake_driver`]), the latter also on a driver of protocol
//! 1.0. Both write one log of what the adapter was asked, so each scenario
//! expects the same entries from either link.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use btstack_sys::consts::{HCI_ACL_DATA_PACKET, HCI_COMMAND_DATA_PACKET, HCI_EVENT_PACKET};
use btstack_sys::{HciBackend, Upstream, UpstreamTap};

use super::driver::{DriverLink, ReadTiming, take_read_timing};
use super::fake::{FakeLink, FakeSpec, FakeState};
use super::fake_driver::FakeDriverPort;
use super::{LinkMethod, Unavailable, UsbLink};
use crate::usb::{OpenFailure, UsbSelector, UsbTransport, last_open_failure};

/// The open-failure and last-opened records are process-wide
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// A link with fake adapters behind it
trait Harness {
    type L: UsbLink;
    /// The driver service the link takes adapters from
    const DRIVER: &'static str;
    /// The link method the core picks for an adapter on that driver
    const METHOD: LinkMethod;
    fn make(specs: Vec<FakeSpec>) -> (Self::L, Arc<FakeState>);
}

/// The WinUSB-style fake link
struct Fake;

impl Harness for Fake {
    type L = FakeLink;
    const DRIVER: &'static str = "Fake";
    const METHOD: LinkMethod = LinkMethod::WinUsb;
    fn make(specs: Vec<FakeSpec>) -> (FakeLink, Arc<FakeState>) {
        let link = FakeLink::new(specs);
        let state = link.state.clone();
        (link, state)
    }
}

/// The driver link on the in-memory driver
struct Driver;

impl Harness for Driver {
    type L = DriverLink<FakeDriverPort>;
    const DRIVER: &'static str = driver_proto::SERVICE_NAME;
    const METHOD: LinkMethod = LinkMethod::Driver;
    fn make(specs: Vec<FakeSpec>) -> (DriverLink<FakeDriverPort>, Arc<FakeState>) {
        let port = FakeDriverPort::new(specs);
        let state = port.state.clone();
        (DriverLink::with_port(port), state)
    }
}

/// The driver link on a driver of protocol 1.0: no read completion times
struct Driver10;

impl Harness for Driver10 {
    type L = DriverLink<FakeDriverPort>;
    const DRIVER: &'static str = driver_proto::SERVICE_NAME;
    const METHOD: LinkMethod = LinkMethod::Driver;
    fn make(specs: Vec<FakeSpec>) -> (DriverLink<FakeDriverPort>, Arc<FakeState>) {
        let mut port = FakeDriverPort::new(specs);
        port.version.protocol_minor = 0;
        port.version.capabilities &= !driver_proto::CAP_READ_TIME;
        let state = port.state.clone();
        (DriverLink::with_port(port), state)
    }
}

fn adapter<H: Harness>(vid: u16, pid: u16, mediatek: bool) -> FakeSpec {
    FakeSpec { driver: H::DRIVER, ..FakeSpec::adapter(vid, pid, mediatek) }
}

#[derive(Default)]
struct Received {
    packets: Mutex<Vec<(u8, Vec<u8>)>>,
    arrived: Condvar,
}

impl UpstreamTap for Received {
    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        self.packets.lock().unwrap().push((packet_type, packet.to_vec()));
        self.arrived.notify_all();
    }
}

impl Received {
    fn wait_for(&self, packet: (u8, Vec<u8>)) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut packets = self.packets.lock().unwrap();
        while !packets.contains(&packet) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            packets = self.arrived.wait_timeout(packets, left).unwrap().0;
        }
        true
    }
}

fn opened<H: Harness>(spec: FakeSpec, sco: bool) -> (UsbTransport<H::L>, Arc<FakeState>, Arc<Received>) {
    let (link, state) = H::make(vec![spec]);
    let received = Arc::new(Received::default());
    let mut usb = UsbTransport::with_link(link, UsbSelector::default()).with_sco(sco);
    usb.open(Upstream::for_test(received.clone())).expect("open");
    (usb, state, received)
}

/// Waits until the link was asked `entry` (the writer threads)
fn wait_logged(state: &FakeState, entry: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !state.log().iter().any(|e| e == entry) {
        assert!(Instant::now() < deadline, "{entry} not seen: {:?}", state.log());
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn strings(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

/// Each scenario as a test on each link
macro_rules! on_both_links {
    ($($name:ident),* $(,)?) => {
        $(mod $name {
            #[test]
            fn fake_link() {
                let _one = super::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
                super::$name::<super::Fake>();
            }

            #[test]
            fn driver_link() {
                let _one = super::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
                super::$name::<super::Driver>();
            }

            #[test]
            fn driver_link_protocol_1_0() {
                let _one = super::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
                super::$name::<super::Driver10>();
            }
        })*
    };
}

on_both_links!(
    generic_adapter_opens_and_closes,
    mediatek_adapter_keeps_running_pipes_and_takes_interface_2,
    command_out_event_and_acl_in,
    sco_alt_setting_follows_the_links,
    adapter_on_another_driver_is_not_opened,
    idle_adapter_is_probed,
    idle_adapter_tells_its_address,
    shared_radio_opens_its_adapter_through_the_link,
);

fn generic_adapter_opens_and_closes<H: Harness>() {
    let (mut usb, state, _) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), true);
    assert_eq!(crate::usb::last_opened(), Some((0x0A12, 0x0001)));
    // Every HCI pipe cleared, interface 1 claimed and back at alt 0
    assert_eq!(
        state.log(),
        strings(&["open 0A12:0001", "claim 0", "clear 0x81", "clear 0x82", "clear 0x02", "claim 1", "alt 1=0"])
    );
    usb.close();
    // HCI Reset on close; SCO was never started, so no alt change
    let log = state.log();
    assert_eq!(log[7..], strings(&["command [03, 0c, 00]"]));
}

fn mediatek_adapter_keeps_running_pipes_and_takes_interface_2<H: Harness>() {
    let (link, state) = H::make(vec![adapter::<H>(0x0E8D, 0x7925, true)]);
    state.set_halted(&[0x82]);
    let mut usb = UsbTransport::with_link(link, UsbSelector::default());
    usb.open(Upstream::for_test(Arc::new(Received::default()))).expect("open");
    // Only the halted pipe is cleared; no SCO (not offered), ISO on
    // interface 2's larger alternate setting
    assert_eq!(
        state.log(),
        strings(&[
            "open 0E8D:7925",
            "claim 0",
            "get_status 0x81",
            "get_status 0x82",
            "clear 0x82",
            "get_status 0x02",
            "claim 2",
            "alt 2=1",
        ])
    );
    usb.close();
    let log = state.log();
    assert_eq!(log[8..], strings(&["alt 2=0", "command [03, 0c, 00]"]));
}

fn command_out_event_and_acl_in<H: Harness>() {
    let (mut usb, state, received) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), false);
    // Read Local Version Information: a class request to the device
    assert!(usb.can_send(HCI_COMMAND_DATA_PACKET));
    assert!(usb.send(HCI_COMMAND_DATA_PACKET, &[0x01, 0x10, 0x00]));
    wait_logged(&state, "command [01, 10, 00]");
    let complete = vec![0x0E, 0x04, 0x01, 0x01, 0x10, 0x00];
    state.push_in(0x81, &complete);
    assert!(received.wait_for((HCI_EVENT_PACKET, complete)));
    // ACL in on the bulk IN pipe, ACL out on the bulk OUT pipe
    let acl = vec![0x01, 0x20, 0x04, 0x00, 1, 2, 3, 4];
    state.push_in(0x82, &acl);
    assert!(received.wait_for((HCI_ACL_DATA_PACKET, acl.clone())));
    assert!(usb.send(HCI_ACL_DATA_PACKET, &acl));
    wait_logged(&state, "out 0x02 [01, 20, 04, 00, 01, 02, 03, 04]");
    usb.close();
}

fn sco_alt_setting_follows_the_links<H: Harness>() {
    let (mut usb, state, _) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), true);
    assert!(usb.is_h2());
    assert!(!usb.sco_ready());
    let before = state.log().len();
    // One 16-bit link: alt 2 (17-byte packets), 3 ms per read
    usb.set_sco_config(0x0060, 1);
    assert!(usb.sco_ready());
    assert_eq!(state.log()[before..], strings(&["alt 1=2", "isoch_in 0x83 8x3x17", "isoch_out 0x03 20x258"]));
    // The same again changes nothing
    usb.set_sco_config(0x0060, 1);
    assert_eq!(state.log().len(), before + 3);
    // No links: alt 0
    usb.set_sco_config(0x0060, 0);
    assert!(!usb.sco_ready());
    assert_eq!(state.log()[before + 3..], strings(&["alt 1=0"]));
    usb.close();
}

fn adapter_on_another_driver_is_not_opened<H: Harness>() {
    let spec = FakeSpec { driver: "BTHUSB", ..FakeSpec::adapter(0x0A12, 0x0001, false) };
    let (link, state) = H::make(vec![spec]);
    let name = link.driver_name();
    let mut usb = UsbTransport::with_link(link, UsbSelector::default());
    let e = usb.open(Upstream::for_test(Arc::new(Received::default()))).unwrap_err();
    assert!(e.contains(&format!("with the {name} driver")), "{e}");
    assert!(matches!(last_open_failure(), Some(OpenFailure::WrongDriver { .. })));
    assert!(state.log().is_empty());
}

fn idle_adapter_is_probed<H: Harness>() {
    let (link, state) = H::make(vec![adapter::<H>(0x0A12, 0x0001, false)]);
    let id = link.list().unwrap()[0].instance_id.clone();
    let probe = super::probe::probe_interface(&link, &id).unwrap();
    assert_eq!(probe.class, win_sys::usb_adapters::UsbClass::BLUETOOTH);
    assert!(probe.hci_endpoints);
    assert_eq!(probe.num_endpoints, 3);
    assert_eq!(state.log()[..2], strings(&["open 0A12:0001", "claim 0"]));
    assert!(super::probe::probe_interface(&link, r"USB\VID_0A12&PID_0001\other").is_err());
}

fn idle_adapter_tells_its_address<H: Harness>() {
    let (link, state) = H::make(vec![adapter::<H>(0x0A12, 0x0001, false)]);
    let id = link.list().unwrap()[0].instance_id.clone();
    // An unrelated event first, then Command Complete of Read_BD_ADDR
    state.push_in(super::fake::EVENT_IN, &[0x13, 0x01, 0x00]);
    state.push_in(super::fake::EVENT_IN, &[0x0E, 0x0A, 0x01, 0x09, 0x10, 0x00, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]);
    let address = super::probe::read_bd_addr(&link, &id, Duration::from_secs(2)).unwrap();
    assert_eq!(address, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    assert!(state.log().contains(&"command [09, 10, 00]".to_owned()), "{:?}", state.log());
}

/// The shared radio opens its adapter ("VID:PID") through the link the
/// core picked for it, and passes this host's packets both ways
fn shared_radio_opens_its_adapter_through_the_link<H: Harness>() {
    // Another adapter first: the shared radio takes its own by USB IDs
    let (link, state) = H::make(vec![adapter::<H>(0x0A12, 0x0001, false), adapter::<H>(0x8087, 0x0033, false)]);
    let mut link = Some(link);
    let selectors = Arc::new(Mutex::new(Vec::new()));
    let seen = selectors.clone();
    let opener: crate::shared::AdapterOpener = Box::new(move |selector: UsbSelector| {
        seen.lock().unwrap().push((selector.vid_pid, selector.link));
        let link = link.take().expect("opened once");
        Box::new(UsbTransport::with_link(link, selector)) as Box<dyn HciBackend>
    });
    let mut radio = crate::shared::SharedRadio::new("8087:0033", &[], None).with_link(H::METHOD).with_opener(opener);
    let received = Arc::new(Received::default());
    radio.open(Upstream::for_test(received.clone())).expect("open");
    assert_eq!(*selectors.lock().unwrap(), [(Some((0x8087, 0x0033)), H::METHOD)]);
    assert_eq!(crate::usb::last_opened(), Some((0x8087, 0x0033)));
    assert_eq!(state.log()[0], "open 8087:0033");
    // A command through the broker to the adapter, its answer back
    assert!(radio.send(HCI_COMMAND_DATA_PACKET, &[0x01, 0x10, 0x00]));
    wait_logged(&state, "command [01, 10, 00]");
    let complete = vec![0x0E, 0x04, 0x01, 0x01, 0x10, 0x00];
    state.push_in(0x81, &complete);
    assert!(received.wait_for((HCI_EVENT_PACKET, complete)));
    // Classic audio: ACL out on the bulk OUT pipe
    let acl = vec![0x01, 0x20, 0x04, 0x00, 1, 2, 3, 4];
    assert!(radio.send(HCI_ACL_DATA_PACKET, &acl));
    wait_logged(&state, "out 0x02 [01, 20, 04, 00, 01, 02, 03, 04]");
    // Diagnostics read the adapter's descriptors through the link
    assert!(radio.usb_descriptors().is_some());
    radio.close();
    wait_logged(&state, "command [03, 0c, 00]");
}

// ---- The driver link only ----

fn open_driver(port: FakeDriverPort) -> (Result<(), String>, Arc<FakeState>) {
    let state = port.state.clone();
    let mut usb = UsbTransport::with_link(DriverLink::with_port(port), UsbSelector::default());
    let result = usb.open(Upstream::for_test(Arc::new(Received::default())));
    usb.close();
    (result, state)
}

#[test]
fn driver_of_another_protocol_is_refused() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    port.version.protocol_major += 1;
    let (result, state) = open_driver(port);
    let e = result.unwrap_err();
    assert!(e.contains("does not match"), "{e}");
    let Some(OpenFailure::DriverMismatch { mismatch, .. }) = last_open_failure() else { panic!("{e}") };
    assert_eq!(
        mismatch,
        driver_proto::Mismatch::Major { driver: driver_proto::PROTOCOL_MAJOR + 1, app: driver_proto::PROTOCOL_MAJOR }
    );
    // Refused before the adapter was touched
    assert_eq!(state.log(), strings(&["open 0A12:0001"]));
}

#[test]
fn driver_without_isochronous_streams_is_refused() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    port.version.capabilities = driver_proto::CAP_CONTROL_RAW;
    let (result, _) = open_driver(port);
    assert!(result.is_err());
    assert!(matches!(
        last_open_failure(),
        Some(OpenFailure::DriverMismatch {
            mismatch: driver_proto::Mismatch::Capabilities { missing: driver_proto::CAP_ISOCH },
            ..
        })
    ));
}

#[test]
fn newer_driver_of_the_same_protocol_works() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    port.version.protocol_minor += 5;
    let (result, _) = open_driver(port);
    assert_eq!(result, Ok(()));
}

#[test]
fn driver_not_installed_is_said_so() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    port.installed = false;
    let (result, state) = open_driver(port);
    let e = result.unwrap_err();
    assert!(e.contains("not installed"), "{e}");
    assert_eq!(
        last_open_failure(),
        Some(OpenFailure::LinkUnavailable { method: LinkMethod::Driver, reason: Unavailable::NotInstalled })
    );
    assert!(state.log().is_empty());
}

#[test]
fn driver_kept_out_by_its_security_needs_the_service() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    port.may_open = Some(false);
    let (result, state) = open_driver(port);
    assert!(result.is_err());
    // Not "in use" (the open's error 5): said before any open
    assert_eq!(
        last_open_failure(),
        Some(OpenFailure::LinkUnavailable { method: LinkMethod::Driver, reason: Unavailable::NeedsService })
    );
    assert!(state.log().is_empty());
}

#[test]
fn driver_installed_without_adapters_finds_none() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (result, _) = open_driver(FakeDriverPort::new(Vec::new()));
    // No adapter on any driver: the message names none
    assert_eq!(result.unwrap_err(), "no Bluetooth adapter found");
    assert_eq!(last_open_failure(), Some(OpenFailure::NoneFound));
}

/// An event and an ACL packet in through `H`; the read timing since
fn read_timing_of_one_event_and_acl_read<H: Harness>() -> (Option<ReadTiming>, Option<ReadTiming>) {
    let _ = take_read_timing();
    let (mut usb, state, received) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), false);
    let complete = vec![0x0E, 0x04, 0x01, 0x01, 0x10, 0x00];
    state.push_in(0x81, &complete);
    assert!(received.wait_for((HCI_EVENT_PACKET, complete)));
    let acl = vec![0x01, 0x20, 0x04, 0x00, 1, 2, 3, 4];
    state.push_in(0x82, &acl);
    assert!(received.wait_for((HCI_ACL_DATA_PACKET, acl)));
    usb.close();
    take_read_timing()
}

#[test]
fn reads_through_the_driver_tell_how_late_they_were_picked_up() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (events, acl) = read_timing_of_one_event_and_acl_read::<Driver>();
    // The event, and the Command Complete of the HCI Reset on close
    let events = events.expect("timed event reads");
    assert!(events.reads >= 2, "{events:?}");
    assert!(events.pipe_max <= events.max && events.avg <= events.max, "{events:?}");
    assert!(events.max < Duration::from_secs(5), "{events:?}");
    assert!(acl.expect("timed ACL reads").reads >= 1);
    // A 1.0 driver has no completion times: nothing counted, nothing broken
    assert_eq!(read_timing_of_one_event_and_acl_read::<Driver10>(), (None, None));
}

#[test]
fn sco_audio_comes_in_through_the_driver() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (mut usb, state, received) = opened::<Driver>(adapter::<Driver>(0x0A12, 0x0001, false), true);
    usb.set_sco_config(0x0060, 1);
    assert!(usb.sco_ready());
    // One SCO packet (handle 1, 48 bytes) fills one read: 3 packets of 17
    let mut sco = vec![0x01, 0x00, 48];
    sco.extend((0..48).map(|i| i as u8));
    state.push_in(0x83, &sco);
    assert!(received.wait_for((btstack_sys::consts::HCI_SCO_DATA_PACKET, sco)));
    usb.set_sco_config(0x0060, 0);
    usb.close();
}
