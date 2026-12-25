//! The way of the voice link's packets through the transport. A synchronous
//! one takes them like all others. A USB transport ("H2") has isochronous
//! pipes for them, which run only while a voice link is up, and paces them
//! itself: it says when it takes the next one, and nothing else waits for
//! them.

use bt_engine::hfp::ScoPath;
use bt_hci::HciBackend;
use bt_hci::consts::{HCI_EVENT_PACKET, HCI_EVENT_SCO_CAN_SEND_NOW, HCI_SCO_DATA_PACKET};

#[derive(Default)]
pub struct Sco {
    path: ScoPath,
    /// The voice setting the pipes run for
    pipes: Option<u16>,
    /// Packets the transport has not said to be out. It says so at once, as
    /// it copies them, also while a command is still on its way.
    unsaid: u32,
}

impl Sco {
    /// The transport is open
    pub fn new(backend: &dyn HciBackend) -> Sco {
        let path = match (backend.carries_sco(), backend.is_h2()) {
            (false, _) => ScoPath::None,
            (true, true) => ScoPath::Isochronous,
            (true, false) if backend.is_async() => ScoPath::None,
            (true, false) => ScoPath::Buffers,
        };
        Sco { path, ..Sco::default() }
    }

    pub fn path(&self) -> ScoPath {
        self.path
    }

    /// A voice link is up. False: no data can go over it.
    pub fn open(&mut self, backend: &mut dyn HciBackend, voice_setting: u16) -> bool {
        if self.path != ScoPath::Isochronous {
            return true;
        }
        backend.set_sco_config(voice_setting, 1);
        self.pipes = Some(voice_setting);
        backend.sco_ready()
    }

    /// There is none any more
    pub fn close(&mut self, backend: &mut dyn HciBackend) {
        if let Some(voice_setting) = self.pipes.take() {
            backend.set_sco_config(voice_setting, 0);
        }
    }

    /// The pipes stopped by themselves
    pub fn is_broken(&self, backend: &dyn HciBackend) -> bool {
        self.pipes.is_some() && !backend.sco_ready()
    }

    /// Whether the next packet may go now
    pub fn has_room(&self, backend: &mut dyn HciBackend) -> bool {
        match self.path {
            ScoPath::Buffers => true,
            ScoPath::Isochronous => self.pipes.is_some() && backend.can_send(HCI_SCO_DATA_PACKET),
            ScoPath::None => false,
        }
    }

    /// The transport took a packet
    pub fn on_taken(&mut self) {
        if self.path == ScoPath::Isochronous {
            self.unsaid += 1;
        }
    }

    /// The transport says that a packet is out. True: one of these.
    pub fn on_sent(&mut self) -> bool {
        let ours = self.unsaid > 0;
        self.unsaid = self.unsaid.saturating_sub(1);
        ours
    }

    /// The transport's word that it takes the next packet, in the form of an
    /// event no controller sends. That it came is all there is to it.
    pub fn is_room_event(&self, packet_type: u8, packet: &[u8]) -> bool {
        self.path == ScoPath::Isochronous
            && packet_type == HCI_EVENT_PACKET
            && packet.first() == Some(&HCI_EVENT_SCO_CAN_SEND_NOW)
    }
}
