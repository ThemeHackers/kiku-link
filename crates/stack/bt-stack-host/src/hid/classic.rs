//! Keyboards and mice over BR/EDR: what the stack tells of them
//! ([`bt_stack::HidEvent`]), and the virtual USB keyboard, which stands for
//! one of them.

use bt_stack::{BdAddr, HidEvent, Stack};
use hid_input::Decoder;
use hid_types::{ToDevice, VirtualKeyboard};

use super::State;
use super::engine::{DeviceDecoder, Engine};
use crate::state::Addr;

pub struct Link {
    pub addr: Addr,
    pub opened: bool,
    decoder: DeviceDecoder,
    /// The core was told that it is ready
    ready: bool,
    /// The keyboard lights it was sent last
    leds_sent: Option<u8>,
}

/// The keyboard Windows sees as a USB device, and that device
pub struct UsbKeyboard {
    pub addr: Addr,
    pub bridge: Box<dyn VirtualKeyboard>,
    /// What the keyboard held through the sink was let go when its input
    /// moved to the USB device
    pub released: bool,
}

impl Link {
    pub fn new(addr: Addr) -> Link {
        Link { addr, opened: false, decoder: DeviceDecoder::default(), ready: false, leds_sent: None }
    }

    /// Ready for input once its channels are open and its descriptor is
    /// known (or turned out to be unusable): told once
    fn ready_now(&mut self, engine: &Engine, descriptor_done: bool) {
        if self.ready || !self.opened || (self.decoder.decoder.is_none() && !descriptor_done) {
            return;
        }
        self.ready = true;
        engine.on_ready(self.addr, self.decoder.decoder.as_ref().map(Decoder::kind).unwrap_or_default());
    }

    pub fn release(&mut self, engine: &Engine) {
        engine.release(self.decoder.decoder.as_mut());
    }
}

impl State {
    /// On the stack's thread
    pub fn on_classic(&mut self, addr: Addr, event: &HidEvent) {
        match event {
            HidEvent::Report(report) => self.on_report(addr, report),
            HidEvent::Feature { id, data } => {
                if let Some(b) = &self.engine.bridge {
                    b.feature(addr, 0, *id, data.as_deref());
                }
            }
            HidEvent::Asked { accepted } => {
                tracing::info!(
                    "hid: a device opens its channels, {}",
                    if *accepted { "accepted" } else { "refused (not on the list)" }
                );
                if *accepted {
                    self.link(addr);
                } else {
                    self.engine.refused();
                }
            }
            HidEvent::Descriptor(result) => self.on_descriptor(addr, result.as_deref().map_err(|e| *e)),
            HidEvent::Connected => self.on_opened(addr),
            HidEvent::ConnectFailed(status) => {
                tracing::warn!("hid: connection failed (0x{status:02X})");
                self.links.retain(|l| l.addr != addr);
                self.engine.on_connect_failed(addr, *status);
            }
            HidEvent::Disconnected => {
                let Some(i) = self.links.iter().position(|l| l.addr == addr) else { return };
                let mut link = self.links.remove(i);
                link.release(&self.engine);
                tracing::info!("hid: disconnected ({} link(s) left)", self.links.len());
                // Windows sees the virtual keyboard unplugged too
                if self.usb.as_ref().is_some_and(|u| u.addr == addr) {
                    self.remove_usb();
                }
                if link.opened {
                    self.engine.on_disconnected(addr);
                }
            }
        }
    }

    fn link(&mut self, addr: Addr) -> &mut Link {
        let i = self.links.iter().position(|l| l.addr == addr).unwrap_or_else(|| {
            self.links.push(Link::new(addr));
            self.links.len() - 1
        });
        &mut self.links[i]
    }

    fn on_opened(&mut self, addr: Addr) {
        self.link(addr).opened = true;
        let count = self.links.len();
        let Some(link) = self.links.iter_mut().find(|l| l.addr == addr) else { return };
        // The descriptor can be there before the channels are; else the one
        // kept from the last connection decodes until it is (a device that
        // connects by itself sends input at once)
        if link.decoder.decoder.is_none() {
            link.decoder = self.engine.stored(&addr, 0);
        }
        tracing::info!(
            "hid: connected ({count} link(s)), report descriptor {}",
            if link.decoder.decoder.is_some() { "known" } else { "not read yet" }
        );
        self.engine.on_connected(addr);
        link.ready_now(&self.engine, false);
    }

    fn on_descriptor(&mut self, addr: Addr, result: Result<&[u8], u8>) {
        let Some(link) = self.links.iter_mut().find(|l| l.addr == addr) else { return };
        if let Ok(d) = result {
            self.engine.learn(&addr, 0, &mut link.decoder, d);
        }
        tracing::info!(
            "hid: report descriptor status 0x{:02X}, {}",
            result.err().unwrap_or(0),
            if link.decoder.decoder.is_some() { "usable" } else { "not usable: input of this device is dropped" }
        );
        link.ready_now(&self.engine, true);
    }

    fn on_report(&mut self, addr: Addr, report: &[u8]) {
        let Some(link) = self.links.iter_mut().find(|l| l.addr == addr && l.opened) else {
            self.engine.counters.reports.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        // The virtual USB keyboard takes this keyboard's reports once
        // Windows reads them; until then, and for every other device, the
        // sink
        if let Some(usb) = self.usb.as_mut().filter(|u| u.addr == addr && u.bridge.live()) {
            // Nothing stays held through the sink once the device has the
            // keys
            if !std::mem::replace(&mut usb.released, true) {
                link.release(&self.engine);
            }
            usb.bridge.push_report(report);
            self.engine.note_delivery(addr);
            return;
        }
        if !self.engine.bridged(addr, 0, link.decoder.decoder.as_mut(), report) {
            self.engine.input(addr, link.decoder.decoder.as_mut(), |d| d.decode(report));
        }
    }

    pub fn remove_usb(&mut self) {
        if self.usb.take().is_some() {
            tracing::info!("hid: virtual USB keyboard removed");
        }
    }

    /// Output reports Windows sent to the virtual keyboard (lights, vendor
    /// reports): to that keyboard only
    pub fn flush_usb_output(&self, stack: &Stack) {
        let Some(usb) = &self.usb else { return };
        while let Some(report) = usb.bridge.take_output() {
            if !report.is_empty() && self.links.iter().any(|l| l.addr == usb.addr && l.opened) {
                stack.hid_send_output(BdAddr(usb.addr), report);
            }
        }
    }

    /// A report Windows sent a device the bridge shows it; false: it is not a
    /// classic one that is connected
    pub fn to_classic(&self, stack: &Stack, addr: Addr, report: &ToDevice) -> bool {
        if !self.links.iter().any(|l| l.addr == addr && l.opened) {
            return false;
        }
        let whole = |id: u8, data: &[u8]| if id == 0 { data.to_vec() } else { [&[id], data].concat() };
        match report {
            ToDevice::Output { id, data } => stack.hid_send_output(BdAddr(addr), whole(*id, data)),
            ToDevice::SetFeature { id, data } => stack.hid_set_feature(BdAddr(addr), whole(*id, data)),
            ToDevice::GetFeature { id } => stack.hid_get_feature(BdAddr(addr), *id),
        }
        true
    }

    /// Sends the keyboard lights to every connected keyboard that was not
    /// sent them yet (or other ones). How many were sent them.
    pub fn sync_classic_leds(&mut self, stack: &Stack) -> usize {
        let Some(mask) = self.engine.leds else { return 0 };
        // Windows sends the virtual keyboard's lights itself
        let bridged = self.usb.as_ref().map(|u| u.addr);
        let mut sent = 0;
        for link in self.links.iter_mut().filter(|l| l.opened && Some(l.addr) != bridged) {
            if link.leds_sent == Some(mask) {
                continue;
            }
            let Some(out) = link.decoder.decoder.as_ref().and_then(Decoder::leds) else { continue };
            let mut report = out.report(mask);
            if out.report_id != 0 {
                report.insert(0, out.report_id);
            }
            stack.hid_send_output(BdAddr(link.addr), report);
            link.leds_sent = Some(mask);
            sent += 1;
        }
        sent
    }
}
