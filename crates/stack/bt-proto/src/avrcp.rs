//! AVRCP (AVRCP 1.6): the AV/C frames of the control channel. Volume,
//! playback status and the rest are "vendor dependent" frames with the
//! Bluetooth SIG's company ID; buttons are pass-through frames.

use crate::ParseError;
use crate::wire::{Put, Reader};

/// The Bluetooth SIG, as an IEEE company ID
const COMPANY: [u8; 3] = [0x00, 0x19, 0x58];
/// Subunit type panel, ID 0
const PANEL: u8 = 0x09 << 3;
/// The unit itself
const UNIT: u8 = 0xFF;

/// The first field of an AV/C frame: what a command wants, or how it went
pub mod ctype {
    pub const CONTROL: u8 = 0x0;
    pub const STATUS: u8 = 0x1;
    pub const NOTIFY: u8 = 0x3;
    pub const NOT_IMPLEMENTED: u8 = 0x8;
    pub const ACCEPTED: u8 = 0x9;
    pub const REJECTED: u8 = 0xA;
    pub const STABLE: u8 = 0xC;
    pub const CHANGED: u8 = 0xD;
    pub const INTERIM: u8 = 0xF;
}

pub mod opcode {
    pub const VENDOR_DEPENDENT: u8 = 0x00;
    pub const UNIT_INFO: u8 = 0x30;
    pub const SUBUNIT_INFO: u8 = 0x31;
    pub const PASS_THROUGH: u8 = 0x7C;
}

/// PDU IDs (AVRCP 1.6, 4.5)
pub mod pdu {
    pub const GET_CAPABILITIES: u8 = 0x10;
    pub const INFORM_DISPLAYABLE_CHARACTER_SET: u8 = 0x17;
    pub const INFORM_BATTERY_STATUS: u8 = 0x18;
    pub const GET_ELEMENT_ATTRIBUTES: u8 = 0x20;
    pub const GET_PLAY_STATUS: u8 = 0x30;
    pub const REGISTER_NOTIFICATION: u8 = 0x31;
    pub const SET_ABSOLUTE_VOLUME: u8 = 0x50;
}

pub mod capability {
    pub const COMPANY_ID: u8 = 0x02;
    pub const EVENTS_SUPPORTED: u8 = 0x03;
}

/// Notification events
pub mod event {
    pub const PLAYBACK_STATUS_CHANGED: u8 = 0x01;
    pub const VOLUME_CHANGED: u8 = 0x0D;
}

/// The parameter of a REJECTED response
pub mod error {
    pub const INVALID_COMMAND: u8 = 0x00;
    pub const INVALID_PARAMETER: u8 = 0x01;
}

/// Operations of the panel (AV/C Panel Subunit)
pub mod operation {
    pub const VOLUME_UP: u8 = 0x41;
    pub const VOLUME_DOWN: u8 = 0x42;
    pub const MUTE: u8 = 0x43;
    pub const PLAY: u8 = 0x44;
    pub const STOP: u8 = 0x45;
    pub const PAUSE: u8 = 0x46;
    pub const REWIND: u8 = 0x48;
    pub const FAST_FORWARD: u8 = 0x49;
    pub const FORWARD: u8 = 0x4B;
    pub const BACKWARD: u8 = 0x4C;
}

/// What a player does, as devices are told
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

impl PlaybackStatus {
    pub fn to_wire(self) -> u8 {
        self as u8
    }
}

/// An AV/C frame
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// See [`ctype`]
    pub ctype: u8,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// With what a response says
    UnitInfo,
    SubunitInfo,
    /// A button of the panel
    PassThrough {
        operation: u8,
        pressed: bool,
        /// Operands, for operations that have some
        data: Vec<u8>,
    },
    /// Of the Bluetooth SIG, whole (packet type "single")
    Vendor {
        pdu: u8,
        params: Vec<u8>,
    },
    /// Any other frame, from its subunit on: sent back as it came
    Other(Vec<u8>),
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let mut p = vec![self.ctype];
        match &self.body {
            Body::UnitInfo => {
                p.extend_from_slice(&[UNIT, opcode::UNIT_INFO, 0x07, PANEL]);
                p.extend_from_slice(&COMPANY);
            }
            // One page of subunits: the panel, no other
            Body::SubunitInfo => {
                p.extend_from_slice(&[UNIT, opcode::SUBUNIT_INFO, 0x07, PANEL, 0xFF, 0xFF, 0xFF]);
            }
            Body::PassThrough { operation, pressed, data } => {
                let data = &data[..data.len().min(0xFF)];
                let state = if *pressed { 0 } else { 0x80 };
                p.extend_from_slice(&[PANEL, opcode::PASS_THROUGH, operation & 0x7F | state, data.len() as u8]);
                p.extend_from_slice(data);
            }
            Body::Vendor { pdu, params } => {
                p.extend_from_slice(&[PANEL, opcode::VENDOR_DEPENDENT]);
                p.extend_from_slice(&COMPANY);
                p.extend_from_slice(&[*pdu, 0]);
                p.put_u16_be(params.len() as u16);
                p.extend_from_slice(params);
            }
            Body::Other(rest) => p.extend_from_slice(rest),
        }
        p
    }

    pub fn parse(frame: &[u8]) -> Result<Frame, ParseError> {
        let mut r = Reader::new(frame);
        let ctype = r.u8()? & 0x0F;
        let whole = r;
        let other = || Ok(Frame { ctype, body: Body::Other({ whole }.rest().to_vec()) });
        let (subunit, opcode) = (r.u8()?, r.u8()?);
        let body = match opcode {
            opcode::UNIT_INFO => Body::UnitInfo,
            opcode::SUBUNIT_INFO => Body::SubunitInfo,
            opcode::PASS_THROUGH if subunit == PANEL => {
                let b = r.u8()?;
                let len = r.u8().unwrap_or(0);
                Body::PassThrough { operation: b & 0x7F, pressed: b & 0x80 == 0, data: r.take(len.into())?.to_vec() }
            }
            opcode::VENDOR_DEPENDENT => {
                if r.array::<3>()? != COMPANY {
                    return other();
                }
                let (pdu, packet) = (r.u8()?, r.u8()?);
                let len = r.u16_be()?;
                // Nothing asked for here has an answer in parts
                if packet & 3 != 0 {
                    return other();
                }
                Body::Vendor { pdu, params: r.take(len.into())?.to_vec() }
            }
            _ => return other(),
        };
        Ok(Frame { ctype, body })
    }

    pub fn vendor(ctype: u8, pdu: u8, params: &[u8]) -> Frame {
        Frame { ctype, body: Body::Vendor { pdu, params: params.to_vec() } }
    }
}

/// The parameters of GetCapabilities' answer about companies
pub fn company_capability() -> Vec<u8> {
    [&[capability::COMPANY_ID, 1][..], &COMPANY].concat()
}

/// The answer to GetElementAttributes when nothing is known of a track: each
/// attribute asked for, without a value. The title may be asked for by
/// asking for all.
pub fn no_element_attributes(request: &[u8]) -> Result<Vec<u8>, ParseError> {
    const TITLE: u32 = 1;
    const LAST: u32 = 8;
    const UTF_8: u16 = 106;
    let mut r = Reader::new(request);
    r.take(8)?;
    let n = r.u8()?;
    let mut ids = Vec::new();
    for _ in 0..n {
        let id = r.u32_be()?;
        if (TITLE..=LAST).contains(&id) && !ids.contains(&id) {
            ids.push(id);
        }
    }
    if n == 0 {
        ids.push(TITLE);
    }
    let mut p = vec![ids.len() as u8];
    for id in ids {
        p.put_u32_be(id);
        p.put_u16_be(UTF_8);
        p.put_u16_be(0);
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both_ways(f: &Frame, bytes: &[u8]) {
        assert_eq!(f.encode(), bytes);
        assert_eq!(Frame::parse(bytes).as_ref(), Ok(f));
    }

    #[test]
    fn frames() {
        both_ways(
            &Frame::vendor(ctype::CONTROL, pdu::SET_ABSOLUTE_VOLUME, &[0x40]),
            &[0, 0x48, 0, 0, 0x19, 0x58, 0x50, 0, 0, 1, 0x40],
        );
        both_ways(
            &Frame {
                ctype: ctype::ACCEPTED,
                body: Body::PassThrough { operation: operation::PLAY, pressed: false, data: vec![] },
            },
            &[9, 0x48, 0x7C, 0xC4, 0],
        );
        both_ways(&Frame { ctype: ctype::STABLE, body: Body::UnitInfo }, &[0x0C, 0xFF, 0x30, 7, 0x48, 0, 0x19, 0x58]);
        both_ways(
            &Frame { ctype: ctype::STABLE, body: Body::SubunitInfo },
            &[0x0C, 0xFF, 0x31, 7, 0x48, 0xFF, 0xFF, 0xFF],
        );
    }

    #[test]
    fn other_frames_are_kept_as_they_came() {
        for bytes in [
            // Another company
            &[0, 0x48, 0, 1, 2, 3, 0x50, 0, 0, 0][..],
            // The first part of several
            &[0, 0x48, 0, 0, 0x19, 0x58, 0x20, 1, 0, 0],
            &[1, 0x48, 0x02, 9],
        ] {
            let f = Frame::parse(bytes).unwrap();
            assert!(matches!(f.body, Body::Other(_)));
            assert_eq!(f.encode(), bytes);
        }
    }

    #[test]
    fn a_frame_cut_short_is_an_error() {
        let whole = Frame::vendor(ctype::NOTIFY, pdu::REGISTER_NOTIFICATION, &[0x0D, 0, 0, 0, 0]).encode();
        for len in 0..whole.len() {
            assert!(Frame::parse(&whole[..len]).is_err(), "{len}");
        }
        for b in 0..=255u8 {
            for op in [0, 0x30, 0x31, 0x7C, 0x55] {
                let _ = Frame::parse(&[b, 0x48, op, b, b]);
            }
        }
    }

    #[test]
    fn a_track_nothing_is_known_of() {
        let mut ask = vec![0; 8];
        ask.push(0);
        assert_eq!(no_element_attributes(&ask), Ok(vec![1, 0, 0, 0, 1, 0, 106, 0, 0]));
        ask[8] = 3;
        ask.extend([0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 99]);
        assert_eq!(no_element_attributes(&ask), Ok(vec![1, 0, 0, 0, 2, 0, 106, 0, 0]));
        assert!(no_element_attributes(&ask[..15]).is_err());
    }
}
