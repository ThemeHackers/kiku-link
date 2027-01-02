//! A Realtek chip that starts without firmware, between a virtual USB adapter
//! and its virtual controller. It takes a download, then the adapter leaves
//! USB once and comes back with the firmware running. The firmware is made
//! up: with it, the packets pass to the controller.
//!
//! The commands are those of bt-chips' `realtek_common`, for an RTL8761BU.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};

pub const ID: (u16, u16) = (0x0BDA, 0x8771);
const FILE: &str = "rtl8761bu_fw.bin";
const COMMAND: u8 = 1;
const EVENT: u8 = 4;
const READ_LOCAL_VERSION: u16 = 0x1001;
const READ_ROM_VERSION: u16 = 0xFC6D;
const READ_REGISTER: u16 = 0xFC61;
const DOWNLOAD: u16 = 0xFC20;
/// In a download's index: the last one
const LAST: u8 = 0x80;
/// What the firmware reports as its own; the file has it at its start
const VERSION: [u8; 4] = [0x22, 0xD9, 0xC6, 0xDF];
const PATCH: usize = 5000;

fn patch() -> Vec<u8> {
    (0..PATCH).map(|i| (i % 251) as u8).collect()
}

/// Writes the firmware file: one patch, for ROM version 1 of the RTL8761BU
pub fn write_file(folder: &Path) -> io::Result<()> {
    let mut file = b"Realtech".to_vec();
    file.extend(VERSION);
    for number in [1, 2, PATCH as u16] {
        file.extend(number.to_le_bytes());
    }
    file.extend(22u32.to_le_bytes());
    file.extend(patch());
    file.extend([0xFF, 14, 1, 0, 0x51, 0x04, 0xFD, 0x77]);
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join(FILE), file)
}

pub struct Rom {
    /// For the USB adapter in place of the controller's
    pub port: u16,
    /// Told when the download is complete
    pub loaded: Receiver<()>,
    received: Arc<Mutex<Vec<u8>>>,
}

struct Chip {
    controller: u16,
    running: AtomicBool,
    loaded: Mutex<Sender<()>>,
    received: Arc<Mutex<Vec<u8>>>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

impl Rom {
    /// `controller`: the TCP port of its controller
    pub fn start(controller: u16) -> io::Result<Rom> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let (sender, loaded) = channel();
        let received: Arc<Mutex<Vec<u8>>> = Arc::default();
        let chip = Chip {
            controller,
            running: AtomicBool::new(false),
            loaded: Mutex::new(sender),
            received: received.clone(),
        };
        let chip = Arc::new(chip);
        std::thread::spawn(move || {
            for adapter in listener.incoming().map_while(Result::ok) {
                let chip = chip.clone();
                // It ends with an error once the adapter is unplugged
                std::thread::spawn(move || chip.serve(adapter));
            }
        });
        Ok(Rom { port, loaded, received })
    }

    /// Whether the chip got the patch once, whole. Its last bytes are the
    /// version in place of the patch's own.
    pub fn got_the_file(&self) -> bool {
        *lock(&self.received) == [&patch()[..PATCH - VERSION.len()], &VERSION].concat()
    }
}

impl Chip {
    /// Serves the adapter from when it is plugged in until it is unplugged
    fn serve(&self, mut adapter: TcpStream) -> io::Result<()> {
        adapter.set_nodelay(true)?;
        let mut controller = None;
        if self.running.load(Ordering::Relaxed) {
            let to = TcpStream::connect(("127.0.0.1", self.controller))?;
            to.set_nodelay(true)?;
            let (mut from, mut back) = (to.try_clone()?, adapter.try_clone()?);
            std::thread::spawn(move || io::copy(&mut from, &mut back));
            controller = Some(to);
        }
        let result = self.answer_all(&mut adapter, controller.as_mut());
        if let Some(controller) = controller {
            let _ = controller.shutdown(Shutdown::Both);
        }
        result
    }

    fn answer_all(&self, adapter: &mut TcpStream, mut controller: Option<&mut TcpStream>) -> io::Result<()> {
        loop {
            let mut packet = vec![0; 4];
            adapter.read_exact(&mut packet)?;
            let length = if packet[0] == COMMAND {
                usize::from(packet[3])
            } else {
                // ACL data: two bytes of length, of which one is here
                packet.push(0);
                adapter.read_exact(&mut packet[4..])?;
                usize::from(u16::from_le_bytes([packet[3], packet[4]]))
            };
            let start = packet.len();
            packet.resize(start + length, 0);
            adapter.read_exact(&mut packet[start..])?;

            let opcode = u16::from_le_bytes([packet[1], packet[2]]);
            let answer = match (packet[0], opcode) {
                (COMMAND, READ_LOCAL_VERSION) => {
                    let running = controller.is_some();
                    let [a, b, c, d] = if running { [0xC6, 0xDF, 0x22, 0xD9] } else { [0x0B, 0, 0x61, 0x87] };
                    vec![0x0A, a, b, 0x0A, 0x5D, 0, c, d]
                }
                _ if let Some(controller) = &mut controller => {
                    controller.write_all(&packet)?;
                    continue;
                }
                (COMMAND, READ_ROM_VERSION) => vec![1],
                (COMMAND, READ_REGISTER) => vec![0, 0],
                (COMMAND, DOWNLOAD) if length > 0 => {
                    lock(&self.received).extend(&packet[start + 1..]);
                    vec![packet[start]]
                }
                // Its ROM knows nothing else
                _ => continue,
            };
            let [low, high] = opcode.to_le_bytes();
            let head = [EVENT, 0x0E, 4 + answer.len() as u8, 1, low, high, 0];
            adapter.write_all(&[&head[..], &answer].concat())?;
            if opcode == DOWNLOAD && answer[0] & LAST != 0 {
                self.running.store(true, Ordering::Relaxed);
                let _ = lock(&self.loaded).send(());
            }
        }
    }
}
