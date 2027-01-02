//! An adapter that takes longer over its first HCI Reset than BTstack waits
//! (200 ms): BTstack sends HCI Reset again, and the adapter answers each of
//! them. Without the patch (build.rs, `patch_hci_repeated_reset`) an answer
//! that comes twice, or one that comes while its command is to be sent again,
//! moved HCI init on to waiting for a command it never sent, for good.
//!
//! Against a scripted controller (no emulator), which answers from within
//! `send`: all answers of one step reach BTstack in one go, in this order.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use btstack_sys::consts::*;
use btstack_sys::{App, HciBackend, Source, Stack, Upstream};

const RESET: u16 = 0x0C03;
const READ_LOCAL_VERSION: u16 = 0x1001;
const READ_LOCAL_SUPPORTED_COMMANDS: u16 = 0x1002;
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
struct Case {
    is_async: bool,
    /// The answers wait for this HCI Reset
    answers_from: usize,
    /// "Packet sent" comes after the answers, as when a USB transfer's
    /// completion is seen late
    sent_last: bool,
    /// The answer to a command of the run before comes first
    stray: Option<u16>,
    /// A Command Complete for no command (opcode 0) follows each answer
    empty: bool,
    /// Two more answers to HCI Reset come right before the one to Read Local
    /// Supported Commands
    resets_later: bool,
}

const SLOW: Case =
    Case { is_async: false, answers_from: 2, sent_last: false, stray: None, empty: false, resets_later: false };

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.3
        READ_LOCAL_VERSION => vec![0x0C, 0, 0, 0x0C, 0x1D, 0x00, 0, 0],
        // Read Local Supported Commands: none of the optional ones
        READ_LOCAL_SUPPORTED_COMMANDS => vec![0; 64],
        // Read Local Supported Features: 3-slot packets
        0x1003 => vec![0x01, 0, 0, 0, 0, 0, 0, 0],
        // Read Buffer Size: ACL 1021 x 8
        0x1005 => vec![0xFD, 0x03, 0, 8, 0, 0, 0],
        0x1009 => vec![0x11, 0x00, 0x00, 0xD0, 0xA2, 0x00],
        _ => vec![],
    }
}

struct Scripted {
    case: Case,
    upstream: Option<Upstream>,
    resets: usize,
    unanswered: VecDeque<u16>,
    commands: Arc<Mutex<Vec<u16>>>,
}

impl Scripted {
    fn complete(&self, opcode: u16) {
        let params = answer(opcode);
        let mut event = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1];
        event.extend_from_slice(&opcode.to_le_bytes());
        event.push(0);
        event.extend_from_slice(&params);
        let upstream = self.upstream.as_ref().unwrap();
        upstream.deliver(HCI_EVENT_PACKET, &event);
        if self.case.empty {
            upstream.deliver(HCI_EVENT_PACKET, &[HCI_EVENT_COMMAND_COMPLETE, 3, 1, 0, 0]);
        }
    }

    fn sent(&self) {
        if self.case.is_async {
            self.upstream.as_ref().unwrap().packet_sent();
        }
    }
}

impl HciBackend for Scripted {
    fn is_async(&self) -> bool {
        self.case.is_async
    }
    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.upstream = Some(upstream);
        Ok(())
    }
    fn close(&mut self) {}
    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        assert_eq!(packet_type, HCI_COMMAND_DATA_PACKET);
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        self.commands.lock().unwrap().push(opcode);
        if opcode == RESET {
            self.resets += 1;
            if let Some(stray) = self.case.stray.filter(|_| self.resets == 1) {
                self.complete(stray);
            }
        }
        self.unanswered.push_back(opcode);
        // BTstack takes "packet sent" before the packets that wait with it:
        // to come late, it is told with the next wake
        if !self.case.sent_last {
            self.sent();
        }
        if self.resets >= self.case.answers_from {
            while let Some(opcode) = self.unanswered.pop_front() {
                if self.case.resets_later && opcode == READ_LOCAL_SUPPORTED_COMMANDS {
                    self.complete(RESET);
                    self.complete(RESET);
                }
                self.complete(opcode);
            }
        }
        if self.case.sent_last {
            let upstream = self.upstream.clone().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(5));
                upstream.packet_sent();
            });
        }
        true
    }
}

struct TestApp(mpsc::Sender<()>);

impl App for TestApp {
    fn on_packet(&mut self, _s: &Stack, source: Source, packet_type: u8, _channel: u16, p: &[u8]) {
        if source == Source::Hci
            && packet_type == HCI_EVENT_PACKET
            && p.first() == Some(&BTSTACK_EVENT_STATE)
            && p.get(2) == Some(&2)
        {
            let _ = self.0.send(());
        }
    }
    fn on_wake(&mut self, _s: &Stack) {}
    fn on_timer(&mut self, _s: &Stack, _id: u32) {}
}

/// Starts and stops the stack; whether HCI worked within `limit`, and the
/// commands sent until then
fn run(case: Case, limit: Duration) -> (bool, Vec<u16>) {
    let commands = Arc::new(Mutex::new(Vec::new()));
    let (working, is_working) = mpsc::channel();
    let (remote_tx, remote_rx) = mpsc::channel();
    let backend = Scripted { case, upstream: None, resets: 0, unanswered: VecDeque::new(), commands: commands.clone() };
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            s.hci_init(Box::new(backend));
            s.set_link_key_store(None);
            s.l2cap_init();
            s.add_hci_event_handler();
            s.power_on().unwrap();
            remote_tx.send(remote).unwrap();
            Box::new(TestApp(working))
        })
        .unwrap();
    });
    let remote = remote_rx.recv_timeout(WAIT).unwrap();
    let works = is_working.recv_timeout(limit).is_ok();
    let sent = commands.lock().unwrap().clone();
    remote.request_exit();
    thread.join().unwrap();
    (works, sent)
}

fn start(case: Case) -> Vec<u16> {
    let (works, sent) = run(case, WAIT);
    assert!(works, "{case:?}: HCI init stopped after the commands {sent:04X?}");
    sent
}

/// One test: BTstack runs once per process at a time, and each start here is
/// also a restart
#[test]
fn hci_init_goes_on_after_a_repeated_reset() {
    let usual = start(Case { answers_from: 1, ..SLOW });
    let count = |sent: &[u16], opcode| sent.iter().filter(|&&o| o == opcode).count();
    // The commands in the order they first went out. How often is up to the
    // machine: BTstack sends HCI Reset again after every 200 ms it stalls, and
    // a surplus answer has it send the command that waits again
    let order = |sent: &[u16]| {
        let mut order = Vec::new();
        for &opcode in sent {
            if !order.contains(&opcode) {
                order.push(opcode);
            }
        }
        order
    };
    assert_eq!(order(&usual)[..2], [RESET, READ_LOCAL_VERSION]);
    assert!(usual.contains(&READ_LOCAL_SUPPORTED_COMMANDS));

    let mut failed = Vec::new();
    for is_async in [false, true] {
        let slow = Case { is_async, ..SLOW };
        let mut cases = vec![
            slow,
            Case { answers_from: 3, ..slow },
            Case { answers_from: 6, ..slow },
            Case { empty: true, ..slow },
            Case { empty: true, answers_from: 1, ..slow },
            Case { stray: Some(RESET), answers_from: 1, ..slow },
            Case { stray: Some(READ_LOCAL_VERSION), answers_from: 1, ..slow },
            Case { resets_later: true, answers_from: 1, ..slow },
        ];
        if is_async {
            cases.extend(cases.clone().into_iter().map(|c| Case { sent_last: true, ..c }));
        }
        for case in cases {
            // A start given up on while HCI Reset is unanswered leaves
            // nothing to the next one
            let silent = Case { answers_from: usize::MAX, stray: None, ..case };
            assert!(!run(silent, Duration::from_millis(250)).0);
            match std::panic::catch_unwind(|| start(case)) {
                Ok(sent) => {
                    assert!(count(&sent, RESET) >= case.answers_from, "{case:?}: {sent:04X?}");
                    // Nothing left out
                    assert_eq!(order(&sent), order(&usual), "{case:?}");
                }
                Err(e) => failed.push(e.downcast_ref::<String>().cloned().unwrap_or_default()),
            }
        }
    }
    assert!(failed.is_empty(), "{} case(s) failed:\n{}", failed.len(), failed.join("\n"));
}
