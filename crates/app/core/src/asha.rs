//! ASHA hearing aids (proof of concept, command line only): connecting,
//! starting and stopping a stream, and the audio into it.
//!
//! A hearing aid is an LE device with the ASHA service. [`connect`] secures
//! the link and reads what the hearing aid says about itself;
//! [`AshaStream::start`] opens the audio channel of each hearing aid and
//! tells it to play. The audio then comes from one of
//! - [`AshaAudioPath`]: a capture of its own at 16 kHz (hearing aids only);
//! - [`set_tap`]: the capture of the running A2DP stream, heard a second
//!   time (bimodal: a hearing aid on one ear, another Bluetooth device on
//!   the other). The A2DP stream is untouched; the hearing aid's audio can
//!   be delayed so both arrive together.

use std::sync::atomic::AtomicU8;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use audio_capture::supervise::AppSource;
use audio_capture::{Format, Running, SampleFormat, Sink};
use bt_api::{
    AshaLink, GattClient, HearingAidAdvert, HearingAidHost, Host, LeAddr, LeDeviceId, LeLinkParams, LeScanResult,
};
use bt_store::asha_pairs;
use media_queue::LinkStats;
use pipeline::CaptureInput;
pub use pipeline::asha::MAX_DELAY_MS;
use pipeline::asha::{ASHA_RATE, AshaChannel, AshaPart, AshaPipeline, AshaPipelineConfig};

use crate::capture_path::{CapturePath, Overrides, encode};
use crate::messages::Msg;
use crate::stream::{SessionApps, SourceRequest};

const FIND_TIMEOUT: Duration = Duration::from_secs(8);
/// The other one of a known pair is tried where it is known to be for this
/// long, before it is searched for
const PARTNER_TIMEOUT: Duration = Duration::from_secs(2);
/// The saved one of a pair is looked for this long before the other one is
/// taken in its place
const FIND_SAVED: Duration = Duration::from_secs(4);
/// Hearing aids remembered by address ([`remember_seen`])
const REMEMBERED: usize = 64;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A hearing aid seen just now answers this soon. One that does not may
/// advertise with a new private address already: it is looked for again,
/// for [`CONNECT_TIMEOUT`] in all.
const LINK_TIMEOUT: Duration = Duration::from_secs(4);
/// A hearing aid whose link fails to be established is looked for and
/// connected again this long, with this pause in between
const SETUP_RETRY_FOR: Duration = Duration::from_secs(60);
const SETUP_RETRY_PAUSE: Duration = Duration::from_millis(500);
/// HCI: the device did not answer in the link's first connection events
const CONNECTION_FAILED_TO_BE_ESTABLISHED: u8 = 0x3E;
/// The link a hearing aid starts with: the parameters it streams with (20
/// ms, latency 10, supervision timeout 1 s), as Android asks for once
/// connected and as BlueZ connects hearing aids
const HEARING_AID_LINK: LeLinkParams = LeLinkParams {
    interval: bt_api::asha::INTERVAL_20_MS,
    latency: bt_api::asha::LATENCY,
    supervision_timeout: bt_api::asha::SUPERVISION_TIMEOUT,
};
const CHANNEL_TIMEOUT: Duration = Duration::from_secs(10);
/// AudioStatus after a start
const STATUS_TIMEOUT: Duration = Duration::from_secs(3);

/// AudioControlPoint opcodes
const OP_START: u8 = 1;
const OP_STOP: u8 = 2;
const OP_STATUS: u8 = 3;
/// Start: G.722 at 16 kHz
const CODEC_G722: u8 = 1;
/// Start: the audio type Android sends for everything (unknown; 3 would be
/// media)
const AUDIO_TYPE_UNKNOWN: u8 = 0;
/// Status: the other side of the pair went away
const STATUS_OTHER_DISCONNECTED: u8 = 0;
/// Status: the other side of the pair connected
const STATUS_OTHER_CONNECTED: u8 = 1;
/// Status: the connection parameters changed, followed by the new interval
/// (as Android sends it)
const STATUS_CONNECTION_UPDATE: u8 = 2;
/// How long the 20 ms connection interval is waited for before the start
const INTERVAL_TIMEOUT: Duration = Duration::from_secs(3);
/// A status that the link has no room for is sent again so often
const TELL_TRIES: u32 = 20;
const TELL_RETRY: Duration = Duration::from_millis(10);
/// ReadOnlyProperties: capabilities
const CAP_RIGHT: u8 = 0x01;
const CAP_BINAURAL: u8 = 0x02;
/// ReadOnlyProperties: supported codecs, G.722 at 16 kHz
const CODECS_G722: u16 = 1 << 1;

/// The connection event length and the latency a link was asked for: those
/// set in Developer > Debug as it was set up, None the default. Kept with the
/// link, as another value applies only from the next connection.
#[derive(Debug, Clone, Copy, Default)]
struct AskedLink {
    ce: Option<u16>,
    latency: Option<u16>,
}

impl AskedLink {
    fn now() -> AskedLink {
        AskedLink { ce: bt_api::tuning::asha_ce(), latency: bt_api::tuning::asha_latency() }
    }
}

/// "CE 24, latency 10(def)"
impl std::fmt::Display for AskedLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = |set: Option<u16>, default: u16| set.map_or_else(|| format!("{default}(def)"), |v| v.to_string());
        let (ce, latency) = (shown(self.ce, bt_api::asha::CE_LENGTH), shown(self.latency, bt_api::asha::LATENCY));
        write!(f, "CE {ce}, latency {latency}")
    }
}

/// A connected hearing aid and what it says about itself
pub struct HearingAid {
    pub device: LeDeviceId,
    /// The right side (else the left)
    pub right: bool,
    /// One of a pair
    pub binaural: bool,
    /// The address it is bonded with and whether it advertises with private
    /// ones. None: there is only a private one, no address to keep.
    pub identity: Option<asha_pairs::Side>,
    /// The same on both sides of a pair
    pub hi_sync_id: [u8; 8],
    /// How long the hearing aid takes to play what it got
    pub render_delay_ms: u16,
    psm: u16,
    control: u16,
    volume: Option<u16>,
    status: Option<mpsc::Receiver<Vec<u8>>>,
    asked: AskedLink,
}

impl HearingAid {
    pub fn side(&self) -> &'static str {
        side_name(self.right)
    }

    /// The other one of its pair
    pub fn other_side(&self) -> PairSide {
        PairSide { right: !self.right, hi_sync_id: self.hi_sync_id }
    }
}

fn side_name(right: bool) -> &'static str {
    if right { "right" } else { "left" }
}

/// One side of a pair, whether it is there or not
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairSide {
    pub right: bool,
    pub hi_sync_id: [u8; 8],
}

impl PairSide {
    pub fn is(&self, aid: &HearingAid) -> bool {
        aid.binaural && aid.right == self.right && aid.hi_sync_id == self.hi_sync_id
    }

    /// What it advertises
    fn advert(&self) -> HearingAidAdvert {
        let [a, b, c, d, ..] = self.hi_sync_id;
        HearingAidAdvert { right: self.right, binaural: true, set: [a, b, c, d] }
    }

    /// Looks for it before anything plays, as [`PairSide::find_quietly`]
    pub fn find(&self, host: &dyn HearingAidHost, time: Duration, stopped: &dyn Fn() -> bool) -> Option<[u8; 6]> {
        host.le_scan_start().then(|| self.heard(host, time, stopped)).flatten()
    }

    /// Looks for it beside a hearing aid that plays, with a scan that leaves
    /// that one most of the radio time. The address it advertises with now;
    /// None when it does not show up within `time` (or `stopped`).
    pub fn find_quietly(
        &self,
        host: &dyn HearingAidHost,
        time: Duration,
        stopped: &dyn Fn() -> bool,
    ) -> Option<[u8; 6]> {
        host.le_scan_start_quietly().then(|| self.heard(host, time, stopped)).flatten()
    }

    /// Waits for it in the results of the running scan, then ends that
    fn heard(&self, host: &dyn HearingAidHost, time: Duration, stopped: &dyn Fn() -> bool) -> Option<[u8; 6]> {
        let until = Instant::now() + time;
        let mut found = None;
        while found.is_none() && Instant::now() < until && !stopped() {
            std::thread::sleep(Duration::from_millis(200));
            found = host
                .le_scan_results()
                .into_iter()
                .find(|r| r.connectable && r.hearing_aid == Some(self.advert()))
                .map(|r| r.addr.addr);
        }
        host.le_scan_stop();
        found
    }
}

/// Looks for the saved hearing aid at `address`, one of a pair. The address
/// of the other one of its pair when only that one shows up. None: it is
/// there, or neither is, or it has no other one.
pub fn only_other_side(host: &dyn HearingAidHost, address: [u8; 6], stopped: &dyn Fn() -> bool) -> Option<[u8; 6]> {
    let (_, saved) = remembered(address).filter(|(_, advert)| advert.binaural)?;
    if !host.le_scan_start() {
        return None;
    }
    let until = Instant::now() + FIND_SAVED;
    let mut other = None;
    while Instant::now() < until && !stopped() {
        std::thread::sleep(Duration::from_millis(100));
        match which_side(&host.le_scan_results(), address, saved) {
            Some(Side::Saved) => {
                other = None;
                break;
            }
            Some(Side::Other(there)) => other = Some(there),
            None => {}
        }
    }
    host.le_scan_stop();
    other
}

/// Who of a pair is there
#[derive(Debug, PartialEq, Eq)]
enum Side {
    Saved,
    Other([u8; 6]),
}

/// Who of the pair of the hearing aid saved at `address`, which advertises
/// `saved`, is among `results`: that one, if it is
fn which_side(results: &[LeScanResult], address: [u8; 6], saved: HearingAidAdvert) -> Option<Side> {
    let connectable = || results.iter().filter(|r| r.connectable);
    let is_saved = |r: &LeScanResult| {
        r.addr.addr == address || r.identity.is_some_and(|i| i.addr == address) || r.hearing_aid == Some(saved)
    };
    if connectable().any(is_saved) {
        return Some(Side::Saved);
    }
    let other = HearingAidAdvert { right: !saved.right, ..saved };
    connectable().find(|r| r.hearing_aid == Some(other)).map(|r| Side::Other(r.addr.addr))
}

/// What [`connect_known_partner`] came to
pub enum Known {
    Connected(Box<HearingAid>),
    NoAnswer,
    /// The pair did not play yet
    No,
}

/// Connects the other one of `aid`'s pair without a search, where it is known
/// from an earlier stream
pub fn connect_known_partner(host: &dyn HearingAidHost, aid: &HearingAid) -> Known {
    let Some(pair) = pairing_dir().and_then(|dir| asha_pairs::load(&dir, aid.hi_sync_id)) else { return Known::No };
    let side = aid.other_side();
    let known = if side.right { pair.right } else { pair.left };
    // The bond resolves its private address, in a scan only
    let addr = if known.private {
        host.le_find_hearing_aid(known.addr.addr, Some(side.advert()), PARTNER_TIMEOUT).map(|r| r.addr)
    } else {
        Some(known.addr)
    };
    let connected = addr.ok_or("not found".to_string()).and_then(|addr| {
        let device = host
            .le_connect_hearing_aid(addr, "", PARTNER_TIMEOUT, CONNECT_TIMEOUT, HEARING_AID_LINK)
            .map_err(|(e, _)| e)?;
        set_up_connected(host, device, known.addr, addr)
    });
    match connected {
        Ok(other) if side.is(&other) => {
            tracing::info!("ASHA: the other side of the pair connected without a search");
            Known::Connected(Box::new(other))
        }
        Ok(other) => {
            tracing::warn!("ASHA: the known hearing aid is not the other side of the pair any more");
            host.le_disconnect(other.device);
            Known::NoAnswer
        }
        Err(e) => {
            tracing::info!("ASHA: the other side of the pair did not answer ({e}), looking for it");
            Known::NoAnswer
        }
    }
}

/// Keeps the pair of a hearing aid that connected and the other one, bonded
/// as `other`, for the next time. It waits for the disk.
pub fn keep_pair(aid: &HearingAid, other: Option<asha_pairs::Side>) {
    if let (Some(dir), Some(pair)) = (pairing_dir(), pair_of(aid, other)) {
        asha_pairs::keep(&dir, pair);
    }
}

/// None: one of them has no address that lasts
fn pair_of(aid: &HearingAid, other: Option<asha_pairs::Side>) -> Option<asha_pairs::Pair> {
    let (own, other) = (aid.identity?, other?);
    let (left, right) = if aid.right { (other, own) } else { (own, other) };
    Some(asha_pairs::Pair { hi_sync_id: aid.hi_sync_id, left, right })
}

/// ReadOnlyProperties: (right, binaural, HiSyncId, render delay, G.722)
fn parse_properties(v: &[u8]) -> Option<(bool, bool, [u8; 8], u16, bool)> {
    if v.len() < 17 {
        return None;
    }
    let caps = v[1];
    let codecs = u16::from_le_bytes([v[15], v[16]]);
    Some((
        caps & CAP_RIGHT != 0,
        caps & CAP_BINAURAL != 0,
        v[2..10].try_into().ok()?,
        u16::from_le_bytes([v[11], v[12]]),
        codecs & CODECS_G722 != 0,
    ))
}

/// The hearing aids seen since BlueCaster started: an address as seen (with
/// its type) and what the hearing aid advertised there (its side and
/// HiSyncId). A hearing aid with a private address advertises with a new
/// one every few minutes: until a bond resolves those, BlueCaster
/// recognizes it by the HiSyncId.
static SEEN: Mutex<Vec<(LeAddr, HearingAidAdvert)>> = Mutex::new(Vec::new());
/// The hearing aids BlueCaster connected to, kept in [`KNOWN_FILE`] across
/// restarts: a saved hearing aid with a new private address is recognized
/// after a restart too. Hearing aids only seen nearby are not written.
static KNOWN: Mutex<Vec<(LeAddr, HearingAidAdvert)>> = Mutex::new(Vec::new());
static KNOWN_PATH: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
/// The file in the pairing folder
pub const KNOWN_FILE: &str = "hearing_aids.txt";
/// Hearing aids kept in it
const KNOWN_MAX: usize = 16;

/// Reads the hearing aids BlueCaster connected to before, and writes new
/// ones to `path` from now on
pub fn load_known(path: &std::path::Path) {
    let list: Vec<(LeAddr, HearingAidAdvert)> =
        std::fs::read_to_string(path).map(|t| t.lines().filter_map(parse_known).collect()).unwrap_or_default();
    tracing::debug!("ASHA: {} known hearing aid address(es)", list.len());
    *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = list;
    *KNOWN_PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
    let volumes: Vec<([u8; 6], i8)> = std::fs::read_to_string(path.with_file_name(VOLUMES_FILE))
        .map(|t| t.lines().filter_map(parse_volume).collect())
        .unwrap_or_default();
    *VOLUMES.lock().unwrap_or_else(|e| e.into_inner()) = volumes;
    let references: Vec<Reference> = std::fs::read_to_string(path.with_file_name(REFERENCES_FILE))
        .map(|t| t.lines().filter_map(Reference::parse).collect())
        .unwrap_or_default();
    *REFERENCES.lock().unwrap_or_else(|e| e.into_inner()) = references;
}

/// Writes `text` to the file `name` beside [`KNOWN_FILE`], unless that is
/// what it holds. `what` it is, for the log.
fn save_beside_known(name: &str, text: &str, what: &str) {
    let path = KNOWN_PATH.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| p.with_file_name(name));
    let Some(path) = path else { return };
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return;
    }
    if let Err(e) = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text)) {
        tracing::warn!("ASHA: {what} could not be saved: {e}");
    }
}

/// The folder of [`KNOWN_FILE`]
fn pairing_dir() -> Option<std::path::PathBuf> {
    let path = KNOWN_PATH.lock().unwrap_or_else(|e| e.into_inner());
    path.as_ref().and_then(|p| p.parent()).map(Into::into)
}

/// The volume each hearing aid played at last (by the address it is saved
/// with), kept in [`VOLUMES_FILE`] beside [`KNOWN_FILE`]: its next stream
/// starts at that volume. The hearing aid itself cannot be asked for it.
static VOLUMES: Mutex<Vec<([u8; 6], i8)>> = Mutex::new(Vec::new());
/// The file in the pairing folder: "AA:BB:CC:DD:EE:FF <volume, -127 to 0>"
pub const VOLUMES_FILE: &str = "hearing_aid_volumes.txt";

fn parse_volume(line: &str) -> Option<([u8; 6], i8)> {
    let mut f = line.split_whitespace();
    let addr = bt_api::parse_addr(f.next()?)?;
    let volume: i8 = f.next()?.parse().ok()?;
    (volume > -128 && volume <= 0).then_some((addr, volume))
}

/// The volume the hearing aid saved at `address` played at last
pub fn saved_volume(address: [u8; 6]) -> Option<i8> {
    VOLUMES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(a, _)| *a == address).map(|(_, v)| *v)
}

/// Remembers the volume of the hearing aid saved at `address` (a muted
/// volume is not: the next stream would start silent).
/// [`save_volumes`] writes it to the file.
pub fn remember_volume(address: [u8; 6], volume: i8) {
    if volume == -128 || volume > 0 {
        return;
    }
    let mut volumes = VOLUMES.lock().unwrap_or_else(|e| e.into_inner());
    volumes.retain(|(a, _)| *a != address);
    volumes.push((address, volume));
    if volumes.len() > KNOWN_MAX {
        volumes.remove(0);
    }
}

/// Writes the remembered volumes to [`VOLUMES_FILE`]
pub fn save_volumes() {
    let text: String = VOLUMES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(a, v)| format!("{} {v}\n", bt_api::addr_str(a)))
        .collect();
    save_beside_known(VOLUMES_FILE, &text, "the hearing aid volumes");
}

/// The device saved at `address` was forgotten: so are the volume it played
/// at (`le_audio`: it can be a hearing aid) and the ones it followed, or was
/// followed at (an A2DP device)
pub fn forget(address: [u8; 6], le_audio: bool) {
    let of_it = |devices: &[[u8; 6]; 2]| devices[usize::from(le_audio)] == address;
    if le_audio {
        let had = {
            let mut volumes = VOLUMES.lock().unwrap_or_else(|e| e.into_inner());
            let before = volumes.len();
            volumes.retain(|(a, _)| *a != address);
            volumes.len() != before
        };
        if had {
            save_volumes();
        }
    }
    FOLLOWING.lock().unwrap_or_else(|e| e.into_inner()).take_if(|f| of_it(&f.devices));
    let left = {
        let mut kept = REFERENCES.lock().unwrap_or_else(|e| e.into_inner());
        let before = kept.len();
        kept.retain(|r| !of_it(&r.devices));
        (kept.len() != before).then(|| kept.clone())
    };
    if let Some(left) = left {
        Reference::save(&left);
    }
}

/// "AA:BB:CC:DD:EE:FF <address type> <L|R> <1: one of a pair> <HiSyncId, 4 bytes hex>"
fn known_line((addr, advert): &(LeAddr, HearingAidAdvert)) -> String {
    let set: String = advert.set.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{} {} {} {} {set}",
        bt_api::addr_str(&addr.addr),
        addr.addr_type,
        if advert.right { 'R' } else { 'L' },
        u8::from(advert.binaural)
    )
}

fn parse_known(line: &str) -> Option<(LeAddr, HearingAidAdvert)> {
    let mut f = line.split_whitespace();
    let addr = bt_api::parse_addr(f.next()?)?;
    let addr_type = f.next()?.parse().ok()?;
    let right = match f.next()? {
        "R" => true,
        "L" => false,
        _ => return None,
    };
    let binaural = f.next()? == "1";
    let hex = f.next()?;
    if hex.len() != 8 {
        return None;
    }
    let mut set = [0u8; 4];
    for (i, b) in set.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some((LeAddr { addr, addr_type }, HearingAidAdvert { right, binaural, set }))
}

/// Keeps a hearing aid BlueCaster connected to (at `addr`) in the file
fn remember_known(addr: LeAddr, advert: HearingAidAdvert) {
    let lines = {
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        if known.contains(&(addr, advert)) {
            return;
        }
        known.retain(|(a, _)| a.addr != addr.addr);
        known.push((addr, advert));
        if known.len() > KNOWN_MAX {
            known.remove(0);
        }
        known.iter().map(known_line).collect::<Vec<_>>()
    };
    let Some(path) = KNOWN_PATH.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let text = lines.join("\n") + "\n";
    if let Err(e) = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text)) {
        tracing::warn!("ASHA: the known hearing aids could not be saved: {e}");
    }
}

/// Remembers the hearing aids among `results` (a scan's)
pub fn remember_seen(results: &[LeScanResult]) {
    for r in results.iter().filter(|r| r.connectable) {
        if let Some(advert) = r.hearing_aid {
            remember(r.addr, advert);
            if let Some(identity) = r.identity {
                remember(identity, advert);
            }
        }
    }
}

fn remember(addr: LeAddr, advert: HearingAidAdvert) {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.retain(|(a, _)| a.addr != addr.addr);
    seen.push((addr, advert));
    if seen.len() > REMEMBERED {
        seen.remove(0);
    }
}

/// The hearing aid seen at `address` (in this run, or connected to before)
/// and what it advertised there
pub fn remembered(address: [u8; 6]) -> Option<(LeAddr, HearingAidAdvert)> {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(a, _)| a.addr == address).copied();
    seen.or_else(|| KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(a, _)| a.addr == address).copied())
}

/// A resolvable private address: random, top bits 01
fn is_resolvable_private(addr: LeAddr) -> bool {
    addr.addr_type == LeAddr::RANDOM && addr.addr[0] >> 6 == 0b01
}

/// Finds and connects a hearing aid, secures the link (pairing when needed)
/// and reads its ASHA service. Given up between two steps once `stopped`.
/// Err: why, for the user.
pub fn connect(host: &dyn HearingAidHost, address: [u8; 6], stopped: &dyn Fn() -> bool) -> Result<HearingAid, String> {
    let seen = remembered(address);
    let mut advert = seen.map(|(_, a)| a);
    // A link that fails to be established (0x3E) is looked for again: a
    // hearing aid may advertise with a new private address after it
    let started = Instant::now();
    let mut until = started + SETUP_RETRY_FOR;
    let mut tries = 0u32;
    let (device, addr) = loop {
        // The search below would forget a stop from before it
        if stopped() {
            return Err("cancelled".into());
        }
        tries += 1;
        let again = tries > 1;
        let (addr, name, within) = match host.le_find_hearing_aid(address, advert, FIND_TIMEOUT) {
            Some(found) => {
                advert = advert.or(found.hearing_aid);
                (found.addr, found.name, LINK_TIMEOUT)
            }
            None if again && host.le_cancelled() => return Err("cancelled".into()),
            None if again && Instant::now() < until => continue,
            None if again => return Err("not found nearby after the link failed".into()),
            // A private address it no longer advertises with: a connection
            // attempt would wait in vain
            None if seen.is_some_and(|(a, _)| is_resolvable_private(a)) => return Err("not found nearby".into()),
            // Connected with the type it was seen with
            None => {
                let addr = seen.map_or(LeAddr { addr: address, addr_type: LeAddr::PUBLIC }, |(a, _)| a);
                (addr, String::new(), CONNECT_TIMEOUT)
            }
        };
        match host.le_connect_hearing_aid(addr, &name, within, CONNECT_TIMEOUT, HEARING_AID_LINK) {
            Ok(device) => break (device, addr),
            Err((_, CONNECTION_FAILED_TO_BE_ESTABLISHED)) if Instant::now() < until && !host.le_cancelled() => {
                tracing::info!(
                    "ASHA: the link failed to be established (try {tries}), looking for the hearing aid again"
                );
                std::thread::sleep(SETUP_RETRY_PAUSE);
            }
            Err((e, _)) if e == bt_api::LE_NO_LINK && !host.le_cancelled() => {
                until = until.min(started + CONNECT_TIMEOUT);
                if Instant::now() >= until {
                    return Err(e);
                }
                tracing::info!("ASHA: no answer where it was seen (try {tries}), looking for the hearing aid again");
            }
            Err((e, _)) => return Err(e),
        }
    };
    let requested = seen.map_or(LeAddr { addr: address, addr_type: addr.addr_type }, |(a, _)| a);
    set_up_connected(host, device, requested, addr)
}

/// Reads the ASHA service of a hearing aid just connected at `addr`, the
/// one saved as `requested`. On an error it is disconnected.
fn set_up_connected(
    host: &dyn HearingAidHost,
    device: LeDeviceId,
    requested: LeAddr,
    addr: LeAddr,
) -> Result<HearingAid, String> {
    // In the background while its service is read: the connection update
    // as Android sends it, the 2M PHY and long link layer PDUs
    let asked = AskedLink::now();
    host.asha_prepare_link(device);
    let services = host.le_services(device);
    let Some(service) = services.iter().find(|s| s.uuid16 == bt_api::asha::UUID_SERVICE_ASHA) else {
        host.le_disconnect(device);
        return Err("not a hearing aid (no ASHA service)".into());
    };
    let handle = |uuid: [u8; 16]| service.chars.iter().find(|c| c.uuid128 == uuid).map(|c| c.value_handle);
    let (Some(properties), Some(psm), Some(control)) = (
        handle(bt_api::asha::UUID_READ_ONLY_PROPERTIES),
        handle(bt_api::asha::UUID_LE_PSM_OUT),
        handle(bt_api::asha::UUID_AUDIO_CONTROL_POINT),
    ) else {
        host.le_disconnect(device);
        return Err("its ASHA service is incomplete".into());
    };
    let fail = |what: &str, status: u8| {
        host.le_disconnect(device);
        format!("{what} could not be read (0x{status:02x})")
    };
    let value = host.le_read(device, properties).map_err(|s| fail("its properties", s))?;
    let Some((right, binaural, hi_sync_id, render_delay_ms, g722)) = parse_properties(&value) else {
        host.le_disconnect(device);
        return Err("its properties are too short".into());
    };
    if !g722 {
        host.le_disconnect(device);
        return Err("it does not list G.722".into());
    }
    let psm = match host.le_read(device, psm).map_err(|s| fail("its audio channel", s))?.as_slice() {
        [a, b, ..] => u16::from_le_bytes([*a, *b]),
        _ => {
            host.le_disconnect(device);
            return Err("its audio channel number is too short".into());
        }
    };
    let status = handle(bt_api::asha::UUID_AUDIO_STATUS).and_then(|h| match host.le_watch(device, h) {
        Ok(rx) => Some(rx),
        Err(e) => {
            tracing::debug!("ASHA: device {device}: no AudioStatus notifications (0x{e:02x})");
            None
        }
    });
    tracing::info!(
        "ASHA: device {device}: {} side{}, render delay {render_delay_ms} ms",
        if right { "right" } else { "left" },
        if binaural { " of a pair" } else { "" }
    );
    // Recognized by its HiSyncId from now on, under the address it is saved
    // with and the one it connected with
    let advert =
        HearingAidAdvert { right, binaural, set: [hi_sync_id[0], hi_sync_id[1], hi_sync_id[2], hi_sync_id[3]] };
    remember(requested, advert);
    remember(addr, advert);
    // Also after a restart (the address a saved hearing aid is saved with)
    remember_known(requested, advert);
    let identity = host
        .le_devices()
        .into_iter()
        .find(|d| d.id == device && !is_resolvable_private(d.addr))
        .map(|d| asha_pairs::Side { addr: d.addr, private: is_resolvable_private(addr) });
    Ok(HearingAid {
        device,
        identity,
        right,
        binaural,
        hi_sync_id,
        render_delay_ms,
        psm,
        control,
        volume: handle(bt_api::asha::UUID_VOLUME),
        status,
        asked,
    })
}

/// What each hearing aid of a stream plays: its side of the stereo sound
/// when there are two of them or `own_side` is set (bimodal: the other ear
/// has another device), else both sides mixed. `right`: the sides they
/// are for.
fn channels(right: &[bool], own_side: bool) -> Vec<AshaChannel> {
    let sides = right.len();
    right
        .iter()
        .map(|right| match (sides > 1 || own_side, right) {
            (false, _) => AshaChannel::Mono,
            (true, false) => AshaChannel::Left,
            (true, true) => AshaChannel::Right,
        })
        .collect()
}

/// Opens the audio channel of a connected hearing aid
fn open_channel(host: &dyn HearingAidHost, aid: &HearingAid) -> Result<Arc<dyn AshaLink>, String> {
    host.asha_open(aid.device, aid.psm, CHANNEL_TIMEOUT).map_err(|e| format!("{} hearing aid: {e}", aid.side()))
}

/// Waits until the link of `aid` has the 20 ms interval, at most until
/// `until`. False (and a warning): it does not have it.
fn has_interval(host: &dyn HearingAidHost, aid: &HearingAid, until: Instant) -> bool {
    let mut interval = host.asha_link_interval(aid.device);
    while interval != Some(bt_api::asha::INTERVAL_20_MS) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        interval = host.asha_link_interval(aid.device);
    }
    let there = interval == Some(bt_api::asha::INTERVAL_20_MS);
    if !there {
        tracing::warn!(
            "ASHA: {} hearing aid: the connection interval is {:?} x 1.25 ms, not 20 ms; the sound may break up",
            aid.side(),
            interval
        );
    }
    there
}

/// Status to one hearing aid (without an answer), again a little later while
/// its audio leaves the link no room
fn tell(host: &dyn HearingAidHost, aid: &HearingAid, status: &[u8]) {
    let command = [&[OP_STATUS], status].concat();
    for _ in 0..TELL_TRIES {
        if host.le_write_command(aid.device, aid.control, command.clone()).is_ok() || !host.le_connected(aid.device) {
            return;
        }
        std::thread::sleep(TELL_RETRY);
    }
    tracing::warn!("ASHA: {} hearing aid: status {status:?} was not sent", aid.side());
}

const NEW_INTERVAL: [u8; 2] = [STATUS_CONNECTION_UPDATE, bt_api::asha::INTERVAL_20_MS as u8];

/// Tells one hearing aid to play. `other`: the other side streams already
fn start_one(host: &dyn HearingAidHost, aid: &HearingAid, volume: i8, other: bool) -> Result<(), String> {
    // Old notifications are not this start's answer
    if let Some(rx) = &aid.status {
        while rx.try_recv().is_ok() {}
    }
    let start = vec![OP_START, CODEC_G722, AUDIO_TYPE_UNKNOWN, volume as u8, u8::from(other)];
    host.le_write(aid.device, aid.control, start)
        .map_err(|status| format!("{} hearing aid: the start was refused (0x{status:02x})", aid.side()))?;
    if let Some(rx) = &aid.status {
        match rx.recv_timeout(STATUS_TIMEOUT) {
            Ok(v) if v.first() == Some(&0) => {}
            Ok(v) => {
                return Err(format!(
                    "{} hearing aid: it did not start ({:?})",
                    aid.side(),
                    v.first().map(|b| *b as i8)
                ));
            }
            Err(_) => tracing::warn!("ASHA: {} hearing aid: no answer to the start, going on", aid.side()),
        }
    }
    Ok(())
}

/// Stops one hearing aid and closes its channel (it stays connected)
fn stop_one(host: &dyn HearingAidHost, aid: &HearingAid, sink: &dyn AshaLink) {
    if !sink.closed() {
        let _ = host.le_write(aid.device, aid.control, vec![OP_STOP]);
    }
    host.asha_close(sink);
}

/// A hearing aid that was started while the other one of its pair plays,
/// for [`AshaStream::join`]
pub struct Started {
    aid: HearingAid,
    sink: Arc<dyn AshaLink>,
}

impl Started {
    /// Opens the channel of a connected hearing aid and starts it at
    /// `volume`, without touching the one that plays. On an error it is
    /// disconnected.
    pub fn start(host: &dyn HearingAidHost, aid: HearingAid, volume: i8) -> Result<Started, String> {
        let sink = open_channel(host, &aid).inspect_err(|_| host.le_disconnect(aid.device))?;
        if has_interval(host, &aid, Instant::now() + INTERVAL_TIMEOUT) {
            tell(host, &aid, &NEW_INTERVAL);
        }
        let started = Started { aid, sink };
        match start_one(host, &started.aid, volume, true) {
            Ok(()) => Ok(started),
            Err(e) => {
                started.end(host);
                Err(e)
            }
        }
    }

    /// It is not wanted any more: stopped and disconnected
    pub fn end(self, host: &dyn HearingAidHost) {
        stop_one(host, &self.aid, &*self.sink);
        host.le_disconnect(self.aid.device);
    }
}

/// A started ASHA stream: the hearing aids play what their sinks get
pub struct AshaStream {
    aids: Vec<(HearingAid, Arc<dyn AshaLink>)>,
    /// A single hearing aid plays its side only
    own_side: bool,
    /// The SDUs' counter, whatever encode thread sends them
    sequence: Arc<AtomicU8>,
    /// How much later the hearing aids get the audio (bimodal)
    pub delay_ms: u32,
}

impl AshaStream {
    /// Opens the audio channel of every hearing aid, then starts them at
    /// `volume` (-128 muted to 0). `own_side`: a single hearing aid plays
    /// its side only. On an error the hearing aids stay connected.
    pub fn start(
        host: &dyn HearingAidHost,
        aids: Vec<HearingAid>,
        volume: i8,
        own_side: bool,
        delay_ms: u32,
    ) -> Result<AshaStream, String> {
        let mut stream = AshaStream { aids: Vec::new(), own_side, sequence: Arc::default(), delay_ms };
        for aid in aids {
            match open_channel(host, &aid) {
                Ok(sink) => stream.aids.push((aid, sink)),
                Err(e) => {
                    for (_, sink) in stream.aids {
                        host.asha_close(&*sink);
                    }
                    return Err(e);
                }
            }
        }
        // The connection update is done before the start (the specification's
        // order); each hearing aid is told the interval, as Android does
        let until = Instant::now() + INTERVAL_TIMEOUT;
        for aid in stream.aids() {
            if has_interval(host, aid, until) {
                stream.aids().for_each(|each| tell(host, each, &NEW_INTERVAL));
            }
        }
        for (index, (aid, _)) in stream.aids.iter().enumerate() {
            if let Err(e) = start_one(host, aid, volume, index > 0) {
                stream.stop(host);
                return Err(e);
            }
            // The sides that stream already learn that this one is there
            stream.aids().take(index).for_each(|earlier| tell(host, earlier, &[STATUS_OTHER_CONNECTED]));
        }
        Ok(stream)
    }

    /// What each hearing aid plays
    fn channels(&self) -> Vec<AshaChannel> {
        let sides: Vec<bool> = self.aids().map(|a| a.right).collect();
        channels(&sides, self.own_side)
    }

    /// One of a pair is gone and the other one plays: takes it out and tells
    /// the other one. What the encode thread is to change
    /// ([`AshaPipeline::change`]) and the side that is gone.
    pub fn drop_gone(&mut self, host: &dyn HearingAidHost) -> Option<(Vec<AshaPart>, PairSide)> {
        if self.ended() {
            return None;
        }
        let at = self.aids.iter().position(|(_, sink)| sink.closed())?;
        let (gone, sink) = self.aids.remove(at);
        tracing::info!(
            "ASHA: the {} hearing aid went away after {} SDUs, the other one plays on",
            gone.side(),
            sink.sent()
        );
        for aid in self.aids() {
            tell(host, aid, &[STATUS_OTHER_DISCONNECTED]);
        }
        host.asha_close(&*sink);
        // Its channel may be gone and its link still there
        if host.le_connected(gone.device) {
            host.le_disconnect(gone.device);
        }
        let before = |now: usize| if now < at { now } else { now + 1 };
        let parts = self.channels().into_iter().enumerate().map(|(n, c)| AshaPart::Stays(before(n), c)).collect();
        Some((parts, PairSide { right: gone.right, hi_sync_id: gone.hi_sync_id }))
    }

    /// The other one of the pair plays too from now on: tells the one that
    /// played alone. What the encode thread is to change.
    pub fn join(&mut self, host: &dyn HearingAidHost, joining: Started) -> Vec<AshaPart> {
        let Started { aid, sink } = joining;
        tracing::info!("ASHA: the {} hearing aid plays too", aid.side());
        for playing in self.aids() {
            tell(host, playing, &[STATUS_OTHER_CONNECTED]);
        }
        let played = self.aids.len();
        self.aids.push((aid, sink));
        let parts = |(n, c)| if n < played { AshaPart::Stays(n, c) } else { AshaPart::Joins(c, self.aids[n].1.out()) };
        self.channels().into_iter().enumerate().map(parts).collect()
    }

    pub fn aids(&self) -> impl Iterator<Item = &HearingAid> {
        self.aids.iter().map(|(a, _)| a)
    }

    /// Each hearing aid with the handle of its Volume characteristic (those
    /// that have one), for `bt_api::Asha::asha_volume_targets`
    pub fn volume_targets(&self) -> Vec<(LeDeviceId, u16)> {
        self.aids().filter_map(|a| Some((a.device, a.volume?))).collect()
    }

    /// The longest render delay of the hearing aids
    pub fn render_delay_ms(&self) -> u16 {
        self.aids().map(|a| a.render_delay_ms).max().unwrap_or(0)
    }

    /// Sets the volume of every hearing aid (-128 muted to 0)
    pub fn set_volume(&self, host: &dyn GattClient, volume: i8) {
        for (aid, _) in &self.aids {
            if let Some(handle) = aid.volume
                && let Err(status) = host.le_write_command(aid.device, handle, vec![volume as u8])
            {
                tracing::debug!("ASHA: {} hearing aid: volume not set (0x{status:02x})", aid.side());
            }
        }
    }

    /// The encode thread for audio in `input`, and where to put that audio
    pub fn pipeline(
        &self,
        input: pipeline::InputFormat,
        stats: Arc<LinkStats>,
    ) -> Result<(AshaPipeline, CaptureInput), String> {
        let outs = self.aids.iter().zip(self.channels()).map(|((_, sink), channel)| (channel, sink.out())).collect();
        let config = AshaPipelineConfig { input, delay_ms: self.delay_ms, sequence: self.sequence.clone() };
        AshaPipeline::start(config, outs, stats)
    }

    /// The channel or link of every hearing aid is gone
    pub fn ended(&self) -> bool {
        self.aids.iter().all(|(_, sink)| sink.closed())
    }

    /// "left 250 sent, 0 dropped [CE 12(def), latency 10(def)]; right ..."
    pub fn stats_line(&self) -> String {
        self.aids
            .iter()
            .map(|(aid, sink)| {
                format!("{} {} sent, {} dropped [{}]", aid.side(), sink.sent(), sink.dropped(), aid.asked)
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Tells the hearing aids to stop and closes their channels (they stay
    /// connected)
    pub fn stop(self, host: &dyn HearingAidHost) {
        for (aid, sink) in self.aids {
            stop_one(host, &aid, &*sink);
        }
    }
}

/// Takes the captured audio of an application, whose capture is started again
/// whenever the application is
#[derive(Clone)]
struct AppInput(Arc<Mutex<CaptureInput>>);

impl AppInput {
    /// Never waits: only one capture writes at a time
    fn with(&self, f: impl FnOnce(&mut CaptureInput)) {
        if let Ok(mut input) = self.0.try_lock() {
            f(&mut input);
        }
    }
}

impl Sink for AppInput {
    fn audio(&mut self, data: &[u8], _frames: usize, _format: Format) {
        self.with(|input| input.push(data));
    }

    fn silence(&mut self, frames: usize, _format: Format) {
        self.with(|input| input.push_silence(frames));
    }

    fn discontinuity(&mut self, lost_frames: Option<u64>) {
        self.with(|input| input.discontinuity(lost_frames));
    }
}

/// The capture of one application and the encode thread behind it
pub(crate) struct AppPath {
    app: AppSource,
    input: AppInput,
    pipeline: Option<AshaPipeline>,
    ticks: u32,
}

/// What application capture delivers: float stereo at the rate asked for,
/// known before the application runs
const APP_FORMAT: Format = Format { sample_rate: ASHA_RATE, channels: 2, sample_format: SampleFormat::F32 };

/// The capture and encode thread of a stream to hearing aids alone (without
/// an A2DP stream)
pub(crate) enum AshaAudioPath {
    Device(CapturePath<AshaPipeline>),
    App(Box<AppPath>),
}

impl AshaAudioPath {
    pub fn start(source: &SourceRequest, stream: &AshaStream, stats: Arc<LinkStats>) -> Result<AshaAudioPath, Msg> {
        if let SourceRequest::Application { exe } = source {
            return AshaAudioPath::of_app(exe, stream, stats);
        }
        CapturePath::start(source, ASHA_RATE, &Overrides, |format, _| {
            stream.pipeline(crate::stream::input_format(format), stats).map(|e| encode(e, AshaPipeline::stop))
        })
        .map(AshaAudioPath::Device)
        .map_err(|e| failed(&e))
    }

    fn of_app(exe: &str, stream: &AshaStream, stats: Arc<LinkStats>) -> Result<AshaAudioPath, Msg> {
        if !audio_capture::app_capture_supported() {
            return Err(crate::stream::app_capture_unsupported());
        }
        if exe.is_empty() {
            return Err(Msg::new("error.no_app_selected"));
        }
        let (pipeline, input) =
            stream.pipeline(crate::stream::input_format(APP_FORMAT), stats).map_err(|e| failed(&e))?;
        let input = AppInput(Arc::new(Mutex::new(input)));
        let mut app = AppSource::new(exe.into(), ASHA_RATE, Box::new(SessionApps));
        if !app.attach(&input) {
            tracing::info!("ASHA: the application is not running yet, waiting for it");
        }
        Ok(AshaAudioPath::App(Box::new(AppPath { app, input, pipeline: Some(pipeline), ticks: 0 })))
    }

    pub fn format(&self) -> Format {
        match self {
            AshaAudioPath::Device(path) => path.format(),
            AshaAudioPath::App(_) => APP_FORMAT,
        }
    }

    /// Every tick (200 ms) of the session: an application may quit and start
    /// again, and its capture follows
    pub fn follow(&mut self) {
        let AshaAudioPath::App(path) = self else { return };
        if path.app.exited() {
            tracing::info!("ASHA: the application exited, waiting for it to start again");
            path.app.detach();
        }
        path.ticks = path.ticks.wrapping_add(1);
        if path.app.running().is_none() && path.ticks.is_multiple_of(5) {
            path.app.attach(&path.input);
        }
    }

    /// The application is not running
    pub fn waiting(&self) -> bool {
        matches!(self, AshaAudioPath::App(path) if path.app.running().is_none())
    }

    /// The hearing aids changed ([`AshaStream::drop_gone`], [`AshaStream::join`])
    pub fn change(&self, parts: Vec<AshaPart>) {
        let pipeline = match self {
            AshaAudioPath::Device(path) => path.pipeline(),
            AshaAudioPath::App(path) => path.pipeline.as_ref(),
        };
        if let Some(p) = pipeline {
            p.change(parts);
        }
    }

    /// The capture ended on its own (its device went away). That of an
    /// application waits for it.
    pub fn ended(&self) -> bool {
        match self {
            AshaAudioPath::Device(path) => path.running().is_none_or(Running::ended),
            AshaAudioPath::App(_) => false,
        }
    }

    /// Producer first, then the encode thread
    pub fn stop(&mut self) {
        match self {
            AshaAudioPath::Device(path) => path.stop(),
            AshaAudioPath::App(path) => {
                path.app.detach();
                if let Some(p) = path.pipeline.take() {
                    p.stop();
                }
            }
        }
    }
}

impl Drop for AshaAudioPath {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The capture did not start: why, for the log and the user
fn failed(why: &str) -> Msg {
    tracing::error!("ASHA: audio capture: {why}");
    Msg::new("error.wasapi_init")
}

/// Bimodal: the hearing aids' share of the A2DP stream's capture. The
/// encode thread starts with the first audio, for the format it comes in.
struct Tap {
    outs: Vec<(AshaChannel, Arc<dyn AshaLink>)>,
    delay_ms: u32,
    sequence: Arc<AtomicU8>,
    /// Its own counters: the A2DP stream's count that capture once
    stats: Arc<LinkStats>,
    running: Option<(Format, AshaPipeline, CaptureInput)>,
    started: Instant,
}

static TAP: Mutex<Option<Tap>> = Mutex::new(None);

/// From now on the hearing aids of `stream` also get what the A2DP stream
/// captures ([`clear_tap`] ends it)
pub fn set_tap(stream: &AshaStream) {
    let outs = stream.aids.iter().zip(stream.channels()).map(|((_, sink), c)| (c, sink.clone())).collect();
    *TAP.lock().unwrap_or_else(|e| e.into_inner()) = Some(Tap {
        outs,
        delay_ms: stream.delay_ms,
        sequence: stream.sequence.clone(),
        stats: Arc::default(),
        running: None,
        started: Instant::now(),
    });
}

pub fn clear_tap() {
    let tap = TAP.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((_, pipeline, _)) = tap.and_then(|t| t.running) {
        pipeline.stop();
    }
}

/// A hearing aid beside a running A2DP stream (bimodal), on a thread of its
/// own: connected and started once Bluetooth LE is up, fed from the A2DP
/// stream's capture ([`set_tap`]), and looked for again when it goes away.
/// The A2DP stream never waits for it.
pub struct Beside {
    stop: Arc<std::sync::atomic::AtomicBool>,
    state: Arc<std::sync::atomic::AtomicU8>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// What the hearing aid beside a stream is doing, for the status line
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BesideState {
    /// Being found and connected for the first time
    Connecting,
    Playing,
    /// Not found or gone; looked for again every few seconds
    Missing,
    /// Bluetooth LE is not running (hearing aids are off)
    LeOff,
}

impl BesideState {
    /// The stream's status while it plays with this
    pub fn status_key(self) -> &'static str {
        match self {
            BesideState::Connecting => "status.hearing_aid_connecting",
            BesideState::Playing => "status.hearing_aid_playing",
            BesideState::Missing => "status.hearing_aid_missing",
            BesideState::LeOff => "status.hearing_aid_le_off",
        }
    }

    fn of(raw: u8) -> BesideState {
        match raw {
            1 => BesideState::Playing,
            2 => BesideState::Missing,
            3 => BesideState::LeOff,
            _ => BesideState::Connecting,
        }
    }
}

/// The volume (-128 muted to 0) and delay (ms) of the hearing aid beside
/// the running stream, as saved last: the worker takes a change in place
static BESIDE_VOLUME: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(DEFAULT_VOLUME as i32);
static BESIDE_DELAY_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The volume (0 to 127) of the A2DP device of the running stream, -1 while
/// unknown: the hearing aid beside it follows ([`Following`])
static BESIDE_LEVEL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// The A2DP device of the running stream plays at `level` (0 to 127) now.
/// None: it does not say.
pub fn set_beside_level(level: Option<u8>) {
    BESIDE_LEVEL.store(level.map_or(-1, i32::from), std::sync::atomic::Ordering::Release);
}

fn beside_level() -> Option<u8> {
    u8::try_from(BESIDE_LEVEL.load(std::sync::atomic::Ordering::Acquire)).ok()
}

/// How the hearing aid beside a stream follows the volume of the A2DP
/// device: it plays at its own setting while that device is where it was
/// when the setting was made, and gets quieter and louder with it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Following {
    /// The A2DP device and the hearing aid
    devices: [[u8; 6]; 2],
    setting: i8,
    /// The A2DP device's volume the setting belongs to; None while unknown
    at: Option<u8>,
    /// Its volume now, as far as it said
    level: Option<u8>,
}

/// The one of the last stream: the next one goes on with it, unless there is
/// another setting. When BlueCaster closes, only its [`Reference`] is kept.
static FOLLOWING: Mutex<Option<Following>> = Mutex::new(None);

/// The volume of the A2DP device (0 to 127) a hearing aid's setting was made
/// at
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reference {
    /// As in [`Following`]
    devices: [[u8; 6]; 2],
    setting: i8,
    at: u8,
}

/// The references kept across restarts, in [`REFERENCES_FILE`] beside
/// [`KNOWN_FILE`]: one for each pair of an A2DP device and a hearing aid
static REFERENCES: Mutex<Vec<Reference>> = Mutex::new(Vec::new());
/// The file in the pairing folder: "<A2DP device> <hearing aid> <setting,
/// -128 to 0> <the A2DP device's volume, 0 to 127>"
const REFERENCES_FILE: &str = "hearing_aid_references.txt";

impl Reference {
    fn parse(line: &str) -> Option<Reference> {
        let mut f = line.split_whitespace();
        let devices = [bt_api::parse_addr(f.next()?)?, bt_api::parse_addr(f.next()?)?];
        let setting: i8 = f.next()?.parse().ok()?;
        let at: u8 = f.next()?.parse().ok()?;
        (setting <= 0 && at <= 127).then_some(Reference { devices, setting, at })
    }

    fn line(&self) -> String {
        let [device, aid] = self.devices.map(|a| bt_api::addr_str(&a));
        format!("{device} {aid} {} {}\n", self.setting, self.at)
    }

    fn of(devices: [[u8; 6]; 2]) -> Option<Reference> {
        REFERENCES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|r| r.devices == devices).copied()
    }

    /// Written to the file if it is another one than before
    fn keep(self) {
        let kept = {
            let mut kept = REFERENCES.lock().unwrap_or_else(|e| e.into_inner());
            if kept.contains(&self) {
                return;
            }
            kept.retain(|r| r.devices != self.devices);
            kept.push(self);
            if kept.len() > KNOWN_MAX {
                kept.remove(0);
            }
            kept.clone()
        };
        Reference::save(&kept);
    }

    /// Writes [`REFERENCES_FILE`]
    fn save(kept: &[Reference]) {
        let text: String = kept.iter().map(Reference::line).collect();
        save_beside_known(REFERENCES_FILE, &text, "the volume a hearing aid follows");
    }
}

impl Following {
    fn of(devices: [[u8; 6]; 2]) -> Following {
        let last = *FOLLOWING.lock().unwrap_or_else(|e| e.into_inner());
        last.filter(|f| f.devices == devices).unwrap_or_else(|| {
            let kept = Reference::of(devices);
            Following {
                devices,
                setting: kept.map_or(beside_settings().0, |r| r.setting),
                at: kept.map(|r| r.at),
                level: None,
            }
        })
    }

    /// The hearing aid's volume with this `setting`, while the A2DP device
    /// is at `level`
    fn volume(&mut self, setting: i8, level: Option<u8>) -> i8 {
        if setting != self.setting {
            (self.setting, self.at) = (setting, None);
        }
        self.level = level.or(self.level);
        self.at = self.at.or(self.level);
        *FOLLOWING.lock().unwrap_or_else(|e| e.into_inner()) = Some(*self);
        if let Some(at) = self.at {
            Reference { devices: self.devices, setting, at }.keep();
        }
        match (self.at, self.level) {
            (Some(at), Some(level)) => follow(setting, at, level),
            _ => setting,
        }
    }
}

/// The volume for `setting`, made while the A2DP device was at `at`, now
/// that it is at `level`: off when that is, at its loudest when that is
fn follow(setting: i8, at: u8, level: u8) -> i8 {
    use bt_api::asha::{level_of_volume, volume_of_level};
    let (own, at, level) = (i32::from(level_of_volume(setting)), i32::from(at), i32::from(level.min(127)));
    if own == 0 || level == at {
        return setting;
    }
    let now = if level < at { own * level / at } else { own + (127 - own) * (level - at) / (127 - at) };
    // Quiet is not off
    let now = if level > 0 { now.max(1) } else { now };
    volume_of_level(now as u8)
}

/// The volume a hearing aid plays at until another one is chosen
pub const DEFAULT_VOLUME: i8 = -20;

/// A hearing aid beside the running stream plays at `volume` (-128 muted
/// to 0), `delay_ms` later, from now on (the profile was saved)
pub fn set_beside_settings(volume: i8, delay_ms: u32) {
    use std::sync::atomic::Ordering;
    BESIDE_VOLUME.store(i32::from(volume.min(0)), Ordering::Release);
    BESIDE_DELAY_MS.store(delay_ms.min(MAX_DELAY_MS), Ordering::Release);
}

fn beside_settings() -> (i8, u32) {
    use std::sync::atomic::Ordering;
    (BESIDE_VOLUME.load(Ordering::Acquire).clamp(-128, 0) as i8, BESIDE_DELAY_MS.load(Ordering::Acquire))
}

impl Beside {
    /// Waits for the LE core after the A2DP stream started
    const READY_WAIT: Duration = Duration::from_secs(5);
    /// The pause before the hearing aid is looked for again
    const RETRY: Duration = Duration::from_secs(5);

    /// `le_on`: the stack was started with hearing aids on; without it there
    /// is nothing to do but say so
    /// `beside`: the A2DP device of the stream
    pub fn start(host: Arc<dyn Host>, beside: [u8; 6], aid: [u8; 6], delay_ms: u32, volume: i8, le_on: bool) -> Beside {
        set_beside_settings(volume, delay_ms);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let state = Arc::new(std::sync::atomic::AtomicU8::new(if le_on { 0 } else { 3 }));
        if !le_on {
            tracing::warn!("ASHA: Bluetooth LE is off, the hearing aid beside this stream is not used");
            return Beside { stop, state, thread: None };
        }
        let set = {
            let state = state.clone();
            move |s: BesideState| state.store(s as u8, std::sync::atomic::Ordering::Release)
        };
        let stopped = {
            let stop = stop.clone();
            move || stop.load(std::sync::atomic::Ordering::Acquire)
        };
        let thread = pipeline::path_thread::builder("asha-beside")
            .spawn(move || Beside::run(&*host, beside, aid, &stopped, &set))
            .map_err(|e| tracing::error!("ASHA: the hearing aid's thread did not start: {e}"))
            .ok();
        Beside { stop, state, thread }
    }

    /// What the hearing aid is doing now
    pub fn state(&self) -> BesideState {
        BesideState::of(self.state.load(std::sync::atomic::Ordering::Acquire))
    }

    fn run(
        host: &dyn HearingAidHost,
        beside: [u8; 6],
        aid: [u8; 6],
        stopped: &dyn Fn() -> bool,
        set: &dyn Fn(BesideState),
    ) {
        let pause = |d: Duration| {
            let until = Instant::now() + d;
            while Instant::now() < until && !stopped() {
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let until = Instant::now() + Beside::READY_WAIT;
        while !host.asha_ready() && Instant::now() < until && !stopped() {
            std::thread::sleep(Duration::from_millis(100));
        }
        if !host.asha_ready() {
            if !stopped() {
                tracing::warn!("ASHA: Bluetooth LE is not running, the hearing aid beside this stream is not used");
            }
            set(BesideState::LeOff);
            return;
        }
        let mut failures = 0u32;
        let mut following = Following::of([beside, aid]);
        while !stopped() {
            let (setting, mut delay_ms) = beside_settings();
            let mut volume = following.volume(setting, beside_level());
            let started =
                connect(host, aid, stopped).and_then(|aid| AshaStream::start(host, vec![aid], volume, true, delay_ms));
            let mut stream = match started {
                Ok(s) => s,
                Err(e) => {
                    // Said once: the hearing aid may be off for the whole stream
                    if failures == 0 && !stopped() {
                        tracing::warn!("ASHA: the hearing aid beside this stream is not playing: {e}");
                    }
                    failures += 1;
                    set(BesideState::Missing);
                    pause(Beside::RETRY);
                    continue;
                }
            };
            failures = 0;
            tracing::info!("ASHA: a hearing aid plays beside this stream, {delay_ms} ms later");
            set_tap(&stream);
            set(BesideState::Playing);
            while !stopped() && !stream.ended() {
                std::thread::sleep(Duration::from_millis(100));
                // Another volume or delay saved while it plays, or the A2DP
                // device's volume changed
                let (setting, d) = beside_settings();
                let v = following.volume(setting, beside_level());
                if v != volume {
                    volume = v;
                    stream.set_volume(host, v);
                    tracing::debug!("ASHA: the hearing aid's volume is {v} now");
                }
                if d != delay_ms {
                    delay_ms = d;
                    clear_tap();
                    stream.delay_ms = d;
                    set_tap(&stream);
                    tracing::info!("ASHA: the hearing aid plays {d} ms later now");
                }
            }
            clear_tap();
            tracing::info!("ASHA: {}", stream.stats_line());
            let devices: Vec<LeDeviceId> = stream.aids().map(|a| a.device).collect();
            stream.stop(host);
            for device in devices {
                host.le_disconnect(device);
            }
            if !stopped() {
                tracing::info!("ASHA: the hearing aid went away, looking for it again");
                set(BesideState::Missing);
                pause(Beside::RETRY);
            }
        }
    }

    /// Ends it: the hearing aid stops and is disconnected
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        self.halt();
    }
}

/// The tap's input for audio in `format` (capture thread; never waits)
fn with_tap(format: Format, f: impl FnOnce(&mut CaptureInput)) {
    let Ok(mut guard) = TAP.try_lock() else { return };
    let Some(tap) = guard.as_mut() else { return };
    if tap.running.as_ref().is_some_and(|(running, ..)| *running != format)
        && let Some((_, pipeline, _)) = tap.running.take()
    {
        pipeline.stop();
    }
    if tap.running.is_none() {
        let outs = tap.outs.iter().map(|(c, sink)| (*c, sink.out())).collect();
        let config = AshaPipelineConfig {
            input: crate::stream::input_format(format),
            delay_ms: tap.delay_ms,
            sequence: tap.sequence.clone(),
        };
        match AshaPipeline::start(config, outs, tap.stats.clone()) {
            Ok((pipeline, input)) => {
                tracing::info!(
                    "ASHA: hearing the A2DP stream's capture ({} Hz, {} channels) after {} ms",
                    format.sample_rate,
                    format.channels,
                    tap.started.elapsed().as_millis()
                );
                tap.running = Some((format, pipeline, input));
            }
            Err(e) => {
                tracing::error!("ASHA: encode thread: {e}");
                *guard = None;
                return;
            }
        }
    }
    if let Some((_, _, input)) = tap.running.as_mut() {
        f(input);
    }
}

/// The A2DP stream's capture: audio for the hearing aids too
pub(crate) fn tap_audio(data: &[u8], format: Format) {
    with_tap(format, |input| input.push(data));
}

pub(crate) fn tap_silence(frames: usize, format: Format) {
    with_tap(format, |input| input.push_silence(frames));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For the tests that use what is kept in files: one at a time
    static KEPT: Mutex<()> = Mutex::new(());

    #[test]
    fn hearing_aids_connected_to_are_known_after_a_restart() {
        let _one = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bc-asha-known-{}", std::process::id()));
        let path = dir.join("pairing").join(KNOWN_FILE);
        let _ = std::fs::remove_dir_all(&dir);
        load_known(&path);
        let advert = HearingAidAdvert { right: false, binaural: false, set: [0xC5, 0x94, 0x4B, 0xE4] };
        let saved = LeAddr { addr: [0x7E, 0x5A, 0x23, 0x4A, 0x8E, 0x3E], addr_type: LeAddr::RANDOM };
        remember_known(saved, advert);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "7E:5A:23:4A:8E:3E 1 L 0 c5944be4\n");
        // A restart: read back, and found by the saved address without a scan
        KNOWN.lock().unwrap().clear();
        load_known(&path);
        assert_eq!(remembered(saved.addr), Some((saved, advert)));
        // Lines that do not parse are left out
        assert_eq!(parse_known("7E:5A:23:4A:8E:3E 1 X 0 c5944be4"), None);
        assert_eq!(parse_known("7E:5A:23:4A:8E:3E 1 R 1 c594"), None);
        let right = parse_known("00:A2:D0:00:00:23 0 R 1 a2d00000").unwrap();
        assert_eq!(right.1, HearingAidAdvert { right: true, binaural: true, set: [0xA2, 0xD0, 0, 0] });

        // The volume it played at last (in the same test: the file's path
        // is shared state). Muted is not remembered.
        assert_eq!(saved_volume(saved.addr), None);
        remember_volume(saved.addr, -40);
        remember_volume(saved.addr, -128);
        save_volumes();
        assert_eq!(std::fs::read_to_string(dir.join("pairing").join(VOLUMES_FILE)).unwrap(), "7E:5A:23:4A:8E:3E -40\n");
        VOLUMES.lock().unwrap().clear();
        load_known(&path);
        assert_eq!(saved_volume(saved.addr), Some(-40));
        assert_eq!(parse_volume("7E:5A:23:4A:8E:3E -128"), None);
        assert_eq!(parse_volume("7E:5A:23:4A:8E:3E 5"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hearing_aids_are_remembered_by_address_with_what_they_advertise() {
        let advert = HearingAidAdvert { right: true, binaural: true, set: [0xA1, 0xB2, 0xC3, 0xD4] };
        let rpa = LeAddr { addr: [0x5A, 1, 2, 3, 4, 5], addr_type: LeAddr::RANDOM };
        let identity = LeAddr { addr: [0x00, 0xA2, 0xD0, 9, 9, 9], addr_type: LeAddr::PUBLIC };
        let seen = LeScanResult {
            addr: rpa,
            identity: Some(identity),
            connectable: true,
            hearing_aid: Some(advert),
            ..Default::default()
        };
        let away =
            LeScanResult { addr: LeAddr { addr: [0x5B, 1, 2, 3, 4, 5], ..rpa }, connectable: false, ..seen.clone() };
        remember_seen(&[seen, away]);
        assert_eq!(remembered(rpa.addr), Some((rpa, advert)));
        assert_eq!(remembered(identity.addr), Some((identity, advert)));
        // Not connectable: not a hearing aid to connect to
        assert_eq!(remembered([0x5B, 1, 2, 3, 4, 5]), None);
        // Only a random address with the top bits 01 is a resolvable private one
        assert!(is_resolvable_private(rpa));
        assert!(!is_resolvable_private(identity));
        assert!(!is_resolvable_private(LeAddr { addr: [0xC5, 1, 2, 3, 4, 5], addr_type: LeAddr::RANDOM }));
        assert!(!is_resolvable_private(LeAddr { addr: [0x5A, 1, 2, 3, 4, 5], addr_type: LeAddr::PUBLIC }));
    }

    fn aid(right: bool) -> HearingAid {
        HearingAid {
            device: LeDeviceId(0),
            right,
            binaural: true,
            hi_sync_id: [0; 8],
            identity: None,
            render_delay_ms: 0,
            psm: 0x80,
            control: 1,
            volume: None,
            status: None,
            asked: AskedLink::default(),
        }
    }

    #[test]
    fn a_link_shows_what_it_was_asked_for() {
        assert_eq!(AskedLink::default().to_string(), "CE 12(def), latency 10(def)");
        assert_eq!(AskedLink { ce: Some(12), latency: Some(0) }.to_string(), "CE 12, latency 0");
    }

    #[test]
    fn properties_are_read_as_the_hearing_aid_sends_them() {
        let mut v = vec![1, CAP_RIGHT | CAP_BINAURAL];
        v.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        v.extend_from_slice(&[1, 160, 0, 0, 0, 2, 0]);
        assert_eq!(parse_properties(&v), Some((true, true, [1, 2, 3, 4, 5, 6, 7, 8], 160, true)));
        v[1] = 0;
        v[15] = 0;
        assert_eq!(parse_properties(&v), Some((false, false, [1, 2, 3, 4, 5, 6, 7, 8], 160, false)));
        assert_eq!(parse_properties(&v[..16]), None);
    }

    #[test]
    fn a_pair_plays_stereo_and_one_hearing_aid_both_sides() {
        assert_eq!(channels(&[false, true], false), [AshaChannel::Left, AshaChannel::Right]);
        assert_eq!(channels(&[true], false), [AshaChannel::Mono]);
        assert_eq!(channels(&[true], true), [AshaChannel::Right]);
        assert_eq!(channels(&[false], true), [AshaChannel::Left]);
    }

    #[test]
    fn the_saved_one_of_a_pair_goes_before_the_other_one() {
        let saved = HearingAidAdvert { right: false, binaural: true, set: [1, 2, 3, 4] };
        let at = |last: u8, hearing_aid| LeScanResult {
            addr: LeAddr { addr: [0, 0, 0, 0, 0, last], addr_type: LeAddr::PUBLIC },
            connectable: true,
            hearing_aid,
            ..Default::default()
        };
        let address = [0, 0, 0, 0, 0, 1];
        let other = at(2, Some(HearingAidAdvert { right: true, ..saved }));
        let stranger = at(3, Some(HearingAidAdvert { right: true, set: [9; 4], ..saved }));
        let which = |results: &[LeScanResult]| which_side(results, address, saved);
        assert_eq!(which(std::slice::from_ref(&stranger)), None);
        assert_eq!(which(&[stranger, other.clone()]), Some(Side::Other(other.addr.addr)));
        assert_eq!(which(&[LeScanResult { connectable: false, ..other.clone() }]), None);
        // By its address, or by what it advertises at another one
        assert_eq!(which(&[other.clone(), at(1, None)]), Some(Side::Saved));
        assert_eq!(which(&[other, at(7, Some(saved))]), Some(Side::Saved));
    }

    #[test]
    fn a_pair_is_kept_with_the_addresses_of_its_bonds() {
        let at = |last: u8| asha_pairs::Side { addr: LeAddr { addr: [last; 6], addr_type: 0 }, private: last == 2 };
        let (left, right) = (aid(false), HearingAid { identity: Some(at(2)), ..aid(true) });
        let pair = asha_pairs::Pair { hi_sync_id: [0; 8], left: at(1), right: at(2) };
        assert_eq!(pair_of(&right, Some(at(1))), Some(pair));
        assert_eq!(pair_of(&HearingAid { identity: Some(at(1)), ..aid(false) }, Some(at(2))), Some(pair));
        assert_eq!(pair_of(&right, None), None);
        assert_eq!(pair_of(&left, Some(at(2))), None);
    }

    #[test]
    fn the_hearing_aid_beside_a_stream_follows_its_volume_after_a_restart() {
        let _one = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bc-asha-reference-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("pairing").join(KNOWN_FILE);
        let kept = path.with_file_name(REFERENCES_FILE);
        let restart = || {
            *FOLLOWING.lock().unwrap() = None;
            REFERENCES.lock().unwrap().clear();
            load_known(&path);
        };
        restart();
        let (first, second) = ([[1; 6], [7; 6]], [[2; 6], [7; 6]]);
        let mut f = Following { devices: first, setting: -20, at: None, level: None };
        // Nothing to keep until the A2DP device says its volume
        f.volume(-20, None);
        assert!(!kept.exists());
        f.volume(-20, Some(80));
        f.volume(-20, Some(40));
        Following { devices: second, setting: -60, at: None, level: None }.volume(-60, Some(30));
        let text = "01:01:01:01:01:01 07:07:07:07:07:07 -20 80\n02:02:02:02:02:02 07:07:07:07:07:07 -60 30\n";
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), text);

        restart();
        let mut f = Following::of(first);
        assert_eq!((f.setting, f.at, f.level), (-20, Some(80), None));
        assert_eq!(f.volume(-20, Some(40)), follow(-20, 80, 40));
        assert_eq!(Following::of(second).at, Some(30));
        // Chosen while no stream ran: it is for the volume of now
        restart();
        let mut f = Following::of(first);
        assert_eq!((f.volume(-50, Some(40)), f.at), (-50, Some(40)));
        restart();
        assert_eq!((Following::of(first).setting, Following::of(first).at), (-50, Some(40)));

        // Lines that make no sense are left out
        for line in
            ["", "01:01:01:01:01:01 -20 80", &text[..38], &text.replace("80", "128"), &text.replace("-20", "20")]
        {
            let line = line.lines().next().unwrap_or_default();
            assert_eq!(Reference::parse(line), None, "{line}");
        }
        *FOLLOWING.lock().unwrap() = None;
        REFERENCES.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forgotten_device_leaves_no_volume_behind() {
        let _one = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("bc-asha-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("pairing").join(KNOWN_FILE);
        load_known(&path);
        let (phones, aid, other) = ([1; 6], [7; 6], [8; 6]);
        for (address, volume) in [(aid, -40), (other, -50)] {
            remember_volume(address, volume);
        }
        save_volumes();
        for devices in [[phones, other], [phones, aid], [[2; 6], aid]] {
            Following { devices, setting: -20, at: None, level: None }.volume(-20, Some(80));
        }
        // What each file says of the devices, by the first octet of each
        let kept = || {
            let of = |name| std::fs::read_to_string(path.with_file_name(name)).unwrap();
            let first = |a: &str| a.starts_with(|c: char| c.is_ascii_digit()).then(|| a[1..2].to_string());
            let short = |text: String| -> Vec<String> {
                text.lines().map(|l| l.split(' ').filter(|f| f.contains(':')).filter_map(first).collect()).collect()
            };
            (short(of(VOLUMES_FILE)), short(of(REFERENCES_FILE)))
        };
        let expect = |volumes: &[&str], references: &[&str]| {
            assert_eq!(
                kept(),
                (volumes.iter().map(|s| s.to_string()).collect(), references.iter().map(|s| s.to_string()).collect())
            );
        };
        expect(&["7", "8"], &["18", "17", "27"]);
        // The other entry of the same address, and one never seen
        forget(aid, false);
        forget(phones, true);
        forget([9; 6], true);
        expect(&["7", "8"], &["18", "17", "27"]);
        forget(aid, true);
        expect(&["8"], &["18"]);
        assert_eq!((saved_volume(aid), Following::of([[2; 6], aid]).at), (None, None));
        forget(phones, false);
        expect(&["8"], &[]);
        forget(other, true);
        expect(&[], &[]);
        // Also after a restart
        load_known(&path);
        assert!(VOLUMES.lock().unwrap().is_empty() && REFERENCES.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_hearing_aid_beside_a_stream_follows_its_volume() {
        let _one = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        // Where the setting was made, off, and at the loudest
        assert_eq!([follow(-20, 64, 64), follow(-20, 64, 0), follow(-20, 64, 127)], [-20, -128, 0]);
        // Never the other way round, and quiet is not off
        let all: Vec<i8> = (0..=127).map(|level| follow(-20, 64, level)).collect();
        assert!(all.is_sorted() && all[1] > -128, "{all:?}");
        // Muted by its setting, and made at an end of the scale
        assert_eq!([follow(-128, 64, 127), follow(-20, 0, 127), follow(-20, 127, 127)], [-128, 0, -20]);

        let mut f = Following { devices: [[1; 6], [7; 6]], setting: -20, at: None, level: None };
        assert_eq!(f.volume(-20, None), -20, "the device does not say its volume");
        assert_eq!((f.volume(-20, Some(80)), f.at), (-20, Some(80)));
        assert_eq!(f.volume(-20, Some(0)), -128);
        assert_eq!(f.volume(-20, None), -128, "not back to loud when it says nothing");
        // A new setting is what is heard now
        assert_eq!((f.volume(-40, Some(30)), f.at), (-40, Some(30)));
        assert_eq!(f.volume(-40, Some(30)), -40);
        // The next stream goes on with it, one of other devices does not
        assert_eq!(Following::of([[1; 6], [7; 6]]), f);
        assert_eq!((Following::of([[1; 6], [8; 6]]).at, Following::of([[2; 6], [7; 6]]).at), (None, None));
    }

    #[test]
    fn the_other_side_of_a_pair_is_told_by_its_whole_id() {
        let left = aid(false);
        let wanted = left.other_side();
        assert_eq!(wanted.advert(), HearingAidAdvert { right: true, binaural: true, set: [0; 4] });
        assert!(wanted.is(&aid(true)) && !wanted.is(&left));
        // The part that is advertised is the same, the rest is not
        let stranger = HearingAid { hi_sync_id: [0, 0, 0, 0, 0, 0, 0, 1], ..aid(true) };
        assert!(!wanted.is(&stranger));
        assert!(!wanted.is(&HearingAid { binaural: false, ..aid(true) }));
    }
}
