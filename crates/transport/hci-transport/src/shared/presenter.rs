//! How the operating system gets the virtual controller.
//!
//! The rest of the shared radio is the same on every OS. A [`Presenter`] is
//! the part that is not: Windows takes the controller over USB/IP
//! ([`windows`]), Linux through the kernel's virtual HCI device ([`linux`]).
//! No other system has one yet, so there [`Nobody`] keeps the shared radio
//! from opening. The emulator's ([`Emulator`], debug builds)
//! works everywhere.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
#[cfg(debug_assertions)]
use std::time::Duration;

use super::StatusCell;
#[cfg(debug_assertions)]
use super::usbip;
use super::usbip::ToRadio;
#[cfg(debug_assertions)]
use crate::source::StandIn;

#[cfg(any(windows, debug_assertions))]
mod keep;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(debug_assertions)]
mod packets;
#[cfg(windows)]
pub(super) mod windows;

/// What a presenter works with while the shared radio is open
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub(super) struct Session {
    /// To the virtual controller's thread
    pub radio: Sender<ToRadio>,
    /// The adapter's address is known: the system may have the controller,
    /// and reads the address at once
    pub addressed: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub status: Arc<StatusCell>,
}

/// Starts the presenter's threads, which end once the session's `stop` is set
pub(super) type Start = Box<dyn FnOnce(Session) -> Vec<JoinHandle<()>>>;

pub(super) trait Presenter: Send {
    /// Why this system cannot get a virtual controller at all: the shared
    /// radio then does not open
    fn unsupported(&self) -> Option<&'static str> {
        None
    }

    /// Everything that can fail at once. An error leaves this host's audio
    /// running without sharing.
    fn prepare(&self) -> Result<Start, String>;
}

/// The real shared radio's presenter on this system
pub(super) fn system() -> Box<dyn Presenter> {
    #[cfg(windows)]
    return Box::new(windows::UsbIpWin2);
    #[cfg(target_os = "linux")]
    return Box::new(linux::VirtualHci);
    #[cfg(not(any(windows, target_os = "linux")))]
    return Box::new(Nobody);
}

/// A system that BlueCaster cannot give a virtual controller to yet
#[cfg(not(any(windows, target_os = "linux")))]
struct Nobody;

#[cfg(not(any(windows, target_os = "linux")))]
const NOT_SUPPORTED: &str = "the shared radio is not supported on this system (Windows and Linux only)";

#[cfg(not(any(windows, target_os = "linux")))]
impl Presenter for Nobody {
    fn unsupported(&self) -> Option<&'static str> {
        Some(NOT_SUPPORTED)
    }

    fn prepare(&self) -> Result<Start, String> {
        Err(NOT_SUPPORTED.into())
    }
}

/// The emulator's: any program on this computer may take the controller from
/// this loopback port, and the system itself never gets it
#[cfg(debug_assertions)]
pub(super) struct Emulator {
    stand_in: StandIn,
    /// The port that is open: any free one if the stand-in's is 0
    pub port: Arc<AtomicU16>,
}

#[cfg(debug_assertions)]
impl Emulator {
    pub fn new(stand_in: StandIn) -> Self {
        Self { stand_in, port: Arc::default() }
    }
}

#[cfg(debug_assertions)]
impl Presenter for Emulator {
    fn prepare(&self) -> Result<Start, String> {
        let (StandIn::UsbIp(port) | StandIn::Packets(port)) = self.stand_in;
        let (listener, port) = usbip::listen(port)?;
        self.port.store(port, Ordering::Release);
        // bluecaster-emu-test asks for any port and reads this line
        tracing::info!(target: "shared_radio", "the stand-in's port: {port}");
        let whole = matches!(self.stand_in, StandIn::Packets(_));
        Ok(Box::new(move |s| {
            vec![std::thread::spawn(move || {
                // As the attach waits for the address: Windows reads it at once
                while !s.addressed.load(Ordering::Acquire) && !s.stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if whole {
                    return packets::serve(&listener, &s.radio, &s.stop);
                }
                offer(listener, s);
            })]
        }))
    }
}

/// How long the stand-in may take to come, as usbip.exe to attach
#[cfg(debug_assertions)]
const STAND_IN_TIMEOUT: Duration = Duration::from_secs(15);

/// The controller for the stand-in for Windows, over USB/IP. As Windows, it
/// gets the controller only when it is offered ([`keep::keep_attached`]), and
/// once each time. It is an ordinary program, and no HCI traffic of the
/// system's is there to protect.
#[cfg(debug_assertions)]
fn offer(listener: std::net::TcpListener, session: Session) {
    let Session { radio, stop, .. } = session;
    let (attached, offered) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
    let (imported, open) = (attached.clone(), offered.clone());
    std::thread::scope(|threads| {
        threads.spawn(|| {
            let mut first = true;
            let attach = || {
                offered.store(true, Ordering::Release);
                // A test, or a person, may take longer to start the first one
                let until = std::time::Instant::now() + STAND_IN_TIMEOUT;
                while !attached.load(Ordering::Acquire) {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if !first && std::time::Instant::now() >= until {
                        return Err("the stand-in did not attach the controller".into());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                first = false;
                Ok(())
            };
            // The first one waits for as long as it takes
            let _ = keep::keep_attached(attach, &attached, &stop, keep::PAUSES);
        });
        usbip::serve(listener, radio, stop.clone(), imported, move |_| open.swap(false, Ordering::AcqRel));
    });
}
