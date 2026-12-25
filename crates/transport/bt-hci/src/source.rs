//! What a stack asks for its transport with. The code that starts the stack
//! picks the transport and hands it over as a [`TransportSource`]; the stack
//! makes the backend on its own thread, when it is ready to open it, and
//! says what only it knows ([`UsbNeeds`]). Asked at the start only: the
//! packets go through the [`HciBackend`] it gave.

use crate::HciBackend;

/// The kind of controller a stack is about to run
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// A USB adapter of the stack's own: its chip may need a loader
    Usb,
    /// A virtual controller over TCP: nothing to set up
    Tcp,
    /// A real controller the system's own driver runs: that driver loaded its
    /// firmware, so there is no chip to set up
    SystemDriver,
    /// A USB adapter shared through a virtual controller. The adapter may
    /// need its firmware first ([`TransportSource::shared_adapter`])
    SharedRadio,
}

/// What the stack tells a USB transport
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbNeeds {
    /// Voice (SCO) is carried too
    pub sco: bool,
    /// VID:PID of adapters that do not name themselves as Bluetooth ones
    pub known: Vec<(u16, u16)>,
    /// VID:PID of the MediaTek modules under their maker's VID
    pub mediatek: Vec<(u16, u16)>,
}

/// The transport a stack is started with. `Debug` names it for the log.
pub trait TransportSource: std::fmt::Debug + Send {
    fn kind(&self) -> TransportKind;

    /// The backend the stack runs on. Nothing is opened yet:
    /// [`HciBackend::open`] does that.
    fn backend(&self, needs: UsbNeeds) -> Box<dyn HciBackend>;

    /// Whether SCO data, the headset microphone's, can go this way. Known
    /// before anything is opened; the adapter itself may still have no way
    /// for it ([`HciBackend::carries_sco`]).
    fn carries_sco(&self) -> bool {
        matches!(self.kind(), TransportKind::Usb | TransportKind::Tcp)
    }

    /// VID:PID of the adapter behind a shared radio; None: not one, or it
    /// is not named by its USB ID
    fn shared_adapter(&self) -> Option<(u16, u16)> {
        None
    }

    /// That adapter by itself, for its firmware loader, before
    /// [`backend`](Self::backend)'s opens it
    fn shared_adapter_backend(&self, _needs: UsbNeeds) -> Option<Box<dyn HciBackend>> {
        None
    }
}
