//! ASHA (Audio Streaming for Hearing Aids): the audio channel of a hearing
//! aid, the volume of those that stream, and the role [`Asha`].
//!
//! A hearing aid has the ASHA GATT service (0xFDF0) and takes its audio on
//! an LE credit based channel, on the PSM its LE_PSM_OUT characteristic
//! names: one SDU per 20 ms, a sequence counter byte and 160 bytes of G.722
//! (16 kHz mono). A pair is two devices, one channel each. The GATT service
//! and the encoding are the caller's.
//!
//! One SDU at a time goes to the stack, the next one when it was sent. While
//! the hearing aid gives no credits the queue here fills and its oldest SDU
//! is dropped, so one that stalls never delays the audio.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bt_api::asha::{
    AshaOut, CE_LENGTH, INTERVAL_20_MS, LATENCY, SDU_BYTES, SUPERVISION_TIMEOUT, level_of_volume, volume_of_level,
};
use bt_api::{Asha, AshaLink, HearingAidAdvert, LeAddr, LeLinkParams};
use bt_stack::{ConnectionParams, LeChannelEvent, Operation};
use tracing::{debug, info, warn};

use super::super::core::{LeCtx, LeDone, LePoster};
use super::super::module::{LeGroupHooks, LeModule, LeModuleEntry, LeModuleSetup};
use super::super::{LeDeviceId, LeScanResult, RUN_TIMEOUT};
use crate::StackHost;
use crate::state::lock;

/// SDUs waiting for one hearing aid (80 ms); the oldest goes when full
const MAX_QUEUED: usize = 4;
/// Link layer PDUs that hold a whole audio SDU: 160 bytes of G.722, the
/// sequence counter, the SDU length (2) and the L2CAP header (4)
const DATA_LENGTH: u16 = 167;

/// What the encode thread and the LE Audio thread share of one channel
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
#[derive(Clone)]
struct AshaSink {
    key: u16,
    shared: Arc<Shared>,
    poster: LePoster,
}

impl AshaOut for AshaSink {
    fn push(&self, sdu: Vec<u8>) {
        {
            let mut frames = lock(&self.shared.frames);
            if frames.len() >= MAX_QUEUED {
                frames.pop_front();
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            }
            frames.push_back(sdu);
        }
        if !self.shared.kicked.swap(true, Ordering::AcqRel) {
            let key = self.key;
            self.poster.post(move |ctx| AshaModule::pump(ctx, key));
        }
    }
}

impl AshaLink for AshaSink {
    fn id(&self) -> u16 {
        self.key
    }

    fn out(&self) -> Box<dyn AshaOut> {
        Box::new(self.clone())
    }

    fn sent(&self) -> u64 {
        self.shared.sent.load(Ordering::Relaxed)
    }

    fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    fn end(&self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}

struct Channel {
    dev: LeDeviceId,
    /// [`Asha::asha_open`] waits for the channel
    opening: Option<LeDone>,
    open: bool,
    /// An SDU is going out
    busy: bool,
    shared: Arc<Shared>,
}

impl Channel {
    fn end(self) {
        self.shared.closed.store(true, Ordering::Release);
        if let Some(done) = self.opening {
            done(false);
        }
    }
}

pub struct AshaModule {
    poster: LePoster,
    /// By the number the stack knows them by
    channels: BTreeMap<u16, Channel>,
    last_key: u16,
    volume: Arc<VolumeState>,
}

/// The volume of the hearing aids that stream, for the volume slider and
/// VolumeSync (which use the AVRCP scale, 0 to 127)
struct VolumeState {
    /// The Volume characteristic of each hearing aid of the stream
    targets: Mutex<Vec<(LeDeviceId, u16)>>,
    /// The level set last, -1 while nothing streams
    level: AtomicI32,
    /// The hearing aids are at -128, and a new level waits for the unmute
    muted: AtomicBool,
}

impl VolumeState {
    /// Writes `volume` to each hearing aid of the stream
    fn write(&self, poster: &LePoster, volume: i8) {
        let targets = lock(&self.targets).clone();
        let value = volume.to_le_bytes();
        poster.post(move |ctx| {
            for (device, handle) in targets {
                if let Some(con) = ctx.device(device).filter(|d| d.connected()).map(|d| d.acl) {
                    ctx.io.gatt(con, 0, Operation::WriteCommand { value: handle, data: value.to_vec() });
                }
            }
        });
    }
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
        if lock(&self.volume.targets).is_empty() {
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
    fn pump(ctx: &mut LeCtx<'_>, key: u16) {
        let Some(ch) = ctx.module_mut::<AshaModule>().and_then(|m| m.channels.get_mut(&key)) else { return };
        ch.shared.kicked.store(false, Ordering::Release);
        if !ch.open || ch.busy {
            return;
        }
        let Some(frame) = lock(&ch.shared.frames).pop_front() else { return };
        ch.busy = true;
        ch.shared.sent.fetch_add(1, Ordering::Relaxed);
        ctx.io.send_on(key, frame);
    }

    pub(crate) fn on_channel(ctx: &mut LeCtx<'_>, event: &LeChannelEvent) {
        let Some(m) = ctx.module_mut::<AshaModule>() else { return };
        match event {
            LeChannelEvent::Opened { key, result: Err(why) } => {
                warn!("ASHA: the audio channel did not open ({why:?})");
                if let Some(ch) = m.channels.remove(key) {
                    ch.end();
                }
            }
            LeChannelEvent::Opened { key, result: Ok(mtu) } => {
                let Some(ch) = m.channels.get_mut(key) else { return };
                info!("ASHA: device {}: audio channel open (SDUs up to {mtu} bytes)", ch.dev);
                ch.open = usize::from(*mtu) >= SDU_BYTES;
                if !ch.open {
                    warn!("ASHA: device {}: the channel takes less than an audio SDU", ch.dev);
                }
                let open = ch.open;
                if let Some(done) = ch.opening.take() {
                    done(open);
                }
            }
            LeChannelEvent::Sent { key } => {
                if let Some(ch) = m.channels.get_mut(key) {
                    ch.busy = false;
                }
                AshaModule::pump(ctx, *key);
            }
            LeChannelEvent::Closed { key } => {
                if let Some(ch) = m.channels.remove(key) {
                    info!("ASHA: device {}: audio channel closed", ch.dev);
                    ch.end();
                }
            }
        }
    }

    fn drop_channels(&mut self, of: Option<LeDeviceId>) {
        let (gone, kept) =
            std::mem::take(&mut self.channels).into_iter().partition(|(_, ch)| of.is_none_or(|d| ch.dev == d));
        self.channels = kept;
        gone.into_values().for_each(Channel::end);
    }

    fn free_key(&mut self) -> u16 {
        loop {
            self.last_key = self.last_key.wrapping_add(1).max(1);
            if !self.channels.contains_key(&self.last_key) {
                return self.last_key;
            }
        }
    }
}

impl LeModule for AshaModule {
    fn name(&self) -> &'static str {
        "ASHA"
    }

    fn on_disconnected(&mut self, _ctx: &mut LeCtx<'_>, dev: LeDeviceId, _reason: u8) {
        self.drop_channels(Some(dev));
    }

    fn on_stack_deinit(&mut self) {
        self.drop_channels(None);
        lock(&self.volume.targets).clear();
        self.volume.level.store(-1, Ordering::Release);
        self.volume.muted.store(false, Ordering::Release);
    }
}

pub fn create(setup: &mut LeModuleSetup) -> LeModuleEntry {
    let volume =
        Arc::new(VolumeState { targets: Mutex::default(), level: AtomicI32::new(-1), muted: AtomicBool::new(false) });
    LeModuleEntry {
        module: Box::new(AshaModule {
            poster: setup.poster.clone(),
            channels: BTreeMap::new(),
            last_key: 0,
            volume: volume.clone(),
        }),
        hooks: Some(Arc::new(AshaHooks { volume, poster: setup.poster.clone() })),
    }
}

impl Asha for StackHost {
    fn asha_ready(&self) -> bool {
        self.asha && self.le_works()
    }

    fn le_find_hearing_aid(
        &self,
        addr: [u8; 6],
        advert: Option<HearingAidAdvert>,
        timeout: Duration,
    ) -> Option<LeScanResult> {
        self.find_hearing_aid(addr, advert, timeout)
    }

    fn le_connect_hearing_aid(
        &self,
        addr: LeAddr,
        name: &str,
        within: Duration,
        timeout: Duration,
        link: LeLinkParams,
    ) -> Result<LeDeviceId, (String, u8)> {
        self.connect_hearing_aid(addr, name, within, timeout, link)
    }

    fn asha_prepare_link(&self, device: LeDeviceId) -> bool {
        let Some(handle) = self.devices.handle(device) else { return false };
        // Set in Developer > Debug, for the next connection
        let event_length = bt_api::tuning::asha_ce().unwrap_or(CE_LENGTH);
        let latency = bt_api::tuning::asha_latency().unwrap_or(LATENCY);
        let params = ConnectionParams {
            interval_min: INTERVAL_20_MS,
            interval_max: INTERVAL_20_MS,
            latency,
            timeout: SUPERVISION_TIMEOUT,
        };
        // A controller without the 2M PHY refuses it: the stream then runs
        // on 1M, which carries it too
        self.stack.le_prepare_stream(handle, params, event_length, DATA_LENGTH);
        info!("ASHA: device {device}: asked interval 20 ms, latency {latency}, CE {event_length} (×0.625 ms)");
        debug!("ASHA: device {device}: 2M PHY and data length {DATA_LENGTH} asked for");
        true
    }

    fn asha_link_interval(&self, device: LeDeviceId) -> Option<u16> {
        bt_api::LeCentral::le_link_interval(self, device)
    }

    fn asha_volume_targets(&self, targets: Vec<(LeDeviceId, u16)>, volume: i8) {
        self.le_run(RUN_TIMEOUT, move |ctx| {
            let Some(m) = ctx.module_mut::<AshaModule>() else { return };
            let level = if targets.is_empty() { -1 } else { i32::from(level_of_volume(volume)) };
            *lock(&m.volume.targets) = targets;
            m.volume.level.store(level, Ordering::Release);
            m.volume.muted.store(false, Ordering::Release);
        });
    }

    fn asha_mute(&self, muted: bool) {
        self.le_run(RUN_TIMEOUT, move |ctx| {
            let Some(m) = ctx.module_mut::<AshaModule>() else { return };
            let Ok(level) = u8::try_from(m.volume.level.load(Ordering::Acquire)) else { return };
            if m.volume.muted.swap(muted, Ordering::AcqRel) != muted {
                m.volume.write(&m.poster, if muted { -128 } else { volume_of_level(level) });
            }
        });
    }

    fn asha_open(&self, device: LeDeviceId, psm: u16, timeout: Duration) -> Result<Arc<dyn AshaLink>, String> {
        let shared = Arc::new(Shared::default());
        let asked = Arc::new(Mutex::new(None::<Result<AshaSink, &str>>));
        let (out, s) = (asked.clone(), shared.clone());
        let ok = self.le_call(timeout, move |ctx, done| {
            let Some(con) = ctx.device(device).filter(|d| d.connected()).map(|d| d.acl) else {
                *lock(&out) = Some(Err("not connected"));
                return done(false);
            };
            let Some(m) = ctx.module_mut::<AshaModule>() else {
                *lock(&out) = Some(Err("ASHA is not running"));
                return done(false);
            };
            let key = m.free_key();
            *lock(&out) = Some(Ok(AshaSink { key, shared: s.clone(), poster: m.poster.clone() }));
            m.channels.insert(key, Channel { dev: device, opening: Some(done), open: false, busy: false, shared: s });
            ctx.io.open_channel(key, con, psm);
        });
        let asked = lock(&asked).take();
        match (ok, asked) {
            (true, Some(Ok(sink))) => Ok(Arc::new(sink)),
            (_, Some(Err(e))) => Err(e.into()),
            (_, Some(Ok(sink))) => {
                self.asha_close(&sink);
                Err("the hearing aid did not open the audio channel".into())
            }
            (_, None) => Err("no answer (timeout)".into()),
        }
    }

    fn asha_close(&self, link: &dyn AshaLink) {
        let key = link.id();
        link.end();
        self.le_run(RUN_TIMEOUT, move |ctx| {
            let Some(m) = ctx.module_mut::<AshaModule>() else { return };
            let Some(open) = m.channels.get(&key).map(|c| c.open) else { return };
            // The stack tells nothing about one that had not opened yet
            if !open {
                m.channels.remove(&key);
            }
            debug!("ASHA: closing channel {key}");
            ctx.io.close_channel(key);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink() -> AshaSink {
        AshaSink { key: 1, shared: Arc::default(), poster: LePoster::detached() }
    }

    #[test]
    fn the_oldest_sdu_is_dropped_when_the_queue_is_full() {
        let s = sink();
        for n in 0..(MAX_QUEUED as u8 + 2) {
            s.push(vec![n; SDU_BYTES]);
        }
        assert_eq!(s.dropped(), 2);
        let frames = lock(&s.shared.frames);
        assert_eq!((frames.len(), frames.front().unwrap()[0]), (MAX_QUEUED, 2));
    }

    #[test]
    fn a_link_that_ends_ends_its_channels() {
        let volume = VolumeState { targets: Mutex::default(), level: AtomicI32::new(-1), muted: AtomicBool::default() };
        let mut m = AshaModule {
            poster: LePoster::detached(),
            channels: BTreeMap::new(),
            last_key: u16::MAX,
            volume: Arc::new(volume),
        };
        let told = Arc::new(AtomicBool::new(true));
        let shared: Vec<Arc<Shared>> = (0..2).map(|_| Arc::default()).collect();
        for (n, s) in shared.iter().enumerate() {
            let t = told.clone();
            let opening: Option<LeDone> = Some(Box::new(move |ok| t.store(ok, Ordering::Release)));
            let key = m.free_key();
            assert_eq!(key, n as u16 + 1);
            let dev = LeDeviceId(n as u32);
            m.channels.insert(key, Channel { dev, opening, open: false, busy: false, shared: s.clone() });
        }
        m.drop_channels(Some(LeDeviceId(0)));
        assert!(shared[0].closed.load(Ordering::Acquire) && !shared[1].closed.load(Ordering::Acquire));
        assert!(!told.load(Ordering::Acquire) && m.channels.len() == 1);
        m.drop_channels(None);
        assert!(shared[1].closed.load(Ordering::Acquire) && m.channels.is_empty());
    }
}
