//! Keyboards and mice over BR/EDR: the calls. None of them waits; what comes
//! of them is told to the [`crate::Observer`] ([`Event::Hid`](crate::Event)).

use bt_engine::{Engine, Time};
use bt_proto::BdAddr;

use crate::{Message, Stack};

pub enum Request {
    SetDevices(Vec<BdAddr>),
    Connect(BdAddr),
    Output { addr: BdAddr, report: Vec<u8> },
    GetFeature { addr: BdAddr, id: u8 },
    SetFeature { addr: BdAddr, report: Vec<u8> },
    Display(Option<BdAddr>),
}

impl Stack {
    fn post_hid(&self, request: Request) {
        let _ = self.messages.send(Message::Hid(request));
    }

    /// The devices that may connect as a keyboard or mouse from now on; the
    /// others are disconnected
    pub fn hid_set_devices(&self, devices: Vec<BdAddr>) {
        self.post_hid(Request::SetDevices(devices));
    }

    /// Connects to one of them, unless it is
    pub fn hid_connect(&self, addr: BdAddr) {
        self.post_hid(Request::Connect(addr));
    }

    /// Sends an output report, its ID first if the device has IDs; for a
    /// device that is not connected this does nothing
    pub fn hid_send_output(&self, addr: BdAddr, report: Vec<u8>) {
        self.post_hid(Request::Output { addr, report });
    }

    /// Asks for a feature report (0: the device has no IDs);
    /// `HidEvent::Feature` follows
    pub fn hid_get_feature(&self, addr: BdAddr, id: u8) {
        self.post_hid(Request::GetFeature { addr, id });
    }

    /// Sets a feature report, its ID first if the device has IDs
    pub fn hid_set_feature(&self, addr: BdAddr, report: Vec<u8>) {
        self.post_hid(Request::SetFeature { addr, report });
    }

    /// The one device that may pair over BR/EDR with a number shown to the
    /// user ([`Event::Passkey`](crate::Event)), until that pairing ends
    pub fn set_display(&self, addr: Option<BdAddr>) {
        self.post_hid(Request::Display(addr));
    }
}

pub fn on_request(now: Time, engine: &mut Engine, request: Request) {
    match request {
        Request::SetDevices(devices) => engine.hid_set_devices(now, devices),
        Request::Connect(addr) => engine.hid_connect(now, addr),
        Request::Output { addr, report } => {
            if !engine.hid_send_output(now, addr, &report) {
                tracing::debug!("hid: an output report was not taken");
            }
        }
        Request::GetFeature { addr, id } => engine.hid_get_feature(now, addr, id),
        Request::SetFeature { addr, report } => engine.hid_set_feature(now, addr, &report),
        Request::Display(addr) => engine.set_display(addr),
    }
}
