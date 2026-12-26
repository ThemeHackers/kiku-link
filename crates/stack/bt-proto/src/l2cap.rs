//! L2CAP on BR/EDR (Core Vol 3 Part A): basic frames (3.1), signaling
//! commands (4) and configuration options (5)

use crate::ParseError;
use crate::wire::{Put, Reader};

/// Length and channel ID in front of every frame
pub const HEADER_SIZE: usize = 4;
/// The channel of the signaling commands
pub const CID_SIGNALING: u16 = 0x0001;
/// The first channel ID given out dynamically
pub const CID_DYNAMIC_FIRST: u16 = 0x0040;
/// Every device takes frames of this size on a dynamic channel
pub const MIN_MTU: u16 = 48;
/// The MTU of a channel whose configuration names none
pub const DEFAULT_MTU: u16 = 672;

pub mod psm {
    pub const SDP: u16 = 0x0001;
    pub const RFCOMM: u16 = 0x0003;
    pub const HID_CONTROL: u16 = 0x0011;
    pub const HID_INTERRUPT: u16 = 0x0013;
    pub const AVCTP: u16 = 0x0017;
    pub const AVDTP: u16 = 0x0019;
}

/// A basic frame: its header and `payload` (at most 65535 bytes)
pub fn frame(cid: u16, payload: &[u8]) -> Vec<u8> {
    let payload = &payload[..payload.len().min(u16::MAX.into())];
    let mut p = Vec::with_capacity(HEADER_SIZE + payload.len());
    p.put_u16_le(payload.len() as u16);
    p.put_u16_le(cid);
    p.extend_from_slice(payload);
    p
}

/// Channel ID and payload of a whole frame
pub fn parse_frame(frame: &[u8]) -> Result<(u16, &[u8]), ParseError> {
    let mut r = Reader::new(frame);
    let len = r.u16_le()?;
    let cid = r.u16_le()?;
    let payload = r.take(len.into())?;
    if r.is_empty() { Ok((cid, payload)) } else { Err(ParseError::Invalid("frame length")) }
}

/// Connection Response results
pub mod connection_result {
    pub const SUCCESS: u16 = 0x0000;
    pub const PENDING: u16 = 0x0001;
    pub const PSM_NOT_SUPPORTED: u16 = 0x0002;
    pub const SECURITY_BLOCK: u16 = 0x0003;
    pub const NO_RESOURCES: u16 = 0x0004;
    pub const INVALID_SOURCE_CID: u16 = 0x0006;
    pub const SOURCE_CID_IN_USE: u16 = 0x0007;
}

/// Configuration Response results
pub mod config_result {
    pub const SUCCESS: u16 = 0x0000;
    pub const UNACCEPTABLE: u16 = 0x0001;
    pub const REJECTED: u16 = 0x0002;
    pub const UNKNOWN_OPTIONS: u16 = 0x0003;
    pub const PENDING: u16 = 0x0004;
}

/// Command Reject reasons
pub mod reject_reason {
    pub const NOT_UNDERSTOOD: u16 = 0x0000;
    pub const MTU_EXCEEDED: u16 = 0x0001;
    pub const INVALID_CID: u16 = 0x0002;
}

/// Information Request types and results
pub mod information {
    pub const CONNECTIONLESS_MTU: u16 = 0x0001;
    pub const EXTENDED_FEATURES: u16 = 0x0002;
    pub const FIXED_CHANNELS: u16 = 0x0003;
    pub const SUCCESS: u16 = 0x0000;
    pub const NOT_SUPPORTED: u16 = 0x0001;
}

/// The continuation flag of a Configuration Request or Response
pub const CONFIG_CONTINUATION: u16 = 0x0001;

/// A signaling command, without its identifier
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    CommandReject { reason: u16, data: Vec<u8> },
    ConnectionRequest { psm: u16, scid: u16 },
    ConnectionResponse { dcid: u16, scid: u16, result: u16, status: u16 },
    ConfigureRequest { dcid: u16, flags: u16, options: Vec<u8> },
    ConfigureResponse { scid: u16, flags: u16, result: u16, options: Vec<u8> },
    DisconnectionRequest { dcid: u16, scid: u16 },
    DisconnectionResponse { dcid: u16, scid: u16 },
    EchoRequest { data: Vec<u8> },
    EchoResponse { data: Vec<u8> },
    InformationRequest { kind: u16 },
    InformationResponse { kind: u16, result: u16, data: Vec<u8> },
}

/// What a signaling frame holds, one command after the other
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Signal {
        id: u8,
        signal: Signal,
    },
    /// Not a command known here, or cut short inside: to be rejected as
    /// not understood
    Unknown {
        id: u8,
        code: u8,
    },
}

impl Signal {
    fn code(&self) -> u8 {
        match self {
            Signal::CommandReject { .. } => 0x01,
            Signal::ConnectionRequest { .. } => 0x02,
            Signal::ConnectionResponse { .. } => 0x03,
            Signal::ConfigureRequest { .. } => 0x04,
            Signal::ConfigureResponse { .. } => 0x05,
            Signal::DisconnectionRequest { .. } => 0x06,
            Signal::DisconnectionResponse { .. } => 0x07,
            Signal::EchoRequest { .. } => 0x08,
            Signal::EchoResponse { .. } => 0x09,
            Signal::InformationRequest { .. } => 0x0A,
            Signal::InformationResponse { .. } => 0x0B,
        }
    }

    /// The command as the payload of a signaling frame
    pub fn encode(&self, id: u8) -> Vec<u8> {
        let mut p = vec![self.code(), id, 0, 0];
        match self {
            Signal::CommandReject { reason, data } => {
                p.put_u16_le(*reason);
                p.extend_from_slice(data);
            }
            Signal::ConnectionRequest { psm, scid } => {
                p.put_u16_le(*psm);
                p.put_u16_le(*scid);
            }
            Signal::ConnectionResponse { dcid, scid, result, status } => {
                for v in [dcid, scid, result, status] {
                    p.put_u16_le(*v);
                }
            }
            Signal::ConfigureRequest { dcid, flags, options } => {
                p.put_u16_le(*dcid);
                p.put_u16_le(*flags);
                p.extend_from_slice(options);
            }
            Signal::ConfigureResponse { scid, flags, result, options } => {
                for v in [scid, flags, result] {
                    p.put_u16_le(*v);
                }
                p.extend_from_slice(options);
            }
            Signal::DisconnectionRequest { dcid, scid } | Signal::DisconnectionResponse { dcid, scid } => {
                p.put_u16_le(*dcid);
                p.put_u16_le(*scid);
            }
            Signal::EchoRequest { data } | Signal::EchoResponse { data } => p.extend_from_slice(data),
            Signal::InformationRequest { kind } => p.put_u16_le(*kind),
            Signal::InformationResponse { kind, result, data } => {
                p.put_u16_le(*kind);
                p.put_u16_le(*result);
                p.extend_from_slice(data);
            }
        }
        let [l0, l1] = ((p.len() - 4) as u16).to_le_bytes();
        (p[2], p[3]) = (l0, l1);
        p
    }

    fn parse(code: u8, data: &[u8]) -> Result<Signal, ParseError> {
        let mut r = Reader::new(data);
        Ok(match code {
            0x01 => Signal::CommandReject { reason: r.u16_le()?, data: r.rest().to_vec() },
            0x02 => Signal::ConnectionRequest { psm: r.u16_le()?, scid: r.u16_le()? },
            0x03 => Signal::ConnectionResponse {
                dcid: r.u16_le()?,
                scid: r.u16_le()?,
                result: r.u16_le()?,
                status: r.u16_le()?,
            },
            0x04 => Signal::ConfigureRequest { dcid: r.u16_le()?, flags: r.u16_le()?, options: r.rest().to_vec() },
            0x05 => Signal::ConfigureResponse {
                scid: r.u16_le()?,
                flags: r.u16_le()?,
                result: r.u16_le()?,
                options: r.rest().to_vec(),
            },
            0x06 => Signal::DisconnectionRequest { dcid: r.u16_le()?, scid: r.u16_le()? },
            0x07 => Signal::DisconnectionResponse { dcid: r.u16_le()?, scid: r.u16_le()? },
            0x08 => Signal::EchoRequest { data: r.rest().to_vec() },
            0x09 => Signal::EchoResponse { data: r.rest().to_vec() },
            0x0A => Signal::InformationRequest { kind: r.u16_le()? },
            0x0B => Signal::InformationResponse { kind: r.u16_le()?, result: r.u16_le()?, data: r.rest().to_vec() },
            _ => return Err(ParseError::Invalid("signaling command")),
        })
    }
}

/// The commands of a signaling frame's payload. A command whose length goes
/// beyond the frame ends the list.
pub fn parse_signals(payload: &[u8]) -> Vec<Parsed> {
    let mut r = Reader::new(payload);
    let mut out = Vec::new();
    while let (Ok(code), Ok(id), Ok(len)) = (r.u8(), r.u8(), r.u16_le()) {
        let Ok(data) = r.take(len.into()) else {
            out.push(Parsed::Unknown { id, code });
            break;
        };
        out.push(match Signal::parse(code, data) {
            Ok(signal) => Parsed::Signal { id, signal },
            Err(_) => Parsed::Unknown { id, code },
        });
    }
    out
}

/// A configuration option (Core Vol 3 Part A, 5)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigOption {
    Mtu(u16),
    /// In ms; 0xFFFF: never flushed
    FlushTimeout(u16),
    /// Quality of Service: the service type (0 none, 1 best effort, 2
    /// guaranteed) and the option as it came
    Qos {
        service: u8,
        data: Vec<u8>,
    },
    /// Retransmission and flow control: the mode (0: basic) and the option
    /// as it came
    Retransmission {
        mode: u8,
        data: Vec<u8>,
    },
    Fcs(u8),
    /// Unknown here; bit 7 of the type: a hint, which may be ignored
    Other {
        kind: u8,
        data: Vec<u8>,
    },
}

impl ConfigOption {
    pub fn encode(&self, p: &mut Vec<u8>) {
        let (kind, data) = match self {
            ConfigOption::Mtu(v) => (0x01, v.to_le_bytes().to_vec()),
            ConfigOption::FlushTimeout(v) => (0x02, v.to_le_bytes().to_vec()),
            ConfigOption::Qos { data, .. } => (0x03, data.clone()),
            ConfigOption::Retransmission { data, .. } => (0x04, data.clone()),
            ConfigOption::Fcs(v) => (0x05, vec![*v]),
            ConfigOption::Other { kind, data } => (*kind, data.clone()),
        };
        p.put_u8(kind);
        p.put_u8(data.len() as u8);
        p.extend_from_slice(&data);
    }

    /// The options of a Configuration Request or Response
    pub fn parse_all(data: &[u8]) -> Result<Vec<ConfigOption>, ParseError> {
        let mut r = Reader::new(data);
        let mut out = Vec::new();
        while !r.is_empty() {
            let kind = r.u8()?;
            let len = r.u8()?;
            let data = r.take(len.into())?;
            let mut d = Reader::new(data);
            // Known options, also when marked as hints
            out.push(match kind & 0x7F {
                0x01 => ConfigOption::Mtu(d.u16_le()?),
                0x02 => ConfigOption::FlushTimeout(d.u16_le()?),
                0x03 => {
                    d.u8()?;
                    ConfigOption::Qos { service: d.u8()?, data: data.to_vec() }
                }
                0x04 => ConfigOption::Retransmission { mode: d.u8()?, data: data.to_vec() },
                0x05 => ConfigOption::Fcs(d.u8()?),
                _ => ConfigOption::Other { kind, data: data.to_vec() },
            });
        }
        Ok(out)
    }

    pub fn encode_all(options: &[ConfigOption]) -> Vec<u8> {
        let mut p = Vec::new();
        for o in options {
            o.encode(&mut p);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        assert_eq!(frame(0x0040, &[1, 2, 3]), [3, 0, 0x40, 0, 1, 2, 3]);
        assert_eq!(parse_frame(&[3, 0, 0x40, 0, 1, 2, 3]), Ok((0x40, &[1, 2, 3][..])));
        assert_eq!(parse_frame(&[3, 0, 0x40, 0, 1, 2]), Err(ParseError::Truncated));
        assert!(parse_frame(&[1, 0, 0x40, 0, 1, 2]).is_err());
    }

    #[test]
    fn signals_byte_by_byte() {
        let cases: Vec<(Signal, Vec<u8>)> = vec![
            (Signal::ConnectionRequest { psm: 0x19, scid: 0x41 }, vec![0x02, 7, 4, 0, 0x19, 0, 0x41, 0]),
            (
                Signal::ConnectionResponse { dcid: 0x50, scid: 0x41, result: 1, status: 2 },
                vec![0x03, 7, 8, 0, 0x50, 0, 0x41, 0, 1, 0, 2, 0],
            ),
            (
                Signal::ConfigureRequest { dcid: 0x50, flags: 0, options: vec![1, 2, 0xA0, 2] },
                vec![0x04, 7, 8, 0, 0x50, 0, 0, 0, 1, 2, 0xA0, 2],
            ),
            (
                Signal::ConfigureResponse { scid: 0x50, flags: 0, result: 0, options: vec![] },
                vec![0x05, 7, 6, 0, 0x50, 0, 0, 0, 0, 0],
            ),
            (Signal::DisconnectionRequest { dcid: 0x50, scid: 0x41 }, vec![0x06, 7, 4, 0, 0x50, 0, 0x41, 0]),
            (Signal::DisconnectionResponse { dcid: 0x50, scid: 0x41 }, vec![0x07, 7, 4, 0, 0x50, 0, 0x41, 0]),
            (Signal::EchoRequest { data: vec![9] }, vec![0x08, 7, 1, 0, 9]),
            (Signal::EchoResponse { data: vec![] }, vec![0x09, 7, 0, 0]),
            (Signal::InformationRequest { kind: 2 }, vec![0x0A, 7, 2, 0, 2, 0]),
            (
                Signal::InformationResponse { kind: 2, result: 0, data: vec![0x80, 0, 0, 0] },
                vec![0x0B, 7, 8, 0, 2, 0, 0, 0, 0x80, 0, 0, 0],
            ),
            (Signal::CommandReject { reason: 0, data: vec![] }, vec![0x01, 7, 2, 0, 0, 0]),
        ];
        for (signal, bytes) in cases {
            assert_eq!(signal.encode(7), bytes, "{signal:?}");
            assert_eq!(parse_signals(&bytes), [Parsed::Signal { id: 7, signal: signal.clone() }]);
            // Cut short, whatever the length field says
            for n in 0..bytes.len() {
                assert!(!parse_signals(&bytes[..n]).contains(&Parsed::Signal { id: 7, signal: signal.clone() }));
            }
        }
    }

    #[test]
    fn several_commands_in_one_frame_and_an_unknown_one() {
        let mut p = Signal::EchoRequest { data: vec![1, 2] }.encode(1);
        p.extend_from_slice(&[0x7E, 2, 1, 0, 0]);
        p.extend(Signal::InformationRequest { kind: 3 }.encode(3));
        assert_eq!(
            parse_signals(&p),
            [
                Parsed::Signal { id: 1, signal: Signal::EchoRequest { data: vec![1, 2] } },
                Parsed::Unknown { id: 2, code: 0x7E },
                Parsed::Signal { id: 3, signal: Signal::InformationRequest { kind: 3 } },
            ]
        );
    }

    #[test]
    fn options_both_ways() {
        let options = [
            ConfigOption::Mtu(672),
            ConfigOption::FlushTimeout(100),
            ConfigOption::Retransmission { mode: 0, data: vec![0; 9] },
            ConfigOption::Fcs(1),
            ConfigOption::Other { kind: 0x60, data: vec![1] },
        ];
        let bytes = ConfigOption::encode_all(&options);
        assert_eq!(&bytes[..8], [1, 2, 0xA0, 2, 2, 2, 100, 0]);
        assert_eq!(ConfigOption::parse_all(&bytes).unwrap(), options);
        assert_eq!(ConfigOption::parse_all(&bytes[..bytes.len() - 1]), Err(ParseError::Truncated));
        assert_eq!(ConfigOption::parse_all(&[0x81, 2, 48, 0]).unwrap(), [ConfigOption::Mtu(48)]);
        assert_eq!(ConfigOption::parse_all(&[1, 1, 48]), Err(ParseError::Truncated));
    }
}
