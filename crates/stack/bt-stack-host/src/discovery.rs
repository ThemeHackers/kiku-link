//! The role `Discovery`: inquiries one after the other, and the names of
//! devices that did not send theirs asked for in between

use std::time::{Duration, Instant};

use bt_api::{DiscoveredDevice, Discovery, NearbyLe, addr_str};
use bt_stack::{BdAddr, InquiryEvent, PagingHint};

use crate::StackHost;
use crate::state::{Addr, Shared};

/// Units of an inquiry's length, in ms
const UNIT_MS: u128 = 1280;
/// One inquiry of a scan: 10.24 s. A device one misses answers the next.
const INQUIRY_UNITS: u128 = 8;
/// The engine ends an inquiry the controller lost, or that was cancelled;
/// this is beyond its limits
const INQUIRY_GRACE: Duration = Duration::from_secs(8);
/// A device in range tells its name within a second or two
const NAME_TIMEOUT: Duration = Duration::from_secs(5);
/// Likewise beyond the engine's limits
const NAME_GRACE: Duration = Duration::from_secs(3);
/// The names after an inquiry, all together: the scan's time left, within
/// these
const NAMES_AT_LEAST: Duration = Duration::from_secs(5);
const NAMES_AT_MOST: Duration = Duration::from_secs(12);
/// A scan's last inquiry runs over rather than be too short to find anything
const TOO_SHORT: Duration = Duration::from_secs(2);
/// How often a wait looks for a cancel from elsewhere
const LOOK: Duration = Duration::from_millis(100);

/// The running scan, or the last
#[derive(Default)]
pub struct Scan {
    stop: bool,
    inquiring: bool,
    found: Vec<DiscoveredDevice>,
    hints: Vec<(Addr, PagingHint)>,
    /// Counts the changes of `found` worth showing
    changes: u64,
    /// The answer to the name asked for: None when the device gave none
    name: Option<Option<String>>,
}

impl Scan {
    /// A device answers again and again: true if it is new, or its name or
    /// class is
    fn add(&mut self, d: DiscoveredDevice, hint: PagingHint) -> bool {
        self.hints.retain(|h| h.0 != d.addr);
        self.hints.push((d.addr, hint));
        let changed = match self.found.iter_mut().find(|x| x.addr == d.addr) {
            None => {
                self.found.push(d);
                true
            }
            Some(known) => {
                known.rssi = d.rssi;
                let name = !d.name.is_empty() && d.name != known.name;
                if name {
                    known.name = d.name;
                }
                let class = d.class_of_device != 0 && d.class_of_device != known.class_of_device;
                if class {
                    known.class_of_device = d.class_of_device;
                }
                name || class
            }
        };
        self.changes += u64::from(changed);
        changed
    }

    /// The devices without a name, audio devices first
    fn nameless(&self, asked: &[Addr]) -> Vec<(Addr, PagingHint)> {
        let mut list: Vec<_> = self.found.iter().filter(|d| d.name.is_empty() && !asked.contains(&d.addr)).collect();
        list.sort_by_key(|d| !d.is_audio());
        list.iter().filter_map(|d| self.hints.iter().find(|h| h.0 == d.addr).copied()).collect()
    }
}

impl Shared {
    /// On the stack's thread
    pub(crate) fn on_inquiry(&self, event: &InquiryEvent) {
        match event {
            InquiryEvent::Found { addr, class, rssi, name, hint } => {
                let name = name.as_ref().map(|n| n.0.trim().to_owned()).unwrap_or_default();
                let rssi = rssi.unwrap_or(0);
                let line = format!("inquiry result: {} CoD=0x{class:06X} RSSI={rssi} name=“{name}”", addr_str(&addr.0));
                let d = DiscoveredDevice { addr: addr.0, name, class_of_device: *class, rssi };
                if self.update(|s| s.scan.inquiring && s.scan.add(d, *hint)) {
                    tracing::info!("{line}");
                } else {
                    tracing::trace!("{line}");
                }
            }
            InquiryEvent::Ended(status) => {
                tracing::debug!("inquiry ended (0x{status:02X})");
                self.update(|s| s.scan.inquiring = false);
            }
            InquiryEvent::Named { addr, result } => {
                let (status, name) = match result {
                    Ok(name) => (0, name.0.trim()),
                    Err(status) => (*status, ""),
                };
                tracing::info!("remote name of {}: status 0x{status:02X} name=“{name}”", addr_str(&addr.0));
                self.update(|s| {
                    let name = Some(name).filter(|n| !n.is_empty()).map(str::to_owned);
                    if let Some(name) = &name
                        && let Some(d) = s.scan.found.iter_mut().find(|d| d.addr == addr.0 && d.name.is_empty())
                    {
                        d.name.clone_from(name);
                        s.scan.changes += 1;
                    }
                    s.scan.name = Some(name);
                });
            }
        }
        self.scanned.notify_all();
    }
}

/// The list as it was last shown
struct Shown<'a> {
    changes: u64,
    on_found: &'a mut dyn FnMut(&[DiscoveredDevice]),
}

impl Shown<'_> {
    fn report(&mut self, shared: &Shared) {
        let (changes, list) = shared.update(|s| (s.scan.changes, s.scan.found.clone()));
        if changes != self.changes {
            self.changes = changes;
            tracing::debug!("scan: {} device(s) listed", list.len());
            (self.on_found)(&list);
        }
    }
}

impl StackHost {
    /// One inquiry; false: the scan ends here
    fn one_inquiry(&self, units: u8, shown: &mut Shown) -> bool {
        self.shared.update(|s| s.scan.inquiring = true);
        self.stack.inquire(units);
        let until = Instant::now() + Duration::from_millis(u64::from(units) * UNIT_MS as u64) + INQUIRY_GRACE;
        let mut cancelled = false;
        loop {
            let changes = shown.changes;
            let done = self.shared.wait_scan(LOOK, |s| {
                (!s.scan.inquiring || s.stalled || s.scan.changes != changes).then_some(!s.scan.inquiring || s.stalled)
            });
            shown.report(&self.shared);
            let stopped = self.scan_stopped();
            if done == Some(true) {
                return !stopped && !self.stalled_now();
            }
            if stopped && !std::mem::replace(&mut cancelled, true) {
                tracing::debug!("scan stopped");
                self.stack.cancel_inquiry();
            }
            if Instant::now() >= until {
                tracing::warn!("inquiry timed out");
                self.stack.cancel_inquiry();
                self.shared.update(|s| s.scan.inquiring = false);
                return false;
            }
        }
    }

    fn stalled_now(&self) -> bool {
        self.shared.update(|s| s.stalled)
    }

    /// Asks one device; None: no name. `watch`: a stopped scan ends it.
    fn name_of(&self, addr: Addr, hint: PagingHint, within: Duration, watch: bool) -> Option<String> {
        self.shared.update(|s| s.scan.name = None);
        self.stack.ask_name(BdAddr(addr), hint, within);
        let until = Instant::now() + within + NAME_GRACE;
        let mut cancelled = false;
        while Instant::now() < until {
            if let Some(name) = self.shared.wait_scan(LOOK, |s| s.scan.name.take().or(s.stalled.then_some(None))) {
                return name;
            }
            if watch && self.scan_stopped() && !std::mem::replace(&mut cancelled, true) {
                self.stack.cancel_name();
            }
        }
        None
    }

    fn ask_names(&self, until: Instant, asked: &mut Vec<Addr>, shown: &mut Shown) {
        let list = self.shared.update(|s| s.scan.nameless(asked));
        if !list.is_empty() {
            tracing::debug!("name requests: {} device(s) without a name", list.len());
        }
        for (addr, hint) in list {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                tracing::info!("no time left to ask the other devices for their names");
                return;
            }
            asked.push(addr);
            self.name_of(addr, hint, left.min(NAME_TIMEOUT), true);
            shown.report(&self.shared);
            if self.scan_stopped() {
                return;
            }
        }
    }
}

impl Discovery for StackHost {
    fn scan(&self, seconds: u32) -> Vec<DiscoveredDevice> {
        self.scan_with(seconds, &mut |_| {})
    }

    fn scan_with(&self, seconds: u32, on_found: &mut dyn FnMut(&[DiscoveredDevice])) -> Vec<DiscoveredDevice> {
        if self.stalled_now() {
            return Vec::new();
        }
        let total = Duration::from_secs(seconds.clamp(3, 600).into());
        tracing::info!("starting inquiry (~{} s)", total.as_secs());
        let deadline = Instant::now() + total;
        self.canceller.clear();
        self.shared.update(|s| s.scan = Scan::default());
        let mut shown = Shown { changes: 0, on_found };
        let mut asked = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let units = left.as_millis().div_ceil(UNIT_MS).clamp(2, INQUIRY_UNITS) as u8;
            if !self.one_inquiry(units, &mut shown) {
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            self.ask_names(Instant::now() + left.clamp(NAMES_AT_LEAST, NAMES_AT_MOST), &mut asked, &mut shown);
            if self.scan_stopped() || deadline.saturating_duration_since(Instant::now()) < TOO_SHORT {
                break;
            }
        }
        let found = self.shared.update(|s| s.scan.found.clone());
        tracing::info!("inquiry complete, {} device(s) found", found.len());
        found
    }

    fn stop_scan(&self) {
        self.shared.update(|s| s.scan.stop = true);
        self.shared.scanned.notify_all();
    }

    fn scan_stopped(&self) -> bool {
        self.shared.update(|s| s.scan.stop) || self.canceller.is_cancelled()
    }

    fn le_survey(&self, seconds: u32) -> Option<Vec<NearbyLe>> {
        if self.bonds.is_on() { self.survey(seconds) } else { Some(Vec::new()) }
    }

    fn remote_name(&self, addr: [u8; 6]) -> Option<String> {
        self.name_of(addr, PagingHint::default(), NAME_TIMEOUT, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_grows_and_keeps_what_it_knows() {
        let mut s = Scan::default();
        let device = |n: u8, class_of_device, name: &str| DiscoveredDevice {
            addr: [n; 6],
            name: name.into(),
            class_of_device,
            rssi: -50,
        };
        let hint = |clock_offset| PagingHint { repetition: 1, clock_offset };
        assert!(s.add(device(1, 0x5A020C, ""), hint(1)));
        assert!(!s.add(device(1, 0, ""), hint(2)));
        assert!(s.add(device(2, 0x240404, ""), hint(3)));
        // Audio first, with the last clock heard
        assert_eq!(s.nameless(&[]), [([2; 6], hint(3)), ([1; 6], hint(2))]);
        assert!(s.add(device(2, 0x240404, "Buds"), hint(3)));
        assert!(!s.add(device(2, 0x240404, ""), hint(3)));
        assert_eq!((s.nameless(&[[1; 6]]), s.changes, s.found.len()), (vec![], 3, 2));
    }
}
