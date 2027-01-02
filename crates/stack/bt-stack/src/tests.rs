//! The thread against a transport made of a few answers. The way through a
//! whole stream is bt-engine's to test, and bt-stack-host's.

use std::sync::atomic::AtomicU32;
use std::time::Instant;

use bt_chips::bringup::{Action, ChipLoader, LoadError, LoaderProgress, Outcome};
use bt_chips::probe::ProbeReport;
use bt_chips::tool::Tool;
use bt_hci::{ControlRequest, HciBackend, TransportKind, Upstream, UsbDescriptors, UsbNeeds};

use super::*;

const A: BdAddr = BdAddr([0, 0xA2, 0xD0, 0, 0, 2]);

#[derive(Debug, Clone, Default)]
struct Fake {
    refuses_to_open: bool,
    /// The transport has room for one packet at a time and says when
    is_async: bool,
    /// It breaks when the page comes
    breaks: bool,
    /// Nobody answers the page for as long as the test runs
    silent_page: bool,
    /// The most data it carries in one packet
    max_acl_payload: Option<u16>,
    /// Its VID:PID
    usb: Option<(u16, u16)>,
    /// A shared radio with this adapter behind it
    adapter: Option<Arc<Fake>>,
    /// It leaves USB as it is closed, as with new firmware
    restarts: bool,
    /// What the loader had done to it, in order
    log: Arc<Mutex<Vec<String>>>,
    /// Packets sent, and those sent without room
    sent: Arc<AtomicU32>,
    overrun: Arc<AtomicU32>,
    closed: Arc<AtomicBool>,
}

struct FakeBackend {
    fake: Fake,
    up: Option<Upstream>,
    busy: Arc<AtomicBool>,
}

impl TransportSource for Fake {
    fn kind(&self) -> TransportKind {
        TransportKind::Tcp
    }

    fn backend(&self, _needs: UsbNeeds) -> Box<dyn HciBackend> {
        Box::new(FakeBackend { fake: self.clone(), up: None, busy: Arc::default() })
    }

    fn shared_adapter_backend(&self, needs: UsbNeeds) -> Option<Box<dyn HciBackend>> {
        assert!(!needs.sco, "no loader sends voice");
        Some(self.adapter.as_ref()?.backend(needs))
    }
}

impl HciBackend for FakeBackend {
    fn is_async(&self) -> bool {
        self.fake.is_async
    }

    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.up = Some(upstream);
        let taken = |adapter: &Arc<Fake>| !adapter.closed.load(Ordering::Acquire);
        assert!(!self.fake.adapter.as_ref().is_some_and(taken), "the loader still has the adapter");
        if self.fake.refuses_to_open { Err("no such adapter".into()) } else { Ok(()) }
    }

    fn close(&mut self) {
        if let Some(up) = self.up.take().filter(|_| self.fake.restarts) {
            up.fail("unplugged");
        }
        self.fake.closed.store(true, Ordering::Release);
    }

    fn can_send(&mut self, _packet_type: u8) -> bool {
        !self.busy.load(Ordering::Acquire)
    }

    fn set_bootloader(&mut self, on: bool) {
        lock(&self.fake.log).push(format!("bootloader {on}"));
    }

    fn control(&mut self, request: &ControlRequest) -> Result<Vec<u8>, String> {
        assert!(!self.busy.load(Ordering::Acquire), "a command is still on its way");
        lock(&self.fake.log).push(format!("control {:02X}", request.request));
        Ok(vec![7])
    }

    fn max_acl_payload(&self) -> Option<u16> {
        self.fake.max_acl_payload
    }

    fn usb_descriptors(&mut self) -> Option<UsbDescriptors> {
        let (vid, pid) = self.fake.usb?;
        let device = [&[18, 1, 0, 2, 0xE0, 1, 1, 64][..], &vid.to_le_bytes(), &pid.to_le_bytes(), &[0; 6]].concat();
        Some(UsbDescriptors { device, ..UsbDescriptors::default() })
    }

    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        // Only a loader's commands go by the data pipe
        assert!(packet_type == 1 || packet[1] == 0xFC);
        if packet[1] == 0xFC {
            lock(&self.fake.log).push(format!("{packet_type}: {:02X}", packet[0]));
        }
        self.fake.sent.fetch_add(1, Ordering::Relaxed);
        if self.busy.swap(true, Ordering::AcqRel) && self.fake.is_async {
            self.fake.overrun.fetch_add(1, Ordering::Relaxed);
        }
        let up = self.up.clone().unwrap();
        let [a, b] = [packet[0], packet[1]];
        let answers: Vec<Vec<u8>> = match u16::from_le_bytes([a, b]) {
            // Everything listed
            0x1002 => vec![[&[0x0E, 68, 1, a, b, 0][..], &[0xFF; 64]].concat()],
            // The loader is not answered
            0xFC0F => vec![],
            0x1009 => vec![vec![0x0E, 10, 1, a, b, 0, 1, 2, 3, 4, 5, 6]],
            0x1005 => vec![vec![0x0E, 11, 1, a, b, 0, 0xFD, 3, 0, 8, 0, 0, 0]],
            // The page: nobody there
            0x0405 if self.fake.breaks => {
                up.fail("unplugged");
                vec![]
            }
            // It ends when it is cancelled
            0x0405 if self.fake.silent_page => vec![vec![0x0F, 4, 0, 1, a, b]],
            0x0408 => {
                vec![vec![0x0E, 4, 1, a, b, 0], [&[0x03, 11, 2, 0, 0][..], &packet[3..9], &[1, 0]].concat()]
            }
            0x0405 => vec![vec![0x0F, 4, 0, 1, a, b], [&[0x03, 11, 4, 0, 0][..], &packet[3..9], &[1, 0]].concat()],
            _ => vec![vec![0x0E, 4, 1, a, b, 0]],
        };
        let (busy, is_async) = (self.busy.clone(), self.fake.is_async);
        let answer = move || {
            busy.store(false, Ordering::Release);
            up.packet_sent();
            for p in &answers {
                up.deliver(4, p);
            }
        };
        if is_async {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(2));
                answer();
            });
        } else {
            answer();
        }
        true
    }
}

struct NoKeys;

impl KeyStore for NoKeys {
    fn link_key(&mut self, _addr: BdAddr) -> Option<[u8; 16]> {
        None
    }
    fn store(&mut self, _addr: BdAddr, _key: [u8; 16], _key_type: u8) {}
}

/// What the observer was told, in words
struct Told(Sender<String>);

impl Observer for Told {
    fn event(&mut self, event: &Event) {
        let text = format!("{event:?}");
        let _ = self.0.send(text.split([' ', '(']).next().unwrap_or_default().into());
    }

    fn ended(&mut self, why: &str, asked: bool) {
        let _ = self.0.send(format!("{why} {asked}"));
    }
}

fn start_with(fake: &Fake, capture: HciCapture) -> (Result<Stack, StartError>, Receiver<String>) {
    start_loading(fake, capture, None)
}

fn start_loading(
    fake: &Fake,
    capture: HciCapture,
    loader: Option<LoaderSetup>,
) -> (Result<Stack, StartError>, Receiver<String>) {
    let config = Config {
        local_name: "PC".into(),
        class_of_device: 0x200428,
        page_timeout: Duration::from_secs(20),
        pair_incoming: false,
        media_flush: None,
        endpoints: vec![],
        le: false,
        battery: false,
        voice: false,
        hid: true,
        random: crate::random,
    };
    let (told, events) = mpsc::channel();
    let setup = Setup {
        config,
        transport: Box::new(fake.clone()),
        usb: UsbNeeds::default(),
        loader,
        capture,
        keys: Box::new(NoKeys),
        stats: Arc::default(),
        observer: Box::new(Told(told)),
        tuning: Tuning::default,
        thread_priority: None,
    };
    (Stack::start(setup), events)
}

fn start(fake: &Fake) -> (Result<Stack, StartError>, Receiver<String>) {
    start_with(fake, HciCapture::new())
}

#[test]
fn comes_up_and_goes_down_with_either_kind_of_transport() {
    for is_async in [false, true] {
        let fake = Fake { is_async, ..Fake::default() };
        let (stack, events) = start(&fake);
        let stack = stack.unwrap();
        assert_eq!(stack.controller().acl_packets, 8);
        assert_eq!(stack.connect(A), Err(Error::Connect(ConnectFailure::NoAnswer)));
        // Told before the call returned
        assert_eq!(events.try_iter().collect::<Vec<_>>(), ["Ready", "PageFailed", "ConnectFailed"]);
        assert_eq!(stack.disconnect(A), Ok(()));
        assert_eq!(stack.close(A), Ok(()));
        assert_eq!(stack.start_stream(A), Err(Error::Stream(Failure::BadState)));
        assert_eq!(stack.suspend(A), Err(Error::Stream(Failure::BadState)));
        assert!(stack.probe(Duration::from_secs(5)));
        stack.stop(false);
        assert!(fake.closed.load(Ordering::Acquire));
        assert_eq!((fake.sent.load(Ordering::Relaxed), fake.overrun.load(Ordering::Relaxed)), (15, 0));
        assert_eq!(events.try_iter().last().as_deref(), Some("stopped true"));
        assert!(!stack.probe(Duration::from_secs(5)));
        assert!(matches!(stack.connect(A), Err(Error::Stopped(_))));
    }
}

/// A loader that goes through every kind of step. `last`: the opcode of its
/// last command, FC0F of one that is not answered.
struct Steps {
    last: u8,
    answers: u32,
}

impl ChipLoader for Steps {
    fn vendor(&self) -> &'static str {
        "Test"
    }
    fn start(&mut self) -> Vec<Action> {
        let request = ControlRequest::device_descriptor();
        vec![Action::Bootloader(true), Action::Command(vec![1, 0xFC, 0]), Action::UsbControl(request)]
    }
    fn on_control(&mut self, result: Result<Vec<u8>, String>) -> Vec<Action> {
        assert_eq!(result, Ok(vec![7]));
        vec![
            Action::BulkCommand(vec![2, 0xFC, 0]),
            Action::BulkCommand(vec![3, 0xFC, 0]),
            Action::Command(vec![self.last, 0xFC, 0]),
            // Only the one that gets no answer waits for its end: on a busy PC
            // the answers of another may take longer
            Action::Timer(if self.last == 0x0F { 30 } else { 30_000 }),
        ]
    }
    fn on_event(&mut self, event: &[u8]) -> Vec<Action> {
        assert_eq!(event[..3], [0x0E, 4, 1]);
        self.answers += 1;
        let firmware = "x.bin".to_owned();
        let loaded = Action::Done(Ok(Outcome::Loaded { firmware, detail: None }));
        if self.answers == 4 { vec![Action::Bootloader(false), loaded] } else { vec![] }
    }
    fn on_timeout(&mut self) -> Vec<Action> {
        vec![Action::Done(Err(LoadError::Timeout("download")))]
    }
    fn step(&self) -> &'static str {
        "download"
    }
    fn progress(&self) -> Option<(usize, usize)> {
        Some((self.answers as usize, 4))
    }
}

fn loader(last: u8) -> (LoaderSetup, Arc<Mutex<Vec<LoaderProgress>>>) {
    let shown = Arc::new(Mutex::new(Vec::new()));
    let hook = shown.clone();
    let make = Box::new(move || Box::new(Steps { last, answers: 0 }) as Box<dyn ChipLoader>);
    (LoaderSetup::new(make, Some(Arc::new(move |p| lock(&hook).push(p.clone())))), shown)
}

#[test]
fn a_command_as_it_is_goes_out_and_its_end_is_told() {
    for is_async in [false, true] {
        let fake = Fake { is_async, ..Fake::default() };
        let (stack, events) = start(&fake);
        let stack = stack.unwrap();
        let sent = fake.sent.load(Ordering::Relaxed);
        stack.send_command(0xFD98, vec![0x56, 1]);
        assert!(stack.probe(Duration::from_secs(5)));
        assert_eq!(fake.sent.load(Ordering::Relaxed), sent + 2);
        // Before what was asked for after it
        assert_eq!(events.try_iter().collect::<Vec<_>>(), ["Ready", "CommandAnswered", "Probed"]);
    }
}

#[test]
fn a_loader_runs_before_the_controller_is_set_up() {
    for is_async in [false, true] {
        let fake = Fake { is_async, ..Fake::default() };
        let (setup, shown) = loader(4);
        let (stack, events) = start_loading(&fake, HciCapture::new(), Some(setup));
        let stack = stack.unwrap();
        assert!(stack.probe(Duration::from_secs(5)));
        let steps = ["bootloader true", "1: 01", "control 06", "2: 02", "2: 03", "1: 04", "bootloader false"];
        assert_eq!(*lock(&fake.log), steps);
        assert_eq!(fake.overrun.load(Ordering::Relaxed), 0);
        let shown = lock(&shown);
        assert_eq!((shown[0].percent, shown[0].step.as_str()), (Some(0), "download"));
        assert_eq!(shown.last().map(|p| (p.done, p.step.as_str())), Some((Some(true), "firmware x.bin loaded")));
        // Its answers were not the stack's
        assert_eq!(events.try_iter().collect::<Vec<_>>(), ["Ready", "Probed"]);
    }
}

#[test]
fn a_loader_that_fails_ends_the_start() {
    let fake = Fake { is_async: true, ..Fake::default() };
    let (setup, shown) = loader(0x0F);
    let (stack, events) = start_loading(&fake, HciCapture::new(), Some(setup));
    let failure = LoadFailure {
        vendor: "Test",
        error: LoadError::Timeout("download"),
        missing: vec![],
        step: "download",
        answered: true,
    };
    assert_eq!(stack.unwrap_err(), StartError::Firmware(failure));
    // Still in its bootloader: closed without a reset
    assert_eq!(lock(&fake.log).last().map(String::as_str), Some("1: 0F"));
    assert_eq!(fake.sent.load(Ordering::Relaxed), 4);
    assert!(fake.closed.load(Ordering::Acquire));
    assert_eq!(lock(&shown).last().and_then(|p| p.done), Some(false));
    assert_eq!(events.try_iter().count(), 1);
}

/// The adapter that is shared takes one packet at a time, the shared radio
/// any number
fn shared_radio(adapter: Fake) -> (Fake, Arc<Fake>) {
    let adapter = Arc::new(Fake { is_async: true, ..adapter });
    (Fake { adapter: Some(adapter.clone()), ..Fake::default() }, adapter)
}

#[test]
fn a_loader_has_a_shared_adapter_to_itself() {
    let (fake, adapter) = shared_radio(Fake { restarts: true, ..Fake::default() });
    let (stack, events) = start_loading(&fake, HciCapture::new(), Some(loader(4).0));
    let stack = stack.unwrap();
    assert!(stack.probe(Duration::from_secs(5)));
    // The loader's commands went to the adapter, all others did not
    let steps = ["bootloader true", "1: 01", "control 06", "2: 02", "2: 03", "1: 04", "bootloader false"];
    assert_eq!(*lock(&adapter.log), steps);
    assert_eq!(adapter.sent.load(Ordering::Relaxed), 4);
    assert!(lock(&fake.log).is_empty() && fake.sent.load(Ordering::Relaxed) > 4);
    // That the adapter left USB meanwhile is not told
    assert_eq!(events.try_iter().collect::<Vec<_>>(), ["Ready", "Probed"]);
    stack.stop(false);
    assert!(fake.closed.load(Ordering::Acquire));
}

#[test]
fn a_shared_adapter_without_a_loader_opens_once() {
    let (fake, adapter) = shared_radio(Fake::default());
    // Never opened for a loader, so nobody has it
    adapter.closed.store(true, Ordering::Release);
    let (stack, _events) = start(&fake);
    assert!(stack.is_ok());
    assert_eq!(adapter.sent.load(Ordering::Relaxed), 0);
}

#[test]
fn an_adapter_whose_loader_fails_is_not_shared() {
    let (fake, adapter) = shared_radio(Fake::default());
    let (stack, events) = start_loading(&fake, HciCapture::new(), Some(loader(0x0F).0));
    assert!(matches!(stack, Err(StartError::Firmware(_))));
    assert!(adapter.closed.load(Ordering::Acquire));
    assert_eq!((adapter.sent.load(Ordering::Relaxed), fake.sent.load(Ordering::Relaxed)), (4, 0));
    assert_eq!(events.try_iter().count(), 1);

    let (fake, _) = shared_radio(Fake { refuses_to_open: true, ..Fake::default() });
    let (stack, _events) = start_loading(&fake, HciCapture::new(), Some(loader(4).0));
    assert_eq!(stack.unwrap_err(), StartError::Open("no such adapter".into()));
    assert_eq!(fake.sent.load(Ordering::Relaxed), 0);
}

#[test]
fn a_command_the_adapter_lists_wrongly_is_not_used() {
    for (usb, has) in [(None, true), (Some((0x0BDA, 0x8771)), true), (Some((0x10D7, 0xB012)), false)] {
        let (stack, _events) = start(&Fake { usb, ..Fake::default() });
        assert_eq!(stack.unwrap().controller().commands.read_encryption_key_size(), has);
    }
}

#[test]
fn the_transports_packet_limit_counts() {
    for (max_acl_payload, used) in [(None, 1021), (Some(1023), 1021), (Some(200), 200)] {
        let (stack, _events) = start(&Fake { max_acl_payload, ..Fake::default() });
        assert_eq!(stack.unwrap().controller().acl_len, used);
    }
}

#[test]
fn an_adapter_that_does_not_open_is_told() {
    let fake = Fake { refuses_to_open: true, ..Fake::default() };
    let (stack, events) = start(&fake);
    assert_eq!(stack.unwrap_err(), StartError::Open("no such adapter".into()));
    assert!(fake.closed.load(Ordering::Acquire));
    assert_eq!(events.recv().as_deref(), Ok("no such adapter false"));
}

#[test]
fn an_unplugged_adapter_ends_every_call() {
    let (stack, events) = start(&Fake { breaks: true, ..Fake::default() });
    let stack = stack.unwrap();
    let before = Instant::now();
    assert_eq!(stack.connect(A), Err(Error::Stopped("unplugged".into())));
    assert!(matches!(stack.connect(A), Err(Error::Stopped(_))));
    assert!(before.elapsed() < Duration::from_secs(5));
    assert_eq!(events.try_iter().last().as_deref(), Some("unplugged false"));
}

#[test]
fn a_connect_is_cancelled_and_a_lost_adapter_is_left_alone() {
    let (stack, _events) = start(&Fake { silent_page: true, ..Fake::default() });
    let stack = Arc::new(stack.unwrap());
    let canceller = stack.canceller();
    let connecting = {
        let stack = stack.clone();
        std::thread::spawn(move || stack.connect(A))
    };
    std::thread::sleep(Duration::from_millis(50));
    canceller.cancel();
    assert_eq!(connecting.join().unwrap(), Err(Error::Connect(ConnectFailure::Cancelled)));
    // It holds until it is taken back
    assert_eq!(stack.connect(A), Err(Error::Connect(ConnectFailure::Cancelled)));
    canceller.clear();
    let connecting = {
        let stack = stack.clone();
        std::thread::spawn(move || stack.connect(A))
    };
    std::thread::sleep(Duration::from_millis(50));
    let before = Instant::now();
    stack.stop(true);
    assert!(before.elapsed() < Duration::from_secs(1));
    assert!(matches!(connecting.join().unwrap(), Err(Error::Stopped(_))));
}

#[test]
fn there_is_one_media_sink_and_it_takes_nothing_without_a_stream() {
    let (stack, _events) = start(&Fake::default());
    let stack = stack.unwrap();
    let mut sink = stack.take_media_sink().unwrap();
    assert!(stack.take_media_sink().is_none());
    assert!(!sink.send(&media_queue::MediaPacket::default()));
    stack.return_media_sink(sink);
    assert!(stack.take_media_sink().is_some());
}

#[test]
fn both_directions_are_captured() {
    let path = std::env::temp_dir().join(format!("bt-stack-capture-{}.pklg", std::process::id()));
    let capture = HciCapture::new();
    capture.start(&path).unwrap();
    drop(start_with(&Fake::default(), capture.clone()));
    capture.stop();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let (mut commands, mut events, mut at) = (0, 0, 0);
    while at + 13 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        match bytes[at + 12] {
            0 => commands += 1,
            1 => events += 1,
            _ => {}
        }
        at += 4 + len;
    }
    assert_eq!((commands, events), (13, 13));
}

fn tool(fake: &Fake, tool: Tool) -> ProbeReport {
    run_tool(ToolSetup {
        tool,
        transport: Box::new(fake.clone()),
        usb: UsbNeeds::default(),
        capture: HciCapture::new(),
        firmware_dir: std::env::temp_dir(),
    })
}

fn script(text: &str) -> Tool {
    Tool::script(bt_chips::script::parse(text).unwrap())
}

#[test]
fn the_chip_probe_reads_and_sets_nothing_up() {
    for is_async in [false, true] {
        let fake = Fake { is_async, usb: Some((0x0BDA, 0xE822)), ..Fake::default() };
        let report = tool(&fake, Tool::probe());
        assert_eq!(report.error, None);
        assert_eq!(report.steps.len(), 9);
        assert!(report.steps.iter().all(|s| s.answer.is_some()), "{report:?}");
        assert_eq!(report.summary().address.as_deref(), Some("06:05:04:03:02:01"));
        assert_eq!(report.usb.unwrap().device[8..12], [0xDA, 0x0B, 0x22, 0xE8]);
        // The 8 reads and no more, and closed without a reset
        assert_eq!((fake.sent.load(Ordering::Relaxed), fake.overrun.load(Ordering::Relaxed)), (8, 0));
        assert_eq!(*lock(&fake.log), ["bootloader true", "control 06"]);
        assert!(fake.closed.load(Ordering::Acquire));
    }
}

#[test]
fn a_chip_script_uploads_its_file_and_stops_at_a_failure() {
    let file = format!("bt-stack-script-{}.bin", std::process::id());
    let path = std::env::temp_dir().join(&file);
    std::fs::write(&path, [7; 5]).unwrap();
    for is_async in [false, true] {
        let fake = Fake { is_async, ..Fake::default() };
        let text = format!("bootloader off\nbulk fc02\nupload {file} fc03 01 chunk=2\nusb in vendor device 63 0 0 1");
        let report = tool(&fake, script(&text));
        assert_eq!((report.error, report.steps.len()), (None, 4));
        let steps = ["bootloader true", "bootloader false", "2: 02", "1: 03", "1: 03", "1: 03", "control 63"];
        assert_eq!(*lock(&fake.log), steps);
        assert_eq!(fake.overrun.load(Ordering::Relaxed), 0);

        let fake = Fake { is_async, ..Fake::default() };
        let report = tool(&fake, script("hci fc01\nexpect ff timeout=20\nhci fc02"));
        assert!(report.error.unwrap().starts_with("line 2: "));
        assert_eq!(report.steps.len(), 2);
        assert_eq!(*lock(&fake.log), ["bootloader true", "1: 01"]);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_chip_tool_tells_what_went_wrong_with_the_adapter() {
    let fake = Fake { refuses_to_open: true, ..Fake::default() };
    let report = tool(&fake, Tool::probe());
    assert_eq!(report, bt_chips::tool::failed(bt_chips::tool::NOT_OPENED));
    assert!(fake.closed.load(Ordering::Acquire));
    // Unplugged: what was read until then is there
    let fake = Fake { breaks: true, ..Fake::default() };
    let report = tool(&fake, script("hci 1009\nhci 0405"));
    assert_eq!(report.error.as_deref(), Some("unplugged"));
    assert_eq!(report.steps.iter().map(|s| s.answer.is_some()).collect::<Vec<_>>(), [true, false]);
}
