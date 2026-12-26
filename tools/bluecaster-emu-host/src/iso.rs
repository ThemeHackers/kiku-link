//! Connected isochronous streams, for the side that takes them: the audio of
//! LE Audio (Core Vol 4 Part E, 7.8.99 to 7.8.110, 5.4.5).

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

#[derive(Default)]
pub(crate) struct Iso {
    /// The streams that are up, with the start of an SDU whose rest is still
    /// to come
    streams: BTreeMap<u16, Option<Partial>>,
}

struct Partial {
    sequence: u16,
    data: Vec<u8>,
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

    pub(crate) fn on_stream_asked(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (link, stream, group, id) = (r.handle()?, r.handle()?, r.u8()?, r.u8()?);
        self.tell(Event::IsoAsked { link: self.link(link)?, stream, group, id });
        Some(())
    }

    pub(crate) fn on_stream_up(&mut self, mut r: Reader<'_>) -> Option<()> {
        let (status, stream) = (r.u8()?, r.handle()?);
        if status == 0 {
            self.iso.streams.insert(stream, None);
            self.tell(Event::IsoUp { stream });
        } else {
            self.tell(Event::IsoDown { stream, reason: status });
        }
        Some(())
    }

    /// Whether `handle` is one of a stream
    pub(crate) fn iso_ended(&mut self, handle: u16, reason: u8) -> bool {
        let known = self.iso.streams.remove(&handle).is_some();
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
        let partial = self.iso.streams.get_mut(&handle)?;
        let sdu = if matches!(part, FIRST | WHOLE) {
            if stamped {
                r.u32()?;
            }
            let (sequence, _length) = (r.u16()?, r.u16()?);
            Partial { sequence, data: r.rest().to_vec() }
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
            self.tell(Event::IsoData { stream: handle, sequence: sdu.sequence, data: sdu.data });
        }
        Some(())
    }

    /// Sends an SDU at once. The caller keeps the pace: at most one per SDU
    /// interval, so the controller's buffers are not counted
    pub fn send_iso(&mut self, stream: u16, sequence: u16, data: &[u8]) {
        const WHOLE: u16 = 2 << 12;
        let length = (data.len() as u16).to_le_bytes();
        let head = [(stream | WHOLE).to_le_bytes(), (data.len() as u16 + 4).to_le_bytes(), sequence.to_le_bytes()];
        self.send_packet([&[h4::ISO][..], head.as_flattened(), &length, data].concat());
    }
}
