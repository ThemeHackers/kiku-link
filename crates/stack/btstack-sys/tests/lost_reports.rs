//! Packets the controller sends without a word, against a scripted controller
//! (no emulator): an LE link whose Number Of Completed Packets never come, as
//! after failed reads of its events. With every buffer taken BTstack sends
//! nothing more on the link; told of the packets, it goes on by itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use btstack_sys::consts::*;
use btstack_sys::{App, AttWriteRequest, HciBackend, Source, Stack, Upstream};

const CON: u16 = 0x0040;
/// LE Read Buffer Size's
const BUFFERS: usize = 4;

#[derive(Default)]
struct Controller {
    upstream: Mutex<Option<Upstream>>,
    /// ACL packets BTstack sent
    sent: Mutex<Vec<Vec<u8>>>,
}

impl Controller {
    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        self.upstream.lock().unwrap().as_ref().unwrap().deliver(packet_type, packet);
    }

    fn sent(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    fn wait_sent(&self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.sent() < n {
            assert!(Instant::now() < deadline, "{} of {n} packets sent", self.sent());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The device reads a characteristic that is not there: one packet back
    fn asks(&self) {
        let pdu = [0x08, 0x01, 0x00, 0xFF, 0xFF, 0x3A, 0x2B];
        let mut acl = vec![CON as u8, 0x20, 4 + pdu.len() as u8, 0, pdu.len() as u8, 0, 4, 0];
        acl.extend_from_slice(&pdu);
        self.deliver(HCI_ACL_DATA_PACKET, &acl);
    }
}

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.3, manufacturer 0x05F1
        0x1001 => vec![0x0C, 0, 0, 0x0C, 0xF1, 0x05, 0, 0],
        // Read Local Supported Commands: none of the optional ones
        0x1002 => vec![0; 64],
        // Read Local Supported Features: LE Supported (Controller) only
        0x1003 => vec![0, 0, 0, 0, 0x40, 0, 0, 0],
        // Read Buffer Size: ACL 1021 x 8
        0x1005 => vec![0xFD, 0x03, 0, 8, 0, 0, 0],
        0x1009 => vec![0x11, 0x00, 0x00, 0xD0, 0xA2, 0x00],
        0x2002 => vec![0xFB, 0x00, BUFFERS as u8],
        0x2003 => vec![0; 8],
        0x200F => vec![8],
        _ => vec![],
    }
}

struct Scripted(Arc<Controller>);

impl HciBackend for Scripted {
    fn is_async(&self) -> bool {
        false
    }
    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        *self.0.upstream.lock().unwrap() = Some(upstream);
        Ok(())
    }
    fn close(&mut self) {}
    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        if packet_type == HCI_ACL_DATA_PACKET {
            self.0.sent.lock().unwrap().push(packet.to_vec());
        }
        if packet_type == HCI_COMMAND_DATA_PACKET {
            let opcode = u16::from_le_bytes([packet[0], packet[1]]);
            let params = answer(opcode);
            let mut cc = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1];
            cc.extend_from_slice(&opcode.to_le_bytes());
            cc.push(0);
            cc.extend_from_slice(&params);
            self.0.deliver(HCI_EVENT_PACKET, &cc);
        }
        true
    }
}

struct ServerApp {
    working: mpsc::Sender<()>,
    /// To tell BTstack of the packets on the next wake-up
    tell: Arc<AtomicBool>,
    /// What it counted then, and the failed reads
    held: mpsc::Sender<(Option<u32>, u32)>,
}

impl App for ServerApp {
    fn on_packet(&mut self, _s: &Stack, source: Source, packet_type: u8, _channel: u16, p: &[u8]) {
        if source == Source::Hci
            && packet_type == HCI_EVENT_PACKET
            && p.first() == Some(&BTSTACK_EVENT_STATE)
            && p.get(2) == Some(&2)
        {
            let _ = self.working.send(());
        }
    }
    fn on_wake(&mut self, s: &Stack) {
        if self.tell.swap(false, Ordering::AcqRel) {
            let held = s.acl_packets_in_controller(CON);
            let _ = self.held.send((held, s.event_reads_failed()));
            s.packets_completed(CON, held.unwrap_or(0) as u16);
        }
    }
    fn on_timer(&mut self, _s: &Stack, _id: u32) {}
    fn on_att_read(&mut self, _s: &Stack, _con: u16, _handle: u16, _offset: u16) -> Result<Vec<u8>, u8> {
        Err(0x0A)
    }
    fn on_att_write(&mut self, _s: &Stack, _w: &AttWriteRequest) -> u8 {
        0
    }
}

#[test]
fn a_link_with_no_buffers_left_goes_on_once_told() {
    let controller = Arc::new(Controller::default());
    let (tx, rx) = mpsc::channel();
    let (rtx, rrx) = mpsc::channel();
    let (htx, hrx) = mpsc::channel();
    let tell = Arc::new(AtomicBool::new(false));
    let (c2, tell2) = (controller.clone(), tell.clone());
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            assert!(s.set_le_hidden(false));
            s.hci_init(Box::new(Scripted(c2.clone())));
            s.set_link_key_store(None);
            s.l2cap_init();
            s.add_hci_event_handler();
            s.le_init(Box::new(btstack_sys::MemoryTlv::default()));
            s.att_db_init();
            assert!(s.att_server_init());
            s.power_on().unwrap();
            rtx.send(remote).unwrap();
            Box::new(ServerApp { working: tx, tell: tell2, held: htx })
        })
        .unwrap();
    });
    let remote = rrx.recv_timeout(Duration::from_secs(5)).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).expect("HCI working");
    // LE Connection Complete: handle 0x40, central, peer 00:A2:D0:00:00:12
    let mut lcc = vec![HCI_EVENT_LE_META, 19, 0x01, 0];
    lcc.extend_from_slice(&CON.to_le_bytes());
    lcc.extend_from_slice(&[0, 0, 0x12, 0, 0, 0xD0, 0xA2, 0, 0x18, 0, 0, 0, 0x48, 0, 0]);
    controller.deliver(HCI_EVENT_PACKET, &lcc);

    for n in 1..=BUFFERS {
        controller.asks();
        controller.wait_sent(n);
    }
    // No buffer is left for the next answer
    controller.asks();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(controller.sent(), BUFFERS);

    controller.upstream.lock().unwrap().as_ref().unwrap().event_read_failed();
    let told = || {
        tell.store(true, Ordering::Release);
        remote.wake();
        hrx.recv_timeout(Duration::from_secs(5)).unwrap()
    };
    assert_eq!(told(), (Some(BUFFERS as u32), 1));
    controller.wait_sent(BUFFERS + 1);
    // Only that one counts as held now
    assert_eq!(told(), (Some(1), 1));

    remote.request_exit();
    thread.join().unwrap();
    assert!(!btstack_sys::poisoned());
}
