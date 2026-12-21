//! The island process' view of the core: its own connection (ui-host, like
//! the window process has) and the snapshot store fed by it. The window
//! code (window.rs) reads the snapshot and saves settings through here,
//! exactly as it did through the UI process' core entity before the split.
//!
//! The island's life follows this connection, not the window process that
//! spawned it: it ends when the core connection ends (the app quitting),
//! and runs on beside a closed window otherwise.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, AsyncApp, Global, Image, ImageFormat};
use ipc::{
    AppProcessesReport, AudioDevice, LinkSample, Method, MixerApp, NoiseMode, ServerMessage, Settings, Snapshot,
    StreamState,
};
use serde_json::Value;
use ui_host::Host;
use ui_model::i18n;
use ui_model::store::{Change, Store};
use ui_model::telemetry::{self, SmartHealthHint};
use win_sys::media_session::{MediaCommand, MediaNowPlaying, MediaSessionHandle, ThumbnailFormat};

const MIXER_REFRESH_COOLDOWN: Duration = Duration::from_secs(2);
/// How long a vanished media snapshot is held before the strip goes:
/// players clear their metadata for a moment between tracks, and clearing
/// at once shrank the expanded card (Stage 508x238 down to the plain card)
/// and grew it back on the next snapshot
const MEDIA_CLEAR_GRACE: Duration = Duration::from_millis(1500);
/// Longer while the card is expanded (the user is watching it): some
/// players take over a second to publish the next track's metadata
const MEDIA_CLEAR_GRACE_EXPANDED: Duration = Duration::from_secs(4);

pub struct State {
    store: Store,
    host: Option<Arc<Host>>,
    language: String,
    link_subscribed: bool,
    media_handle: Option<MediaSessionHandle>,
    media: Option<MediaNowPlaying>,
    media_art: Option<(u64, Arc<Image>)>,
    media_art_tint: Option<u32>,
    mixer_apps: Vec<MixerApp>,
    mixer_fetched_at: Option<Instant>,
    mixer_inflight: bool,
    /// The last processes report (the menu footer's CPU/RAM/count)
    processes: Option<AppProcessesReport>,
    processes_fetched_at: Option<Instant>,
    processes_inflight: bool,
    /// The media rate of the latest link sample, and when it arrived: the
    /// live bitrate the island shows (the diagnostics chart's series)
    live: Option<(u32, Instant)>,
    /// Cumulative dropped audio at the previous link sample (packets lost
    /// before the radio, captured frames dropped, frames lost in capture
    /// gaps): a rise is audible loss, shown as the island's drop dot
    dropped_last: Option<u64>,
    /// When the last rise was seen (the dot stays up a few seconds, or a
    /// quarter-second flash would never be noticed)
    drops_at: Option<Instant>,
    /// When the last heavy burst was seen (a rise of HEAVY_DROP_DELTA or
    /// more in one sample): its dot is red where a light one is amber
    heavy_drops_at: Option<Instant>,
    /// The latest playout latency in ms (the device's reported delay, else
    /// the send queue's oldest wait, else an LE Audio transport latency)
    latency: Option<(f64, Instant)>,
    /// (when, dropped total, packets total) per link sample, trimmed to
    /// LOSS_WINDOW: the loss share the island shows is over this window
    loss_ring: VecDeque<(Instant, u64, u64)>,
    /// Packets sent estimated from the rate while a core sends no counters
    packets_estimate: u64,
    /// The latest RSSI (dBm); a fall through the alert threshold peeks
    rssi: Option<i32>,
    /// (when, level %) battery sightings, trimmed to an hour: the discharge
    /// rate over the span estimates the time left
    battery_seen: VecDeque<(Instant, u8)>,
}

impl Global for State {}

fn state(cx: &mut App) -> &mut State {
    // Set by init before anything reads it
    cx.global_mut::<State>()
}

pub fn init(host: Arc<Host>, cx: &mut App) {
    cx.set_global(State {
        store: Store::new(),
        host: Some(host),
        language: String::new(),
        link_subscribed: false,
        media_handle: None,
        media: None,
        media_art: None,
        media_art_tint: None,
        mixer_apps: Vec::new(),
        mixer_fetched_at: None,
        mixer_inflight: false,
        processes: None,
        processes_fetched_at: None,
        processes_inflight: false,
        live: None,
        dropped_last: None,
        drops_at: None,
        heavy_drops_at: None,
        latency: None,
        loss_ring: VecDeque::new(),
        packets_estimate: 0,
        rssi: None,
        battery_seen: VecDeque::new(),
    });
}

#[cfg(feature = "island-shot")]
pub fn init_demo(cx: &mut App) {
    cx.set_global(State {
        store: Store::new(),
        host: None,
        language: String::new(),
        link_subscribed: false,
        media_handle: None,
        media: None,
        media_art: None,
        media_art_tint: None,
        mixer_apps: vec![
            MixerApp { key: "chrome.exe".into(), name: "Google Chrome".into(), volume: 78, muted: false },
            MixerApp { key: "Spotify.exe".into(), name: "Spotify".into(), volume: 64, muted: false },
        ],
        mixer_fetched_at: None,
        mixer_inflight: false,
        processes: None,
        processes_fetched_at: None,
        processes_inflight: false,
        live: None,
        dropped_last: None,
        drops_at: None,
        heavy_drops_at: None,
        latency: None,
        loss_ring: VecDeque::new(),
        packets_estimate: 0,
        rssi: None,
        battery_seen: VecDeque::new(),
    });
}

#[cfg(feature = "island-shot")]
pub fn set_demo_state(
    snap: Snapshot,
    media: Option<MediaNowPlaying>,
    live_kbps: Option<u32>,
    latency_ms: Option<f64>,
    cx: &mut App,
) {
    let lang = snap.settings.language.clone();
    let s = state(cx);
    s.store.snap = Some(snap);
    s.media = media;
    s.live = live_kbps.map(|k| (k, Instant::now()));
    s.latency = latency_ms.map(|ms| (ms, Instant::now()));
    s.loss_ring.clear();
    let now = Instant::now();
    s.loss_ring.push_back((now - Duration::from_secs(5), 0, 100));
    s.loss_ring.push_back((now, 0, 600));
    if s.language != lang {
        s.language = lang.clone();
        i18n::set_language(&lang);
    }
    sync_media_art(cx);
}

fn to_gpui_image_format(fmt: ThumbnailFormat) -> ImageFormat {
    match fmt {
        ThumbnailFormat::Png => ImageFormat::Png,
        ThumbnailFormat::Jpeg => ImageFormat::Jpeg,
        ThumbnailFormat::Webp => ImageFormat::Webp,
        ThumbnailFormat::Gif => ImageFormat::Gif,
        ThumbnailFormat::Bmp => ImageFormat::Bmp,
        ThumbnailFormat::Tiff => ImageFormat::Tiff,
        ThumbnailFormat::Ico => ImageFormat::Ico,
    }
}

fn to_decoded_format(fmt: ThumbnailFormat) -> image::ImageFormat {
    match fmt {
        ThumbnailFormat::Png => image::ImageFormat::Png,
        ThumbnailFormat::Jpeg => image::ImageFormat::Jpeg,
        ThumbnailFormat::Webp => image::ImageFormat::WebP,
        ThumbnailFormat::Gif => image::ImageFormat::Gif,
        ThumbnailFormat::Bmp => image::ImageFormat::Bmp,
        ThumbnailFormat::Tiff => image::ImageFormat::Tiff,
        ThumbnailFormat::Ico => image::ImageFormat::Ico,
    }
}

fn hue_bucket(r: f32, g: f32, b: f32, delta: f32) -> usize {
    let max_c = r.max(g).max(b);
    let h = if (max_c - r).abs() < f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max_c - g).abs() < f32::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    ((h * 2.0).floor() as usize).min(11)
}

/// Extracts a vivid, high-contrast RGBA accent tint from album cover art for
/// dark-surface (`#000000`) overlays; returns `None` for grayscale/monochrome covers.
pub fn extract_artwork_tint(format: ThumbnailFormat, bytes: &[u8]) -> Option<u32> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), to_decoded_format(format));
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?.into_rgba8();
    let total = (img.width() as usize).saturating_mul(img.height() as usize);
    if total == 0 {
        return None;
    }
    let step = (total / 400).max(1);
    let mut bins = [(0.0f64, 0.0f64, 0.0f64, 0.0f64); 12];

    for px in img.pixels().step_by(step) {
        if px[3] < 180 {
            continue;
        }
        let (r, g, b) = (f32::from(px[0]), f32::from(px[1]), f32::from(px[2]));
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let delta = max_c - min_c;
        if max_c < 38. || delta < 28. || (min_c > 225. && delta < 40.) {
            continue;
        }
        let sat = delta / max_c;
        let bright = (max_c / 255.0).clamp(0.18, 1.0);
        let weight = f64::from(sat * sat * bright * (delta / 255.0 + 0.35));
        let idx = hue_bucket(r, g, b, delta);
        bins[idx].0 += f64::from(r) * weight;
        bins[idx].1 += f64::from(g) * weight;
        bins[idx].2 += f64::from(b) * weight;
        bins[idx].3 += weight;
    }

    let best = bins.into_iter().filter(|b| b.3 > 0.01).max_by(|a, b| a.3.total_cmp(&b.3))?;
    let mut r = (best.0 / best.3) as f32;
    let mut g = (best.1 / best.3) as f32;
    let mut b = (best.2 / best.3) as f32;
    let peak = r.max(g).max(b);
    if peak < 185. && peak > 1. {
        let boost = 205. / peak;
        r = (r * boost).min(255.);
        g = (g * boost).min(255.);
        b = (b * boost).min(255.);
    }
    Some(((r.round() as u32) << 24) | ((g.round() as u32) << 16) | ((b.round() as u32) << 8) | 0xFF)
}

fn sync_media_art(cx: &mut App) {
    let thumb = state(cx).media.as_ref().and_then(|m| m.thumbnail.clone());
    match thumb {
        Some(t) => {
            if state(cx).media_art.as_ref().is_some_and(|(id, _)| *id == t.id) {
                return;
            }
            if let Some((_, old)) = state(cx).media_art.take() {
                old.remove_asset(cx);
            }
            let tint = extract_artwork_tint(t.format, &t.bytes);
            let img = Arc::new(Image::from_bytes(to_gpui_image_format(t.format), t.bytes.to_vec()));
            let s = state(cx);
            s.media_art = Some((t.id, img));
            s.media_art_tint = tint;
        }
        None => {
            if let Some((_, old)) = state(cx).media_art.take() {
                old.remove_asset(cx);
            }
            state(cx).media_art_tint = None;
        }
    }
}

/// The latest snapshot, once the core answered
pub fn snapshot(cx: &App) -> Option<Snapshot> {
    cx.try_global::<State>().and_then(|s| s.store.snap.clone())
}

/// The live media bitrate in kbps (the latest link sample's, as the
/// diagnostics stream chart draws it), while samples keep arriving: a
/// sample seconds old is no longer live, and None lets the caller fall
/// back to the encoder's configured bitrate
pub fn live_bitrate_kbps(cx: &App) -> Option<u32> {
    cx.try_global::<State>()
        .and_then(|s| s.live)
        .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
        .map(|(kbps, _)| kbps)
}

/// A link sample's bytes per second as shown: kbps, rounded (0 for a
/// missing or broken figure)
fn live_kbps(bytes_per_second: f64) -> u32 {
    if bytes_per_second.is_finite() && bytes_per_second > 0. {
        ui_model::format::kbps(bytes_per_second).round() as u32
    } else {
        0
    }
}

/// How long the drop dot stays up after the last detected loss: long
/// enough to notice (4 samples a second), short enough to mean "now"
const DROPS_VISIBLE_FOR: Duration = Duration::from_secs(3);

/// A rise of at least this many dropped units in one sample is a heavy
/// burst (a red dot); anything smaller is a light one (amber)
const HEAVY_DROP_DELTA: u64 = 8;

/// Cumulative dropped audio in one sample, as the diagnostics drop graph
/// counts it (the counters when the core sends them, the plain fields on
/// an older core): radio drops plus capture drops and capture-gap losses
fn dropped_total(sample: &LinkSample) -> u64 {
    match &sample.counters {
        Some(c) => c.total.dropped + c.total.capture_dropped + c.total.capture_lost,
        None => sample.dropped + sample.capture_dropped + sample.capture_lost.unwrap_or(0),
    }
}

/// Newly dropped audio since the previous sample (0 for the first sample
/// an island sees, and where a new stream reset the counters)
fn drop_delta(previous: Option<u64>, total: u64) -> u64 {
    previous.map_or(0, |p| total.saturating_sub(p))
}

/// How much the island's drop dot shows right now: nothing lost lately,
/// a light loss (amber), or a heavy burst (red)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropSeverity {
    None,
    Light,
    Heavy,
}

/// Whether audio was dropped within DROPS_VISIBLE_FOR, and how badly
/// (the view reads it; the window repaints on its changes)
pub fn drops_severity(cx: &App) -> DropSeverity {
    let Some(s) = cx.try_global::<State>() else { return DropSeverity::None };
    if s.heavy_drops_at.is_some_and(|at| at.elapsed() < DROPS_VISIBLE_FOR) {
        DropSeverity::Heavy
    } else if s.drops_at.is_some_and(|at| at.elapsed() < DROPS_VISIBLE_FOR) {
        DropSeverity::Light
    } else {
        DropSeverity::None
    }
}

/// Whether audio was dropped within DROPS_VISIBLE_FOR: any severity counts
pub fn drops_recent(cx: &App) -> bool {
    drops_severity(cx) != DropSeverity::None
}

/// The playout latency a link sample reports, in ms: the device's own
/// delay report first (packet arrival to heard), then how long the oldest
/// packet waited in the send queue, then an LE Audio transport latency
fn latency_ms_of(sample: &LinkSample) -> Option<f64> {
    let usable = |v: f64| v.is_finite() && v > 0.;
    if let Some(ms) = sample.sink_delay_ms.filter(|v| usable(*v)) {
        return Some(ms);
    }
    if let Some(ms) = sample.queue_ms.filter(|v| *v > 0) {
        return Some(f64::from(ms));
    }
    sample.iso.as_ref().and_then(|iso| iso.transport_latency_us).map(|us| f64::from(us) / 1000.)
}

/// The latest playout latency in ms, while samples keep arriving
pub fn latency_ms(cx: &App) -> Option<f64> {
    cx.try_global::<State>()
        .and_then(|s| s.latency)
        .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
        .map(|(ms, _)| ms)
}

/// How long a window the loss share is measured over
const LOSS_WINDOW: Duration = Duration::from_secs(10);

/// The loss share (percent) between two (dropped, packets) totals: None
/// where the span sent too few packets to read as a share yet
fn window_loss_percent(first: (u64, u64), last: (u64, u64)) -> Option<f64> {
    let packets = last.1.saturating_sub(first.1);
    if packets < 50 {
        return None;
    }
    let dropped = last.0.saturating_sub(first.0);
    Some(dropped as f64 / packets as f64 * 100.)
}

/// The share of dropped audio over the last LOSS_WINDOW, in percent
pub fn loss_percent(cx: &App) -> Option<f64> {
    let s = cx.try_global::<State>()?;
    let first = s.loss_ring.front()?;
    let last = s.loss_ring.back()?;
    window_loss_percent((first.1, first.2), (last.1, last.2))
}

/// Minutes of battery left at the discharge rate seen since the first
/// sighting kept: None until the span is long enough to read a rate from
/// (at least two minutes and a level actually spent)
fn minutes_left_at_rate(first: (Instant, u8), last: (Instant, u8)) -> Option<u32> {
    let span_min = last.0.duration_since(first.0).as_secs_f64() / 60.;
    let spent = i32::from(first.1) - i32::from(last.1);
    if span_min < 2. || spent <= 0 {
        return None;
    }
    // level / (spent per minute), in minutes
    Some((f64::from(last.1) * span_min / spent as f64).round() as u32)
}

/// The battery's estimated minutes left (the card's "~3 h left" figure)
pub fn battery_minutes_left(cx: &App) -> Option<u32> {
    // The core's own estimate first: the same figure the tray tooltip and
    // the main window show
    if let Some(s) = snapshot(cx)
        && let Some(m) = s.stream.battery_minutes_left
    {
        return Some(u32::from(m));
    }
    let s = cx.try_global::<State>()?;
    minutes_left_at_rate(*s.battery_seen.front()?, *s.battery_seen.back()?)
}

/// Programs whose foreground window the island also steps aside for when
/// capture exclusion (`WDA_EXCLUDEFROMCAPTURE`) is off.
const SHARE_APPS: [&str; 6] = ["zoom.exe", "teams.exe", "ms-teams.exe", "obs64.exe", "discord.exe", "webex.exe"];

/// Checks whether the foreground window belongs to KikuLink's main window or a
/// known meeting/screen-share app using a single cached process lookup per HWND.
pub fn foreground_flags() -> (bool, bool) {
    let Some(exe) = win_sys::window::foreground_exe_cached() else {
        return (false, false);
    };
    let is_app = exe.eq_ignore_ascii_case("kikulink.exe");
    let is_share = SHARE_APPS.iter().any(|app| exe.eq_ignore_ascii_case(app));
    (is_app, is_share)
}

/// Active Windows SMTC playback snapshot, if media display is enabled and a
/// compatible player exposes track metadata.
pub fn media_now_playing(cx: &App) -> Option<MediaNowPlaying> {
    cx.try_global::<State>().and_then(|s| s.media.clone())
}

/// Cached decoded artwork image matching [`media_now_playing`], if available.
pub fn media_artwork(cx: &App) -> Option<Arc<Image>> {
    cx.try_global::<State>().and_then(|s| s.media_art.as_ref().map(|(_, img)| Arc::clone(img)))
}

/// Dominant high-contrast RGBA accent derived from active cover art.
pub fn media_artwork_tint(cx: &App) -> Option<u32> {
    cx.try_global::<State>().and_then(|s| s.media_art_tint)
}

/// Cached per-app Windows mixer entries on the default playback endpoint.
pub fn mixer_apps(cx: &App) -> Vec<MixerApp> {
    cx.try_global::<State>().map(|s| s.mixer_apps.clone()).unwrap_or_default()
}

/// Selects which mixer app to display/control in Island App Mixer mode.
pub fn pick_mixer_app<'a>(
    apps: &'a [MixerApp],
    selected_key: Option<&str>,
    media: Option<&MediaNowPlaying>,
) -> Option<(usize, &'a MixerApp)> {
    if apps.is_empty() {
        return None;
    }
    if let Some(sel) = selected_key
        && let Some((idx, app)) = apps.iter().enumerate().find(|(_, a)| a.key.eq_ignore_ascii_case(sel))
    {
        return Some((idx, app));
    }
    if let Some(m) = media {
        let src_lower = m.source_app.to_ascii_lowercase();
        let player_lower = m.player_name.to_ascii_lowercase();
        if let Some((idx, app)) = apps.iter().enumerate().find(|(_, a)| {
            let k = a.key.to_ascii_lowercase();
            let stem = k.strip_suffix(".exe").unwrap_or(&k);
            let n = a.name.to_ascii_lowercase();
            (!stem.is_empty() && (src_lower.contains(stem) || player_lower.contains(stem)))
                || (!n.is_empty() && (player_lower.contains(&n) || n.contains(&player_lower)))
        }) {
            return Some((idx, app));
        }
    }
    if let Some((idx, app)) = apps.iter().enumerate().find(|(_, a)| a.key != "*system") {
        return Some((idx, app));
    }
    Some((0, &apps[0]))
}

/// Evaluates recent link + microphone samples for a concise actionable health warning.
pub fn smart_health_hint(cx: &App) -> Option<SmartHealthHint> {
    let s = cx.try_global::<State>()?;
    let snap = s.store.snap.as_ref()?;
    if snap.stream.state != StreamState::Streaming {
        return None;
    }
    let fallback_rate = snap.stream.info.as_ref().map(|i| i.source_sample_rate);
    let samples: Vec<LinkSample> = s.store.link().iter().cloned().collect();
    telemetry::smart_health_hint(&samples, fallback_rate)
}

/// Refreshes per-app Windows mixer levels from the core (`audio.mixer`) when needed.
pub fn refresh_mixer_apps(force: bool, cx: &mut App) {
    let (host, should_skip) = {
        let s = state(cx);
        let cool = !force && s.mixer_fetched_at.is_some_and(|at| at.elapsed() < MIXER_REFRESH_COOLDOWN);
        (s.host.clone(), s.mixer_inflight || cool)
    };
    let Some(host) = host else { return };
    if should_skip {
        return;
    }
    state(cx).mixer_inflight = true;
    let rx = host.request("island", "audio.mixer".to_string(), None);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let parsed = rx.await.ok().and_then(|r| r.ok()).and_then(|v| serde_json::from_value::<Vec<MixerApp>>(v).ok());
        cx.update(|cx| {
            let s = state(cx);
            s.mixer_inflight = false;
            s.mixer_fetched_at = Some(Instant::now());
            if let Some(list) = parsed {
                s.mixer_apps = list;
            }
            crate::window::refresh_ui(cx);
        });
    })
    .detach();
}

/// Refreshes the processes report (`app.processes`) for the menu
/// footer's totals, unless one just arrived (the menu opens at most on
/// a right-click; the cooldown keeps a double-click to one ask)
pub fn refresh_processes(cx: &mut App) {
    let (host, should_skip) = {
        let s = state(cx);
        let cool = s.processes_fetched_at.is_some_and(|at| at.elapsed() < MIXER_REFRESH_COOLDOWN);
        (s.host.clone(), s.processes_inflight || cool)
    };
    let Some(host) = host else { return };
    if should_skip {
        return;
    }
    state(cx).processes_inflight = true;
    let rx = host.request("island", "app.processes".to_string(), None);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let parsed =
            rx.await.ok().and_then(|r| r.ok()).and_then(|v| serde_json::from_value::<AppProcessesReport>(v).ok());
        cx.update(|cx| {
            let s = state(cx);
            s.processes_inflight = false;
            s.processes_fetched_at = Some(Instant::now());
            if let Some(report) = parsed {
                s.processes = Some(report);
            }
            crate::window::refresh_ui(cx);
        });
    })
    .detach();
}

/// The whole app's processes totals for the menu footer (CPU percent,
/// working set bytes, process count); None until the first report
pub fn process_totals(cx: &App) -> Option<(f64, u64, usize)> {
    let report = cx.try_global::<State>()?.processes.as_ref()?;
    Some((report.total_cpu_percent, report.total_working_set_bytes, report.processes.len()))
}

/// Updates an app's Windows volume (`0..=100`) and/or mute state via `audio.mixer_set`.
pub fn request_app_volume_set(app_key: &str, volume: Option<u8>, muted: Option<bool>, cx: &mut App) {
    let clamped_vol = volume.map(|v| v.min(100));
    if let Some(entry) = state(cx).mixer_apps.iter_mut().find(|a| a.key.eq_ignore_ascii_case(app_key)) {
        if let Some(v) = clamped_vol {
            entry.volume = v;
        }
        if let Some(m) = muted {
            entry.muted = m;
        }
    }
    let params =
        match serde_json::to_value(Method::AudioMixerSet { app: app_key.to_owned(), volume: clamped_vol, muted }) {
            Ok(mut value) => value.get_mut("params").map(Value::take),
            Err(e) => {
                tracing::warn!("[island] audio.mixer_set does not serialize: {e}");
                None
            }
        };
    if let Some(params) = params {
        send(cx, "audio.mixer_set", Some(params));
    }
}

/// Starts or stops the background Windows SMTC session watcher to match settings.
pub fn sync_media_session(enabled: bool, cx: &mut App) {
    if !enabled {
        let changed = {
            let s = state(cx);
            s.media_handle = None;
            s.media_art_tint = None;
            s.media.take().is_some()
        };
        if let Some((_, old)) = state(cx).media_art.take() {
            old.remove_asset(cx);
        }
        if changed {
            crate::window::note_media_changed(cx);
        }
        return;
    }
    if state(cx).media_handle.is_some() {
        return;
    }
    let Some((handle, mut rx)) = win_sys::media_session::watch() else {
        return;
    };
    state(cx).media_handle = Some(handle);
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(now_playing) = rx.recv().await {
            let keep = cx.update(|cx| {
                let s = state(cx);
                if s.media_handle.is_none() {
                    return false;
                }
                if now_playing.is_some() {
                    if s.media != now_playing {
                        s.media = now_playing;
                        sync_media_art(cx);
                        crate::window::note_media_changed(cx);
                    }
                } else if let Some(old) = s.media.clone() {
                    // No media right now: held for a grace span in case this
                    // is only the metadata gap between two tracks (longer
                    // while expanded, where the shrink shows); a snapshot
                    // that really ended clears after it
                    let grace =
                        if crate::window::is_expanded(cx) { MEDIA_CLEAR_GRACE_EXPANDED } else { MEDIA_CLEAR_GRACE };
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        cx.background_executor().timer(grace).await;
                        cx.update(|cx| {
                            let s = state(cx);
                            if s.media_handle.is_some() && s.media.as_ref() == Some(&old) {
                                s.media = None;
                                sync_media_art(cx);
                                crate::window::note_media_changed(cx);
                            }
                        });
                    })
                    .detach();
                }
                true
            });
            if !keep {
                break;
            }
        }
    })
    .detach();
}

/// Toggles Play/Pause on the active Windows media session.
pub fn media_toggle_play_pause(cx: &mut App) {
    if let Some(h) = state(cx).media_handle.as_ref() {
        h.send(MediaCommand::TogglePlayPause);
    }
}

/// Skips to the next track on the active Windows media session.
pub fn media_next(cx: &mut App) {
    if let Some(h) = state(cx).media_handle.as_ref() {
        h.send(MediaCommand::Next);
    }
}

/// Skips to the previous track on the active Windows media session.
pub fn media_previous(cx: &mut App) {
    if let Some(h) = state(cx).media_handle.as_ref() {
        h.send(MediaCommand::Previous);
    }
}

/// Seeks playback on the active Windows media session to `position_ms`.
pub fn media_seek_ms(position_ms: u64, cx: &mut App) {
    if let Some(h) = state(cx).media_handle.as_ref() {
        h.send(MediaCommand::SeekMs(position_ms));
    }
}

/// Switches the controlled Windows SMTC player to the next active media session.
pub fn media_cycle_session(cx: &mut App) {
    let Some(next_src) = media_now_playing(cx).and_then(|m| m.next_session_source().map(str::to_owned)) else {
        return;
    };
    if let Some(h) = state(cx).media_handle.as_ref() {
        h.send(MediaCommand::SelectSession(next_src));
    }
}

/// Restores and brings the playing video/media player or Picture-in-Picture window to front.
pub fn focus_media_video_window(cx: &App) -> bool {
    let Some(m) = media_now_playing(cx) else {
        tracing::info!("[island] focus media video: no active media session");
        return false;
    };
    let ok = win_sys::window::focus_media_window(&m.source_app, &m.player_name, &m.title);
    tracing::info!(
        "[island] focus media video (src='{}', player='{}', title='{}') -> {ok}",
        m.source_app,
        m.player_name,
        m.title
    );
    ok
}

/// Enables or pauses the 4 Hz `LinkSample` subscription on the core pipe so
/// hidden/locked/suspended overlays create zero JSON or pipe traffic.
pub fn set_link_subscribed(wanted: bool, cx: &mut App) {
    if state(cx).link_subscribed == wanted {
        return;
    }
    state(cx).link_subscribed = wanted;
    let Some(host) = state(cx).host.clone() else { return };
    drop(host.request(
        "island",
        "diag.subscribe".to_string(),
        Some(serde_json::json!({ "logs": null, "link": wanted, "receiver": false })),
    ));
}

/// One server message from the connection: into the store, then the island
/// follows the new snapshot (language, visibility, live activities)
pub fn on_message(message: ServerMessage, cx: &mut App) {
    let applied = state(cx).store.on_message(message);
    if applied.resync {
        resync(cx);
    }
    if matches!(applied.change, Change::Link) {
        note_link(cx);
    } else {
        after_snapshot(cx);
    }
}

/// One link sample (4 a second while subscribed): its media rate becomes
/// the island's live bitrate right away — number and graph alike. The
/// latency, the loss window, the drop severity and the RSSI follow here too
fn note_link(cx: &mut App) {
    let Some(sample) = state(cx).store.link().back().cloned() else { return };
    let value = live_kbps(sample.bytes_per_second);
    let now = Instant::now();
    let total = dropped_total(&sample);
    let latency = latency_ms_of(&sample);
    let rssi = sample.rssi.map(i32::from);
    let s = state(cx);
    s.live = Some((value, now));
    let delta = drop_delta(s.dropped_last, total);
    if delta > 0 {
        s.drops_at = Some(now);
        if delta >= HEAVY_DROP_DELTA {
            s.heavy_drops_at = Some(now);
        }
    }
    s.dropped_last = Some(total);
    if let Some(ms) = latency {
        s.latency = Some((ms, now));
    }
    // Packets sent since the core started (the loss share's denominator):
    // the counters when there are any, else the rate summed up
    let packets = match &sample.counters {
        Some(c) => c.total.packets,
        None => {
            s.packets_estimate += (sample.packets_per_second * 0.25).round().max(0.) as u64;
            s.packets_estimate
        }
    };
    s.loss_ring.push_back((now, total, packets));
    while s.loss_ring.len() > 2 && s.loss_ring.front().is_some_and(|(at, _, _)| now.duration_since(*at) > LOSS_WINDOW) {
        s.loss_ring.pop_front();
    }
    s.rssi = rssi;
    crate::window::note_live_bitrate(value, cx);
    if let Some(rssi) = rssi {
        crate::window::note_signal_rssi(rssi, cx);
    }
}

/// Asks for a fresh snapshot after a gap in the events (as the window
/// process' core entity does)
fn resync(cx: &mut App) {
    let Some(token) = state(cx).store.begin_resync() else { return };
    let Some(host) = state(cx).host.clone() else { return };
    let rx = host.request("island", "state.snapshot".to_string(), None);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let snap = match rx.await {
            Ok(Ok(value)) => serde_json::from_value::<Snapshot>(value).ok(),
            _ => None,
        };
        cx.update(|cx| {
            if state(cx).store.finish_resync(token, snap) {
                after_snapshot(cx);
            }
        });
    })
    .detach();
}

/// The snapshot changed (or arrived): follow its language and sync the
/// island window from its settings
fn after_snapshot(cx: &mut App) {
    let Some(snap) = snapshot(cx) else { return };
    let settings = snap.settings.clone();
    let want_link = settings.island_enabled && crate::window::wants_live_samples(cx);
    set_link_subscribed(want_link, cx);
    if state(cx).language != settings.language {
        let language = settings.language.clone();
        state(cx).language = language.clone();
        i18n::set_language(&language);
    }
    // The battery sighting feeds the time-left estimate and the low
    // battery peek (a level crossing the alert percent downward).
    // Prefer the earbuds' own lowest-bud level when available (e.g. iSUPER / AirPods).
    if let Some(level) = snap.stream.buds.as_ref().and_then(ipc::buds_level).or(snap.stream.battery) {
        let now = Instant::now();
        let s = state(cx);
        // Sightings, not a sample per snapshot: only a changed level (or a
        // minute passed at the same one) extends the span the discharge
        // rate is read over, so the estimate keeps an hour of history
        let record = s
            .battery_seen
            .back()
            .is_none_or(|(at, seen)| *seen != level || now.duration_since(*at) >= Duration::from_secs(60));
        if record {
            s.battery_seen.push_back((now, level));
        }
        while s.battery_seen.front().is_some_and(|(at, _)| now.duration_since(*at) > Duration::from_secs(3600)) {
            s.battery_seen.pop_front();
        }
        while s.battery_seen.len() > 1024 {
            s.battery_seen.pop_front();
        }
        crate::window::note_battery(level, settings.battery_low_percent, settings.battery_critical_percent, cx);
    }
    crate::window::sync(&settings, cx);
}

/// One fire-and-forget request to the core, failures logged (the answer
/// nobody waits for beyond that)
fn send(cx: &mut App, wire: &str, params: Option<Value>) {
    let Some(host) = state(cx).host.clone() else { return };
    let wire = wire.to_owned();
    let rx = host.request("island", wire.clone(), params);
    cx.spawn(async move |_| match rx.await {
        Ok(Err(e)) => tracing::warn!("[island] {wire} failed: {e:?}"),
        Err(_) => tracing::warn!("[island] {wire}: the core connection went away"),
        Ok(Ok(_)) => {}
    })
    .detach();
}

/// Disconnects the stream (the island menu's Disconnect): the core
/// answers, nobody waits for it here beyond logging a failure
pub fn request_stream_stop(cx: &mut App) {
    send(cx, "stream.stop", None);
}

/// Mutes or unmutes the headset microphone (the island menu's toggle):
/// the active profile's, as on Home
pub fn request_mic_muted(muted: bool, cx: &mut App) {
    let name = snapshot(cx).and_then(|s| s.stream.profile.clone().or(s.active_profile));
    let params = match serde_json::to_value(Method::ProfileSetMicMuted { name, muted }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] mic request does not serialize: {e}");
            None
        }
    };
    if let Some(params) = params {
        send(cx, "profile.set_mic_muted", Some(params));
    }
}

/// Cycles the playback EQ preset (the island menu's Next EQ): settings
/// carry it, a running stream takes it in place. Mirrors the core's
/// hotkey cycle: preset 0 is EQ off, so enable follows the preset
pub fn cycle_eq_preset(cx: &mut App) {
    save_settings(
        |s| {
            s.eq_preset = if s.eq_preset >= 5 { 0 } else { s.eq_preset + 1 };
            s.eq_enabled = s.eq_preset != 0;
        },
        cx,
    );
}

/// Reconnects the active profile's device (the island menu's Reconnect,
/// while no stream is active): stream.start with its name
pub fn request_stream_start(cx: &mut App) {
    let Some(profile) = snapshot(cx).and_then(|s| s.stream.profile.clone().or(s.active_profile)) else { return };
    let params = match serde_json::to_value(Method::StreamStart { profile }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] stream.start does not serialize: {e}");
            None
        }
    };
    if let Some(params) = params {
        send(cx, "stream.start", Some(params));
    }
}

/// Picks the next noise control mode after `current`, wrapping to the first.
pub fn next_noise_mode(modes: &[NoiseMode], current: Option<NoiseMode>) -> Option<NoiseMode> {
    if modes.is_empty() {
        return None;
    }
    let idx = current.and_then(|cur| modes.iter().position(|m| *m == cur));
    Some(match idx {
        Some(i) => modes[(i + 1) % modes.len()],
        None => modes[0],
    })
}

/// Cycles writable earbuds noise control (`stream.set_noise_control`).
/// Strictly no-op for read-only earbuds (e.g. iSUPER).
pub fn cycle_noise_control(cx: &mut App) {
    let Some(buds) = snapshot(cx).and_then(|s| s.stream.buds) else { return };
    if buds.read_only || buds.noise_modes.len() < 2 {
        return;
    }
    let Some(mode) = next_noise_mode(&buds.noise_modes, buds.noise) else { return };
    let params = match serde_json::to_value(Method::StreamSetNoiseControl { mode }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] noise control request does not serialize: {e}");
            None
        }
    };
    if let Some(params) = params {
        send(cx, "stream.set_noise_control", Some(params));
    }
}

/// Toggles writable earbuds low-latency / Game Mode (`profile.set_earbuds_low_latency`).
/// Strictly no-op for read-only earbuds (e.g. iSUPER).
pub fn toggle_low_latency(cx: &mut App) {
    let Some(buds) = snapshot(cx).and_then(|s| s.stream.buds) else { return };
    if buds.read_only {
        return;
    }
    let Some(on) = buds.low_latency else { return };
    let params = match serde_json::to_value(Method::ProfileSetEarbudsLowLatency { name: None, on: !on }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] low latency request does not serialize: {e}");
            None
        }
    };
    if let Some(params) = params {
        send(cx, "profile.set_earbuds_low_latency", Some(params));
    }
}

/// Resyncs the running stream's audio (the island menu's Resync)
pub fn request_resync(cx: &mut App) {
    send(cx, "stream.resync", None);
}

/// Sets absolute AVRCP headphone volume (`0..=127`).
pub fn request_volume_set(volume: u8, cx: &mut App) {
    let Some(snap) = snapshot(cx) else { return };
    if snap.stream.state != StreamState::Streaming && snap.stream.volume.is_none() {
        return;
    }
    let volume = volume.min(127);
    let params = match serde_json::to_value(Method::StreamSetVolume { volume }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] stream.set_volume does not serialize: {e}");
            None
        }
    };
    if let Some(params) = params {
        send(cx, "stream.set_volume", Some(params));
    }
}

/// Steps stream volume by `delta` AVRCP units and flashes the resulting percent.
pub fn request_volume_step(delta: i16, cx: &mut App) {
    let Some(snap) = snapshot(cx) else { return };
    if snap.stream.state != StreamState::Streaming && snap.stream.volume.is_none() {
        return;
    }
    if let Some(vol) = snap.stream.volume {
        let next = (i16::from(vol) + delta).clamp(0, 127) as u8;
        let pct = ((f32::from(next) / 127.0) * 100.0).round() as u8;
        crate::window::note_volume_flash(pct, cx);
    }
    let params = match serde_json::to_value(Method::StreamVolumeStep { delta }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] volume step does not serialize: {e}");
            None
        }
    };
    let Some(params) = params else { return };
    let Some(host) = state(cx).host.clone() else { return };
    let rx = host.request("island", "stream.volume_step".to_string(), Some(params));
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Ok(Ok(val)) = rx.await
            && let Some(vol) = val.as_u64()
        {
            let pct = ((vol.min(127) as f32 / 127.0) * 100.0).round() as u8;
            cx.update(|cx| crate::window::note_volume_flash(pct, cx));
        }
    })
    .detach();
}

/// The fallback output after `current` in the choices ("" = none first,
/// then the devices in list order, wrapping): None with no devices
fn next_fallback(current: &str, devices: &[(String, String)]) -> Option<(String, String)> {
    if devices.is_empty() {
        return None;
    }
    // "" (none) sits before the first device, as in the devices screen
    let at = if current.is_empty() { None } else { devices.iter().position(|(id, _)| id == current) };
    match at {
        None => Some(devices[0].clone()),
        Some(i) if i + 1 < devices.len() => Some(devices[i + 1].clone()),
        Some(_) => Some((String::new(), String::new())),
    }
}

/// Moves the fallback output to the next device in the list (the island
/// menu's Next fallback output): the device list comes from audio.devices
pub fn cycle_fallback_output(cx: &mut App) {
    let Some(host) = state(cx).host.clone() else { return };
    let rx = host.request("island", "audio.devices".to_string(), None);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let Ok(Ok(value)) = rx.await else { return };
        let Ok(devices) = serde_json::from_value::<Vec<AudioDevice>>(value) else { return };
        let pairs: Vec<(String, String)> = devices.into_iter().map(|d| (d.id, d.name)).collect();
        cx.update(|cx| {
            let Some(current) = snapshot(cx).map(|s| s.settings.fallback_output_id) else { return };
            if let Some((id, name)) = next_fallback(&current, &pairs) {
                save_settings(
                    move |s| {
                        s.fallback_output_id = id;
                        s.fallback_output_name = name;
                    },
                    cx,
                );
            }
        });
    })
    .detach();
}

/// Changes some settings: the whole object goes back to the core
/// (`settings.set`), whose answer nobody waits for
pub fn save_settings(patch: impl FnOnce(&mut Settings), cx: &mut App) {
    let Some(mut settings) = snapshot(cx).map(|s| s.settings) else { return };
    patch(&mut settings);
    let params = match serde_json::to_value(Method::SettingsSet { settings: Box::new(settings) }) {
        Ok(mut value) => value.get_mut("params").map(Value::take),
        Err(e) => {
            tracing::warn!("[island] settings request does not serialize: {e}");
            None
        }
    };
    let Some(params) = params else { return };
    send(cx, "settings.set", Some(params));
}

#[cfg(test)]
mod tests {
    use ipc::{IsoCounters, LinkCounters, LinkSample, LinkTotals};

    use super::{
        drop_delta, dropped_total, extract_artwork_tint, latency_ms_of, live_kbps, minutes_left_at_rate, next_fallback,
        next_noise_mode, pick_mixer_app, window_loss_percent,
    };
    use ipc::{MixerApp, NoiseMode};
    use std::time::{Duration, Instant};
    use win_sys::media_session::{MediaNowPlaying, ThumbnailFormat};

    #[test]
    fn a_link_samples_bytes_read_as_kbps() {
        // 123750 bytes/s at 8 bits is 990 kbps: an LDAC stream at its target
        assert_eq!(live_kbps(123_750.0), 990);
        assert_eq!(live_kbps(41_000.0), 328);
        assert_eq!(live_kbps(0.0), 0);
        assert_eq!(live_kbps(-1.0), 0);
        assert_eq!(live_kbps(f64::NAN), 0);
        assert_eq!(live_kbps(f64::INFINITY), 0);
    }

    #[test]
    fn dropped_audio_counts_every_loss() {
        // Plain fields (an older core): radio + capture + capture gaps
        let mut sample = LinkSample { dropped: 5, capture_dropped: 2, capture_lost: Some(1), ..Default::default() };
        assert_eq!(dropped_total(&sample), 8);
        // With counters, theirs wins over the plain fields (as diagnostics)
        sample.counters = Some(LinkCounters {
            total: LinkTotals { dropped: 10, capture_dropped: 4, capture_lost: 4, ..Default::default() },
            ..Default::default()
        });
        assert_eq!(dropped_total(&sample), 18);
        assert_eq!(dropped_total(&LinkSample::default()), 0);
    }

    #[test]
    fn only_a_rise_is_a_drop() {
        assert_eq!(drop_delta(None, 500), 0, "the first sample only primes");
        assert_eq!(drop_delta(Some(500), 503), 3);
        assert_eq!(drop_delta(Some(500), 500), 0);
        assert_eq!(drop_delta(Some(500), 2), 0, "a new stream reset the counters");
    }

    #[test]
    fn latency_prefers_the_devices_own_report() {
        let mut sample = LinkSample { sink_delay_ms: Some(121.), queue_ms: Some(9), ..Default::default() };
        assert_eq!(latency_ms_of(&sample), Some(121.));
        // No report: the queue wait stands in
        sample.sink_delay_ms = None;
        assert_eq!(latency_ms_of(&sample), Some(9.));
        // LE Audio: the transport latency, converted to ms
        sample.queue_ms = None;
        sample.iso = Some(IsoCounters { transport_latency_us: Some(10_000), ..Default::default() });
        assert_eq!(latency_ms_of(&sample), Some(10.));
        // Nothing reported anywhere: no figure
        sample.iso = None;
        assert_eq!(latency_ms_of(&sample), None);
        sample.sink_delay_ms = Some(f64::NAN);
        assert_eq!(latency_ms_of(&sample), None);
    }

    #[test]
    fn the_loss_share_is_over_the_window() {
        // 5 dropped of 1000 sent in the window: half a percent
        assert_eq!(window_loss_percent((100, 10_000), (105, 11_000)), Some(0.5));
        // Too few packets to read as a share yet
        assert_eq!(window_loss_percent((0, 0), (1, 49)), None);
        // A reset span reads as nothing lost, never negative
        assert_eq!(window_loss_percent((500, 5_000), (2, 6_000)), Some(0.));
    }

    #[test]
    fn battery_time_left_reads_the_discharge_rate() {
        let t0 = Instant::now();
        // 80% -> 60% over 60 minutes spends 20: 60% left is 180 minutes
        assert_eq!(minutes_left_at_rate((t0, 80), (t0 + Duration::from_secs(3600), 60)), Some(180));
        // Too short a span to read a rate from
        assert_eq!(minutes_left_at_rate((t0, 80), (t0 + Duration::from_secs(60), 79)), None);
        // Charging (or a fresh battery report) is no discharge
        assert_eq!(minutes_left_at_rate((t0, 60), (t0 + Duration::from_secs(3600), 80)), None);
        assert_eq!(minutes_left_at_rate((t0, 60), (t0 + Duration::from_secs(3600), 60)), None);
    }

    #[test]
    fn the_next_fallback_wraps_through_none() {
        let devices = vec![("a".to_owned(), "A".to_owned()), ("b".to_owned(), "B".to_owned())];
        // From none: the first device; then down the list; then back to none
        assert_eq!(next_fallback("", &devices), Some(("a".into(), "A".into())));
        assert_eq!(next_fallback("a", &devices), Some(("b".into(), "B".into())));
        assert_eq!(next_fallback("b", &devices), Some((String::new(), String::new())));
        // A device that is gone: the first of the list again
        assert_eq!(next_fallback("gone", &devices), Some(("a".into(), "A".into())));
        assert_eq!(next_fallback("a", &[]), None);
    }

    #[test]
    fn next_noise_mode_cycles_and_wraps() {
        let modes = [NoiseMode::Off, NoiseMode::NoiseCancellation, NoiseMode::Transparency];
        assert_eq!(next_noise_mode(&modes, None), Some(NoiseMode::Off));
        assert_eq!(next_noise_mode(&modes, Some(NoiseMode::Off)), Some(NoiseMode::NoiseCancellation));
        assert_eq!(next_noise_mode(&modes, Some(NoiseMode::NoiseCancellation)), Some(NoiseMode::Transparency));
        assert_eq!(next_noise_mode(&modes, Some(NoiseMode::Transparency)), Some(NoiseMode::Off));
        assert_eq!(next_noise_mode(&modes, Some(NoiseMode::Adaptive)), Some(NoiseMode::Off));
        assert_eq!(next_noise_mode(&[], Some(NoiseMode::Off)), None);
    }

    #[test]
    fn artwork_tint_picks_saturated_color_and_ignores_grayscale() {
        use std::io::Cursor;

        let mut colored = image::RgbaImage::new(8, 8);
        for (x, y, px) in colored.enumerate_pixels_mut() {
            *px = if x >= 2 && y >= 2 { image::Rgba([240, 96, 40, 255]) } else { image::Rgba([28, 28, 30, 255]) };
        }
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(colored)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let tint = extract_artwork_tint(ThumbnailFormat::Png, &png_bytes).expect("vivid orange tint");
        let r = (tint >> 24) & 0xFF;
        let g = (tint >> 16) & 0xFF;
        let b = (tint >> 8) & 0xFF;
        assert!(r > g && g > b, "expected warm orange tint, got #{tint:08X}");

        let gray = image::RgbaImage::from_pixel(4, 4, image::Rgba([120, 120, 120, 255]));
        let mut gray_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(gray)
            .write_to(&mut Cursor::new(&mut gray_bytes), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(extract_artwork_tint(ThumbnailFormat::Png, &gray_bytes), None);
    }

    #[test]
    fn pick_mixer_app_matches_active_media_player_then_falls_back() {
        let apps = vec![
            MixerApp { key: "*system".into(), name: "System".into(), volume: 100, muted: false },
            MixerApp { key: "chrome.exe".into(), name: "Google Chrome".into(), volume: 75, muted: false },
            MixerApp { key: "Spotify.exe".into(), name: "Spotify".into(), volume: 60, muted: true },
        ];
        let media = MediaNowPlaying {
            source_app: "SpotifyAB.SpotifyMusic_123!Spotify".into(),
            player_name: "Spotify".into(),
            ..MediaNowPlaying::default()
        };
        let (idx, matched) = pick_mixer_app(&apps, None, Some(&media)).unwrap();
        assert_eq!((idx, matched.key.as_str()), (2, "Spotify.exe"));

        let (sel_idx, sel) = pick_mixer_app(&apps, Some("chrome.exe"), Some(&media)).unwrap();
        assert_eq!((sel_idx, sel.key.as_str()), (1, "chrome.exe"));

        let (fb_idx, fb) = pick_mixer_app(&apps, None, None).unwrap();
        assert_eq!((fb_idx, fb.key.as_str()), (1, "chrome.exe"));
    }
}
