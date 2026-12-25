//! The kernel's end is a socket that keeps packets whole, as the node does

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;

use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};

use super::*;
use crate::shared::SharedRadioStatus;

type Told = Arc<Mutex<Vec<SharedRadioStatus>>>;

struct Bench {
    kernel: Option<OwnedFd>,
    radio: Receiver<ToRadio>,
    stop: Arc<AtomicBool>,
    addressed: Arc<AtomicBool>,
    opened: Arc<AtomicBool>,
    told: Told,
    threads: Vec<JoinHandle<()>>,
}

impl Bench {
    fn new(service_timeout: Duration) -> Bench {
        let (node, kernel) =
            socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap();
        let opened = Arc::new(AtomicBool::new(false));
        let mark = opened.clone();
        let open = move || {
            mark.store(true, Ordering::Release);
            Ok(node)
        };
        Bench { kernel: Some(kernel), ..Bench::with(Box::new(open), service_timeout, opened) }
    }

    fn with(open: OpenNode, service_timeout: Duration, opened: Arc<AtomicBool>) -> Bench {
        let told = Told::default();
        let sink = told.clone();
        let status = StatusCell::new(Some(Arc::new(move |s| sink.lock().unwrap().push(s.clone()))));
        let (tx, radio) = mpsc::channel();
        let (stop, addressed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let session = Session { radio: tx, addressed: addressed.clone(), stop: stop.clone(), status: Arc::new(status) };
        let threads = start(open, service_timeout)(session);
        Bench { kernel: None, radio, stop, addressed, opened, told, threads }
    }

    fn kernel(&self) -> &OwnedFd {
        self.kernel.as_ref().unwrap()
    }

    /// What the kernel reads next
    fn hears(&self) -> Option<Vec<u8>> {
        let mut buffer = [0u8; READ_BUFFER];
        read_packet(self.kernel(), &mut buffer, Duration::from_secs(10)).unwrap().map(|n| buffer[..n].to_vec())
    }

    /// The controller is made, as hci258
    fn made(&self) -> Box<dyn PacketLink> {
        self.addressed.store(true, Ordering::Release);
        assert_eq!(self.hears().unwrap(), [0xFF, 0]);
        write_packet(self.kernel(), &[0xFF, 0, 2, 1]).unwrap();
        match self.radio.recv_timeout(Duration::from_secs(10)).unwrap() {
            ToRadio::Taken(link) => link,
            _ => panic!("not taken first"),
        }
    }

    /// The next packet for the virtual controller
    fn packet(&self) -> Vec<u8> {
        let ToRadio::Urb(u) = self.radio.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!("no packet") };
        let mut r = crate::shared::usbip::Radio::<std::net::TcpStream>::default();
        r.urb(&u).unwrap().unwrap()
    }

    fn end(&mut self) -> Option<SharedRadioStatus> {
        for t in self.threads.drain(..) {
            t.join().unwrap();
        }
        self.told.lock().unwrap().last().cloned()
    }

    /// Nobody holds the node any more: the kernel lets the controller go
    fn node_is_closed(&self) -> bool {
        let mut buffer = [0u8; 16];
        read_packet(self.kernel(), &mut buffer, Duration::from_secs(10)).is_err()
    }
}

const LONG: Duration = Duration::from_secs(600);

#[test]
fn the_node_is_opened_only_when_the_address_is_known() {
    let mut b = Bench::new(LONG);
    thread::sleep(Duration::from_millis(200));
    assert!(!b.opened.load(Ordering::Acquire), "the kernel would make a controller by itself");
    let link = b.made();
    b.stop.store(true, Ordering::Release);
    drop(link);
    assert!(b.end().is_none());
}

#[test]
fn a_radio_that_closes_early_opens_nothing() {
    let mut b = Bench::new(LONG);
    b.stop.store(true, Ordering::Release);
    assert!(b.end().is_none());
    assert!(!b.opened.load(Ordering::Acquire));
}

#[test]
fn packets_pass_whole_both_ways() {
    let mut b = Bench::new(LONG);
    let mut link = b.made();
    let reset = [1, 0x03, 0x0C, 0];
    let mut data = vec![2, 0x40, 0x00, 27, 0];
    data.extend(0..27u8);
    write_packet(b.kernel(), &reset).unwrap();
    write_packet(b.kernel(), &data).unwrap();
    assert_eq!(b.packet(), reset);
    assert_eq!(b.packet(), data);
    let answer = [4, 0x0E, 4, 1, 0x03, 0x0C, 0];
    link.send(&answer).unwrap();
    link.send(&data).unwrap();
    assert_eq!(b.hears().unwrap(), answer);
    assert_eq!(b.hears().unwrap(), data);
    // The radio closes: the controller goes away
    b.stop.store(true, Ordering::Release);
    drop(link);
    assert!(b.end().is_none());
    assert!(b.node_is_closed());
}

#[test]
fn a_link_the_radio_gave_up_ends_the_controller() {
    let mut b = Bench::new(LONG);
    drop(b.made());
    let last = b.end().unwrap();
    assert_eq!(last.state, SharedRadioState::Stopped);
    assert!(last.error.unwrap().contains("the kernel refused a packet"));
    assert!(matches!(b.radio.try_recv(), Ok(ToRadio::Detached)));
    assert!(b.node_is_closed());
}

#[test]
fn a_kernel_that_ends_the_controller_is_told() {
    let mut b = Bench::new(LONG);
    let mut link = b.made();
    b.kernel = None;
    // A program that another test starts has a copy of the kernel's end for a
    // moment
    let until = Instant::now() + Duration::from_secs(10);
    while link.send(&[4, 0x0E, 4, 1, 0x03, 0x0C, 0]).is_ok() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    }
    let last = b.end().unwrap();
    assert_eq!(last.state, SharedRadioState::Stopped);
    assert!(last.error.unwrap().contains("the virtual controller ended"));
}

#[test]
fn an_answer_that_is_no_controller_is_an_error() {
    let mut b = Bench::new(LONG);
    b.addressed.store(true, Ordering::Release);
    b.hears();
    write_packet(b.kernel(), &[4, 0x0E, 0]).unwrap();
    assert!(b.end().unwrap().error.unwrap().contains("no controller"));
}

#[test]
fn a_node_that_does_not_open_says_what_to_do() {
    let texts = [
        (OpenFailure::HelperMissing, NO_HELPER),
        (OpenFailure::Refused(Refusal::BadName), NO_HELPER),
        (OpenFailure::Refused(Refusal::Permission), NOT_ALLOWED),
        (OpenFailure::Refused(Refusal::Missing), NO_NODE),
    ];
    for (failure, text) in texts {
        let mut b = Bench::with(Box::new(move || Err(refused(failure).into_owned())), LONG, Arc::default());
        b.addressed.store(true, Ordering::Release);
        let last = b.end().unwrap();
        assert_eq!((last.state, last.error.as_deref()), (SharedRadioState::Stopped, Some(text)));
    }
    assert_eq!(refused(OpenFailure::Refused(Refusal::Other(5))), "/dev/vhci: bluecaster-hci-open refused: system 5");
}

#[test]
fn a_bluetooth_service_that_does_not_come_is_told_until_it_does() {
    let mut b = Bench::new(Duration::ZERO);
    let link = b.made();
    let error = |b: &Bench| b.told.lock().unwrap().last().and_then(|s| s.error.clone());
    let until = Instant::now() + Duration::from_secs(10);
    while error(&b).as_deref() != Some(NO_SERVICE) {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    let mut name = vec![1, 0x13, 0x0C, 248];
    name.resize(4 + 248, 0);
    write_packet(b.kernel(), &name).unwrap();
    assert_eq!(b.packet(), name);
    b.stop.store(true, Ordering::Release);
    drop(link);
    assert_eq!(b.end().unwrap().error, None);
}
