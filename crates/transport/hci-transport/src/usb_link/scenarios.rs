//! The transport's scenarios, run the same on both links: the WinUSB-style
//! fake link ([`super::fake`]) and the driver link over the in-memory
//! driver ([`super::fake_driver`]), the latter also on drivers of protocol
//! 1.1 and 1.0. Both write one log of what the adapter was asked, so each scenario
//! expects the same entries from either link.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bt_hci::consts::{HCI_ACL_DATA_PACKET, HCI_COMMAND_DATA_PACKET, HCI_EVENT_PACKET};
use bt_hci::{HciBackend, Upstream, UpstreamTap};

use super::cycle::{cycle_port, listed};
use super::driver::{
    DriverFacts, DriverLink, DriverStats, ReadTiming, driver_facts, take_driver_stats, take_read_timing,
};
use super::fake::{FakeLink, FakeSpec, FakeState};
use super::fake_driver::FakeDriverPort;
use super::{LinkDevice, LinkInterface, LinkMethod, Unavailable, UsbLink};
use crate::usb::{OpenFailure, UsbSelector, UsbTransport, last_open_failure, last_opened_instance};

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

/// An in-memory driver of protocol 1.`minor` with `capabilities`
fn older_driver(specs: Vec<FakeSpec>, minor: u16, capabilities: u64) -> (DriverLink<FakeDriverPort>, Arc<FakeState>) {
    let mut port = FakeDriverPort::new(specs);
    port.version.protocol_minor = minor;
    port.version.capabilities = capabilities;
    let state = port.state.clone();
    // A read that lost every packet failed with 57 then
    *state.all_failed_error.lock().unwrap() = Some(driver_proto::status::win32::ADAP_HDW_ERR);
    (DriverLink::with_port(port), state)
}

const CAPABILITIES_1_0: u64 = driver_proto::CAP_ISOCH | driver_proto::CAP_CONTROL_RAW | driver_proto::CAP_CYCLE_PORT;

/// The driver link on a driver of protocol 1.1: no counters
struct Driver11;

impl Harness for Driver11 {
    type L = DriverLink<FakeDriverPort>;
    const DRIVER: &'static str = driver_proto::SERVICE_NAME;
    const METHOD: LinkMethod = LinkMethod::Driver;
    fn make(specs: Vec<FakeSpec>) -> (DriverLink<FakeDriverPort>, Arc<FakeState>) {
        older_driver(specs, 1, CAPABILITIES_1_0 | driver_proto::CAP_READ_TIME)
    }
}

/// The driver link on a driver of protocol 1.0: no read completion times
/// either
struct Driver10;

impl Harness for Driver10 {
    type L = DriverLink<FakeDriverPort>;
    const DRIVER: &'static str = driver_proto::SERVICE_NAME;
    const METHOD: LinkMethod = LinkMethod::Driver;
    fn make(specs: Vec<FakeSpec>) -> (DriverLink<FakeDriverPort>, Arc<FakeState>) {
        older_driver(specs, 0, CAPABILITIES_1_0)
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
            fn driver_link_protocol_1_1() {
                let _one = super::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
                super::$name::<super::Driver11>();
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
    lost_packets_leave_a_gap_in_sco_audio,
    a_read_that_lost_every_packet_names_each_status,
    adapter_on_another_driver_is_not_opened,
    idle_adapter_is_probed,
    idle_adapter_tells_its_address,
    shared_radio_opens_its_adapter_through_the_link,
    shared_radio_waits_for_an_adapter_that_restarts,
    shared_radio_opens_the_voice_pipes_for_its_links,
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

/// A SCO packet of `value`s: handle 1, 48 bytes, which fill one read
/// (three isochronous packets of 17 bytes)
fn sco_packet(value: u8) -> Vec<u8> {
    let mut sco = vec![0x01, 0x00, 48];
    sco.extend([value; 48]);
    sco
}

fn in_packets(data: &[u8]) -> super::fake::IsochTransferIn {
    data.chunks(17).map(|c| Ok(c.to_vec())).collect()
}

fn lost_packets_leave_a_gap_in_sco_audio<H: Harness>() {
    let (usb, state, received) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), true);
    lost_packets_leave_a_gap_in(usb, state, received);
}

/// Reads that lost some or all of their packets: what they cut short is
/// dropped, and the audio after them comes in whole
fn lost_packets_leave_a_gap_in<L: UsbLink>(mut usb: UsbTransport<L>, state: Arc<FakeState>, received: Arc<Received>) {
    let (late, no_hw) = (0xC004_0000_u32 as i32, 0xC002_0000_u32 as i32);
    let sco = |value| (bt_hci::consts::HCI_SCO_DATA_PACKET, sco_packet(value));
    usb.set_sco_config(0x0060, 1);
    assert!(usb.sco_ready());
    state.push_isoch(0x83, in_packets(&sco_packet(1)));
    assert!(received.wait_for(sco(1)));
    // The start of a packet, then a read without one good packet
    state.push_isoch(0x83, in_packets(&sco_packet(2)[..34]));
    state.push_isoch(0x83, vec![Err(no_hw), Err(no_hw), Err(late)]);
    state.push_isoch(0x83, in_packets(&sco_packet(3)));
    assert!(received.wait_for(sco(3)));
    // Several in a row, then one read that lost only its first packet
    for _ in 0..10 {
        state.push_isoch(0x83, vec![Err(late); 3]);
    }
    state.push_isoch(0x83, vec![Err(late), Ok(Vec::new()), Ok(Vec::new())]);
    state.push_isoch(0x83, in_packets(&sco_packet(4)));
    assert!(received.wait_for(sco(4)));
    assert!(usb.sco_ready());
    usb.set_sco_config(0x0060, 0);
    usb.close();
    let audio: Vec<_> = received
        .packets
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.0 == bt_hci::consts::HCI_SCO_DATA_PACKET)
        .cloned()
        .collect();
    assert_eq!(audio, [sco(1), sco(3), sco(4)]);
}

/// The stream itself: such a read succeeds and names each packet's status
fn a_read_that_lost_every_packet_names_each_status<H: Harness>() {
    use super::{IsochInStream, LinkDevice, LinkInterface};
    let (link, state) = H::make(vec![adapter::<H>(0x0A12, 0x0001, false)]);
    let expected = match *state.all_failed_error.lock().unwrap() {
        Some(e) => Err(e),
        None => Ok(()),
    };
    let device = link.open(&link.list().unwrap()[0]).unwrap();
    let interface = device.claim_interface(1).unwrap();
    interface.set_alt_setting(2).unwrap();
    let mut stream = interface.isoch_in(0x83, 2, 3, 17).unwrap();
    let (late, no_hw) = (0xC004_0000_u32 as i32, 0xC002_0000_u32 as i32);
    state.push_isoch(0x83, vec![Err(no_hw), Err(late), Err(late)]);
    state.push_isoch(0x83, vec![Err(late), Ok(vec![7; 17]), Ok(Vec::new())]);
    stream.submit(0, false).unwrap();
    stream.submit(1, true).unwrap();
    let mut read = |slot| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(r) = stream.complete(slot) {
                let packets = stream.packets(slot).into_iter().map(|p| p.map(<[u8]>::to_vec)).collect::<Vec<_>>();
                return (r, packets);
            }
            assert!(Instant::now() < deadline, "read {slot} did not complete");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    assert_eq!(read(0), (expected, vec![Err(no_hw), Err(late), Err(late)]));
    assert_eq!(read(1), (Ok(()), vec![Err(late), Ok(vec![7; 17]), Ok(Vec::new())]));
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

/// Voice links over a shared adapter: the alternate setting follows them, the
/// data goes both ways, and each packet of a host is told once it is out
fn shared_radio_opens_the_voice_pipes_for_its_links<H: Harness>() {
    use bt_hci::consts::HCI_SCO_DATA_PACKET;
    let (link, state) = H::make(vec![adapter::<H>(0x8087, 0x0033, false)]);
    let mut link = Some(link);
    let opener: crate::shared::AdapterOpener = Box::new(move |selector: UsbSelector| {
        let usb = UsbTransport::with_link(link.take().expect("opened once"), selector);
        Box::new(usb.with_sco(true).with_sco_counts(true)) as Box<dyn HciBackend>
    });
    let radio = crate::shared::SharedRadio::new("8087:0033", &[], None).with_link(H::METHOD);
    let mut radio = radio.with_voice(true).with_opener(opener);
    let received = Arc::new(Received::default());
    radio.open(Upstream::for_test(received.clone())).expect("open");
    assert!(radio.carries_sco() && !radio.is_h2());

    // The buffers of the adapter are 64 bytes; the count is that of the queue
    assert!(radio.send(HCI_COMMAND_DATA_PACKET, &[0x05, 0x10, 0x00]));
    wait_logged(&state, "command [05, 10, 00]");
    state.push_in(0x81, &[0x0E, 11, 1, 0x05, 0x10, 0, 0xFD, 3, 64, 8, 0, 1, 0]);
    assert!(received.wait_for((HCI_EVENT_PACKET, vec![0x0E, 11, 1, 0x05, 0x10, 0, 0xFD, 3, 64, 6, 0, 8, 0])));
    // The flow control is the way's own
    assert!(radio.send(HCI_COMMAND_DATA_PACKET, &[0x2F, 0x0C, 1, 1]));
    assert!(received.wait_for((HCI_EVENT_PACKET, vec![0x0E, 4, 1, 0x2F, 0x0C, 0])));

    let before = state.log().len();
    let mut setup = vec![0x28, 0x04, 17, 7, 0];
    setup.extend([0x40, 0x1F, 0, 0, 0x40, 0x1F, 0, 0, 12, 0, 0x60, 0, 2, 0x88, 3]);
    assert!(radio.send(HCI_COMMAND_DATA_PACKET, &setup));
    state.push_in(0x81, &[0x0F, 4, 0, 1, 0x28, 0x04]);
    let up = vec![0x2C, 17, 0, 1, 0, 1, 2, 3, 4, 5, 6, 2, 12, 2, 60, 0, 60, 0, 2];
    state.push_in(0x81, &up);
    assert!(received.wait_for((HCI_EVENT_PACKET, up)));
    let pipes = strings(&["alt 1=2", "isoch_in 0x83 8x3x17", "isoch_out 0x03 20x258"]);
    let log = state.log()[before..].to_vec();
    assert!(log.windows(3).any(|w| w == pipes), "{log:?}");
    assert!(radio.sco_ready());

    state.push_isoch(0x83, in_packets(&sco_packet(7)));
    assert!(received.wait_for((HCI_SCO_DATA_PACKET, sco_packet(7))));
    // Two packets of 24 bytes are one on USB, and both are told with it
    let half = [vec![1, 0, 24], vec![9; 24]].concat();
    assert!(radio.send(HCI_SCO_DATA_PACKET, &half) && radio.send(HCI_SCO_DATA_PACKET, &half));
    // (The fake driver ends no isochronous writes)
    if H::METHOD == LinkMethod::WinUsb {
        let sent = Instant::now();
        while state.isoch_writes() == 0 {
            assert!(sent.elapsed() < Duration::from_secs(5), "no voice went out");
            std::thread::sleep(Duration::from_millis(1));
        }
        state.finish_isoch_write();
        assert!(received.wait_for((HCI_EVENT_PACKET, vec![0x13, 5, 1, 1, 0, 2, 0])));
    }

    // The link ends while data comes in: neither waits for the other
    (0..20).for_each(|_| state.push_isoch(0x83, in_packets(&sco_packet(8))));
    let down = vec![0x05, 4, 0, 1, 0, 0x13];
    state.push_in(0x81, &down);
    assert!(received.wait_for((HCI_EVENT_PACKET, down)));
    wait_logged(&state, "alt 1=0");
    radio.close();
    let no_token = |p: &(u8, Vec<u8>)| p.0 != HCI_EVENT_PACKET || p.1[0] != 0x6F;
    assert!(received.packets.lock().unwrap().iter().all(no_token));
}

/// After its firmware loader an adapter may leave USB for a moment: the
/// shared radio looks for it again, but only for one this process had open
fn shared_radio_waits_for_an_adapter_that_restarts<H: Harness>() {
    let ids = (0x8087, 0x0025);
    let radio = |missing: usize| {
        let opens = Arc::new(Mutex::new(0));
        let counted = opens.clone();
        let opener: crate::shared::AdapterOpener = Box::new(move |selector: UsbSelector| {
            let mut n = counted.lock().unwrap();
            *n += 1;
            let there = if *n > missing { vec![adapter::<H>(ids.0, ids.1, false)] } else { Vec::new() };
            Box::new(UsbTransport::with_link(H::make(there).0, selector)) as Box<dyn HciBackend>
        });
        (crate::shared::SharedRadio::new("8087:0025", &[], None).with_link(H::METHOD).with_opener(opener), opens)
    };
    let upstream = || Upstream::for_test(Arc::new(Received::default()));

    // Another adapter was the last one: this one is not plugged in
    let (mut other, _, _) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), false);
    other.close();
    let (mut unplugged, opens) = radio(usize::MAX);
    assert!(unplugged.open(upstream()).is_err());
    assert_eq!(*opens.lock().unwrap(), 1);

    let (mut loader, _, _) = opened::<H>(adapter::<H>(ids.0, ids.1, false), false);
    loader.close();
    let (mut back, opens) = radio(2);
    back.open(upstream()).expect("it is back");
    assert_eq!(*opens.lock().unwrap(), 3);
    assert_eq!(crate::usb::last_opened(), Some(ids));
    back.close();
}

/// Voice was asked for, but interface 1 is left alone and
/// never reported ready, and everything else works
#[test]
fn a_link_without_isochronous_streams_offers_no_sco() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut link = FakeLink::new(vec![adapter::<Fake>(0x0A12, 0x0001, false)]);
    link.isochronous = false;
    let state = link.state.clone();
    let mut usb = UsbTransport::with_link(link, UsbSelector::default()).with_sco(true);
    usb.open(Upstream::for_test(Arc::new(Received::default()))).expect("open");
    usb.set_sco_config(0x0060, 1);
    assert!(!usb.sco_ready());
    assert!(!usb.can_send(bt_hci::consts::HCI_SCO_DATA_PACKET));
    assert_eq!(state.log(), strings(&["open 0A12:0001", "claim 0", "clear 0x81", "clear 0x82", "clear 0x02"]));
    usb.close();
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

/// The driver has at most 4 configurations, and fewer when one could not be
/// read, but may report as many as the device descriptor says
#[test]
fn a_configuration_the_driver_does_not_have_does_not_stop_the_open() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for (reported, readable, listed) in [(1, 1, 1), (0, 1, 1), (2, 1, 1), (6, 4, 4), (3, 3, 3)] {
        let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
        (port.configs_reported, port.configs_readable) = (reported, readable);
        let link = DriverLink::with_port(port.clone());
        let device = link.open(&link.list().unwrap()[0]).expect("open");
        assert_eq!(device.configurations().len(), listed, "{reported} reported, {readable} readable");
        assert!(device.active_configuration().is_ok());
        drop(device);
        // The whole transport too
        let (result, _) = open_driver(port);
        assert_eq!(result, Ok(()), "{reported} reported, {readable} readable");
    }
}

#[test]
fn an_adapter_without_its_first_configuration_is_refused() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    port.configs_readable = 0;
    let (result, state) = open_driver(port);
    let e = result.unwrap_err();
    assert!(e.contains("cannot read the configuration descriptor"), "{e}");
    assert_eq!(state.log(), strings(&["open 0A12:0001"]));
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

/// A command, an ACL packet each way and voice reads through `H`; what the
/// driver counted while the adapter was open, and at its close
fn driver_counters_of_a_session<H: Harness>() -> (Option<DriverStats>, Option<DriverStats>) {
    let _ = take_driver_stats();
    let (mut usb, state, received) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), true);
    assert!(usb.send(HCI_COMMAND_DATA_PACKET, &[0x01, 0x10, 0x00]));
    wait_logged(&state, "command [01, 10, 00]");
    let acl = vec![0x01, 0x20, 0x04, 0x00, 1, 2, 3, 4];
    state.push_in(0x82, &acl);
    assert!(received.wait_for((HCI_ACL_DATA_PACKET, acl.clone())));
    assert!(usb.send(HCI_ACL_DATA_PACKET, &acl));
    wait_logged(&state, "out 0x02 [01, 20, 04, 00, 01, 02, 03, 04]");
    usb.set_sco_config(0x0060, 1);
    state.push_isoch(0x83, vec![Err(-5); 3]);
    state.push_isoch(0x83, in_packets(&sco_packet(1)));
    assert!(received.wait_for((bt_hci::consts::HCI_SCO_DATA_PACKET, sco_packet(1))));
    let open = take_driver_stats();
    usb.set_sco_config(0x0060, 0);
    usb.close();
    (open, take_driver_stats())
}

#[test]
fn the_drivers_counters_come_in_while_open_and_at_the_close() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (open, closed) = driver_counters_of_a_session::<Driver>();
    let open = open.expect("a 1.2 driver counts");
    assert_eq!((open.control.completed, open.control.bytes), (1, 3), "{open:?}");
    assert_eq!((open.pipe_in.completed, open.pipe_in.bytes), (1, 8), "{open:?}");
    assert_eq!((open.pipe_out.completed, open.pipe_out.bytes), (1, 8), "{open:?}");
    assert_eq!((open.isoch_in.completed, open.isoch_in.bytes), (2, 51), "{open:?}");
    assert_eq!((open.isoch_in_packets_failed, open.isoch_reads_lost), (3, 1), "{open:?}");
    // The open itself came before the first answer
    assert_eq!((open.opens, open.completion_max), (0, 1), "{open:?}");
    // Then the HCI Reset on close with its event, and the cancelled reads;
    // what was taken before is not counted again
    let closed = closed.expect("counted at the close");
    assert_eq!(
        (closed.control.completed, closed.pipe_out.completed, closed.isoch_in.completed),
        (1, 0, 0),
        "{closed:?}"
    );
    assert!(closed.pipe_in.completed >= 1 && closed.pipe_in.cancelled > 0, "{closed:?}");
    assert!(closed.isoch_in.cancelled > 0, "{closed:?}");
    // Nothing open and nothing left
    assert_eq!(take_driver_stats(), None);
    // Drivers without counters, and WinUSB: nothing, and no request for them
    assert_eq!(driver_counters_of_a_session::<Driver11>(), (None, None));
    assert_eq!(driver_counters_of_a_session::<Driver10>(), (None, None));
    assert_eq!(driver_counters_of_a_session::<Fake>(), (None, None));
}

/// The facts of an adapter opened through `H`, after an ACL packet in:
/// before the counters were taken, after that, and after the close
fn facts_of_a_session<H: Harness>() -> [Option<DriverFacts>; 3] {
    let (mut usb, state, received) = opened::<H>(adapter::<H>(0x0A12, 0x0001, false), false);
    let facts = || driver_facts(&last_opened_instance().expect("opened"));
    let acl = vec![0x01, 0x20, 0x04, 0x00, 1, 2, 3, 4];
    state.push_in(0x82, &acl);
    assert!(received.wait_for((HCI_ACL_DATA_PACKET, acl)));
    let before = facts();
    let _ = (take_read_timing(), take_driver_stats());
    let after = facts();
    usb.close();
    drop(usb);
    [before, after, facts()]
}

#[test]
fn the_facts_of_the_driver_last_from_the_open_to_the_close() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let _ = take_driver_stats();
    let [before, after, closed] = facts_of_a_session::<Driver>();
    let (before, after) = (before.expect("open"), after.expect("open"));
    assert_eq!(before.version.protocol_minor, driver_proto::PROTOCOL_MINOR);
    assert_eq!(before.stats, None, "nothing asked for the counters yet");
    assert_eq!(before.acl.expect("timed").reads, 1);
    // Taking the counters for the log leaves them here
    assert_eq!(after.acl, before.acl);
    assert_eq!(after.stats.expect("a 1.2 driver counts").pipe_in.completed, 1);
    assert_eq!(closed, None);
    // The next open counts from 0; older drivers have less to tell
    let [_, after, _] = facts_of_a_session::<Driver11>();
    let after = after.expect("open");
    assert_eq!((after.acl.expect("timed").reads, after.stats), (1, None));
    let [_, after, _] = facts_of_a_session::<Driver10>();
    let after = after.expect("open");
    assert_eq!((after.version.protocol_minor, after.events, after.acl, after.stats), (0, None, None, None));
    assert_eq!(facts_of_a_session::<Fake>(), [None; 3]);
}

/// WinUSB does not document what a read that lost every packet ends with:
/// an error works like the success of the other scenario
#[test]
fn winusb_style_error_for_a_read_that_lost_every_packet() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (usb, state, received) = opened::<Fake>(adapter::<Fake>(0x0A12, 0x0001, false), true);
    *state.all_failed_error.lock().unwrap() = Some(driver_proto::status::win32::GEN_FAILURE);
    lost_packets_leave_a_gap_in(usb, state, received);
}

// ---- The USB port reset ----

/// The instance ID both fakes give their first adapter
const FIRST: &str = r"USB\VID_0A12&PID_0001\0";

/// The transport is closed, the port reset through an open of its own, and
/// the transport opens the adapter again once it is back
#[test]
fn a_port_reset_through_the_driver_brings_the_adapter_back() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    let (state, ports) = (port.state.clone(), port.ports());
    ports.looks_away.store(2, std::sync::atomic::Ordering::SeqCst);
    let link = DriverLink::with_port(port);
    let mut usb = UsbTransport::with_link(link.clone(), UsbSelector::default());
    usb.open(Upstream::for_test(Arc::new(Received::default()))).expect("open");
    // One open at a time: refused while the stack has the adapter
    let e = cycle_port(&link, FIRST).unwrap_err();
    assert!(e.contains("error 5"), "{e}");
    assert!(!state.log().contains(&"cycle port".to_string()));
    usb.close();
    let before = state.log().len();
    assert_eq!(cycle_port(&link, &FIRST.to_lowercase()), Ok(()));
    // No interface is claimed for it
    assert_eq!(state.log()[before..], strings(&["open 0A12:0001", "cycle port"]));
    assert!(!listed(&link, FIRST));
    assert!(!listed(&link, FIRST));
    assert!(listed(&link, FIRST));
    usb.open(Upstream::for_test(Arc::new(Received::default()))).expect("open after the reset");
    usb.close();
}

/// The handle that asked for the reset, its interface and its reads are
/// dead afterwards
#[test]
fn a_port_reset_ends_everything_on_the_old_handle() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let link = DriverLink::with_port(FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]));
    let device = link.open(&link.list().unwrap()[0]).expect("open");
    let interface = device.claim_interface(0).expect("claim");
    let mut events = interface.interrupt_in(0x81).expect("event pipe");
    super::LinkPipe::submit(&mut events, nusb::transfer::Buffer::new(64));
    std::thread::sleep(Duration::from_millis(50));
    device.cycle_port().expect("reset");
    let read = super::LinkPipe::wait_next_complete(&mut events, Duration::from_secs(5)).expect("the read ended");
    assert_eq!(read.status, Err(nusb::transfer::TransferError::Cancelled));
    let e = device.claim_interface(0).err().expect("a dead handle");
    assert_eq!(e.refusal, crate::usb::OpenRefusal::Disconnected);
}

#[test]
fn a_port_reset_the_driver_refuses_or_lacks_is_an_error() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let port = FakeDriverPort::new(vec![adapter::<Driver>(0x0A12, 0x0001, false)]);
    let ports = port.ports();
    *ports.refuses.lock().unwrap() = Some(driver_proto::status::win32::GEN_FAILURE);
    let link = DriverLink::with_port(port);
    assert!(cycle_port(&link, FIRST).unwrap_err().contains("error 31"));
    // The adapter left before the answer came: that is the reset
    *ports.refuses.lock().unwrap() = Some(driver_proto::status::win32::DEVICE_NOT_CONNECTED);
    assert_eq!(cycle_port(&link, FIRST), Ok(()));
    assert!(cycle_port(&link, r"USB\VID_0A12&PID_0001\9").is_err());

    // A driver without the capability is never asked
    let (link, state) =
        older_driver(vec![adapter::<Driver>(0x0A12, 0x0001, false)], 0, driver_proto::REQUIRED_CAPABILITIES);
    assert!(cycle_port(&link, FIRST).unwrap_err().contains("cannot reset"));
    assert_eq!(state.log(), strings(&["open 0A12:0001"]));
}

/// WinUSB has no such request: the default of the trait
#[test]
fn winusb_cannot_reset_the_port() {
    let link = FakeLink::new(vec![adapter::<Fake>(0x0A12, 0x0001, false)]);
    assert!(cycle_port(&link, FIRST).unwrap_err().contains("cannot reset"));
}
