//! iSUPER earbuds (SOUND PRO Ultra / QCY MeloBuds N70 HT18, Wuqi WQ703x
//! platform, `vendorId 0x5D41`): **strictly read-only** 3-layer status reader.
//!
//! KikuLink NEVER writes or modifies any setting on these earbuds. The only
//! frames ever sent to `00001001` are read-only `0xFE` query blocks
//! (`FF 03 FE 01 <cmd>`). No write/set commands exist in this module.
//!
//! 3-Layer State Reader:
//! - **Layer 1 (Passive BLE Beacon)**: Scans for manufacturer adverts with
//!   company ID `0x522C`, `0x521C`, or `0x05D6`, unscrambling the classic
//!   control MAC to match the streamed device (the earbuds give no Classic
//!   Device ID). Publishes advert batteries immediately as a `"beacon"`
//!   fallback when GATT cannot be opened (e.g. while a phone app holds the
//!   BLE slot).
//! - **Layer 2 (Initial GATT Sync on `0000A001`)**: Always prefers service
//!   `0000A001` (keeping Wuqi `00007033` separate and never reading the
//!   placeholder `0x180A` Firmware Revision). Subscribes to `00001002`
//!   notifications first, reads direct characteristics `0007` (firmware),
//!   `0008` (real-time batteries, overriding advert values), and `000D`
//!   (touch config, debug-logged), then queries state one frame at a time
//!   via `0xFE` (`0x09` Game Mode, `0x17` ANC/Transparency, `0x23` LDAC,
//!   `0x06` Wear Detection, `0x10` Sleep Mode, `0x1E` EQ Preset,
//!   `0x24`/`0x4D` Multipoint).
//! - **Layer 3 (Event-Driven Sync)**: Keeps the read-only GATT session open
//!   while the stream runs, applying unsolicited `00001002` notifications
//!   immediately, applying `0008` notifications at once when the earbuds
//!   offer them (best-effort, like `00001002`), and polling `0008` every
//!   [`BATTERY_POLL`] (120 s with notifications, [`BATTERY_POLL_FALLBACK`]
//!   without) for fresh battery readings.
//!
//! Protocol documentation from Quicky (WTFPL), OpenQCY-Desktop (MIT),
//! QCYbutMOD, and PairFree (THIRD_PARTY_LICENSES.md §28).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::control::BudsReport;
use crate::status::{BudBattery, BudsStatus, NoiseMode};
use link_api::{LeAddr, LeDeviceId, LeScanResult, VendorHost};

const SERVICE_A001: u16 = 0xA001;
const SERVICE_7033: u16 = 0x7033;
const CHAR_WRITE: u16 = 0x1001;
const CHAR_NOTIFY: u16 = 0x1002;
const CHAR_VERSION: u16 = 0x0007;
const CHAR_BATTERY: u16 = 0x0008;
const CHAR_TOUCH: u16 = 0x000D;

// Read-only Wuqi/QCY query opcodes (ONLY ever wrapped inside CMD_REQUEST = 0xFE)
const CMD_WEAR: u8 = 0x06;
const CMD_GAME: u8 = 0x09;
const CMD_SLEEP: u8 = 0x10;
const CMD_NOISE: u8 = 0x17;
const CMD_EQ_PRESET: u8 = 0x1E;
const CMD_LDAC: u8 = 0x23;
const CMD_MULTIPOINT: u8 = 0x24;
const CMD_MULTIPOINT_ALT: u8 = 0x4D;
const CMD_REQUEST: u8 = 0xFE;

/// Wuqi SoC RFCOMM/GATT service UUID exposed in SDP by QCY / iSUPER earbuds
pub const WUQI_SDP_SERVICE: &str = "00007033-0000-1000-8000-00805f9b34fb";

/// Returns whether Classic SDP records advertise Wuqi's `00007033` service.
pub fn lists_wuqi_service(records: &[link_api::SdpRecord]) -> bool {
    records.iter().flat_map(|r| &r.classes).any(|c| c.eq_ignore_ascii_case(WUQI_SDP_SERVICE))
}

/// Whether the read-only iSUPER protection applies in `mode` to earbuds with
/// `records`. Always: yes; Never: no. Auto: when the records list Wuqi's
/// `00007033` service, or when they name no Classic Device ID (iSUPER earbuds
/// give none, so a missing record is not proof of another maker). `records`
/// `None` (not read yet) counts as no Device ID.
pub fn protects(mode: super::Mode, records: Option<&[link_api::SdpRecord]>) -> bool {
    match mode {
        super::Mode::Never => false,
        super::Mode::Always => true,
        super::Mode::Auto => records.is_some_and(lists_wuqi_service) || records.and_then(link_api::device_id).is_none(),
    }
}

/// Manufacturer beacon company IDs used by QCY / Wuqi / iSUPER earbuds
const COMPANY_IDS: [u16; 3] = [0x522C, 0x521C, 0x05D6];

/// Read-only `0xFE` queries sent in priority order (user-visible modes first)
const INITIAL_QUERIES: [u8; 7] = [CMD_NOISE, CMD_GAME, CMD_LDAC, CMD_MULTIPOINT, CMD_EQ_PRESET, CMD_WEAR, CMD_SLEEP];

/// Delay after A2DP connect before scanning over BLE (lets AVDTP/LDAC setup settle)
const OPEN_DELAY: Duration = Duration::from_secs(2);
/// How long Layer 1 scans for a matching manufacturer beacon per attempt
const SCAN_WINDOW: Duration = Duration::from_secs(6);
/// Number of fast Layer 1 BLE scan attempts on stream startup
const SCAN_ATTEMPTS: u32 = 3;
/// Wait between fast Layer 1 BLE scan retries when earbuds were temporarily silent
const SCAN_RETRY_GAP: Duration = Duration::from_secs(6);
/// Poll interval while waiting for a matching beacon (early-exit scan)
const SCAN_POLL: Duration = Duration::from_millis(100);
/// ACL link-up budget for primary BLE GATT targets (fast fail if unreachable)
const CONNECT_LINK_TIMEOUT: Duration = Duration::from_secs(5);
/// Total budget (link + GATT service/characteristic discovery) for primary targets
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
/// ACL link-up budget for fallback MAC/address-type probes
const PROBE_LINK_TIMEOUT: Duration = Duration::from_secs(4);
/// Total budget for fallback MAC/address-type probes (discovery once link is up)
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Pacing gap between failed candidate connect attempts so HCI state settles
const CANDIDATE_GAP: Duration = Duration::from_millis(250);
/// Short settle pause after subscribing/direct reads before first `0xFE` query
const POST_SUBSCRIBE_SETTLE: Duration = Duration::from_millis(120);
/// How long each initial `0xFE` read query waits for its answer block
const QUERY_TIMEOUT: Duration = Duration::from_millis(1200);
/// Small pacing gap between sequential initial `0xFE` queries
const QUERY_GAP: Duration = Duration::from_millis(60);
/// Delay before running a single fast follow-up query pass for missed fields
const FAST_FILL_DELAY: Duration = Duration::from_secs(6);
/// Maximum automatic follow-up passes for fields the earbud never answered
const MAX_MISSING_PASSES: u8 = 2;
/// Interval between read-only direct battery (`0008`) polls while connected
/// and its notifications are subscribed: a safety net for a missed one
const BATTERY_POLL: Duration = Duration::from_secs(120);
/// Battery poll cadence when `0008` notifications could not be subscribed:
/// without them the poll is the only fresh reading, so it runs oftener
const BATTERY_POLL_FALLBACK: Duration = Duration::from_secs(45);
/// Low-power LE link parameters for strictly read-only telemetry:
/// 60 ms connection interval (`0x0030 * 1.25 ms`), peripheral may skip up to
/// 6 empty events (`~420 ms` idle wakeup, ~2.4 Hz vs 33 Hz default), 5 s supervision timeout.
const LOW_POWER_LINK: (u16, u16, u16) = (0x0030, 6, 500);
/// Wait before re-scanning and retrying GATT after a failed/dropped link
const RETRY_GAP: Duration = Duration::from_secs(8);
/// Maximum fast-retry GATT cycles before switching to low-duty periodic watch
const MAX_OPENS: u32 = 3;
/// Interval between BLE watch scans while waiting for a case lid open / beacon.
/// Earbuds only advertise LE in brief bursts after the lid opens or a wake-up,
/// so the watch scans often and long instead of the old 4 s every 90 s that
/// routinely slept through them.
const BG_SCAN_INTERVAL: Duration = Duration::from_secs(30);
/// Window length for each periodic BLE watch scan
const BG_SCAN_WINDOW: Duration = Duration::from_secs(12);

/// Standard Bluetooth Base UUID (`0000xxxx-0000-1000-8000-00805f9b34fb`) suffix bytes `4..16`
const BT_BASE_UUID_TAIL: [u8; 12] = [0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB];

/// Extracts a 16-bit UUID whether stored as `uuid16` or as full Bluetooth Base 128-bit UUID.
fn base_uuid16(uuid16: u16, uuid128: &[u8; 16]) -> Option<u16> {
    if uuid16 != 0 {
        return Some(uuid16);
    }
    if uuid128[0..2] == [0x00, 0x00] && uuid128[4..16] == BT_BASE_UUID_TAIL {
        Some(u16::from_be_bytes([uuid128[2], uuid128[3]]))
    } else {
        None
    }
}

/// QCY/Wuqi derived LE control address (`classic[5].wrapping_add(1)`).
fn derived_le_addr(classic: [u8; 6]) -> [u8; 6] {
    [classic[0], classic[1], classic[2], classic[3], classic[4], classic[5].wrapping_add(1)]
}

/// Builds a strictly read-only `0xFE` query frame (`FF 03 FE 01 <cmd>`).
/// This is the ONLY frame builder in this module; no write frames exist.
fn query_frame(cmd: u8) -> [u8; 5] {
    [0xFF, 0x03, CMD_REQUEST, 0x01, cmd]
}

/// Longest plausible framed packet held by [`BlockParser`]: the blocks this
/// protocol carries are a few bytes each, but a notification may batch
/// several; anything claiming more is a stray `0xFF`, not a frame
const MAX_FRAME: usize = 64;

/// The command blocks of one whole frame (`FF <len> <body>`), where the body
/// is `[cmd, plen, params…]` blocks packed end to end; `None` when a sub-block
/// overruns the body (the `0xFF` that opened it was junk, not a frame)
fn frame_blocks(frame: &[u8]) -> Option<Vec<(u8, Vec<u8>)>> {
    let body = frame.get(2..)?;
    let mut out = Vec::new();
    let mut p = 0;
    while p < body.len() {
        if p + 1 >= body.len() {
            return None;
        }
        let (cmd, plen) = (body[p], body[p + 1] as usize);
        if p + 2 + plen > body.len() {
            return None;
        }
        out.push((cmd, body[p + 2..p + 2 + plen].to_vec()));
        p += 2 + plen;
    }
    Some(out)
}

/// Whether `buf` starts with a whole, exactly-parsing frame
fn whole_frame_at(buf: &[u8]) -> bool {
    buf.len() >= 2
        && buf[0] == 0xFF
        && 2 + buf[1] as usize <= MAX_FRAME
        && buf.len() >= 2 + buf[1] as usize
        && frame_blocks(&buf[..2 + buf[1] as usize]).is_some()
}

/// Cuts notifications into command blocks over time: one may come in pieces
/// (held in `buf`), one piece may hold several, and junk is skipped. A stray
/// `0xFF` whose length byte runs past the real frame behind it is dropped
/// byte by byte until the real frame parses, instead of swallowing it.
#[derive(Default)]
struct BlockParser {
    buf: Vec<u8>,
}

impl BlockParser {
    fn feed(&mut self, data: &[u8]) -> Vec<(u8, Vec<u8>)> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            let Some(start) = self.buf.iter().position(|&b| b == 0xFF) else {
                self.buf.clear();
                break;
            };
            self.buf.drain(..start);
            if self.buf.len() < 2 {
                break;
            }
            let total = 2 + self.buf[1] as usize;
            if total > MAX_FRAME {
                // No packet is this long: the 0xFF was stray
                self.buf.remove(0);
                continue;
            }
            if self.buf.len() < total {
                // Incomplete: hold it, unless a whole frame already sits
                // behind the stray start byte (then it began none)
                if let Some(at) = (1..self.buf.len()).find(|&i| self.buf[i] == 0xFF && whole_frame_at(&self.buf[i..])) {
                    self.buf.drain(..at);
                    continue;
                }
                break;
            }
            match frame_blocks(&self.buf[..total]) {
                Some(blocks) => {
                    out.extend(blocks);
                    self.buf.drain(..total);
                }
                None => {
                    self.buf.remove(0);
                }
            }
        }
        if self.buf.len() > MAX_FRAME {
            self.buf.clear();
        }
        out
    }

    /// Drops a held partial frame (a dead link's tail must not poison the next)
    fn reset(&mut self) {
        self.buf.clear();
    }
}

/// One advertiser's manufacturer data: who it is, told apart by the
/// control MAC it names (the streamed device's classic address)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mfr {
    pub company: u16,
    /// Big-endian from the first two payload bytes (e.g. `0x5D41` for Wuqi/iSUPER)
    pub vendor_id: u16,
    /// Left, right, case battery readings advertised in `payload[5..8]`;
    /// `None`: that side reported no level (`bud`'s sentinel)
    pub batteries: [Option<BudBattery>; 3],
    /// The advertised battery bytes as they arrived (`payload[5..8]`), kept
    /// for the raw-value log: `bud`'s parsed `None` alone cannot tell a
    /// `0x7F` sentinel from `0xFF` or a stale charge while diagnosing
    pub raw_batteries: [u8; 3],
    /// The classic address of the control side, unscrambled
    pub control: [u8; 6],
    /// The other earbud's classic address (the control one when not given)
    pub other: [u8; 6],
}

/// Calls `f(ad_type, data)` for each valid AD structure in `adv`.
fn walk_ad(adv: &[u8], mut f: impl FnMut(u8, &[u8])) {
    let mut i = 0;
    while i + 1 < adv.len() {
        let len = adv[i] as usize;
        if len == 0 || i + 1 + len > adv.len() {
            break;
        }
        f(adv[i + 1], &adv[i + 2..i + 1 + len]);
        i += 1 + len;
    }
}

/// The manufacturer field (company `0x522C`/`0x521C`/`0x05D6`) of one
/// advertising payload, its long form: vendor id, battery bytes at 5/6/7
/// and the two MACs scrambled over bytes 11..24
fn parse_mfr(adv: &[u8]) -> Option<Mfr> {
    let mut out = None;
    walk_ad(adv, |ty, v| {
        if out.is_none() && ty == 0xFF && v.len() >= 2 {
            let company = u16::from_le_bytes([v[0], v[1]]);
            if COMPANY_IDS.contains(&company) {
                let d = &v[2..];
                if d.len() >= 17 {
                    let mac = |idx: [usize; 6]| [d[idx[0]], d[idx[1]], d[idx[2]], d[idx[3]], d[idx[4]], d[idx[5]]];
                    let control = mac([12, 11, 13, 16, 15, 14]);
                    let other = if d.len() >= 24 { mac([19, 18, 20, 23, 22, 21]) } else { control };
                    let batteries = [bud(d[5]), bud(d[6]), bud(d[7])];
                    let raw_batteries = [d[5], d[6], d[7]];
                    out = Some(Mfr {
                        company,
                        vendor_id: u16::from_be_bytes([d[0], d[1]]),
                        batteries,
                        raw_batteries,
                        control,
                        other,
                    });
                }
            }
        }
    });
    out
}

fn mfr_summary(r: &LeScanResult) -> Vec<String> {
    let mut out = Vec::new();
    for data in [&r.adv, &r.scan_rsp] {
        walk_ad(data, |ty, v| {
            if ty == 0xFF && v.len() >= 2 {
                let company = u16::from_le_bytes([v[0], v[1]]);
                let d = &v[2..];
                if COMPANY_IDS.contains(&company) {
                    let hex: String = d.iter().map(|b| format!("{b:02X}")).collect();
                    out.push(format!("0x{company:04X}={hex}"));
                } else {
                    out.push(format!("0x{company:04X}:{}B", d.len()));
                }
            }
        });
    }
    out
}

fn mfr_of(r: &LeScanResult) -> Option<Mfr> {
    parse_mfr(&r.adv).or_else(|| parse_mfr(&r.scan_rsp))
}

/// One battery byte: bits 0-6 the level, bit 7 charging. A level above 100
/// (`0x7F`, or `0xFF` with the charging bit) is the earbuds' "not there /
/// unknown" sentinel, like the other vendor modules read it: no reading,
/// never a clamped 100%-and-charging. A plain `0x00` is the same sentinel
/// on this firmware: captured 2026-12-17 with the right bud alone in its
/// closed case, `0008` read `[51, 00, 34]` while the worn left bud read 81%
/// — as a genuine 0% it fired a false battery-critical alert for a bud
/// that was only in its case. `0x80` (0% with the charging bit) stays a
/// reading: an empty bud on charge
fn bud(b: u8) -> Option<BudBattery> {
    let level = b & 0x7F;
    (b != 0x00 && level <= 100).then_some(BudBattery { percent: level, charging: b & 0x80 != 0 })
}

/// The three battery bytes of characteristic `0008` (left, right, case)
fn parse_battery(v: &[u8]) -> Option<[Option<BudBattery>; 3]> {
    Some([bud(*v.first()?), bud(*v.get(1)?), bud(*v.get(2)?)])
}

/// Firmware version from characteristic `0007`: three bytes for one side,
/// six for left and right (never read `0x180A` which returns `"0.0.0.0"`)
fn parse_version(v: &[u8]) -> Option<String> {
    let side = |s: &[u8]| format!("{}.{}.{}", s[0], s[1], s[2]);
    match v.len() {
        3 => Some(side(v)),
        6 => Some(format!("{} / {}", side(&v[..3]), side(&v[3..]))),
        _ => None,
    }
}

/// Parses a QCY/Wuqi boolean byte: `0x01` = on, `0x02` or `0x00` = off
fn parse_bool(params: &[u8]) -> Option<bool> {
    match params.first().copied()? {
        0x01 => Some(true),
        0x00 | 0x02 => Some(false),
        _ => None,
    }
}

/// Parses ANC / Transparency triple `[mode, sub_scene, noise_value]` (`0x17`):
/// - `[0x02, ..]` -> Off (Normal)
/// - `[0x01, 0x05, ..]` -> Adaptive ANC
/// - `[0x01, ..]` -> Noise Cancellation (Indoor/Commuting/Crowd/Anti-Wind)
/// - `[0x03, ..]` -> Transparency
fn parse_noise(params: &[u8]) -> Option<(NoiseMode, [u8; 3])> {
    let raw = <[u8; 3]>::try_from(params.get(..3)?).ok()?;
    let mode = match raw[0] {
        0x02 => NoiseMode::Off,
        0x01 if raw[1] == 0x05 => NoiseMode::Adaptive,
        0x01 => NoiseMode::NoiseCancellation,
        0x03 => NoiseMode::Transparency,
        _ => return None,
    };
    Some((mode, raw))
}

/// Accumulated read-only state for an iSUPER / Wuqi session
struct State {
    status: BudsStatus,
    /// Notification cutter, held across packets: one frame may arrive in
    /// pieces (reset per GATT session in `sync_and_watch`)
    parser: BlockParser,
}

impl State {
    fn new() -> Self {
        Self { status: BudsStatus { read_only: true, ..Default::default() }, parser: BlockParser::default() }
    }

    fn set_batteries(&mut self, b: [Option<BudBattery>; 3], source: &str) -> bool {
        let mut changed = false;
        let next = (b[0], b[1], b[2]);
        if (self.status.left, self.status.right, self.status.case) != next {
            self.status.left = next.0;
            self.status.right = next.1;
            self.status.case = next.2;
            changed = true;
        }
        changed | self.set_source(source)
    }

    /// Drops the fields only a live GATT session supplied (the query answers),
    /// keeping batteries and firmware as last-known: when the link drops the
    /// status falls back to beacon-only, and stale GATT modes must not ride
    /// along under the `"beacon"` label. True if anything was cleared
    fn clear_gatt_fields(&mut self) -> bool {
        let s = &mut self.status;
        let mut changed = false;
        changed |= s.noise.take().is_some();
        changed |= s.noise_raw.take().is_some();
        changed |= s.low_latency.take().is_some();
        changed |= s.ldac.take().is_some();
        changed |= s.wear_detection.take().is_some();
        changed |= s.sleep_mode.take().is_some();
        changed |= s.eq_preset.take().is_some();
        changed |= s.multipoint.take().is_some();
        changed
    }

    fn set_source(&mut self, source: &str) -> bool {
        if self.status.source.as_deref() != Some(source) {
            self.status.source = Some(source.to_owned());
            true
        } else {
            false
        }
    }

    fn set_firmware(&mut self, fw: String) -> bool {
        if self.status.firmware.as_deref() != Some(fw.as_str()) {
            self.status.firmware = Some(fw);
            true
        } else {
            false
        }
    }

    /// Applies one decoded `[cmd, params]` block from `00001002`; true if state changed
    fn apply_block(&mut self, cmd: u8, params: &[u8]) -> bool {
        match cmd {
            CMD_GAME => {
                let Some(on) = parse_bool(params) else { return false };
                if self.status.low_latency != Some(on) {
                    self.status.low_latency = Some(on);
                    return true;
                }
            }
            CMD_NOISE => {
                if let Some((mode, raw)) = parse_noise(params) {
                    let mut changed = false;
                    if self.status.noise != Some(mode) {
                        self.status.noise = Some(mode);
                        changed = true;
                    }
                    if self.status.noise_raw != Some(raw) {
                        self.status.noise_raw = Some(raw);
                        changed = true;
                    }
                    return changed;
                } else if let Ok(raw) = <[u8; 3]>::try_from(params.get(..3).unwrap_or(&[]))
                    && self.status.noise_raw != Some(raw)
                {
                    tracing::debug!("iSUPER: unmapped ANC triple {:02X?}", raw);
                    self.status.noise_raw = Some(raw);
                    return true;
                }
            }
            CMD_LDAC => {
                let Some(on) = parse_bool(params) else { return false };
                if self.status.ldac != Some(on) {
                    self.status.ldac = Some(on);
                    return true;
                }
            }
            CMD_WEAR => {
                let Some(on) = parse_bool(params) else { return false };
                if self.status.wear_detection != Some(on) {
                    self.status.wear_detection = Some(on);
                    return true;
                }
            }
            CMD_SLEEP => {
                let Some(on) = parse_bool(params) else { return false };
                if self.status.sleep_mode != Some(on) {
                    self.status.sleep_mode = Some(on);
                    return true;
                }
            }
            CMD_EQ_PRESET => {
                let Some(preset) = params.first().copied() else { return false };
                if self.status.eq_preset != Some(preset) {
                    self.status.eq_preset = Some(preset);
                    return true;
                }
            }
            CMD_MULTIPOINT | CMD_MULTIPOINT_ALT => {
                let Some(on) = parse_bool(params) else { return false };
                if self.status.multipoint != Some(on) {
                    self.status.multipoint = Some(on);
                    return true;
                }
            }
            _ => {
                tracing::debug!("iSUPER: unsolicited block 0x{cmd:02X} {:02X?}", params);
            }
        }
        false
    }

    fn apply_packet(&mut self, data: &[u8]) -> (bool, Vec<u8>) {
        let mut changed = false;
        let mut cmds = Vec::new();
        for (cmd, params) in self.parser.feed(data) {
            cmds.push(cmd);
            changed |= self.apply_block(cmd, &params);
        }
        (changed, cmds)
    }

    fn has_anything(&self) -> bool {
        let s = &self.status;
        s.left.is_some()
            || s.right.is_some()
            || s.case.is_some()
            || s.noise.is_some()
            || s.noise_raw.is_some()
            || s.low_latency.is_some()
            || s.firmware.is_some()
            || s.ldac.is_some()
            || s.wear_detection.is_some()
            || s.sleep_mode.is_some()
            || s.eq_preset.is_some()
            || s.multipoint.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Discovered {
    scan: LeScanResult,
    mfr: Option<Mfr>,
    via: &'static str,
}

fn has_wuqi_uuid(r: &LeScanResult) -> bool {
    if r.uuids16.iter().any(|&u| u == SERVICE_A001 || u == SERVICE_7033) {
        return true;
    }
    let mut found = false;
    for data in [&r.adv, &r.scan_rsp] {
        walk_ad(data, |ty, v| {
            if !found && matches!(ty, 0x06 | 0x07) {
                for chunk in v.as_chunks::<16>().0 {
                    let mut be = [0u8; 16];
                    for (i, b) in chunk.iter().rev().enumerate() {
                        be[i] = *b;
                    }
                    if matches!(base_uuid16(0, &be), Some(SERVICE_A001 | SERVICE_7033)) {
                        found = true;
                        break;
                    }
                }
            }
        });
    }
    found
}

fn via_rank(via: &str) -> u8 {
    match via {
        "beacon" => 5,
        "identity" => 4,
        "derived_mac" => 3,
        "wuqi_uuid" => 2,
        "beacon_passive" => 1,
        _ => 0,
    }
}

/// Selects the best iSUPER/Wuqi advertiser from `list` matching `addr`:
/// 1. Connectable advert carrying a `0x522C`/`0x521C`/`0x05D6` beacon for `addr` (`"beacon"`)
/// 2. Connectable RPA whose CTKD/bond identity resolves to `derived` or `addr` (`"identity"`)
/// 3. Connectable advert at QCY/Wuqi's derived LE address (`classic[5] + 1`) or `addr` (`"derived_mac"`)
/// 4. Connectable advert exposing Wuqi/QCY service UUID `0xA001` or `0x7033` (`"wuqi_uuid"`),
///    unless its beacon names a different control MAC: that is positive evidence
///    of another pair of earbuds in the room, and its beacon batteries/MACs must
///    never be attached to this device (the `"wuqi_uuid"` hit then carries no `mfr`)
/// 5. Passive (non-connectable) advert carrying a matching manufacturer beacon (`"beacon_passive"`)
fn pick_advert(list: &[LeScanResult], addr: [u8; 6]) -> Option<Discovered> {
    let derived = derived_le_addr(addr);
    let mut best: Option<Discovered> = None;
    for r in list {
        let mfr = mfr_of(r);
        let mfr_matches = mfr.as_ref().is_some_and(|m| m.control == addr || m.other == addr);
        // A beacon naming a different control MAC: this advert is another
        // pair of earbuds, whatever else it carries
        let mfr_unrelated = mfr.is_some() && !mfr_matches;
        let id_matches = r.identity.is_some_and(|id| id.addr == derived || id.addr == addr);
        let mac_matches = r.addr.addr == derived || r.addr.addr == addr;
        let uuid_matches = has_wuqi_uuid(r);
        let via = if r.connectable && mfr_matches {
            "beacon"
        } else if r.connectable && id_matches {
            "identity"
        } else if r.connectable && mac_matches {
            "derived_mac"
        } else if r.connectable && uuid_matches && !mfr_unrelated {
            "wuqi_uuid"
        } else if !r.connectable && mfr_matches {
            "beacon_passive"
        } else {
            continue;
        };
        // Only a matching beacon's batteries and MACs belong to this device:
        // an identity/derived hit carrying another pair's beacon keeps none
        let mfr = if mfr_matches { mfr } else { None };
        best = better_discovered(best, Some(Discovered { scan: r.clone(), mfr, via }));
        if via == "beacon" {
            return best;
        }
    }
    best
}

fn better_discovered(a: Option<Discovered>, b: Option<Discovered>) -> Option<Discovered> {
    match (a, b) {
        (Some(x), Some(y)) => {
            if via_rank(y.via) > via_rank(x.via) {
                Some(y)
            } else {
                Some(x)
            }
        }
        (x, y) => x.or(y),
    }
}

/// Scans over BLE for an iSUPER/QCY/Wuqi advertiser matching `addr`
/// (manufacturer beacon or derived LE MAC), stopping early as soon as a
/// connectable beacon is seen.
fn find_advert(
    host: &dyn VendorHost,
    addr: [u8; 6],
    window: Duration,
    log_miss: bool,
    stop: &AtomicBool,
) -> Option<Discovered> {
    if !host.gatt_ready() {
        tracing::info!("iSUPER: Bluetooth LE links are not running (LE core off)");
        return None;
    }
    // While a voice link (SCO/eSCO) is up the radio belongs to the call:
    // scanning beside it only adds failed contacts and PLC on the mic path
    if host.voice_active() {
        tracing::debug!("iSUPER: BLE scan paused while a voice link is up");
        return None;
    }
    if !host.le_scan_start() {
        tracing::info!("iSUPER: BLE scan could not start");
        return None;
    }
    let deadline = Instant::now() + window;
    let mut found: Option<Discovered> = None;
    let mut paused = false;
    while Instant::now() < deadline && !stop.load(Ordering::Acquire) {
        // A call starting mid-scan ends the scan at once (see the pre-check)
        if host.voice_active() {
            paused = true;
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(SCAN_POLL.min(left));
        if let Some(hit) = pick_advert(&host.le_scan_results(), addr) {
            let done = hit.via == "beacon";
            found = better_discovered(found, Some(hit));
            if done {
                break;
            }
        }
    }
    let tail = host.le_scan_stop();
    let hit = if found.as_ref().is_some_and(|h| h.via == "beacon") {
        found
    } else {
        better_discovered(found, pick_advert(&tail, addr))
    };
    if hit.is_none() && log_miss && !paused {
        tracing::info!(
            "iSUPER: no BLE match for {} in {} ms ({} advertiser(s))",
            link_api::addr_str(&addr),
            window.as_millis(),
            tail.len(),
        );
        if tracing::enabled!(tracing::Level::TRACE) {
            let mut sorted: Vec<&LeScanResult> = tail.iter().collect();
            sorted.sort_by_key(|a| std::cmp::Reverse(a.rssi));
            let seen: Vec<String> = sorted
                .into_iter()
                .take(12)
                .map(|r| {
                    let id = r.identity.map_or_else(String::new, |i| format!(",id={i}"));
                    let name = if r.name.is_empty() { String::new() } else { format!(",name={:?}", r.name) };
                    let uuids = if r.uuids16.is_empty() { String::new() } else { format!(",uuids={:04X?}", r.uuids16) };
                    let mfrs = mfr_summary(r);
                    let mfr = if mfrs.is_empty() { String::new() } else { format!(",mfr={mfrs:?}") };
                    format!(
                        "{}(t={},conn={},rssi={}{}{}{}{})",
                        r.addr, r.addr.addr_type, r.connectable, r.rssi, name, uuids, mfr, id
                    )
                })
                .collect();
            tracing::trace!("iSUPER: nearby BLE advertisers seen={seen:?}");
        }
    }
    hit
}

fn push_candidate(
    out: &mut Vec<(LeAddr, Duration, Duration)>,
    addr: LeAddr,
    link_timeout: Duration,
    total_timeout: Duration,
) {
    if !out.iter().any(|(existing, ..)| *existing == addr) {
        out.push((addr, link_timeout, total_timeout));
    }
}

/// The bonded-keys retry pass covers only the top candidate(s) (the seen
/// connectable address or the derived control MAC): they are the ones this
/// PC could hold keys for, and bounding the pass keeps a silent earbuds'
/// failure cycle short.
fn bonded_candidates(candidates: &[(LeAddr, Duration, Duration)]) -> &[(LeAddr, Duration, Duration)] {
    &candidates[..candidates.len().min(2)]
}

/// Builds a deduplicated, ordered list of read-only BLE GATT targets with
/// `(addr, link_timeout, total_timeout)`. When a beacon was found, prioritizes
/// the seen connectable address, any resolved identity, QCY/Wuqi derived LE MACs
/// (`classic[5] + 1` as Public then Random), and fallback classic/secondary
/// addresses. Without a beacon, runs a bounded direct probe on the derived LE
/// Control MAC (Public then Random).
fn gatt_candidates(device: [u8; 6], found: Option<&Discovered>) -> Vec<(LeAddr, Duration, Duration)> {
    let mut out = Vec::new();
    let dev_derived = derived_le_addr(device);
    let Some(disc) = found else {
        push_candidate(
            &mut out,
            LeAddr { addr: dev_derived, addr_type: LeAddr::PUBLIC },
            PROBE_LINK_TIMEOUT,
            PROBE_TIMEOUT,
        );
        push_candidate(
            &mut out,
            LeAddr { addr: dev_derived, addr_type: LeAddr::RANDOM },
            PROBE_LINK_TIMEOUT,
            PROBE_TIMEOUT,
        );
        return out;
    };

    if disc.scan.connectable {
        push_candidate(&mut out, disc.scan.addr, CONNECT_LINK_TIMEOUT, CONNECT_TIMEOUT);
    }
    if let Some(id) = disc.scan.identity {
        push_candidate(&mut out, id, CONNECT_LINK_TIMEOUT, CONNECT_TIMEOUT);
    }
    if let Some(mfr) = &disc.mfr {
        let ctrl_derived = derived_le_addr(mfr.control);
        push_candidate(
            &mut out,
            LeAddr { addr: ctrl_derived, addr_type: LeAddr::PUBLIC },
            CONNECT_LINK_TIMEOUT,
            CONNECT_TIMEOUT,
        );
        push_candidate(
            &mut out,
            LeAddr { addr: ctrl_derived, addr_type: LeAddr::RANDOM },
            PROBE_LINK_TIMEOUT,
            PROBE_TIMEOUT,
        );
    }
    push_candidate(
        &mut out,
        LeAddr { addr: dev_derived, addr_type: LeAddr::PUBLIC },
        CONNECT_LINK_TIMEOUT,
        CONNECT_TIMEOUT,
    );
    push_candidate(
        &mut out,
        LeAddr { addr: dev_derived, addr_type: LeAddr::RANDOM },
        PROBE_LINK_TIMEOUT,
        PROBE_TIMEOUT,
    );
    push_candidate(&mut out, LeAddr { addr: device, addr_type: LeAddr::PUBLIC }, PROBE_LINK_TIMEOUT, PROBE_TIMEOUT);
    if let Some(mfr) = &disc.mfr {
        push_candidate(
            &mut out,
            LeAddr { addr: mfr.control, addr_type: LeAddr::PUBLIC },
            PROBE_LINK_TIMEOUT,
            PROBE_TIMEOUT,
        );
        if mfr.other != mfr.control && mfr.other != device {
            push_candidate(
                &mut out,
                LeAddr { addr: derived_le_addr(mfr.other), addr_type: LeAddr::PUBLIC },
                PROBE_LINK_TIMEOUT,
                PROBE_TIMEOUT,
            );
        }
    }
    out
}

fn format_service_uuid(s: &link_api::LeGattService) -> String {
    if let Some(u16) = base_uuid16(s.uuid16, &s.uuid128) {
        format!("0x{u16:04X}")
    } else {
        s.uuid128.iter().map(|b| format!("{b:02X}")).collect()
    }
}

/// An open read-only BLE GATT link to service `0000A001`
struct GattLink {
    device: LeDeviceId,
    write_handle: u16,
    battery_handle: Option<u16>,
    version_handle: Option<u16>,
    touch_handle: Option<u16>,
    rx: Receiver<Vec<u8>>,
    /// `0008` battery notifications when the earbuds offer them (best-effort:
    /// a refusal leaves this `None` and the poll cadence takes over); the
    /// `None` also keeps the longer poll interval from being trusted blindly
    battery_rx: Option<Receiver<Vec<u8>>>,
}

impl GattLink {
    fn open_addr(
        host: &dyn VendorHost,
        target: LeAddr,
        link_timeout: Duration,
        timeout: Duration,
        bonded: bool,
    ) -> Result<GattLink, String> {
        // Strictly read-only either way: the plain path opens without SM
        // pairing/encryption so we never push a bond onto earbuds; the
        // bonded path reuses only the keys already stored for this device
        // (`keys_only` fails instead of pairing, and never creates or
        // deletes a bond).
        let device = if bonded {
            host.le_connect_with_keys_within(target, link_timeout, timeout, Some(LOW_POWER_LINK))
        } else {
            host.le_connect_bare_unsecured_within(target, "iSUPER", link_timeout, timeout, Some(LOW_POWER_LINK))
        }
        .map_err(|e| e.to_string())?;
        let services = host.le_services(device);
        let Some(svc) = services.iter().find(|s| base_uuid16(s.uuid16, &s.uuid128) == Some(SERVICE_A001)) else {
            let has_7033 = services.iter().any(|s| base_uuid16(s.uuid16, &s.uuid128) == Some(SERVICE_7033));
            let uuids: Vec<String> = services.iter().map(format_service_uuid).collect();
            tracing::info!(
                "iSUPER: GATT service 0x{SERVICE_A001:04X} not found on {}(t={}) (0x{SERVICE_7033:04X}: {has_7033}, services={uuids:?})",
                target,
                target.addr_type,
            );
            host.le_disconnect(device);
            return Err(format!("missing 0x{SERVICE_A001:04X}"));
        };
        let handle = |wanted: u16| {
            svc.chars.iter().find(|c| base_uuid16(c.uuid16, &c.uuid128) == Some(wanted)).map(|c| c.value_handle)
        };
        let (Some(write_handle), Some(notify_handle)) = (handle(CHAR_WRITE), handle(CHAR_NOTIFY)) else {
            tracing::info!("iSUPER: control characteristics 0x{CHAR_WRITE:04X}/0x{CHAR_NOTIFY:04X} missing");
            host.le_disconnect(device);
            return Err("missing control chars".into());
        };
        // Layer 2 rule: subscribe to 00001002 notifications FIRST
        let rx = match host.le_watch(device, notify_handle) {
            Ok(rx) => rx,
            Err(e) => {
                let sec_hint = if matches!(e, 0x05 | 0x08 | 0x0F) { " (security/encryption required)" } else { "" };
                tracing::info!("iSUPER: failed to subscribe to 0x{CHAR_NOTIFY:04X} (ATT 0x{e:02X}{sec_hint})");
                host.le_disconnect(device);
                return Err(format!("ATT 0x{e:02X}"));
            }
        };
        let battery_handle = handle(CHAR_BATTERY);
        // Best-effort second subscription, `0008` battery notifications: it
        // only turns notifications on (the same read-only mechanism as
        // `00001002`, never a value or setting write). A refusal — no notify
        // property, an ATT error — must not lose the session the `00001002`
        // subscription just opened: fall back to polling `0008` instead.
        let battery_rx = battery_handle.and_then(|h| match host.le_watch(device, h) {
            Ok(rx) => {
                tracing::info!("iSUPER: subscribed to 0x{CHAR_BATTERY:04X} battery notifications");
                Some(rx)
            }
            Err(e) => {
                tracing::debug!("iSUPER: 0x{CHAR_BATTERY:04X} notifications refused (ATT 0x{e:02X}); polling instead");
                None
            }
        });
        Ok(GattLink {
            device,
            write_handle,
            battery_handle,
            version_handle: handle(CHAR_VERSION),
            touch_handle: handle(CHAR_TOUCH),
            rx,
            battery_rx,
        })
    }

    fn open_candidates(
        host: &dyn VendorHost,
        device: [u8; 6],
        found: Option<&Discovered>,
        has_beacon: bool,
        stop: &AtomicBool,
    ) -> Option<GattLink> {
        if !host.gatt_ready() || host.voice_active() {
            // LE core off, or a voice link is up (the radio belongs to the
            // call; an already-open GATT link is unaffected and keeps syncing)
            return None;
        }
        let candidates = gatt_candidates(device, found);
        let mut errs = Vec::new();
        // Plain unsecured connects first (the fast path that works whenever
        // the earbuds answer at all); only if every candidate refused do we
        // retry the top candidates with the stored keys, which some
        // firmware states answer when they ignore an unsecured link.
        if let Some(link) = Self::try_candidates(host, &candidates, false, stop, &mut errs) {
            return Some(link);
        }
        if !stop.load(Ordering::Acquire)
            && let Some(link) = Self::try_candidates(host, bonded_candidates(&candidates), true, stop, &mut errs)
        {
            return Some(link);
        }
        if !stop.load(Ordering::Acquire) && !errs.is_empty() {
            let fallback = if has_beacon { "beacon-only state" } else { "periodic watch" };
            tracing::info!("iSUPER: BLE GATT connect failed [{}]; keeping {fallback}", errs.join(", "));
        }
        None
    }

    /// Tries each candidate in order with one connect style, appending a
    /// labelled reason per failure; `None` when all refused (or stopped)
    fn try_candidates(
        host: &dyn VendorHost,
        candidates: &[(LeAddr, Duration, Duration)],
        bonded: bool,
        stop: &AtomicBool,
        errs: &mut Vec<String>,
    ) -> Option<GattLink> {
        for (i, &(target, link_timeout, timeout)) in candidates.iter().enumerate() {
            if stop.load(Ordering::Acquire) {
                return None;
            }
            match Self::open_addr(host, target, link_timeout, timeout, bonded) {
                Ok(link) => {
                    let how = if bonded { " (bonded keys)" } else { "" };
                    tracing::info!("iSUPER: GATT connected via {}(t={}){how}", target, target.addr_type);
                    return Some(link);
                }
                Err(reason) => {
                    let how = if bonded { ",bonded" } else { "" };
                    errs.push(format!("{}(t={}{}): {reason}", target, target.addr_type, how));
                }
            }
            if i + 1 < candidates.len() && !sleep_interruptible(CANDIDATE_GAP, stop) {
                return None;
            }
        }
        None
    }

    /// Sends a strictly read-only `0xFE` query frame to `00001001`
    fn send_query(&self, host: &dyn VendorHost, cmd: u8) -> bool {
        host.le_write_command(self.device, self.write_handle, query_frame(cmd).to_vec()).is_ok()
    }

    fn close(self, host: &dyn VendorHost) {
        host.le_disconnect(self.device);
    }
}

/// Waits for `cmd` on `rx` (applying all arrived blocks into `state`) up to `timeout`.
/// Returns `Ok(true)` if `cmd` arrived, `Ok(false)` on timeout/stop, `Err(())` if disconnected.
fn wait_query(
    rx: &Receiver<Vec<u8>>,
    cmd: u8,
    timeout: Duration,
    stop: &AtomicBool,
    state: &mut State,
    changed: &mut bool,
) -> Result<bool, ()> {
    let until = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        match rx.recv_timeout(left.min(Duration::from_millis(150))) {
            Ok(data) => {
                let (c, cmds) = state.apply_packet(&data);
                *changed |= c;
                if cmds.contains(&cmd) {
                    return Ok(true);
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(()),
        }
    }
}

fn sleep_interruptible(d: Duration, stop: &AtomicBool) -> bool {
    let until = Instant::now() + d;
    while Instant::now() < until {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        std::thread::sleep(Duration::from_millis(100).min(left));
    }
    !stop.load(Ordering::Acquire)
}

/// Sleeps up to `d`, waking early if `stop` or `refresh` is signalled.
fn sleep_interruptible_refresh(d: Duration, stop: &AtomicBool, refresh: &AtomicBool) -> bool {
    let until = Instant::now() + d;
    while Instant::now() < until {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        if refresh.load(Ordering::Acquire) {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        std::thread::sleep(Duration::from_millis(100).min(left));
    }
    !stop.load(Ordering::Acquire)
}

/// Background read-only monitor for iSUPER / QCY / Wuqi earbuds while a
/// classic A2DP stream runs. Dropping it stops the thread and closes GATT.
pub struct Session {
    stop: Arc<AtomicBool>,
    refresh: Arc<AtomicBool>,
}

impl Session {
    /// Starts the background read-only state reader for `device`.
    /// Updates are emitted through `events`.
    pub fn start(host: Arc<dyn VendorHost>, device: [u8; 6], events: BudsReport) -> Option<Session> {
        let stop = Arc::new(AtomicBool::new(false));
        let refresh = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let refresh_flag = refresh.clone();
        let spawned = std::thread::Builder::new().name("isuper-read".into()).spawn(move || {
            run(host.as_ref(), device, &events, &flag, &refresh_flag);
        });
        match spawned {
            Ok(_) => Some(Session { stop, refresh }),
            Err(e) => {
                tracing::warn!("iSUPER: could not start read-only monitor thread ({e})");
                None
            }
        }
    }

    /// Wakes the monitor to scan and retry read-only GATT status immediately.
    pub fn refresh(&self) {
        self.refresh.store(true, Ordering::Release);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn log_matched(hit: &Discovered, classic: [u8; 6]) {
    let derived = derived_le_addr(classic);
    let mfr_info = hit.mfr.as_ref().map_or_else(
        || "vendorId=none".to_string(),
        |m| {
            format!(
                "vendorId=0x{:04X}, ctrl={}, other={}, rawBatt={:02X?}",
                m.vendor_id,
                link_api::addr_str(&m.control),
                link_api::addr_str(&m.other),
                m.raw_batteries,
            )
        },
    );
    tracing::info!(
        "iSUPER: matched {} (addr={}(t={}), conn={}, derived={}, {})",
        hit.via,
        hit.scan.addr,
        hit.scan.addr.addr_type,
        hit.scan.connectable,
        link_api::addr_str(&derived),
        mfr_info,
    );
}

fn publish_state(events: &BudsReport, state: &State, published: &mut bool, force_clear: bool, stop: &AtomicBool) {
    if force_clear {
        if *published && !stop.load(Ordering::Acquire) {
            events(None);
            *published = false;
        }
        return;
    }
    if !stop.load(Ordering::Acquire) && state.has_anything() {
        events(Some(state.status.clone()));
        *published = true;
    }
}

/// The read-only `0xFE` queries whose value is still unknown, in [`INITIAL_QUERIES`]
/// priority order: a block the earbuds did not answer while the stream was still
/// settling stays missing until it is asked again.
fn missing_queries(s: &BudsStatus) -> Vec<u8> {
    INITIAL_QUERIES
        .iter()
        .copied()
        .filter(|&cmd| match cmd {
            CMD_NOISE => s.noise.is_none(),
            CMD_GAME => s.low_latency.is_none(),
            CMD_LDAC => s.ldac.is_none(),
            CMD_MULTIPOINT => s.multipoint.is_none(),
            CMD_EQ_PRESET => s.eq_preset.is_none(),
            CMD_WEAR => s.wear_detection.is_none(),
            CMD_SLEEP => s.sleep_mode.is_none(),
            _ => false,
        })
        .collect()
}

/// One battery as the snapshot logs it: `87%` in use, `87%+` charging (the
/// bit `bud` masked out of the level), `-` with no reading (in the case or
/// out of reach) — the three states the raw byte can actually tell apart
fn battery_text(b: Option<BudBattery>) -> String {
    b.map_or_else(|| "-".to_owned(), |b| format!("{}%{}", b.percent, if b.charging { "+" } else { "" }))
}

fn log_status_snapshot(label: &str, s: &BudsStatus) {
    tracing::info!(
        "iSUPER: {label} (fw={:?}, L={}, R={}, C={}, noise={:?}, game={:?}, ldac={:?}, wear={:?}, sleep={:?}, eq={:?}, multipoint={:?})",
        s.firmware.as_deref(),
        battery_text(s.left),
        battery_text(s.right),
        battery_text(s.case),
        s.noise,
        s.low_latency,
        s.ldac,
        s.wear_detection,
        s.sleep_mode,
        s.eq_preset,
        s.multipoint,
    );
}

fn sync_and_watch(
    link: &GattLink,
    host: &dyn VendorHost,
    state: &mut State,
    events: &BudsReport,
    published: &mut bool,
    stop: &AtomicBool,
    refresh: &AtomicBool,
) {
    tracing::info!("iSUPER: read-only GATT session open on 0x{SERVICE_A001:04X}");
    // A partial frame held from a dead link must not poison this session
    state.parser.reset();
    let mut changed = state.set_source("gatt");

    // Layer 2: Direct GATT reads (0007 firmware, 0008 real-time batteries, 000D touch)
    if let Some(h) = link.version_handle
        && let Ok(v) = host.le_read(link.device, h)
        && let Some(fw) = parse_version(&v)
    {
        tracing::info!("iSUPER: firmware {fw}");
        changed |= state.set_firmware(fw);
    }
    if let Some(h) = link.battery_handle
        && let Ok(v) = host.le_read(link.device, h)
    {
        // The raw bytes, before `bud` folds sentinels and the charging bit
        // away: what a side in the case really reports (0x7F? 0x00? a stale
        // level?) is only visible here
        tracing::info!("iSUPER: raw 0x{CHAR_BATTERY:04X} = {:02X?}", v);
        if let Some(b) = parse_battery(&v) {
            changed |= state.set_batteries(b, "gatt");
        }
    }
    if let Some(h) = link.touch_handle
        && let Ok(v) = host.le_read(link.device, h)
    {
        tracing::debug!("iSUPER: touch config (0x{CHAR_TOUCH:04X}): {:02X?}", v);
    }
    if changed {
        publish_state(events, state, published, false, stop);
        changed = false;
    }

    if !sleep_interruptible(POST_SUBSCRIBE_SETTLE, stop) {
        return;
    }

    // Layer 2: Sequential read-only 0xFE queries
    let mut link_alive = true;
    for &cmd in &INITIAL_QUERIES {
        if stop.load(Ordering::Acquire) {
            break;
        }
        if !link.send_query(host, cmd) {
            link_alive = false;
            break;
        }
        if wait_query(&link.rx, cmd, QUERY_TIMEOUT, stop, state, &mut changed).is_err() {
            link_alive = false;
            break;
        }
        if changed {
            publish_state(events, state, published, false, stop);
            changed = false;
        }
        if !sleep_interruptible(QUERY_GAP, stop) {
            break;
        }
    }
    // Fallback multipoint opcode 0x4D only if 0x24 was unanswered (still read-only 0xFE)
    if link_alive && !stop.load(Ordering::Acquire) && state.status.multipoint.is_none() {
        if link.send_query(host, CMD_MULTIPOINT_ALT) {
            if wait_query(&link.rx, CMD_MULTIPOINT_ALT, QUERY_TIMEOUT, stop, state, &mut changed).is_err() {
                link_alive = false;
            } else if changed {
                publish_state(events, state, published, false, stop);
            }
        } else {
            link_alive = false;
        }
    }
    if link_alive {
        log_status_snapshot("initial sync", &state.status);
    }

    // Layer 3: Event-driven sync on 00001002 + fast follow-up fill + battery poll
    let mut missing_passes: u8 = 0;
    // With `0008` notifications subscribed the poll is only a safety net for
    // a missed one; without them it is the only fresh reading, so it runs
    // at the fallback cadence (a bud put back or taken out shows sooner)
    let battery_poll = if link.battery_rx.is_some() { BATTERY_POLL } else { BATTERY_POLL_FALLBACK };
    let mut next_battery_poll = Instant::now() + battery_poll;
    let mut next_fast_fill =
        (link_alive && !missing_queries(&state.status).is_empty()).then(|| Instant::now() + FAST_FILL_DELAY);
    while link_alive && !stop.load(Ordering::Acquire) {
        match link.rx.recv_timeout(Duration::from_millis(250)) {
            Ok(data) => {
                let (c, _) = state.apply_packet(&data);
                if c {
                    publish_state(events, state, published, false, stop);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                tracing::info!("iSUPER: GATT link closed (falling back to beacon-only)");
                break;
            }
        }
        // `0008` notifications (when subscribed): applied at once, so a bud
        // put back in the case or taken out does not wait for the next poll
        if let Some(battery_rx) = &link.battery_rx {
            while let Ok(v) = battery_rx.try_recv() {
                tracing::debug!("iSUPER: raw 0x{CHAR_BATTERY:04X} (notify) = {:02X?}", v);
                if let Some(b) = parse_battery(&v)
                    && state.set_batteries(b, "gatt")
                {
                    publish_state(events, state, published, false, stop);
                }
            }
        }
        let manual_refresh = refresh.swap(false, Ordering::AcqRel);
        let now = Instant::now();
        let fast_fill_due = next_fast_fill.is_some_and(|t| now >= t);
        let poll_due = now >= next_battery_poll;
        if !(manual_refresh || fast_fill_due || poll_due) {
            continue;
        }
        if manual_refresh {
            tracing::info!("iSUPER: manual refresh requested on live GATT link");
            missing_passes = 0;
            next_fast_fill = None;
            next_battery_poll = now + battery_poll;
        } else {
            if fast_fill_due {
                next_fast_fill = None;
            }
            if poll_due {
                next_battery_poll = now + battery_poll;
            }
        }

        if (manual_refresh || poll_due)
            && let Some(h) = link.battery_handle
        {
            match host.le_read(link.device, h) {
                Ok(v) => {
                    tracing::debug!("iSUPER: raw 0x{CHAR_BATTERY:04X} (poll) = {:02X?}", v);
                    if let Some(b) = parse_battery(&v)
                        && state.set_batteries(b, "gatt")
                    {
                        publish_state(events, state, published, false, stop);
                    }
                }
                Err(_) if !host.le_connected(link.device) => {
                    tracing::info!("iSUPER: GATT disconnected during battery poll");
                    break;
                }
                Err(_) => {}
            }
        }

        if state.status.firmware.is_none()
            && let Some(h) = link.version_handle
            && let Ok(v) = host.le_read(link.device, h)
            && let Some(fw) = parse_version(&v)
            && state.set_firmware(fw)
        {
            publish_state(events, state, published, false, stop);
        }

        let queries = if manual_refresh {
            INITIAL_QUERIES.to_vec()
        } else if missing_passes < MAX_MISSING_PASSES {
            let missing = missing_queries(&state.status);
            if !missing.is_empty() {
                missing_passes += 1;
            }
            missing
        } else {
            Vec::new()
        };

        let mut fill_changed = false;
        let mut fill_updated = false;
        let mut fill_alive = true;
        for &cmd in &queries {
            if stop.load(Ordering::Acquire) {
                break;
            }
            if !link.send_query(host, cmd) {
                fill_alive = false;
                break;
            }
            if wait_query(&link.rx, cmd, QUERY_TIMEOUT, stop, state, &mut fill_changed).is_err() {
                fill_alive = false;
                break;
            }
            if fill_changed {
                fill_updated = true;
                publish_state(events, state, published, false, stop);
                fill_changed = false;
            }
            if !sleep_interruptible(QUERY_GAP, stop) {
                break;
            }
        }
        if !queries.is_empty() && fill_alive && !stop.load(Ordering::Acquire) && state.status.multipoint.is_none() {
            if link.send_query(host, CMD_MULTIPOINT_ALT) {
                if wait_query(&link.rx, CMD_MULTIPOINT_ALT, QUERY_TIMEOUT, stop, state, &mut fill_changed).is_err() {
                    fill_alive = false;
                } else if fill_changed {
                    fill_updated = true;
                    publish_state(events, state, published, false, stop);
                }
            } else {
                fill_alive = false;
            }
        }
        if fill_updated && !manual_refresh {
            log_status_snapshot("follow-up sync updated", &state.status);
        }
        // Still missing answers and passes left: keep the fast cadence. The
        // pass that just ran cleared `next_fast_fill`; without re-arming it
        // here, the next pass would wait out a whole BATTERY_POLL instead
        if fill_alive
            && next_fast_fill.is_none()
            && missing_passes < MAX_MISSING_PASSES
            && !missing_queries(&state.status).is_empty()
        {
            next_fast_fill = Some(Instant::now() + FAST_FILL_DELAY);
        }
        if !fill_alive {
            tracing::info!("iSUPER: GATT link closed while filling missing fields (falling back to beacon-only)");
            break;
        }
    }
}

/// Records a matched advert (publishing its beacon batteries); true when it
/// carried a (matching, per `pick_advert`) manufacturer beacon
fn record_advert(
    next: Discovered,
    device: [u8; 6],
    discovered: &mut Option<Discovered>,
    state: &mut State,
    events: &BudsReport,
    published: &mut bool,
    stop: &AtomicBool,
) -> bool {
    let is_new = discovered.as_ref().is_none_or(|d| d.scan.addr != next.scan.addr || d.via != next.via);
    if is_new {
        log_matched(&next, device);
    }
    let beacon = next.mfr.is_some();
    if let Some(mfr) = &next.mfr {
        tracing::debug!(
            "iSUPER: beacon raw batteries {:02X?} -> {:?}",
            mfr.raw_batteries,
            mfr.batteries.map(battery_text)
        );
        // A beacon carrying no battery reading on any side (every byte a
        // sentinel) says nothing: it must not erase batteries a GATT read
        // already supplied — a side in the case reads `None` beside the
        // readings the other sides do carry, which still applies below
        let carried = mfr.batteries.iter().any(Option::is_some);
        let known = [state.status.left, state.status.right, state.status.case].iter().any(Option::is_some);
        if (carried || !known) && state.set_batteries(mfr.batteries, "beacon") {
            publish_state(events, state, published, false, stop);
        }
    }
    *discovered = Some(next);
    beacon
}

/// The GATT session ended: drop its query-only fields and, only when a
/// matching beacon was actually seen, relabel what remains `"beacon"`;
/// publish the result — or clear the UI when nothing is left to show, so
/// stale GATT modes never ride along under the beacon label
fn republish_after_gatt(
    state: &mut State,
    events: &BudsReport,
    published: &mut bool,
    saw_beacon: bool,
    stop: &AtomicBool,
) {
    let mut changed = state.clear_gatt_fields();
    if saw_beacon {
        changed |= state.set_source("beacon");
    }
    if !changed {
        return;
    }
    if state.has_anything() {
        publish_state(events, state, published, false, stop);
    } else {
        publish_state(events, state, published, true, stop);
    }
}

fn run(host: &dyn VendorHost, device: [u8; 6], events: &BudsReport, stop: &AtomicBool, refresh: &AtomicBool) {
    if !sleep_interruptible(OPEN_DELAY, stop) {
        return;
    }

    let mut state = State::new();
    let mut published = false;
    let mut saw_beacon = false;
    let mut discovered: Option<Discovered> = None;
    let mut pending_link: Option<GattLink> = None;
    let mut probed_direct = false;

    // Layer 1: Fast initial BLE scan; if silent, immediately probe derived LE MAC before remaining scans
    if let Some(hit) = find_advert(host, device, SCAN_WINDOW, true, stop) {
        saw_beacon |= record_advert(hit, device, &mut discovered, &mut state, events, &mut published, stop);
    } else if !stop.load(Ordering::Acquire) {
        tracing::info!("iSUPER: no BLE advert on initial scan; probing derived LE address");
        pending_link = GattLink::open_candidates(host, device, None, false, stop);
        probed_direct = true;
        if pending_link.is_none() {
            for _ in 1..SCAN_ATTEMPTS {
                if !sleep_interruptible_refresh(SCAN_RETRY_GAP, stop, refresh) {
                    break;
                }
                if refresh.swap(false, Ordering::AcqRel) {
                    tracing::info!("iSUPER: manual GATT retry requested");
                    probed_direct = false;
                }
                if let Some(hit) = find_advert(host, device, SCAN_WINDOW, true, stop) {
                    saw_beacon |= record_advert(hit, device, &mut discovered, &mut state, events, &mut published, stop);
                    break;
                }
            }
        }
    }

    // Layer 2 & 3: Multi-target read-only GATT sync + re-scanning retry + periodic open-lid watch
    let mut fail_opens = 0u32;
    let mut logged_watch = false;
    while !stop.load(Ordering::Acquire) {
        if refresh.swap(false, Ordering::AcqRel) {
            fail_opens = 0;
            probed_direct = false;
        }
        let link = pending_link.take().or_else(|| {
            if discovered.is_none() && probed_direct {
                None
            } else {
                GattLink::open_candidates(host, device, discovered.as_ref(), state.has_anything(), stop)
            }
        });
        if let Some(link) = link {
            fail_opens = 0;
            probed_direct = false;
            logged_watch = false;
            sync_and_watch(&link, host, &mut state, events, &mut published, stop, refresh);
            link.close(host);
            if stop.load(Ordering::Acquire) {
                break;
            }
            republish_after_gatt(&mut state, events, &mut published, saw_beacon, stop);
            if !sleep_interruptible_refresh(RETRY_GAP, stop, refresh) {
                break;
            }
            if refresh.swap(false, Ordering::AcqRel) {
                tracing::info!("iSUPER: manual GATT retry requested");
            }
            if let Some(next) = find_advert(host, device, SCAN_WINDOW, true, stop) {
                saw_beacon |= record_advert(next, device, &mut discovered, &mut state, events, &mut published, stop);
            }
            continue;
        }

        if discovered.is_some() {
            fail_opens += 1;
        }
        republish_after_gatt(&mut state, events, &mut published, saw_beacon, stop);

        // While retries remain after seeing an advert, re-scan before re-attempting GATT
        if discovered.is_some() && fail_opens < MAX_OPENS {
            if !sleep_interruptible_refresh(RETRY_GAP, stop, refresh) {
                break;
            }
            if refresh.swap(false, Ordering::AcqRel) {
                tracing::info!("iSUPER: manual GATT retry requested");
                fail_opens = 0;
            }
            if let Some(next) = find_advert(host, device, SCAN_WINDOW, true, stop) {
                saw_beacon |= record_advert(next, device, &mut discovered, &mut state, events, &mut published, stop);
            }
            continue;
        }

        if !logged_watch {
            tracing::info!("iSUPER: entering periodic {}s BLE watch for beacon/case open", BG_SCAN_INTERVAL.as_secs());
            logged_watch = true;
        }

        // Watch loop: catch beacons if case lid opens later, wake
        // immediately on user retry, or make one bounded GATT probe every 3rd
        // watch tick (~2 min) even when no beacon was ever seen — a direct
        // probe can catch a wake-up whose advert the scans slept through.
        let mut resume_gatt = false;
        let mut watch_ticks = 0u32;
        while !stop.load(Ordering::Acquire) {
            if !sleep_interruptible_refresh(BG_SCAN_INTERVAL, stop, refresh) {
                break;
            }
            if refresh.swap(false, Ordering::AcqRel) {
                tracing::info!("iSUPER: manual GATT retry requested");
                fail_opens = 0;
                probed_direct = false;
                if let Some(next) = find_advert(host, device, BG_SCAN_WINDOW, true, stop) {
                    saw_beacon |=
                        record_advert(next, device, &mut discovered, &mut state, events, &mut published, stop);
                }
                resume_gatt = true;
                break;
            }
            watch_ticks = watch_ticks.wrapping_add(1);
            if let Some(next) = find_advert(host, device, BG_SCAN_WINDOW, false, stop) {
                saw_beacon |= record_advert(next, device, &mut discovered, &mut state, events, &mut published, stop);
                resume_gatt = true;
                break;
            }
            if watch_ticks.is_multiple_of(3) {
                probed_direct = false;
                resume_gatt = true;
                break;
            }
        }
        if !resume_gatt {
            break;
        }
    }

    publish_state(events, &state, &mut published, true, stop);
    tracing::info!("iSUPER: read-only monitor ended");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn query_frames_are_strictly_read_only_fe_requests() {
        assert_eq!(query_frame(CMD_GAME).as_slice(), hex("FF03FE0109").as_slice());
        assert_eq!(query_frame(CMD_NOISE).as_slice(), hex("FF03FE0117").as_slice());
        assert_eq!(query_frame(CMD_LDAC).as_slice(), hex("FF03FE0123").as_slice());
        assert_eq!(query_frame(CMD_WEAR).as_slice(), hex("FF03FE0106").as_slice());
        assert_eq!(query_frame(CMD_SLEEP).as_slice(), hex("FF03FE0110").as_slice());
        assert_eq!(query_frame(CMD_EQ_PRESET).as_slice(), hex("FF03FE011E").as_slice());
        assert_eq!(query_frame(CMD_MULTIPOINT).as_slice(), hex("FF03FE0124").as_slice());
        assert_eq!(query_frame(CMD_MULTIPOINT_ALT).as_slice(), hex("FF03FE014D").as_slice());
    }

    #[test]
    fn blocks_are_cut_from_the_stream() {
        let mut p = BlockParser::default();
        assert_eq!(p.feed(&hex("FF051703020000")), vec![(0x17, vec![2, 0, 0])]);
        assert_eq!(p.feed(&hex("FF06090101230101")), vec![(0x09, vec![1]), (0x23, vec![1])]);
        // Junk before the frame is skipped
        assert_eq!(p.feed(&hex("0102FF03090102")), vec![(0x09, vec![2])]);
        // Two frames in one notification both come out
        assert_eq!(p.feed(&hex("FF051703020000FF03090101")), vec![(0x17, vec![2, 0, 0]), (0x09, vec![1])]);
    }

    #[test]
    fn blocks_survive_fragmentation_and_stray_ff_bytes() {
        // One frame split across notifications: held, then released whole
        let mut p = BlockParser::default();
        assert!(p.feed(&hex("FF0517")).is_empty());
        assert_eq!(p.feed(&hex("03020000")), vec![(0x17, vec![2, 0, 0])]);
        // A stray 0xFF whose length swallows the real frame behind it: the
        // claimed body does not parse, so the parser resyncs onto the real one
        assert_eq!(p.feed(&hex("FF09AABBFF051703020000")), vec![(0x17, vec![2, 0, 0])]);
        // A stray 0xFF announcing far more than arrives: the whole frame
        // already buffered behind it wins instead of waiting forever
        assert_eq!(p.feed(&hex("FF20FF051703020000")), vec![(0x17, vec![2, 0, 0])]);
        // A reset (new GATT session) drops the held partial frame
        assert!(p.feed(&hex("FF0517")).is_empty());
        p.reset();
        assert_eq!(p.feed(&hex("FF03090101")), vec![(0x09, vec![1])]);
    }

    #[test]
    fn the_recorded_advert_names_the_control_mac_and_company_ids() {
        // Company 0x522C, payload as recorded from SOUND PRO Ultra; the control
        // MAC unscrambles to its classic address, box battery reads 62%
        let payload = hex("5d41ecd16a121c3e1762cc33c49695f9096f33c49696340a");
        for company in COMPANY_IDS {
            let [lo, hi] = company.to_le_bytes();
            let mut adv = vec![1 + 2 + payload.len() as u8, 0xFF, lo, hi];
            adv.extend(&payload);
            let m = parse_mfr(&adv).unwrap();
            assert_eq!(m.company, company);
            assert_eq!(m.vendor_id, 0x5D41);
            assert_eq!(m.control, [0xC4, 0x33, 0x96, 0x09, 0xF9, 0x95]);
            assert_eq!(m.batteries, [bud(0x12), bud(0x1C), bud(0x3E)]);
            assert_eq!(m.raw_batteries, [0x12, 0x1C, 0x3E]);
        }
    }

    #[test]
    fn batteries_versions_booleans_and_anc_modes_parse() {
        assert_eq!(
            parse_battery(&[0x20, 0x2A, 0x3A]),
            Some([
                Some(BudBattery { percent: 32, charging: false }),
                Some(BudBattery { percent: 42, charging: false }),
                Some(BudBattery { percent: 58, charging: false }),
            ])
        );
        assert_eq!(parse_battery(&[0xE1, 0x2A, 0x3A]).unwrap()[0], Some(BudBattery { percent: 97, charging: true }));
        // Above 100 (0x7F) and 0xFF are "not there / unknown", never 100% charging
        assert_eq!(bud(0xFF), None);
        assert_eq!(bud(0x7F), None);
        assert_eq!(bud(101), None);
        assert_eq!(bud(0x65), None);
        assert_eq!(bud(0xE5), None);
        assert_eq!(bud(0xE4), Some(BudBattery { percent: 100, charging: true }));
        // The in-case sentinel, captured on hardware 2026-12-17: the right
        // bud alone in its closed case reads a plain 0x00 (raw 0008 was
        // [51, 00, 34] with the worn left bud at 81%) - no reading, never a
        // flat 0% (which fired a false battery-critical alert)
        assert_eq!(bud(0x00), None);
        assert_eq!(
            parse_battery(&[0x51, 0x00, 0x34]).unwrap(),
            [
                Some(BudBattery { percent: 81, charging: false }),
                None,
                Some(BudBattery { percent: 52, charging: false })
            ]
        );
        // Valid boundaries stay readings, and 0% on charge (bit 7) is one
        assert_eq!(bud(0x80), Some(BudBattery { percent: 0, charging: true }));
        assert_eq!(bud(0x01), Some(BudBattery { percent: 1, charging: false }));
        assert_eq!(bud(0x64), Some(BudBattery { percent: 100, charging: false }));
        assert_eq!(
            parse_battery(&[0x50, 0xFF, 0x7F]).unwrap(),
            [Some(BudBattery { percent: 80, charging: false }), None, None]
        );
        assert_eq!(parse_version(&[3, 0, 9, 3, 0, 9]).as_deref(), Some("3.0.9 / 3.0.9"));
        assert_eq!(parse_version(&[1, 2, 3]).as_deref(), Some("1.2.3"));

        // QCY boolean polarity: 0x01 = on, 0x02 or 0x00 = off
        assert_eq!(parse_bool(&[0x01]), Some(true));
        assert_eq!(parse_bool(&[0x02]), Some(false));
        assert_eq!(parse_bool(&[0x00]), Some(false));
        assert_eq!(parse_bool(&[0x05]), None);

        // ANC 0x17 [mode, subScene, noiseValue]
        assert_eq!(parse_noise(&[0x02, 0x00, 0x00]), Some((NoiseMode::Off, [2, 0, 0])));
        assert_eq!(parse_noise(&[0x01, 0x01, 0x02]), Some((NoiseMode::NoiseCancellation, [1, 1, 2])));
        assert_eq!(parse_noise(&[0x01, 0x04, 0x00]), Some((NoiseMode::NoiseCancellation, [1, 4, 0])));
        assert_eq!(parse_noise(&[0x01, 0x05, 0x00]), Some((NoiseMode::Adaptive, [1, 5, 0])));
        assert_eq!(parse_noise(&[0x03, 0x00, 0x04]), Some((NoiseMode::Transparency, [3, 0, 4])));
        assert_eq!(parse_noise(&[0x09, 0x00, 0x00]), None);
    }

    #[test]
    fn state_clears_a_disconnected_earbud_back_to_none() {
        let mut st = State::new();
        assert!(st.set_batteries([bud(80), bud(85), bud(90)], "gatt"));
        // The right bud went back in its case and stopped reporting: the
        // next reading carries its sentinel, and the side clears to `None`
        // instead of keeping its last level on show
        assert!(st.set_batteries([bud(80), None, bud(90)], "gatt"));
        assert_eq!(st.status.left, bud(80));
        assert_eq!(st.status.right, None);
        assert_eq!(st.status.case, bud(90));
        // The same reading again changes nothing
        assert!(!st.set_batteries([bud(80), None, bud(90)], "gatt"));
    }

    #[test]
    fn battery_text_shows_the_charging_bit_and_the_missing_side() {
        assert_eq!(battery_text(None), "-");
        assert_eq!(battery_text(bud(0x57)), "87%");
        assert_eq!(battery_text(bud(0xD7)), "87%+");
        assert_eq!(battery_text(bud(0x00)), "-");
        assert_eq!(battery_text(bud(0x80)), "0%+");
    }

    #[test]
    fn a_beacon_with_no_readings_keeps_the_last_known_batteries() {
        let (tx_raw, _rx) = std::sync::mpsc::channel();
        let tx: BudsReport = Box::new(move |b| {
            let _ = tx_raw.send(b);
        });
        let stop = AtomicBool::new(false);
        let mut published = false;
        let mut discovered: Option<Discovered> = None;
        let mut st = State::new();
        st.set_batteries([bud(80), bud(85), bud(90)], "gatt");

        let mfr = |batteries, raw_batteries| {
            Some(Mfr { company: 0x522C, vendor_id: 0x5D41, batteries, raw_batteries, control: [0; 6], other: [0; 6] })
        };
        let disc = |batteries, raw_batteries| Discovered {
            scan: LeScanResult::default(),
            mfr: mfr(batteries, raw_batteries),
            via: "beacon_passive",
        };

        // Every byte a sentinel: the beacon carries no reading and must not
        // erase what the GATT read supplied (nor relabel it "beacon")
        assert!(record_advert(
            disc([None, None, None], [0x7F, 0xFF, 0x7F]),
            [0; 6],
            &mut discovered,
            &mut st,
            &tx,
            &mut published,
            &stop
        ));
        assert_eq!(st.status.left, bud(80));
        assert_eq!(st.status.right, bud(85));
        assert_eq!(st.status.case, bud(90));
        assert_eq!(st.status.source.as_deref(), Some("gatt"));

        // A beacon that does carry readings applies, its sentinel side
        // clearing to `None` beside them
        assert!(record_advert(
            disc([bud(81), None, bud(90)], [81, 0x7F, 90]),
            [0; 6],
            &mut discovered,
            &mut st,
            &tx,
            &mut published,
            &stop
        ));
        assert_eq!(st.status.left, bud(81));
        assert_eq!(st.status.right, None);
        assert_eq!(st.status.case, bud(90));
        assert_eq!(st.status.source.as_deref(), Some("beacon"));
    }

    #[test]
    fn state_updates_read_only_without_exposing_writable_noise_modes() {
        let mut st = State::new();
        assert!(st.status.read_only);
        assert!(st.status.noise_modes.is_empty());

        let (changed, cmds) = st.apply_packet(&hex("FF051703010500"));
        assert!(changed);
        assert_eq!(cmds, vec![CMD_NOISE]);
        assert_eq!(st.status.noise, Some(NoiseMode::Adaptive));
        assert_eq!(st.status.noise_raw, Some([1, 5, 0]));
        assert!(st.status.noise_modes.is_empty(), "read-only buds must never advertise writable noise_modes");

        let (changed, _) = st.apply_packet(&hex("FF06090102230101"));
        assert!(changed);
        assert_eq!(st.status.low_latency, Some(false));
        assert_eq!(st.status.ldac, Some(true));

        assert!(st.apply_block(CMD_WEAR, &[0x01]));
        assert!(st.apply_block(CMD_SLEEP, &[0x02]));
        assert!(st.apply_block(CMD_EQ_PRESET, &[0x03]));
        assert!(st.apply_block(CMD_MULTIPOINT, &[0x01]));
        assert_eq!(st.status.wear_detection, Some(true));
        assert_eq!(st.status.sleep_mode, Some(false));
        assert_eq!(st.status.eq_preset, Some(3));
        assert_eq!(st.status.multipoint, Some(true));
    }

    #[test]
    fn missing_queries_are_only_the_unanswered_fields_in_sync_order() {
        // Nothing known yet: every query, in INITIAL_QUERIES priority order
        let fresh = BudsStatus { read_only: true, ..Default::default() };
        assert_eq!(missing_queries(&fresh), INITIAL_QUERIES);
        // Answered fields drop out; the gaps (EQ, wear here) stay for the re-ask
        let mut st = State::new();
        st.apply_packet(&hex("FF06090102230101")); // game off, LDAC on
        st.apply_packet(&hex("FF051703010500")); // adaptive ANC
        st.apply_block(CMD_SLEEP, &[0x02]);
        st.apply_block(CMD_MULTIPOINT, &[0x01]);
        assert_eq!(missing_queries(&st.status), vec![CMD_EQ_PRESET, CMD_WEAR]);
        // Everything reported: nothing left to ask
        st.apply_block(CMD_WEAR, &[0x01]);
        st.apply_block(CMD_EQ_PRESET, &[0x02]);
        assert!(missing_queries(&st.status).is_empty());
    }

    #[test]
    fn wait_query_returns_err_immediately_when_channel_disconnects() {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        drop(tx);
        let stop = AtomicBool::new(false);
        let mut st = State::new();
        let mut changed = false;
        let start = Instant::now();
        assert_eq!(wait_query(&rx, CMD_GAME, Duration::from_secs(5), &stop, &mut st, &mut changed), Err(()));
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn derived_le_addr_increments_last_octet_with_wrap() {
        assert_eq!(derived_le_addr([0xC4, 0x33, 0x96, 0x09, 0xF9, 0x95]), [0xC4, 0x33, 0x96, 0x09, 0xF9, 0x96]);
        assert_eq!(derived_le_addr([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]), [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x00]);
    }

    #[test]
    fn base_uuid16_matches_16bit_and_bluetooth_base_128bit() {
        assert_eq!(base_uuid16(0xA001, &[0; 16]), Some(0xA001));
        let full_a001 =
            [0x00, 0x00, 0xA0, 0x01, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB];
        assert_eq!(base_uuid16(0, &full_a001), Some(0xA001));
        let full_1002 =
            [0x00, 0x00, 0x10, 0x02, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB];
        assert_eq!(base_uuid16(0, &full_1002), Some(0x1002));
        let custom = [0x12, 0x34, 0xA0, 0x01, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB];
        assert_eq!(base_uuid16(0, &custom), None);
    }

    #[test]
    fn lists_wuqi_service_matches_case_insensitively() {
        let rec = |class: &str| link_api::SdpRecord { classes: vec![class.into()], ..Default::default() };
        assert!(lists_wuqi_service(&[rec("00007033-0000-1000-8000-00805F9B34FB")]));
        assert!(lists_wuqi_service(&[rec(WUQI_SDP_SERVICE)]));
        assert!(!lists_wuqi_service(&[rec("0000110b-0000-1000-8000-00805f9b34fb")]));
    }

    #[test]
    fn protection_follows_mode_service_and_device_id() {
        let rec = |class: &str| link_api::SdpRecord { classes: vec![class.into()], ..Default::default() };
        let wuqi = [rec(WUQI_SDP_SERVICE)];
        let no_id = [rec("0000110b-0000-1000-8000-00805f9b34fb")];
        let own = [link_api::SdpRecord {
            device_id: Some(link_api::DeviceId { source: 1, vendor: 0x076E, product: 1 }),
            ..Default::default()
        }];
        // Always protects; Never does not
        assert!(protects(super::super::Mode::Always, None));
        assert!(protects(super::super::Mode::Always, Some(&no_id)));
        assert!(!protects(super::super::Mode::Never, Some(&wuqi)));
        // Auto: Wuqi's service, no Device ID, or records not read yet
        assert!(protects(super::super::Mode::Auto, Some(&wuqi)));
        assert!(protects(super::super::Mode::Auto, Some(&no_id)));
        assert!(protects(super::super::Mode::Auto, None));
        // Auto: another maker's Device ID without the service lets its protocol run
        assert!(!protects(super::super::Mode::Auto, Some(&own)));
    }

    #[test]
    fn pick_advert_prioritizes_connectable_beacon_then_derived_mac_then_passive() {
        let classic = [0xC4, 0x33, 0x96, 0x09, 0xF9, 0x95];
        let derived = derived_le_addr(classic);
        let payload = hex("5d41ecd16a121c3e1762cc33c49695f9096f33c49696340a");
        let mut adv = vec![1 + 2 + payload.len() as u8, 0xFF, 0x2C, 0x52];
        adv.extend(&payload);

        let passive_beacon = LeScanResult {
            addr: link_api::LeAddr { addr: [1, 2, 3, 4, 5, 6], addr_type: 0 },
            connectable: false,
            adv: adv.clone(),
            ..LeScanResult::default()
        };
        let derived_only = LeScanResult {
            addr: link_api::LeAddr { addr: derived, addr_type: 0 },
            connectable: true,
            ..LeScanResult::default()
        };
        let conn_beacon = LeScanResult {
            addr: link_api::LeAddr { addr: derived, addr_type: 0 },
            connectable: true,
            adv,
            ..LeScanResult::default()
        };

        assert_eq!(pick_advert(std::slice::from_ref(&passive_beacon), classic).unwrap().via, "beacon_passive");
        assert_eq!(pick_advert(&[passive_beacon.clone(), derived_only.clone()], classic).unwrap().via, "derived_mac");
        let top = pick_advert(&[passive_beacon.clone(), derived_only, conn_beacon], classic).unwrap();
        assert_eq!(top.via, "beacon");
        assert!(top.mfr.is_some());

        let rpa_identity = LeScanResult {
            addr: link_api::LeAddr { addr: [0x51, 0x22, 0x33, 0x44, 0x55, 0x66], addr_type: 1 },
            identity: Some(link_api::LeAddr { addr: derived, addr_type: 0 }),
            connectable: true,
            ..LeScanResult::default()
        };
        let uuid_only = LeScanResult {
            addr: link_api::LeAddr { addr: [0x61, 0x22, 0x33, 0x44, 0x55, 0x66], addr_type: 1 },
            uuids16: vec![SERVICE_A001],
            connectable: true,
            ..LeScanResult::default()
        };
        let uuid128_only = LeScanResult {
            addr: link_api::LeAddr { addr: [0x71, 0x22, 0x33, 0x44, 0x55, 0x66], addr_type: 1 },
            adv: hex("1107FB349B5F800000800010000001A00000"),
            connectable: true,
            ..LeScanResult::default()
        };
        assert_eq!(pick_advert(std::slice::from_ref(&uuid_only), classic).unwrap().via, "wuqi_uuid");
        assert_eq!(pick_advert(std::slice::from_ref(&uuid128_only), classic).unwrap().via, "wuqi_uuid");
        assert_eq!(pick_advert(&[passive_beacon, uuid_only, rpa_identity], classic).unwrap().via, "identity");
    }

    #[test]
    fn gatt_candidates_include_derived_public_random_and_dedup() {
        let classic = [0xC4, 0x33, 0x96, 0x09, 0xF9, 0x95];
        let derived = derived_le_addr(classic);

        // Without an advert: bounded direct probe on derived Public then Random
        let probe = gatt_candidates(classic, None);
        assert!(probe.iter().all(|&(_, link, total)| link < total));
        let probe_addrs: Vec<LeAddr> = probe.into_iter().map(|(a, ..)| a).collect();
        assert_eq!(
            probe_addrs,
            vec![
                LeAddr { addr: derived, addr_type: LeAddr::PUBLIC },
                LeAddr { addr: derived, addr_type: LeAddr::RANDOM },
            ]
        );

        // With a connectable Random beacon (e.g. RPA) + 0x522C mfr:
        let rpa = LeAddr { addr: [0x51, 0x22, 0x33, 0x44, 0x55, 0x66], addr_type: LeAddr::RANDOM };
        let mfr = Mfr {
            company: 0x522C,
            vendor_id: 0x5D41,
            batteries: [bud(50), bud(50), bud(80)],
            raw_batteries: [50, 50, 80],
            control: classic,
            other: [0xC4, 0x33, 0x96, 0x0A, 0x34, 0x96],
        };
        let disc = Discovered {
            scan: LeScanResult { addr: rpa, connectable: true, ..LeScanResult::default() },
            mfr: Some(mfr.clone()),
            via: "beacon",
        };
        let candidates = gatt_candidates(classic, Some(&disc));
        assert!(candidates.iter().all(|&(_, link, total)| link < total));
        let addrs: Vec<LeAddr> = candidates.into_iter().map(|(a, ..)| a).collect();
        assert_eq!(
            addrs,
            vec![
                rpa,
                LeAddr { addr: derived, addr_type: LeAddr::PUBLIC },
                LeAddr { addr: derived, addr_type: LeAddr::RANDOM },
                LeAddr { addr: classic, addr_type: LeAddr::PUBLIC },
                LeAddr { addr: [0xC4, 0x33, 0x96, 0x0A, 0x34, 0x97], addr_type: LeAddr::PUBLIC },
            ]
        );

        // Passive beacon skips non-connectable scan.addr while keeping derived fallbacks
        let passive = Discovered {
            scan: LeScanResult { addr: rpa, connectable: false, ..LeScanResult::default() },
            mfr: Some(mfr),
            via: "beacon_passive",
        };
        let passive_addrs: Vec<LeAddr> =
            gatt_candidates(classic, Some(&passive)).into_iter().map(|(a, ..)| a).collect();
        assert!(!passive_addrs.contains(&rpa));
        assert_eq!(passive_addrs[0], LeAddr { addr: derived, addr_type: LeAddr::PUBLIC });
    }

    #[test]
    fn bonded_pass_covers_only_the_top_candidates() {
        let classic = [0xC4, 0x33, 0x96, 0x09, 0xF9, 0x95];
        // No advert: both probe candidates (derived Public, then Random)
        let probe = gatt_candidates(classic, None);
        let bonded: Vec<LeAddr> = bonded_candidates(&probe).iter().map(|(a, ..)| *a).collect();
        assert_eq!(bonded, probe.iter().map(|(a, ..)| *a).collect::<Vec<_>>());

        // With an advert the bonded pass stays bounded to the first two
        let rpa = LeAddr { addr: [0x51, 0x22, 0x33, 0x44, 0x55, 0x66], addr_type: LeAddr::RANDOM };
        let disc = Discovered {
            scan: LeScanResult { addr: rpa, connectable: true, ..LeScanResult::default() },
            mfr: None,
            via: "derived_mac",
        };
        let candidates = gatt_candidates(classic, Some(&disc));
        assert!(candidates.len() > 2);
        let bonded: Vec<LeAddr> = bonded_candidates(&candidates).iter().map(|(a, ..)| *a).collect();
        assert_eq!(bonded, candidates[..2].iter().map(|(a, ..)| *a).collect::<Vec<_>>());

        // Degenerate lists stay degenerate instead of slicing out of range
        assert!(bonded_candidates(&[]).is_empty());
        assert_eq!(bonded_candidates(&probe[..1]).len(), 1);
    }

    #[test]
    fn pick_advert_never_claims_another_pairs_beacon() {
        // The recorded payload names classic C4:33:96:09:F9:95 (see the
        // parse test): picking for a different classic must not take this
        // advert through the UUID path, nor attach its beacon to the hit
        let payload = hex("5d41ecd16a121c3e1762cc33c49695f9096f33c49696340a");
        let mut adv = vec![1 + 2 + payload.len() as u8, 0xFF, 0x2C, 0x52];
        adv.extend(&payload);
        let other_pair = LeScanResult {
            addr: link_api::LeAddr { addr: [0x61, 0x22, 0x33, 0x44, 0x55, 0x66], addr_type: 1 },
            uuids16: vec![SERVICE_A001],
            connectable: true,
            adv,
            ..LeScanResult::default()
        };
        let mine = [0xC4, 0x33, 0x96, 0x09, 0xF9, 0x95];
        let stranger = [0x10, 0x20, 0x30, 0x40, 0x50, 0x60];
        // Via UUID alone it looks like ours, but its beacon names another MAC
        assert!(pick_advert(std::slice::from_ref(&other_pair), stranger).is_none());
        // For the pair the beacon actually names it is the top-ranked hit
        let hit = pick_advert(std::slice::from_ref(&other_pair), mine).unwrap();
        assert_eq!(hit.via, "beacon");
        assert!(hit.mfr.is_some());
        // A derived-MAC hit carrying the stranger's beacon keeps none of it
        let at_derived = LeScanResult {
            addr: link_api::LeAddr { addr: derived_le_addr(stranger), addr_type: 0 },
            connectable: true,
            adv: other_pair.adv.clone(),
            ..LeScanResult::default()
        };
        let hit = pick_advert(std::slice::from_ref(&at_derived), stranger).unwrap();
        assert_eq!(hit.via, "derived_mac");
        assert!(hit.mfr.is_none(), "another pair's beacon must not ride along");
    }

    #[test]
    fn has_anything_covers_every_reported_field_and_gatt_fields_clear() {
        let mut st = State::new();
        assert!(!st.has_anything());
        // A field only the query answers supply is enough to publish
        assert!(st.apply_block(CMD_SLEEP, &[0x01]));
        assert!(st.has_anything());
        assert!(st.apply_block(CMD_NOISE, &[0x01, 0x05, 0x00]));
        assert!(st.apply_block(CMD_EQ_PRESET, &[0x02]));
        assert!(st.apply_block(CMD_MULTIPOINT, &[0x01]));
        st.set_batteries([bud(80), bud(85), bud(90)], "gatt");
        st.set_firmware("1.2.3".into());
        // GATT drops: query fields go, batteries and firmware stay last-known
        assert!(st.clear_gatt_fields());
        assert!(!st.clear_gatt_fields(), "second clear finds nothing");
        assert_eq!(st.status.noise, None);
        assert_eq!(st.status.noise_raw, None);
        assert_eq!(st.status.sleep_mode, None);
        assert_eq!(st.status.eq_preset, None);
        assert_eq!(st.status.multipoint, None);
        assert_eq!(st.status.left, bud(80));
        assert_eq!(st.status.firmware.as_deref(), Some("1.2.3"));
        assert!(st.has_anything());
    }

    #[test]
    fn republish_after_gatt_only_relabels_beacon_when_one_was_seen() {
        let (tx_raw, rx) = std::sync::mpsc::channel();
        let tx: BudsReport = Box::new(move |b| {
            let _ = tx_raw.send(b);
        });
        let stop = AtomicBool::new(false);
        // GATT-only knowledge, no beacon ever: clearing leaves nothing, the
        // UI is told to drop the stale status instead of keeping it relabeled
        let mut st = State::new();
        let mut published = false;
        st.apply_block(CMD_NOISE, &[0x01, 0x01, 0x00]);
        publish_state(&tx, &st, &mut published, false, &stop);
        assert!(published);
        assert!(matches!(rx.try_recv(), Ok(Some(_))));
        republish_after_gatt(&mut st, &tx, &mut published, false, &stop);
        assert_eq!(st.status.noise, None);
        assert_eq!(st.status.source, None);
        assert!(!published);
        assert!(matches!(rx.try_recv(), Ok(None)));
        // With a beacon seen: batteries stay, relabeled "beacon", GATT modes go
        let mut st = State::new();
        let mut published = false;
        st.set_batteries([bud(80), bud(85), bud(90)], "gatt");
        st.apply_block(CMD_WEAR, &[0x01]);
        republish_after_gatt(&mut st, &tx, &mut published, true, &stop);
        assert_eq!(st.status.source.as_deref(), Some("beacon"));
        assert_eq!(st.status.wear_detection, None);
        assert_eq!(st.status.left, bud(80));
        assert!(published);
        match rx.try_recv() {
            Ok(Some(s)) => {
                assert_eq!(s.source.as_deref(), Some("beacon"));
                assert_eq!(s.wear_detection, None);
            }
            other => panic!("expected beacon status, got {other:?}"),
        }
    }

    #[test]
    fn publish_state_suppresses_stale_events_after_stop() {
        let (tx_raw, rx) = std::sync::mpsc::channel();
        let tx: BudsReport = Box::new(move |b| {
            let _ = tx_raw.send(b);
        });
        let mut st = State::new();
        st.set_batteries([bud(80), bud(85), bud(90)], "beacon");
        let stop = AtomicBool::new(false);
        let mut published = false;

        publish_state(&tx, &st, &mut published, false, &stop);
        assert!(published);
        assert!(matches!(rx.try_recv(), Ok(Some(_))));

        // Once stopped (stop_isuper already cleared Buds(None)), neither updates
        // nor force_clear from the exiting thread may emit a stale event.
        stop.store(true, Ordering::Release);
        st.set_batteries([bud(70), bud(75), bud(90)], "beacon");
        publish_state(&tx, &st, &mut published, false, &stop);
        publish_state(&tx, &st, &mut published, true, &stop);
        assert!(rx.try_recv().is_err());
        assert!(published);

        // When exiting normally (!stop), force_clear sends Buds(None) once.
        stop.store(false, Ordering::Release);
        publish_state(&tx, &st, &mut published, true, &stop);
        assert!(!published);
        assert!(matches!(rx.try_recv(), Ok(None)));
    }

    #[test]
    fn low_power_link_satisfies_bluetooth_supervision_timeout_spec() {
        let timeout_ms = u32::from(LOW_POWER_LINK.2) * 10;
        let interval_ms = u32::from(LOW_POWER_LINK.0) * 5 / 4;
        let min_timeout_ms = (1 + u32::from(LOW_POWER_LINK.1)) * interval_ms * 2;
        assert!(
            timeout_ms > min_timeout_ms,
            "supervision timeout ({timeout_ms} ms) must exceed 2 * (1 + latency) * interval ({min_timeout_ms} ms)"
        );
    }

    #[test]
    fn refresh_signal_wakes_sleep_early() {
        let stop = AtomicBool::new(false);
        let refresh = AtomicBool::new(true);
        let started = Instant::now();
        assert!(sleep_interruptible_refresh(Duration::from_secs(10), &stop, &refresh));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
