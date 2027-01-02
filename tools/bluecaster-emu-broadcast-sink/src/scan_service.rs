//! The Broadcast Audio Scan Service (BASS 1.0): an assistant tells the
//! receiver which broadcast to play, and sees how it goes.

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::{Address, Host};

pub const UUID: u16 = 0x184F;
const CONTROL_POINT: u16 = 0x2BC7;
const RECEIVE_STATE: u16 = 0x2BC8;
/// The number of the one source the receiver can have
pub const SOURCE_ID: u8 = 1;
/// Any stream of a subgroup
const NO_PREFERENCE: u32 = 0xFFFF_FFFF;

/// Error codes of the service (BASS 1.6)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    OpcodeNotSupported = 0x80,
    InvalidSourceId = 0x81,
}

/// The broadcast an assistant named
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub advertiser: Address,
    pub sid: u8,
    pub broadcast_id: u32,
}

/// What of it to play
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wish {
    /// 0: do not follow the periodic advertising, 1 and 2: do
    pub train: u8,
    /// The streams, a bit each, by subgroup
    pub masks: Vec<u32>,
}

impl Wish {
    /// The streams it names, whether they exist or not
    fn named(&self) -> Vec<u8> {
        (1..=31).filter(|&index| self.masks.iter().any(|&mask| wants(mask, index))).collect()
    }
}

/// Whether a stream is one of a BIS_Sync value
pub fn wants(mask: u32, index: u8) -> bool {
    mask == NO_PREFERENCE || (1..=31).contains(&index) && mask >> (index - 1) & 1 != 0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// The assistant scans for the receiver, or no longer does
    Scan(bool),
    Add(Source, Wish),
    Modify(u8, Wish),
    Remove(u8),
}

impl Operation {
    /// Nothing may be left over
    pub fn read(value: &[u8]) -> Option<Operation> {
        let (&opcode, mut rest) = value.split_first()?;
        let r = &mut rest;
        let operation = match opcode {
            0 | 1 => Operation::Scan(opcode == 1),
            2 => {
                let random = byte(r).filter(|&kind| kind <= 1)? != 0;
                let advertiser = Address::from_wire(take(r, 6)?.try_into().ok()?, random);
                let sid = byte(r).filter(|&sid| sid <= 0x0F)?;
                let broadcast_id = little_endian(take(r, 3)?);
                Operation::Add(Source { advertiser, sid, broadcast_id }, wish(r)?)
            }
            3 => Operation::Modify(byte(r)?, wish(r)?),
            5 => Operation::Remove(byte(r)?),
            _ => return None,
        };
        rest.is_empty().then_some(operation)
    }

    /// As in the tests of BlueCaster: what is to be played is the number of
    /// PA_Sync and the numbers of the streams
    pub fn text(&self) -> String {
        let asked = |wish: &Wish| {
            let named = wish.named().iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
            format!("PA {}, BIS {}", wish.train, if named.is_empty() { "none" } else { &named })
        };
        match self {
            Operation::Scan(true) => "REMOTE_SCAN_STARTED".into(),
            Operation::Scan(false) => "REMOTE_SCAN_STOPPED".into(),
            Operation::Add(_, wish) => format!("ADD_SOURCE {}", asked(wish)),
            Operation::Modify(_, wish) => format!("MODIFY_SOURCE {}", asked(wish)),
            Operation::Remove(_) => "REMOVE_SOURCE".into(),
        }
    }
}

fn take<'a>(data: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (taken, rest) = data.split_at_checked(length)?;
    *data = rest;
    Some(taken)
}

fn byte(data: &mut &[u8]) -> Option<u8> {
    take(data, 1).map(|b| b[0])
}

fn little_endian(bytes: &[u8]) -> u32 {
    bytes.iter().rev().fold(0, |n, &b| n << 8 | u32::from(b))
}

/// PA_Sync, the interval and the subgroups with their metadata
fn wish(r: &mut &[u8]) -> Option<Wish> {
    let train = byte(r).filter(|&sync| sync <= 2)?;
    let _interval = take(r, 2)?;
    let mut masks = Vec::new();
    for _ in 0..byte(r)? {
        masks.push(little_endian(take(r, 4)?));
        let length = byte(r)?;
        take(r, length.into())?;
    }
    Some(Wish { train, masks })
}

/// The service, once it is offered
pub struct ScanService {
    pub control_point: u16,
    state: u16,
}

impl ScanService {
    pub fn offer(host: &mut Host) -> ScanService {
        let value = |uuid, properties| Characteristic {
            uuid,
            properties,
            protected: true,
            value: Vec::new(),
            descriptors: Vec::new(),
        };
        let characteristics = vec![
            value(CONTROL_POINT, property::WRITE | property::WRITE_WITHOUT_RESPONSE),
            value(RECEIVE_STATE, property::READ | property::NOTIFY),
        ];
        let handles = host.add_service(Service { uuid: UUID, characteristics });
        host.ask_before_writing(handles[0]);
        ScanService { control_point: handles[0], state: handles[1] }
    }

    /// `playing`: the streams the receiver hears; None: there is no source
    pub fn tell(&self, host: &mut Host, source: Option<&Source>, wish: &Wish, synced: bool, playing: &[u8]) {
        let state = source.map_or(Vec::new(), |source| receive_state(source, wish, synced, playing));
        host.set_value(self.state, &state);
    }
}

fn receive_state(source: &Source, wish: &Wish, synced: bool, playing: &[u8]) -> Vec<u8> {
    let mut state = vec![SOURCE_ID];
    state.extend(source.advertiser.with_type());
    state.push(source.sid);
    state.extend(&source.broadcast_id.to_le_bytes()[..3]);
    // Synchronized to periodic advertising, or not; not encrypted
    state.extend([if synced { 2 } else { 0 }, 0, wish.masks.len() as u8]);
    for &mask in &wish.masks {
        let heard =
            playing.iter().filter(|&&index| wants(mask, index)).fold(0, |bits, index| bits | 1u32 << (index - 1));
        state.extend(heard.to_le_bytes());
        // No metadata
        state.push(0);
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADVERTISER: Address = Address { bytes: [0x00, 0xA2, 0xD0, 0, 0, 1], random: false };

    fn add(train: u8, masks: &[u32]) -> Vec<u8> {
        let mut value = vec![2, 0, 1, 0, 0, 0xD0, 0xA2, 0, 5, 0x56, 0x34, 0x12, train, 0xFF, 0xFF, masks.len() as u8];
        for mask in masks {
            value.extend(mask.to_le_bytes());
            value.extend([1, 0]);
        }
        value
    }

    #[test]
    fn operations_are_read_and_told() {
        let source = Source { advertiser: ADVERTISER, sid: 5, broadcast_id: 0x12_3456 };
        let wish = Wish { train: 2, masks: vec![0b1000, 0] };
        let read = Operation::read(&add(2, &[0b1000, 0])).unwrap();
        assert_eq!(read, Operation::Add(source, wish));
        assert_eq!(read.text(), "ADD_SOURCE PA 2, BIS 4");
        let modify = Operation::read(&[3, 1, 0, 0xFF, 0xFF, 1, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(modify, Operation::Modify(1, Wish { train: 0, masks: vec![0] }));
        assert_eq!(modify.text(), "MODIFY_SOURCE PA 0, BIS none");
        assert_eq!(Operation::read(&[5, 1]).unwrap().text(), "REMOVE_SOURCE");
        assert_eq!(Operation::read(&[1]), Some(Operation::Scan(true)));
        // Too long, too short, an operation it does not know
        assert_eq!(Operation::read(&[5, 1, 0]), None);
        let whole = add(2, &[1]);
        assert!((0..whole.len()).all(|n| Operation::read(&whole[..n]).is_none()));
        assert_eq!(Operation::read(&[9]), None);
    }

    #[test]
    fn no_preference_is_every_stream() {
        assert!(wants(NO_PREFERENCE, 1) && wants(NO_PREFERENCE, 31));
        assert!(wants(0b1000, 4) && !wants(0b1000, 3) && !wants(0b1000, 0));
    }

    #[test]
    fn the_state_names_the_streams_that_play() {
        let source = Source { advertiser: ADVERTISER, sid: 5, broadcast_id: 0x12_3456 };
        let wish = Wish { train: 2, masks: vec![0b1001, NO_PREFERENCE] };
        let state = receive_state(&source, &wish, true, &[4]);
        let head = [1, 0, 1, 0, 0, 0xD0, 0xA2, 0, 5, 0x56, 0x34, 0x12, 2, 0, 2];
        assert_eq!(state, [&head[..], &[8, 0, 0, 0, 0], &[8, 0, 0, 0, 0]].concat());
    }
}
