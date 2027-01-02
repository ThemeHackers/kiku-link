//! Isochronous channels (Core Vol 4 Part E, 5.4.5, 7.8.96 and following):
//! the commands for connected and broadcast streams, the advertising a
//! broadcast is found by, and the data packets.

use super::HANDLE_MASK;
use crate::wire::{Put, Reader};
use crate::{BdAddr, ParseError};

pub mod opcode {
    pub const SET_ADVERTISING_SET_RANDOM_ADDRESS: u16 = 0x2035;
    pub const SET_EXTENDED_ADVERTISING_PARAMETERS: u16 = 0x2036;
    pub const SET_EXTENDED_ADVERTISING_DATA: u16 = 0x2037;
    pub const SET_EXTENDED_ADVERTISING_ENABLE: u16 = 0x2039;
    pub const REMOVE_ADVERTISING_SET: u16 = 0x203C;
    pub const SET_PERIODIC_ADVERTISING_PARAMETERS: u16 = 0x203E;
    pub const SET_PERIODIC_ADVERTISING_DATA: u16 = 0x203F;
    pub const SET_PERIODIC_ADVERTISING_ENABLE: u16 = 0x2040;
    pub const READ_ISO_TX_SYNC: u16 = 0x2061;
    pub const SET_CIG_PARAMETERS: u16 = 0x2062;
    pub const SET_CIG_PARAMETERS_TEST: u16 = 0x2063;
    pub const CREATE_CIS: u16 = 0x2064;
    pub const REMOVE_CIG: u16 = 0x2065;
    pub const ACCEPT_CIS_REQUEST: u16 = 0x2066;
    pub const REJECT_CIS_REQUEST: u16 = 0x2067;
    pub const CREATE_BIG: u16 = 0x2068;
    pub const TERMINATE_BIG: u16 = 0x206A;
    pub const SETUP_ISO_DATA_PATH: u16 = 0x206E;
    pub const SET_HOST_FEATURE: u16 = 0x2074;
    pub const READ_ISO_LINK_QUALITY: u16 = 0x2075;
}

/// The bit of LE Set Host Feature: this side uses connected isochronous
/// streams
pub const HOST_FEATURE_CONNECTED_STREAMS: u8 = 32;

/// The most data one advertising command carries
const ADVERTISING_PART: usize = 251;
const PERIODIC_PART: usize = 252;

/// The way of a stream, seen from the central
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// From this side's data path into the air
    Input,
    /// From the air
    Output,
}

/// One stream of a group. Lengths in bytes, PHYs as bits (1: 1M, 2: 2M).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CisParams {
    pub cis_id: u8,
    pub max_sdu_c_to_p: u16,
    pub max_sdu_p_to_c: u16,
    pub phy_c_to_p: u8,
    pub phy_p_to_c: u8,
    pub rtn_c_to_p: u8,
    pub rtn_p_to_c: u8,
}

/// A group of connected streams. SDU intervals in us, latencies in ms.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CigParams {
    pub cig_id: u8,
    pub sdu_interval_c_to_p: u32,
    pub sdu_interval_p_to_c: u32,
    pub worst_case_sca: u8,
    /// 0: one stream after the other, 1: interleaved
    pub packing: u8,
    pub framing: u8,
    pub max_transport_latency_c_to_p: u16,
    pub max_transport_latency_p_to_c: u16,
    pub cis: Vec<CisParams>,
    /// Subevents and flush timeout to the device set by hand (LE Set CIG
    /// Parameters Test); 0: 2 and 1. Both 0: the controller chooses.
    pub test_nse: u8,
    pub test_ft: u8,
}

impl CigParams {
    fn is_test(&self) -> bool {
        self.test_nse != 0 || self.test_ft != 0
    }

    fn put(&self, p: &mut Vec<u8>) {
        p.put_u8(self.cig_id);
        p.put_u24_le(self.sdu_interval_c_to_p);
        p.put_u24_le(self.sdu_interval_p_to_c);
        if self.is_test() {
            p.put_u8(self.test_ft.max(1));
            p.put_u8(1);
            // One SDU per ISO interval, in 1.25 ms
            p.put_u16_le((self.sdu_interval_c_to_p / 1250).max(4) as u16);
            p.extend_from_slice(&[self.worst_case_sca, self.packing, self.framing]);
        } else {
            p.extend_from_slice(&[self.worst_case_sca, self.packing, self.framing]);
            p.put_u16_le(self.max_transport_latency_c_to_p);
            p.put_u16_le(self.max_transport_latency_p_to_c);
        }
        p.put_u8(self.cis.len() as u8);
        for c in &self.cis {
            p.put_u8(c.cis_id);
            if self.is_test() {
                p.put_u8(if self.test_nse == 0 { 2 } else { self.test_nse });
            }
            p.put_u16_le(c.max_sdu_c_to_p);
            p.put_u16_le(c.max_sdu_p_to_c);
            if self.is_test() {
                p.put_u16_le(c.max_sdu_c_to_p);
                p.put_u16_le(c.max_sdu_p_to_c);
            }
            p.extend_from_slice(&[c.phy_c_to_p, c.phy_p_to_c]);
            if self.is_test() {
                p.extend_from_slice(&[u8::from(c.max_sdu_c_to_p > 0), u8::from(c.max_sdu_p_to_c > 0)]);
            } else {
                p.extend_from_slice(&[c.rtn_c_to_p, c.rtn_p_to_c]);
            }
        }
    }
}

/// A group of broadcast streams on a periodic advertising train
#[derive(Clone, PartialEq, Eq, Default)]
pub struct BigParams {
    /// Also its advertising set
    pub big_handle: u8,
    pub num_bis: u8,
    pub sdu_interval_us: u32,
    pub max_sdu: u16,
    pub max_transport_latency_ms: u16,
    pub rtn: u8,
    pub phy: u8,
    pub packing: u8,
    pub framing: u8,
    /// The Broadcast_Code of an encrypted one. The controller derives the
    /// session key from it.
    pub code: Option<[u8; 16]>,
}

/// Without the code
impl std::fmt::Debug for BigParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BigParams({}, {} BIS, encrypted {})", self.big_handle, self.num_bis, self.code.is_some())
    }
}

/// The part of advertising data one command carries
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// 0: in between, 1: the first, 2: the last, 3: all of it
    pub operation: u8,
    pub data: Vec<u8>,
}

/// Advertising data cut into what one command takes
fn parts(data: &[u8], size: usize) -> Vec<Part> {
    if data.len() <= size {
        return vec![Part { operation: 3, data: data.to_vec() }];
    }
    let last = data.len().div_ceil(size) - 1;
    let operation = |i| match i {
        0 => 1,
        i if i == last => 2,
        _ => 0,
    };
    data.chunks(size).enumerate().map(|(i, d)| Part { operation: operation(i), data: d.to_vec() }).collect()
}

pub fn advertising_parts(data: &[u8]) -> Vec<Part> {
    parts(data, ADVERTISING_PART)
}

pub fn periodic_parts(data: &[u8]) -> Vec<Part> {
    parts(data, PERIODIC_PART)
}

#[derive(Clone, PartialEq, Eq)]
pub enum IsoCommand {
    /// `bit` of the features tells devices that this side uses it
    SetHostFeature {
        bit: u8,
    },
    SetCigParameters(CigParams),
    /// (stream, LE link) handles
    CreateCis {
        streams: Vec<(u16, u16)>,
    },
    RemoveCig {
        cig_id: u8,
    },
    /// Takes the stream a central asked for ([`CisRequest`])
    AcceptCis {
        handle: u16,
    },
    RejectCis {
        handle: u16,
        reason: u8,
    },
    CreateBig(BigParams),
    TerminateBig {
        big_handle: u8,
    },
    /// Over HCI, coded by the host
    SetupDataPath {
        handle: u16,
        direction: Direction,
    },
    ReadTxSync {
        handle: u16,
    },
    ReadLinkQuality {
        handle: u16,
    },
    SetAdvertisingAddress {
        set: u8,
        addr: BdAddr,
    },
    /// Never scannable. `connectable`: on the 1M PHY alone; else, for a
    /// broadcast, on 1M and then 2M. `interval` in 0.625 ms.
    SetAdvertisingParameters {
        set: u8,
        sid: u8,
        interval: (u16, u16),
        random: bool,
        connectable: bool,
    },
    SetAdvertisingData {
        set: u8,
        part: Part,
    },
    SetAdvertisingEnable {
        set: u8,
        on: bool,
    },
    RemoveAdvertisingSet {
        set: u8,
    },
    /// `interval` in 1.25 ms
    SetPeriodicParameters {
        set: u8,
        interval: (u16, u16),
    },
    SetPeriodicData {
        set: u8,
        part: Part,
    },
    SetPeriodicEnable {
        set: u8,
        on: bool,
    },
}

impl IsoCommand {
    pub fn opcode(&self) -> u16 {
        match self {
            IsoCommand::SetHostFeature { .. } => opcode::SET_HOST_FEATURE,
            IsoCommand::SetCigParameters(p) if p.is_test() => opcode::SET_CIG_PARAMETERS_TEST,
            IsoCommand::SetCigParameters(_) => opcode::SET_CIG_PARAMETERS,
            IsoCommand::CreateCis { .. } => opcode::CREATE_CIS,
            IsoCommand::RemoveCig { .. } => opcode::REMOVE_CIG,
            IsoCommand::AcceptCis { .. } => opcode::ACCEPT_CIS_REQUEST,
            IsoCommand::RejectCis { .. } => opcode::REJECT_CIS_REQUEST,
            IsoCommand::CreateBig(_) => opcode::CREATE_BIG,
            IsoCommand::TerminateBig { .. } => opcode::TERMINATE_BIG,
            IsoCommand::SetupDataPath { .. } => opcode::SETUP_ISO_DATA_PATH,
            IsoCommand::ReadTxSync { .. } => opcode::READ_ISO_TX_SYNC,
            IsoCommand::ReadLinkQuality { .. } => opcode::READ_ISO_LINK_QUALITY,
            IsoCommand::SetAdvertisingAddress { .. } => opcode::SET_ADVERTISING_SET_RANDOM_ADDRESS,
            IsoCommand::SetAdvertisingParameters { .. } => opcode::SET_EXTENDED_ADVERTISING_PARAMETERS,
            IsoCommand::SetAdvertisingData { .. } => opcode::SET_EXTENDED_ADVERTISING_DATA,
            IsoCommand::SetAdvertisingEnable { .. } => opcode::SET_EXTENDED_ADVERTISING_ENABLE,
            IsoCommand::RemoveAdvertisingSet { .. } => opcode::REMOVE_ADVERTISING_SET,
            IsoCommand::SetPeriodicParameters { .. } => opcode::SET_PERIODIC_ADVERTISING_PARAMETERS,
            IsoCommand::SetPeriodicData { .. } => opcode::SET_PERIODIC_ADVERTISING_DATA,
            IsoCommand::SetPeriodicEnable { .. } => opcode::SET_PERIODIC_ADVERTISING_ENABLE,
        }
    }

    pub(super) fn params(&self, p: &mut Vec<u8>) {
        match self {
            IsoCommand::SetHostFeature { bit } => p.extend_from_slice(&[*bit, 1]),
            IsoCommand::SetCigParameters(params) => params.put(p),
            IsoCommand::CreateCis { streams } => {
                p.put_u8(streams.len() as u8);
                for (cis, acl) in streams {
                    p.put_u16_le(*cis);
                    p.put_u16_le(*acl);
                }
            }
            IsoCommand::RemoveCig { cig_id } => p.put_u8(*cig_id),
            IsoCommand::CreateBig(b) => {
                p.extend_from_slice(&[b.big_handle, b.big_handle, b.num_bis]);
                p.put_u24_le(b.sdu_interval_us);
                p.put_u16_le(b.max_sdu);
                p.put_u16_le(b.max_transport_latency_ms);
                p.extend_from_slice(&[b.rtn, b.phy, b.packing, b.framing, u8::from(b.code.is_some())]);
                p.extend_from_slice(&b.code.unwrap_or_default());
            }
            // Ended by this side
            IsoCommand::TerminateBig { big_handle } => p.extend_from_slice(&[*big_handle, 0x16]),
            IsoCommand::SetupDataPath { handle, direction } => {
                p.put_u16_le(*handle);
                p.put_u8(match direction {
                    Direction::Input => 0,
                    Direction::Output => 1,
                });
                // HCI; transparent; no controller delay, no configuration
                p.extend_from_slice(&[0, 3, 0, 0, 0, 0, 0, 0, 0, 0]);
            }
            IsoCommand::ReadTxSync { handle }
            | IsoCommand::ReadLinkQuality { handle }
            | IsoCommand::AcceptCis { handle } => p.put_u16_le(*handle),
            IsoCommand::RejectCis { handle, reason } => {
                p.put_u16_le(*handle);
                p.put_u8(*reason);
            }
            IsoCommand::SetAdvertisingAddress { set, addr } => {
                p.put_u8(*set);
                p.put_addr(*addr);
            }
            IsoCommand::SetAdvertisingParameters { set, sid, interval, random, connectable } => {
                p.put_u8(*set);
                p.put_u16_le(u16::from(*connectable));
                p.put_u24_le(interval.0.into());
                p.put_u24_le(interval.1.into());
                // All channels; own address, no peer, no filter
                p.extend_from_slice(&[7, u8::from(*random), 0, 0, 0, 0, 0, 0, 0, 0]);
                // As loud as the controller likes, or 0 dBm: some refuse
                // "no preference" there. 1M, none skipped, the second PHY.
                let (power, second) = if *connectable { (0, 1) } else { (0x7F, 2) };
                p.extend_from_slice(&[power, 1, 0, second, *sid, 0]);
            }
            IsoCommand::SetAdvertisingData { set, part } => {
                // The controller may cut it further
                p.extend_from_slice(&[*set, part.operation, 0, part.data.len() as u8]);
                p.extend_from_slice(&part.data);
            }
            // Until it is switched off
            IsoCommand::SetAdvertisingEnable { set, on } => {
                p.extend_from_slice(&[u8::from(*on), 1, *set, 0, 0, 0]);
            }
            IsoCommand::RemoveAdvertisingSet { set } => p.put_u8(*set),
            IsoCommand::SetPeriodicParameters { set, interval } => {
                p.put_u8(*set);
                p.put_u16_le(interval.0);
                p.put_u16_le(interval.1);
                p.put_u16_le(0);
            }
            IsoCommand::SetPeriodicData { set, part } => {
                p.extend_from_slice(&[*set, part.operation, part.data.len() as u8]);
                p.extend_from_slice(&part.data);
            }
            IsoCommand::SetPeriodicEnable { set, on } => p.extend_from_slice(&[u8::from(*on), *set]),
        }
    }
}

/// The handles LE Set CIG Parameters answers with
pub fn cig_handles(answer: &[u8]) -> Result<Vec<u16>, ParseError> {
    let mut r = Reader::new(answer);
    r.u8()?;
    let n = r.u8()?;
    (0..n).map(|_| r.u16_le().map(|h| h & HANDLE_MASK)).collect()
}

/// The answer to LE Read ISO TX Sync: handle, sequence number of the last
/// SDU, its time stamp in us, the offset in us
pub fn tx_sync(answer: &[u8]) -> Result<(u16, u16, u32, u32), ParseError> {
    let mut r = Reader::new(answer);
    Ok((r.u16_le()? & HANDLE_MASK, r.u16_le()?, r.u32_le()?, r.u24_le()?))
}

/// The answer to LE Read ISO Link Quality: handle and the counters in its
/// order
pub fn link_quality(answer: &[u8]) -> Result<(u16, [u32; 7]), ParseError> {
    let mut r = Reader::new(answer);
    let handle = r.u16_le()? & HANDLE_MASK;
    let mut counters = [0; 7];
    for c in &mut counters {
        *c = r.u32_le()?;
    }
    Ok((handle, counters))
}

/// A central asks this side to take a stream
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CisRequest {
    pub acl_handle: u16,
    pub cis_handle: u16,
    pub cig_id: u8,
    pub cis_id: u8,
}

impl CisRequest {
    pub(super) fn parse(p: &mut Reader) -> Result<CisRequest, ParseError> {
        Ok(CisRequest {
            acl_handle: p.u16_le()? & HANDLE_MASK,
            cis_handle: p.u16_le()? & HANDLE_MASK,
            cig_id: p.u8()?,
            cis_id: p.u8()?,
        })
    }
}

/// A connected stream is up, or failed. Times in us, the interval in
/// 1.25 ms, flush timeouts in intervals.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CisEstablished {
    pub status: u8,
    pub cis_handle: u16,
    pub cig_sync_delay: u32,
    pub cis_sync_delay: u32,
    pub transport_latency_c_to_p: u32,
    pub transport_latency_p_to_c: u32,
    /// 1: 1M, 2: 2M, 3: Coded
    pub phy_c_to_p: u8,
    pub phy_p_to_c: u8,
    pub nse: u8,
    pub bn_c_to_p: u8,
    pub bn_p_to_c: u8,
    pub ft_c_to_p: u8,
    pub ft_p_to_c: u8,
    pub max_pdu_c_to_p: u16,
    pub max_pdu_p_to_c: u16,
    pub iso_interval: u16,
}

impl CisEstablished {
    pub(super) fn parse(p: &mut Reader) -> Result<CisEstablished, ParseError> {
        Ok(CisEstablished {
            status: p.u8()?,
            cis_handle: p.u16_le()? & HANDLE_MASK,
            cig_sync_delay: p.u24_le()?,
            cis_sync_delay: p.u24_le()?,
            transport_latency_c_to_p: p.u24_le()?,
            transport_latency_p_to_c: p.u24_le()?,
            phy_c_to_p: p.u8()?,
            phy_p_to_c: p.u8()?,
            nse: p.u8()?,
            bn_c_to_p: p.u8()?,
            bn_p_to_c: p.u8()?,
            ft_c_to_p: p.u8()?,
            ft_p_to_c: p.u8()?,
            max_pdu_c_to_p: p.u16_le()?,
            max_pdu_p_to_c: p.u16_le()?,
            iso_interval: p.u16_le()?,
        })
    }
}

/// A group of broadcast streams is up, or failed
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BigCreated {
    pub status: u8,
    pub big_handle: u8,
    pub bis_handles: Vec<u16>,
}

impl BigCreated {
    pub(super) fn parse(p: &mut Reader) -> Result<BigCreated, ParseError> {
        let (status, big_handle) = (p.u8()?, p.u8()?);
        if status != 0 {
            // The rest says nothing
            return Ok(BigCreated { status, big_handle, bis_handles: Vec::new() });
        }
        // Delays, PHY, the numbers of the schedule, PDU length, interval
        p.take(3 + 3 + 5 + 2 + 2)?;
        let n = p.u8()?;
        let bis_handles = (0..n).map(|_| p.u16_le().map(|h| h & HANDLE_MASK)).collect::<Result<_, _>>()?;
        Ok(BigCreated { status, big_handle, bis_handles })
    }
}

/// Where in an SDU a packet lies
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fragment {
    First,
    Continuing,
    /// All of it
    Complete,
    Last,
}

/// An ISO data packet without its data
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsoHeader {
    pub handle: u16,
    pub fragment: Fragment,
}

/// What comes before the data of a first or complete packet
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SduHeader {
    /// In us
    pub time_stamp: Option<u32>,
    pub sequence: u16,
    /// Of the whole SDU
    pub len: u16,
    /// Of a received one: 0 valid, 1 possibly invalid, 2 lost
    pub status: u8,
}

impl IsoHeader {
    pub const SIZE: usize = 4;
    /// Sequence number and length, without a time stamp
    pub const SDU_SIZE: usize = 4;

    /// A packet to send: `sdu` is there on a first or complete one
    pub fn packet(self, sdu: Option<(u16, u16)>, data: &[u8]) -> Vec<u8> {
        let pb = match self.fragment {
            Fragment::First => 0u16,
            Fragment::Continuing => 1,
            Fragment::Complete => 2,
            Fragment::Last => 3,
        };
        let len = data.len() + if sdu.is_some() { IsoHeader::SDU_SIZE } else { 0 };
        let mut p = Vec::with_capacity(IsoHeader::SIZE + len);
        p.put_u16_le(self.handle & HANDLE_MASK | pb << 12);
        p.put_u16_le(len as u16 & 0x3FFF);
        if let Some((sequence, len)) = sdu {
            p.put_u16_le(sequence);
            p.put_u16_le(len & 0x0FFF);
        }
        p.extend_from_slice(data);
        p
    }

    pub fn parse(packet: &[u8]) -> Result<(IsoHeader, Option<SduHeader>, &[u8]), ParseError> {
        let mut r = Reader::new(packet);
        let flags = r.u16_le()?;
        let len = r.u16_le()? & 0x3FFF;
        let mut r = Reader::new(r.take(len.into())?);
        let fragment = match flags >> 12 & 3 {
            0 => Fragment::First,
            1 => Fragment::Continuing,
            2 => Fragment::Complete,
            _ => Fragment::Last,
        };
        let header = IsoHeader { handle: flags & HANDLE_MASK, fragment };
        if !matches!(fragment, Fragment::First | Fragment::Complete) {
            return Ok((header, None, r.rest()));
        }
        let time_stamp = if flags & 0x4000 != 0 { Some(r.u32_le()?) } else { None };
        let (sequence, word) = (r.u16_le()?, r.u16_le()?);
        let sdu = SduHeader { time_stamp, sequence, len: word & 0x0FFF, status: (word >> 14) as u8 };
        Ok((header, Some(sdu), r.rest()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Command, Event, LeCommand, LeEvent};
    use super::*;

    fn encoded(c: IsoCommand) -> Vec<u8> {
        Command::Le(LeCommand::Iso(c)).encode()
    }

    fn event(code: u8, body: &[u8]) -> Result<Event, ParseError> {
        Event::parse(&[&[0x3E, body.len() as u8 + 1, code][..], body].concat())
    }

    fn cig() -> CigParams {
        CigParams {
            cig_id: 1,
            sdu_interval_c_to_p: 10_000,
            sdu_interval_p_to_c: 10_000,
            max_transport_latency_c_to_p: 20,
            max_transport_latency_p_to_c: 95,
            cis: vec![CisParams {
                cis_id: 2,
                max_sdu_c_to_p: 100,
                max_sdu_p_to_c: 0,
                phy_c_to_p: 2,
                phy_p_to_c: 2,
                rtn_c_to_p: 5,
                rtn_p_to_c: 5,
            }],
            ..CigParams::default()
        }
    }

    #[test]
    fn a_group_and_its_streams() {
        let p = encoded(IsoCommand::SetCigParameters(cig()));
        let head = [0x62, 0x20, 24, 1, 0x10, 0x27, 0, 0x10, 0x27, 0, 0, 0, 0, 20, 0, 95, 0];
        assert_eq!(p, [&head[..], &[1, 2, 100, 0, 0, 0, 2, 2, 5, 5]].concat());
        // With a flush timeout: another command
        let p = encoded(IsoCommand::SetCigParameters(CigParams { test_ft: 3, ..cig() }));
        let head = [0x63, 0x20, 29, 1, 0x10, 0x27, 0, 0x10, 0x27, 0, 3, 1, 8, 0, 0, 0, 0];
        assert_eq!(p, [&head[..], &[1, 2, 2, 100, 0, 0, 0, 100, 0, 0, 0, 2, 2, 1, 0]].concat());
        assert_eq!(
            encoded(IsoCommand::CreateCis { streams: vec![(0x60, 0x40), (0x61, 0x41)] }),
            [0x64, 0x20, 9, 2, 0x60, 0, 0x40, 0, 0x61, 0, 0x41, 0]
        );
        assert_eq!(encoded(IsoCommand::RemoveCig { cig_id: 1 }), [0x65, 0x20, 1, 1]);
        assert_eq!(encoded(IsoCommand::AcceptCis { handle: 0x60 }), [0x66, 0x20, 2, 0x60, 0]);
        assert_eq!(encoded(IsoCommand::RejectCis { handle: 0x60, reason: 13 }), [0x67, 0x20, 3, 0x60, 0, 13]);
        let asked = CisRequest { acl_handle: 0x40, cis_handle: 0x60, cig_id: 1, cis_id: 2 };
        assert_eq!(event(0x1A, &[0x40, 0, 0x60, 0, 1, 2]), Ok(Event::Le(LeEvent::CisRequest(asked))));
        assert_eq!(event(0x1A, &[0x40, 0, 0x60, 0, 1]), Err(ParseError::Truncated));
        assert_eq!(cig_handles(&[1, 2, 0x60, 0, 0x61, 0]), Ok(vec![0x60, 0x61]));
        assert_eq!(cig_handles(&[1, 2, 0x60, 0, 0x61]), Err(ParseError::Truncated));
    }

    #[test]
    fn a_broadcast_and_its_code_that_no_log_shows() {
        let params = BigParams {
            big_handle: 1,
            num_bis: 2,
            sdu_interval_us: 10_000,
            max_sdu: 100,
            max_transport_latency_ms: 60,
            rtn: 4,
            phy: 2,
            code: Some([0xAB; 16]),
            ..BigParams::default()
        };
        assert_eq!(format!("{params:?}"), "BigParams(1, 2 BIS, encrypted true)");
        let p = encoded(IsoCommand::CreateBig(params));
        assert_eq!(p[..18], [0x68, 0x20, 31, 1, 1, 2, 0x10, 0x27, 0, 100, 0, 60, 0, 4, 2, 0, 0, 1]);
        assert_eq!(p[18..], [0xAB; 16]);
        assert_eq!(encoded(IsoCommand::TerminateBig { big_handle: 1 }), [0x6A, 0x20, 2, 1, 0x16]);
    }

    #[test]
    fn advertising() {
        let p = encoded(IsoCommand::SetAdvertisingParameters {
            set: 1,
            sid: 3,
            interval: (0xA0, 0xF0),
            random: true,
            connectable: false,
        });
        let c = encoded(IsoCommand::SetAdvertisingParameters {
            set: 1,
            sid: 3,
            interval: (0xA0, 0xF0),
            random: true,
            connectable: true,
        });
        // The properties, the power and the second PHY
        assert_eq!((&c[4..6], &c[22..]), (&[1, 0][..], &[0, 1, 0, 1, 3, 0][..]));
        assert_eq!(
            p,
            [0x36, 0x20, 25, 1, 0, 0, 0xA0, 0, 0, 0xF0, 0, 0, 7, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0x7F, 1, 0, 2, 3, 0]
        );
        let p = encoded(IsoCommand::SetPeriodicParameters { set: 1, interval: (0x50, 0x78) });
        assert_eq!(p, [0x3E, 0x20, 7, 1, 0x50, 0, 0x78, 0, 0, 0]);
        assert_eq!(encoded(IsoCommand::SetAdvertisingEnable { set: 1, on: true }), [0x39, 0x20, 6, 1, 1, 1, 0, 0, 0]);
        assert_eq!(encoded(IsoCommand::SetPeriodicEnable { set: 1, on: true }), [0x40, 0x20, 2, 1, 1]);
        let whole = Part { operation: 3, data: vec![7, 8] };
        assert_eq!(advertising_parts(&[7, 8]), std::slice::from_ref(&whole));
        assert_eq!(encoded(IsoCommand::SetAdvertisingData { set: 1, part: whole.clone() })[2..], [6, 1, 3, 0, 2, 7, 8]);
        assert_eq!(encoded(IsoCommand::SetPeriodicData { set: 1, part: whole })[2..], [5, 1, 3, 2, 7, 8]);
        let long: Vec<_> = periodic_parts(&[1; 600]).iter().map(|p| (p.operation, p.data.len())).collect();
        assert_eq!(long, [(1, 252), (0, 252), (2, 96)]);
    }

    #[test]
    fn data_paths_and_what_the_controller_counts() {
        assert_eq!(
            encoded(IsoCommand::SetupDataPath { handle: 0x60, direction: Direction::Output }),
            [0x6E, 0x20, 13, 0x60, 0, 1, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(encoded(IsoCommand::SetHostFeature { bit: 32 }), [0x74, 0x20, 2, 32, 1]);
        assert_eq!(tx_sync(&[0x60, 0, 5, 0, 1, 2, 0, 0, 9, 0, 0]), Ok((0x60, 5, 0x0201, 9)));
        assert_eq!(tx_sync(&[0x60, 0, 5]), Err(ParseError::Truncated));
        let mut answer = vec![0x60, 0];
        (0..7u32).for_each(|i| answer.extend_from_slice(&i.to_le_bytes()));
        assert_eq!(link_quality(&answer), Ok((0x60, [0, 1, 2, 3, 4, 5, 6])));
        assert_eq!(link_quality(&answer[..29]), Err(ParseError::Truncated));
    }

    #[test]
    fn events_of_streams() {
        let body = [0, 0x60, 0, 1, 0, 0, 2, 0, 0, 3, 0, 0, 4, 0, 0, 2, 2, 6, 1, 0, 4, 1, 100, 0, 0, 0, 8, 0];
        let Ok(Event::Le(LeEvent::CisEstablished(c))) = event(0x19, &body) else { panic!() };
        assert_eq!((c.cis_handle, c.cig_sync_delay, c.transport_latency_p_to_c), (0x60, 1, 4));
        assert_eq!((c.nse, c.bn_c_to_p, c.ft_c_to_p, c.max_pdu_c_to_p, c.iso_interval), (6, 1, 4, 100, 8));
        assert_eq!(event(0x19, &body[..27]), Err(ParseError::Truncated));
        let body = [&[0, 1][..], &[0; 15], &[2, 0x70, 0, 0x71, 0]].concat();
        let created = BigCreated { status: 0, big_handle: 1, bis_handles: vec![0x70, 0x71] };
        assert_eq!(event(0x1B, &body), Ok(Event::Le(LeEvent::BigCreated(created))));
        assert_eq!(event(0x1B, &body[..21]), Err(ParseError::Truncated));
        let failed = BigCreated { status: 0x0C, big_handle: 1, bis_handles: vec![] };
        assert_eq!(event(0x1B, &[0x0C, 1]), Ok(Event::Le(LeEvent::BigCreated(failed))));
        assert_eq!(event(0x1C, &[1, 0x16]), Ok(Event::Le(LeEvent::BigTerminated { big_handle: 1, reason: 0x16 })));
    }

    #[test]
    fn data_packets_both_ways() {
        let h = IsoHeader { handle: 0x60, fragment: Fragment::Complete };
        let p = h.packet(Some((5, 3)), &[7, 8, 9]);
        assert_eq!(p, [0x60, 0x20, 7, 0, 5, 0, 3, 0, 7, 8, 9]);
        let sdu = SduHeader { time_stamp: None, sequence: 5, len: 3, status: 0 };
        assert_eq!(IsoHeader::parse(&p), Ok((h, Some(sdu), &[7, 8, 9][..])));
        let last = IsoHeader { handle: 0x60, fragment: Fragment::Last };
        assert_eq!(last.packet(None, &[1]), [0x60, 0x30, 1, 0, 1]);
        assert_eq!(IsoHeader::parse(&[0x60, 0x30, 1, 0, 1]), Ok((last, None, &[1][..])));
        // With a time stamp, lost
        let p = [0x60, 0x60, 8, 0, 1, 0, 0, 0, 6, 0, 0, 0x80];
        let sdu = SduHeader { time_stamp: Some(1), sequence: 6, len: 0, status: 2 };
        assert_eq!(IsoHeader::parse(&p), Ok((h, Some(sdu), &[][..])));
        for n in 0..p.len() {
            assert_eq!(IsoHeader::parse(&p[..n]), Err(ParseError::Truncated));
        }
        assert_eq!(IsoHeader::parse(&[0x60, 0x60, 2, 0, 1, 0]), Err(ParseError::Truncated));
    }
}
