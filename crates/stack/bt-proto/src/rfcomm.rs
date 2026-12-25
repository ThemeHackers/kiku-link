//! RFCOMM (1.2, on TS 07.10): the frames of a multiplexer session, and the
//! control messages on its DLC 0. Control and integer fields are little
//! endian.

use crate::ParseError;
use crate::wire::{Put, Reader};

/// DLCIs have 6 bits; 0 is the session's own, 62 and 63 are not used
pub const MAX_DLCI: u8 = 61;
/// Server channels
pub const CHANNELS: std::ops::RangeInclusive<u8> = 1..=30;
/// Bytes of a data frame around its information: address, control, a length
/// of 2 bytes, credits, and the check
pub const FRAME_OVERHEAD: u16 = 6;
/// The largest number of credits a frame gives, and a parameter negotiation
pub const MAX_CREDITS: u8 = 255;
pub const MAX_INITIAL_CREDITS: u8 = 7;

/// The poll or final bit; on a data frame: it gives credits
const PF: u8 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Opens a DLC
    Sabm,
    /// Yes to a SABM or DISC
    Ua,
    /// No to it, or: no such DLC
    Dm,
    /// Closes a DLC
    Disc,
    /// Data
    Uih,
}

impl Kind {
    fn to_wire(self) -> u8 {
        match self {
            Kind::Sabm => 0x2F,
            Kind::Ua => 0x63,
            Kind::Dm => 0x0F,
            Kind::Disc => 0x43,
            Kind::Uih => 0xEF,
        }
    }

    fn from_wire(v: u8) -> Option<Kind> {
        [Kind::Sabm, Kind::Ua, Kind::Dm, Kind::Disc, Kind::Uih].into_iter().find(|k| k.to_wire() == v & !PF)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub dlci: u8,
    /// The command/response bit: see [`Frame::new`]
    pub cr: bool,
    pub kind: Kind,
    /// The poll or final bit of all but data
    pub poll: bool,
    /// Data the other side may send from now on
    pub credits: Option<u8>,
    pub data: Vec<u8>,
}

impl Frame {
    /// A frame of the side that is the session's `initiator` or not: the
    /// command/response bit follows from both (TS 07.10, 5.2.1.2)
    pub fn new(initiator: bool, kind: Kind, dlci: u8) -> Frame {
        let command = matches!(kind, Kind::Sabm | Kind::Disc | Kind::Uih);
        Frame { dlci, cr: command == initiator, kind, poll: kind != Kind::Uih, credits: None, data: Vec::new() }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut p = Vec::with_capacity(self.data.len() + usize::from(FRAME_OVERHEAD));
        p.put_u8(self.dlci << 2 | u8::from(self.cr) << 1 | 1);
        let credits = self.credits.filter(|_| self.kind == Kind::Uih);
        let pf = if self.kind == Kind::Uih { credits.is_some() } else { self.poll };
        p.put_u8(self.kind.to_wire() | if pf { PF } else { 0 });
        match self.data.len() {
            n @ 0..=127 => p.put_u8((n as u8) << 1 | 1),
            n => p.put_u16_le((n as u16) << 1),
        }
        let check = checksum(&p[..self.kind.checked(p.len())]);
        p.extend(credits);
        p.extend_from_slice(&self.data);
        p.put_u8(check);
        p
    }

    /// Reads a frame, which fills its L2CAP packet. `credits`: the session
    /// uses credit based flow control.
    pub fn parse(packet: &[u8], credits: bool) -> Result<Frame, ParseError> {
        let mut r = Reader::new(packet);
        let address = r.u8()?;
        let control = r.u8()?;
        if address & 1 == 0 {
            return Err(ParseError::Invalid("RFCOMM address"));
        }
        let kind = Kind::from_wire(control).ok_or(ParseError::Invalid("RFCOMM frame type"))?;
        let short = r.u8()?;
        let len = match short & 1 {
            1 => usize::from(short >> 1),
            _ => usize::from(short >> 1) | usize::from(r.u8()?) << 7,
        };
        let header = packet.len() - r.remaining();
        let gives = kind == Kind::Uih && credits && address >> 2 != 0 && control & PF != 0;
        let credits = if gives { Some(r.u8()?) } else { None };
        let data = r.take(len)?.to_vec();
        if r.u8()? != checksum(&packet[..kind.checked(header)]) {
            return Err(ParseError::Invalid("RFCOMM frame check"));
        }
        Ok(Frame { dlci: address >> 2, cr: address & 2 != 0, kind, poll: control & PF != 0, credits, data })
    }
}

impl Kind {
    /// The check covers the whole header, of a data frame without the length
    fn checked(self, header: usize) -> usize {
        if self == Kind::Uih { 2 } else { header }
    }
}

/// CRC-8 with the polynomial x^8 + x^2 + x + 1, bits reversed, complemented
fn checksum(data: &[u8]) -> u8 {
    let crc = data
        .iter()
        .fold(0xFF_u8, |crc, b| (0..8).fold(crc ^ b, |c, _| if c & 1 == 0 { c >> 1 } else { c >> 1 ^ 0xE0 }));
    !crc
}

/// The parameters of a DLC, before it is opened (PN)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameters {
    pub dlci: u8,
    /// Credit based flow control: 0xF asks for it, 0xE agrees, 0 is none
    pub flow: u8,
    pub priority: u8,
    /// The largest information of a frame
    pub max_frame: u16,
    /// For the side that receives this
    pub credits: u8,
}

pub const FLOW_ASKED: u8 = 0xF;
pub const FLOW_AGREED: u8 = 0xE;

/// A control message; `command`: false for its answer
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Parameters(Parameters),
    /// The V.24 signals of a DLC
    ModemStatus {
        dlci: u8,
        signals: u8,
    },
    /// The port's settings (its bytes, 1 or 8 of them); nobody here has one
    PortSettings(Vec<u8>),
    LineStatus {
        dlci: u8,
        status: u8,
    },
    Test(Vec<u8>),
    /// All DLCs may send, or not (without credits only)
    FlowOn,
    FlowOff,
    /// The type byte of a message the other side does not know
    NotSupported(u8),
}

/// [`Message::ModemStatus`]: ready to communicate and to receive, data valid
pub const SIGNALS_READY: u8 = 0x8D;
/// ... and: unable to take frames (without credits only)
pub const SIGNAL_FLOW_OFF: u8 = 0x02;

mod message {
    pub const PARAMETERS: u8 = 0x20;
    pub const MODEM_STATUS: u8 = 0x38;
    pub const PORT_SETTINGS: u8 = 0x24;
    pub const LINE_STATUS: u8 = 0x14;
    pub const TEST: u8 = 0x08;
    pub const FLOW_ON: u8 = 0x28;
    pub const FLOW_OFF: u8 = 0x18;
    pub const NOT_SUPPORTED: u8 = 0x04;
}

/// What a control message's bytes are
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Message {
        command: bool,
        message: Message,
    },
    /// To be answered with [`Message::NotSupported`]: its type byte
    Unknown(u8),
}

impl Message {
    pub fn encode(&self, command: bool) -> Vec<u8> {
        let (kind, value) = match self {
            Message::Parameters(p) => {
                let mut v = vec![p.dlci, p.flow << 4, p.priority, 0];
                v.put_u16_le(p.max_frame);
                v.extend([0, p.credits]);
                (message::PARAMETERS, v)
            }
            Message::ModemStatus { dlci, signals } => (message::MODEM_STATUS, vec![dlci << 2 | 3, *signals]),
            Message::PortSettings(v) => (message::PORT_SETTINGS, v.clone()),
            Message::LineStatus { dlci, status } => (message::LINE_STATUS, vec![dlci << 2 | 3, *status]),
            Message::Test(v) => (message::TEST, v.clone()),
            Message::FlowOn => (message::FLOW_ON, Vec::new()),
            Message::FlowOff => (message::FLOW_OFF, Vec::new()),
            Message::NotSupported(kind) => (message::NOT_SUPPORTED, vec![*kind]),
        };
        let mut p = vec![kind << 2 | u8::from(command) << 1 | 1];
        // Seven bits per byte; the last one has bit 0 set
        let mut len = value.len();
        while len > 0x7F {
            p.put_u8((len as u8) << 1);
            len >>= 7;
        }
        p.put_u8((len as u8) << 1 | 1);
        p.extend(value);
        p
    }

    pub fn parse(data: &[u8]) -> Result<Parsed, ParseError> {
        let mut r = Reader::new(data);
        let head = r.u8()?;
        if head & 1 == 0 {
            return Err(ParseError::Invalid("RFCOMM message type"));
        }
        let mut len = 0;
        for shift in [0, 7, 14] {
            let b = r.u8()?;
            len |= usize::from(b >> 1) << shift;
            if b & 1 == 1 {
                break;
            }
        }
        let value = r.take(len)?;
        let mut v = Reader::new(value);
        let message = match head >> 2 {
            message::PARAMETERS => {
                let (dlci, flow, priority, _timer) = (v.u8()? & 0x3F, v.u8()? >> 4, v.u8()?, v.u8()?);
                let (max_frame, _retransmissions, credits) = (v.u16_le()?, v.u8()?, v.u8()? & 7);
                Message::Parameters(Parameters { dlci, flow, priority, max_frame, credits })
            }
            // A break signal may follow
            message::MODEM_STATUS => Message::ModemStatus { dlci: v.u8()? >> 2, signals: v.u8()? },
            message::PORT_SETTINGS => Message::PortSettings(value.to_vec()),
            message::LINE_STATUS => Message::LineStatus { dlci: v.u8()? >> 2, status: v.u8()? },
            message::TEST => Message::Test(value.to_vec()),
            message::FLOW_ON => Message::FlowOn,
            message::FLOW_OFF => Message::FlowOff,
            message::NOT_SUPPORTED => Message::NotSupported(v.u8()?),
            _ => return Ok(Parsed::Unknown(head)),
        };
        Ok(Parsed::Message { command: head & 2 != 0, message })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_as_on_the_air() {
        // The first exchange of every session
        assert_eq!(Frame::new(true, Kind::Sabm, 0).encode(), [0x03, 0x3F, 0x01, 0x1C]);
        assert_eq!(Frame::new(false, Kind::Ua, 0).encode(), [0x03, 0x73, 0x01, 0xD7]);
        let mut f = Frame::new(true, Kind::Uih, 10);
        assert!(f.cr && !Frame::new(false, Kind::Uih, 10).cr);
        for n in [0, 5, 127, 128, 900] {
            f.data = vec![7; n];
            for credits in [None, Some(9)] {
                f.credits = credits;
                f.poll = credits.is_some();
                let p = f.encode();
                assert_eq!(p.len(), n + 4 + usize::from(n > 127) + usize::from(credits.is_some()));
                assert_eq!(Frame::parse(&p, true), Ok(f.clone()));
            }
        }
    }

    #[test]
    fn broken_frames() {
        let good = Frame::new(true, Kind::Sabm, 4).encode();
        for n in 0..good.len() {
            assert!(Frame::parse(&good[..n], true).is_err());
        }
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x11;
            assert!(Frame::parse(&bad, true).is_err(), "{i}");
        }
        // Credits announced and not there
        assert!(Frame::parse(&[0x2B, 0xFF, 0x01], true).is_err());
    }

    #[test]
    fn messages() {
        let p = Parameters { dlci: 10, flow: FLOW_ASKED, priority: 7, max_frame: 990, credits: 7 };
        assert_eq!(Message::Parameters(p).encode(true), [0x83, 0x11, 0x0A, 0xF0, 0x07, 0x00, 0xDE, 0x03, 0x00, 0x07]);
        let all = [
            Message::Parameters(p),
            Message::ModemStatus { dlci: 10, signals: SIGNALS_READY },
            Message::PortSettings(vec![0x2B]),
            Message::LineStatus { dlci: 10, status: 0 },
            Message::Test(vec![1; 200]),
            Message::FlowOn,
            Message::FlowOff,
            Message::NotSupported(0x43),
        ];
        for message in all {
            for command in [true, false] {
                let bytes = message.encode(command);
                assert_eq!(Message::parse(&bytes), Ok(Parsed::Message { command, message: message.clone() }));
                for n in 0..bytes.len() {
                    assert!(Message::parse(&bytes[..n]).is_err());
                }
            }
        }
        assert_eq!(Message::parse(&[0x43, 0x01]), Ok(Parsed::Unknown(0x43)));
        // Longer than any packet
        assert_eq!(Message::parse(&[0x23, 0xFE, 0xFE, 0xFE, 1]), Err(ParseError::Truncated));
    }
}
