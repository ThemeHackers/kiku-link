//! HCI events (Core Vol 4 Part E, 7.7)

use super::{HANDLE_MASK, LeEvent, Role};
use crate::wire::Reader;
use crate::{BdAddr, ParseError};

/// What a connection carries
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkType {
    Sco,
    Acl,
    Esco,
    Other(u8),
}

impl LinkType {
    fn from_wire(v: u8) -> LinkType {
        match v {
            0 => LinkType::Sco,
            1 => LinkType::Acl,
            2 => LinkType::Esco,
            v => LinkType::Other(v),
        }
    }
}

/// What a voice link runs with on the air
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncLink {
    pub link_type: LinkType,
    /// Both in slots; 0 for SCO
    pub interval: u8,
    pub window: u8,
    /// Bytes per packet; 0 for SCO
    pub rx_len: u16,
    pub tx_len: u16,
    /// 2: CVSD, 3: transparent
    pub air_mode: u8,
}

/// A device that answered an inquiry
#[derive(Clone, PartialEq, Eq)]
pub struct Inquired {
    pub addr: BdAddr,
    pub class: u32,
    /// None from an old controller
    pub rssi: Option<i8>,
    pub name: Option<String>,
    /// Page scan repetition mode, and the clock offset: a page with these
    /// finds the device sooner
    pub repetition: u8,
    pub clock_offset: u16,
}

/// An event from the controller. Keys, names and addresses are left out of
/// `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum Event {
    ConnectionComplete {
        status: u8,
        handle: u16,
        addr: BdAddr,
        link_type: LinkType,
    },
    ConnectionRequest {
        addr: BdAddr,
        class: u32,
        link_type: LinkType,
    },
    DisconnectionComplete {
        status: u8,
        handle: u16,
        reason: u8,
    },
    /// A voice link is up, or failed
    SynchronousConnectionComplete {
        status: u8,
        handle: u16,
        addr: BdAddr,
        link: SyncLink,
    },
    AuthenticationComplete {
        status: u8,
        handle: u16,
    },
    EncryptionChange {
        status: u8,
        handle: u16,
        on: bool,
        /// On a BR/EDR link: with AES-CCM (Secure Connections), not E0
        aes_ccm: bool,
        /// In bytes; only version 2 of the event tells it
        key_size: Option<u8>,
    },
    /// An encrypted link got a new key
    KeyRefresh {
        status: u8,
        handle: u16,
    },
    Le(LeEvent),
    CommandComplete {
        credits: u8,
        opcode: u16,
        params: Vec<u8>,
    },
    CommandStatus {
        status: u8,
        credits: u8,
        opcode: u16,
    },
    HardwareError {
        code: u8,
    },
    FlushOccurred {
        handle: u16,
    },
    RoleChange {
        status: u8,
        addr: BdAddr,
        role: Role,
    },
    /// (handle, packets) for each link
    NumberOfCompletedPackets {
        completed: Vec<(u16, u16)>,
    },
    PinCodeRequest {
        addr: BdAddr,
    },
    LinkKeyRequest {
        addr: BdAddr,
    },
    LinkKeyNotification {
        addr: BdAddr,
        key: [u8; 16],
        key_type: u8,
    },
    IoCapabilityRequest {
        addr: BdAddr,
    },
    /// What the device can show and type, and what it asks of the pairing
    IoCapabilityResponse {
        addr: BdAddr,
        io_capability: u8,
        oob_present: u8,
        auth_requirements: u8,
    },
    UserConfirmationRequest {
        addr: BdAddr,
    },
    UserPasskeyRequest {
        addr: BdAddr,
    },
    /// The number (below 1000000) the user is to type on the device
    UserPasskeyNotification {
        addr: BdAddr,
        passkey: u32,
    },
    RemoteOobDataRequest {
        addr: BdAddr,
    },
    SimplePairingComplete {
        status: u8,
        addr: BdAddr,
    },
    InquiryComplete {
        status: u8,
    },
    /// Devices that answered an inquiry
    InquiryResult {
        devices: Vec<Inquired>,
    },
    RemoteName {
        status: u8,
        addr: BdAddr,
        name: String,
    },
    RemoteFeatures {
        status: u8,
        handle: u16,
        features: [u8; 8],
    },
    RemoteVersion {
        status: u8,
        handle: u16,
        lmp: u8,
        company: u16,
        subversion: u16,
    },
    /// The answer to QoS Setup, without the values
    QosSetup {
        status: u8,
        handle: u16,
    },
    /// The answer to Change Connection Packet Type
    PacketTypes {
        status: u8,
        handle: u16,
        types: u16,
    },
    ModeChange {
        status: u8,
        handle: u16,
        mode: u8,
        /// In slots
        interval: u16,
    },
    /// An event not read here
    Other {
        code: u8,
    },
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::ConnectionComplete { status, handle, .. } => {
                write!(f, "ConnectionComplete(status 0x{status:02X}, handle 0x{handle:04X})")
            }
            Event::DisconnectionComplete { handle, reason, .. } => {
                write!(f, "DisconnectionComplete(handle 0x{handle:04X}, reason 0x{reason:02X})")
            }
            Event::SynchronousConnectionComplete { status, handle, link, .. } => {
                write!(f, "SynchronousConnectionComplete(status 0x{status:02X}, handle 0x{handle:04X}, {link:?})")
            }
            Event::AuthenticationComplete { status, handle } => {
                write!(f, "AuthenticationComplete(status 0x{status:02X}, handle 0x{handle:04X})")
            }
            Event::EncryptionChange { status, handle, on, .. } => {
                write!(f, "EncryptionChange(status 0x{status:02X}, handle 0x{handle:04X}, on {on})")
            }
            Event::KeyRefresh { status, handle } => {
                write!(f, "KeyRefresh(status 0x{status:02X}, handle 0x{handle:04X})")
            }
            Event::Le(e) => e.fmt(f),
            Event::CommandComplete { opcode, .. } => write!(f, "CommandComplete(0x{opcode:04X})"),
            Event::CommandStatus { status, opcode, .. } => {
                write!(f, "CommandStatus(0x{opcode:04X}, status 0x{status:02X})")
            }
            Event::Other { code } => write!(f, "Other(0x{code:02X})"),
            Event::ConnectionRequest { .. } => f.write_str("ConnectionRequest"),
            Event::HardwareError { code } => write!(f, "HardwareError(0x{code:02X})"),
            Event::FlushOccurred { handle } => write!(f, "FlushOccurred(handle 0x{handle:04X})"),
            Event::RoleChange { status, role, .. } => write!(f, "RoleChange(status 0x{status:02X}, {role:?})"),
            Event::NumberOfCompletedPackets { completed } => write!(f, "NumberOfCompletedPackets({completed:?})"),
            Event::PinCodeRequest { .. } => f.write_str("PinCodeRequest"),
            Event::LinkKeyRequest { .. } => f.write_str("LinkKeyRequest"),
            Event::LinkKeyNotification { key_type, .. } => write!(f, "LinkKeyNotification(type {key_type})"),
            Event::IoCapabilityRequest { .. } => f.write_str("IoCapabilityRequest"),
            Event::IoCapabilityResponse { .. } => f.write_str("IoCapabilityResponse"),
            Event::UserConfirmationRequest { .. } => f.write_str("UserConfirmationRequest"),
            Event::UserPasskeyRequest { .. } => f.write_str("UserPasskeyRequest"),
            Event::UserPasskeyNotification { .. } => f.write_str("UserPasskeyNotification"),
            Event::RemoteOobDataRequest { .. } => f.write_str("RemoteOobDataRequest"),
            Event::SimplePairingComplete { status, .. } => write!(f, "SimplePairingComplete(status 0x{status:02X})"),
            Event::InquiryComplete { status } => write!(f, "InquiryComplete(status 0x{status:02X})"),
            Event::InquiryResult { devices } => write!(f, "InquiryResult({} devices)", devices.len()),
            Event::RemoteName { status, .. } => write!(f, "RemoteName(status 0x{status:02X})"),
            Event::RemoteFeatures { status, handle, .. } => {
                write!(f, "RemoteFeatures(status 0x{status:02X}, handle 0x{handle:04X})")
            }
            Event::RemoteVersion { status, handle, .. } => {
                write!(f, "RemoteVersion(status 0x{status:02X}, handle 0x{handle:04X})")
            }
            Event::QosSetup { status, handle } => {
                write!(f, "QosSetup(status 0x{status:02X}, handle 0x{handle:04X})")
            }
            Event::PacketTypes { status, handle, types } => {
                write!(f, "PacketTypes(status 0x{status:02X}, handle 0x{handle:04X}, 0x{types:04X})")
            }
            Event::ModeChange { handle, mode, .. } => write!(f, "ModeChange(handle 0x{handle:04X}, mode {mode})"),
        }
    }
}

impl Event {
    /// Reads a whole event packet (code, length, parameters)
    pub fn parse(packet: &[u8]) -> Result<Event, ParseError> {
        let mut r = Reader::new(packet);
        let code = r.u8()?;
        let len = r.u8()?;
        let mut p = Reader::new(r.take(len.into())?);
        let handle = |p: &mut Reader| p.u16_le().map(|h| h & HANDLE_MASK);
        Ok(match code {
            0x03 => Event::ConnectionComplete {
                status: p.u8()?,
                handle: handle(&mut p)?,
                addr: p.addr()?,
                link_type: LinkType::from_wire(p.u8()?),
            },
            0x04 => Event::ConnectionRequest {
                addr: p.addr()?,
                class: {
                    let [a, b, c] = p.array()?;
                    u32::from_le_bytes([a, b, c, 0])
                },
                link_type: LinkType::from_wire(p.u8()?),
            },
            0x05 => Event::DisconnectionComplete { status: p.u8()?, handle: handle(&mut p)?, reason: p.u8()? },
            0x06 => Event::AuthenticationComplete { status: p.u8()?, handle: handle(&mut p)? },
            0x08 | 0x59 => {
                let (status, handle, mode) = (p.u8()?, handle(&mut p)?, p.u8()?);
                let key_size = if code == 0x59 { Some(p.u8()?) } else { None };
                Event::EncryptionChange { status, handle, on: mode != 0, aes_ccm: mode == 2, key_size }
            }
            0x2C => Event::SynchronousConnectionComplete {
                status: p.u8()?,
                handle: handle(&mut p)?,
                addr: p.addr()?,
                link: SyncLink {
                    link_type: LinkType::from_wire(p.u8()?),
                    interval: p.u8()?,
                    window: p.u8()?,
                    rx_len: p.u16_le()?,
                    tx_len: p.u16_le()?,
                    air_mode: p.u8()?,
                },
            },
            0x30 => Event::KeyRefresh { status: p.u8()?, handle: handle(&mut p)? },
            0x3E => Event::Le(LeEvent::parse(&mut p)?),
            0x0E => Event::CommandComplete { credits: p.u8()?, opcode: p.u16_le()?, params: p.rest().to_vec() },
            0x0F => Event::CommandStatus { status: p.u8()?, credits: p.u8()?, opcode: p.u16_le()? },
            0x10 => Event::HardwareError { code: p.u8()? },
            0x11 => Event::FlushOccurred { handle: handle(&mut p)? },
            0x12 => Event::RoleChange { status: p.u8()?, addr: p.addr()?, role: Role::from_wire(p.u8()?) },
            0x13 => {
                let n = p.u8()?;
                let mut completed = Vec::with_capacity(n.into());
                for _ in 0..n {
                    completed.push((handle(&mut p)?, p.u16_le()?));
                }
                Event::NumberOfCompletedPackets { completed }
            }
            0x16 => Event::PinCodeRequest { addr: p.addr()? },
            0x17 => Event::LinkKeyRequest { addr: p.addr()? },
            0x18 => Event::LinkKeyNotification { addr: p.addr()?, key: p.array()?, key_type: p.u8()? },
            0x31 => Event::IoCapabilityRequest { addr: p.addr()? },
            0x32 => Event::IoCapabilityResponse {
                addr: p.addr()?,
                io_capability: p.u8()?,
                oob_present: p.u8()?,
                auth_requirements: p.u8()?,
            },
            0x33 => Event::UserConfirmationRequest { addr: p.addr()? },
            0x34 => Event::UserPasskeyRequest { addr: p.addr()? },
            0x3B => Event::UserPasskeyNotification { addr: p.addr()?, passkey: p.u32_le()? },
            0x35 => Event::RemoteOobDataRequest { addr: p.addr()? },
            0x36 => Event::SimplePairingComplete { status: p.u8()?, addr: p.addr()? },
            0x01 => Event::InquiryComplete { status: p.u8()? },
            0x02 | 0x22 | 0x2F => {
                let n = p.u8()?;
                let mut devices = Vec::with_capacity(n.min(16).into());
                for _ in 0..n {
                    devices.push(inquired(code, &mut p)?);
                }
                Event::InquiryResult { devices }
            }
            0x07 => Event::RemoteName { status: p.u8()?, addr: p.addr()?, name: text(p.rest()) },
            0x0B => Event::RemoteFeatures { status: p.u8()?, handle: handle(&mut p)?, features: p.array()? },
            0x0C => Event::RemoteVersion {
                status: p.u8()?,
                handle: handle(&mut p)?,
                lmp: p.u8()?,
                company: p.u16_le()?,
                subversion: p.u16_le()?,
            },
            0x0D => Event::QosSetup { status: p.u8()?, handle: handle(&mut p)? },
            0x14 => {
                Event::ModeChange { status: p.u8()?, handle: handle(&mut p)?, mode: p.u8()?, interval: p.u16_le()? }
            }
            0x1D => Event::PacketTypes { status: p.u8()?, handle: handle(&mut p)?, types: p.u16_le()? },
            code => Event::Other { code },
        })
    }
}

/// One response of the event `code`: plain, with the signal strength, or
/// with an extended inquiry response as well
fn inquired(code: u8, p: &mut Reader) -> Result<Inquired, ParseError> {
    let (addr, repetition) = (p.addr()?, p.u8()?);
    p.take(if code == 0x02 { 2 } else { 1 })?;
    let [a, b, c] = p.array()?;
    let clock_offset = p.u16_le()?;
    let rssi = if code == 0x02 { None } else { Some(p.u8()?.cast_signed()) };
    let name = if code == 0x2F { name_of(p.rest()) } else { None };
    Ok(Inquired { addr, class: u32::from_le_bytes([a, b, c, 0]), rssi, name, repetition, clock_offset })
}

/// The name in an extended inquiry response, if need be a shortened one
fn name_of(data: &[u8]) -> Option<String> {
    const SHORTENED: u8 = 0x08;
    const COMPLETE: u8 = 0x09;
    let mut r = Reader::new(data);
    let mut found = None;
    while let Ok(len @ 1..) = r.u8() {
        let Ok([kind, value @ ..]) = r.take(len.into()) else { break };
        if *kind == COMPLETE || *kind == SHORTENED && found.is_none() {
            found = Some(text(value));
        }
    }
    found.filter(|n| !n.is_empty())
}

/// UTF-8 up to a zero
fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDR: BdAddr = BdAddr([0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02]);

    #[test]
    fn a_voice_link_and_one_cut_short() {
        let p = [0x2C, 17, 0, 0x23, 0x01, 0x02, 0, 0, 0xD0, 0xA2, 0, 2, 12, 2, 60, 0, 60, 0, 3];
        let link = SyncLink { link_type: LinkType::Esco, interval: 12, window: 2, rx_len: 60, tx_len: 60, air_mode: 3 };
        let event = Event::SynchronousConnectionComplete { status: 0, handle: 0x0123, addr: ADDR, link };
        assert_eq!(Event::parse(&p), Ok(event));
        assert_eq!(Event::parse(&p[..18]), Err(ParseError::Truncated));
        let mut short = p[..18].to_vec();
        short[1] = 16;
        assert_eq!(Event::parse(&short), Err(ParseError::Truncated));
    }

    #[test]
    fn connection_events() {
        assert_eq!(
            Event::parse(&[0x03, 11, 0, 0x01, 0x00, 0x02, 0, 0, 0xD0, 0xA2, 0, 1, 0]).unwrap(),
            Event::ConnectionComplete { status: 0, handle: 1, addr: ADDR, link_type: LinkType::Acl }
        );
        assert_eq!(
            Event::parse(&[0x04, 10, 0x02, 0, 0, 0xD0, 0xA2, 0, 0x04, 0x04, 0x24, 1]).unwrap(),
            Event::ConnectionRequest { addr: ADDR, class: 0x240404, link_type: LinkType::Acl }
        );
        assert_eq!(
            Event::parse(&[0x05, 4, 0, 0x01, 0x00, 0x13]).unwrap(),
            Event::DisconnectionComplete { status: 0, handle: 1, reason: 0x13 }
        );
        assert_eq!(
            Event::parse(&[0x12, 8, 0, 0x02, 0, 0, 0xD0, 0xA2, 0, 1]).unwrap(),
            Event::RoleChange { status: 0, addr: ADDR, role: Role::Peripheral }
        );
    }

    #[test]
    fn command_answers_and_credits() {
        assert_eq!(
            Event::parse(&[0x0E, 4, 1, 0x03, 0x0C, 0]).unwrap(),
            Event::CommandComplete { credits: 1, opcode: 0x0C03, params: vec![0] }
        );
        assert_eq!(
            Event::parse(&[0x0F, 4, 0x0C, 2, 0x05, 0x04]).unwrap(),
            Event::CommandStatus { status: 0x0C, credits: 2, opcode: 0x0405 }
        );
        assert_eq!(
            Event::parse(&[0x13, 9, 2, 1, 0, 3, 0, 2, 0, 1, 0]).unwrap(),
            Event::NumberOfCompletedPackets { completed: vec![(1, 3), (2, 1)] }
        );
    }

    #[test]
    fn both_encryption_change_versions() {
        let on = |aes_ccm, key_size| Event::EncryptionChange { status: 0, handle: 1, on: true, aes_ccm, key_size };
        assert_eq!(Event::parse(&[0x08, 4, 0, 1, 0, 1]).unwrap(), on(false, None));
        assert_eq!(Event::parse(&[0x59, 5, 0, 1, 0, 2, 16]).unwrap(), on(true, Some(16)));
    }

    #[test]
    fn answers_to_an_inquiry() {
        let addr = [0x02, 0, 0, 0xD0, 0xA2, 0];
        let found = |rssi, name: Option<&str>| Event::InquiryResult {
            devices: vec![Inquired {
                addr: ADDR,
                class: 0x240404,
                rssi,
                name: name.map(Into::into),
                repetition: 1,
                clock_offset: 0x1234,
            }],
        };
        let event = |code: u8, body: &[&[u8]]| {
            let body = body.concat();
            Event::parse(&[&[code, body.len() as u8][..], &body].concat()).unwrap()
        };
        let class = [0x04, 0x04, 0x24, 0x34, 0x12];
        assert_eq!(event(0x02, &[&[1], &addr, &[1, 0, 0], &class]), found(None, None));
        assert_eq!(event(0x22, &[&[1], &addr, &[1, 0], &class, &[0xD8]]), found(Some(-40), None));
        // Service classes, a short name, the whole one, then padding
        let eir = [&[3, 3, 0x0B, 0x11, 2, 8, b'H', 3, 9, b'H', b'i'][..], &[0; 229]].concat();
        let extended = event(0x2F, &[&[1], &addr, &[1, 0], &class, &[0xD8], &eir]);
        assert_eq!(extended, found(Some(-40), Some("Hi")));
        assert_eq!(format!("{extended:?}"), "InquiryResult(1 devices)");
        // A length beyond the data
        assert_eq!(name_of(&[2, 8, b'H', 200, 9, b'x']).as_deref(), Some("H"));
        assert_eq!(
            event(0x07, &[&[0], &addr, b"Hi\0x"]),
            Event::RemoteName { status: 0, addr: ADDR, name: "Hi".into() }
        );
    }

    #[test]
    fn what_is_told_of_the_other_controller() {
        assert_eq!(
            Event::parse(&[0x0C, 8, 0, 1, 0, 12, 0x94, 0, 2, 1]).unwrap(),
            Event::RemoteVersion { status: 0, handle: 1, lmp: 12, company: 0x94, subversion: 0x0102 }
        );
        assert_eq!(
            Event::parse(&[0x0B, 11, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8]).unwrap(),
            Event::RemoteFeatures { status: 0, handle: 1, features: [1, 2, 3, 4, 5, 6, 7, 8] }
        );
        assert_eq!(
            Event::parse(&[0x14, 6, 0, 1, 0, 2, 0x20, 3]).unwrap(),
            Event::ModeChange { status: 0, handle: 1, mode: 2, interval: 800 }
        );
        assert_eq!(
            Event::parse(&[0x1D, 5, 0, 1, 0, 0x18, 0xCC]).unwrap(),
            Event::PacketTypes { status: 0, handle: 1, types: 0xCC18 }
        );
        let mut qos = vec![0x0D, 21, 0x11, 1, 0];
        qos.resize(23, 0);
        assert_eq!(Event::parse(&qos).unwrap(), Event::QosSetup { status: 0x11, handle: 1 });
    }

    #[test]
    fn a_key_is_not_in_debug_output() {
        let mut p = vec![0x18, 23, 0x02, 0, 0, 0xD0, 0xA2, 0];
        p.extend_from_slice(&[0x5A; 16]);
        p.push(4);
        let e = Event::parse(&p).unwrap();
        assert_eq!(e, Event::LinkKeyNotification { addr: ADDR, key: [0x5A; 16], key_type: 4 });
        assert_eq!(format!("{e:?}"), "LinkKeyNotification(type 4)");
        let e = Event::parse(&[0x3B, 10, 0x02, 0, 0, 0xD0, 0xA2, 0, 0x40, 0xE2, 0x01, 0]).unwrap();
        assert_eq!(e, Event::UserPasskeyNotification { addr: ADDR, passkey: 123_456 });
        assert_eq!(format!("{e:?}"), "UserPasskeyNotification");
    }

    #[test]
    fn every_event_cut_short_is_an_error_not_a_panic() {
        for code in 0..=0xFFu8 {
            for len in 0..40usize {
                let mut p = vec![code, len as u8];
                p.resize(2 + len, 0xFF);
                let _ = Event::parse(&p);
                p.truncate(1 + len);
                if len > 0 {
                    assert_eq!(Event::parse(&p), Err(ParseError::Truncated));
                }
            }
        }
    }
}
