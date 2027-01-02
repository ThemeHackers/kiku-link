//! Advertising with the older commands, which have one set, and with
//! extended ones (7.8.5 to 7.8.9, 7.8.52 to 7.8.60).

use super::addresses::Peer;
use super::periodic::Train;
use super::{Controller, LeTimer};
use crate::codes::{error, le_event};
use crate::commands as cmd;
use crate::controller::{SLOT, Timer};
use crate::message::{Advertisement, Advertising};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Fault, LeAddr, LeParameters, Message, Role, Time};

/// The set of the older commands: no handle of an extended one
pub const LEGACY: u8 = 0xFF;
const LAST_HANDLE: u8 = 0xEF;
const SETS: usize = 4;
/// Bytes of data in legacy PDUs, and in extended ones altogether
const LEGACY_DATA: usize = 31;
pub const EXTENDED_DATA: usize = 1650;

// Properties of a set
pub const CONNECTABLE: u16 = 1;
pub const SCANNABLE: u16 = 1 << 1;
pub const DIRECTED: u16 = 1 << 2;
const HIGH_DUTY: u16 = 1 << 3;
pub const LEGACY_PDUS: u16 = 1 << 4;
const ANONYMOUS: u16 = 1 << 5;
const WITH_TX_POWER: u16 = 1 << 6;

/// Advertising types of the older command, as properties
const TYPES: [u16; 5] = [0x13, 0x1D, 0x12, 0x10, 0x15];
/// High duty cycle: so often, and for so long
const HIGH_DUTY_INTERVAL: Time = Time::from_micros(3750);
const HIGH_DUTY_LASTS: Time = Time::from_millis(1280);

pub struct Set {
    properties: u16,
    interval: Time,
    own_type: u8,
    peer: LeAddr,
    /// Bit 0: only devices of the accept list get a scan response; bit 1:
    /// only those can connect
    filter: u8,
    tx_power: i8,
    secondary_phy: u8,
    sid: u8,
    notifies_scans: bool,
    random: Option<BdAddr>,
    data: Vec<u8>,
    scan_response: Vec<u8>,
    run: Option<Run>,
    /// Its periodic advertising
    pub train: Option<Train>,
}

struct Run {
    id: u64,
    events: u8,
    /// 0: no limit
    max_events: u8,
}

impl Set {
    fn new() -> Set {
        Set {
            properties: TYPES[0],
            // 1.28 s (7.8.5)
            interval: Time::from_millis(1280),
            own_type: 0,
            peer: LeAddr { addr: BdAddr([0; 6]), random: false },
            filter: 0,
            tx_power: 0,
            secondary_phy: 1,
            sid: 0,
            notifies_scans: false,
            random: None,
            data: Vec::new(),
            scan_response: Vec::new(),
            run: None,
            train: None,
        }
    }

    /// Only plain extended advertisements tell of periodic advertising
    /// (7.8.61)
    pub fn can_be_periodic(&self) -> bool {
        !self.has(CONNECTABLE | SCANNABLE | LEGACY_PDUS | ANONYMOUS)
    }

    /// Neither advertising nor periodic advertising is enabled
    fn is_idle(&self) -> bool {
        !self.runs() && !self.train.as_ref().is_some_and(Train::enabled)
    }

    pub fn runs(&self) -> bool {
        self.run.is_some()
    }

    pub fn is_run(&self, id: u64) -> bool {
        self.run.as_ref().is_some_and(|r| r.id == id)
    }

    pub fn uses_accept_list(&self) -> bool {
        self.runs() && self.filter != 0
    }

    fn has(&self, property: u16) -> bool {
        self.properties & property != 0
    }
}

impl Controller {
    pub(super) fn legacy_advertising_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let set = self.le.sets.entry(LEGACY).or_insert_with(Set::new);
        let status = match opcode {
            cmd::LE_READ_ADVERTISING_TX_POWER => {
                self.complete(opcode, Params::new().u8(error::SUCCESS).u8(0));
                return Some(());
            }
            cmd::LE_SET_ADVERTISING_PARAMETERS => {
                let (interval, _max) = (r.u16()?, r.u16()?);
                let properties = *TYPES.get(usize::from(r.u8()?))?;
                let own_type = r.u8().filter(|&t| t <= 3)?;
                let (peer, _channels, filter) = (r.le_addr()?, r.u8()?, r.u8().filter(|&f| f <= 3)?);
                let high_duty = properties & HIGH_DUTY != 0;
                if !high_duty && !(0x20..=0x4000).contains(&interval) {
                    return None;
                }
                if set.runs() {
                    error::COMMAND_DISALLOWED
                } else {
                    let interval = if high_duty { HIGH_DUTY_INTERVAL } else { SLOT * u32::from(interval) };
                    let (data, scan_response) = (std::mem::take(&mut set.data), std::mem::take(&mut set.scan_response));
                    *set = Set { properties, interval, own_type, peer, filter, data, scan_response, ..Set::new() };
                    error::SUCCESS
                }
            }
            cmd::LE_SET_ADVERTISING_DATA | cmd::LE_SET_SCAN_RESPONSE_DATA => {
                let length = r.u8().filter(|&n| usize::from(n) <= LEGACY_DATA)?;
                let data = r.bytes(length.into())?.to_vec();
                if opcode == cmd::LE_SET_ADVERTISING_DATA {
                    set.data = data
                } else {
                    set.scan_response = data
                }
                error::SUCCESS
            }
            _ => {
                let on = r.u8().filter(|&v| v <= 1)? != 0;
                if on {
                    self.start_advertising(opcode, &[(LEGACY, Time::ZERO, 0)]);
                    return Some(());
                }
                set.run = None;
                error::SUCCESS
            }
        };
        self.answer(opcode, status);
        Some(())
    }

    pub(super) fn extended_advertising_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let ok = Params::new().u8(error::SUCCESS);
        let result = match opcode {
            cmd::LE_READ_MAXIMUM_ADVERTISING_DATA_LENGTH => ok.u16(EXTENDED_DATA as u16),
            cmd::LE_READ_NUMBER_OF_ADVERTISING_SETS => ok.u8(SETS as u8),
            cmd::LE_CLEAR_ADVERTISING_SETS => {
                if !self.le.sets.values().all(Set::is_idle) {
                    Params::new().u8(error::COMMAND_DISALLOWED)
                } else {
                    self.le.sets.clear();
                    ok
                }
            }
            cmd::LE_SET_EXTENDED_ADVERTISING_ENABLE => {
                let (on, count) = (r.u8().filter(|&v| v <= 1)? != 0, r.u8()?);
                let sets = (0..count).map(|_| {
                    let (handle, duration, max_events) = (r.u8()?, r.u16()?, r.u8()?);
                    Some((handle, Time::from_millis(10) * u32::from(duration), max_events))
                });
                let sets: Vec<_> = sets.collect::<Option<_>>()?;
                if on {
                    if sets.is_empty() {
                        return None;
                    }
                    self.start_advertising(opcode, &sets);
                    return Some(());
                }
                if sets.iter().any(|s| !self.le.sets.contains_key(&s.0)) {
                    Params::new().u8(error::UNKNOWN_ADVERTISING_SET)
                } else {
                    for (handle, set) in &mut self.le.sets {
                        // No set named: all of them
                        if sets.is_empty() || sets.iter().any(|s| s.0 == *handle) {
                            set.run = None;
                        }
                    }
                    ok
                }
            }
            _ => {
                let handle = r.u8().filter(|&h| h <= LAST_HANDLE)?;
                if opcode == cmd::LE_SET_EXTENDED_ADVERTISING_PARAMETERS {
                    let status = self.extended_parameters(handle, r)?;
                    let power = self.le.sets.get(&handle).map_or(0, |s| s.tx_power);
                    Params::new().u8(status).u8(power as u8)
                } else {
                    Params::new().u8(self.change_set(opcode, handle, r)?)
                }
            }
        };
        self.complete(opcode, result);
        Some(())
    }

    fn extended_parameters(&mut self, handle: u8, mut r: Reader<'_>) -> Option<u8> {
        let (properties, interval, _max) = (r.u16()?, r.u24().filter(|&i| i >= 0x20)?, r.u24()?);
        let (_channels, own_type, peer) = (r.u8()?, r.u8().filter(|&t| t <= 3)?, r.le_addr()?);
        let (filter, tx_power) = (r.u8().filter(|&f| f <= 3)?, r.u8()? as i8);
        let (primary_phy, _skip, secondary_phy) = (r.u8()?, r.u8()?, r.u8()?);
        let (sid, notifies_scans) = (r.u8().filter(|&s| s <= 0x0F)?, r.u8()? != 0);
        let legacy = properties & LEGACY_PDUS != 0;
        let possible = if legacy {
            TYPES.contains(&properties)
        } else {
            properties & (CONNECTABLE | SCANNABLE) != CONNECTABLE | SCANNABLE && properties & HIGH_DUTY == 0
        };
        if !possible {
            return None;
        }
        // Neither anonymous advertisements nor the coded PHY
        if properties & ANONYMOUS != 0 || primary_phy != 1 || !legacy && !(1..=2).contains(&secondary_phy) {
            return Some(error::UNSUPPORTED_PARAMETER);
        }
        let count = self.le.sets.len();
        let old = match self.le.sets.get_mut(&handle) {
            Some(set) if set.runs() => return Some(error::COMMAND_DISALLOWED),
            Some(set) => std::mem::replace(set, Set::new()),
            None if count == SETS => return Some(error::MEMORY_CAPACITY_EXCEEDED),
            None => Set::new(),
        };
        let high_duty = properties & HIGH_DUTY != 0;
        let set = Set {
            properties,
            interval: if high_duty { HIGH_DUTY_INTERVAL } else { SLOT * interval },
            own_type,
            peer,
            filter,
            // 0x7F: no preference
            tx_power: if tx_power == 0x7F { 0 } else { tx_power },
            secondary_phy: if legacy { 0 } else { secondary_phy },
            // Legacy PDUs carry none
            sid: if legacy { 0xFF } else { sid },
            notifies_scans,
            ..old
        };
        self.le.sets.insert(handle, set);
        Some(error::SUCCESS)
    }

    fn change_set(&mut self, opcode: u16, handle: u8, mut r: Reader<'_>) -> Option<u8> {
        let Some(set) = self.le.sets.get_mut(&handle) else { return Some(error::UNKNOWN_ADVERTISING_SET) };
        match opcode {
            cmd::LE_REMOVE_ADVERTISING_SET => {
                if !set.is_idle() {
                    return Some(error::COMMAND_DISALLOWED);
                }
                self.le.sets.remove(&handle);
            }
            cmd::LE_SET_ADVERTISING_SET_RANDOM_ADDRESS => {
                let address = r.addr()?;
                if set.runs() && set.has(CONNECTABLE) {
                    return Some(error::COMMAND_DISALLOWED);
                }
                set.random = Some(address);
            }
            _ => {
                let (operation, _fragments, length) = (r.u8().filter(|&o| o <= 4)?, r.u8()?, r.u8()?);
                let piece = r.bytes(length.into())?;
                let legacy = set.has(LEGACY_PDUS);
                if legacy && (operation != 3 || piece.len() > LEGACY_DATA) {
                    return None;
                }
                if set.runs() && operation < 3 {
                    return Some(error::COMMAND_DISALLOWED);
                }
                let data = if opcode == cmd::LE_SET_EXTENDED_ADVERTISING_DATA {
                    &mut set.data
                } else {
                    &mut set.scan_response
                };
                match operation {
                    // The first piece, or all of it
                    1 | 3 => *data = piece.to_vec(),
                    // Unchanged
                    4 => {}
                    _ if data.len() + piece.len() > EXTENDED_DATA => return Some(error::MEMORY_CAPACITY_EXCEEDED),
                    _ => data.extend_from_slice(piece),
                }
            }
        }
        Some(error::SUCCESS)
    }

    /// The sets with how long and how often each advertises at most; zero:
    /// no limit
    fn start_advertising(&mut self, opcode: u16, sets: &[(u8, Time, u8)]) {
        for (handle, ..) in sets {
            let Some(set) = self.le.sets.get(handle) else {
                self.answer(opcode, error::UNKNOWN_ADVERTISING_SET);
                return;
            };
            if set.own_type & 1 != 0 && self.random_address_of(*handle).is_none() {
                self.answer(opcode, error::INVALID_PARAMETERS);
                return;
            }
            // Only the response of an extended scannable set has data
            if set.has(SCANNABLE) && !set.has(LEGACY_PDUS) && set.scan_response.is_empty() {
                self.answer(opcode, error::COMMAND_DISALLOWED);
                return;
            }
        }
        self.answer(opcode, error::SUCCESS);
        for &(handle, lasts, max_events) in sets {
            let id = self.next_count();
            let set = self.le.sets.get_mut(&handle).expect("found above");
            set.run = Some(Run { id, events: 0, max_events });
            let lasts = if set.has(HIGH_DUTY) && (lasts.is_zero() || lasts > HIGH_DUTY_LASTS) {
                HIGH_DUTY_LASTS
            } else {
                lasts
            };
            if !lasts.is_zero() {
                self.start_timer(lasts, Timer::Le(LeTimer::AdvertisingEnds(handle, id)));
            }
            self.advertise(handle, id);
            self.start_train(handle);
        }
    }

    fn random_address_of(&self, handle: u8) -> Option<BdAddr> {
        if handle == LEGACY { self.le.addresses.random } else { self.le.sets.get(&handle)?.random }
    }

    pub(super) fn advertise(&mut self, handle: u8, id: u64) {
        let Some(set) = self.le.sets.get_mut(&handle) else { return };
        let Some(run) = set.run.as_mut().filter(|r| r.id == id) else { return };
        if run.max_events != 0 && run.events == run.max_events {
            self.advertising_ended(handle, error::LIMIT_REACHED);
            return;
        }
        run.events = run.events.saturating_add(1);
        let interval = set.interval;
        if let Some(advertisement) = self.advertisement(handle, false) {
            self.send_to_all(Message::Advertisement(advertisement));
        }
        self.start_timer(interval, Timer::Le(LeTimer::Advertise(handle, id)));
    }

    pub(super) fn advertisement(&mut self, handle: u8, is_scan_response: bool) -> Option<Advertisement> {
        let random = self.random_address_of(handle);
        let (own_type, peer) = self.le.sets.get(&handle).map(|s| (s.own_type, s.peer))?;
        let advertiser = self.own_address(own_type, random, Some(peer))?;
        let set = &self.le.sets[&handle];
        Some(Advertisement {
            handle,
            advertiser,
            properties: set.properties,
            target: set.has(DIRECTED).then_some(set.peer),
            is_scan_response,
            data: if is_scan_response {
                set.scan_response.clone()
            } else if set.has(DIRECTED) && set.has(LEGACY_PDUS) || set.has(SCANNABLE) && !set.has(LEGACY_PDUS) {
                // Such PDUs have no room for data
                Vec::new()
            } else {
                set.data.clone()
            },
            secondary_phy: if handle == LEGACY { 0 } else { set.secondary_phy },
            sid: if handle == LEGACY { 0xFF } else { set.sid },
            tx_power: set.has(WITH_TX_POWER).then_some(set.tx_power),
            periodic_interval: set.train.as_ref().and_then(Train::on_air),
            rssi: self.config.le.as_ref()?.rssi,
        })
    }

    /// Advertising of a set ended without a connection
    pub(super) fn advertising_ended(&mut self, handle: u8, status: u8) {
        let Some(set) = self.le.sets.get_mut(&handle) else { return };
        let events = set.run.take().map_or(0, |r| r.events);
        if handle == LEGACY {
            self.le_connection_failed(status, Role::Peripheral);
        } else {
            self.set_terminated(status, handle, 0, events);
        }
    }

    pub(super) fn on_scan_request(&mut self, from: BdAddr, handle: u8, scanner: LeAddr) {
        let Some(scanner) = self.recognise(scanner) else { return };
        let Some(set) = self.le.sets.get(&handle).filter(|s| s.runs() && s.has(SCANNABLE)) else { return };
        if set.filter & 1 != 0 && !self.accepts(&scanner) {
            return;
        }
        let notifies = set.notifies_scans;
        if let Some(response) = self.advertisement(handle, true) {
            self.send(from, Advertising::ScanResponse(response));
        }
        if notifies {
            self.le_event(le_event::SCAN_REQUEST_RECEIVED, scanner.params(Params::new().u8(handle)));
        }
    }

    pub(super) fn on_connect_request(&mut self, from: BdAddr, handle: u8, initiator: LeAddr, parameters: LeParameters) {
        let Some(peer) = self.recognise(initiator) else { return };
        if !self.can_connect(handle, &peer) || self.le.links.contains_key(&from) {
            return;
        }
        if self.take_fault(|f| *f == Fault::LeConnectsUnheard).is_some() {
            return;
        }
        let Some(own) = self.advertisement(handle, false).map(|a| a.advertiser) else { return };
        let run = self.le.sets.get_mut(&handle).and_then(|s| s.run.take());
        self.send(from, Advertising::Connected { advertiser: own, parameters });
        let connection = self.le_connected(from, &peer, own, Role::Peripheral, parameters);
        if handle != LEGACY {
            self.set_terminated(error::SUCCESS, handle, connection, run.map_or(0, |r| r.events));
        }
    }

    fn can_connect(&self, handle: u8, peer: &Peer) -> bool {
        self.le.sets.get(&handle).is_some_and(|set| {
            // A directed advertisement does not ask the accept list
            let allowed = if set.has(DIRECTED) { peer.is(set.peer) } else { set.filter & 2 == 0 || self.accepts(peer) };
            set.runs() && set.has(CONNECTABLE) && allowed
        })
    }
}
