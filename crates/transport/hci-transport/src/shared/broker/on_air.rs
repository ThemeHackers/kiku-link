//! What other devices see of the adapter, and how often it listens for them:
//! one setting at the adapter, two hosts that write it.
//!
//! - Page scan and inquiry scan (connectable, discoverable) are on while one
//!   of the hosts wants them, with the more responsive intervals of those
//!   that do. Windows' are held to [`IDLE`], and to [`BESIDE_AUDIO`] while
//!   this host streams: a scan window is airtime audio does not get.
//! - The name is this host's. The class of device is this host's with the
//!   service bits of both, and the extended inquiry response is this host's
//!   with Windows' service UUIDs added, so a phone sees that the computer
//!   takes files when Windows does.
//!
//! While Windows wants nothing, the adapter gets exactly what this host
//! writes. Windows' own writes are answered by its virtual controller, which
//! also gives it back its own name and class.

use std::time::Instant;

use super::{Broker, Io, Origin, cmd, u16_at};

const OP_WRITE_LOCAL_NAME: u16 = 0x0C13;
pub(super) const OP_WRITE_SCAN_ENABLE: u16 = 0x0C1A;
const OP_WRITE_PAGE_SCAN: u16 = 0x0C1C;
const OP_WRITE_INQUIRY_SCAN: u16 = 0x0C1E;
const OP_WRITE_CLASS: u16 = 0x0C24;
const OP_WRITE_INQUIRY_SCAN_TYPE: u16 = 0x0C43;
const OP_WRITE_PAGE_SCAN_TYPE: u16 = 0x0C47;
const OP_WRITE_EIR: u16 = 0x0C52;

/// Scan Enable's bits
const INQUIRY_SCAN: u8 = 0x01;
const PAGE_SCAN: u8 = 0x02;

const EIR_LENGTH: usize = 240;
const NAME_COMPLETE: u8 = 0x09;
const NAME_SHORTENED: u8 = 0x08;
/// Lists of service UUIDs: (incomplete, complete, octets of one)
const UUID_LISTS: [(u8, u8, usize); 3] = [(0x02, 0x03, 2), (0x04, 0x05, 4), (0x06, 0x07, 16)];

/// The class of device's service bits, but Limited Discoverable Mode (13),
/// which is about this host's inquiry scan
const SERVICES: [u8; 3] = [0x00, 0xC0, 0xFF];

/// How a scan listens: interval and window (0.625 ms units), and whether
/// each window is followed by a second one on other channels (interlaced)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Listen {
    interval: u16,
    window: u16,
    interlaced: bool,
}

/// The Core Specification's defaults
const PAGE_DEFAULT: Listen = Listen { interval: 0x0800, window: 0x0012, interlaced: false };
const INQUIRY_DEFAULT: Listen = Listen { interval: 0x1000, window: 0x0012, interlaced: false };

/// The most airtime Windows' scans get
struct Limits {
    page_interval: u16,
    inquiry_interval: u16,
    window: u16,
    interlaced: bool,
}

/// 22.5 ms every 640 ms, twice as long when interlaced
const IDLE: Limits = Limits { page_interval: 0x0400, inquiry_interval: 0x0400, window: 0x0024, interlaced: true };
/// 11.25 ms every 1.28 s, and every 2.56 s while discoverable
const BESIDE_AUDIO: Limits =
    Limits { page_interval: 0x0800, inquiry_interval: 0x1000, window: 0x0012, interlaced: false };

impl Listen {
    fn limited(self, interval: u16, limits: &Limits) -> Listen {
        // Outside the Core Specification's range: its default
        let own = if (0x0012..=0x1000).contains(&self.interval) && (0x0011..=self.interval).contains(&self.window) {
            self
        } else {
            PAGE_DEFAULT
        };
        Listen {
            // Only even intervals are valid
            interval: own.interval.max(interval) & !1,
            window: own.window.min(limits.window),
            interlaced: own.interlaced && limits.interlaced,
        }
    }

    fn sooner(self, other: Listen) -> Listen {
        Listen {
            interval: self.interval.min(other.interval),
            window: self.window.max(other.window),
            interlaced: self.interlaced || other.interlaced,
        }
    }

    fn params(self) -> [u8; 4] {
        let ([a, b], [c, d]) = (self.interval.to_le_bytes(), self.window.to_le_bytes());
        [a, b, c, d]
    }
}

/// What one host wrote
#[derive(Debug, Clone)]
struct Wishes {
    scans: u8,
    page: Listen,
    inquiry: Listen,
    class: [u8; 3],
    /// Write Extended Inquiry Response's parameters
    eir: Vec<u8>,
    name: Vec<u8>,
}

impl Default for Wishes {
    fn default() -> Self {
        Wishes {
            scans: 0,
            page: PAGE_DEFAULT,
            inquiry: INQUIRY_DEFAULT,
            class: [0; 3],
            eir: Vec::new(),
            name: Vec::new(),
        }
    }
}

impl Wishes {
    /// True: the command was one of these settings
    fn write(&mut self, op: u16, p: &[u8]) -> bool {
        match (op, p.len()) {
            (OP_WRITE_SCAN_ENABLE, 1) => self.scans = p[0] & (INQUIRY_SCAN | PAGE_SCAN),
            (OP_WRITE_PAGE_SCAN, 4) => (self.page.interval, self.page.window) = (u16_at(p, 0), u16_at(p, 2)),
            (OP_WRITE_INQUIRY_SCAN, 4) => (self.inquiry.interval, self.inquiry.window) = (u16_at(p, 0), u16_at(p, 2)),
            (OP_WRITE_PAGE_SCAN_TYPE, 1) => self.page.interlaced = p[0] == 1,
            (OP_WRITE_INQUIRY_SCAN_TYPE, 1) => self.inquiry.interlaced = p[0] == 1,
            (OP_WRITE_CLASS, 3) => self.class.copy_from_slice(p),
            (OP_WRITE_EIR, 241) => self.eir = p.to_vec(),
            (OP_WRITE_LOCAL_NAME, 1..) => {
                self.name = p[..p.iter().position(|&b| b == 0).unwrap_or(p.len())].to_vec();
            }
            _ => return false,
        }
        true
    }
}

/// What the adapter has, or should have
#[derive(Debug, Clone, PartialEq, Eq)]
struct Settings {
    scans: u8,
    page: Listen,
    inquiry: Listen,
    class: [u8; 3],
    eir: Vec<u8>,
}

/// The order Windows' wishes go to the adapter in: what a device that finds
/// it sees comes before it can be found
const ORDER: [u16; 7] = [
    OP_WRITE_CLASS,
    OP_WRITE_EIR,
    OP_WRITE_PAGE_SCAN,
    OP_WRITE_PAGE_SCAN_TYPE,
    OP_WRITE_INQUIRY_SCAN,
    OP_WRITE_INQUIRY_SCAN_TYPE,
    OP_WRITE_SCAN_ENABLE,
];

impl Settings {
    fn params(&self, op: u16) -> Vec<u8> {
        match op {
            OP_WRITE_SCAN_ENABLE => vec![self.scans],
            OP_WRITE_PAGE_SCAN => self.page.params().to_vec(),
            OP_WRITE_INQUIRY_SCAN => self.inquiry.params().to_vec(),
            OP_WRITE_PAGE_SCAN_TYPE => vec![self.page.interlaced.into()],
            OP_WRITE_INQUIRY_SCAN_TYPE => vec![self.inquiry.interlaced.into()],
            OP_WRITE_CLASS => self.class.to_vec(),
            _ => self.eir.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct OnAir {
    host: Wishes,
    windows: Wishes,
    /// This host turned page scan on or off: it is set up, and Windows'
    /// wishes may follow
    ready: bool,
    /// What the adapter was told last; None: what a reset leaves
    adapter: Option<Settings>,
    beside_audio: bool,
    changed: bool,
}

impl OnAir {
    /// Windows takes connections
    pub(super) fn windows_connectable(&self) -> bool {
        self.windows.scans & PAGE_SCAN != 0
    }

    /// Windows lets other devices find the computer: its user adds one
    pub(super) fn windows_discoverable(&self) -> bool {
        self.windows.scans & INQUIRY_SCAN != 0
    }

    /// Windows' controller was reset or detached
    pub(super) fn windows_gone(&mut self) {
        self.windows = Wishes::default();
        self.changed = true;
    }

    /// This host reset the adapter
    pub(super) fn reset(&mut self) {
        *self = OnAir { windows: std::mem::take(&mut self.windows), ..OnAir::default() };
    }

    pub(super) fn windows_writes(&mut self, op: u16, p: &[u8]) {
        self.changed |= self.windows.write(op, p);
    }

    /// This host's command, with what Windows wants added
    pub(super) fn host_writes(&mut self, op: u16, p: &[u8]) -> Option<Vec<u8>> {
        if !self.host.write(op, p) || op == OP_WRITE_LOCAL_NAME {
            return None;
        }
        self.ready |= op == OP_WRITE_SCAN_ENABLE;
        self.changed = true;
        let merged = self.merged();
        let packet = cmd(op, &merged.params(op));
        let adapter = self.adapter.get_or_insert_with(after_reset);
        match op {
            OP_WRITE_SCAN_ENABLE => adapter.scans = merged.scans,
            OP_WRITE_PAGE_SCAN => {
                (adapter.page.interval, adapter.page.window) = (merged.page.interval, merged.page.window);
            }
            OP_WRITE_INQUIRY_SCAN => {
                (adapter.inquiry.interval, adapter.inquiry.window) = (merged.inquiry.interval, merged.inquiry.window);
            }
            OP_WRITE_PAGE_SCAN_TYPE => adapter.page.interlaced = merged.page.interlaced,
            OP_WRITE_INQUIRY_SCAN_TYPE => adapter.inquiry.interlaced = merged.inquiry.interlaced,
            OP_WRITE_CLASS => adapter.class = merged.class,
            _ => adapter.eir = merged.eir,
        }
        Some(packet)
    }

    fn merged(&self) -> Settings {
        let (h, w) = (&self.host, &self.windows);
        let limits = if self.beside_audio { &BESIDE_AUDIO } else { &IDLE };
        let listen = |bit: u8, host: Listen, windows: Listen, interval: u16| {
            let windows = windows.limited(interval, limits);
            match (h.scans & bit != 0, w.scans & bit != 0) {
                (_, false) => host,
                (false, true) => windows,
                (true, true) => host.sooner(windows),
            }
        };
        let mut class = h.class;
        for (c, (w, mask)) in class.iter_mut().zip(w.class.iter().zip(SERVICES)) {
            *c |= w & mask;
        }
        Settings {
            scans: h.scans | w.scans,
            page: listen(PAGE_SCAN, h.page, w.page, limits.page_interval),
            inquiry: listen(INQUIRY_SCAN, h.inquiry, w.inquiry, limits.inquiry_interval),
            class,
            eir: inquiry_response(h, w),
        }
    }

    /// The commands that bring the adapter up to date
    fn updates(&mut self) -> Vec<Vec<u8>> {
        if !self.changed || !self.ready {
            return Vec::new();
        }
        self.changed = false;
        let want = self.merged();
        let had = self.adapter.replace(want.clone()).unwrap_or_else(after_reset);
        ORDER.iter().filter(|&&op| want.params(op) != had.params(op)).map(|&op| cmd(op, &want.params(op))).collect()
    }
}

fn after_reset() -> Settings {
    let d = Wishes::default();
    Settings { scans: 0, page: d.page, inquiry: d.inquiry, class: d.class, eir: Vec::new() }
}

/// The structures of inquiry response data: (type, contents)
fn structures(mut data: &[u8]) -> Vec<(u8, &[u8])> {
    let mut found = Vec::new();
    while let Some((&length, rest)) = data.split_first() {
        let length = usize::from(length);
        if length == 0 || length > rest.len() {
            break;
        }
        found.push((rest[0], &rest[1..length]));
        data = &rest[length..];
    }
    found
}

/// This host's inquiry response (one with its name, when it wrote none),
/// with the service UUIDs of Windows' that fit
fn inquiry_response(host: &Wishes, windows: &Wishes) -> Vec<u8> {
    let theirs = structures(windows.eir.get(1..).unwrap_or_default());
    let is_uuids = |kind: u8| UUID_LISTS.iter().any(|&(some, all, _)| kind == some || kind == all);
    if !theirs.iter().any(|&(kind, _)| is_uuids(kind)) {
        return host.eir.clone();
    }
    let fec = host.eir.first().copied().unwrap_or(0);
    let ours = structures(host.eir.get(1..).unwrap_or_default());
    let mut out = vec![fec];
    let mut put = |kind: u8, data: &[u8]| {
        out.push(data.len() as u8 + 1);
        out.push(kind);
        out.extend_from_slice(data);
    };
    if ours.is_empty() && !host.name.is_empty() {
        // Room for the UUIDs stays
        let cut = host.name.len().min(64);
        put(if cut < host.name.len() { NAME_SHORTENED } else { NAME_COMPLETE }, &host.name[..cut]);
    }
    for &(kind, data) in ours.iter().filter(|&&(kind, _)| !is_uuids(kind)) {
        put(kind, data);
    }
    // This host's lists have room before any of Windows'
    let lists = |of: &[(u8, &[u8])], some: u8, all: u8| -> Vec<u8> {
        of.iter().filter(|&&(kind, _)| kind == some || kind == all).flat_map(|&(_, data)| data.to_vec()).collect()
    };
    let mut reserved: usize =
        UUID_LISTS.iter().map(|&(some, all, _)| lists(&ours, some, all).len()).filter(|&n| n > 0).map(|n| n + 2).sum();
    for (some, all, size) in UUID_LISTS {
        let mut list = lists(&ours, some, all);
        list.truncate(list.len() / size * size);
        if !list.is_empty() {
            reserved = reserved.saturating_sub(list.len() + 2);
        }
        let mut complete = !ours.iter().chain(&theirs).any(|&(kind, _)| kind == some);
        for uuid in lists(&theirs, some, all).chunks_exact(size) {
            if list.chunks_exact(size).any(|u| u == uuid) {
                continue;
            }
            if out.len() + reserved + 2 + list.len() + size > 1 + EIR_LENGTH {
                complete = false;
                break;
            }
            list.extend_from_slice(uuid);
        }
        if !list.is_empty() {
            out.push(list.len() as u8 + 1);
            out.push(if complete { all } else { some });
            out.extend_from_slice(&list);
        }
    }
    out.resize(1 + EIR_LENGTH, 0);
    out
}

impl Broker {
    /// The adapter gets what changed: a wish of either host, or this host's
    /// stream started or ended
    pub(super) fn on_air_step(&mut self, io: &mut dyn Io, now: Instant) {
        let beside_audio = self.classic.stream_busy(now);
        if self.on_air.beside_audio != beside_audio {
            self.on_air.beside_audio = beside_audio;
            self.on_air.changed = true;
        }
        for packet in self.on_air.updates() {
            self.queue(io, Origin::Internal, packet);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &[u8] = b"Desk";

    fn host() -> OnAir {
        let mut o = OnAir::default();
        o.host_writes(OP_WRITE_LOCAL_NAME, &[NAME, &[0; 244]].concat());
        // Computer, desktop, Audio
        assert_eq!(o.host_writes(OP_WRITE_CLASS, &[4, 1, 0x20]), Some(cmd(OP_WRITE_CLASS, &[4, 1, 0x20])));
        assert_eq!(o.host_writes(OP_WRITE_SCAN_ENABLE, &[2]), Some(cmd(OP_WRITE_SCAN_ENABLE, &[2])));
        assert!(o.updates().is_empty());
        o
    }

    fn eir(structures: &[(u8, &[u8])]) -> Vec<u8> {
        let mut p = vec![0];
        for (kind, data) in structures {
            p.push(data.len() as u8 + 1);
            p.push(*kind);
            p.extend_from_slice(data);
        }
        p.resize(241, 0);
        p
    }

    #[test]
    fn without_windows_the_adapter_gets_what_this_host_writes() {
        let mut o = OnAir::default();
        for (op, p) in [
            (OP_WRITE_PAGE_SCAN, vec![0x12, 0, 0x12, 0]),
            (OP_WRITE_PAGE_SCAN_TYPE, vec![1]),
            (OP_WRITE_INQUIRY_SCAN, vec![0, 1, 0x80, 0]),
            (OP_WRITE_INQUIRY_SCAN_TYPE, vec![1]),
            (OP_WRITE_CLASS, vec![4, 0x21, 0x20]),
            (OP_WRITE_EIR, eir(&[(9, NAME), (3, &[0x0A, 0x11])])),
            (OP_WRITE_SCAN_ENABLE, vec![3]),
        ] {
            assert_eq!(o.host_writes(op, &p), Some(cmd(op, &p)), "{op:04x}");
        }
        assert!(o.updates().is_empty());
        // Audio changes nothing of this host's own
        (o.beside_audio, o.changed) = (true, true);
        assert!(o.updates().is_empty());
        assert_eq!(o.host_writes(OP_WRITE_LOCAL_NAME, &[0; 248]), None);
        assert_eq!(o.host_writes(0x0C18, &[0, 0x20]), None);
    }

    #[test]
    fn a_scan_is_on_while_one_host_wants_it() {
        let mut o = host();
        o.windows_writes(OP_WRITE_SCAN_ENABLE, &[3]);
        o.windows_writes(OP_WRITE_INQUIRY_SCAN, &[0, 8, 0x12, 0]);
        assert_eq!(o.updates(), [cmd(OP_WRITE_INQUIRY_SCAN, &[0, 8, 0x12, 0]), cmd(OP_WRITE_SCAN_ENABLE, &[3])]);
        // This host's own write does not turn Windows' off
        assert_eq!(o.host_writes(OP_WRITE_SCAN_ENABLE, &[0]), Some(cmd(OP_WRITE_SCAN_ENABLE, &[3])));
        assert!(o.updates().is_empty());
        o.host_writes(OP_WRITE_SCAN_ENABLE, &[2]);
        o.windows_gone();
        assert_eq!(o.updates(), [cmd(OP_WRITE_INQUIRY_SCAN, &[0, 0x10, 0x12, 0]), cmd(OP_WRITE_SCAN_ENABLE, &[2])]);
    }

    #[test]
    fn windows_waits_until_this_host_is_set_up() {
        let mut o = OnAir::default();
        o.windows_writes(OP_WRITE_SCAN_ENABLE, &[2]);
        o.windows_writes(OP_WRITE_CLASS, &[0x0C, 1, 0x10]);
        assert!(o.updates().is_empty());
        assert_eq!(o.host_writes(OP_WRITE_CLASS, &[4, 1, 0x20]), Some(cmd(OP_WRITE_CLASS, &[4, 1, 0x30])));
        assert_eq!(o.host_writes(OP_WRITE_SCAN_ENABLE, &[0]), Some(cmd(OP_WRITE_SCAN_ENABLE, &[2])));
        assert!(o.updates().is_empty());
        // The same after a reset: Windows' controller was not reset
        o.reset();
        assert!(o.updates().is_empty());
        assert!(o.windows_connectable());
        assert_eq!(o.host_writes(OP_WRITE_SCAN_ENABLE, &[0]), Some(cmd(OP_WRITE_SCAN_ENABLE, &[2])));
        assert_eq!(o.updates(), [cmd(OP_WRITE_CLASS, &[0, 0, 0x10])]);
    }

    #[test]
    fn the_more_responsive_scan_within_limits() {
        let mut o = host();
        o.windows_writes(OP_WRITE_SCAN_ENABLE, &[2]);
        // As often as the Core Specification allows, all of the time
        o.windows_writes(OP_WRITE_PAGE_SCAN, &[0x12, 0, 0x12, 0]);
        o.windows_writes(OP_WRITE_PAGE_SCAN_TYPE, &[1]);
        assert_eq!(o.updates(), [cmd(OP_WRITE_PAGE_SCAN, &[0, 4, 0x12, 0]), cmd(OP_WRITE_PAGE_SCAN_TYPE, &[1])]);
        // Beside audio
        (o.beside_audio, o.changed) = (true, true);
        assert_eq!(o.updates(), [cmd(OP_WRITE_PAGE_SCAN, &[0, 8, 0x12, 0]), cmd(OP_WRITE_PAGE_SCAN_TYPE, &[0])]);
        o.windows_writes(OP_WRITE_PAGE_SCAN, &[0, 0x10, 0, 0x10]);
        assert!(o.updates().is_empty());
        // Slower than this host's: this host's stays
        (o.beside_audio, o.changed) = (false, true);
        o.windows_writes(OP_WRITE_PAGE_SCAN, &[0, 0x10, 0x11, 0]);
        assert_eq!(o.updates(), [cmd(OP_WRITE_PAGE_SCAN_TYPE, &[1])]);
        // Not valid: the default
        for bad in [[0x00, 0x20, 0x12, 0], [0, 8, 0, 0x10], [0, 0, 0, 0]] {
            o.windows_writes(OP_WRITE_PAGE_SCAN, &bad);
            assert_eq!(o.merged().page.interval, 0x0800, "{bad:?}");
        }
    }

    #[test]
    fn this_hosts_class_with_the_services_of_both() {
        let mut o = host();
        // Windows: laptop, Object Transfer, Networking, limited discoverable
        o.windows_writes(OP_WRITE_CLASS, &[0x0C, 0x21, 0x12]);
        assert_eq!(o.updates(), [cmd(OP_WRITE_CLASS, &[4, 1, 0x32])]);
        assert_eq!(o.host_writes(OP_WRITE_CLASS, &[4, 1, 0]), Some(cmd(OP_WRITE_CLASS, &[4, 1, 0x12])));
        o.windows_gone();
        assert_eq!(o.updates(), [cmd(OP_WRITE_CLASS, &[4, 1, 0])]);
    }

    #[test]
    fn the_inquiry_response_has_this_hosts_name_and_both_hosts_services() {
        let mut o = host();
        // Windows' name does not go out
        o.windows_writes(OP_WRITE_LOCAL_NAME, b"Windows\0");
        o.windows_writes(OP_WRITE_EIR, &eir(&[(9, b"Windows")]));
        assert!(o.updates().is_empty());
        o.windows_writes(OP_WRITE_EIR, &eir(&[(9, b"Windows"), (3, &[0x05, 0x11, 0x0A, 0x11])]));
        assert_eq!(o.updates(), [cmd(OP_WRITE_EIR, &eir(&[(9, NAME), (3, &[0x05, 0x11, 0x0A, 0x11])]))]);
        // This host has a response of its own, with one of them
        let own = eir(&[(9, NAME), (0x0A, &[4]), (3, &[0x0A, 0x11])]);
        let both = eir(&[(9, NAME), (0x0A, &[4]), (3, &[0x0A, 0x11, 0x05, 0x11])]);
        assert_eq!(o.host_writes(OP_WRITE_EIR, &own), Some(cmd(OP_WRITE_EIR, &both)));
        o.windows_gone();
        assert_eq!(o.updates(), [cmd(OP_WRITE_EIR, &own)]);
    }

    #[test]
    fn services_that_do_not_fit_are_left_out() {
        let mut o = host();
        let ours: Vec<u8> = (0..14 * 16).map(|n| n as u8).collect();
        o.host_writes(OP_WRITE_EIR, &eir(&[(7, &ours)]));
        let theirs: Vec<u8> = (0..20).map(|n| 0xC0 + n).collect();
        o.windows_writes(OP_WRITE_EIR, &eir(&[(3, &theirs)]));
        let updates = o.updates();
        // 240 octets, 226 of them this host's: 12 are left for a list
        assert_eq!(updates, [cmd(OP_WRITE_EIR, &eir(&[(2, &theirs[..12]), (7, &ours)]))]);
        // Cut data is not read past its end
        let mut cut = vec![0; 241];
        (cut[239], cut[240]) = (9, 3);
        cut[1] = 238;
        o.windows_writes(OP_WRITE_EIR, &cut);
        assert_eq!(o.merged().eir.len(), 241);
    }
}
