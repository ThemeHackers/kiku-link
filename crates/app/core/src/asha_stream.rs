//! A hearing aid session (ASHA, a proof of concept): the session thread of
//! [`crate::Service`] for a [`StreamRequest`] whose `asha` says the hearing
//! aids are the device.
//!
//! Same lifecycle as the LE Audio session ([`crate::le_stream`]), much
//! shorter: refuse while Bluetooth LE is off for the stack
//! (error.hearing_aid_needs_le); BTstack up with LE (wait for
//! `bt_api::Asha::asha_ready`, else error.hearing_aid_unavailable); connect the
//! hearing aid and, when it is one of a pair, look for the other side by
//! what both advertise and connect it too (not found: the stream plays to
//! the one, status.hearing_aid_one); start them ([`AshaStream::start`]);
//! capture at 16 kHz into the ASHA encode thread; the volume slider and
//! VolumeSync through `le_remote_volume` / `le_request_volume`, which the
//! ASHA module answers while its hearing aids stream.
//!
//! When one of a pair goes away, the other one plays on, both sides mixed.
//! With auto-reconnect the missing one is looked for on a thread of its own
//! ([`Search`]) and joins the stream; the one that plays is not started
//! again. When none is left the stream ends; with auto-reconnect it is set
//! up again, a few times.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use bt_api::{HearingAidHost, Host};
use bt_store::asha_pairs;

use crate::asha::{AshaAudioPath, AshaStream, HearingAid, Known, PairSide, Started};
use crate::default_output::DefaultDeviceGuard;
use crate::messages::Msg;
use crate::mute_output::OutputMute;
use crate::report::SessionReport;
use crate::service::Inner;
use crate::stream::{SourceInfo, SourceRequest, StreamInfo, StreamRequest, StreamState, VolumeSync};

/// What the stream is shown as
pub const CODEC_NAME: &str = "G.722 (ASHA)";
/// Waits for the LE core after BTstack started
const READY_WAIT: Duration = Duration::from_secs(5);
/// How long the other side of a pair is looked for
const PARTNER_SCAN: Duration = Duration::from_secs(4);
/// The same after it did not answer where it is known to be: both together
/// take no longer than the search of an unknown one
const KNOWN_PARTNER_SCAN: Duration = Duration::from_secs(2);
/// The volume hearing aids start with the first time (-128 muted to 0): the
/// slider and VolumeSync change it from there, and the next stream starts
/// at the volume they played at last ([`crate::asha::saved_volume`])
const START_VOLUME: i8 = -20;
/// Set-ups after a hearing aid went away
const RECONNECT_ATTEMPTS: u32 = 3;
const RECONNECT_WAIT: Duration = Duration::from_secs(3);
/// The missing one of a pair: how long one search takes, and the pause
/// before the next one, which doubles up to the longest
const SEARCH_FOR: Duration = Duration::from_secs(5);
const SEARCH_PAUSE: Duration = Duration::from_secs(2);
const SEARCH_PAUSE_MAX: Duration = Duration::from_secs(30);

/// A stream that plays
struct Playing {
    stream: AshaStream,
    audio: AshaAudioPath,
    /// One of a pair plays alone: this side was not found, or went away
    missing: Option<PairSide>,
    default: DefaultDeviceGuard,
}

impl Playing {
    /// Another source: only the capture changes, the hearing aids play on.
    /// False: it cannot be captured, and `now` plays again. Err: neither
    /// can.
    fn change_source(&mut self, host: &dyn Host, now: &SourceRequest, next: &SourceRequest) -> Result<bool, Msg> {
        tracing::info!("ASHA: source {now} -> {next}");
        // Stopped first: a driver's endpoints may not capture side by side
        self.audio.stop();
        self.default.follow(next);
        let start = |source| AshaAudioPath::start(source, &self.stream, host.stats().clone());
        if let Ok(audio) = start(next) {
            self.audio = audio;
            return Ok(true);
        }
        tracing::warn!("ASHA: the new source cannot be captured, back to the old one");
        self.default.follow(now);
        self.audio = start(now)?;
        Ok(false)
    }

    /// What the window shows of the stream of `source`
    fn info(&self, source: &SourceRequest) -> StreamInfo {
        let aids = self.stream.aids().count() as u32;
        let format = self.audio.format();
        StreamInfo {
            codec: CODEC_NAME.into(),
            bitrate_kbps: 64 * aids,
            sample_rate: pipeline::asha::ASHA_RATE,
            channels: aids,
            bits: 0,
            source_sample_rate: format.sample_rate,
            source_channels: u32::from(format.channels),
            source_bits: (format.sample_format.bytes_per_sample() * 8) as u32,
            requested_codec: None,
            requested_in_use: false,
            abr: false,
            bitrate_capped: false,
            hi_res_set: false,
            low_latency: false,
            source: SourceInfo { waiting: self.audio.waiting(), ..source.info() },
            details: None,
        }
    }

    /// One of the pair went away: the other one plays on. False: nothing
    /// changed.
    fn drop_gone(&mut self, host: &dyn Host, muted: bool) -> bool {
        let Some((parts, side)) = self.stream.drop_gone(host) else { return false };
        self.audio.change(parts);
        self.missing = Some(side);
        self.keep_volume(host, muted);
        true
    }

    /// The one that was missing plays too
    fn join(&mut self, host: &dyn Host, joining: Started, muted: bool) {
        let parts = self.stream.join(host, joining);
        self.audio.change(parts);
        self.missing = None;
        self.keep_volume(host, muted);
    }

    /// The volume is that of the hearing aids that play now, as loud as
    /// before
    fn keep_volume(&self, host: &dyn Host, muted: bool) {
        let level = host.le_remote_volume();
        host.asha_volume_targets(self.stream.volume_targets(), current_volume(host));
        if muted {
            host.asha_mute(true);
        } else if let Some(level) = level {
            // One that joined may have started before the last change
            host.le_request_volume(level);
        }
    }
}

/// The volume the hearing aids play at
fn current_volume(host: &dyn HearingAidHost) -> i8 {
    host.le_remote_volume().map_or(START_VOLUME, bt_api::asha::volume_of_level)
}

/// Looks for the missing one of a pair while the other one plays, and
/// starts it
struct Search {
    stop: Arc<AtomicBool>,
    started: mpsc::Receiver<Started>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Search {
    /// `playing`: the one that plays, for the file of the pairs
    fn start(host: &Arc<dyn Host>, side: PairSide, playing: Option<asha_pairs::Side>) -> Search {
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, started) = mpsc::channel();
        let (host, stopped) = (host.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("asha-search".into())
            .spawn(move || {
                if let Some(s) = Search::run(&*host, side, playing, &|| stopped.load(Ordering::Acquire)) {
                    // The session takes it, or ends it with the search
                    let _ = tell.send(s);
                }
            })
            .inspect_err(|e| tracing::warn!("ASHA: no thread to look for the missing hearing aid: {e}"))
            .ok();
        Search { stop, started, thread }
    }

    fn run(
        host: &dyn HearingAidHost,
        side: PairSide,
        playing: Option<asha_pairs::Side>,
        stopped: &dyn Fn() -> bool,
    ) -> Option<Started> {
        let mut pause = SEARCH_PAUSE;
        let mut failures = 0u32;
        while !stopped() {
            if let Some(address) = side.find_quietly(host, SEARCH_FOR, stopped) {
                let started = crate::asha::connect(host, address, stopped).and_then(|aid| {
                    if !side.is(&aid) {
                        host.le_disconnect(aid.device);
                        return Err("it is not the other side of the pair".into());
                    }
                    crate::asha::keep_pair(&aid, playing);
                    Started::start(host, aid, current_volume(host))
                });
                match started {
                    Ok(s) => return Some(s),
                    Err(e) if failures == 0 && !stopped() => {
                        tracing::warn!("ASHA: the missing hearing aid does not play yet: {e}");
                    }
                    Err(_) => {}
                }
                failures += 1;
            }
            let until = Instant::now() + pause;
            while Instant::now() < until && !stopped() {
                std::thread::sleep(Duration::from_millis(100));
            }
            pause = (pause * 2).min(SEARCH_PAUSE_MAX);
        }
        None
    }

    /// The missing one, once it was started
    fn started(&self) -> Option<Started> {
        self.started.try_recv().ok()
    }

    /// Ends the search; one that was started and not taken is stopped
    fn end(mut self, host: &dyn Host) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(s) = self.started() {
            s.end(host);
        }
    }
}

/// Finds and connects the other side of `aid`'s pair, by what both
/// advertise; None when it does not show up in time (or `stopped`)
fn connect_partner(host: &dyn HearingAidHost, aid: &HearingAid, stopped: &dyn Fn() -> bool) -> Option<HearingAid> {
    let side = aid.other_side();
    let scan = match crate::asha::connect_known_partner(host, aid) {
        Known::Connected(other) => return Some(*other),
        Known::NoAnswer => KNOWN_PARTNER_SCAN,
        Known::No => PARTNER_SCAN,
    };
    if stopped() {
        return None;
    }
    let Some(address) = side.find(host, scan, stopped) else {
        tracing::info!("ASHA: the other side of the pair was not found, playing to one");
        return None;
    };
    match crate::asha::connect(host, address, stopped) {
        Ok(other) if side.is(&other) => Some(other),
        Ok(other) => {
            tracing::warn!("ASHA: the hearing aid found is not the other side of the pair, left out");
            host.le_disconnect(other.device);
            None
        }
        Err(e) => {
            tracing::warn!("ASHA: the other side of the pair did not connect ({e}), playing to one");
            None
        }
    }
}

/// Connects the hearing aid of `req`, the other side of its pair when there
/// is one, and starts them
fn set_up(host: &Arc<dyn Host>, req: &StreamRequest, stopped: &dyn Fn() -> bool) -> Result<Playing, Msg> {
    let connect_error = |e: String| Msg::with("error.hearing_aid_connect", &[&e]);
    let other = crate::asha::only_other_side(&**host, req.device, stopped);
    if other.is_some() {
        tracing::info!("ASHA: the saved hearing aid is not there, connecting the other one of its pair");
    }
    let first = crate::asha::connect(&**host, other.unwrap_or(req.device), stopped).map_err(connect_error)?;
    let mut missing = other.map(|_| first.other_side());
    let mut aids = vec![first];
    if aids[0].binaural && other.is_none() && !stopped() {
        match connect_partner(&**host, &aids[0], stopped) {
            Some(other) => {
                crate::asha::keep_pair(&other, aids[0].identity);
                aids.push(other);
            }
            None => missing = Some(aids[0].other_side()),
        }
    }
    // Left first, as Android starts them
    aids.sort_by_key(|a| a.right);
    if stopped() {
        return Err(Msg::new("status.ready"));
    }
    let volume = crate::asha::saved_volume(req.device).unwrap_or(START_VOLUME);
    let volume = volume.min(bt_api::asha::volume_of_level(crate::volume_limit::limit_level()));
    tracing::info!("ASHA: starting at volume {volume}");
    let stream =
        AshaStream::start(&**host, aids, volume, false, 0).map_err(|e| Msg::with("error.hearing_aid_stream", &[&e]))?;
    host.asha_volume_targets(stream.volume_targets(), volume);
    let default = DefaultDeviceGuard::of(&req.source);
    match AshaAudioPath::start(&req.source, &stream, host.stats().clone()) {
        Ok(audio) => Ok(Playing { stream, audio, missing, default }),
        Err(e) => {
            host.asha_volume_targets(Vec::new(), 0);
            stream.stop(&**host);
            Err(e)
        }
    }
}

/// Ends what plays: the capture, the hearing aids, their links
fn tear_down(host: &Arc<dyn Host>, playing: Playing) {
    let Playing { stream, mut audio, .. } = playing;
    audio.stop();
    host.asha_volume_targets(Vec::new(), 0);
    tracing::info!("ASHA: {}", stream.stats_line());
    stream.stop(&**host);
    host.le_disconnect_all();
}

/// The session thread for `req` (`req.asha` says the hearing aids are the
/// device). Returns when stopped or on an error (state reported), as
/// `stream::run` does.
pub(crate) fn run(inner: &Arc<Inner>, mut req: StreamRequest) {
    tracing::info!("hearing aid stream ({})", crate::diag::quoted(&req.device_name));
    let stopped = || inner.stop_requested();
    let ready = || inner.notify(StreamState::Idle, Msg::new("status.ready"));
    if !inner.asha_wanted() {
        return inner.notify(StreamState::Error, Msg::new("error.hearing_aid_needs_le"));
    }
    inner.notify(StreamState::Connecting, Msg::new("status.initializing_btstack"));
    let host = match inner.ensure_host() {
        Ok(h) => h,
        Err(m) => return inner.notify(StreamState::Error, m),
    };
    let until = Instant::now() + READY_WAIT;
    while !host.asha_ready() && Instant::now() < until && !stopped() {
        inner.wait_tick(Duration::from_millis(100));
    }
    if stopped() {
        return ready();
    }
    if !host.asha_ready() {
        return inner.notify(StreamState::Error, Msg::new("error.hearing_aid_unavailable"));
    }

    inner.notify(StreamState::Connecting, Msg::new("status.connecting_device"));
    let mut playing = match set_up(&host, &req, &stopped) {
        Ok(p) => Some(p),
        Err(m) => {
            host.le_disconnect_all();
            return if stopped() { ready() } else { inner.notify(StreamState::Error, m) };
        }
    };
    let report = |p: &Playing, source: &SourceRequest| {
        inner.notify(
            StreamState::Streaming,
            Msg::new(if p.missing.is_some() { "status.hearing_aid_one" } else { "status.connected" }),
        );
        inner.stream_info(p.info(source));
    };
    if let Some(p) = &playing {
        report(p, &req.source);
    }
    inner.save_le_device(&bt_api::addr_str(&req.device), &req.device_name);

    let sync_volume = req.volume_sync != VolumeSync::Off;
    // None where the source has no volume to follow
    let choice = |source: &SourceRequest| crate::volume_sync::EndpointChoice::for_stream(&req.volume_sync, source);
    let mut volume_choice = choice(&req.source);
    let mut volume = volume_choice.clone().map(crate::volume_sync::VolumeSyncer::new);
    let mut mutes_output = req.mutes_output(&req.source);
    let mut output_mute = OutputMute::new();
    let mut shown_volume = None;
    let mut limit = crate::volume_limit::Guard::default();
    // The hearing aids are muted for Windows' mute
    let mut muted = false;
    // For the missing one of a pair
    let mut search: Option<Search> = None;
    // The end was reported already (the hearing aids are off, or could not
    // be reached again)
    let mut reported = false;
    'session: while !stopped() {
        inner.wait_tick(Duration::from_millis(200));
        if stopped() {
            break;
        }
        if let Some(p) = playing.as_mut() {
            p.default.tick();
        }
        if let Some(p) = playing.as_mut()
            && let Some(next) = inner.take_source_change()
        {
            match p.change_source(&*host, &req.source, &next) {
                Ok(true) => {
                    let choice = choice(&next);
                    if choice != volume_choice {
                        if let Some(mut v) = volume.take() {
                            v.stop();
                        }
                        volume = choice.clone().map(crate::volume_sync::VolumeSyncer::new);
                        volume_choice = choice;
                    }
                    mutes_output = req.mutes_output(&next);
                    inner.stream_info(p.info(&next));
                    req.source = next;
                }
                // The request says the new source: back to this one
                Ok(false) => inner.keep_source(req.source.clone()),
                Err(m) => {
                    inner.notify(StreamState::Error, m);
                    reported = true;
                    break;
                }
            }
        }
        if let Some(v) = volume.as_mut() {
            v.tick(sync_volume, &crate::volume_sync::LeHeadphones(&*host));
        }
        if let Some(level) = limit.check(host.le_remote_volume()) {
            host.le_request_volume(level);
        }
        if let Some(level) = host.le_remote_volume().filter(|&l| Some(l) != shown_volume) {
            shown_volume = Some(level);
            crate::asha::remember_volume(req.device, bt_api::asha::volume_of_level(level));
            inner.send_event(crate::service::ServiceEvent::Volume(level));
        }
        output_mute.tick(mutes_output);
        // Windows' mute: the synced device muted by the user, or the mute
        // key while the session keeps the output muted
        let silenced = volume.as_ref().is_some_and(|v| v.muted_by_user(mutes_output))
            || (mutes_output && crate::mute_output::key_silenced());
        if playing.is_some() && silenced != muted {
            muted = silenced;
            host.asha_mute(muted);
            tracing::info!("ASHA: hearing aids {}", if muted { "muted" } else { "unmuted" });
        }
        if let Some(p) = playing.as_mut().filter(|p| !p.stream.ended() && !p.audio.ended()) {
            let waited = p.audio.waiting();
            p.audio.follow();
            if p.audio.waiting() != waited {
                inner.stream_info(p.info(&req.source));
            }
            if p.drop_gone(&*host, muted) {
                report(p, &req.source);
            }
            if let Some(joining) = search.as_ref().and_then(Search::started) {
                p.join(&*host, joining, muted);
                report(p, &req.source);
            }
            let wanted = p.missing.filter(|_| inner.reconnects(req.device));
            match (wanted, search.take()) {
                (Some(_), Some(running)) => search = Some(running),
                (Some(side), None) => {
                    let playing = p.stream.aids().next().and_then(|a| a.identity);
                    search = Some(Search::start(&host, side, playing));
                }
                (None, Some(done)) => done.end(&*host),
                (None, None) => {}
            }
            continue;
        }
        // The hearing aids (or the capture) went away
        tracing::warn!("ASHA: the stream was lost");
        let auto_reconnect = inner.reconnects(req.device);
        if let Some(s) = search.take() {
            s.end(&*host);
        }
        if let Some(mut p) = playing.take() {
            if !auto_reconnect {
                inner.hold_default_for_disconnect(p._default.take_for_disconnect());
            }
            tear_down(&host, p);
        }
        if !auto_reconnect {
            inner.notify(StreamState::Idle, Msg::new("status.device_off"));
            reported = true;
            break 'session;
        }
        inner.notify(StreamState::Reconnecting, Msg::new("status.connection_lost"));
        let mut again = None;
        for attempt in 1..=RECONNECT_ATTEMPTS {
            let wait = Instant::now() + RECONNECT_WAIT;
            while Instant::now() < wait && !stopped() {
                inner.wait_tick(Duration::from_millis(100));
            }
            if stopped() {
                break;
            }
            inner.notify(
                StreamState::Reconnecting,
                Msg::with("status.reconnect_attempt", &[&attempt, &RECONNECT_ATTEMPTS]),
            );
            match set_up(&host, &req, &stopped) {
                Ok(p) => {
                    again = Some(p);
                    break;
                }
                Err(m) => {
                    tracing::warn!("ASHA: set-up {attempt} failed: {}", m.english());
                    host.le_disconnect_all();
                }
            }
        }
        match again {
            Some(p) => {
                shown_volume = None;
                // A new stream starts unmuted
                muted = false;
                report(&p, &req.source);
                playing = Some(p);
            }
            None => {
                if !stopped() {
                    inner.notify(StreamState::Error, Msg::new("error.reconnect_failed"));
                    reported = true;
                }
                break 'session;
            }
        }
    }
    if let Some(s) = search.take() {
        s.end(&*host);
    }
    if let Some(p) = playing.take() {
        tear_down(&host, p);
    }
    crate::asha::save_volumes();
    if let Some(mut v) = volume.take() {
        v.stop();
    }
    drop(output_mute);
    if !reported {
        ready();
    }
}
