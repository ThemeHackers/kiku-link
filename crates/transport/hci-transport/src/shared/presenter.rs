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
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

use super::StatusCell;
#[cfg(debug_assertions)]
use super::usbip;
use super::usbip::ToRadio;

#[cfg(target_os = "linux")]
mod linux;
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

/// The emulator's: any program on this computer may import the controller
/// from this loopback port, and the system itself never gets it
#[cfg(debug_assertions)]
pub(super) struct Emulator {
    pub port: u16,
}

#[cfg(debug_assertions)]
impl Presenter for Emulator {
    fn prepare(&self) -> Result<Start, String> {
        let (listener, _) = usbip::listen(self.port)?;
        Ok(Box::new(move |s| {
            vec![std::thread::spawn(move || {
                // As the attach waits for the address: Windows reads it at once
                while !s.addressed.load(Ordering::Acquire) && !s.stop.load(Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                // The stand-in for Windows is an ordinary program, and no HCI
                // traffic of the system's is there to protect
                usbip::serve(listener, s.radio, s.stop, |_| true);
            })]
        }))
    }
}
