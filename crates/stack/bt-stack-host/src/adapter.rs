//! The roles `Adapter` and `HostInfo`: the running stack and its controller

use std::sync::{Arc, mpsc};
use std::time::Duration;

use bt_api::{Adapter, Canceller, HostEvent, HostInfo, addr_str};
use media_queue::LinkStats;

use crate::StackHost;
use crate::state::lock;

impl Adapter for StackHost {
    fn stats(&self) -> &Arc<LinkStats> {
        &self.stats
    }

    fn take_events(&self) -> Option<mpsc::Receiver<HostEvent>> {
        lock(&self.events).take()
    }

    fn canceller(&self) -> Canceller {
        let canceller = self.canceller.clone();
        Canceller::new(move || canceller.cancel())
    }

    fn cancel_pending_waits(&self) {
        self.canceller.cancel();
    }

    fn stalled(&self) -> bool {
        self.shared.update(|s| s.stalled)
    }

    fn controller_responds(&self, timeout: Duration) -> bool {
        if self.stalled() {
            return false;
        }
        let answered = self.stack.probe(timeout);
        if !answered {
            tracing::warn!("the controller did not answer an HCI command within {} ms", timeout.as_millis());
        }
        answered
    }

    /// Never: StackHost does not start on a controller that still runs its
    /// ROM code
    fn realtek_rom_firmware(&self) -> bool {
        false
    }

    fn hci_version(&self) -> Option<u8> {
        Some(self.stack.controller().hci_version)
    }

    fn controller_company(&self) -> Option<u16> {
        Some(self.stack.controller().manufacturer)
    }

    fn le_audio_capable(&self) -> bool {
        self.stack.controller().commands.isochronous_channels()
    }

    fn shutdown(&self) {
        self.stop(false);
    }

    fn shutdown_lost(&self) {
        self.stop(true);
    }
}

impl HostInfo for StackHost {
    fn local_address(&self) -> Option<String> {
        self.stack.controller().addr.map(|a| addr_str(&a.0))
    }
}
