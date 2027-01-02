//! The contract between a Bluetooth host stack and its HCI transports.
//!
//! A transport ([`HciBackend`]: USB through WinUSB or KikuLink's own
//! driver, a controller of the system's driver on Linux, H4 over TCP to the
//! emulator) moves HCI packets between the
//! controller and the host stack. The stack calls open, close and send on
//! its own thread. The transport's I/O threads hand received packets, "sent"
//! reports and failures to an [`Upstream`], which passes them to the stack's
//! receiving side ([`HostSink`]).
//!
//! The stack is BTstack today (crate btstack-sys implements [`HostSink`]
//! and drives [`HciBackend`]); an own stack can take its place without
//! touching a transport. So nothing specific to one stack may be added
//! here: no BTstack types, constants or behaviour, and no dependency on a
//! stack crate. Only what HCI, H4 and USB define, the transport contract
//! itself, and the capture of the packets that go through it ([`capture`]:
//! the .pklg files and the flight recorder). A stack gets its transport as a
//! [`TransportSource`] and never names one.

#![forbid(unsafe_code)]

use std::sync::Arc;

pub mod capture;
pub mod consts;
pub mod source;

pub use source::{Controller, TransportKind, TransportSource, UsbNeeds};

/// An HCI transport, driven by the host stack on its own thread
pub trait HciBackend: Send {
    /// Asynchronous backends return from [`send`](Self::send) before the
    /// packet is out and report it with [`Upstream::packet_sent`]; the
    /// stack then asks [`can_send`](Self::can_send) before each packet.
    /// Synchronous ones (TCP) are done when `send` returns.
    fn is_async(&self) -> bool;
    /// Opens the device and starts receiving; packets go to `upstream`
    fn open(&mut self, upstream: Upstream) -> Result<(), String>;
    /// Stops receiving and releases the device. May be called more than
    /// once, and without a successful open.
    fn close(&mut self);
    /// Asynchronous backends: whether a packet of this type can be sent now
    fn can_send(&mut self, _packet_type: u8) -> bool {
        true
    }
    /// Sends one packet (H4 packet type, packet without type byte)
    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool;
    /// The controller runs its bootloader (an Intel controller before its
    /// firmware download): events also arrive on the ACL data pipe (an
    /// Intel bootloader answers there), and close sends no HCI Reset (a
    /// bootloader does not know it; one was seen to answer nothing after
    /// it). Off again at every open. Transports that tell packet types
    /// apart and have no reset on close (H4) ignore it.
    fn set_bootloader(&mut self, _on: bool) {}
    /// A control transfer on the device's default pipe, for a chip loader
    /// (vendor registers, string descriptors): IN gives the bytes read, OUT
    /// none. Transports without one (H4) refuse it.
    fn control(&mut self, _request: &ControlRequest) -> Result<Vec<u8>, String> {
        Err("not a USB transport".into())
    }
    /// The most data one ACL packet may carry over this transport; None: it
    /// sets no limit. The stack fills packets up to this or to the
    /// controller's own limit, whichever is less.
    fn max_acl_payload(&self) -> Option<u16> {
        None
    }
    /// The open device's USB descriptors, for a chip report
    fn usb_descriptors(&mut self) -> Option<UsbDescriptors> {
        None
    }
    /// Whether this backend is an "H2" (USB isochronous) transport: the
    /// stack then sizes SCO payloads to 3 ms of audio, takes
    /// [`HCI_EVENT_SCO_CAN_SEND_NOW`](consts::HCI_EVENT_SCO_CAN_SEND_NOW)
    /// from the transport as its send token (deliver it as an event:
    /// `[0x6F, 0]`) and calls [`set_sco_config`](Self::set_sco_config). Only
    /// asynchronous backends can be; TCP returns false (SCO flows like ACL
    /// there).
    fn is_h2(&self) -> bool {
        false
    }
    /// Whether this way to the controller carries SCO data at all. Told by an
    /// open backend: over USB it takes the adapter's isochronous interface.
    /// Before that, [`TransportSource::carries_sco`] says what is known.
    fn carries_sco(&self) -> bool {
        true
    }
    /// The stack's SCO configuration (H2 only): the voice setting (bit 0x0020:
    /// 16-bit samples) and the number of SCO connections (0: none left).
    /// The USB backend starts or stops its isochronous pipes here.
    fn set_sco_config(&mut self, _voice_setting: u16, _connections: u8) {}
    /// Whether SCO data can flow now (H2: the isochronous pipes run). Read
    /// when an audio connection is up, after
    /// [`set_sco_config`](Self::set_sco_config).
    fn sco_ready(&self) -> bool {
        true
    }

    /// True once the backend has given up on SCO after repeated USB errors.
    fn sco_broken(&self) -> bool {
        false
    }
}

/// bmRequestType's type bits
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    Standard,
    Class,
    Vendor,
}

/// bmRequestType's recipient bits
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRecipient {
    Device,
    Interface,
    Endpoint,
    Other,
    /// Recipient bits USB leaves reserved (4..=31), sent as they are
    /// (Adapters > Developer only; WinUSB transport, OUT only)
    Reserved(u8),
}

/// The data stage: IN with the length to read, or OUT with the bytes
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlData {
    In(u16),
    Out(Vec<u8>),
}

/// A USB control transfer ([`HciBackend::control`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlRequest {
    pub kind: ControlKind,
    pub recipient: ControlRecipient,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub data: ControlData,
}

impl ControlRequest {
    /// GET_DESCRIPTOR of a string (USB 2.0 9.4.3), US English
    pub fn string_descriptor(index: u8) -> ControlRequest {
        ControlRequest {
            kind: ControlKind::Standard,
            recipient: ControlRecipient::Device,
            request: 0x06,
            value: 0x0300 | index as u16,
            index: 0x0409,
            data: ControlData::In(255),
        }
    }

    /// GET_DESCRIPTOR of the device descriptor (USB 2.0 9.4.3)
    pub fn device_descriptor() -> ControlRequest {
        ControlRequest {
            kind: ControlKind::Standard,
            recipient: ControlRecipient::Device,
            request: 0x06,
            value: 0x0100,
            index: 0,
            data: ControlData::In(18),
        }
    }

    /// The 8-byte SETUP packet: bmRequestType, bRequest, wValue, wIndex,
    /// wLength (little endian)
    pub fn setup_packet(&self) -> [u8; 8] {
        let (dir, len) = match &self.data {
            ControlData::In(n) => (0x80, *n),
            ControlData::Out(d) => (0x00, d.len() as u16),
        };
        let kind = match self.kind {
            ControlKind::Standard => 0,
            ControlKind::Class => 1,
            ControlKind::Vendor => 2,
        };
        let recipient = match self.recipient {
            ControlRecipient::Device => 0,
            ControlRecipient::Interface => 1,
            ControlRecipient::Endpoint => 2,
            ControlRecipient::Other => 3,
            ControlRecipient::Reserved(bits) => bits & 0x1F,
        };
        let [v0, v1] = self.value.to_le_bytes();
        let [i0, i1] = self.index.to_le_bytes();
        let [l0, l1] = len.to_le_bytes();
        [dir | kind << 5 | recipient, self.request, v0, v1, i0, i1, l0, l1]
    }

    /// The SETUP packet's fields for a log line: "IN vendor/device 0x63
    /// value 0x0000 index 0x0000 length 4"
    pub fn describe(&self) -> String {
        let (dir, len) = match &self.data {
            ControlData::In(n) => ("IN", *n as usize),
            ControlData::Out(d) => ("OUT", d.len()),
        };
        let kind = match self.kind {
            ControlKind::Standard => "standard",
            ControlKind::Class => "class",
            ControlKind::Vendor => "vendor",
        };
        let recipient = match self.recipient {
            ControlRecipient::Device => "device".to_owned(),
            ControlRecipient::Interface => "interface".to_owned(),
            ControlRecipient::Endpoint => "endpoint".to_owned(),
            ControlRecipient::Other => "other".to_owned(),
            ControlRecipient::Reserved(bits) => format!("reserved 0x{:02X}", bits & 0x1F),
        };
        format!(
            "{dir} {kind}/{recipient} 0x{:02X} value 0x{:04X} index 0x{:04X} length {len}",
            self.request, self.value, self.index
        )
    }
}

/// A USB device's descriptors as the OS keeps them
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbDescriptors {
    /// The device descriptor (18 bytes)
    pub device: Vec<u8>,
    /// Each configuration descriptor with its interfaces and endpoints
    pub configurations: Vec<Vec<u8>>,
    /// One line per interface setting: "interface 0 alt 0 class E0/01/01:
    /// 0x81 interrupt 16, 0x02 bulk 64, 0x82 bulk 64"
    pub summary: Vec<String>,
}

/// The stack's receiving side, implemented by the host stack: where an
/// [`Upstream`] hands what a transport's I/O threads report. Called on
/// those threads, so it must only queue and wake the stack up.
pub trait HostSink: Send + Sync {
    /// Whether the stack run this sink was made for still runs. A sink of
    /// a stopped run ignores everything it is handed.
    fn current(&self) -> bool;
    /// A packet from the controller (H4 packet type, packet without it)
    fn deliver(&self, packet_type: u8, packet: &[u8]);
    /// Asynchronous backends: the packet of the last `send` is out
    fn packet_sent(&self);
    /// The device stopped working for good (unplugged, I/O errors)
    fn fail(&self, why: &str);

    /// A read of the controller's events failed, and reading goes on: one or
    /// more of them may be lost
    fn event_read_failed(&self) {}
}

/// The way back from a backend's I/O threads into the host stack. Belongs
/// to one run: after the stack it was opened for has stopped, it does
/// nothing.
#[derive(Clone)]
pub struct Upstream {
    host: Arc<dyn HostSink>,
    /// [`Upstream::tapped`]: the controller's packets go here instead
    tap: Option<Arc<dyn UpstreamTap>>,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream").field("current", &self.host.current()).field("tapped", &self.tap.is_some()).finish()
    }
}

/// Sees a backend's received packets before the stack does (a backend that
/// wraps another: the shared radio, which shares the controller with
/// Windows). It passes on the stack's packets with the untapped
/// [`Upstream`].
pub trait UpstreamTap: Send + Sync {
    /// A packet from the controller (H4 packet type, packet without it)
    fn deliver(&self, packet_type: u8, packet: &[u8]);
}

impl Upstream {
    /// The way back into `host`, for one open of a backend
    pub fn new(host: Arc<dyn HostSink>) -> Upstream {
        Upstream { host, tap: None }
    }

    /// This run's way back for a backend inside another one: received
    /// packets go to `tap`, and [`packet_sent`](Self::packet_sent) does
    /// nothing (the outer backend is synchronous to the stack). Failures
    /// still reach the stack.
    pub fn tapped(&self, tap: Arc<dyn UpstreamTap>) -> Upstream {
        Upstream { host: self.host.clone(), tap: Some(tap) }
    }

    /// For backend tests (feature test-util): received packets go to
    /// `tap`, as with [`tapped`](Self::tapped), while no stack runs.
    /// "Sent" reports and failures go nowhere.
    #[cfg(feature = "test-util")]
    pub fn for_test(tap: Arc<dyn UpstreamTap>) -> Upstream {
        struct NoStack;
        impl HostSink for NoStack {
            fn current(&self) -> bool {
                true
            }
            fn deliver(&self, _packet_type: u8, _packet: &[u8]) {}
            fn packet_sent(&self) {}
            fn fail(&self, _why: &str) {}
        }
        Upstream { host: Arc::new(NoStack), tap: Some(tap) }
    }

    /// A packet from the controller (H4 packet type, packet without it)
    pub fn deliver(&self, packet_type: u8, packet: &[u8]) {
        match &self.tap {
            Some(tap) => {
                if self.host.current() {
                    tap.deliver(packet_type, packet);
                }
            }
            None => self.host.deliver(packet_type, packet),
        }
    }

    /// Asynchronous backends: the packet of the last `send` is out
    pub fn packet_sent(&self) {
        if self.tap.is_none() {
            self.host.packet_sent();
        }
    }

    /// The device stopped working for good (unplugged, I/O errors). The
    /// stack's owner is woken up.
    pub fn fail(&self, why: &str) {
        self.host.fail(why);
    }

    /// A read of the controller's events failed, and reading goes on: one or
    /// more of them may be lost. Not for a backend inside another one: the
    /// stack hears from the outer one what the controller has sent.
    pub fn event_read_failed(&self) {
        if self.tap.is_none() {
            self.host.event_read_failed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_packet_keeps_reserved_recipient_bits() {
        let r = ControlRequest {
            kind: ControlKind::Vendor,
            recipient: ControlRecipient::Reserved(0x1F),
            request: 0x07,
            value: 0x1234,
            index: 0x5678,
            data: ControlData::Out(vec![1, 2, 3, 4]),
        };
        assert_eq!(r.setup_packet(), [0x5F, 0x07, 0x34, 0x12, 0x78, 0x56, 4, 0]);
        assert_eq!(r.describe(), "OUT vendor/reserved 0x1F 0x07 value 0x1234 index 0x5678 length 4");
        let device = ControlRequest { recipient: ControlRecipient::Device, data: ControlData::In(4), ..r };
        assert_eq!(device.setup_packet(), [0xC0, 0x07, 0x34, 0x12, 0x78, 0x56, 4, 0]);
    }
}
