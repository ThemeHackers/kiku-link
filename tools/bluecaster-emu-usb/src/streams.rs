//! The audio of LE Audio (HCI ISO data) over USB. The Bluetooth specification
//! has no pipe for it, so it takes one of two ways:
//!
//! - on most adapters, the bulk pipes of ACL data. What comes in there says
//!   nothing of its type: a packet is ISO data if its handle is that of a
//!   stream ([`Handles`])
//! - on MediaTek adapters, the interrupt pipes of an interface of its own
//!   ([`pick`]). They take only packets of at least [`LEAST_LENGTH`] bytes,
//!   and need a command and a full queue besides ([`Setup`])

use std::collections::BTreeSet;
use std::io;
use std::time::Duration;

use bluecaster_emu_host::transport::{self, Transport};
use bt_chips::mtk_command;
use nusb::descriptors::TransferType;
use nusb::transfer::{In, Interrupt, Out};
use nusb::{Device, Endpoint, Interface, MaybeFuture};

const ACL: u8 = 2;
const EVENT: u8 = 4;
pub const ISO: u8 = 5;

/// Before these are the ones for HCI and for voice
const FIRST_INTERFACE: u8 = 2;
/// Shorter packets are filled up with zeros (measured on an MT7925)
const LEAST_LENGTH: usize = 342;
/// On their way over USB at the same time
const IN_FLIGHT: usize = 8;
/// An SDU that finds no room for this long is out of date
const ROOM_WITHIN: Duration = Duration::from_millis(20);

/// What a controller needs before it sends LE Audio
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// Sent once the controller is set up: opcode, length, parameters
    pub command: &'static [u8],
    /// It stops if fewer SDUs of a stream wait in it
    pub queued: usize,
}

impl Setup {
    /// By the company Read Local Version tells. None: nothing special
    pub fn of(company: u16) -> Option<Setup> {
        (company == mtk_command::COMPANY_ID).then_some(Setup { command: &mtk_command::ISO_SETUP, queued: 12 })
    }
}

/// Corrects the type of ISO data that comes as ACL data
pub fn tell_streams_apart(transport: Transport) -> Transport {
    struct Source(Box<dyn transport::Source>, Handles);
    impl transport::Source for Source {
        fn receive(&mut self) -> io::Result<Vec<u8>> {
            let mut packet = self.0.receive()?;
            self.1.label(&mut packet);
            Ok(packet)
        }
    }
    Transport { source: Box::new(Source(transport.source, Handles::default())), ..transport }
}

/// The handles of the streams that are up
#[derive(Default)]
struct Handles(BTreeSet<u16>);

impl Handles {
    /// Takes a packet of the controller, H4 type first, and corrects its type
    fn label(&mut self, packet: &mut [u8]) {
        const DISCONNECTION_COMPLETE: u8 = 0x05;
        const LE_META: u8 = 0x3E;
        const CIS_ESTABLISHED: u8 = 0x19;
        let handle = |low: u8, high: u8| u16::from_le_bytes([low, high]) & 0x0FFF;
        match *packet {
            [EVENT, LE_META, _, CIS_ESTABLISHED, 0, low, high, ..] => _ = self.0.insert(handle(low, high)),
            [EVENT, DISCONNECTION_COMPLETE, _, 0, low, high, ..] => _ = self.0.remove(&handle(low, high)),
            [ref mut kind @ ACL, low, high, ..] if self.0.contains(&handle(low, high)) => *kind = ISO,
            _ => {}
        }
    }
}

/// An alternate setting of an interface, and its interrupt endpoints
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Setting {
    interface: u8,
    alternate: u8,
    incoming: u8,
    outgoing: u8,
    packet_size: usize,
}

/// Address, type and packet size of an endpoint
type EndpointEntry = (u8, TransferType, usize);

/// The setting for streams: on the first interface that has interrupt
/// endpoints both ways, the one with the largest packets
fn pick(settings: impl Iterator<Item = (u8, u8, Vec<EndpointEntry>)>) -> Option<Setting> {
    let usable = settings.filter(|(interface, ..)| *interface >= FIRST_INTERFACE).filter_map(
        |(interface, alternate, endpoints)| {
            let find = |incoming: bool| {
                endpoints
                    .iter()
                    .find(|(address, kind, _)| *kind == TransferType::Interrupt && (address & 0x80 != 0) == incoming)
            };
            let (incoming, outgoing) = (find(true)?, find(false)?);
            Some(Setting { interface, alternate, incoming: incoming.0, outgoing: outgoing.0, packet_size: outgoing.2 })
        },
    );
    usable.min_by_key(|s| (s.interface, std::cmp::Reverse(s.packet_size)))
}

/// The pipes of a MediaTek adapter
pub struct Pipes {
    // Closed before the interface goes back
    outgoing: Option<Endpoint<Interrupt, Out>>,
    interface: Interface,
}

impl Pipes {
    /// Returns the endpoint to read from, too
    pub fn open(device: &Device) -> io::Result<(Pipes, Endpoint<Interrupt, In>)> {
        let configuration = device.active_configuration().map_err(io::Error::other)?;
        let settings = configuration.interface_alt_settings().map(|s| {
            let endpoints = s.endpoints().map(|e| (e.address(), e.transfer_type(), e.max_packet_size())).collect();
            (s.interface_number(), s.alternate_setting(), endpoints)
        });
        let missing = "this MediaTek adapter has no USB interface for LE Audio, so it cannot be used for it";
        let setting = pick(settings).ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, missing))?;
        let interface = device.detach_and_claim_interface(setting.interface).wait()?;
        interface.set_alt_setting(setting.alternate).wait()?;
        let incoming = interface.endpoint(setting.incoming)?;
        let outgoing = interface.endpoint(setting.outgoing)?;
        Ok((Pipes { outgoing: Some(outgoing), interface }, incoming))
    }

    /// Does not wait for the adapter to take the packet. One that cannot be
    /// sent is lost, as it would be on air
    pub fn send(&mut self, packet: &[u8]) {
        let Some(outgoing) = &mut self.outgoing else { return };
        while outgoing.pending() > 0 {
            let room = outgoing.pending() < IN_FLIGHT;
            let Some(done) = outgoing.wait_next_complete(if room { Duration::ZERO } else { ROOM_WITHIN }) else {
                if room {
                    break;
                }
                return;
            };
            if done.status == Err(nusb::transfer::TransferError::Stall) {
                outgoing.cancel_all();
                while outgoing.pending() > 0 && outgoing.wait_next_complete(ROOM_WITHIN).is_some() {}
                let _ = outgoing.clear_halt().wait();
            }
        }
        outgoing.submit(filled_up(packet).into());
    }
}

impl Drop for Pipes {
    fn drop(&mut self) {
        self.outgoing = None;
        let _ = self.interface.set_alt_setting(0).wait();
    }
}

fn filled_up(packet: &[u8]) -> Vec<u8> {
    let mut packet = packet.to_vec();
    packet.resize(packet.len().max(LEAST_LENGTH), 0);
    packet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handle_tells_iso_data_from_acl_data() {
        let mut handles = Handles::default();
        let kind = |handles: &mut Handles, packet: &[u8]| {
            let mut packet = packet.to_vec();
            handles.label(&mut packet);
            packet[0]
        };
        let data = [ACL, 0x60, 0x20, 6, 0, 1, 0, 2, 0, 7, 8];
        assert_eq!(kind(&mut handles, &data), ACL);
        // One that failed is no stream
        assert_eq!(kind(&mut handles, &[EVENT, 0x3E, 29, 0x19, 0x3E, 0x60, 0]), EVENT);
        assert_eq!(kind(&mut handles, &data), ACL);
        assert_eq!(kind(&mut handles, &[EVENT, 0x3E, 29, 0x19, 0, 0x60, 0]), EVENT);
        assert_eq!(kind(&mut handles, &data), ISO);
        assert_eq!(kind(&mut handles, &[ACL, 0x61, 0x20, 0, 0]), ACL);
        assert_eq!(kind(&mut handles, &[EVENT, 5, 4, 0, 0x60, 0, 0x13]), EVENT);
        assert_eq!(kind(&mut handles, &data), ACL);
    }

    #[test]
    fn the_setting_with_the_largest_packets_is_picked() {
        use TransferType::{Bulk, Interrupt, Isochronous};
        let settings = vec![
            (0, 0, vec![(0x81, Interrupt, 16), (0x01, Interrupt, 64), (0x82, Bulk, 512)]),
            (1, 1, vec![(0x83, Isochronous, 9), (0x03, Isochronous, 9)]),
            (2, 0, vec![(0x8A, Interrupt, 64), (0x0A, Interrupt, 64)]),
            (2, 1, vec![(0x8A, Interrupt, 512), (0x0A, Interrupt, 512)]),
            (3, 0, vec![(0x8B, Interrupt, 1024), (0x0B, Interrupt, 1024)]),
        ];
        let expected = Setting { interface: 2, alternate: 1, incoming: 0x8A, outgoing: 0x0A, packet_size: 512 };
        assert_eq!(pick(settings.clone().into_iter()), Some(expected));
        assert_eq!(pick(settings.into_iter().take(2)), None);
        assert_eq!(pick([(2, 0, vec![(0x8A, Interrupt, 64)])].into_iter()), None);
    }

    #[test]
    fn short_packets_are_filled_up() {
        assert_eq!(filled_up(&[1, 2])[..3], [1, 2, 0]);
        assert_eq!((filled_up(&[1]).len(), filled_up(&[1; 400]).len()), (LEAST_LENGTH, 400));
    }

    #[test]
    fn only_mediatek_needs_a_setup() {
        assert_eq!(Setup::of(0x005D), None);
        assert_eq!(Setup::of(0x0046).unwrap().command, [0x98, 0xFD, 2, 0x56, 1]);
    }
}
