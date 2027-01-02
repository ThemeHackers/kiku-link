//! Linux gets the virtual controller through the kernel's virtual HCI device,
//! `/dev/vhci` (module hci_vhci). The kernel makes a controller ("hci1") for
//! the open file, and the system's Bluetooth service takes it as it takes any
//! other. One read is one H4 packet for the controller, and one write is one
//! packet from it.
//!
//! What this file relies on was measured on Linux 6.17 (and is what the test
//! tools/emu/share_linux_test.sh runs on):
//! - The first packet written makes the controller: the vendor packet type
//!   0xFF and the controller's type, 0. The kernel answers with both and the
//!   controller's index. It then sets the controller up at once.
//! - A file nothing is written to becomes a controller by itself after about
//!   a second. So the node is opened only when the adapter's address is
//!   known, which the kernel reads first.
//! - The controller is gone once the last descriptor of the file closes. The
//!   system does that too when this process dies.
//!
//! Only root may open the node. This process tries by itself and then asks
//! `bluecaster-hci-open` ([`crate::hci_socket`]).

use std::fs::OpenOptions;
use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

use super::super::usbip::{PacketLink, ToRadio, Urb};
use super::super::{SharedRadioState, StatusCell};
use super::{Presenter, Session, Start};
use crate::hci_socket::{OpenFailure, Refusal, open_virtual_node};

const NODE: &str = "/dev/vhci";
/// Vendor packet: "make a controller", and the kernel's answer
const VENDOR: u8 = 0xFF;
/// The controller's type: BR/EDR and LE
const DUAL_MODE: u8 = 0;
/// The kernel answers while it takes the packet
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);
/// A wait for the kernel's next packet, before `stop` is looked at
const WAIT: Duration = Duration::from_millis(200);
/// The kernel sets a new controller up by itself. Only the system's Bluetooth
/// service names it, soon after.
const SERVICE_TIMEOUT: Duration = Duration::from_secs(15);
/// Longer than any packet
const READ_BUFFER: usize = 8192;
/// HCI Write Local Name
const OP_WRITE_LOCAL_NAME: [u8; 2] = [0x13, 0x0C];

// These may run long: only the user can do what they ask for
const NO_NODE: &str = "Virtual Bluetooth controllers are not available on this system (/dev/vhci is missing). Run \
                       \"sudo modprobe hci_vhci\". If the module is not found, install your distribution's extra \
                       kernel modules (Ubuntu: linux-modules-extra).";
const NO_HELPER: &str = "Sharing needs BlueCaster's helper program. In the BlueCaster folder, run \"sudo sh \
                         packaging/linux/install-helper.sh --share\".";
const NOT_ALLOWED: &str = "BlueCaster is not allowed to share the adapter yet. In the BlueCaster folder, run \"sudo sh \
                           packaging/linux/install-helper.sh --share\".";
const NO_SERVICE: &str = "Linux is not using the shared adapter. Check that the Bluetooth service is running \
                          (\"systemctl status bluetooth\") and that Bluetooth is turned on.";

type OpenNode = Box<dyn FnOnce() -> Result<OwnedFd, String> + Send>;

/// Linux, through the kernel's virtual HCI device
pub(in crate::shared) struct VirtualHci;

impl Presenter for VirtualHci {
    fn prepare(&self) -> Result<Start, String> {
        if !Path::new(NODE).exists() {
            return Err(NO_NODE.into());
        }
        Ok(start(Box::new(open_node), SERVICE_TIMEOUT))
    }
}

/// The node, opened by this process where it may, else by the helper
fn open_node() -> Result<OwnedFd, String> {
    match OpenOptions::new().read(true).write(true).open(NODE) {
        Ok(node) => Ok(node.into()),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => open_virtual_node().map_err(|e| refused(e).into_owned()),
        // The node is there without its module
        Err(e) if matches!(Errno::from_io_error(&e), Some(Errno::NODEV | Errno::NXIO | Errno::NOENT)) => {
            Err(NO_NODE.into())
        }
        Err(e) => Err(format!("{NODE}: {e}")),
    }
}

fn refused(e: OpenFailure) -> std::borrow::Cow<'static, str> {
    match e {
        OpenFailure::HelperMissing | OpenFailure::HelperFailed => NO_HELPER.into(),
        // A helper from before sharing does not know the word
        OpenFailure::Refused(Refusal::Protocol | Refusal::BadName) => NO_HELPER.into(),
        OpenFailure::Refused(Refusal::Permission) => NOT_ALLOWED.into(),
        OpenFailure::Refused(Refusal::Missing | Refusal::Unsupported) => NO_NODE.into(),
        e => format!("{NODE}: {e}").into(),
    }
}

fn start(open: OpenNode, service_timeout: Duration) -> Start {
    Box::new(move |session| {
        vec![thread::spawn(move || {
            let status = session.status.clone();
            if let Err(e) = present(session, open, service_timeout) {
                tracing::warn!(target: "shared_radio", "{e}");
                status.update(|s| {
                    s.state = SharedRadioState::Stopped;
                    s.error = Some(e);
                });
            }
        })]
    })
}

/// Makes the controller and passes on the kernel's packets until the radio
/// closes. The controller is gone when this returns and the radio let go of
/// its end.
fn present(session: Session, open: OpenNode, service_timeout: Duration) -> Result<(), String> {
    let Session { radio, addressed, stop, status } = session;
    let stopped = || stop.load(Ordering::Acquire);
    // The kernel reads the address at once
    while !addressed.load(Ordering::Acquire) {
        if stopped() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    let node = Arc::new(open()?);
    let index = make_controller(&node).map_err(|e| format!("{NODE}: no controller: {e}"))?;
    tracing::info!(target: "shared_radio", "Linux has the virtual controller as hci{index}");
    let closed = Arc::new(AtomicBool::new(false));
    // Before the kernel's first command, which is waiting already
    let _ = radio.send(ToRadio::Taken(Box::new(NodeLink { node: node.clone(), closed: closed.clone() })));
    let mut service = Service { until: Some(Instant::now() + service_timeout), told: false };
    let mut buffer = [0u8; READ_BUFFER];
    let ended = loop {
        if stopped() {
            return Ok(());
        }
        if closed.load(Ordering::Acquire) {
            break "the kernel refused a packet".to_owned();
        }
        match read_packet(&node, &mut buffer, WAIT) {
            Ok(None) => {}
            Ok(Some(n)) => {
                let packet = buffer.get(..n).unwrap_or_default();
                service.saw(packet, &status);
                if radio.send(ToRadio::Urb(Urb::whole(packet))).is_err() {
                    return Ok(());
                }
            }
            Err(e) => break e.to_string(),
        }
        service.check(&status);
    };
    let _ = radio.send(ToRadio::Detached);
    if stopped() { Ok(()) } else { Err(format!("{NODE}: the virtual controller ended: {ended}")) }
}

/// Whether the system's Bluetooth service took the controller. Without it
/// the kernel sets the controller up and leaves it off.
struct Service {
    /// Told by then that nobody did; None: it is known
    until: Option<Instant>,
    told: bool,
}

impl Service {
    fn saw(&mut self, packet: &[u8], status: &StatusCell) {
        if packet.first() == Some(&1) && packet.get(1..3) == Some(&OP_WRITE_LOCAL_NAME) {
            self.until = None;
            if std::mem::take(&mut self.told) {
                tracing::info!(target: "shared_radio", "Linux uses the virtual controller now");
                status.update(|s| s.error = None);
            }
        }
    }

    fn check(&mut self, status: &StatusCell) {
        if self.until.is_some_and(|t| Instant::now() >= t) {
            self.until = None;
            self.told = true;
            tracing::warn!(target: "shared_radio", "{NO_SERVICE}");
            status.update(|s| s.error = Some(NO_SERVICE.into()));
        }
    }
}

/// The node's next packet: its length. None: none came in `wait`
fn read_packet(node: &OwnedFd, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
    let mut fds = [PollFd::new(node, PollFlags::IN)];
    let wait = Timespec::try_from(wait).map_err(io::Error::other)?;
    match poll(&mut fds, Some(&wait)) {
        Ok(0) | Err(Errno::INTR) => return Ok(None),
        r => r?,
    };
    match rustix::io::read(node, buffer) {
        // Only the tests' node ends
        Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
        Ok(n) => Ok(Some(n)),
        Err(Errno::INTR | Errno::AGAIN) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// One packet, whole
fn write_packet(node: &impl AsFd, packet: &[u8]) -> io::Result<()> {
    loop {
        match rustix::io::write(node, packet) {
            Ok(n) if n == packet.len() => return Ok(()),
            Ok(_) => return Err(ErrorKind::WriteZero.into()),
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Has the kernel make the controller: its index
fn make_controller(node: &OwnedFd) -> io::Result<u16> {
    write_packet(node, &[VENDOR, DUAL_MODE])?;
    let mut answer = [0u8; 64];
    match read_packet(node, &mut answer, ANSWER_TIMEOUT)?.and_then(|n| answer.get(..n)) {
        Some(&[VENDOR, DUAL_MODE, lo, hi]) => Ok(u16::from_le_bytes([lo, hi])),
        Some(_) => Err(io::Error::new(ErrorKind::InvalidData, "answer not understood")),
        None => Err(ErrorKind::TimedOut.into()),
    }
}

/// The radio's end: the controller's packets for the kernel. Once it is
/// dropped, the other end closes the node too.
struct NodeLink {
    node: Arc<OwnedFd>,
    closed: Arc<AtomicBool>,
}

impl PacketLink for NodeLink {
    fn send(&mut self, h4: &[u8]) -> io::Result<()> {
        write_packet(&self.node, h4)
    }
}

impl Drop for NodeLink {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "linux_tests.rs"]
mod tests;
