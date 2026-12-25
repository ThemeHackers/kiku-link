//! SDP queries still waiting for the SDP client when the stack stops are gone
//! at the next start in the same process (issue #1039). BTstack kept its list
//! of waiting requests across sdp_client_deinit, while avrcp_deinit and
//! hfp_deinit zero theirs: the next start's first query then called a NULL
//! callback and the core died with an access violation at address 0
//! (build.rs, patched_sdp_client). Its own test binary: that crash takes the
//! whole process down.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use btstack_sys::consts::*;
use btstack_sys::{App, HciBackend, Source, Stack, Upstream};

/// The devices queried; not the controller's own address (`answer`, 0x1009)
const FIRST: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x33];
const SECOND: [u8; 6] = [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x22];
const WAIT: Duration = Duration::from_secs(5);
/// Serial Port, 0x1101 on the Bluetooth base UUID
const SPP: [u8; 16] = [0, 0, 0x11, 0x01, 0, 0, 0x10, 0, 0x80, 0, 0, 0x80, 0x5F, 0x9B, 0x34, 0xFB];

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.3
        0x1001 => vec![0x0C, 0, 0, 0x0C, 0x1D, 0x00, 0, 0],
        // Read Local Supported Commands: none of the optional ones
        0x1002 => vec![0; 64],
        // Read Local Supported Features: 3-slot packets
        0x1003 => vec![0x01, 0, 0, 0, 0, 0, 0, 0],
        // Read Buffer Size: ACL 1021 x 8
        0x1005 => vec![0xFD, 0x03, 0, 8, 0, 0, 0],
        0x1009 => vec![0x11, 0x00, 0x00, 0xD0, 0xA2, 0x00],
        _ => vec![],
    }
}

/// A controller that initializes and then pages without an answer
struct Scripted {
    upstream: Arc<Mutex<Option<Upstream>>>,
    /// The address of each Create Connection
    paged: mpsc::Sender<[u8; 6]>,
}

impl HciBackend for Scripted {
    fn is_async(&self) -> bool {
        true
    }
    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        *self.upstream.lock().unwrap() = Some(upstream);
        Ok(())
    }
    fn close(&mut self) {}
    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        let upstream = self.upstream.lock().unwrap();
        let upstream = upstream.as_ref().unwrap();
        if packet_type == HCI_COMMAND_DATA_PACKET {
            let opcode = u16::from_le_bytes([packet[0], packet[1]]);
            let mut event;
            if opcode == 0x0405 {
                let mut addr: [u8; 6] = packet[3..9].try_into().unwrap();
                addr.reverse();
                let _ = self.paged.send(addr);
                event = vec![HCI_EVENT_COMMAND_STATUS, 4, 0, 1];
                event.extend_from_slice(&opcode.to_le_bytes());
            } else {
                let params = answer(opcode);
                event = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1];
                event.extend_from_slice(&opcode.to_le_bytes());
                event.push(0);
                event.extend_from_slice(&params);
            }
            upstream.deliver(HCI_EVENT_PACKET, &event);
        }
        upstream.packet_sent();
        true
    }
}

type Action = fn(&Stack);

struct TestApp {
    working: mpsc::Sender<()>,
    action: Action,
    done: mpsc::Sender<()>,
}

impl App for TestApp {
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
        (self.action)(s);
        let _ = self.done.send(());
    }
    fn on_timer(&mut self, _s: &Stack, _id: u32) {}
}

/// One stack start and stop: runs `action` once HCI works and returns the
/// first address the stack pages after it
fn one_run(action: Action) -> [u8; 6] {
    let (working, is_working) = mpsc::channel();
    let (done, is_done) = mpsc::channel();
    let (paged, pages) = mpsc::channel();
    let (remote_tx, remote_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            s.hci_init(Box::new(Scripted { upstream: Arc::default(), paged }));
            s.set_link_key_store(None);
            s.l2cap_init();
            s.sdp_init();
            s.avrcp_init();
            s.add_hci_event_handler();
            s.power_on().unwrap();
            remote_tx.send(remote).unwrap();
            Box::new(TestApp { working, action, done })
        })
        .unwrap();
    });
    let remote = remote_rx.recv_timeout(WAIT).unwrap();
    is_working.recv_timeout(WAIT).expect("HCI working");
    remote.wake();
    is_done.recv_timeout(WAIT).expect("the action ran");
    let page = pages.recv_timeout(WAIT).expect("the query pages the device");
    remote.request_exit();
    thread.join().unwrap();
    page
}

/// The first query holds the SDP client (its page is never answered), so
/// AVRCP's own query waits in the list when the stack stops
fn leave_avrcp_waiting(s: &Stack) {
    assert_eq!(s.sdp_query_services(&FIRST), 0);
    s.avrcp_connect(&FIRST).expect("AVRCP connect");
}

/// The same with the RFCOMM channel query
fn leave_rfcomm_waiting(s: &Stack) {
    assert_eq!(s.sdp_query_services(&FIRST), 0);
    assert_eq!(s.sdp_query_rfcomm(&FIRST, &SPP), 0);
}

fn query_services(s: &Stack) {
    assert_eq!(s.sdp_query_services(&SECOND), 0);
}

fn query_rfcomm(s: &Stack) {
    assert_eq!(s.sdp_query_rfcomm(&SECOND, &SPP), 0);
}

/// One test: BTstack runs once per process at a time
#[test]
fn waiting_sdp_queries_do_not_outlive_the_stack() {
    // Without the patch: access violation at 0 in the second run
    assert_eq!(one_run(leave_avrcp_waiting), FIRST);
    assert_eq!(one_run(query_services), SECOND);

    // The shim's own requests can be registered again after a restart
    assert_eq!(one_run(leave_rfcomm_waiting), FIRST);
    assert_eq!(one_run(query_rfcomm), SECOND);
    assert_eq!(one_run(query_services), SECOND);
}
