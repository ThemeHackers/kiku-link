//! LE Audio for the core: the roles `LeUnicast`, `Auracast` and `LeSinkTool`. Each call
//! has the LE Audio thread do its part and waits for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bt_api::{Auracast, LeReconfigureError, LeSinkSetup, LeSinkShared, LeSinkTool, LeUnicast};
use le_audio::broadcast::{BroadcastConfig, BroadcastGroup};
use le_audio::plan::StreamPlan;
use le_audio::sdu_queue::{SduQueue, SduSet};
use media_queue::LeSduSink;

use super::core::{LeCtx, LeDone, LeShared};
use super::iso_recv::{LeRxHandle, LeRxStats, LeRxStream, RX_RING_SDUS};
use super::iso_send::{cis_prefill_base, queue_depth};
use super::modules::{bap_sink, mcp};
use super::{LeDeviceId, LeStreamRequest, LeStreamStarted, LeStreamStats, LeStreamStatus};
use crate::StackHost;

/// For the thread to answer
pub(crate) const RUN_TIMEOUT: Duration = Duration::from_secs(3);
/// For a stream or broadcast to be set up
const START_TIMEOUT: Duration = Duration::from_secs(45);
const STOP_TIMEOUT: Duration = Duration::from_secs(8);
/// A cancel is noticed this fast
const POLL: Duration = Duration::from_millis(50);

impl StackHost {
    fn le_running(&self) -> Option<&LeShared> {
        if !bt_api::LeCentral::le_ready(self) {
            return None;
        }
        self.profiles.as_ref().map(|p| p.shared.as_ref())
    }

    /// Runs `f` on the LE Audio thread and waits for its result; None if it
    /// was not done within `timeout` (it may still run later)
    pub(crate) fn le_run<R: Send + 'static>(
        &self,
        timeout: Duration,
        f: impl FnOnce(&mut LeCtx<'_>) -> R + Send + 'static,
    ) -> Option<R> {
        let (reply, result) = mpsc::channel();
        self.profiles.as_ref()?.poster.post(move |ctx| {
            let _ = reply.send(f(ctx));
        });
        result.recv_timeout(timeout).ok()
    }

    /// Runs `f` on the LE Audio thread; it calls `done(ok)` when finished,
    /// maybe later from a GATT / timer callback. Waits up to `timeout` or
    /// until cancelled; false on timeout / cancel / done(false).
    pub(crate) fn le_call(&self, timeout: Duration, f: impl FnOnce(&mut LeCtx<'_>, LeDone) + Send + 'static) -> bool {
        self.le_wait_done(timeout, true, f)
    }

    /// [`StackHost::le_call`] with or without the cancel, which does not end
    /// what a stop waits for
    fn le_wait_done(
        &self,
        timeout: Duration,
        cancellable: bool,
        f: impl FnOnce(&mut LeCtx<'_>, LeDone) + Send + 'static,
    ) -> bool {
        let Some(profiles) = &self.profiles else { return false };
        let (reply, result) = mpsc::channel();
        let done: LeDone = Box::new(move |ok| {
            let _ = reply.send(ok);
        });
        profiles.poster.post(move |ctx| f(ctx, done));
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match result.recv_timeout(left.min(POLL)) {
                Ok(ok) => return ok,
                // Dropped: the thread ended
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) if left.is_zero() => {
                    tracing::debug!("LE Audio: no completion within {} ms", timeout.as_millis());
                    return false;
                }
                Err(RecvTimeoutError::Timeout) if cancellable && self.canceller.is_cancelled() => {
                    tracing::debug!("LE Audio: wait cancelled");
                    return false;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// What [`StackHost::le_wait_done`] gave as the reason, or why it ended
    fn le_why(&self, why: &Mutex<String>) -> String {
        let why = why.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !why.is_empty() {
            why
        } else if self.canceller.is_cancelled() {
            "cancelled".into()
        } else {
            "timeout".into()
        }
    }

    fn le_flag(&self, flag: impl FnOnce(&LeShared) -> &AtomicBool) -> bool {
        self.profiles.as_ref().is_some_and(|p| flag(&p.shared).load(Ordering::Acquire))
    }

    pub(crate) fn le_member_wait(&self) -> Option<Duration> {
        let p = self.profiles.as_ref()?;
        *p.shared.set_member_wait.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// CSIP: `n` members of a set are left out of the stream being set up
    pub(crate) fn le_note_set_members_missing(&self, n: u32) {
        if let Some(p) = &self.profiles {
            p.shared.set_members_missing.fetch_add(n, Ordering::AcqRel);
        }
    }

    pub(crate) fn le_low_latency(&self) -> bool {
        self.le_flag(|s| &s.low_latency)
    }
}

impl LeUnicast for StackHost {
    /// The controller's. The core looks for a device's LE Audio side only
    /// with them.
    fn le_iso_buffers(&self) -> (u16, u8) {
        let le = self.stack.controller().le.as_ref().filter(|_| self.le_audio);
        le.map_or((0, 0), |le| (le.iso_len, le.iso_packets))
    }

    fn le_start_stream(
        &self,
        mut devices: Vec<LeDeviceId>,
        mut request: LeStreamRequest,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, String> {
        let Some(le) = self.le_running() else { return Err("LE Audio is not running".into()) };
        let (iso_len, iso_count) = self.le_iso_buffers();
        if iso_len == 0 || iso_count == 0 {
            let why = "adapter does not support LE Audio (no ISO buffers)";
            tracing::error!("LE Audio: cannot stream: {why}");
            return Err(why.into());
        }
        le.stream_lost.store(false, Ordering::Release);
        le.duplex_failed.store(false, Ordering::Release);
        le.vendor_duplex_failed.store(false, Ordering::Release);
        le.split_failed.store(false, Ordering::Release);
        le.short_frames_failed.store(false, Ordering::Release);
        le.set_members_missing.store(0, Ordering::Release);
        le.stream_dropped.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let hooks = le.hooks();
        let cancelled = || self.canceller.is_cancelled();
        for h in &hooks {
            tracing::debug!("LE Audio: {}: preparing the group", h.name());
            h.prepare_group(self, &mut devices, &cancelled);
        }
        tracing::debug!(
            "LE Audio: stream request {request:?} for devices {:?} (ISO {iso_count} x {iso_len})",
            devices.iter().map(|d| d.0).collect::<Vec<_>>()
        );
        for h in &hooks {
            h.adjust_stream_request(self, &devices, &mut request);
        }
        tracing::debug!(
            "LE Audio: stream request after the modules {request:?} for devices {:?}",
            devices.iter().map(|d| d.0).collect::<Vec<_>>()
        );

        let (ids, req) = (devices.clone(), request.clone());
        let plan = match self.le_run(RUN_TIMEOUT, move |ctx| ctx.plan_for(&ids, &req)) {
            Some(Ok(plan)) => plan,
            r => {
                let why = match r {
                    Some(Err(why)) if !why.is_empty() => why,
                    Some(_) => "planning failed".to_string(),
                    None => "the Bluetooth stack did not answer".to_string(),
                };
                tracing::error!("LE Audio: cannot stream: {why}");
                return Err(why);
            }
        };

        let duplex = request.planned_duplex(&plan);
        let vendor_duplex = !duplex && plan.is_vendor_duplex();
        let short_frames = request.short_frames_first && plan.preset.frame_us == 7500;
        // Two CIS to one device: would one do? (asked now, as a failed
        // start may take the link with it)
        let split = plan.splits_a_device() && !request.one_cis_per_device && {
            let (ids, req) = (devices.clone(), LeStreamRequest { one_cis_per_device: true, ..request.clone() });
            self.le_run(RUN_TIMEOUT, move |ctx| ctx.plan_for(&ids, &req))
                .and_then(Result::ok)
                .is_some_and(|one| !one.splits_a_device())
        };

        // The jitter buffer, with the silence for underruns (one SDU per CIS
        // with a sink direction)
        let queue = Arc::new(Mutex::new(SduQueue::new()));
        let sending = plan.sink_cis().count();
        // The prefill covers the CIS sender's lead: the sender takes one
        // set per interval, that lead ahead of real time, however many the
        // controller may hold (a MediaTek controller's 12 SDUs per CIS
        // would make it 150 ms of audio, not 50; issue #828)
        let ahead = cis_prefill_base(iso_count, sending);
        tracing::debug!("LE Audio: jitter buffer for {sending} CIS, {ahead} set(s) taken at once");
        {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            q.set_prefill_extra(bt_api::tuning::buffer_margin());
            q.set_trim(bt_api::tuning::buffer_trim());
            q.configure(ahead, silence(&plan));
            // A vendor codec's developer replay: its frames in place of the
            // audio, one per SDU interval
            if let Some(feed) = le_audio::replay::feed_for(&plan) {
                tracing::info!("LE Audio: sending the replay's {} SDU sets in place of the audio", feed.len());
                q.set_feed(feed);
            }
        }
        // Those the plan streams to (one gone meanwhile is left out)
        devices.retain(|d| plan.cis.iter().any(|c| c.device_id == d.0));
        let status = LeStreamStatus { active: false, plan: plan.clone(), devices, summary: plan.describe() };

        // The microphone's SDUs: a lock-free ring from the LE Audio thread
        let mut rx_handle = None;
        let mut rx_producer = None;
        if let Some(src) = &plan.source {
            let (producer, consumer) = rtrb::RingBuffer::new(RX_RING_SDUS);
            let stats = Arc::new(LeRxStats::default());
            let streams = plan
                .source_cis()
                .filter_map(|c| {
                    c.source_ase.map(|s| LeRxStream {
                        device_id: c.device_id,
                        cis_id: c.cis_id,
                        ase_id: s.ase_id,
                        channels: s.channels,
                        octets: s.octets,
                    })
                })
                .collect();
            rx_handle = Some(LeRxHandle {
                consumer,
                streams,
                sample_rate: src.preset.sampling_hz,
                frame_us: u32::from(src.preset.frame_us),
                preset: src.preset.name.clone(),
                vendor: src.preset.vendor,
                stats: stats.clone(),
            });
            rx_producer = Some((producer, stats));
        } else if !plan.source_note.is_empty() {
            tracing::warn!("LE Audio: streaming without the microphone: {}", plan.source_note);
        }

        let why = Arc::new(Mutex::new(String::new()));
        let (q, st, w) = (queue.clone(), status.clone(), why.clone());
        let ok = self
            .le_wait_done(START_TIMEOUT, true, move |ctx, done| ctx.start_unicast(plan, q, rx_producer, st, w, done));
        if !ok {
            let reason = self.le_why(&why);
            tracing::error!("LE Audio: stream setup failed: {reason}");
            le.duplex_failed.store(duplex, Ordering::Release);
            le.vendor_duplex_failed.store(vendor_duplex, Ordering::Release);
            le.split_failed.store(split, Ordering::Release);
            le.short_frames_failed.store(short_frames, Ordering::Release);
            self.le_stop_stream();
            return Err(reason);
        }
        let status = self.le_run(RUN_TIMEOUT, |ctx| ctx.stream_status()).flatten().unwrap_or(status);
        tracing::info!("LE Audio: streaming: {}", status.summary);
        if let Some(s) = status.plan.describe_source() {
            tracing::info!("LE Audio: streaming: {s}");
        }
        Ok(LeStreamStarted { status, sink: LeSduSink::new(queue), rx: rx_handle })
    }

    /// The devices stay connected
    fn le_stop_stream(&self) {
        let started = Instant::now();
        let ok = self.le_wait_done(STOP_TIMEOUT, false, |ctx, done| ctx.stop_unicast(done));
        tracing::debug!(
            "LE Audio: stream stop {} after {} ms",
            if ok { "done" } else { "timed out" },
            started.elapsed().as_millis()
        );
    }

    /// Once after each loss
    fn le_stream_lost(&self) -> bool {
        self.profiles.as_ref().is_some_and(|p| p.shared.stream_lost.swap(false, Ordering::AcqRel))
    }

    fn le_duplex_failed(&self) -> bool {
        self.le_flag(|s| &s.duplex_failed)
    }

    fn le_vendor_duplex_failed(&self) -> bool {
        self.le_flag(|s| &s.vendor_duplex_failed)
    }

    fn le_split_failed(&self) -> bool {
        self.le_flag(|s| &s.split_failed)
    }

    fn le_short_frames_failed(&self) -> bool {
        self.le_flag(|s| &s.short_frames_failed)
    }

    fn le_stream_dropped(&self) -> Vec<LeDeviceId> {
        let Some(p) = &self.profiles else { return Vec::new() };
        p.shared.stream_dropped.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn le_set_members_missing(&self) -> u32 {
        self.profiles.as_ref().map_or(0, |p| p.shared.set_members_missing.load(Ordering::Acquire))
    }

    fn le_set_member_wait(&self, wait: Option<Duration>) {
        let Some(p) = &self.profiles else { return };
        tracing::debug!("LE Audio: look for missing set members: {wait:?}");
        *p.shared.set_member_wait.lock().unwrap_or_else(|e| e.into_inner()) = wait;
    }

    fn le_supported_presets(&self) -> (Vec<String>, Vec<String>) {
        let Some(p) = &self.profiles else { return Default::default() };
        p.shared.supported_presets.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn le_stream_stats(&self) -> LeStreamStats {
        let Some(p) = &self.profiles else { return LeStreamStats::default() };
        *p.shared.stats.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn le_set_low_latency(&self, on: bool) {
        if let Some(p) = &self.profiles {
            tracing::debug!("LE Audio: low latency (GMAP) {on}");
            p.shared.low_latency.store(on, Ordering::Release);
        }
    }
}

impl LeSinkTool for StackHost {
    /// The PC as an LE Audio speaker. None: LE Audio is not running, or the
    /// controller cannot do it. The radio shared with Windows cannot either:
    /// Windows takes the devices that connect.
    fn le_sink_enable(&self, setup: LeSinkSetup) -> Option<Arc<LeSinkShared>> {
        self.le_running()?;
        let able = self.stack.controller().commands.extended_advertising() && self.le_iso_buffers().1 > 0;
        if self.shares_radio || !able {
            return None;
        }
        self.le_run(RUN_TIMEOUT, |ctx| bap_sink::enable(ctx, setup)).flatten()
    }

    fn le_sink_disable(&self) {
        self.le_run(RUN_TIMEOUT, bap_sink::disable);
    }
}

impl Auracast for StackHost {
    fn le_start_broadcast(
        &self,
        config: BroadcastConfig,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, String> {
        let Some(le) = self.le_running() else { return Err("LE Audio is not running".into()) };
        // The cancel of the last stop would end its wait at the first poll
        self.canceller.clear();
        let (iso_len, iso_count) = self.le_iso_buffers();
        if iso_len == 0 || iso_count == 0 {
            let why = "adapter does not support LE Audio (no ISO buffers)";
            tracing::error!("Auracast: cannot broadcast: {why}");
            return Err(why.into());
        }
        let plan = le_audio::broadcast::plan(&config);
        if usize::from(plan.max_octets()) + 4 > usize::from(iso_len) {
            let why = format!("SDUs of {} octets do not fit the adapter's ISO packets", plan.max_octets());
            tracing::error!("Auracast: cannot broadcast: {why}");
            return Err(why);
        }
        le.stream_lost.store(false, Ordering::Release);
        let summary = le_audio::broadcast::describe(&plan);
        let depth = queue_depth(iso_count, plan.cis.len()).max(1);
        let queue = Arc::new(Mutex::new(SduQueue::new()));
        {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            q.set_prefill_extra(bt_api::tuning::buffer_margin());
            q.set_trim(bt_api::tuning::buffer_trim());
            q.configure(depth, silence(&plan));
        }
        let status =
            LeStreamStatus { active: false, plan: plan.clone(), devices: Vec::new(), summary: summary.clone() };
        let why = Arc::new(Mutex::new(String::new()));
        let (q, st, w, cfg, pl) = (queue.clone(), status, why.clone(), config.clone(), plan.clone());
        let ok = self.le_wait_done(START_TIMEOUT, true, move |ctx, done| ctx.start_broadcast(cfg, pl, q, st, w, done));
        if !ok {
            let reason = self.le_why(&why);
            tracing::error!("Auracast: setup failed: {reason}");
            self.le_stop_broadcast();
            return Err(reason);
        }
        let plan = self.le_run(RUN_TIMEOUT, |ctx| ctx.broadcast_plan()).flatten().unwrap_or(plan);
        let groups = le_audio::broadcast::groups(&config);
        tracing::info!(
            "Auracast: {} broadcast(s) on air, {}: {summary}",
            groups.len(),
            if config.code.is_some() { "encrypted" } else { "open" }
        );
        bt_api::on_air::set_on_air(true);
        let status = LeStreamStatus { active: true, plan, devices: Vec::new(), summary };
        Ok(LeStreamStarted { status, sink: LeSduSink::new(queue), rx: None })
    }

    fn le_reconfigure_broadcast(
        &self,
        config: BroadcastConfig,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, LeReconfigureError> {
        use LeReconfigureError::{Failed, Refused};
        if self.le_running().is_none() {
            return Err(Refused("LE Audio is not running".into()));
        }
        self.canceller.clear();
        let (iso_len, iso_count) = self.le_iso_buffers();
        let plan = le_audio::broadcast::plan(&config);
        if usize::from(plan.max_octets()) + 4 > usize::from(iso_len) {
            let octets = plan.max_octets();
            return Err(Refused(format!("SDUs of {octets} octets do not fit the adapter's ISO packets")));
        }
        let summary = le_audio::broadcast::describe(&plan);
        let depth = queue_depth(iso_count, plan.cis.len()).max(1);
        let queue = Arc::new(Mutex::new(SduQueue::new()));
        {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            q.set_prefill_extra(bt_api::tuning::buffer_margin());
            q.set_trim(bt_api::tuning::buffer_trim());
            q.configure(depth, silence(&plan));
        }
        let status =
            LeStreamStatus { active: false, plan: plan.clone(), devices: Vec::new(), summary: summary.clone() };
        let why = Arc::new(Mutex::new(String::new()));
        // Refused before anything was changed
        let refused = Arc::new(AtomicBool::new(false));
        let (q, st, w, pl, r) = (queue.clone(), status, why.clone(), plan.clone(), refused.clone());
        let ok = self.le_wait_done(START_TIMEOUT, true, move |ctx, done| {
            if !ctx.reconfigure_broadcast(config, pl, q, st, w, done) {
                r.store(true, Ordering::Release);
            }
        });
        if !ok {
            let reason = self.le_why(&why);
            if refused.load(Ordering::Acquire) {
                tracing::warn!("Auracast: new configuration not taken: {reason}");
                return Err(Refused(reason));
            }
            tracing::warn!("Auracast: new configuration failed: {reason}");
            return Err(Failed(reason));
        }
        let plan = self.le_run(RUN_TIMEOUT, |ctx| ctx.broadcast_plan()).flatten().unwrap_or(plan);
        tracing::info!("Auracast: broadcasting at the new configuration: {summary}");
        let status = LeStreamStatus { active: true, plan, devices: Vec::new(), summary };
        Ok(LeStreamStarted { status, sink: LeSduSink::new(queue), rx: None })
    }

    fn le_stop_broadcast(&self) {
        let started = Instant::now();
        let ok = self.le_wait_done(STOP_TIMEOUT, false, |ctx, done| ctx.stop_broadcast(done));
        tracing::debug!(
            "Auracast: stop {} after {} ms",
            if ok { "done" } else { "timed out" },
            started.elapsed().as_millis()
        );
    }

    fn le_broadcast_groups(&self) -> Vec<BroadcastGroup> {
        self.le_run(RUN_TIMEOUT, |ctx| ctx.broadcast_groups()).unwrap_or_default()
    }

    fn le_broadcast_streaming(&self) -> bool {
        self.le_run(RUN_TIMEOUT, |ctx| ctx.broadcast_streaming()).unwrap_or(false)
    }

    fn le_player_command(&self, from: [u8; 6], op: u8) -> bool {
        self.le_run(RUN_TIMEOUT, move |ctx| mcp::player_command(ctx, from, op)).unwrap_or(false)
    }

    fn le_resume_receiver(&self, from: [u8; 6]) -> bool {
        self.le_run(RUN_TIMEOUT, move |ctx| mcp::resume_receiver(ctx, from)).unwrap_or(false)
    }
}
