//! Scanning, and the reports of what is heard (7.8.10, 7.8.11, 7.8.64,
//! 7.8.65, 7.7.65.2, 7.7.65.13). A controller that scans hears everything:
//! windows and intervals are not modelled.

use std::collections::BTreeSet;

use super::addresses::Peer;
use super::advertising::{DIRECTED, LEGACY_PDUS, SCANNABLE};
use super::{Controller, LeTimer};
use crate::codes::{error, le_event};
use crate::commands as cmd;
use crate::controller::Timer;
use crate::message::{Advertisement, Advertising};
use crate::wire::{Params, Reader};
use crate::{BdAddr, LeAddr, Time, What};

/// Bytes of advertising data that fit in an extended report
const REPORT_DATA: usize = 229;
pub const NOT_KNOWN: u8 = 0x7F;

#[derive(Default)]
pub struct Scan {
    /// It asks for scan responses
    active: bool,
    own_type: u8,
    /// Only devices of the accept list are reported
    by_accept_list: bool,
    run: Option<Run>,
}

struct Run {
    id: u64,
    /// The host can take extended reports
    extended: bool,
    no_duplicates: bool,
    /// What was reported
    seen: BTreeSet<(LeAddr, u16, u8, Vec<u8>)>,
}

impl Scan {
    pub fn runs(&self) -> bool {
        self.run.is_some()
    }

    pub fn uses_accept_list(&self) -> bool {
        self.runs() && self.by_accept_list
    }
}

impl Controller {
    pub(super) fn scan_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        let status = match opcode {
            cmd::LE_SET_SCAN_PARAMETERS => {
                let (kind, _interval, _window) = (r.u8().filter(|&k| k <= 1)?, r.u16()?, r.u16()?);
                self.scan_parameters(kind != 0, r.u8()?, r.u8()?)?
            }
            cmd::LE_SET_EXTENDED_SCAN_PARAMETERS => {
                let (own_type, filter, phys) = (r.u8()?, r.u8()?, r.u8()?);
                let (kind, _interval, _window) = (r.u8().filter(|&k| k <= 1)?, r.u16()?, r.u16()?);
                // Advertisements begin on 1M: the coded PHY is not modelled
                if phys != 1 {
                    error::UNSUPPORTED_PARAMETER
                } else {
                    self.scan_parameters(kind != 0, own_type, filter)?
                }
            }
            _ => {
                let extended = opcode == cmd::LE_SET_EXTENDED_SCAN_ENABLE;
                let (on, duplicates) = (r.u8().filter(|&v| v <= 1)? != 0, r.u8().filter(|&v| v <= 2)?);
                let (duration, period) = if extended { (r.u16()?, r.u16()?) } else { (0, 0) };
                if period != 0 || duplicates == 2 {
                    // A scan that repeats itself
                    error::UNSUPPORTED_PARAMETER
                } else if on && self.le.scan.own_type & 1 != 0 && self.le.addresses.random.is_none() {
                    error::INVALID_PARAMETERS
                } else {
                    let id = self.next_count();
                    let run = Run { id, extended, no_duplicates: duplicates != 0, seen: BTreeSet::new() };
                    if on != self.le.scan.runs() {
                        self.note(What::LeScanning { on });
                    }
                    self.le.scan.run = on.then_some(run);
                    if on && duration != 0 {
                        let after = Time::from_millis(10) * u32::from(duration);
                        self.start_timer(after, Timer::Le(LeTimer::ScanEnds(id)));
                    }
                    error::SUCCESS
                }
            }
        };
        self.answer(opcode, status);
        Some(())
    }

    fn scan_parameters(&mut self, active: bool, own_type: u8, filter: u8) -> Option<u8> {
        if own_type > 3 || filter > 3 {
            return None;
        }
        // Filter policies 2 and 3 report what is directed at others
        Some(if filter > 1 {
            error::UNSUPPORTED_PARAMETER
        } else if self.le.scan.runs() {
            error::COMMAND_DISALLOWED
        } else {
            self.le.scan = Scan { active, own_type, by_accept_list: filter == 1, run: None };
            error::SUCCESS
        })
    }

    pub(super) fn scan_ended(&mut self, id: u64) {
        if self.le.scan.run.as_ref().is_some_and(|r| r.id == id) {
            self.le.scan.run = None;
            self.note(What::LeScanning { on: false });
            self.le_event(le_event::SCAN_TIMEOUT, Params::new());
        }
    }

    pub(super) fn on_advertisement(&mut self, from: BdAddr, advertisement: &Advertisement) {
        let Some(peer) = self.recognise(advertisement.advertiser) else { return };
        if advertisement.target.is_some_and(|t| !self.is_own_address(t)) {
            return;
        }
        self.scanner_hears(from, &peer, advertisement);
        if !advertisement.is_scan_response {
            self.initiator_hears(from, &peer, advertisement);
        }
    }

    fn scanner_hears(&mut self, from: BdAddr, peer: &Peer, heard: &Advertisement) {
        let allowed = !self.le.scan.by_accept_list || self.accepts(peer);
        let scan = &mut self.le.scan;
        let legacy = heard.properties & LEGACY_PDUS != 0;
        let Some(run) = scan.run.as_mut().filter(|r| allowed && (legacy || r.extended)) else { return };
        // Connectable, scannable, directed and legacy have the same bits here
        let kind = heard.properties & 0x17 | u16::from(heard.is_scan_response) << 3;
        // New data is news for extended reports only
        let data = if run.extended { heard.data.clone() } else { Vec::new() };
        let new = !run.no_duplicates || run.seen.insert((peer.address(), kind, heard.sid, data));
        let (extended, asks, own_type) = (run.extended, scan.active, scan.own_type);
        if new && extended {
            self.report_extended(peer, heard, kind);
        } else if new {
            self.report(peer, heard);
        }
        if asks && !heard.is_scan_response && heard.properties & SCANNABLE != 0 {
            let random = self.le.addresses.random;
            if let Some(scanner) = self.own_address(own_type, random, Some(peer.address())) {
                self.send(from, Advertising::ScanRequest { handle: heard.handle, scanner });
            }
        }
    }

    fn report(&mut self, peer: &Peer, heard: &Advertisement) {
        let kind = match heard.properties {
            _ if heard.is_scan_response => 4,
            p if p & DIRECTED != 0 => 1,
            0x13 => 0,
            p if p & SCANNABLE != 0 => 2,
            _ => 3,
        };
        let params = peer.params(Params::new().u8(1).u8(kind));
        let params = params.u8(heard.data.len() as u8).bytes(&heard.data).u8(heard.rssi as u8);
        self.le_event(le_event::ADVERTISING_REPORT, params);
    }

    fn report_extended(&mut self, peer: &Peer, heard: &Advertisement, kind: u16) {
        let target = heard.target.unwrap_or(LeAddr { addr: BdAddr([0; 6]), random: false });
        let mut rest = heard.data.as_slice();
        loop {
            let (piece, after) = rest.split_at(rest.len().min(REPORT_DATA));
            rest = after;
            // Data status: more to come
            let status = u16::from(!rest.is_empty()) << 5;
            let params = peer.params(Params::new().u8(1).u16(kind | status));
            let params = params.u8(1).u8(heard.secondary_phy).u8(heard.sid);
            let params = params.u8(heard.tx_power.map_or(NOT_KNOWN, |p| p as u8)).u8(heard.rssi as u8);
            let params = params.u16(heard.periodic_interval.unwrap_or(0));
            let params = params.le_addr(target).u8(piece.len() as u8).bytes(piece);
            self.le_event(le_event::EXTENDED_ADVERTISING_REPORT, params);
            if rest.is_empty() {
                return;
            }
        }
    }
}
