//! A controller the system's own driver runs (Linux: `hci0`), over an HCI
//! socket that is its only user. The driver brings the chip up and loads its
//! firmware; from then on the stack talks HCI to the controller by itself.
//!
//! - `linux`: the socket. Opening one takes a privilege, so a small helper
//!   program does it and hands the socket over (hci-open-proto).
//! - `absent`: other systems, where nothing opens.
//!
//! Like H4 over TCP it is synchronous for the stack: a packet is with the
//! system when `send` returns. One write is one packet, and so is one read.
//! The system drops events nobody reads, so the reader thread only hands
//! them over.
//!
//! No voice: the system takes SCO packets here, but they reach no USB
//! adapter.

use std::io::{self, ErrorKind};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bt_hci::consts::{HCI_COMMAND_DATA_PACKET, HCI_EVENT_PACKET};
use bt_hci::{HciBackend, Upstream};
pub use hci_open_proto::Refusal;

use crate::reassembly::packet_length;

#[cfg(not(target_os = "linux"))]
mod absent;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub use absent::{SystemOpener, helper};
#[cfg(target_os = "linux")]
pub(crate) use linux::open_virtual_node;
#[cfg(target_os = "linux")]
pub use linux::{SystemOpener, helper};

/// The most data the socket takes in one ACL packet (measured: one byte more
/// is refused)
const MAX_ACL_PAYLOAD: u16 = 1023;
/// Longer than any packet: what does not fit into one read is lost
const READ_BUFFER: usize = 8192;
/// How long a write waits for room
pub const SEND_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a close waits for the controller's answer to HCI Reset
const RESET_TIMEOUT: Duration = Duration::from_millis(500);
/// HCI Reset, as an H4 packet
const RESET: [u8; 4] = [HCI_COMMAND_DATA_PACKET, 0x03, 0x0C, 0x00];

/// Why a controller did not open
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFailure {
    /// The helper program is not installed
    HelperMissing,
    /// It did not start, or gave no answer in time
    HelperFailed,
    Refused(Refusal),
    /// No such sockets on this system
    NotSupported,
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenFailure::HelperMissing => write!(f, "{} is not installed", hci_open_proto::PROGRAM),
            OpenFailure::HelperFailed => write!(f, "{} gave no answer", hci_open_proto::PROGRAM),
            OpenFailure::Refused(why) => write!(f, "{} refused: {why}", hci_open_proto::PROGRAM),
            OpenFailure::NotSupported => f.write_str("the system's controllers are not supported on this system"),
        }
    }
}

/// The helper program, as far as it can be told without starting it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Helper {
    /// Not installed (or not needed on this system)
    Missing,
    /// It is there, but was not given its privilege, or the user may not
    /// start it
    NotAllowed,
    Ready,
}

/// Whether `name` is a controller's name, "hci0"
pub fn is_controller_name(name: &str) -> bool {
    hci_open_proto::controller_index(name).is_some()
}

static LAST_FAILURE: Mutex<Option<OpenFailure>> = Mutex::new(None);

/// Why the last open failed; None after one that worked (or before any)
pub fn last_open_failure() -> Option<OpenFailure> {
    *LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner())
}

/// An open socket of one controller
pub trait HciSocket: Send + Sync + 'static {
    /// One whole packet, its type first. Waits up to [`SEND_TIMEOUT`] for
    /// room.
    fn write(&self, packet: &[u8]) -> io::Result<usize>;
    /// The next packet, waited for. None: [`HciSocket::stop`] was called.
    fn read(&self, buffer: &mut [u8]) -> io::Result<Option<usize>>;
    /// Ends every read, now and later
    fn stop(&self);
}

pub trait Opener: Send {
    type Socket: HciSocket;
    fn open(&mut self, controller: &str) -> Result<Self::Socket, OpenFailure>;
}

/// What the reader has seen, for a close that waits for it
#[derive(Default)]
struct Seen {
    reset_done: bool,
    ended: bool,
}

type Progress = (Mutex<Seen>, Condvar);

struct Open<S> {
    socket: Arc<S>,
    reader: JoinHandle<()>,
    progress: Arc<Progress>,
    upstream: Upstream,
}

/// The backend, over the system's sockets or a test's
pub struct HciSocketTransport<O: Opener = SystemOpener> {
    controller: String,
    opener: O,
    open: Option<Open<O::Socket>>,
    /// Type byte + packet, reused for each write
    out: Vec<u8>,
}

impl HciSocketTransport {
    /// `controller`: its name in the system, "hci0"
    pub fn new(controller: impl Into<String>) -> HciSocketTransport {
        HciSocketTransport::with_opener(controller, SystemOpener)
    }
}

impl<O: Opener> HciSocketTransport<O> {
    pub fn with_opener(controller: impl Into<String>, opener: O) -> HciSocketTransport<O> {
        HciSocketTransport { controller: controller.into(), opener, open: None, out: Vec::with_capacity(2048) }
    }
}

fn lock(progress: &Progress) -> std::sync::MutexGuard<'_, Seen> {
    progress.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// The adapter was unplugged, or the system took it away
fn is_gone(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::NotConnected | ErrorKind::ConnectionReset)
}

/// Writes one packet; Err says why it did not go out whole
fn write_packet(socket: &impl HciSocket, packet: &[u8]) -> io::Result<()> {
    loop {
        match socket.write(packet) {
            Ok(n) if n == packet.len() => return Ok(()),
            // The rest would be taken for a packet of its own
            Ok(n) => return Err(io::Error::new(ErrorKind::WriteZero, format!("only {n} of {} bytes", packet.len()))),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

impl<S: HciSocket> Open<S> {
    /// The system sends the controller nothing when the socket closes: the
    /// links and scans of this run end with HCI Reset
    fn reset(&self) {
        {
            let mut seen = lock(&self.progress);
            if seen.ended {
                return;
            }
            seen.reset_done = false;
        }
        if let Err(e) = write_packet(&*self.socket, &RESET) {
            tracing::debug!("HCI socket: no HCI Reset on close: {e}");
            return;
        }
        let until = Instant::now() + RESET_TIMEOUT;
        let mut seen = lock(&self.progress);
        while !seen.reset_done && !seen.ended {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                tracing::debug!("HCI socket: no answer to HCI Reset on close");
                return;
            }
            seen = self.progress.1.wait_timeout(seen, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl<O: Opener> HciBackend for HciSocketTransport<O> {
    fn is_async(&self) -> bool {
        false
    }

    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.close();
        let opened = self.opener.open(&self.controller);
        *LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = opened.as_ref().err().copied();
        let socket = Arc::new(opened.map_err(|e| format!("{}: {e}", self.controller))?);
        let progress = Arc::new(Progress::default());
        let reader = {
            let (socket, progress, upstream) = (socket.clone(), progress.clone(), upstream.clone());
            std::thread::Builder::new()
                .name("hci-socket-rx".into())
                .spawn(move || {
                    let _priority = crate::thread_priority("HCI socket reader");
                    read_loop(&*socket, &upstream, &progress);
                    lock(&progress).ended = true;
                    progress.1.notify_all();
                })
                .map_err(|e| e.to_string())?
        };
        tracing::info!(target: "hci", "{} opened through the system's driver", self.controller);
        self.open = Some(Open { socket, reader, progress, upstream });
        Ok(())
    }

    fn close(&mut self) {
        let Some(open) = self.open.take() else { return };
        open.reset();
        open.socket.stop();
        let _ = open.reader.join();
        // The last of its owners: the controller goes back to the system
        drop(open.socket);
        tracing::debug!("HCI socket: {} closed", self.controller);
    }

    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        let Some(open) = &self.open else {
            tracing::debug!("HCI socket: packet type {packet_type} not sent, not open");
            return false;
        };
        self.out.clear();
        self.out.push(packet_type);
        self.out.extend_from_slice(packet);
        let Err(e) = write_packet(&*open.socket, &self.out) else { return true };
        if is_gone(&e) {
            open.upstream.fail("the Bluetooth adapter is gone");
        } else {
            tracing::error!(target: "hci", "HCI socket: packet type {packet_type}, {} bytes: {e}", packet.len());
        }
        false
    }

    /// Module docs
    fn carries_sco(&self) -> bool {
        false
    }

    fn max_acl_payload(&self) -> Option<u16> {
        Some(MAX_ACL_PAYLOAD)
    }
}

impl<O: Opener> Drop for HciSocketTransport<O> {
    fn drop(&mut self) {
        self.close();
    }
}

/// A packet as read: its type and the rest. None: not a whole packet of a
/// type a controller sends
fn parse(data: &[u8]) -> Option<(u8, &[u8])> {
    let (&packet_type, packet) = data.split_first()?;
    if packet_type == HCI_COMMAND_DATA_PACKET || packet_length(packet_type, packet) != Some(packet.len()) {
        return None;
    }
    Some((packet_type, packet))
}

/// Command Complete of HCI Reset
fn answers_reset(packet_type: u8, packet: &[u8]) -> bool {
    packet_type == HCI_EVENT_PACKET && packet.first() == Some(&0x0E) && packet.get(3..5) == Some(&RESET[1..3])
}

fn read_loop(socket: &impl HciSocket, upstream: &Upstream, progress: &Progress) {
    let mut buffer = [0u8; READ_BUFFER];
    let mut malformed = 0u32;
    loop {
        let n = match socket.read(&mut buffer) {
            Ok(None) => return,
            Ok(Some(0)) => return upstream.fail("the system closed the Bluetooth adapter"),
            Ok(Some(n)) => n,
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => continue,
            Err(e) if is_gone(&e) => return upstream.fail("the Bluetooth adapter is gone"),
            Err(e) => return upstream.fail(&format!("read error: {e}")),
        };
        let Some((packet_type, packet)) = buffer.get(..n).and_then(parse) else {
            malformed += 1;
            if malformed.is_power_of_two() {
                tracing::warn!("HCI socket: {malformed} packet(s) not understood ({n} bytes the last)");
            }
            continue;
        };
        if answers_reset(packet_type, packet) {
            lock(progress).reset_done = true;
            progress.1.notify_all();
        }
        upstream.deliver(packet_type, packet);
    }
}

#[cfg(test)]
mod tests;
