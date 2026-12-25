//! The stack's life and its adapter: the role [`Adapter`], and why a start
//! failed. How a stack is started is each stack's own.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use media_queue::stats::LinkStats;

use crate::events::HostEvent;

/// How starting the stack failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitFailure {
    /// The controller sent no HCI event at all after power on (e.g. it hangs
    /// on HCI Reset)
    NoAnswer,
    /// The transport could not be opened, or a firmware loader gave up
    Failed,
    /// The controller answered but did not finish init in time
    Timeout,
    /// Another stack runs in this process
    Busy,
    /// A firmware loader left the controller in a state only a power cycle
    /// ends: the adapter must be unplugged and plugged back in
    NeedsReplug,
    /// A firmware loader did not find its files, or found only unusable
    /// ones ([`FirmwareFailure`]), e.g. an Intel controller in its
    /// bootloader after a cold boot
    FirmwareMissing,
    /// A firmware download started and stopped part way
    /// ([`FirmwareFailure::Download`] tells the step)
    FirmwareFailed,
    /// This stack cannot use the adapter yet: it needs a firmware loader or
    /// a transport the stack does not have
    NotSupported,
}

/// Why a firmware loader stopped the adapter's start
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareFailure {
    /// These files were not found. `folder`: they go in the firmware folder
    /// (Intel's, from linux-firmware); else the vendor's Windows driver has
    /// them, and `driver_installed` tells whether a vendor's Bluetooth
    /// package for the adapter's USB ID is installed
    /// (None: not known)
    Missing { vendor: String, files: Vec<String>, folder: bool, driver_installed: Option<bool> },
    /// The only file found in the firmware folder is not usable firmware
    Invalid { vendor: String, file: String },
    /// The download began and stopped at this step ("download")
    Download { vendor: String, step: String },
}

/// Ends the blocking waits of a stack from another thread (a user stop)
#[derive(Clone)]
pub struct Canceller(Arc<dyn Fn() + Send + Sync>);

impl Canceller {
    /// `cancel`: what the stack does to end them
    pub fn new(cancel: impl Fn() + Send + Sync + 'static) -> Canceller {
        Canceller(Arc::new(cancel))
    }

    pub fn cancel(&self) {
        (self.0)();
    }
}

/// The running stack and its adapter: what the controller is, whether it
/// still works, the stack's events and statistics, and its end
pub trait Adapter: Send + Sync {
    /// The link statistics the stack keeps up to date
    fn stats(&self) -> &Arc<LinkStats>;

    /// Events that happen without a call (once; None afterwards)
    fn take_events(&self) -> Option<mpsc::Receiver<HostEvent>>;

    /// Ends blocking waits from another thread (a user stop)
    fn canceller(&self) -> Canceller;

    /// Ends blocking waits (a user stop). Stays in effect for reconnect
    /// attempts until the next user-initiated connect or scan.
    fn cancel_pending_waits(&self);

    /// The stack cannot be used any more: the transport lost the adapter, or
    /// a connect wait timed out on a controller that stopped answering. Shut
    /// down and start a new one.
    fn stalled(&self) -> bool;

    /// Whether the controller still answers an HCI command within `timeout`;
    /// false when the adapter is gone or the stack can no longer send
    /// commands (e.g. after the PC slept with the adapter open)
    fn controller_responds(&self, timeout: Duration) -> bool;

    /// The Realtek controller runs its ROM code: the firmware was not loaded
    fn realtek_rom_firmware(&self) -> bool;

    /// The HCI version the controller reports (the Bluetooth core version:
    /// 12 = 5.3), once it is the running firmware's: after init, and on a
    /// Realtek adapter after the download was read back (issue #427)
    fn hci_version(&self) -> Option<u8>;

    /// The controller's Bluetooth SIG company ID (its chip's maker), once it
    /// has answered Read Local Version
    fn controller_company(&self) -> Option<u16>;

    /// The controller has LE Audio's isochronous channels (its supported
    /// commands at HCI init; also known with LE Audio off). Streaming still
    /// needs ISO buffers ([`crate::LeUnicast::le_iso_buffers`]).
    fn le_audio_capable(&self) -> bool;

    /// Powers HCI off (releasing the adapter, also while it is still
    /// initializing) and stops the stack's thread. Afterwards every call
    /// fails; a new start needs a new stack.
    fn shutdown(&self);

    /// Shutdown for an adapter that went away as expected (the PC is going
    /// to sleep): no HCI power off, which cannot reach it any more, and a
    /// thread still closing the device is left to end on its own (after
    /// resume) without an error
    fn shutdown_lost(&self);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// A host with no stack behind it: a controller that answers until the
    /// shutdown
    struct Fake {
        stats: Arc<LinkStats>,
        events: Mutex<Option<mpsc::Receiver<HostEvent>>>,
        cancelled: Arc<AtomicBool>,
        down: AtomicBool,
    }

    impl Adapter for Fake {
        fn stats(&self) -> &Arc<LinkStats> {
            &self.stats
        }

        fn take_events(&self) -> Option<mpsc::Receiver<HostEvent>> {
            self.events.lock().unwrap().take()
        }

        fn canceller(&self) -> Canceller {
            let cancelled = self.cancelled.clone();
            Canceller::new(move || cancelled.store(true, Ordering::Release))
        }

        fn cancel_pending_waits(&self) {
            self.canceller().cancel();
        }

        fn stalled(&self) -> bool {
            self.down.load(Ordering::Acquire)
        }

        fn controller_responds(&self, _: Duration) -> bool {
            !self.stalled()
        }

        fn realtek_rom_firmware(&self) -> bool {
            false
        }

        fn hci_version(&self) -> Option<u8> {
            Some(12)
        }

        fn controller_company(&self) -> Option<u16> {
            None
        }

        fn le_audio_capable(&self) -> bool {
            false
        }

        fn shutdown(&self) {
            self.down.store(true, Ordering::Release);
        }

        fn shutdown_lost(&self) {
            self.shutdown();
        }
    }

    #[test]
    fn events_and_a_cancel_need_no_stack() {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let fake = Fake {
            stats: Arc::default(),
            events: Mutex::new(Some(rx)),
            cancelled: cancelled.clone(),
            down: AtomicBool::new(false),
        };
        let host: &dyn Adapter = &fake;
        let events = host.take_events().unwrap();
        assert!(host.take_events().is_none());
        tx.send(HostEvent::Battery(80)).unwrap();
        assert_eq!(events.recv(), Ok(HostEvent::Battery(80)));
        let canceller = host.canceller();
        std::thread::spawn(move || canceller.cancel()).join().unwrap();
        assert!(cancelled.load(Ordering::Acquire));
        host.shutdown();
        assert!(host.stalled() && !host.controller_responds(Duration::ZERO));
    }
}
