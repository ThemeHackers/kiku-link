//! Two BIGs terminated while can-send-now was asked for and created again
//! (issue #1211), against a scripted controller (no emulator): each new BIG
//! gives can-send-now once per request, not once more for the request its
//! predecessor left.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use btstack_sys::consts::*;
use btstack_sys::{App, BigParams, HciBackend, Source, Stack, Upstream, events};

const LE_CREATE_BIG: u16 = 0x2068;
const LE_TERMINATE_BIG: u16 = 0x206A;

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.3, manufacturer 0x05F1
        0x1001 => vec![0x0C, 0, 0, 0x0C, 0xF1, 0x05, 0, 0],
        0x1002 => vec![0; 64],
        // Read Local Supported Features: LE Supported (Controller) only
        0x1003 => vec![0, 0, 0, 0, 0x40, 0, 0, 0],
        0x1005 => vec![0xFD, 0x03, 0, 8, 0, 0, 0],
        0x1009 => vec![0x11, 0x00, 0x00, 0xD0, 0xA2, 0x00],
        0x2002 => vec![0xFB, 0x00, 4],
        0x2003 => vec![0; 8],
        0x200F => vec![8],
        _ => vec![],
    }
}

#[derive(Default)]
struct Scripted(Option<Upstream>);

impl HciBackend for Scripted {
    /// As WinUSB: a packet is reported sent before its answer comes
    fn is_async(&self) -> bool {
        true
    }
    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.0 = Some(upstream);
        Ok(())
    }
    fn close(&mut self) {}
    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        let up = self.0.as_ref().unwrap();
        up.deliver(HCI_EVENT_PACKET, &[HCI_EVENT_TRANSPORT_PACKET_SENT, 0]);
        if packet_type != HCI_COMMAND_DATA_PACKET {
            return true;
        }
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        let [lo, hi] = opcode.to_le_bytes();
        let big = packet.get(3).copied().unwrap_or(0);
        match opcode {
            LE_CREATE_BIG => {
                up.deliver(HCI_EVENT_PACKET, &[HCI_EVENT_COMMAND_STATUS, 4, 0, 1, lo, hi]);
                // One BIS, handle 0x10 + BIG
                let mut e = vec![HCI_EVENT_LE_META, 21, 0x1B, 0, big];
                e.extend_from_slice(&[0; 13]);
                e.extend_from_slice(&[8, 0, 1, 0x10 + big, 0]);
                up.deliver(HCI_EVENT_PACKET, &e);
            }
            LE_TERMINATE_BIG => {
                up.deliver(HCI_EVENT_PACKET, &[HCI_EVENT_COMMAND_STATUS, 4, 0, 1, lo, hi]);
                up.deliver(HCI_EVENT_PACKET, &[HCI_EVENT_LE_META, 3, 0x1C, big, 0x16]);
            }
            _ => {
                let params = answer(opcode);
                let mut cc = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1, lo, hi, 0];
                cc.extend_from_slice(&params);
                up.deliver(HCI_EVENT_PACKET, &cc);
            }
        }
        true
    }
}

fn create(s: &Stack) {
    for big_handle in 0..2 {
        let params = BigParams {
            big_handle,
            num_bis: 1,
            sdu_interval_us: 10_000,
            max_sdu: 80,
            max_transport_latency_ms: 60,
            rtn: 4,
            phy: 2,
            packing: 0,
            framing: 0,
            code: None,
        };
        assert_eq!(s.big_create(&params), ERROR_CODE_SUCCESS);
    }
}

struct BroadcastApp {
    up: usize,
    down: usize,
    again: bool,
    room: Arc<Mutex<Vec<u8>>>,
    asked: mpsc::Sender<()>,
}

impl App for BroadcastApp {
    fn on_packet(&mut self, s: &Stack, source: Source, packet_type: u8, _channel: u16, p: &[u8]) {
        if packet_type != HCI_EVENT_PACKET {
            return;
        }
        if source == Source::Iso {
            if let Some(e) = events::bis_can_send_now(p) {
                self.room.lock().unwrap().push(e.big_handle);
            }
            return;
        }
        if source != Source::Hci {
            return;
        }
        if p.first() == Some(&BTSTACK_EVENT_STATE) && p.get(2) == Some(&2) {
            // No room for any SDU: the requests stay open
            s.set_num_iso_packets_to_queue(0);
            for slot in 0..2 {
                s.broadcast_advertise(slot, slot, (160, 160), (80, 80), &[2, 1, 0], &[]).unwrap();
            }
            create(s);
        }
        if let Some(c) = events::big_created(p) {
            assert_eq!(c.status, ERROR_CODE_SUCCESS);
            self.up += 1;
            if !self.up.is_multiple_of(2) {
                return;
            }
            if self.again {
                s.set_num_iso_packets_to_queue(2);
            }
            for big in 0..2 {
                assert_eq!(s.request_bis_can_send_now(big), ERROR_CODE_SUCCESS);
            }
            if self.again {
                let _ = self.asked.send(());
            } else {
                for big in 0..2 {
                    assert_eq!(s.big_terminate(big), ERROR_CODE_SUCCESS);
                }
            }
        }
        if events::big_terminated(p).is_some() {
            self.down += 1;
            if self.down == 2 {
                // BTstack still holds the BIG in this event
                self.again = true;
                s.timer_start(TIMER_LE, 20);
            }
        }
    }
    fn on_wake(&mut self, _s: &Stack) {}
    fn on_timer(&mut self, s: &Stack, id: u32) {
        if id == TIMER_LE {
            create(s);
        }
    }
}

#[test]
fn a_big_created_again_does_not_keep_the_old_request() {
    let room = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::channel();
    let (rtx, rrx) = mpsc::channel();
    let r = room.clone();
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            assert!(s.set_le_hidden(false));
            s.hci_init(Box::new(Scripted::default()));
            s.set_link_key_store(None);
            s.l2cap_init();
            s.add_hci_event_handler();
            s.le_init(Box::new(btstack_sys::MemoryTlv::default()));
            s.power_on().unwrap();
            rtx.send(remote).unwrap();
            Box::new(BroadcastApp { up: 0, down: 0, again: false, room: r, asked: tx })
        })
        .unwrap();
    });
    let remote = rrx.recv_timeout(Duration::from_secs(5)).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).expect("both BIGs up again");
    std::thread::sleep(Duration::from_millis(100));
    remote.request_exit();
    thread.join().unwrap();
    assert!(!btstack_sys::poisoned());
    let mut room = room.lock().unwrap().clone();
    room.sort_unstable();
    assert_eq!(room, [0, 1], "can-send-now per BIG");
}
