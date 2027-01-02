//! ASHA (Audio Streaming for Hearing Aids), proof of concept: the audio
//! channel of a hearing aid.
//!
//! A hearing aid has the ASHA GATT service (0xFDF0) and takes its audio on
//! an LE credit based L2CAP channel, on the PSM its LE_PSM_OUT
//! characteristic names: one SDU per 20 ms, a sequence counter byte and 160
//! bytes of G.722 (16 kHz mono). A pair is two devices, one channel each.
//!
//! This module keeps the channels. The GATT side (ReadOnlyProperties, the
//! PSM, AudioControlPoint, AudioStatus, Volume) is done by the caller with
//! the worker API ([`BtHost::le_read`], `le_write`, `le_watch`), as is the
//! G.722 encoding (pipeline's ASHA encode thread):
//!
//! encode thread --[`AshaSink::push`] (a short queue per hearing aid)-->
//! BTstack thread: one SDU at a time per channel, the next one when
//! L2CAP_EVENT_PACKET_SENT came. BTstack waits for the hearing aid's
//! credits; while it does, the queue fills and its oldest SDU is dropped,
//! so a hearing aid that stalls never delays the audio.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bt_api::asha::AshaLink;
pub use bt_api::asha::{
    CE_LENGTH, INTERVAL_20_MS, LATENCY, SDU_BYTES, SUPERVISION_TIMEOUT, UUID_AUDIO_CONTROL_POINT, UUID_AUDIO_STATUS,
    UUID_LE_PSM_OUT, UUID_READ_ONLY_PROPERTIES, UUID_SERVICE_ASHA, UUID_VOLUME, level_of_volume, volume_of_level,
};
use btstack_sys::events::{cbm_channel_opened, l2cap_channel_closed, l2cap_packet_sent};
use tracing::{debug, info, warn};

use super::super::core::{LeCtx, LeDone, LePoster};
use super::super::module::{LeGroupHooks, LeModule, LeModuleEntry, LeModuleSetup};
use super::super::{HearingAidAdvert, LeDeviceId, LeScanResult};
use crate::BtHost;

/// SDUs waiting for one hearing aid (80 ms); the oldest goes when full
const MAX_QUEUED: usize = 4;
// CE_LENGTH (the per-link connection event length) is bt_api::asha::CE_LENGTH;
// with a pair, two aids share one 20 ms interval, so a serviced link drains
// the SDUs that queued while it waited (MAX_QUEUED). The Developer > Debug
// knob can raise the window to try that; the measurements showed no change.
/// Link layer PDUs that hold a whole audio SDU: 160 bytes of G.722, the
/// sequence counter, the SDU length (2) and the L2CAP header (4)
const DATA_LENGTH: u8 = 167;
/// The connection update is asked for again this often while BTstack is
/// busy with another command, this many times
const UPDATE_RETRY_MS: u32 = 20;
const UPDATE_TRIES: u32 = 50;
/// A volume the link has no room for is written again after this, so often
const VOLUME_RETRY_MS: u32 = 10;
const VOLUME_TRIES: u32 = 100;

/// What the encode thread and the BTstack thread share of one channel
#[derive(Default)]
struct Shared {
    frames: Mutex<VecDeque<Vec<u8>>>,
    /// A pump is posted and has not run yet
    kicked: AtomicBool,
    sent: AtomicU64,
    dropped: AtomicU64,
    closed: AtomicBool,
}

/// Where the encode thread puts the SDUs of one hearing aid
/// ([`BtHost::asha_open`])
#[derive(Clone)]
pub struct AshaSink {
    cid: u16,
    shared: Arc<Shared>,
    poster: LePoster,
}

impl AshaSink {
    /// One SDU ([`SDU_BYTES`]); the oldest one waiting is dropped when the
    /// hearing aid does not keep up
    pub fn push(&self, sdu: Vec<u8>) {
        {
            let mut frames = self.shared.frames.lock().unwrap_or_else(|e| e.into_inner());
            if frames.len() >= MAX_QUEUED {
                frames.pop_front();
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            }
            frames.push_back(sdu);
        }
        if !self.shared.kicked.swap(true, Ordering::AcqRel) {
            let cid = self.cid;
            self.poster.post(move |ctx| AshaModule::pump(ctx, cid));
        }
    }

    /// SDUs handed to the link
    pub fn sent(&self) -> u64 {
        self.shared.sent.load(Ordering::Relaxed)
    }

    /// SDUs dropped because the hearing aid did not keep up
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// The channel or its link is gone
    pub fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }
}

impl media_queue::AshaOut for AshaSink {
    fn push(&self, sdu: Vec<u8>) {
        AshaSink::push(self, sdu);
    }
}

impl AshaLink for AshaSink {
    fn id(&self) -> u16 {
        self.cid
    }

    fn out(&self) -> Box<dyn media_queue::AshaOut> {
        Box::new(self.clone())
    }

    fn sent(&self) -> u64 {
        AshaSink::sent(self)
    }

    fn dropped(&self) -> u64 {
        AshaSink::dropped(self)
    }

    fn closed(&self) -> bool {
        AshaSink::closed(self)
    }

    fn end(&self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}

struct Channel {
    dev: LeDeviceId,
    /// [`BtHost::asha_open`] waits for the channel
    opening: Option<LeDone>,
    open: bool,
    /// An SDU is going out (until L2CAP_EVENT_PACKET_SENT)
    busy: bool,
    shared: Arc<Shared>,
}

pub struct AshaModule {
    poster: LePoster,
    /// By local cid
    channels: BTreeMap<u16, Channel>,
    volume: Arc<VolumeState>,
}

/// The volume of the hearing aids that stream, for the volume slider and
/// VolumeSync (which use the AVRCP scale, 0 to 127)
#[derive(Default)]
struct VolumeState {
    /// The Volume characteristic of each hearing aid of the stream
    targets: Mutex<Vec<(LeDeviceId, u16)>>,
    /// The level set last, -1 while nothing streams
    level: std::sync::atomic::AtomicI32,
    /// Muted ([`BtHost::asha_mute`]): the hearing aids are at -128, and a
    /// new level waits for the unmute
    muted: std::sync::atomic::AtomicBool,
    /// Counts the volumes written: one that still waits for the link gives
    /// way to a newer one
    writes: Arc<AtomicU32>,
}

impl VolumeState {
    /// Writes `volume` to each hearing aid of the stream
    fn write(&self, poster: &LePoster, volume: i8) {
        let targets = self.targets.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let writes = self.writes.clone();
        let number = writes.fetch_add(1, Ordering::AcqRel) + 1;
        poster.post(move |ctx| {
            for target in targets {
                write_volume(ctx, target, volume, (writes.clone(), number), VOLUME_TRIES);
            }
        });
    }
}

/// Writes the volume of one hearing aid, again a little later while the
/// link takes no packet: the audio may fill the adapter's buffers
fn write_volume(
    ctx: &mut LeCtx<'_>,
    target: (LeDeviceId, u16),
    volume: i8,
    (writes, number): (Arc<AtomicU32>, u32),
    tries: u32,
) {
    let (device, handle) = target;
    if writes.load(Ordering::Acquire) != number {
        return;
    }
    let Some(con) = ctx.device(device).filter(|d| d.connected()).map(|d| d.acl) else { return };
    match ctx.stack().gatt_write_without_response(con, handle, &[volume as u8]) {
        0 => {}
        btstack_sys::consts::GATT_CLIENT_BUSY if tries > 1 => {
            let again = move |ctx: &mut LeCtx<'_>| write_volume(ctx, target, volume, (writes, number), tries - 1);
            ctx.run_after(VOLUME_RETRY_MS, Box::new(again));
        }
        status => warn!("ASHA: device {device}: volume not written (0x{status:02x})"),
    }
}

/// The ASHA service data of an advertising report: version, capabilities,
/// the first four bytes of the HiSyncId
fn advert(ad: &[u8]) -> Option<HearingAidAdvert> {
    let mut rest = ad;
    while let [len, tail @ ..] = rest {
        let len = usize::from(*len);
        if len == 0 || tail.len() < len {
            return None;
        }
        if let [0x16, 0xF0, 0xFD, _version, caps, set @ ..] = &tail[..len]
            && let Some(set) = set.get(..4)
        {
            return Some(HearingAidAdvert {
                right: caps & 0x01 != 0,
                binaural: caps & 0x02 != 0,
                set: set.try_into().ok()?,
            });
        }
        rest = &tail[len..];
    }
    None
}

struct AshaHooks {
    volume: Arc<VolumeState>,
    poster: LePoster,
}

impl LeGroupHooks for AshaHooks {
    fn name(&self) -> &'static str {
        "ASHA"
    }

    fn remote_volume(&self) -> Option<u8> {
        u8::try_from(self.volume.level.load(Ordering::Acquire)).ok()
    }

    fn request_volume(&self, level: u8) -> bool {
        if self.volume.targets.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            return false;
        }
        let level = level.min(127);
        self.volume.level.store(i32::from(level), Ordering::Release);
        if !self.volume.muted.load(Ordering::Acquire) {
            self.volume.write(&self.poster, volume_of_level(level));
        }
        true
    }
}

impl AshaModule {
    /// Sends the next waiting SDU of the channel, if none is going out
    fn pump(ctx: &mut LeCtx<'_>, cid: u16) {
        let Some(m) = ctx.module_mut::<AshaModule>() else { return };
        let Some(ch) = m.channels.get_mut(&cid) else { return };
        ch.shared.kicked.store(false, Ordering::Release);
        if !ch.open || ch.busy {
            return;
        }
        let Some(frame) = ch.shared.frames.lock().unwrap_or_else(|e| e.into_inner()).pop_front() else { return };
        ch.busy = true;
        let shared = ch.shared.clone();
        let status = ctx.stack().cbm_send(cid, &frame);
        if status == 0 {
            shared.sent.fetch_add(1, Ordering::Relaxed);
            return;
        }
        debug!("ASHA: sending on channel 0x{cid:04x} failed (0x{status:02x})");
        shared.dropped.fetch_add(1, Ordering::Relaxed);
        if let Some(ch) = ctx.module_mut::<AshaModule>().and_then(|m| m.channels.get_mut(&cid)) {
            ch.busy = false;
        }
    }

    /// The channels' events ([`btstack_sys::Source::L2capCbm`])
    pub(crate) fn on_packet(ctx: &mut LeCtx<'_>, packet: &[u8]) {
        if let Some(opened) = cbm_channel_opened(packet) {
            let Some(m) = ctx.module_mut::<AshaModule>() else { return };
            let cid = opened.local_cid;
            if opened.status != 0 {
                warn!("ASHA: the audio channel did not open (0x{:02x})", opened.status);
                if let Some(ch) = m.channels.remove(&cid) {
                    ch.shared.closed.store(true, Ordering::Release);
                    if let Some(done) = ch.opening {
                        done(false);
                    }
                }
                return;
            }
            let Some(ch) = m.channels.get_mut(&cid) else { return };
            info!("ASHA: device {}: audio channel open (SDUs up to {} bytes)", ch.dev, opened.remote_mtu);
            ch.open = opened.remote_mtu as usize >= SDU_BYTES;
            if !ch.open {
                warn!("ASHA: device {}: the channel takes less than an audio SDU", ch.dev);
            }
            let open = ch.open;
            if let Some(done) = ch.opening.take() {
                done(open);
            }
        } else if let Some(cid) = l2cap_packet_sent(packet) {
            if let Some(ch) = ctx.module_mut::<AshaModule>().and_then(|m| m.channels.get_mut(&cid)) {
                ch.busy = false;
            }
            AshaModule::pump(ctx, cid);
        } else if let Some(cid) = l2cap_channel_closed(packet)
            && let Some(ch) = ctx.module_mut::<AshaModule>().and_then(|m| m.channels.remove(&cid))
        {
            info!("ASHA: device {}: audio channel closed", ch.dev);
            ch.shared.closed.store(true, Ordering::Release);
            if let Some(done) = ch.opening {
                done(false);
            }
        }
    }

    fn drop_channels(&mut self, of: Option<LeDeviceId>) {
        let cids: Vec<u16> =
            self.channels.iter().filter(|(_, ch)| of.is_none_or(|d| ch.dev == d)).map(|(cid, _)| *cid).collect();
        for cid in cids {
            if let Some(ch) = self.channels.remove(&cid) {
                ch.shared.closed.store(true, Ordering::Release);
                if let Some(done) = ch.opening {
                    done(false);
                }
            }
        }
    }
}

impl LeModule for AshaModule {
    fn name(&self) -> &'static str {
        "ASHA"
    }

    fn on_scan_result(&mut self, _ctx: &mut LeCtx<'_>, result: &mut LeScanResult, ad: &[u8]) {
        if let Some(found) = advert(ad) {
            result.hearing_aid = Some(found);
        }
    }

    fn on_disconnected(&mut self, _ctx: &mut LeCtx<'_>, dev: LeDeviceId, _reason: u8) {
        self.drop_channels(Some(dev));
    }

    fn on_stack_deinit(&mut self) {
        self.drop_channels(None);
        self.volume.targets.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.volume.level.store(-1, Ordering::Release);
        self.volume.muted.store(false, Ordering::Release);
    }
}

/// Asks for the connection parameters ASHA streams with, again a little
/// later while BTstack is busy with another command
fn update_connection(ctx: &mut LeCtx<'_>, device: LeDeviceId, con: u16, tries: u32) {
    if ctx.device_on(device, con).is_none() {
        return;
    }
    // Developer > Debug may override the connection-event length and the
    // peripheral latency to help a weak controller schedule two hearing-aid
    // links; unset falls back to the defaults
    let ce = bt_api::tuning::asha_ce().unwrap_or(CE_LENGTH);
    let latency = bt_api::tuning::asha_latency().unwrap_or(LATENCY);
    let status = ctx.stack().le_update_connection(con, INTERVAL_20_MS, latency, SUPERVISION_TIMEOUT, ce);
    match status {
        0 => info!(
            "ASHA: device {device} (handle 0x{con:04x}): asked interval 20 ms, latency {latency}, CE {ce} (×0.625 ms)"
        ),
        btstack_sys::consts::BTSTACK_ACL_BUFFERS_FULL if tries > 1 => {
            ctx.run_after(UPDATE_RETRY_MS, Box::new(move |ctx| update_connection(ctx, device, con, tries - 1)));
        }
        _ => warn!("ASHA: device {device}: the connection update was not sent (0x{status:02x})"),
    }
}

pub fn create(setup: &mut LeModuleSetup) -> LeModuleEntry {
    let volume = Arc::new(VolumeState::default());
    volume.level.store(-1, Ordering::Release);
    LeModuleEntry {
        module: Box::new(AshaModule {
            poster: setup.poster.clone(),
            channels: BTreeMap::new(),
            volume: volume.clone(),
        }),
        hooks: Some(Arc::new(AshaHooks { volume, poster: setup.poster.clone() })),
    }
}

impl BtHost {
    /// Sets the link of a connected hearing aid up as Android does once it
    /// is connected: the 20 ms connection interval, the 2M PHY and link
    /// layer PDUs long enough for an audio SDU. The link changes in the
    /// background ([`BtHost::asha_link_interval`] tells when the interval
    /// is there). False: not connected.
    pub fn asha_prepare_link(&self, device: LeDeviceId) -> bool {
        self.le_run(Duration::from_secs(3), move |ctx| {
            let Some(con) = ctx.device(device).filter(|d| d.connected()).map(|d| d.acl) else { return false };
            update_connection(ctx, device, con, UPDATE_TRIES);
            // A controller without the 2M PHY refuses the command: the
            // stream then runs on 1M, which carries it too
            let phy = ctx.stack().le_prefer_2m_phy(con);
            let length = ctx.stack().le_set_data_length(con, DATA_LENGTH);
            debug!("ASHA: device {device}: 2M PHY asked for (0x{phy:02x}), data length {DATA_LENGTH} (0x{length:02x})");
            true
        })
        .unwrap_or(false)
    }

    /// The connection interval of a connected hearing aid's link, in 1.25 ms
    /// units ([`INTERVAL_20_MS`] once the update of
    /// [`BtHost::asha_prepare_link`] took place)
    pub fn asha_link_interval(&self, device: LeDeviceId) -> Option<u16> {
        self.le_run(Duration::from_secs(3), move |ctx| {
            let con = ctx.device(device).filter(|d| d.connected()).map(|d| d.acl)?;
            ctx.stack().le_connection_interval(con)
        })
        .flatten()
    }

    /// The hearing aids of the stream that starts, each with the handle of
    /// its Volume characteristic, and the volume they start with: from now
    /// on [`BtHost::le_remote_volume`] / [`BtHost::le_request_volume`] are
    /// theirs. Empty: the stream ended.
    pub fn asha_volume_targets(&self, targets: Vec<(LeDeviceId, u16)>, volume: i8) {
        self.le_run(Duration::from_secs(3), move |ctx| {
            let Some(m) = ctx.module_mut::<AshaModule>() else { return };
            let level = if targets.is_empty() { -1 } else { i32::from(level_of_volume(volume)) };
            *m.volume.targets.lock().unwrap_or_else(|e| e.into_inner()) = targets;
            m.volume.level.store(level, Ordering::Release);
            m.volume.muted.store(false, Ordering::Release);
        });
    }

    /// Mutes the hearing aids of the stream (Windows' mute), or gives them
    /// their volume back. The volume level stays what it was.
    pub fn asha_mute(&self, muted: bool) {
        self.le_run(Duration::from_secs(3), move |ctx| {
            let Some(m) = ctx.module_mut::<AshaModule>() else { return };
            let Ok(level) = u8::try_from(m.volume.level.load(Ordering::Acquire)) else { return };
            if m.volume.muted.swap(muted, Ordering::AcqRel) != muted {
                m.volume.write(&m.poster, if muted { -128 } else { volume_of_level(level) });
            }
        });
    }

    /// Opens the audio channel of a connected hearing aid on `psm` (its
    /// LE_PSM_OUT). Err: why, for the log.
    pub fn asha_open(&self, device: LeDeviceId, psm: u16, timeout: Duration) -> Result<Arc<dyn AshaLink>, String> {
        let out = Arc::new(Mutex::new(None::<Result<AshaSink, String>>));
        let o = out.clone();
        let ok = self.le_call(timeout, move |ctx, done| {
            let set = |r| *o.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            let Some(con) = ctx.device(device).filter(|d| d.connected()).map(|d| d.acl) else {
                set(Err("not connected".into()));
                return done(false);
            };
            let cid = match ctx.stack().cbm_connect(con, psm) {
                Ok(cid) => cid,
                Err(status) => {
                    set(Err(format!("the audio channel could not be opened (0x{status:02x})")));
                    return done(false);
                }
            };
            let Some(m) = ctx.module_mut::<AshaModule>() else {
                set(Err("ASHA is not running".into()));
                return done(false);
            };
            let shared = Arc::new(Shared::default());
            set(Ok(AshaSink { cid, shared: shared.clone(), poster: m.poster.clone() }));
            m.channels.insert(cid, Channel { dev: device, opening: Some(done), open: false, busy: false, shared });
        });
        let result = out.lock().unwrap_or_else(|e| e.into_inner()).take();
        match (ok, result) {
            (true, Some(Ok(sink))) => Ok(Arc::new(sink)),
            (_, Some(Err(e))) => Err(e),
            (_, Some(Ok(sink))) => {
                self.asha_close(&sink);
                Err("the hearing aid did not open the audio channel".into())
            }
            (_, None) => Err("no answer (timeout)".into()),
        }
    }

    /// Closes an audio channel; SDUs still waiting are dropped
    pub fn asha_close(&self, link: &dyn AshaLink) {
        let cid = link.id();
        link.end();
        self.le_run(Duration::from_secs(3), move |ctx| {
            let known = ctx.module_mut::<AshaModule>().is_some_and(|m| m.channels.contains_key(&cid));
            if known {
                let status = ctx.stack().cbm_disconnect(cid);
                debug!("ASHA: closing channel 0x{cid:04x}: 0x{status:02x}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink() -> AshaSink {
        AshaSink { cid: 0x40, shared: Arc::new(Shared::default()), poster: LePoster::detached() }
    }

    #[test]
    fn the_volume_scales_cover_each_other() {
        assert_eq!((volume_of_level(0), volume_of_level(1), volume_of_level(127)), (-128, -127, 0));
        assert_eq!((level_of_volume(-128), level_of_volume(-127), level_of_volume(0)), (0, 1, 127));
        for level in 0..=127u8 {
            assert_eq!(level_of_volume(volume_of_level(level)), level, "level {level}");
        }
        assert!(volume_of_level(200) == 0, "levels above 127 are the loudest");
    }

    #[test]
    fn a_hearing_aid_is_known_by_its_service_data() {
        // Flags, the ASHA service data (version 1, right of a pair), a name
        let ad = [2, 0x01, 0x06, 9, 0x16, 0xF0, 0xFD, 1, 0x03, 0xA2, 0xD0, 0, 1, 3, 0x09, b'B', b'C'];
        assert_eq!(advert(&ad), Some(HearingAidAdvert { right: true, binaural: true, set: [0xA2, 0xD0, 0, 1] }));
        // Another service's data, a cut structure, nothing
        assert_eq!(advert(&[5, 0x16, 0x4E, 0x18, 1, 2]), None);
        assert_eq!(advert(&[9, 0x16, 0xF0, 0xFD, 1]), None);
        assert_eq!(advert(&[]), None);
        // Too short for the HiSyncId
        assert_eq!(advert(&[6, 0x16, 0xF0, 0xFD, 1, 0, 9]), None);
    }

    #[test]
    fn uuids_are_in_printed_order() {
        assert_eq!(UUID_LE_PSM_OUT[..4], [0x2d, 0x41, 0x03, 0x39]);
        assert_eq!(UUID_LE_PSM_OUT[12..], [0x1d, 0xf8, 0xcc, 0x1a]);
    }

    #[test]
    fn the_oldest_sdu_is_dropped_when_the_queue_is_full() {
        let s = sink();
        for n in 0..(MAX_QUEUED as u8 + 2) {
            s.push(vec![n; SDU_BYTES]);
        }
        assert_eq!(s.dropped(), 2);
        let frames = s.shared.frames.lock().unwrap();
        assert_eq!(frames.len(), MAX_QUEUED);
        assert_eq!(frames.front().unwrap()[0], 2);
    }

    #[test]
    fn one_pump_is_posted_for_many_pushes() {
        let s = sink();
        s.push(vec![0; SDU_BYTES]);
        assert!(s.shared.kicked.load(Ordering::Acquire));
        s.push(vec![1; SDU_BYTES]);
        assert_eq!(s.sent(), 0);
        assert!(!s.closed());
    }
}
