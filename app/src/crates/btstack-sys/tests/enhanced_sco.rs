//! Enhanced Setup Synchronous Connection (what hfp.c sends on a Qualcomm
//! controller, issue #979), against a scripted H2 controller: the SCO link
//! it opens reaches the transport's set_sco_config, as a legacy Setup
//! Synchronous Connection's does (build.rs, patch_hci_enhanced_sco).
//! Without the patch BTstack had no SCO entry for the link: Synchronous
//! Connection Complete found none and set_sco_config never came, and
//! gap_disconnect refused the link (Unknown Connection Identifier), so the
//! eSCO link stayed up next to the music after the microphone failed.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use btstack_sys::consts::*;
use btstack_sys::{App, HciBackend, Source, Stack, Upstream};

const ACL: u16 = 0x0002;
const SCO: u16 = 0x0003;
/// The headphones' address, as HCI carries it (little endian)
const PEER: [u8; 6] = [0x12, 0x00, 0x00, 0xD0, 0xA2, 0x00];

#[derive(Default)]
struct Controller {
    upstream: Mutex<Option<Upstream>>,
    /// set_sco_config calls: voice setting, connections
    sco_config: Mutex<Vec<(u16, u8)>>,
    /// Opcodes and parameters of the commands BTstack sent
    commands: Mutex<Vec<(u16, Vec<u8>)>>,
}

impl Controller {
    fn deliver(&self, packet_type: u8, packet: &[u8]) {
        self.upstream.lock().unwrap().as_ref().unwrap().deliver(packet_type, packet);
    }
}

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.3, manufacturer Qualcomm (0x001D)
        0x1001 => vec![0x0C, 0, 0, 0x0C, 0x1D, 0x00, 0, 0],
        // Read Local Supported Commands: none of the optional ones
        0x1002 => vec![0; 64],
        // Read Local Supported Features: 3-slot packets, eSCO link
        0x1003 => vec![0x01, 0, 0, 0x80, 0, 0, 0, 0],
        // Read Buffer Size: ACL 1021 x 8, SCO 255 x 8
        0x1005 => vec![0xFD, 0x03, 0xFF, 8, 0, 8, 0],
        0x1009 => vec![0x11, 0x00, 0x00, 0xD0, 0xA2, 0x00],
        _ => vec![],
    }
}

/// Answered with Command Status, as the controller does
fn has_command_status(opcode: u16) -> bool {
    matches!(opcode, 0x0405 | 0x0406 | 0x0409 | 0x0428 | 0x0429 | 0x043D | 0x043E)
}

struct Scripted(Arc<Controller>);

impl HciBackend for Scripted {
    fn is_async(&self) -> bool {
        true
    }
    fn is_h2(&self) -> bool {
        true
    }
    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        *self.0.upstream.lock().unwrap() = Some(upstream);
        Ok(())
    }
    fn close(&mut self) {}
    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        if packet_type == HCI_COMMAND_DATA_PACKET {
            let opcode = u16::from_le_bytes([packet[0], packet[1]]);
            self.0.commands.lock().unwrap().push((opcode, packet[3..].to_vec()));
            if has_command_status(opcode) {
                let mut cs = vec![HCI_EVENT_COMMAND_STATUS, 4, 0, 1];
                cs.extend_from_slice(&opcode.to_le_bytes());
                self.0.deliver(HCI_EVENT_PACKET, &cs);
            } else {
                let params = answer(opcode);
                let mut cc = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1];
                cc.extend_from_slice(&opcode.to_le_bytes());
                cc.push(0);
                cc.extend_from_slice(&params);
                self.0.deliver(HCI_EVENT_PACKET, &cc);
            }
        }
        self.0.upstream.lock().unwrap().as_ref().unwrap().packet_sent();
        true
    }
    fn set_sco_config(&mut self, voice_setting: u16, connections: u8) {
        self.0.sco_config.lock().unwrap().push((voice_setting, connections));
    }
}

/// What the app does on its next wake
enum Action {
    /// A whole HCI command
    Command(Vec<u8>),
    /// gap_disconnect of a handle
    Disconnect(u16),
}

struct VoiceApp {
    working: mpsc::Sender<()>,
    /// Actions for the next wake, with their status back
    actions: mpsc::Receiver<Action>,
    status: mpsc::Sender<u8>,
}

impl App for VoiceApp {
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
        while let Ok(action) = self.actions.try_recv() {
            let status = match action {
                Action::Command(command) => s.cmd_raw(&command),
                Action::Disconnect(handle) => s.disconnect(handle),
            };
            let _ = self.status.send(status);
        }
    }
    fn on_timer(&mut self, _s: &Stack, _id: u32) {}
}

/// Enhanced Setup Synchronous Connection for mSBC, as hfp.c's
/// hfp_send_enhanced_setup_synchronous_connection builds it (transparent
/// air and host data, HCI data path); packet types: EV3 only
fn enhanced_setup_msbc() -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&ACL.to_le_bytes());
    p.extend_from_slice(&8000u32.to_le_bytes());
    p.extend_from_slice(&8000u32.to_le_bytes());
    p.extend_from_slice(&[0x03, 0, 0, 0, 0]); // transmit coding format: transparent
    p.extend_from_slice(&[0x03, 0, 0, 0, 0]); // receive coding format
    p.extend_from_slice(&60u16.to_le_bytes());
    p.extend_from_slice(&60u16.to_le_bytes());
    p.extend_from_slice(&8000u32.to_le_bytes());
    p.extend_from_slice(&8000u32.to_le_bytes());
    p.extend_from_slice(&[0x03, 0, 0, 0, 0]); // input coding format: transparent
    p.extend_from_slice(&[0x03, 0, 0, 0, 0]); // output coding format
    p.extend_from_slice(&16u16.to_le_bytes());
    p.extend_from_slice(&16u16.to_le_bytes());
    p.extend_from_slice(&[0x02, 0x02, 0, 0]); // PCM data format, MSB position
    p.extend_from_slice(&[0x00, 0x00]); // data path: HCI
    p.extend_from_slice(&[1, 1]); // transport unit size
    p.extend_from_slice(&0x000Du16.to_le_bytes()); // max latency
    p.extend_from_slice(&(0x0008u16 ^ 0x03C0).to_le_bytes()); // EV3, EDR bits "don't use"
    p.push(0x02); // retransmission effort
    assert_eq!(p.len(), 59);
    let mut command = 0x043Du16.to_le_bytes().to_vec();
    command.push(p.len() as u8);
    command.extend_from_slice(&p);
    command
}

/// Waits until set_sco_config was called `count` times
fn wait_sco_config(c: &Controller, count: usize) -> Vec<(u16, u8)> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let calls = c.sco_config.lock().unwrap().clone();
        if calls.len() >= count {
            return calls;
        }
        assert!(Instant::now() < deadline, "set_sco_config called {} time(s): {calls:x?}", calls.len());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_enhanced_setup_reaches_set_sco_config_and_can_be_closed() {
    let controller = Arc::new(Controller::default());
    let (tx, rx) = mpsc::channel();
    let (rtx, rrx) = mpsc::channel();
    let (ctx, crx) = mpsc::channel();
    let (stx, srx) = mpsc::channel();
    let c2 = controller.clone();
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            s.hci_init(Box::new(Scripted(c2.clone())));
            s.set_link_key_store(None);
            s.l2cap_init();
            s.add_hci_event_handler();
            s.power_on().unwrap();
            rtx.send(remote).unwrap();
            Box::new(VoiceApp { working: tx, actions: crx, status: stx })
        })
        .unwrap();
    });
    let remote = rrx.recv_timeout(Duration::from_secs(5)).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).expect("HCI working");

    // The headphones' ACL link: Connection Request (BTstack accepts it),
    // then Connection Complete, handle 0x0002
    let mut req = vec![HCI_EVENT_CONNECTION_REQUEST, 10];
    req.extend_from_slice(&PEER);
    req.extend_from_slice(&[0x04, 0x04, 0x24, 0x01]); // headphones, ACL
    controller.deliver(HCI_EVENT_PACKET, &req);
    std::thread::sleep(Duration::from_millis(50));
    let mut cc = vec![HCI_EVENT_CONNECTION_COMPLETE, 11, 0];
    cc.extend_from_slice(&ACL.to_le_bytes());
    cc.extend_from_slice(&PEER);
    cc.extend_from_slice(&[0x01, 0x00]); // ACL, no encryption
    controller.deliver(HCI_EVENT_PACKET, &cc);
    std::thread::sleep(Duration::from_millis(50));

    ctx.send(Action::Command(enhanced_setup_msbc())).unwrap();
    remote.wake();
    assert_eq!(srx.recv_timeout(Duration::from_secs(5)).unwrap(), 0, "Enhanced Setup refused");

    // Synchronous Connection Complete: eSCO, 60-byte packets, transparent air
    let mut scc = vec![HCI_EVENT_SYNCHRONOUS_CONNECTION_COMPLETE, 17, 0];
    scc.extend_from_slice(&SCO.to_le_bytes());
    scc.extend_from_slice(&PEER);
    scc.extend_from_slice(&[0x02, 12, 4]); // eSCO, interval, retransmission window
    scc.extend_from_slice(&60u16.to_le_bytes());
    scc.extend_from_slice(&60u16.to_le_bytes());
    scc.push(0x03);
    controller.deliver(HCI_EVENT_PACKET, &scc);

    // 0x0043: 8-bit transparent, as a legacy setup for mSBC (USB alt 1)
    let calls = wait_sco_config(&controller, 1);
    assert_eq!(calls.last(), Some(&(0x0043, 1)), "{calls:x?}");

    // The audio connection closed (as bt-host does when SCO cannot flow):
    // an HCI Disconnect goes out for the SCO link
    ctx.send(Action::Disconnect(SCO)).unwrap();
    remote.wake();
    assert_eq!(srx.recv_timeout(Duration::from_secs(5)).unwrap(), 0, "gap_disconnect refused");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let sent = controller.commands.lock().unwrap().clone();
        if sent.iter().any(|(op, p)| *op == 0x0406 && p.get(..2) == Some(&SCO.to_le_bytes()[..])) {
            break;
        }
        assert!(Instant::now() < deadline, "no Disconnect for the SCO link: {sent:x?}");
        std::thread::sleep(Duration::from_millis(10));
    }

    remote.request_exit();
    thread.join().unwrap();
    assert!(!btstack_sys::poisoned());
}
