//! The commands and events of Bluetooth LE (Core Vol 4 Part E, 7.8 and
//! 7.7.65): scanning, connections and their encryption.

use super::iso::{BigCreated, CisEstablished, CisRequest, IsoCommand};
use super::{HANDLE_MASK, Role};
use crate::wire::{Put, Reader};
use crate::{BdAddr, ParseError};

pub mod opcode {
    pub const SET_EVENT_MASK: u16 = 0x2001;
    pub const READ_BUFFER_SIZE: u16 = 0x2002;
    pub const READ_LOCAL_FEATURES: u16 = 0x2003;
    pub const SET_SCAN_PARAMETERS: u16 = 0x200B;
    pub const SET_SCAN_ENABLE: u16 = 0x200C;
    pub const CREATE_CONNECTION: u16 = 0x200D;
    pub const CREATE_CONNECTION_CANCEL: u16 = 0x200E;
    pub const CONNECTION_UPDATE: u16 = 0x2013;
    pub const ENABLE_ENCRYPTION: u16 = 0x2019;
    pub const LONG_TERM_KEY_REPLY: u16 = 0x201A;
    pub const LONG_TERM_KEY_NEGATIVE_REPLY: u16 = 0x201B;
    pub const CONNECTION_PARAMETER_REPLY: u16 = 0x2020;
    pub const SET_DATA_LENGTH: u16 = 0x2022;
    pub const SET_PHY: u16 = 0x2032;
    pub const SET_EXTENDED_SCAN_PARAMETERS: u16 = 0x2041;
    pub const SET_EXTENDED_SCAN_ENABLE: u16 = 0x2042;
    pub const EXTENDED_CREATE_CONNECTION: u16 = 0x2043;
    pub const READ_BUFFER_SIZE_V2: u16 = 0x2060;
}

/// An LE device's address: a public one, or a random one that may change
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LeAddr {
    pub random: bool,
    pub addr: BdAddr,
}

impl LeAddr {
    /// Types 2 and 3: an identity the controller resolved
    fn from_wire(kind: u8, addr: BdAddr) -> LeAddr {
        LeAddr { random: kind & 1 != 0, addr }
    }

    pub fn kind(self) -> u8 {
        u8::from(self.random)
    }

    /// A random address that only the holder of the device's identity
    /// resolving key can tell (Core Vol 6 Part B, 1.3.2.2)
    pub fn is_resolvable(self) -> bool {
        self.random && self.addr.0[0] >> 6 == 0b01
    }
}

/// How a link is made and kept. Intervals in 1.25 ms, the timeout in 10 ms,
/// the scan's in 0.625 ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionParams {
    pub interval_min: u16,
    pub interval_max: u16,
    pub latency: u16,
    pub timeout: u16,
}

impl ConnectionParams {
    fn put(&self, p: &mut Vec<u8>) {
        for v in [self.interval_min, self.interval_max, self.latency, self.timeout] {
            p.put_u16_le(v);
        }
        // Connection event length: no wish
        p.put_u16_le(0);
        p.put_u16_le(0);
    }

    /// Within what the specification allows (Core Vol 4 Part E, 7.8.12)
    pub fn is_valid(&self) -> bool {
        let timeout_us = u64::from(self.timeout) * 10_000;
        (6..=3200).contains(&self.interval_min)
            && (self.interval_min..=3200).contains(&self.interval_max)
            && self.latency <= 499
            && (10..=3200).contains(&self.timeout)
            && timeout_us > (1 + u64::from(self.latency)) * u64::from(self.interval_max) * 1250 * 2
    }
}

/// How often, and how much of the time, the radio listens (0.625 ms)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanTiming {
    pub interval: u16,
    pub window: u16,
}

/// A command. The own address is always the public one, and every device is
/// taken (no accept list).
#[derive(Clone, PartialEq, Eq)]
pub enum LeCommand {
    SetEventMask {
        mask: u64,
    },
    ReadBufferSize,
    /// With the buffers for isochronous channels
    ReadBufferSizeV2,
    ReadLocalFeatures,
    /// `active`: asks advertisers for their scan response
    SetScanParameters {
        active: bool,
        timing: ScanTiming,
    },
    SetScanEnable {
        on: bool,
    },
    /// The same on the 1M PHY of a controller with extended advertising
    SetExtendedScanParameters {
        active: bool,
        timing: ScanTiming,
    },
    SetExtendedScanEnable {
        on: bool,
    },
    CreateConnection {
        peer: LeAddr,
        scan: ScanTiming,
        params: ConnectionParams,
    },
    ExtendedCreateConnection {
        peer: LeAddr,
        scan: ScanTiming,
        params: ConnectionParams,
    },
    CreateConnectionCancel,
    ConnectionUpdate {
        handle: u16,
        params: ConnectionParams,
    },
    /// `key` and `rand` most significant octet first
    EnableEncryption {
        handle: u16,
        rand: [u8; 8],
        ediv: u16,
        key: [u8; 16],
    },
    /// The key a central encrypts the link with, most significant octet
    /// first
    LongTermKeyReply {
        handle: u16,
        key: [u8; 16],
    },
    LongTermKeyNegativeReply {
        handle: u16,
    },
    ConnectionParameterReply {
        handle: u16,
        params: ConnectionParams,
    },
    /// Isochronous channels, and the advertising of broadcasts
    Iso(IsoCommand),
}

fn reversed<const N: usize>(mut b: [u8; N]) -> [u8; N] {
    b.reverse();
    b
}

impl LeCommand {
    pub fn opcode(&self) -> u16 {
        match self {
            LeCommand::SetEventMask { .. } => opcode::SET_EVENT_MASK,
            LeCommand::ReadBufferSize => opcode::READ_BUFFER_SIZE,
            LeCommand::ReadBufferSizeV2 => opcode::READ_BUFFER_SIZE_V2,
            LeCommand::ReadLocalFeatures => opcode::READ_LOCAL_FEATURES,
            LeCommand::SetScanParameters { .. } => opcode::SET_SCAN_PARAMETERS,
            LeCommand::SetScanEnable { .. } => opcode::SET_SCAN_ENABLE,
            LeCommand::SetExtendedScanParameters { .. } => opcode::SET_EXTENDED_SCAN_PARAMETERS,
            LeCommand::SetExtendedScanEnable { .. } => opcode::SET_EXTENDED_SCAN_ENABLE,
            LeCommand::CreateConnection { .. } => opcode::CREATE_CONNECTION,
            LeCommand::ExtendedCreateConnection { .. } => opcode::EXTENDED_CREATE_CONNECTION,
            LeCommand::CreateConnectionCancel => opcode::CREATE_CONNECTION_CANCEL,
            LeCommand::ConnectionUpdate { .. } => opcode::CONNECTION_UPDATE,
            LeCommand::EnableEncryption { .. } => opcode::ENABLE_ENCRYPTION,
            LeCommand::LongTermKeyReply { .. } => opcode::LONG_TERM_KEY_REPLY,
            LeCommand::LongTermKeyNegativeReply { .. } => opcode::LONG_TERM_KEY_NEGATIVE_REPLY,
            LeCommand::ConnectionParameterReply { .. } => opcode::CONNECTION_PARAMETER_REPLY,
            LeCommand::Iso(c) => c.opcode(),
        }
    }

    pub(super) fn params(&self, p: &mut Vec<u8>) {
        match self {
            LeCommand::SetEventMask { mask } => p.extend_from_slice(&mask.to_le_bytes()),
            LeCommand::ReadBufferSize
            | LeCommand::ReadBufferSizeV2
            | LeCommand::ReadLocalFeatures
            | LeCommand::CreateConnectionCancel => {}
            LeCommand::SetScanParameters { active, timing } => {
                p.put_u8(u8::from(*active));
                p.put_u16_le(timing.interval);
                p.put_u16_le(timing.window);
                p.extend_from_slice(&[0, 0]);
            }
            // Repeated reports: the signal strength and the data change
            LeCommand::SetScanEnable { on } => p.extend_from_slice(&[u8::from(*on), 0]),
            LeCommand::SetExtendedScanParameters { active, timing } => {
                p.extend_from_slice(&[0, 0, 0x01, u8::from(*active)]);
                p.put_u16_le(timing.interval);
                p.put_u16_le(timing.window);
            }
            // Until it is switched off
            LeCommand::SetExtendedScanEnable { on } => p.extend_from_slice(&[u8::from(*on), 0, 0, 0, 0, 0]),
            LeCommand::CreateConnection { peer, scan, params } => {
                p.put_u16_le(scan.interval);
                p.put_u16_le(scan.window);
                p.put_u8(0);
                p.put_u8(peer.kind());
                p.put_addr(peer.addr);
                p.put_u8(0);
                params.put(p);
            }
            LeCommand::ExtendedCreateConnection { peer, scan, params } => {
                p.extend_from_slice(&[0, 0, peer.kind()]);
                p.put_addr(peer.addr);
                p.put_u8(0x01);
                p.put_u16_le(scan.interval);
                p.put_u16_le(scan.window);
                params.put(p);
            }
            LeCommand::ConnectionUpdate { handle, params } | LeCommand::ConnectionParameterReply { handle, params } => {
                p.put_u16_le(*handle);
                params.put(p);
            }
            LeCommand::EnableEncryption { handle, rand, ediv, key } => {
                p.put_u16_le(*handle);
                p.extend_from_slice(&reversed(*rand));
                p.put_u16_le(*ediv);
                p.extend_from_slice(&reversed(*key));
            }
            LeCommand::LongTermKeyReply { handle, key } => {
                p.put_u16_le(*handle);
                p.extend_from_slice(&reversed(*key));
            }
            LeCommand::LongTermKeyNegativeReply { handle } => p.put_u16_le(*handle),
            LeCommand::Iso(c) => c.params(p),
        }
    }

    pub fn handle(&self) -> Option<u16> {
        match self {
            LeCommand::ConnectionUpdate { handle, .. }
            | LeCommand::EnableEncryption { handle, .. }
            | LeCommand::LongTermKeyReply { handle, .. }
            | LeCommand::LongTermKeyNegativeReply { handle }
            | LeCommand::ConnectionParameterReply { handle, .. } => Some(*handle),
            _ => None,
        }
    }
}

/// What an advertiser sent. `Debug` leaves its data out.
#[derive(Clone, PartialEq, Eq)]
pub struct AdvReport {
    pub addr: LeAddr,
    pub connectable: bool,
    pub scan_response: bool,
    /// Extended data that goes on in the next report
    pub more: bool,
    pub extended: bool,
    /// As the controller gave it
    pub event_type: u16,
    pub primary_phy: u8,
    pub secondary_phy: u8,
    pub rssi: i8,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for AdvReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AdvReport(type 0x{:02X}, {} bytes)", self.event_type, self.data.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeEvent {
    ConnectionComplete {
        status: u8,
        handle: u16,
        role: Role,
        peer: LeAddr,
        interval: u16,
    },
    Reports(Vec<AdvReport>),
    ConnectionUpdate {
        status: u8,
        handle: u16,
        interval: u16,
    },
    /// A central encrypts the link with the key of this name, `rand` most
    /// significant octet first
    LongTermKeyRequest {
        handle: u16,
        rand: [u8; 8],
        ediv: u16,
    },
    ParameterRequest {
        handle: u16,
        params: ConnectionParams,
    },
    CisEstablished(CisEstablished),
    CisRequest(CisRequest),
    BigCreated(BigCreated),
    BigTerminated {
        big_handle: u8,
        reason: u8,
    },
    Other {
        code: u8,
    },
}

impl LeEvent {
    /// The parameters of an LE Meta event
    pub(super) fn parse(p: &mut Reader) -> Result<LeEvent, ParseError> {
        let handle = |p: &mut Reader| p.u16_le().map(|h| h & HANDLE_MASK);
        Ok(match p.u8()? {
            code @ (0x01 | 0x0A | 0x29) => {
                let (status, handle, role) = (p.u8()?, handle(p)?, Role::from_wire(p.u8()?));
                let kind = p.u8()?;
                let peer = LeAddr::from_wire(kind, p.addr()?);
                if code != 0x01 {
                    // Resolvable addresses in use, ours and the device's
                    p.take(12)?;
                }
                LeEvent::ConnectionComplete { status, handle, role, peer, interval: p.u16_le()? }
            }
            0x02 => {
                let n = p.u8()?;
                let mut reports = Vec::with_capacity(n.min(16).into());
                for _ in 0..n {
                    reports.push(legacy_report(p)?);
                }
                LeEvent::Reports(reports)
            }
            0x0D => {
                let n = p.u8()?;
                let mut reports = Vec::with_capacity(n.min(16).into());
                for _ in 0..n {
                    reports.push(extended_report(p)?);
                }
                LeEvent::Reports(reports)
            }
            0x03 => LeEvent::ConnectionUpdate { status: p.u8()?, handle: handle(p)?, interval: p.u16_le()? },
            0x05 => LeEvent::LongTermKeyRequest { handle: handle(p)?, rand: reversed(p.array()?), ediv: p.u16_le()? },
            0x06 => LeEvent::ParameterRequest {
                handle: handle(p)?,
                params: ConnectionParams {
                    interval_min: p.u16_le()?,
                    interval_max: p.u16_le()?,
                    latency: p.u16_le()?,
                    timeout: p.u16_le()?,
                },
            },
            0x19 | 0x2A => LeEvent::CisEstablished(CisEstablished::parse(p)?),
            0x1A => LeEvent::CisRequest(CisRequest::parse(p)?),
            0x1B => LeEvent::BigCreated(BigCreated::parse(p)?),
            0x1C => LeEvent::BigTerminated { big_handle: p.u8()?, reason: p.u8()? },
            code => LeEvent::Other { code },
        })
    }
}

fn legacy_report(p: &mut Reader) -> Result<AdvReport, ParseError> {
    let (event_type, kind) = (p.u8()?, p.u8()?);
    let addr = LeAddr::from_wire(kind, p.addr()?);
    let len = p.u8()?;
    let data = p.take(len.into())?.to_vec();
    Ok(AdvReport {
        addr,
        connectable: event_type <= 1,
        scan_response: event_type == 4,
        more: false,
        extended: false,
        event_type: event_type.into(),
        primary_phy: 1,
        secondary_phy: 0,
        rssi: p.u8()?.cast_signed(),
        data,
    })
}

fn extended_report(p: &mut Reader) -> Result<AdvReport, ParseError> {
    let (event_type, kind) = (p.u16_le()?, p.u8()?);
    let addr = LeAddr::from_wire(kind, p.addr()?);
    let (primary_phy, secondary_phy) = (p.u8()?, p.u8()?);
    // Set, transmit power
    p.take(2)?;
    let rssi = p.u8()?.cast_signed();
    // Periodic interval, the address the advertisement is directed to
    p.take(2 + 7)?;
    let len = p.u8()?;
    Ok(AdvReport {
        addr,
        connectable: event_type & 0x01 != 0,
        scan_response: event_type & 0x08 != 0,
        more: event_type >> 5 & 0x03 == 0x01,
        extended: true,
        event_type,
        primary_phy,
        secondary_phy,
        rssi,
        data: p.take(len.into())?.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Command, Event};
    use super::*;

    const PEER: LeAddr = LeAddr { random: true, addr: BdAddr([0xC3, 0x5A, 0x11, 0x22, 0x33, 0x44]) };
    const WIRE: [u8; 6] = [0x44, 0x33, 0x22, 0x11, 0x5A, 0xC3];
    const PARAMS: ConnectionParams = ConnectionParams { interval_min: 8, interval_max: 24, latency: 0, timeout: 500 };
    const SCAN: ScanTiming = ScanTiming { interval: 0x60, window: 0x30 };

    fn encoded(c: LeCommand) -> Vec<u8> {
        Command::Le(c).encode()
    }

    fn event(body: &[&[u8]]) -> LeEvent {
        let body = body.concat();
        match Event::parse(&[&[0x3E, body.len() as u8][..], &body].concat()) {
            Ok(Event::Le(e)) => e,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn scanning_commands() {
        assert_eq!(
            encoded(LeCommand::SetScanParameters { active: true, timing: SCAN }),
            [0x0B, 0x20, 7, 1, 0x60, 0, 0x30, 0, 0, 0]
        );
        assert_eq!(encoded(LeCommand::SetScanEnable { on: true }), [0x0C, 0x20, 2, 1, 0]);
        assert_eq!(
            encoded(LeCommand::SetExtendedScanParameters { active: true, timing: SCAN }),
            [0x41, 0x20, 8, 0, 0, 1, 1, 0x60, 0, 0x30, 0]
        );
        assert_eq!(encoded(LeCommand::SetExtendedScanEnable { on: false }), [0x42, 0x20, 6, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn connection_commands() {
        let tail = [8, 0, 24, 0, 0, 0, 0xF4, 1, 0, 0, 0, 0];
        let c = encoded(LeCommand::CreateConnection { peer: PEER, scan: SCAN, params: PARAMS });
        assert_eq!(c, [&[0x0D, 0x20, 25, 0x60, 0, 0x30, 0, 0, 1][..], &WIRE, &[0], &tail].concat());
        let c = encoded(LeCommand::ExtendedCreateConnection { peer: PEER, scan: SCAN, params: PARAMS });
        assert_eq!(c, [&[0x43, 0x20, 26, 0, 0, 1][..], &WIRE, &[1, 0x60, 0, 0x30, 0], &tail].concat());
        let c = encoded(LeCommand::ConnectionUpdate { handle: 0x40, params: PARAMS });
        assert_eq!(c, [&[0x13, 0x20, 14, 0x40, 0][..], &tail].concat());
    }

    #[test]
    fn a_key_goes_out_least_significant_octet_first_and_not_into_the_log() {
        let mut key = [0; 16];
        key[0] = 0xAA;
        let c = LeCommand::EnableEncryption { handle: 1, rand: [1, 2, 3, 4, 5, 6, 7, 8], ediv: 0x1234, key };
        let p = encoded(c.clone());
        assert_eq!(p[..15], [0x19, 0x20, 28, 1, 0, 8, 7, 6, 5, 4, 3, 2, 1, 0x34, 0x12]);
        assert_eq!((p.len(), p[30]), (31, 0xAA));
        assert_eq!(format!("{:?}", Command::Le(c)), "Command(0x2019)");
    }

    #[test]
    fn both_forms_of_a_new_connection() {
        let up = LeEvent::ConnectionComplete { status: 0, handle: 0x40, role: Role::Central, peer: PEER, interval: 24 };
        assert_eq!(event(&[&[0x01, 0, 0x40, 0, 0, 1], &WIRE, &[24, 0, 0, 0, 0xF4, 1, 0]]), up);
        assert_eq!(event(&[&[0x0A, 0, 0x40, 0, 0, 1], &WIRE, &[0; 12], &[24, 0, 0, 0, 0xF4, 1, 0]]), up);
    }

    #[test]
    fn reports_old_and_extended() {
        let LeEvent::Reports(r) = event(&[&[0x02, 2, 0, 1], &WIRE, &[2, 1, 6, 0xC4, 4, 1], &WIRE, &[0, 0xC5]]) else {
            panic!()
        };
        assert_eq!((r[0].addr, r[0].connectable, r[0].rssi, &r[0].data[..]), (PEER, true, -60, &[1, 6][..]));
        assert!(r[1].scan_response && !r[1].connectable && r[1].data.is_empty());
        let head = [1, 1, 0xFF, 0x7F, 0xC4, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let LeEvent::Reports(r) = event(&[&[0x0D, 1, 0x21, 0, 1], &WIRE, &head, &[1, 9]]) else { panic!() };
        assert!(r[0].connectable && r[0].more && r[0].extended && !r[0].scan_response);
        assert_eq!((r[0].rssi, &r[0].data[..]), (-60, &[9][..]));
        assert_eq!(format!("{:?}", r[0]), "AdvReport(type 0x21, 1 bytes)");
    }

    #[test]
    fn requests_of_a_device() {
        let request = LeEvent::LongTermKeyRequest { handle: 0x40, rand: [8, 7, 6, 5, 4, 3, 2, 1], ediv: 0x0A09 };
        assert_eq!(event(&[&[0x05, 0x40, 0], &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]]), request);
        assert_eq!(
            event(&[&[0x06, 0x40, 0, 8, 0, 24, 0, 0, 0, 0xF4, 1]]),
            LeEvent::ParameterRequest { handle: 0x40, params: PARAMS }
        );
        assert_eq!(event(&[&[0x55]]), LeEvent::Other { code: 0x55 });
    }

    #[test]
    fn any_event_cut_short_or_full_of_rubbish_is_no_panic() {
        for code in 0..=0x40u8 {
            for fill in [0, 1, 0xFF] {
                for len in 1..=255usize {
                    let mut p = vec![0x3E, len as u8, code];
                    p.resize(2 + len, fill);
                    let _ = Event::parse(&p);
                }
            }
        }
    }

    #[test]
    fn parameters_a_link_can_have() {
        assert!(PARAMS.is_valid());
        for wrong in [
            ConnectionParams { interval_min: 5, ..PARAMS },
            ConnectionParams { interval_min: 25, ..PARAMS },
            ConnectionParams { interval_max: 3201, ..PARAMS },
            ConnectionParams { latency: 500, ..PARAMS },
            ConnectionParams { timeout: 3201, ..PARAMS },
            // Shorter than two intervals with the latency
            ConnectionParams { latency: 99, timeout: 500, ..PARAMS },
        ] {
            assert!(!wrong.is_valid(), "{wrong:?}");
        }
    }

    #[test]
    fn kinds_of_addresses() {
        let random = |first| LeAddr { random: true, addr: BdAddr([first, 0, 0, 0, 0, 0]) };
        assert!(random(0x4F).is_resolvable());
        assert!(!random(0xC3).is_resolvable() && !random(0x01).is_resolvable());
        assert!(!LeAddr { random: false, ..random(0x4F) }.is_resolvable());
    }
}
