//! Periodic advertising, and synchronizing to it (7.8.61 to 7.8.63, 7.8.67
//! to 7.8.69, 7.7.65.14 to 7.7.65.16; Vol 6 Part B, 4.4.5.3).
//!
//! A controller that synchronized hears every event of a train. It loses the
//! train when it heard none for the time its host gave.

use super::addresses::Peer;
use super::advertising::EXTENDED_DATA;
use super::{Controller, LeTimer, scanning::NOT_KNOWN};
use crate::codes::{error, le_event};
use crate::commands as cmd;
use crate::controller::Timer;
use crate::message::PeriodicAdvertisement;
use crate::wire::{Params, Reader};
use crate::{BdAddr, LeAddr, Message, Time};

/// In units of 1.25 ms: 7.5 ms
const SHORTEST_INTERVAL: u16 = 6;
/// Bytes of data that fit in one report
const REPORT_DATA: usize = 247;
const LAST_SYNC_HANDLE: u16 = 0x0EFF;

/// The train of an advertising set
pub struct Train {
    /// In units of 1.25 ms
    interval: u16,
    data: Vec<u8>,
    /// The last piece of the data is there
    complete: bool,
    enabled: bool,
    /// It is on air: from the first time the set advertised too
    run: Option<u64>,
}

impl Train {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The interval that advertisements of the set tell
    pub fn on_air(&self) -> Option<u16> {
        self.run.map(|_| self.interval)
    }
}

/// The train this controller is to find
#[derive(Debug, Clone, Copy)]
pub struct Wanted {
    advertiser: LeAddr,
    sid: u8,
    timeout: Time,
}

/// A train this controller hears
pub struct Sync {
    from: BdAddr,
    /// The advertising set there
    set: u8,
    timeout: Time,
    /// The timeout that counts: it began with the last event
    heard: u64,
}

fn sync_established(status: u8, handle: u16, sid: u8, peer: Params, phy: u8, interval: u16) -> Params {
    let params = Params::new().u8(status).u16(handle).u8(sid).bytes(&peer.0);
    // Clock accuracy: 500 ppm at worst
    params.u8(phy).u16(interval).u8(0)
}

impl Controller {
    pub(super) fn periodic_command(&mut self, opcode: u16, r: Reader<'_>) -> Option<()> {
        let status = match opcode {
            cmd::LE_SET_PERIODIC_ADVERTISING_PARAMETERS => self.set_train(r)?,
            cmd::LE_SET_PERIODIC_ADVERTISING_DATA => self.set_train_data(r)?,
            cmd::LE_SET_PERIODIC_ADVERTISING_ENABLE => self.enable_train(r)?,
            _ => return self.train_sync_command(opcode, r),
        };
        self.answer(opcode, status);
        Some(())
    }

    // --- The advertiser

    fn set_train(&mut self, mut r: Reader<'_>) -> Option<u8> {
        let (handle, min, max) = (r.u8()?, r.u16()?, r.u16()?);
        let _properties = r.u16()?;
        if min < SHORTEST_INTERVAL || max < min {
            return None;
        }
        let Some(set) = self.le.sets.get_mut(&handle) else { return Some(error::UNKNOWN_ADVERTISING_SET) };
        if !set.can_be_periodic() {
            return None;
        }
        let old = set.train.take();
        if old.as_ref().is_some_and(Train::enabled) {
            set.train = old;
            return Some(error::COMMAND_DISALLOWED);
        }
        let (data, complete) = old.map_or((Vec::new(), true), |t| (t.data, t.complete));
        set.train = Some(Train { interval: max, data, complete, enabled: false, run: None });
        Some(error::SUCCESS)
    }

    fn set_train_data(&mut self, mut r: Reader<'_>) -> Option<u8> {
        let (handle, operation, length) = (r.u8()?, r.u8().filter(|&o| o <= 4)?, r.u8()?);
        let piece = r.bytes(length.into())?;
        let Some(set) = self.le.sets.get_mut(&handle) else { return Some(error::UNKNOWN_ADVERTISING_SET) };
        let Some(train) = &mut set.train else { return Some(error::COMMAND_DISALLOWED) };
        // The data on air changes at once or not at all
        if train.enabled && operation < 3 {
            return Some(error::COMMAND_DISALLOWED);
        }
        match operation {
            1 | 3 => train.data = piece.to_vec(),
            4 => return Some(error::SUCCESS),
            _ if train.data.len() + piece.len() > EXTENDED_DATA => return Some(error::MEMORY_CAPACITY_EXCEEDED),
            _ => train.data.extend_from_slice(piece),
        }
        train.complete = operation >= 2;
        Some(error::SUCCESS)
    }

    fn enable_train(&mut self, mut r: Reader<'_>) -> Option<u8> {
        let (enable, handle) = (r.u8().filter(|&e| e <= 3)? & 1 != 0, r.u8()?);
        let Some(set) = self.le.sets.get_mut(&handle) else { return Some(error::UNKNOWN_ADVERTISING_SET) };
        let Some(train) = set.train.as_mut().filter(|t| t.complete) else { return Some(error::COMMAND_DISALLOWED) };
        train.enabled = enable;
        if enable {
            self.start_train(handle);
        } else {
            train.run = None;
        }
        Some(error::SUCCESS)
    }

    /// The set advertises, or its train was enabled: the train begins once
    /// both are so, and goes on without the advertisements
    pub(super) fn start_train(&mut self, handle: u8) {
        let id = self.next_count();
        let Some(set) = self.le.sets.get_mut(&handle).filter(|s| s.runs()) else { return };
        let Some(train) = set.train.as_mut().filter(|t| t.enabled && t.run.is_none()) else { return };
        train.run = Some(id);
        self.start_timer(Time::ZERO, Timer::Le(LeTimer::Periodic(handle, id)));
    }

    /// One event of a train
    pub(super) fn periodic_event(&mut self, handle: u8, id: u64) {
        let Some(advertisement) = self.advertisement(handle, false) else { return };
        let Some(train) = self.le.sets.get(&handle).and_then(|s| s.train.as_ref()) else { return };
        if train.run != Some(id) {
            return;
        }
        let interval = train.interval;
        let event = PeriodicAdvertisement {
            set: handle,
            advertiser: advertisement.advertiser,
            sid: advertisement.sid,
            interval,
            phy: advertisement.secondary_phy,
            data: train.data.clone(),
            group: self.group_of_set(handle),
            rssi: advertisement.rssi,
        };
        self.send_to_all(Message::PeriodicAdvertisement(event));
        self.start_timer(interval_time(interval), Timer::Le(LeTimer::Periodic(handle, id)));
    }

    // --- Who listens

    fn train_sync_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        match opcode {
            cmd::LE_PERIODIC_ADVERTISING_CREATE_SYNC => {
                let (options, sid) = (r.u8()?, r.u8().filter(|&s| s <= 0x0F)?);
                let (advertiser, _skip) = (r.le_addr()?, r.u16()?);
                let timeout = r.u16().filter(|t| (0x000A..=0x4000).contains(t))?;
                let _kind = r.u8()?;
                let timeout = Time::from_millis(10) * u32::from(timeout);
                let status = if options != 0 {
                    // By the advertiser list, or without reports
                    error::UNSUPPORTED_PARAMETER
                } else if self.le.wanted.is_some() {
                    error::COMMAND_DISALLOWED
                } else {
                    self.le.wanted = Some(Wanted { advertiser, sid, timeout });
                    error::SUCCESS
                };
                self.status(opcode, status);
            }
            cmd::LE_PERIODIC_ADVERTISING_CREATE_SYNC_CANCEL => {
                let wanted = self.le.wanted.take();
                self.answer(opcode, if wanted.is_some() { error::SUCCESS } else { error::COMMAND_DISALLOWED });
                if let Some(wanted) = wanted {
                    let advertiser = Params::new().le_addr(wanted.advertiser);
                    let params = sync_established(error::CANCELLED_BY_HOST, 0, wanted.sid, advertiser, 1, 0);
                    self.le_event(le_event::PERIODIC_ADVERTISING_SYNC_ESTABLISHED, params);
                }
            }
            _ => {
                let known = self.le.syncs.remove(&r.u16()?).is_some();
                self.answer(opcode, if known { error::SUCCESS } else { error::UNKNOWN_ADVERTISING_SET });
            }
        }
        Some(())
    }

    pub(super) fn on_periodic_advertisement(&mut self, from: BdAddr, event: &PeriodicAdvertisement) {
        self.synchronize(from, event);
        let of_train = |s: &Sync| s.from == from && s.set == event.set;
        let handles: Vec<u16> = self.le.syncs.iter().filter(|(_, s)| of_train(s)).map(|(&h, _)| h).collect();
        for handle in handles {
            let id = self.next_count();
            let sync = self.le.syncs.get_mut(&handle).expect("found above");
            sync.heard = id;
            let timeout = sync.timeout;
            self.start_timer(timeout, Timer::Le(LeTimer::SyncLost(handle, id)));
            self.report_periodic(handle, event);
            if let Some(group) = &event.group {
                self.group_heard(handle, from, group);
            }
        }
    }

    /// It finds the train it looks for: only while it scans (7.8.67)
    fn synchronize(&mut self, from: BdAddr, event: &PeriodicAdvertisement) {
        if !self.le.scan.runs() {
            return;
        }
        let Some(wanted) = self.le.wanted.filter(|w| w.sid == event.sid) else { return };
        let Some(peer) = self.recognise(event.advertiser).filter(|p: &Peer| p.is(wanted.advertiser)) else { return };
        self.le.wanted = None;
        let free = |h: &u16| !self.le.syncs.contains_key(h);
        let handle = (0..=LAST_SYNC_HANDLE).find(free).expect("a handle is free");
        self.le.syncs.insert(handle, Sync { from, set: event.set, timeout: wanted.timeout, heard: 0 });
        let peer = peer.params(Params::new());
        let params = sync_established(error::SUCCESS, handle, event.sid, peer, event.phy, event.interval);
        self.le_event(le_event::PERIODIC_ADVERTISING_SYNC_ESTABLISHED, params);
    }

    fn report_periodic(&mut self, handle: u16, event: &PeriodicAdvertisement) {
        let mut rest = event.data.as_slice();
        loop {
            let (piece, after) = rest.split_at(rest.len().min(REPORT_DATA));
            rest = after;
            // No constant tone; whether more is to come
            let params = Params::new().u16(handle).u8(NOT_KNOWN).u8(event.rssi as u8).u8(0xFF);
            let params = params.u8((!rest.is_empty()).into()).u8(piece.len() as u8).bytes(piece);
            self.le_event(le_event::PERIODIC_ADVERTISING_REPORT, params);
            if rest.is_empty() {
                return;
            }
        }
    }

    pub(super) fn sync_timeout(&mut self, handle: u16, id: u64) {
        if self.le.syncs.get(&handle).is_some_and(|s| s.heard == id) {
            self.le.syncs.remove(&handle);
            self.le_event(le_event::PERIODIC_ADVERTISING_SYNC_LOST, Params::new().u16(handle));
        }
    }
}

fn interval_time(interval: u16) -> Time {
    Time::from_micros(1250) * u32::from(interval)
}
