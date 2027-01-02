//! The same controller and headphones behind hci-transport's USB transport,
//! on its in-memory adapter: what goes over the pipes is what an adapter
//! gets

use std::sync::{Arc, Mutex};

use bt_hci::{HciBackend, TransportKind, TransportSource, Upstream, UsbNeeds};
use hci_transport::usb::{UsbSelector, UsbTransport};
use hci_transport::usb_link::fake::{FakeLink, FakeSpec, FakeState, ToAdapter};

use super::fake::{Behaviour, Fake};

const EVENT_IN: u8 = 0x81;
const ACL_IN: u8 = 0x82;
pub const SCO_IN: u8 = 0x83;
/// Of a MediaTek adapter's interface 2
const ISO_OUT: u8 = 0x0A;

/// Where what the controller sends goes
pub enum ToPc {
    Direct(Upstream),
    Usb(Arc<FakeState>),
}

impl ToPc {
    pub fn deliver(&self, packet_type: u8, packet: &[u8]) {
        match self {
            ToPc::Direct(up) => up.deliver(packet_type, packet),
            ToPc::Usb(state) if packet_type == 4 => state.push_in(EVENT_IN, packet),
            ToPc::Usb(state) => state.push_in(ACL_IN, packet),
        }
    }

    pub fn packet_sent(&self) {
        if let ToPc::Direct(up) = self {
            up.packet_sent();
        }
    }

    pub fn fail(&self, why: &str) {
        if let ToPc::Direct(up) = self {
            up.fail(why);
        }
    }
}

#[derive(Clone)]
pub struct UsbFake {
    pub fake: Fake,
    pub state: Arc<FakeState>,
    /// The link has isochronous transfers
    pub isochronous: bool,
    /// An MT7925, with its third interface
    pub mediatek: bool,
    /// What the stack asked for
    pub needs: Arc<Mutex<Option<UsbNeeds>>>,
}

impl std::fmt::Debug for UsbFake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UsbFake")
    }
}

impl UsbFake {
    pub fn new(how: Behaviour) -> UsbFake {
        UsbFake {
            fake: Fake::new(how),
            state: Arc::default(),
            isochronous: true,
            mediatek: false,
            needs: Arc::default(),
        }
    }

    /// 3 ms go by on the bus: it sends a packet and receives one, in pieces
    /// of `alt`'s size
    pub fn frame(&self, received: &[u8], packet_len: usize) {
        self.state.finish_isoch_write();
        self.state.push_isoch(SCO_IN, received.chunks(packet_len).map(|c| Ok(c.to_vec())).collect());
    }
}

impl TransportSource for UsbFake {
    fn kind(&self) -> TransportKind {
        TransportKind::Usb
    }

    fn backend(&self, needs: UsbNeeds) -> Box<dyn HciBackend> {
        let sco = needs.sco;
        *self.needs.lock().unwrap() = Some(needs);
        Box::new(self.transport(sco))
    }
}

impl UsbFake {
    /// The adapter, to be opened by itself or by a shared radio
    pub fn transport(&self, sco: bool) -> UsbTransport<FakeLink> {
        let (vid, pid) = if self.mediatek { (0x0E8D, 0x7925) } else { (0x0A12, 0x0001) };
        let mut link = FakeLink::new(vec![FakeSpec::adapter(vid, pid, self.mediatek)]);
        link.state = self.state.clone();
        link.isochronous = self.isochronous;
        let fake = self.fake.clone();
        fake.world().up = Some(ToPc::Usb(self.state.clone()));
        self.state.set_controller(move |_, what| {
            let mut world = fake.world();
            // Hung: USB takes what is sent, and nothing comes back
            if world.how.dead {
                return;
            }
            match what {
                ToAdapter::Command(p) => world.on_packet(1, p),
                ToAdapter::Transfer(ISO_OUT, p) => world.on_packet(5, p),
                ToAdapter::Transfer(_, p) => world.on_packet(2, p),
                ToAdapter::Isochronous(_, p) => world.on_packet(3, p),
            }
        });
        UsbTransport::with_link(link, UsbSelector::default()).with_sco(sco)
    }
}
