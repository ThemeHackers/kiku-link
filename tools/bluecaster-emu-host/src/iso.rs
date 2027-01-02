//! Connected isochronous streams, for the side that takes them: the audio of
//! LE Audio (Core Vol 4 Part E, 7.8.99 to 7.8.110, 5.4.5). The data of
//! broadcast ones comes the same way (`broadcast.rs`).

use std::collections::BTreeMap;

use crate::hci::{command as cmd, h4};
use crate::host::Then;
use crate::wire::Reader;
use crate::{Event, Host};

/// The host takes streams (Core Vol 6 Part B, 4.6, bit 32)
const CONNECTED_STREAMS: u8 = 32;
/// The usual LE events and the two of streams
const EVENT_MASK: [u8; 8] = [0x7F, 0x12, 0, 0x03, 0, 0, 0, 0];
/// The data goes over HCI
const OVER_HCI: u8 = 0;

/// Which way the data of a stream goes, as seen from this host
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsoDirection {
    Send,
    Receive,
}

/// What the controllers agreed on for a stream (7.7.65.25)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamTiming {
    /// In microseconds
    pub group_sync_delay: u32,
    pub stream_sync_delay: u32,
    /// These are for the central's data, then for the peripheral's
    pub latency: [u32; 2],
    pub phy: [u8; 2],
    pub subevents: u8,
    pub burst: [u8; 2],
    pub flush_timeout: [u8; 2],
    pub largest_pdu: [u16; 2],
    /// In 1.25 ms
    pub interval: u16,
}

/// All a controller tells of an SDU
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdu {
    pub stream: u16,
    pub sequence: u16,
    /// In microseconds, by the controller's clock
    pub time_stamp: Option<u32>,
    /// 0: good, 1: may have errors, 2: lost
    pub status: u8,
    pub data: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Iso {
    streams: BTreeMap<u16, Stream>,
    /// SDUs come as [`Event::SduReceived`]
    in_full: bool,
    /// The most data the controller takes in one packet
    packet_length: Option<usize>,
}

/// One that is up
#[derive(Default)]
struct Stream {
    /// The start of an SDU whose rest is still to come
    partial: Option<Sdu>,
    timing: Option<StreamTiming>,
}

impl Iso {
    pub fn add(&mut self, stream: u16) {
        self.streams.insert(stream, Stream::default());
    }

    /// Whether it was there
    pub fn forget(&mut self, stream: u16) -> bool {
        self.streams.remove(&stream).is_some()
    }
}

impl Host {
    /// Lets others open streams, which come as [`Event::IsoAsked`]
    pub fn take_streams(&mut self) {
        self.command(cmd::LE_SET_EVENT_MASK, &EVENT_MASK, Then::Nothing);
        self.command(cmd::LE_SET_HOST_FEATURE, &[CONNECTED_STREAMS, 1], Then::Nothing);
    }

    /// Answers [`Event::IsoAsked`]
    pub fn accept_stream(&mut self, stream: u16) {
        self.command(cmd::LE_ACCEPT_CIS_REQUEST, &stream.to_le_bytes(), Then::Nothing);
    }

    /// ... or refuses, with an error code of HCI
    pub fn reject_stream(&mut self, stream: u16, reason: u8) {
        let [low, high] = stream.to_le_bytes();
        self.command(cmd::LE_REJECT_CIS_REQUEST, &[low, high, reason], Then::Nothing);
    }

    /// Data goes nowhere before this
    pub fn open_data_path(&mut self, stream: u16, direction: IsoDirection) {
        let [low, high] = stream.to_le_bytes();
        let direction = u8::from(direction == IsoDirection::Receive);
        // The controller leaves the data as it is: "transparent", no delay
        // and nothing to configure
        let transparent = [3, 0, 0, 0, 0, 0, 0, 0, 0];
        let parameters = [&[low, high, direction, OVER_HCI][..], &transparent].concat();
        self.command(cmd::LE_SETUP_ISO_DATA_PATH, &parameters, Then::Nothing);
    }

    /// The controller may refuse this: the stream may be gone already
    pub fn close_data_path(&mut self, stream: u16, direction: IsoDirection) {
        let [low, high] = stream.to_le_bytes();
        let paths = if direction == IsoDirection::Receive { 2 } else { 1 };
        let ticket = self.tickets.new_ticket();
        self.command(cmd::LE_REMOVE_ISO_DATA_PATH, &[low, high, paths], Then::Finish(ticket));
        self.tickets.forget(ticket);
    }

    /// From now on, SDUs come as [`Event::SduReceived`]
    pub fn tell_all_of_sdus(&mut self) {
        self.iso.in_full = true;
    }

    /// None: it is not up, or belongs to a broadcast
    pub fn stream_timing(&self, stream: u16) -> Option<StreamTiming> {
        self.iso.streams.get(&stream)?.timing
    }

    /// Longer SDUs go to the controller in parts of this many bytes from now
    /// on (ISO_Data_Packet_Length, 7.8.2)
    pub fn set_iso_packet_length(&mut self, length: u16) {
        self.iso.packet_length = Some(length.into());
    }

    pub(crate) fn on_stream_asked(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (link, stream, group, id) = (r.handle()?, r.handle()?, r.u8()?, r.u8()?);
        self.tell(Event::IsoAsked { link: self.link(link)?, stream, group, id });
        Some(())
    }

    pub(crate) fn on_stream_up(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (status, stream) = (r.u8()?, r.handle()?);
        if status == 0 {
            self.iso.add(stream);
            if let Some(state) = self.iso.streams.get_mut(&stream) {
                state.timing = timing(&mut r);
            }
            self.tell(Event::IsoUp { stream });
        } else {
            self.tell(Event::IsoDown { stream, reason: status });
        }
        Some(())
    }

    /// Whether `handle` is one of a stream
    pub(crate) fn iso_ended(&mut self, handle: u16, reason: u8) -> bool {
        let known = self.iso.forget(handle);
        if known {
            self.tell(Event::IsoDown { stream: handle, reason });
        }
        known
    }

    pub(crate) fn on_iso(&mut self, packet: &[u8]) -> Option<()> {
        const FIRST: u16 = 0;
        const CONTINUES: u16 = 1;
        const WHOLE: u16 = 2;
        let mut r = Reader(packet);
        let (head, length) = (r.u16()?, r.u16()? & 0x3FFF);
        let (handle, part, stamped) = (head & 0x0FFF, head >> 12 & 3, head >> 14 & 1 != 0);
        let mut r = Reader(r.bytes(length.into())?);
        let in_full = self.iso.in_full;
        let partial = &mut self.iso.streams.get_mut(&handle)?.partial;
        let sdu = if matches!(part, FIRST | WHOLE) {
            let time_stamp = if stamped { Some(r.u32()?) } else { None };
            let (sequence, length) = (r.u16()?, r.u16()?);
            Sdu { stream: handle, sequence, time_stamp, status: (length >> 14) as u8, data: r.rest().to_vec() }
        } else {
            // The rest of one whose start was missed is dropped
            let mut sdu = partial.take()?;
            sdu.data.extend_from_slice(r.rest());
            sdu
        };
        if matches!(part, FIRST | CONTINUES) {
            *partial = Some(sdu);
        } else {
            *partial = None;
            let Sdu { stream, sequence, .. } = sdu;
            let event =
                if in_full { Event::SduReceived(sdu) } else { Event::IsoData { stream, sequence, data: sdu.data } };
            self.tell(event);
        }
        Some(())
    }

    pub(crate) fn is_stream(&self, handle: u16) -> bool {
        self.iso.streams.contains_key(&handle)
    }

    /// Sends an SDU at once. The caller keeps the pace: [`Event::IsoSent`]
    /// tells when the controller has room for more
    pub fn send_iso(&mut self, stream: u16, sequence: u16, data: &[u8]) {
        let load = [&sequence.to_le_bytes()[..], &(data.len() as u16).to_le_bytes(), data].concat();
        let length = self.iso.packet_length.unwrap_or(load.len()).max(1);
        let count = load.len().div_ceil(length);
        for (i, part) in load.chunks(length).enumerate() {
            // Whole; or else the first, those after it, and the last
            let boundary = match i {
                0 if count == 1 => 2,
                0 => 0,
                _ if i + 1 < count => 1,
                _ => 3,
            };
            let head = [(stream | boundary << 12).to_le_bytes(), (part.len() as u16).to_le_bytes()];
            self.send_packet([&[h4::ISO][..], head.as_flattened(), part].concat());
        }
    }
}

fn timing(r: &mut Reader<'_>) -> Option<StreamTiming> {
    let mut long = || Some(u32::from(r.u16()?) | u32::from(r.u8()?) << 16);
    let (group_sync_delay, stream_sync_delay, latency) = (long()?, long()?, [long()?, long()?]);
    Some(StreamTiming {
        group_sync_delay,
        stream_sync_delay,
        latency,
        phy: r.array()?,
        subevents: r.u8()?,
        burst: r.array()?,
        flush_timeout: r.array()?,
        largest_pdu: [r.u16()?, r.u16()?],
        interval: r.u16()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyStore;
    use crate::{Config, Identity, IoCapability, PairingRules};

    fn host() -> Host {
        let pairing = PairingRules { io: IoCapability::NoInputNoOutput, protected: false, bonding: true };
        let config = Config { name: "X".into(), class_of_device: 0, pairing, identity: Identity::default() };
        let mut host = Host::new(config, KeyStore::in_memory());
        while host.to_controller().is_some() {}
        host
    }

    fn up(host: &mut Host) {
        let figures =
            [[1, 0, 1].as_slice(), &[2, 0, 0], &[3, 0, 0], &[4, 0, 0], &[2, 1, 6, 1, 0, 3, 1, 155, 0, 0, 1, 8, 0]];
        host.from_controller(&[&[h4::EVENT, 0x3E, 29, 0x19, 0, 0x60, 0][..], &figures.concat()].concat());
        assert_eq!(host.next_event(), Some(Event::IsoUp { stream: 0x60 }));
    }

    #[test]
    fn the_timing_of_a_stream_is_kept_while_it_is_up() {
        let mut host = host();
        up(&mut host);
        let expected = StreamTiming {
            group_sync_delay: 0x10001,
            stream_sync_delay: 2,
            latency: [3, 4],
            phy: [2, 1],
            subevents: 6,
            burst: [1, 0],
            flush_timeout: [3, 1],
            largest_pdu: [155, 256],
            interval: 8,
        };
        assert_eq!(host.stream_timing(0x60), Some(expected));
        host.from_controller(&[h4::EVENT, 5, 4, 0, 0x60, 0, 0x13]);
        assert_eq!(host.stream_timing(0x60), None);
    }

    #[test]
    fn all_of_an_sdu_is_told_if_wanted() {
        let mut host = host();
        up(&mut host);
        // In two parts, with a time stamp; then one that was lost
        let first = [h4::ISO, 0x60, 0x40, 10, 0, 1, 2, 3, 4, 7, 0, 3, 0x40, 8, 9];
        let (last, lost) = ([h4::ISO, 0x60, 0x30, 1, 0, 10], [h4::ISO, 0x60, 0x20, 4, 0, 8, 0, 0, 0x80]);
        host.from_controller(&first);
        host.from_controller(&last);
        assert_eq!(host.next_event(), Some(Event::IsoData { stream: 0x60, sequence: 7, data: vec![8, 9, 10] }));
        host.tell_all_of_sdus();
        for packet in [&first[..], &last, &lost] {
            host.from_controller(packet);
        }
        let sdu = |sequence, time_stamp, status, data: &[u8]| {
            Event::SduReceived(Sdu { stream: 0x60, sequence, time_stamp, status, data: data.to_vec() })
        };
        assert_eq!(host.next_event(), Some(sdu(7, Some(0x04030201), 1, &[8, 9, 10])));
        assert_eq!(host.next_event(), Some(sdu(8, None, 2, &[])));
    }

    #[test]
    fn a_long_sdu_goes_out_in_parts() {
        let mut host = host();
        host.send_iso(0x60, 1, &[5; 4]);
        assert_eq!(host.to_controller(), Some(vec![h4::ISO, 0x60, 0x20, 8, 0, 1, 0, 4, 0, 5, 5, 5, 5]));
        host.set_iso_packet_length(6);
        host.send_iso(0x60, 2, &[5; 9]);
        let parts: Vec<_> = std::iter::from_fn(|| host.to_controller()).collect();
        let expected = [
            vec![h4::ISO, 0x60, 0, 6, 0, 2, 0, 9, 0, 5, 5],
            vec![h4::ISO, 0x60, 0x10, 6, 0, 5, 5, 5, 5, 5, 5],
            vec![h4::ISO, 0x60, 0x30, 1, 0, 5],
        ];
        assert_eq!(parts, expected);
    }
}
