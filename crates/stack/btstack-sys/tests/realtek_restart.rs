//! Starts of a Realtek chip through BTstack's driver, one after the other in
//! the same process, against a scripted chip.
//!
//! A start that ends during the Realtek firmware download (the adapter was
//! unplugged or stopped answering, or the user cancelled) leaves nothing that
//! the next start in the same process trips over. BTstack's driver kept the
//! firmware it was sending, and its check that there is none ended the process
//! at the next download (csrc/realtek.c, `bluecaster_realtek_init`). Its own
//! test binary: that check takes the whole process down.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use btstack_sys::consts::*;
use btstack_sys::{App, HciBackend, Source, Stack, Upstream};

/// The RTL8761BU's USB product ID in BTstack's table
const RTL8761BU: u16 = 0x8771;
const RESET: u16 = 0x0C03;
const READ_ROM_VERSION: u16 = 0xFC6D;
const DOWNLOAD: u16 = 0xFC20;
const WAIT: Duration = Duration::from_secs(5);

/// Return parameters of the Command Complete for `opcode`
fn answer(opcode: u16) -> Vec<u8> {
    match opcode {
        // Read Local Version: HCI 5.1, Realtek, the RTL8761B's ROM code
        0x1001 => vec![0x0A, 0, 0, 0x0A, 0x5D, 0x00, 0x61, 0x87],
        // Read Local Supported Commands: none of the optional ones
        0x1002 => vec![0; 64],
        // Read Local Supported Features: 3-slot packets
        0x1003 => vec![0x01, 0, 0, 0, 0, 0, 0, 0],
        // Read Buffer Size: ACL 1021 x 8
        0x1005 => vec![0xFD, 0x03, 0, 8, 0, 0, 0],
        0x1009 => vec![0x11, 0x00, 0x00, 0xD0, 0xA2, 0x00],
        // A register of the chip (its version, the key ID)
        0xFC61 => vec![0, 0],
        _ => vec![],
    }
}

/// What the chip does with the first HCI Reset, which follows the driver's
/// commands before HCI init
#[derive(Clone, Copy, PartialEq)]
enum FirstReset {
    Answered,
    Lost,
    /// Answered with the second one
    Late,
}

#[derive(Clone, Copy)]
struct Behaviour {
    /// Else it falls silent at the first part
    takes_firmware: bool,
    rom_version: u8,
    first_reset: FirstReset,
}

const USUAL: Behaviour = Behaviour { takes_firmware: true, rom_version: 0, first_reset: FirstReset::Answered };
const CUT_OFF: Behaviour = Behaviour { takes_firmware: false, ..USUAL };

/// A Realtek chip
struct Chip {
    behaviour: Behaviour,
    resets: usize,
    upstream: Option<Upstream>,
    downloading: mpsc::Sender<()>,
    parts: Arc<AtomicUsize>,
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
        if opcode == DOWNLOAD {
            self.parts.fetch_add(1, Ordering::Relaxed);
            let _ = self.downloading.send(());
            if !self.behaviour.takes_firmware {
                return true;
            }
        }
        let params = if opcode == READ_ROM_VERSION { vec![self.behaviour.rom_version, 0] } else { answer(opcode) };
        let mut event = vec![HCI_EVENT_COMMAND_COMPLETE, (4 + params.len()) as u8, 1];
        event.extend_from_slice(&opcode.to_le_bytes());
        event.push(0);
        event.extend_from_slice(&params);
        if opcode == RESET {
            self.resets += 1;
            match (self.behaviour.first_reset, self.resets) {
                (FirstReset::Lost | FirstReset::Late, 1) => return true,
                (FirstReset::Late, 2) => upstream.deliver(HCI_EVENT_PACKET, &event),
                _ => {}
            }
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

/// Starts the stack, stops it once HCI works or the chip fell silent, and
/// returns how many parts of the firmware were sent
fn start(folder: &Path, behaviour: Behaviour) -> usize {
    let folder = folder.to_string_lossy().into_owned();
    let (working, is_working) = mpsc::channel();
    let (downloading, is_downloading) = mpsc::channel();
    let (remote_tx, remote_rx) = mpsc::channel();
    let parts = Arc::new(AtomicUsize::new(0));
    let chip = Chip { behaviour, resets: 0, upstream: None, downloading, parts: parts.clone() };
    let thread = std::thread::spawn(move || {
        btstack_sys::run(move |s, remote| {
            s.hci_init(Box::new(chip));
            s.realtek_setup(RTL8761BU, &folder, None, None);
            s.set_chipset_realtek();
            s.set_link_key_store(None);
            s.l2cap_init();
            s.add_hci_event_handler();
            s.enable_custom_pre_init();
            s.power_on().unwrap();
            remote_tx.send(remote).unwrap();
            Box::new(TestApp(working))
        })
        .unwrap();
    });
    let remote = remote_rx.recv_timeout(WAIT).unwrap();
    let reached = if behaviour.takes_firmware { is_working } else { is_downloading }.recv_timeout(WAIT);
    remote.request_exit();
    thread.join().unwrap();
    reached.expect("the start got as far as it should");
    parts.load(Ordering::Relaxed)
}

/// A "Realtech" patch with one entry for ROM version 0 (chip ID 1) and the
/// RTL8761B's project ID
fn firmware(payload: usize) -> Vec<u8> {
    let mut f = b"Realtech".to_vec();
    f.extend_from_slice(&0x1234_5678u32.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&(payload as u16).to_le_bytes());
    f.extend_from_slice(&22u32.to_le_bytes());
    f.extend(std::iter::repeat_n(0xA5, payload));
    f.extend_from_slice(&[0xFF, 14, 0x01, 0x00, 0x51, 0x04, 0xFD, 0x77]);
    f
}

/// The parts of the firmware sent in each of these starts, one after the
/// other. 600 bytes are three parts of up to 252.
fn starts<const N: usize>(name: &str, behaviours: [Behaviour; N]) -> [usize; N] {
    // BTstack runs once per process at a time
    static LOCK: Mutex<()> = Mutex::new(());
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let folder = std::env::temp_dir().join(format!("bc-rtk-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("rtl8761bu_fw.bin"), firmware(600)).unwrap();
    let parts = behaviours.map(|behaviour| start(&folder, behaviour));
    let _ = std::fs::remove_dir_all(&folder);
    parts
}

#[test]
fn a_download_cut_off_does_not_end_the_next_start() {
    assert_eq!(starts("cut-off", [CUT_OFF, USUAL, CUT_OFF, USUAL]), [1, 3, 1, 3]);
}

/// The file has nothing for the second chip's ROM. The driver took the size
/// it had found for the first one, and sent that much of the file's start.
#[test]
fn firmware_for_another_rom_is_not_sent_after_a_start_that_had_its_own() {
    assert_eq!(starts("rom", [USUAL, Behaviour { rom_version: 1, ..USUAL }, USUAL]), [3, 0, 3]);
}

/// BTstack waited for the answer to this HCI Reset for good
#[test]
fn the_first_reset_is_sent_again() {
    let reset = |first_reset| Behaviour { first_reset, ..USUAL };
    assert_eq!(starts("reset", [reset(FirstReset::Lost), reset(FirstReset::Late), USUAL]), [3, 3, 3]);
}
