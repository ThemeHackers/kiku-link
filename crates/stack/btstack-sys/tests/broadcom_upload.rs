//! A Broadcom chip that gets its PatchRAM (.hcd) through BTstack's driver,
//! against a scripted chip: the HCI Reset after the upload is sent again when
//! its answer does not come, and an upload that was cut off leaves the file
//! closed once the next start begins.

use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use btstack_sys::consts::*;
use btstack_sys::{App, HciBackend, Source, Stack, Upstream};

const RESET: u16 = 0x0C03;
const WRITE_RAM: u16 = 0xFC4C;
const LAUNCH_RAM: u16 = 0xFC4E;
const WAIT: Duration = Duration::from_secs(5);

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.0, Broadcom
        0x1001 => vec![0x09, 0, 0, 0x09, 0x0F, 0x00, 0, 0],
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Behaviour {
    Usual,
    /// Falls silent at the first piece of the PatchRAM
    CutOff,
    /// The HCI Reset after the upload gets no answer
    ResetLost,
    /// ... or gets it with that of the second one
    ResetLate,
}

struct Chip {
    behaviour: Behaviour,
    launched: bool,
    /// HCI Resets since the upload
    resets: usize,
    upstream: Option<Upstream>,
    uploading: mpsc::Sender<()>,
}

impl HciBackend for Chip {
    fn is_async(&self) -> bool {
        true
    }
    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.upstream = Some(upstream);
        Ok(())
    }
    fn close(&mut self) {}
    fn send(&mut self, _packet_type: u8, packet: &[u8]) -> bool {
        let upstream = self.upstream.as_ref().unwrap();
        upstream.packet_sent();
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        let params = answer(opcode);
        let mut event = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1];
        event.extend_from_slice(&opcode.to_le_bytes());
        event.push(0);
        event.extend_from_slice(&params);
        match opcode {
            WRITE_RAM => {
                let _ = self.uploading.send(());
                if self.behaviour == Behaviour::CutOff {
                    return true;
                }
            }
            LAUNCH_RAM => self.launched = true,
            RESET if self.launched => {
                self.resets += 1;
                match (self.behaviour, self.resets) {
                    (Behaviour::ResetLost | Behaviour::ResetLate, 1) => return true,
                    (Behaviour::ResetLate, 2) => upstream.deliver(HCI_EVENT_PACKET, &event),
                    _ => {}
                }
            }
            _ => {}
        }
        upstream.deliver(HCI_EVENT_PACKET, &event);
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

/// Starts the stack and stops it once HCI works or the chip fell silent;
/// whether it got that far
fn start(patchram: &Path, behaviour: Behaviour) -> bool {
    let patchram = patchram.to_string_lossy().into_owned();
    let (working, is_working) = mpsc::channel();
    let (uploading, is_uploading) = mpsc::channel();
    let (remote_tx, remote_rx) = mpsc::channel();
    let chip = Chip { behaviour, launched: false, resets: 0, upstream: None, uploading };
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            s.hci_init(Box::new(chip));
            s.set_chipset_bcm(&patchram);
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
    let got_there = if behaviour == Behaviour::CutOff { is_uploading } else { is_working }.recv_timeout(WAIT).is_ok();
    remote.request_exit();
    thread.join().unwrap();
    got_there
}

/// These starts, one after the other; then the file is deleted
fn starts(name: &str, behaviours: &[Behaviour]) -> std::io::Result<()> {
    // BTstack runs once per process at a time
    static LOCK: Mutex<()> = Mutex::new(());
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Two pieces, and the command that starts what was written
    let mut patchram = Vec::new();
    for (opcode, params) in [(WRITE_RAM, &[0xA5; 20][..]), (WRITE_RAM, &[0x5A; 20]), (LAUNCH_RAM, &[0xFF; 4])] {
        patchram.extend_from_slice(&opcode.to_le_bytes());
        patchram.push(params.len() as u8);
        patchram.extend_from_slice(params);
    }
    let file = std::env::temp_dir().join(format!("bc-bcm-{name}-{}.hcd", std::process::id()));
    std::fs::write(&file, patchram).unwrap();
    for &behaviour in behaviours {
        assert!(start(&file, behaviour), "{behaviour:?}");
    }
    std::fs::remove_file(&file)
}

/// BTstack waited for the answer to this HCI Reset for good
#[test]
fn the_reset_after_the_upload_is_sent_again() {
    use Behaviour::*;
    starts("reset", &[Usual, ResetLost, ResetLate, Usual]).unwrap();
}

/// Windows deletes no file the driver still has open
#[test]
fn an_upload_cut_off_leaves_the_file_closed_after_the_next_start() {
    use Behaviour::*;
    starts("cut-off", &[CutOff, Usual]).unwrap();
}
