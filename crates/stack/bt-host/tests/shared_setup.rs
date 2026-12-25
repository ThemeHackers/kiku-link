//! The chip setup before a shared radio opens: each family's loader has the
//! adapter to itself first, then the shared radio opens it. The adapters are
//! fakes whose firmware runs already, except where a test says otherwise.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use bt_hci::{
    ControlData, ControlKind, ControlRequest, HciBackend, TransportKind, TransportSource, Upstream, UsbNeeds,
};
use bt_host::{A2dpSetup, BtHost, HostConfig, InitFailure};
use media_queue::stats::LinkStats;

const COMMAND: u8 = 1;
const EVENT: u8 = 4;

type Log = Arc<Mutex<Vec<String>>>;
/// The return parameters of a command, status first; None: no answer
type Answer = fn(opcode: u16) -> Option<Vec<u8>>;

/// The adapter by itself ("adapter") or behind the shared radio ("shared")
struct Fake {
    name: &'static str,
    usb: (u16, u16),
    log: Log,
    answer: Answer,
    /// The shared radio of most tests: the start ends when it opens
    refuses: bool,
    commands: Option<mpsc::Sender<u16>>,
    upstream: Option<Upstream>,
}

impl Fake {
    fn note(&self, what: &str) {
        self.log.lock().unwrap().push(format!("{} {what}", self.name));
    }
}

impl HciBackend for Fake {
    fn is_async(&self) -> bool {
        false
    }

    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.note("open");
        if self.refuses {
            return Err("the test ends here".into());
        }
        self.upstream = Some(upstream);
        Ok(())
    }

    fn close(&mut self) {
        if self.upstream.take().is_some() {
            self.note("close");
        }
    }

    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        if packet_type != COMMAND {
            return true;
        }
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        self.note(&format!("{opcode:04X}"));
        if let Some(commands) = &self.commands {
            let _ = commands.send(opcode);
        }
        if let (Some(ret), Some(upstream)) = ((self.answer)(opcode), &self.upstream) {
            let mut event = vec![0x0E, ret.len() as u8 + 3, 1, packet[0], packet[1]];
            event.extend_from_slice(&ret);
            upstream.deliver(EVENT, &event);
        }
        true
    }

    fn control(&mut self, r: &ControlRequest) -> Result<Vec<u8>, String> {
        self.note("control");
        match (r.kind, &r.data) {
            (ControlKind::Standard, _) => {
                let mut d = vec![18, 1, 0, 2, 0xE0, 1, 1, 64];
                d.extend_from_slice(&self.usb.0.to_le_bytes());
                d.extend_from_slice(&self.usb.1.to_le_bytes());
                d.extend_from_slice(&[1, 0, 1, 2, 3, 1]);
                Ok(d)
            }
            // Qualcomm's and Atheros' status: patched and configured
            (_, ControlData::In(1)) => Ok(vec![0xC0]),
            (_, ControlData::In(n)) => Ok(vec![0; usize::from(*n)]),
            (_, ControlData::Out(_)) => Ok(Vec::new()),
        }
    }
}

struct Radio {
    usb: (u16, u16),
    log: Log,
    /// What the adapter answers its loader, and the shared radio
    loader: Answer,
    shared: Answer,
    commands: Option<mpsc::Sender<u16>>,
}

impl std::fmt::Debug for Radio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "fake {:04X?}", self.usb)
    }
}

impl TransportSource for Radio {
    fn kind(&self) -> TransportKind {
        TransportKind::SharedRadio
    }

    fn backend(&self, _: UsbNeeds) -> Box<dyn HciBackend> {
        Box::new(Fake {
            name: "shared",
            usb: self.usb,
            log: self.log.clone(),
            answer: self.shared,
            refuses: self.commands.is_none(),
            commands: self.commands.clone(),
            upstream: None,
        })
    }

    fn shared_adapter(&self) -> Option<(u16, u16)> {
        Some(self.usb)
    }

    fn shared_adapter_backend(&self, _: UsbNeeds) -> Option<Box<dyn HciBackend>> {
        Some(Box::new(Fake {
            name: "adapter",
            usb: self.usb,
            log: self.log.clone(),
            answer: self.loader,
            refuses: false,
            commands: None,
            upstream: None,
        }))
    }
}

/// An empty firmware folder: the machine's own files play no part
fn config() -> HostConfig {
    let mut c = HostConfig::new(A2dpSetup::default());
    c.firmware_dir = Some(std::env::temp_dir().join("bluecaster-no-such-firmware-folder"));
    c
}

/// Starts a host on the shared adapter; what was opened and asked, in order
fn start(usb: (u16, u16), loader: Answer, change: fn(&mut HostConfig)) -> (InitFailure, Vec<String>) {
    let log = Log::default();
    let radio = Radio { usb, log: log.clone(), loader, shared: |_| None, commands: None };
    let mut c = config();
    c.firmware_adapter = Some(usb);
    change(&mut c);
    let Err(failure) = BtHost::start(c, Box::new(radio), Arc::new(LinkStats::default())) else {
        panic!("{usb:04X?}: the shared radio refused to open, yet the start worked")
    };
    let log = log.lock().unwrap().clone();
    (failure, log)
}

/// BTstack runs once per process: one test, one start after the other
#[test]
fn chips_are_set_up_before_the_shared_radio_opens() {
    // Read Local Version of a Realtek chip that runs its firmware
    const REALTEK_RUNS: Answer = |op| (op == 0x1001).then(|| vec![0, 11, 1, 0, 11, 0x5D, 0, 0x0E, 0x95]);
    type Family = (&'static str, (u16, u16), Answer, fn(&mut HostConfig));
    let families: [Family; 6] = [
        (
            "Intel",
            (0x8087, 0x0025),
            |op| (op == 0xFC05).then(|| vec![0, 0x37, 0x12, 0, 0x23, 0, 1, 1, 20, 0]),
            |c| c.intel_loader = true,
        ),
        (
            "MediaTek",
            (0x0E8D, 0x0616),
            |op| (op == 0x1001).then(|| vec![0, 11, 0, 0, 11, 0x46, 0, 0, 0]),
            |c| c.mediatek_loader = true,
        ),
        ("Qualcomm", (0x0CF3, 0xE300), |_| None, |c| c.qualcomm_loader = true),
        ("Atheros", (0x0CF3, 0x3004), |_| None, |c| c.atheros_loader = true),
        ("Realtek (driver files)", (0x0BDA, 0xB853), REALTEK_RUNS, |c| {
            c.realtek_driver_chip = Some((0x0BDA, 0xB853));
        }),
        // Without Broadcom's driver its ROM runs: also a loader's success
        (
            "Broadcom",
            (0x0B05, 0x17CB),
            |_| None,
            |c| {
                c.broadcom_ids = vec![(0x0B05, 0x17CB)];
            },
        ),
    ];
    for (family, usb, answer, change) in families {
        let (_, log) = start(usb, answer, change);
        assert_eq!(log[0], "adapter open", "{family}: {log:?}");
        let closed = log.iter().position(|l| l == "adapter close").unwrap_or_else(|| panic!("{family}: {log:?}"));
        assert!(closed > 1, "{family}: the loader asked the adapter nothing: {log:?}");
        assert_eq!(log[closed + 1..], ["shared open"], "{family}");
    }

    // A loader that failed: nothing is shared
    let (_, log) = start(
        (0x8087, 0x0025),
        |op| (op == 0xFC05).then(|| vec![0, 0x37, 0x7F, 0, 0x23, 0, 1, 1, 20, 0]),
        |c| c.intel_loader = true,
    );
    assert_eq!(log[0], "adapter open", "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("shared")), "{log:?}");

    // No loader for the chip (CSR and others that run from ROM)
    let (_, log) = start((0x0A12, 0x0001), |_| None, |_| ());
    assert_eq!(log, ["shared open"]);

    // A Realtek chip of BTstack's table: set up during HCI init, through the
    // shared radio, for the product ID the core found. Its first command of
    // its own (FC61, a register read) is sent only with that ID known. Last,
    // as this start goes on without answers until the process ends.
    let log = Log::default();
    let (commands, sent) = mpsc::channel();
    let radio = Radio {
        usb: (0x0BDA, 0x8771),
        log: log.clone(),
        loader: |_| None,
        shared: |op| match op {
            0x0C03 => Some(vec![0]),
            0x1001 => Some(vec![0, 10, 0x0B, 0, 10, 0x5D, 0, 0x61, 0x87]),
            0x0C14 => Some([vec![0], vec![0; 248]].concat()),
            _ => None,
        },
        commands: Some(commands),
    };
    let mut c = config();
    c.realtek_pid = 0x8771;
    c.realtek_files = Some(("rtl8761bu_fw".into(), "rtl8761bu_config".into()));
    std::thread::spawn(move || drop(BtHost::start(c, Box::new(radio), Arc::new(LinkStats::default()))));
    while sent.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| panic!("{:?}", log.lock().unwrap())) != 0xFC61 {
    }
    let log = log.lock().unwrap();
    assert!(!log.iter().any(|l| l.starts_with("adapter")), "{log:?}");
}
