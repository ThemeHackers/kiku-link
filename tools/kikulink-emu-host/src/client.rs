//! A GATT client: requests that take several steps (Core Vol 3 Part G, 4).

use std::fmt;
use std::time::{Duration, Instant};

use crate::gatt_server::{self, CHARACTERISTIC, CLIENT_CONFIGURATION, DATABASE_HASH, PRIMARY_SERVICE, code, error};
use crate::runtime::{Application, Runtime};
use crate::wire::Reader;
use crate::{Failure, Reply};

/// Why a request failed
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GattError {
    Failed(Failure),
    /// The server answered with this error code
    Refused(u8),
    WrongAnswer,
}

impl fmt::Display for GattError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GattError::Failed(why) => why.fmt(f),
            GattError::Refused(code) => write!(f, "the GATT server refused it, error 0x{code:02x}"),
            GattError::WrongAnswer => f.write_str("a wrong answer from the GATT server"),
        }
    }
}

impl From<Failure> for GattError {
    fn from(why: Failure) -> GattError {
        GattError::Failed(why)
    }
}

/// The handles of a service
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub first: u16,
    pub last: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// None: one of 128 bits
    pub uuid: Option<u16>,
    pub properties: u8,
    /// The handle of the value
    pub handle: u16,
    /// Handle and UUID
    pub descriptors: Vec<(u16, u16)>,
}

/// Asks the GATT server on a link, for as long as `deadline` allows
pub struct Gatt<'a, A> {
    pub runtime: &'a Runtime<A>,
    pub link: u16,
    pub deadline: Instant,
}

impl<A: Application> Gatt<'_, A> {
    fn request(&self, request: &[u8]) -> Result<Vec<u8>, GattError> {
        let left = self.deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
        let reply = self.runtime.ask(left, |host| host.att_request(self.link, request))?;
        let Reply::Bytes(answer) = reply else { return Err(GattError::WrongAnswer) };
        match answer.as_slice() {
            [code::ERROR, _, _, _, error] => Err(GattError::Refused(*error)),
            [kind, ..] if *kind == request[0] + 1 => Ok(answer),
            _ => Err(GattError::WrongAnswer),
        }
    }

    /// Agrees on longer packets
    pub fn exchange_mtu(&self) -> Result<(), GattError> {
        let [low, high] = self.runtime.with(|_, host| host.database.mtu).to_le_bytes();
        match self.request(&[code::MTU_REQUEST, low, high]) {
            // It stays with the short ones
            Ok(_) | Err(GattError::Refused(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The UUIDs of all primary services, in hex as Bluetooth writes them
    pub fn services(&self) -> Result<Vec<String>, GattError> {
        let mut found = Vec::new();
        let kind = PRIMARY_SERVICE.to_le_bytes();
        self.all(Range { first: 1, last: u16::MAX }, code::READ_BY_GROUP, &kind, |answer| {
            let (&length, entries) = answer.split_first().filter(|(n, _)| **n > 4)?;
            let mut last = None;
            for entry in entries.chunks_exact(length.into()) {
                let mut r = Reader(entry);
                last = (r.u16()?, r.u16()?).1.into();
                found.push(r.rest().iter().rev().map(|b| format!("{b:02X}")).collect());
            }
            last
        })?;
        Ok(found)
    }

    /// The first primary service with a UUID
    pub fn find_service(&self, uuid: u16) -> Result<Option<Range>, GattError> {
        let kind = PRIMARY_SERVICE.to_le_bytes();
        let request = [&[code::FIND_BY_VALUE, 1, 0, 0xFF, 0xFF][..], &kind, &uuid.to_le_bytes()].concat();
        let answer = match self.request(&request) {
            Err(GattError::Refused(error::NOT_FOUND)) => return Ok(None),
            answer => answer?,
        };
        let mut r = Reader(&answer[1..]);
        let (first, last) = r.u16().zip(r.u16()).ok_or(GattError::WrongAnswer)?;
        Ok(Some(Range { first, last }))
    }

    /// Repeats a request for a range of handles until nothing is left in it
    fn all(
        &self,
        range: Range,
        code: u8,
        rest: &[u8],
        mut take: impl FnMut(&[u8]) -> Option<u16>,
    ) -> Result<(), GattError> {
        let mut first = range.first;
        while first <= range.last {
            let request = [&[code][..], &first.to_le_bytes(), &range.last.to_le_bytes(), rest].concat();
            let answer = match self.request(&request) {
                Err(GattError::Refused(error::NOT_FOUND)) => return Ok(()),
                answer => answer?,
            };
            let last = take(&answer[1..]).filter(|last| *last >= first).ok_or(GattError::WrongAnswer)?;
            let Some(next) = last.checked_add(1) else { return Ok(()) };
            first = next;
        }
        Ok(())
    }

    pub fn characteristics(&self, service: Range) -> Result<Vec<Found>, GattError> {
        let mut found: Vec<Found> = Vec::new();
        self.all(service, code::READ_BY_TYPE, &CHARACTERISTIC.to_le_bytes(), |answer| {
            let (&length, entries) = answer.split_first().filter(|(n, _)| **n >= 7)?;
            let mut last = None;
            for entry in entries.chunks_exact(length.into()) {
                let mut r = Reader(entry);
                let (declaration, properties, handle) = (r.u16()?, r.u8()?, r.u16()?);
                let uuid = r.rest().try_into().ok().map(u16::from_le_bytes);
                found.push(Found { uuid, properties, handle, descriptors: Vec::new() });
                last = Some(declaration);
            }
            last
        })?;
        for i in 0..found.len() {
            // They end where the next characteristic starts
            let last = found.get(i + 1).map_or(service.last, |next| next.handle.saturating_sub(2));
            let range = Range { first: found[i].handle.saturating_add(1), last };
            let descriptors = &mut found[i].descriptors;
            self.all(range, code::FIND_INFORMATION, &[], |answer| {
                let (&format, entries) = answer.split_first()?;
                let length = if format == 1 { 4 } else { 18 };
                let mut last = None;
                for entry in entries.chunks_exact(length) {
                    let mut r = Reader(entry);
                    let handle = r.u16()?;
                    if format == 1 {
                        descriptors.push((handle, r.u16()?));
                    }
                    last = Some(handle);
                }
                last
            })?;
        }
        Ok(found)
    }

    /// Handle and UUID of all attributes; None: one of 128 bits
    fn attributes(&self) -> Result<Vec<(u16, Option<u16>)>, GattError> {
        let mut found = Vec::new();
        self.all(Range { first: 1, last: u16::MAX }, code::FIND_INFORMATION, &[], |answer| {
            let (&format, entries) = answer.split_first()?;
            let mut last = None;
            for entry in entries.chunks_exact(if format == 1 { 4 } else { 18 }) {
                let mut r = Reader(entry);
                let handle = r.u16()?;
                found.push((handle, r.rest().try_into().ok().map(u16::from_le_bytes)));
                last = Some(handle);
            }
            last
        })?;
        Ok(found)
    }

    /// The Database Hash the server gives, if it has one, and the one its
    /// attributes make
    pub fn database_hashes(&self) -> Result<(Option<Vec<u8>>, [u8; 16]), GattError> {
        let attributes = self.attributes()?;
        let mut values = Vec::new();
        for (handle, kind) in attributes {
            // The values of the others do not count, and may not be readable
            let value = match kind {
                Some(0x2800..=0x2803 | 0x2900) => self.read(handle)?,
                _ => Vec::new(),
            };
            values.extend(kind.map(|kind| (handle, kind, value)));
        }
        let place = values.iter().find(|(_, kind, _)| *kind == DATABASE_HASH).map(|(handle, ..)| *handle);
        let given = place.map(|handle| self.read(handle)).transpose()?;
        Ok((given, gatt_server::hash(values.iter().map(|(handle, kind, value)| (*handle, *kind, value.as_slice())))))
    }

    /// Reads as much of a value as fits in one packet
    pub fn read_start(&self, handle: u16) -> Result<Vec<u8>, GattError> {
        Ok(self.request(&[&[code::READ], &handle.to_le_bytes()[..]].concat())?.split_off(1))
    }

    /// Reads what comes after `offset`, as much as fits in one packet
    pub fn read_from(&self, handle: u16, offset: u16) -> Result<Vec<u8>, GattError> {
        let request = [&[code::READ_BLOB], &handle.to_le_bytes()[..], &offset.to_le_bytes()].concat();
        Ok(self.request(&request)?.split_off(1))
    }

    /// Reads a value of any length
    pub fn read(&self, handle: u16) -> Result<Vec<u8>, GattError> {
        let mut value = self.read_start(handle)?;
        let full = self.runtime.with(|_, host| host.att_mtu(self.link)).saturating_sub(1);
        let mut last = value.len();
        while last == full && full > 0 {
            let part = match self.read_from(handle, value.len() as u16) {
                // It was just as long as the packets
                Err(GattError::Refused(error::INVALID_OFFSET | 0x0B)) => break,
                part => part?,
            };
            last = part.len();
            value.extend(part);
        }
        Ok(value)
    }

    pub fn write(&self, handle: u16, value: &[u8]) -> Result<(), GattError> {
        self.request(&[&[code::WRITE], &handle.to_le_bytes()[..], value].concat()).map(drop)
    }

    /// Writes without an answer
    pub fn write_command(&self, handle: u16, value: &[u8]) {
        self.runtime.with(|_, host| host.att_command(self.link, handle, value));
    }

    /// Turns on the notifications of a characteristic
    pub fn subscribe(&self, characteristic: &Found) -> Result<(), GattError> {
        let configuration = characteristic.descriptors.iter().find(|(_, uuid)| *uuid == CLIENT_CONFIGURATION);
        let (handle, _) = configuration.ok_or(GattError::Refused(error::NOT_FOUND))?;
        self.write(*handle, &[1, 0])
    }
}
