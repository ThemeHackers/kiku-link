//! The KikuLink Island's window: a small, frameless overlay on the desktop
//! with what the stream does (the bit rate, a graph of it, the codec, the
//! battery). It starts as a slim pill at the top center of the primary
//! screen; the pointer over it expands it, as the iPhone's Dynamic Island
//! does, and taking the pointer away folds it up again. Dragging it moves
//! it anywhere on the desktop, and the place it was let go at is saved.
//! It never takes the focus, shows above other windows, folds itself away while
//! a fullscreen app or the app's own window is in front, and opens for a moment when the stream
//! connects, disconnects or changes codec (a live activity). Its face is
//! solid black with no border in either theme.
//!
//! The page in it: view.rs. This process is kikulink-island.exe: the
//! window process starts it while the island is on; it runs detached
//! from that process and ends with its core connection (see main.rs).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Global, InteractiveElement as _, IntoElement,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, ScrollDelta, ScrollEvent, ScrollSource,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, div, point, px, size,
};
use ipc::{Settings, StreamState};
use win_sys::window as native;

use crate::theme;
use crate::view;

/// A window's Win32 handle (0 when it has none)
fn hwnd(window: &Window) -> isize {
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(raw_window_handle::RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// The folded pill: wide enough that the sparkline, the battery
/// figure and the status dots keep a gap between them instead of
/// crowding into each other at the pill's right edge
const ISLAND_WIDTH: f32 = 260.;
const ISLAND_MEDIA_PILL_WIDTH: f32 = 304.;
const ISLAND_HEIGHT: f32 = 36.;
/// Base expanded card size (logical pixels).
pub const ISLAND_EXPANDED_WIDTH: f32 = 312.;
pub const ISLAND_EXPANDED_HEIGHT: f32 = 188.;
/// Extra height added to the expanded card when the compact earbuds strip
/// (L/R/C battery, ANC, Game Mode) is visible: 18 px row + 7 px gap
pub const ISLAND_BUDS_EXTRA_HEIGHT: f32 = 25.;
/// Extra height when the earbuds' detail row under the strip is visible
pub const ISLAND_DETAILS_EXTRA_HEIGHT: f32 = 42.;
/// Extra height when the Windows SMTC clickable Media Card is visible: 52 px card + 8 px gap budget.
pub const ISLAND_MEDIA_EXTRA_HEIGHT: f32 = 60.;
/// Large macOS-style Full Media Stage dimensions (logical pixels).
pub const ISLAND_MEDIA_STAGE_WIDTH: f32 = 508.;
pub const ISLAND_MEDIA_STAGE_HEIGHT: f32 = 238.;
/// Large macOS-style Dual-Wing Split dimensions (logical pixels).
pub const ISLAND_MEDIA_SPLIT_WIDTH: f32 = 592.;
pub const ISLAND_MEDIA_SPLIT_HEIGHT: f32 = 214.;
/// Cadence for live timeline & equalizer animation while expanded and playing.
const MEDIA_TICK_INTERVAL: Duration = Duration::from_millis(200);
const MEDIA_TICK_REDUCED_MOTION_INTERVAL: Duration = Duration::from_millis(1000);
/// Minimum interval between streamed volume IPC writes while dragging the volume slider.
const VOLUME_DRAG_IPC_INTERVAL: Duration = Duration::from_millis(50);
/// Transient volume HUD flash lifetime and scroll-wheel throttle.
const VOLUME_FLASH_DURATION: Duration = Duration::from_millis(1400);
const WHEEL_STEP_INTERVAL: Duration = Duration::from_millis(45);
/// How far from the top of the work area the pill starts (logical pixels)
const ISLAND_MARGIN: f32 = 10.;
/// The graph's bars: the bit rates kept, oldest first (link samples at
/// 4 a second: about 12 s of trace, as the diagnostics chart shows)
pub const GRAPH_SAMPLES: usize = 48;
/// How often a drag in progress saves its place (it saves once more when let go)
const DRAG_SAVE_EVERY: Duration = Duration::from_millis(400);
/// The pointer rests this long on the pill before it opens: crossing it on the
/// way to something else does not resize a window on the desktop
const HOVER_IN: Duration = Duration::from_millis(110);
/// The pointer is away this long before the card folds: moving between its
/// values, or back onto it, does not lose the expansion
const HOVER_OUT: Duration = Duration::from_millis(380);
/// For this long after a resize the pointer gets longer to follow the island
/// to its new shape before leaving folds it (the reference island's grace)
const RESIZE_GRACE: Duration = Duration::from_secs(2);
const RESIZE_OUT: Duration = Duration::from_millis(1200);
/// The morph spring, driving the normalized 0→1 progress of a resize on the
/// window's own frames: opening is lightly underdamped (the Dynamic Island's
/// breath past its size), folding is overdamped so it never shrinks below the
/// pill. Stiffness/damping in the usual spring units (mass 1).
const EXPAND_STIFFNESS: f32 = 210.;
const EXPAND_DAMPING: f32 = 24.;
const COLLAPSE_STIFFNESS: f32 = 300.;
const COLLAPSE_DAMPING: f32 = 36.;
/// The upkeep cadence: often while the card shows, less often while folded
/// (the bitrate itself arrives live with the link samples, see
/// state::note_link; this loop only keeps the window tended)
const SAMPLE_EXPANDED: Duration = Duration::from_millis(700);
const SAMPLE_SLOW: Duration = Duration::from_millis(2500);
/// A drag ending within this many physical pixels (both axes) of a snap
/// target's top-left docks the pill there (see snap_anchor)
const SNAP_DIST: i32 = 56;
/// Pressing the pill still for this long opens its menu (a tap opens the
/// window; a drag moves it) — the long-press reading of the menu, for a
/// pointer with no right button handy
const LONG_PRESS: Duration = Duration::from_millis(450);
/// Dragging the folded pill straight down at least this far (physical
/// pixels, barely sideways) and letting go opens the card where it lands
const PULL_DOWN_MIN: i32 = 56;
/// A live activity keeps the card open this long (milliseconds); two of them
/// closer together than [`PEEK_COOLDOWN`] are one
const ISLAND_PEEK_TIME_MS: u64 = 2600;
/// A flapping stream must not open the island every time
const PEEK_COOLDOWN: Duration = Duration::from_secs(6);
/// The card folds itself after this long with the pointer idle on it (moving
/// the pointer over it restarts the count; dragging holds it open). The pointer
/// leaving folds it sooner while remembering the chosen media mode (`Stage`/`Split`).
const ISLAND_AUTO_COLLAPSE_SECONDS: u64 = 4;

/// Large macOS-style media expansion layout style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaLayout {
    #[default]
    Split,
    Stage,
}

impl MediaLayout {
    fn from_setting(raw: &str) -> Self {
        if ipc::normalize_island_media_layout(raw) == ipc::ISLAND_MEDIA_LAYOUT_STAGE {
            Self::Stage
        } else {
            Self::Split
        }
    }

    fn as_setting(self) -> &'static str {
        match self {
            Self::Split => ipc::ISLAND_MEDIA_LAYOUT_SPLIT,
            Self::Stage => ipc::ISLAND_MEDIA_LAYOUT_STAGE,
        }
    }
}

#[derive(Clone, Copy)]
struct ScrubDrag {
    duration_ms: u64,
    bounds: Bounds<Pixels>,
}

#[derive(Clone, Copy)]
struct VolumeDrag {
    bounds: Bounds<Pixels>,
}

#[derive(Clone, Copy)]
enum ControlDrag {
    Scrubber(ScrubDrag),
    Volume(VolumeDrag),
    AppVolume(VolumeDrag),
}

/// Snap dock zone detected while dragging the Island within [`SNAP_DIST`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapZone {
    TopCenter,
    EdgeOrCorner,
}

// The island hangs from the top center of its screen: the anchor point
// sits on the middle of its top edge (physical pixels), and it grows
// downward from there. A free drag keeps that anchor point on the window.

/// The anchor point of a window at (x, y) of width w: the middle of its
/// top edge (physical pixels)
fn anchor_at(x: i32, y: i32, w: i32) -> (i32, i32) {
    (x + w / 2, y)
}

/// The anchor point at the center of this work area's top edge, margin in
fn top_anchor(area: native::Area, margin: i32) -> (i32, i32) {
    (area.left + area.width() / 2, area.top + margin)
}

/// The top-left of a w-wide window centered on the top of the area
fn placed_xy(area: native::Area, w: i32, margin: i32) -> (i32, i32) {
    ((area.left + area.right - w) / 2, area.top + margin)
}

#[derive(Default)]
struct Island {
    window: Option<AnyWindowHandle>,
    hwnd: isize,
    expanded: bool,
    sampling: bool,
    morphing: bool,
    /// A newer sampling loop supersedes the older one that is still asleep
    sample_seq: u64,
    /// A newer pointer or resize request makes the older timer or frame stop
    hover_seq: u64,
    resize_seq: u64,
    peek_seq: u64,
    volume_seq: u64,
    /// Current pill/card size while morphing or settled (logical pixels)
    size: (f32, f32),
    /// Auto-flip: true when anchored near the bottom edge so cards grow upward
    grows_up: bool,
    /// Whether the window is on the desktop (it stays alive while hidden, so
    /// switching the island off and on never makes a second window)
    shown: bool,
    /// Settings.island_enabled: the island is wanted, even while a fullscreen
    /// app has it hidden for the moment
    enabled: bool,
    /// The point the window morphs around (physical pixels): the middle of
    /// its folded top edge, kept while the pill becomes the card and back
    anchor: Option<(i32, i32)>,
    dragging: bool,
    hovered: bool,
    /// A live activity is showing: the card stays open for its moment even if
    /// the pointer leaves, and a hover-out must not fold it early
    peeking: bool,
    /// Temporarily lifted click-through because user summoned via hotkey
    summoned_interactive: bool,
    /// The right-click menu card is showing (instead of the values)
    actions_open: bool,
    /// Large macOS-style media view is active inside the expanded island
    media_expanded: bool,
    /// User's chosen large media layout (`Split` dual-wing vs `Stage`)
    media_layout: MediaLayout,
    /// Settings.island_media_artwork_tint: use vibrant cover color as media accent
    media_artwork_tint: bool,
    /// Settings.island_media_auto_expand: automatically open expanded media when playback starts
    media_auto_expand: bool,
    /// True after user explicitly closed expanded media for the current media stream
    media_user_collapsed: bool,
    /// Bottom volume bar inside expanded media targets Windows per-app mixer instead of AVRCP
    app_mixer_mode: bool,
    /// Currently chosen Windows mixer app key (`chrome.exe`, `Spotify.exe`, etc.)
    selected_mixer_app: Option<String>,
    /// Live media timeline / equalizer animation loop state
    media_ticking: bool,
    media_tick_seq: u64,
    media_anim_phase: u64,
    /// Active drag interaction inside media scrubber / volume track
    control_drag: Option<ControlDrag>,
    scrub_preview_ms: Option<u64>,
    volume_preview: Option<u8>,
    app_volume_preview: Option<(String, u8)>,
    last_volume_ipc_at: Option<Instant>,
    /// Snap target index (`0` = top center) currently within [`SNAP_DIST`] during drag
    snap_preview: Option<usize>,
    /// Settings.island_peek
    peek_enabled: bool,
    /// Settings.island_always_on_top: stay above every app
    always_on_top: bool,
    /// Settings.island_exclude_capture: `WDA_EXCLUDEFROMCAPTURE`
    exclude_capture: bool,
    /// Settings.island_click_through: `WS_EX_TRANSPARENT` when idle
    click_through: bool,
    /// Settings.island_accent_sync: use Windows accent colour
    accent_sync: bool,
    /// Cached Windows accent colour (`0xRRGGBBFF`) & high contrast state
    system_accent: Option<u32>,
    high_contrast: bool,
    /// Session lock / system suspend pause state
    session_locked: bool,
    power_suspended: bool,
    /// Transient volume percent flash (cleared after VOLUME_FLASH_DURATION)
    volume_flash: Option<u8>,
    last_wheel_at: Option<Instant>,
    /// Cached EcoQoS mode (`Some(true)` = forced EcoQoS, `Some(false)` = OS default)
    eco_qos: Option<bool>,
    /// When the island last became idle (folded, pointer away, not morphing):
    /// the upkeep timer counts the idle trim from here
    folded_since: Option<Instant>,
    /// The idle working-set trim already ran for this folded stretch
    trimmed: bool,
    /// Settings.ui_priority (or BelowNormal on battery when battery_eco_mode is on)
    proc_priority: Option<ipc::ProcessPriority>,
    /// Settings.ui_priority as last received from core
    configured_ui_priority: ipc::ProcessPriority,
    /// Settings.background_eco_qos as last received from core (None = true until synced)
    background_eco_qos: Option<bool>,
    /// Settings.battery_eco_mode as last received from core
    battery_eco_mode: bool,
    /// Native foreground/minimize/move WinEvent monitor handle
    win_events: Option<native::WinEventMonitor>,
    /// The stream state and codec the island last saw, for live activities
    seen_state: Option<StreamState>,
    seen_codec: String,
    /// Last known earbuds ANC mode and low-latency state, for live-activity peeks
    seen_noise: Option<ipc::NoiseMode>,
    seen_low_latency: Option<bool>,
    /// The last RSSI and battery level seen, for the threshold-crossing
    /// peeks (a weak signal, a low battery)
    seen_rssi: Option<i32>,
    /// The weak-signal peek already fired for this dip (re-armed above the
    /// threshold margin, see note_signal_rssi)
    signal_warned: bool,
    seen_battery: Option<u8>,
    last_peek: Option<Instant>,
    /// A fullscreen app (or the app's own window) is in front: the window
    /// is hidden until it leaves
    hidden_for_fullscreen: bool,
    /// When the window last changed size, for the hover grace after a resize
    last_resize: Option<Instant>,
    /// The screen the island was last placed on (Settings.island_display as
    /// last applied); a change moves the window there
    display: Option<String>,
    /// The saved place (Settings.island_x/y as last applied); clearing it
    /// (Settings' reset) moves a shown island back to the top center
    place: Option<(i32, i32)>,
    /// When the card last opened or the pointer last moved on it, for the
    /// auto-collapse
    expanded_at: Option<Instant>,
    /// The media track last seen (source app, title, artist): a change
    /// while expanded restarts the auto-collapse timer, so the card does
    /// not fold right at a track change the user is watching
    last_media_track: Option<(String, String, String)>,
}

/// A media snapshot's track identity (position and play state excluded)
fn media_track_key(m: &win_sys::media_session::MediaNowPlaying) -> (String, String, String) {
    (m.source_app.clone(), m.title.clone(), m.artist.clone())
}

/// The last bit rates the island's graph draws, oldest first
#[derive(Default)]
struct History {
    samples: VecDeque<u32>,
    /// When the last sample landed (a live one or a timer fallback)
    last_push: Option<Instant>,
    /// The graph's scale: the window's peak, let go of slowly (see
    /// smoothed_peak) so one spike does not rescale every bar at once
    peak: f64,
    /// The last live value pushed (a folded pill only repaints when its
    /// number actually changes, not 4 times a second on the same figure)
    last_value: Option<u32>,
    /// Whether the red drop dot showed at the last repaint (its appearing
    /// and its expiring both repaint even a folded pill)
    last_drop_shown: bool,
}

impl Global for History {}

/// The graph's samples, oldest first (at most [`GRAPH_SAMPLES`])
pub fn history(cx: &App) -> Vec<u32> {
    cx.try_global::<History>().map(|h| h.samples.iter().copied().collect()).unwrap_or_default()
}

pub fn is_expanded(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.expanded)
}

/// Whether the expanded card is widened into the macOS-style Large Media view.
pub fn is_media_expanded(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.expanded && i.media_expanded)
}

/// Active large media layout (`Split` dual-wing vs `Stage`).
pub fn media_layout(cx: &App) -> MediaLayout {
    cx.try_global::<Island>().map(|i| i.media_layout).unwrap_or_default()
}

/// Frame counter advancing while expanded media is actively playing.
pub fn media_anim_phase(cx: &App) -> u64 {
    cx.try_global::<Island>().map(|i| i.media_anim_phase).unwrap_or(0)
}

/// Live preview timestamp while scrubbing the media timeline slider.
pub fn scrub_preview_ms(cx: &App) -> Option<u64> {
    cx.try_global::<Island>().and_then(|i| i.scrub_preview_ms)
}

/// Live AVRCP preview value (`0..=127`) while dragging the volume bar.
pub fn volume_preview(cx: &App) -> Option<u8> {
    cx.try_global::<Island>().and_then(|i| i.volume_preview)
}

/// Whether the expanded media slider targets per-app Windows mixer instead of headphone AVRCP.
pub fn is_app_mixer_mode(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.app_mixer_mode)
}

/// Selected Windows mixer app key (or `None` to auto-match active media player).
pub fn selected_mixer_app(cx: &App) -> Option<String> {
    cx.try_global::<Island>().and_then(|i| i.selected_mixer_app.clone())
}

/// Live Windows mixer volume preview (`(key, 0..=100)`) while dragging the app volume slider.
pub fn app_volume_preview(cx: &App) -> Option<(String, u8)> {
    cx.try_global::<Island>().and_then(|i| i.app_volume_preview.clone())
}

/// Snap zone highlight active while dragging within magnetic dock range.
pub fn dragging_snap_zone(cx: &App) -> Option<SnapZone> {
    let i = cx.try_global::<Island>()?;
    if !i.dragging {
        return None;
    }
    i.snap_preview.map(|idx| if idx == 0 { SnapZone::TopCenter } else { SnapZone::EdgeOrCorner })
}

/// Refreshes interaction timestamp so the expanded card stays open during clicks.
pub fn touch_interaction(cx: &mut App) {
    island(cx).expanded_at = Some(Instant::now());
}

/// Switches between the compact card (`false`) and large macOS-style media expansion (`true`).
/// Once enabled, folding the Island back to the top pill preserves the chosen layout (`Stage` or
/// `Split`) so hovering reopens directly into that view until the user clicks Collapse/Back.
pub fn set_media_expanded(open: bool, cx: &mut App) {
    let has_media = crate::view::has_media_strip(cx);
    {
        let i = island(cx);
        i.apply_media_expanded(open, has_media);
        i.media_user_collapsed = !open && has_media;
    }
    if open && has_media && island(cx).app_mixer_mode {
        crate::state::refresh_mixer_apps(false, cx);
    }
    sync_click_through(cx);
    sync_media_ticker(cx);
    resize(cx);
    refresh(cx);
}

/// Toggles expanded media volume bar between Bluetooth AVRCP and per-app Windows mixer.
pub fn toggle_volume_target(cx: &mut App) {
    let open_mixer = {
        let i = island(cx);
        i.app_mixer_mode = !i.app_mixer_mode;
        i.app_volume_preview = None;
        i.expanded_at = Some(Instant::now());
        i.app_mixer_mode
    };
    if open_mixer {
        crate::state::refresh_mixer_apps(true, cx);
    }
    refresh(cx);
}

/// Cycles which Windows application the Island App Mixer slider controls.
pub fn cycle_selected_mixer_app(cx: &mut App) {
    let apps = crate::state::mixer_apps(cx);
    if apps.is_empty() {
        crate::state::refresh_mixer_apps(true, cx);
        return;
    }
    let media = crate::state::media_now_playing(cx);
    let cur_sel = selected_mixer_app(cx);
    let cur_idx = crate::state::pick_mixer_app(&apps, cur_sel.as_deref(), media.as_ref()).map(|(i, _)| i).unwrap_or(0);
    let next_idx = (cur_idx + 1) % apps.len();
    {
        let i = island(cx);
        i.selected_mixer_app = Some(apps[next_idx].key.clone());
        i.app_volume_preview = None;
        i.expanded_at = Some(Instant::now());
    }
    refresh(cx);
}

/// Swaps between Split Wings and Full Stage right from the expanded media header.
pub fn toggle_media_layout(cx: &mut App) {
    let next = match media_layout(cx) {
        MediaLayout::Split => MediaLayout::Stage,
        MediaLayout::Stage => MediaLayout::Split,
    };
    {
        let i = island(cx);
        i.media_layout = next;
        i.expanded_at = Some(Instant::now());
    }
    resize(cx);
    refresh(cx);
    let setting = next.as_setting().to_owned();
    crate::state::save_settings(move |s| s.island_media_layout = setting, cx);
}

fn bar_fraction(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    let width = f32::from(bounds.size.width).max(1.);
    ((f32::from(x) - f32::from(bounds.origin.x)) / width).clamp(0., 1.)
}

fn avrcp_from_fraction(frac: f32) -> u8 {
    (frac.clamp(0., 1.) * 127.).round() as u8
}

/// Starts scrubbing the media timeline bar from a mouse-down position.
pub fn begin_scrub_drag(bounds: Bounds<Pixels>, duration_ms: u64, x: Pixels, cx: &mut App) {
    if duration_ms == 0 || f32::from(bounds.size.width) <= 0. {
        return;
    }
    let frac = bar_fraction(bounds, x);
    let target_ms = ((duration_ms as f64) * f64::from(frac)).round() as u64;
    {
        let i = island(cx);
        i.control_drag = Some(ControlDrag::Scrubber(ScrubDrag { duration_ms, bounds }));
        i.scrub_preview_ms = Some(target_ms);
        i.expanded_at = Some(Instant::now());
    }
    crate::state::media_seek_ms(target_ms, cx);
    refresh(cx);
}

/// Starts adjusting headphone AVRCP volume from a mouse-down on the volume bar.
pub fn begin_volume_drag(bounds: Bounds<Pixels>, x: Pixels, cx: &mut App) {
    if f32::from(bounds.size.width) <= 0. {
        return;
    }
    let vol = avrcp_from_fraction(bar_fraction(bounds, x));
    {
        let i = island(cx);
        i.control_drag = Some(ControlDrag::Volume(VolumeDrag { bounds }));
        i.volume_preview = Some(vol);
        i.last_volume_ipc_at = Some(Instant::now());
        i.expanded_at = Some(Instant::now());
    }
    crate::state::request_volume_set(vol, cx);
    refresh(cx);
}

/// Starts adjusting a Windows application's mixer volume (`0..=100`) on drag.
pub fn begin_app_volume_drag(bounds: Bounds<Pixels>, app_key: String, x: Pixels, cx: &mut App) {
    if f32::from(bounds.size.width) <= 0. || app_key.is_empty() {
        return;
    }
    let vol = (bar_fraction(bounds, x).clamp(0., 1.) * 100.).round() as u8;
    {
        let i = island(cx);
        i.control_drag = Some(ControlDrag::AppVolume(VolumeDrag { bounds }));
        i.app_volume_preview = Some((app_key.clone(), vol));
        i.last_volume_ipc_at = Some(Instant::now());
        i.expanded_at = Some(Instant::now());
    }
    crate::state::request_app_volume_set(&app_key, Some(vol), None, cx);
    refresh(cx);
}

fn update_control_drag(drag: ControlDrag, x: Pixels, final_commit: bool, cx: &mut App) {
    match drag {
        ControlDrag::Scrubber(s) => {
            let frac = bar_fraction(s.bounds, x);
            let target_ms = ((s.duration_ms as f64) * f64::from(frac)).round() as u64;
            if final_commit {
                {
                    let i = island(cx);
                    i.control_drag = None;
                    i.scrub_preview_ms = None;
                    i.expanded_at = Some(Instant::now());
                }
                crate::state::media_seek_ms(target_ms, cx);
            } else {
                let i = island(cx);
                i.scrub_preview_ms = Some(target_ms);
                i.expanded_at = Some(Instant::now());
            }
            refresh(cx);
        }
        ControlDrag::Volume(v) => {
            let vol = avrcp_from_fraction(bar_fraction(v.bounds, x));
            let should_send = {
                let i = island(cx);
                i.expanded_at = Some(Instant::now());
                if final_commit {
                    i.control_drag = None;
                    i.volume_preview = None;
                    i.last_volume_ipc_at = Some(Instant::now());
                    true
                } else {
                    let prev = i.volume_preview;
                    i.volume_preview = Some(vol);
                    prev != Some(vol) && i.last_volume_ipc_at.is_none_or(|t| t.elapsed() >= VOLUME_DRAG_IPC_INTERVAL)
                }
            };
            if should_send {
                if !final_commit {
                    island(cx).last_volume_ipc_at = Some(Instant::now());
                }
                crate::state::request_volume_set(vol, cx);
            }
            refresh(cx);
        }
        ControlDrag::AppVolume(v) => {
            let vol = (bar_fraction(v.bounds, x).clamp(0., 1.) * 100.).round() as u8;
            let key_to_send = {
                let i = island(cx);
                i.expanded_at = Some(Instant::now());
                let key =
                    i.app_volume_preview.as_ref().map(|(k, _)| k.clone()).or_else(|| i.selected_mixer_app.clone());
                if final_commit {
                    i.control_drag = None;
                    i.app_volume_preview = None;
                    i.last_volume_ipc_at = Some(Instant::now());
                    key
                } else if let Some(ref k) = key {
                    let prev = i.app_volume_preview.as_ref().map(|(_, p)| *p);
                    i.app_volume_preview = Some((k.clone(), vol));
                    let due = prev != Some(vol)
                        && i.last_volume_ipc_at.is_none_or(|t| t.elapsed() >= VOLUME_DRAG_IPC_INTERVAL);
                    if due { Some(k.clone()) } else { None }
                } else {
                    None
                }
            };
            if let Some(app_key) = key_to_send {
                if !final_commit {
                    island(cx).last_volume_ipc_at = Some(Instant::now());
                }
                crate::state::request_app_volume_set(&app_key, Some(vol), None, cx);
            }
            refresh(cx);
        }
    }
}

/// Dynamic accent RGBA (`0xRRGGBBFF`), syncing with Windows when enabled.
pub fn accent_color(cx: &App) -> u32 {
    cx.try_global::<Island>().filter(|i| i.accent_sync).and_then(|i| i.system_accent).unwrap_or(0x67E8F9FF)
}

/// Active media tint color (`0xRRGGBBFF`), preferring album cover art when enabled.
pub fn media_accent_color(cx: &App) -> u32 {
    let use_art = cx.try_global::<Island>().is_some_and(|i| i.media_artwork_tint && !i.high_contrast);
    if use_art && let Some(tint) = crate::state::media_artwork_tint(cx) {
        return tint;
    }
    accent_color(cx)
}

/// Active scroll-wheel volume overlay percentage, if recently adjusted.
pub fn volume_flash(cx: &App) -> Option<u8> {
    cx.try_global::<Island>().and_then(|i| i.volume_flash)
}

/// Whether the island is currently visible on desktop and should receive 4 Hz `LinkSample`s.
pub fn wants_live_samples(cx: &App) -> bool {
    cx.try_global::<Island>()
        .is_none_or(|i| i.enabled && !i.hidden_for_fullscreen && !i.session_locked && !i.power_suspended)
}

/// Parses `#rrggbb` into `0xRRGGBBFF`.
fn parse_hex_rgba(hex: &str) -> Option<u32> {
    let raw = hex.trim().strip_prefix('#')?;
    if raw.len() != 6 {
        return None;
    }
    let rgb = u32::from_str_radix(raw, 16).ok()?;
    Some((rgb << 8) | 0xFF)
}

/// Base folded pill size for anchor/snap calculations (logical pixels).
fn folded_size() -> (f32, f32) {
    (ISLAND_WIDTH, ISLAND_HEIGHT)
}

/// Folded pill size factoring active compact media display (widens symmetrically around anchor).
fn folded_size_for(has_media: bool) -> (f32, f32) {
    (if has_media { ISLAND_MEDIA_PILL_WIDTH } else { ISLAND_WIDTH }, ISLAND_HEIGHT)
}

/// The expanded card's base size (logical pixels)
#[cfg(test)]
fn expanded_size() -> (f32, f32) {
    expanded_size_for(false, false, false)
}

fn expanded_size_for(has_buds: bool, has_details: bool, has_media: bool) -> (f32, f32) {
    let mut extra = 0.;
    if has_buds {
        extra += ISLAND_BUDS_EXTRA_HEIGHT;
    }
    if has_details {
        extra += ISLAND_DETAILS_EXTRA_HEIGHT;
    }
    if has_media {
        extra += ISLAND_MEDIA_EXTRA_HEIGHT;
    }
    (ISLAND_EXPANDED_WIDTH, ISLAND_EXPANDED_HEIGHT + extra)
}

impl Global for Island {}

fn island(cx: &mut App) -> &mut Island {
    cx.default_global::<Island>()
}

/// The menu card's height for `rows` action rows (logical pixels): the
/// card padding, the header, each row with its gap (the row's own
/// padding and text line — budgeted generously, because a fallback
/// font's taller line (Thai, say) otherwise pushes the last row against
/// the card's bottom edge), and the processes footer under the rows
/// (its gap and one small text line) — a menu longer than the values
/// card grows to fit
fn menu_height(rows: usize) -> f32 {
    26. + 20. + 7. + rows as f32 * 32. + rows.saturating_sub(1) as f32 * 4. + 20.
}

/// Every button the action menu can hold (Settings.island_menu picks
/// which of them, in which order — this catalog is all of them)
pub const MENU_CATALOG: [&str; 21] = [
    "main",
    "diagnostics",
    "settings",
    "codecs",
    "devices",
    "processes",
    "flyout",
    "eq_next",
    "noise_cycle",
    "low_latency",
    "mic_toggle",
    "disconnect",
    "reconnect",
    "resync",
    "output_next",
    "volume_mixer",
    "peek_toggle",
    "click_through",
    "island_top",
    "restart_island",
    "off",
];

/// The menu before any settings arrive (the same default the settings
/// carry: the everyday five — Diagnostics and the output cycler are
/// opt-in from Settings, not defaults)
const DEFAULT_MENU: [&str; 5] = ["main", "eq_next", "mic_toggle", "disconnect", "off"];

/// Whether a menu button shows in this stream state: the microphone
/// toggle and disconnect belong to a live stream, reconnect to its
/// absence, resync to a stream that is up. The island-maintenance
/// buttons (peek toggle, back-to-top, restart) and the buttons that
/// open the developer-mode screens (Diagnostics, Processes) are
/// developer-mode only: with developer mode off the main window
/// refuses those screens, so the menu must not offer them either —
/// Menu actions requiring developer mode: Peek toggle, Snap to top, and Restart island.
fn menu_visible_when(id: &str, state: StreamState, developer: bool) -> bool {
    match id {
        "mic_toggle" | "disconnect" => {
            matches!(state, StreamState::Streaming | StreamState::Connecting | StreamState::Reconnecting)
        }
        "noise_cycle" | "low_latency" => {
            matches!(state, StreamState::Streaming | StreamState::Reconnecting)
        }
        "reconnect" => matches!(state, StreamState::Idle | StreamState::Error),
        "resync" => matches!(state, StreamState::Streaming | StreamState::Reconnecting),
        "peek_toggle" | "island_top" | "restart_island" => developer,
        _ => true,
    }
}

/// The chosen menu buttons that show now, in the chosen order (unknown
/// or duplicate ids in a hand-edited settings file are dropped), at
/// most [`ipc::ISLAND_MENU_MAX`] of them
fn visible_menu(ids: &[String], state: StreamState, developer: bool) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for id in ids {
        if out.len() >= ipc::ISLAND_MENU_MAX {
            break;
        }
        if let Some(known) = MENU_CATALOG.iter().find(|c| **c == id.as_str())
            && !out.contains(known)
            && menu_visible_when(known, state, developer)
        {
            out.push(known);
        }
    }
    out
}

/// The action menu's buttons as now configured and visible (the view
/// renders them; the card's height counts them)
pub fn menu_actions(cx: &App) -> Vec<&'static str> {
    match crate::state::snapshot(cx) {
        Some(s) => {
            let buds = s.stream.buds.as_ref();
            let can_noise = buds.is_some_and(|b| !b.read_only && b.noise_modes.len() >= 2);
            let can_ll = buds.is_some_and(|b| !b.read_only && b.low_latency.is_some());
            visible_menu(&s.settings.island_menu, s.stream.state, s.settings.developer_mode)
                .into_iter()
                .filter(|id| match *id {
                    "noise_cycle" => can_noise,
                    "low_latency" => can_ll,
                    _ => true,
                })
                .collect()
        }
        None => DEFAULT_MENU.to_vec(),
    }
}

/// How many rows the action menu shows now (its card's height)
fn menu_row_count(cx: &App) -> usize {
    menu_actions(cx).len()
}

/// The island's target size now (logical pixels)
pub fn size_now(cx: &App) -> (f32, f32) {
    let has_media = crate::view::has_media_strip(cx);
    if is_expanded(cx) {
        if actions_open(cx) {
            (ISLAND_EXPANDED_WIDTH, menu_height(menu_row_count(cx)))
        } else if is_media_expanded(cx) && has_media {
            match media_layout(cx) {
                MediaLayout::Split => (ISLAND_MEDIA_SPLIT_WIDTH, ISLAND_MEDIA_SPLIT_HEIGHT),
                MediaLayout::Stage => (ISLAND_MEDIA_STAGE_WIDTH, ISLAND_MEDIA_STAGE_HEIGHT),
            }
        } else {
            expanded_size_for(crate::view::has_buds_strip(cx), crate::view::has_buds_details(cx), has_media)
        }
    } else {
        folded_size_for(has_media)
    }
}

/// Computes the clamped top-left `(x, y)` (physical px) for a pill/card window
/// of size `(w, h)` anchored at `anchor`, growing downward from top or upward
/// from the folded bottom edge when docked near the bottom of `area`.
fn fit_origin(area: native::Area, anchor: (i32, i32), (w, h): (i32, i32), grows_up: bool, folded_h: i32) -> (i32, i32) {
    let x = (anchor.0 - w / 2).clamp(area.left, (area.right - w).max(area.left));
    let y = if grows_up {
        (anchor.1 + folded_h - h).clamp(area.top, (area.bottom - h).max(area.top))
    } else {
        anchor.1.clamp(area.top, (area.bottom - h).max(area.top))
    };
    (x, y)
}

/// True when the island sits in the bottom third of its screen work area and
/// should expand upward so its card stays visible above the taskbar.
fn should_grow_up(anchor_y: i32, area: native::Area) -> bool {
    anchor_y > area.top + (area.height() * 2) / 3
}

/// Whether the island's window still exists. Checked against GPUI's window
/// registry, not by updating the window: an update also fails while the
/// window itself is on the update stack (a drag saves its place, which
/// notifies the core, which syncs the island from inside that same update),
/// and that false "closed" is what used to stack up leftover islands. A
/// native handle Windows kept on the desktop after GPUI let go of it is
/// hidden before it is forgotten, so a leftover pill can never sit beside a
/// new one.
pub fn open(cx: &mut App) -> bool {
    let (window, hwnd) = {
        let i = island(cx);
        (i.window, i.hwnd)
    };
    if window.is_some_and(|handle| cx.windows().contains(&handle)) {
        return true;
    }
    if hwnd != 0 {
        native::hide(hwnd);
    }
    let i = island(cx);
    i.window = None;
    i.hwnd = 0;
    i.shown = false;
    i.sampling = false;
    i.morphing = false;
    i.sample_seq = i.sample_seq.wrapping_add(1);
    i.anchor = None;
    *REGION.lock().unwrap_or_else(|e| e.into_inner()) = None;
    false
}

fn static_lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The summon hotkey (Settings.island_hotkey) as last attempted together with
/// `Settings.hotkeys` (so clearing a conflicting global shortcut retries
/// registration right away), plus the active hotkey registration handle.
static SUMMON_ATTEMPT: Mutex<Option<(String, std::collections::BTreeMap<String, String>)>> = Mutex::new(None);
static SUMMON_HOTKEY: Mutex<Option<win_sys::hotkey::Hotkey>> = Mutex::new(None);

/// Follows Settings.island_hotkey using an event-driven async channel (zero polling).
fn register_summon_hotkey(settings: &Settings, cx: &mut App) {
    let spec = if settings.island_enabled { settings.island_hotkey.trim().to_owned() } else { String::new() };
    let attempt_key = (spec.clone(), settings.hotkeys.clone());
    {
        let registered = static_lock(&SUMMON_HOTKEY).is_some();
        let mut attempted = static_lock(&SUMMON_ATTEMPT);
        if attempted.as_ref() == Some(&attempt_key) && (registered || spec.is_empty()) {
            return;
        }
        *attempted = Some(attempt_key);
    }
    // Dropping the old handle closes its message loop and ends its receiver task cleanly.
    *static_lock(&SUMMON_HOTKEY) = None;
    if spec.is_empty() {
        return;
    }
    match win_sys::hotkey::Hotkey::register_async(&spec) {
        Ok((hotkey, mut rx)) => {
            *static_lock(&SUMMON_HOTKEY) = Some(hotkey);
            cx.spawn(async move |cx: &mut AsyncApp| {
                while rx.recv().await.is_some() {
                    cx.update(summon);
                }
            })
            .detach();
            tracing::info!("[island] summon hotkey {spec} registered");
        }
        Err(e) => tracing::warn!("[island] summon hotkey {spec} not registered: {e}"),
    }
}

/// Redraws the island only: the other windows do not show its values, so a
/// stream update or a new sample must not repaint the whole application
fn refresh(cx: &mut App) {
    let Some(handle) = island(cx).window else { return };
    let _ = handle.update(cx, |_, window, _| window.refresh());
}

/// Public trigger to redraw the Island after async background data (e.g. `audio.mixer`) arrives.
pub fn refresh_ui(cx: &mut App) {
    refresh(cx);
}

/// Opens the KikuLink Diagnostics screen directly without closing a pinned media card.
pub fn open_diagnostics(cx: &mut App) {
    open_ui(Some("--diagnostics"));
    touch_interaction(cx);
}

/// Whether the pointer is on the island (the card's hover-only lines)
pub fn hovered(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.hovered)
}

/// Applies Windows 11 EcoQoS when the island is folded/idle or hidden (when
/// enabled by `background_eco_qos` or on battery under `battery_eco_mode`), and
/// restores OS defaults when actively expanded or animating.
fn sync_power_qos(cx: &mut App) {
    let want_eco = {
        let i = island(cx);
        let idle_or_hidden = !i.enabled
            || i.hidden_for_fullscreen
            || i.session_locked
            || i.power_suspended
            || (!i.expanded && !i.morphing);
        let allow_eco =
            i.background_eco_qos.unwrap_or(true) || (i.battery_eco_mode && win_sys::process::on_battery_power());
        idle_or_hidden && allow_eco
    };
    if island(cx).eco_qos == Some(want_eco) {
        return;
    }
    let res = if want_eco { win_sys::qos::enable_eco_qos() } else { win_sys::qos::restore_default_throttling() };
    if res.is_ok() {
        island(cx).eco_qos = Some(want_eco);
    }
}

fn sync_island_priority(cx: &mut App) {
    let eff = {
        let i = island(cx);
        if i.battery_eco_mode && win_sys::process::on_battery_power() {
            ipc::ProcessPriority::BelowNormal
        } else {
            i.configured_ui_priority
        }
    };
    if island(cx).proc_priority == Some(eff) {
        return;
    }
    let class = match eff {
        ipc::ProcessPriority::BelowNormal => win_sys::process::PriorityClass::BelowNormal,
        ipc::ProcessPriority::Normal => win_sys::process::PriorityClass::Normal,
        ipc::ProcessPriority::AboveNormal => win_sys::process::PriorityClass::AboveNormal,
        ipc::ProcessPriority::High | ipc::ProcessPriority::Realtime => win_sys::process::PriorityClass::High,
    };
    if win_sys::process::set_current_priority(class).is_ok() {
        island(cx).proc_priority = Some(eff);
    }
}

/// Applies `WS_EX_TRANSPARENT` according to Ghost click-through settings and
/// whether the user summoned or opened the menu interactively.
fn sync_click_through(cx: &mut App) {
    let (hwnd, on) = {
        let i = island(cx);
        (i.hwnd, i.click_through_active())
    };
    if hwnd != 0 {
        native::set_click_through(hwnd, on);
    }
}

/// Reads Windows accessibility animation, high contrast, and accent colour state.
fn refresh_system_preferences(cx: &mut App) {
    let reduce = !native::animations_enabled();
    if cx.reduce_motion() != reduce {
        cx.set_reduce_motion(reduce);
    }
    let hc = native::high_contrast_enabled();
    let accent = if island(cx).accent_sync {
        win_sys::accent::accent_colors().and_then(|c| parse_hex_rgba(&c.dark))
    } else {
        None
    };
    let changed = {
        let i = island(cx);
        let c = i.high_contrast != hc || i.system_accent != accent;
        i.high_contrast = hc;
        i.system_accent = accent;
        c
    };
    if changed {
        refresh(cx);
    }
}

/// Settings.island_enabled: shows the island, or takes it away
pub fn sync(settings: &Settings, cx: &mut App) {
    register_summon_hotkey(settings, cx);
    // Follow the independent UI/Island priority and power settings from the
    // Processes screen so raising audio priority never elevates the overlay.
    {
        let i = island(cx);
        i.configured_ui_priority = settings.ui_priority;
        i.background_eco_qos = Some(settings.background_eco_qos);
        i.battery_eco_mode = settings.battery_eco_mode;
    }
    sync_island_priority(cx);
    sync_power_qos(cx);
    let (existed, display_changed, place_cleared, capture_changed) = {
        let i = island(cx);
        i.peek_enabled = settings.island_peek;
        i.always_on_top = settings.island_always_on_top;
        let cap_changed = i.exclude_capture != settings.island_exclude_capture;
        i.exclude_capture = settings.island_exclude_capture;
        i.click_through = settings.island_click_through;
        i.accent_sync = settings.island_accent_sync;
        i.media_layout = MediaLayout::from_setting(&settings.island_media_layout);
        i.media_artwork_tint = settings.island_media_artwork_tint;
        i.media_auto_expand = settings.island_media_auto_expand;
        if !settings.island_media || !settings.island_enabled {
            i.media_expanded = false;
            i.media_user_collapsed = false;
            i.app_mixer_mode = false;
            i.control_drag = None;
            i.scrub_preview_ms = None;
            i.volume_preview = None;
            i.app_volume_preview = None;
        }
        i.enabled = settings.island_enabled;
        let changed = i.display != settings.island_display;
        i.display = settings.island_display.clone();
        let place = match (settings.island_x, settings.island_y) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        };
        let cleared = i.place.is_some() && place.is_none();
        i.place = place;
        (i.window.is_some(), changed, cleared, cap_changed)
    };
    refresh_system_preferences(cx);
    crate::state::sync_media_session(settings.island_enabled && settings.island_media, cx);
    if !settings.island_enabled {
        hide(cx);
        sync_power_qos(cx);
        return;
    }
    let existed = existed && open(cx);
    if !existed || !island(cx).shown {
        show(cx);
    }
    if capture_changed || !existed {
        let hwnd = island(cx).hwnd;
        let excl = island(cx).exclude_capture;
        if hwnd != 0 {
            native::set_exclude_from_capture(hwnd, excl);
        }
    }
    sync_click_through(cx);
    // A newly chosen screen moves the island there, and clearing the saved
    // place (Settings' reset) puts it back at the top center
    if (display_changed || place_cleared) && existed && !island(cx).dragging {
        move_to_display(settings, cx);
    }
    if !island(cx).morphing && island(cx).expanded {
        resize(cx);
    }
    sync_power_qos(cx);
    sync_media_ticker(cx);
    refresh(cx);
    note_stream(cx);
}

/// Makes and shows the island (where the settings put it). A hidden island
/// keeps its window: switching it off and on again reuses it, so the desktop
/// never collects a pile of leftover pills.
pub fn show(cx: &mut App) {
    if !open(cx) && !create(cx) {
        return;
    }
    let hwnd = island(cx).hwnd;
    if hwnd == 0 {
        return;
    }
    if island(cx).hidden_for_fullscreen || island(cx).session_locked || island(cx).power_suspended {
        crate::state::set_link_subscribed(false, cx);
        start_sampling(cx);
        return;
    }
    if !island(cx).shown {
        // The window opens as a pill even if it was left in another size
        {
            let i = island(cx);
            i.shown = true;
            i.hover_seq = i.hover_seq.wrapping_add(1);
            i.resize_seq = i.resize_seq.wrapping_add(1);
            i.peek_seq = i.peek_seq.wrapping_add(1);
            i.expanded = false;
            i.expanded_at = None;
            i.dragging = false;
            i.hovered = false;
            i.peeking = false;
            i.summoned_interactive = false;
            i.actions_open = false;
            i.control_drag = None;
            i.scrub_preview_ms = None;
            i.volume_preview = None;
            i.seen_state = None;
            i.seen_codec.clear();
            i.seen_noise = None;
            i.seen_low_latency = None;
        }
        // A fresh showing starts the graph fresh: samples of an earlier
        // stream must not draw as this one's past
        cx.default_global::<History>().samples.clear();
        cx.default_global::<History>().last_push = None;
        cx.default_global::<History>().peak = 0.;
        cx.default_global::<History>().last_value = None;
        cx.default_global::<History>().last_drop_shown = false;
        resize_now(cx);
        native::set_exclude_from_capture(hwnd, island(cx).exclude_capture);
        sync_click_through(cx);
        native::show(hwnd);
        native::ensure_topmost(hwnd);
        crate::state::set_link_subscribed(true, cx);
        tracing::info!("[island] shown");
    }
    start_sampling(cx);
}

/// Takes the island off the screen; its window stays alive for the next time
pub fn hide(cx: &mut App) {
    let _ = open(cx);
    crate::state::set_link_subscribed(false, cx);
    let (hwnd, shown) = {
        let i = island(cx);
        let (hwnd, shown) = (i.hwnd, i.shown);
        i.sampling = false;
        i.morphing = false;
        i.sample_seq = i.sample_seq.wrapping_add(1);
        // Stop a pending hover timer or resize frame from touching a window
        // that is about to go
        i.hover_seq = i.hover_seq.wrapping_add(1);
        i.resize_seq = i.resize_seq.wrapping_add(1);
        i.peek_seq = i.peek_seq.wrapping_add(1);
        i.expanded = false;
        i.expanded_at = None;
        i.dragging = false;
        i.hovered = false;
        i.peeking = false;
        i.summoned_interactive = false;
        i.actions_open = false;
        i.control_drag = None;
        i.scrub_preview_ms = None;
        i.volume_preview = None;
        i.shown = false;
        i.seen_state = None;
        i.seen_codec.clear();
        i.seen_noise = None;
        i.seen_low_latency = None;
        i.hidden_for_fullscreen = false;
        (hwnd, shown)
    };
    if hwnd != 0 && shown {
        // Back as a pill, not as a card
        resize_now(cx);
        native::hide(hwnd);
    }
    sync_power_qos(cx);
}

fn spawn_overlay_events(mut rx: native::OverlayEventReceiver, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(ev) = rx.recv().await {
            cx.update(|cx| handle_overlay_event(ev, cx));
        }
    })
    .detach();
}

fn handle_overlay_event(ev: native::OverlayEvent, cx: &mut App) {
    match ev {
        native::OverlayEvent::ForegroundChanged => {
            if island(cx).enabled {
                upkeep(cx);
            }
        }
        native::OverlayEvent::DisplayChanged | native::OverlayEvent::DpiChanged(_) => {
            handle_display_or_dpi_change(cx);
        }
        native::OverlayEvent::SettingChanged => {
            refresh_system_preferences(cx);
            upkeep(cx);
        }
        native::OverlayEvent::SessionLocked(locked) => {
            island(cx).session_locked = locked;
            upkeep(cx);
            sync_power_qos(cx);
        }
        native::OverlayEvent::PowerSuspended(suspended) => {
            island(cx).power_suspended = suspended;
            upkeep(cx);
            sync_power_qos(cx);
        }
        native::OverlayEvent::PowerStatusChanged => {
            sync_power_qos(cx);
        }
    }
}

fn handle_display_or_dpi_change(cx: &mut App) {
    let hwnd = island(cx).hwnd;
    if hwnd == 0 || island(cx).dragging {
        return;
    }
    *REGION.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let scale = native::dpi(hwnd).map_or(1., |d| d as f32 / 96.);
    let settings = crate::state::snapshot(cx).map(|s| s.settings);
    let preferred = settings.as_ref().and_then(|s| s.island_display.as_deref()).and_then(native::work_area_for_device);
    if let Some(anchor) = island(cx).anchor {
        let (pw, _) = folded_size();
        let w = (pw * scale).round() as i32;
        let area = preferred.or_else(|| native::work_area_at(anchor.0, anchor.1)).or_else(native::primary_work_area);
        if let Some(area) = area {
            let clamped = (
                anchor.0.clamp(area.left + w / 2, (area.right - w / 2).max(area.left + w / 2)),
                anchor.1.clamp(area.top, (area.bottom - (ISLAND_HEIGHT * scale).round() as i32).max(area.top)),
            );
            island(cx).anchor = Some(clamped);
            island(cx).grows_up = should_grow_up(clamped.1, area);
        }
    }
    resize_now(cx);
}

fn create(cx: &mut App) -> bool {
    let settings = crate::state::snapshot(cx).map(|s| s.settings);
    let (width, height) = size_now(cx);
    let saved = settings.as_ref().and_then(|s| Some((s.island_x?, s.island_y?)));
    let display = settings.as_ref().and_then(|s| s.island_display.clone());
    let exclude_capture = settings.as_ref().is_none_or(|s| s.island_exclude_capture);
    let bounds = WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let mut native_handle = 0;
    let mut scale = 1.;
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        native_handle = hwnd(window);
        scale = window.scale_factor();
        native::remove_frame(native_handle);
        native::install_borderless_client(native_handle);
        native::disable_round_corners(native_handle);
        native::hide_border(native_handle);
        native::enable_transparent_frame(native_handle);
        native::set_no_activate(native_handle, true);
        native::set_exclude_from_capture(native_handle, exclude_capture);
        window.resize(size(px(width), px(height)));
        cx.new(|cx| IslandRoot::new(window, cx))
    });
    match opened {
        Ok((handle, _)) => {
            if let Some(sub_rx) = native::install_overlay_subclass(native_handle) {
                spawn_overlay_events(sub_rx, cx);
            }
            if island(cx).win_events.is_none()
                && let Some((monitor, ev_rx)) = native::watch_foreground_events()
            {
                island(cx).win_events = Some(monitor);
                spawn_overlay_events(ev_rx, cx);
            }
            let (anchor, grows_up) = place_new(native_handle, saved, display, (width, height), scale);
            {
                let i = island(cx);
                i.window = Some(handle);
                i.hwnd = native_handle;
                i.size = (width, height);
                i.shown = false;
                i.anchor = anchor;
                i.grows_up = grows_up;
                fit_around(native_handle, anchor, (width, height), grows_up, scale);
            }
            refresh_system_preferences(cx);
            refresh(cx);
            true
        }
        Err(e) => {
            if native_handle != 0 {
                native::hide(native_handle);
            }
            tracing::error!("[island] cannot open the window: {e}");
            false
        }
    }
}

/// The point the island stays anchored on while it opens and folds: the
/// middle of its folded top edge (physical pixels).
fn anchor_now(hwnd: isize, grows_up: bool) -> Option<(i32, i32)> {
    let rect = native::outer_rect(hwnd)?;
    let scale = native::dpi(hwnd).map_or(1., |d| d as f32 / 96.);
    let folded_h = (ISLAND_HEIGHT * scale).round() as i32;
    let ax = rect.left + rect.width() / 2;
    let ay = if grows_up { rect.bottom - folded_h } else { rect.top };
    Some((ax, ay))
}

/// The last round region applied `(hwnd, w, h, radius)`, so repeated upkeep
/// calls never remake the GDI clip region unnecessarily.
static REGION: Mutex<Option<(isize, i32, i32, i32)>> = Mutex::new(None);

/// Sizes the window tightly to its pill/card around `anchor` in a single
/// `SetWindowPos`, and clips the outer window region to the exact rounded pill.
fn fit_around(hwnd: isize, anchor: Option<(i32, i32)>, (width, height): (f32, f32), grows_up: bool, scale: f32) {
    let Some(rect) = native::outer_rect(hwnd) else { return };
    let w = (width * scale).round() as i32;
    let h = (height * scale).round() as i32;
    let folded_h = (ISLAND_HEIGHT * scale).round() as i32;
    let (x, y) = match anchor {
        Some(a) => match native::work_area_at(a.0, a.1).or_else(native::primary_work_area) {
            Some(area) => fit_origin(area, a, (w, h), grows_up, folded_h),
            None => (a.0 - w / 2, if grows_up { a.1 + folded_h - h } else { a.1 }),
        },
        None => (rect.left, rect.top),
    };
    if rect.left != x || rect.top != y || rect.width() != w || rect.height() != h {
        native::set_bounds(hwnd, x, y, w, h);
    }
    let radius = ((width.min(height) / 2.).min(30.) * scale).round() as i32;
    let key = (hwnd, w, h, radius);
    let applied = REGION.lock().unwrap_or_else(|e| e.into_inner());
    if *applied == Some(key) {
        return;
    }
    drop(applied);
    let ok = native::set_round_region(hwnd, w, h, radius);
    *REGION.lock().unwrap_or_else(|e| e.into_inner()) = ok.then_some(key);
    if !ok {
        let _ = native::clear_round_region(hwnd);
        let _ = native::round_corners(hwnd);
    }
}

/// Computes the initial folded anchor `(ax, ay)` and `grows_up` from saved settings.
fn place_new(
    hwnd: isize,
    saved: Option<(i32, i32)>,
    display: Option<String>,
    (width, height): (f32, f32),
    scale: f32,
) -> (Option<(i32, i32)>, bool) {
    let Some(outer) = native::outer_rect(hwnd) else { return (None, false) };
    let client = native::client_rect(hwnd).unwrap_or(outer);
    let frame_w = (outer.width() - client.width()).max(0);
    let frame_h = (outer.height() - client.height()).max(0);
    let w = (width * scale).round() as i32 + frame_w;
    let h = (height * scale).round() as i32 + frame_h;
    let margin = (ISLAND_MARGIN * scale).round() as i32;
    let preferred = display.as_deref().and_then(native::work_area_for_device);
    let area = match preferred {
        Some(area) => area,
        None => {
            let Some(a) =
                saved.and_then(|(x, y)| native::work_area_at(x + w / 2, y + h / 2)).or_else(native::primary_work_area)
            else {
                return (None, false);
            };
            a
        }
    };
    let on_area = |x: i32, y: i32| x >= area.left && x < area.right && y >= area.top && y < area.bottom;
    let (x, y) = match saved.filter(|(x, y)| on_area(*x, *y)) {
        Some((x, y)) => {
            let x = x.clamp(area.left, (area.right - w).max(area.left));
            let y = y.clamp(area.top, (area.bottom - h).max(area.top));
            (x, y)
        }
        None => placed_xy(area, w, margin),
    };
    native::set_bounds(hwnd, x, y, w, h);
    let anchor = anchor_at(x, y, w);
    (Some(anchor), should_grow_up(anchor.1, area))
}

/// Moves the island to the top center of the screen chosen in settings.
fn move_to_display(settings: &Settings, cx: &mut App) {
    let hwnd = island(cx).hwnd;
    if hwnd == 0 {
        return;
    }
    let scale = native::dpi(hwnd).map_or(1., |dpi| dpi as f32 / 96.);
    let area =
        settings.island_display.as_deref().and_then(native::work_area_for_device).or_else(native::primary_work_area);
    let Some(area) = area else { return };
    let margin = (ISLAND_MARGIN * scale).round() as i32;
    let anchor = top_anchor(area, margin);
    island(cx).anchor = Some(anchor);
    island(cx).grows_up = should_grow_up(anchor.1, area);
    resize_now(cx);
}

/// The pointer rested on the pill: it expands (into Stage/Split directly if sticky media mode is active)
pub fn expand(cx: &mut App) {
    {
        let i = island(cx);
        if i.expanded || i.dragging || i.hidden_for_fullscreen {
            return;
        }
        i.expanded = true;
        i.expanded_at = Some(Instant::now());
    }
    sync_click_through(cx);
    sync_power_qos(cx);
    sync_media_ticker(cx);
    resize(cx);
}

/// The pointer left: the pill folds back down to the bar while preserving the
/// user's chosen large media mode (`Stage`/`Split`) for the next hover.
pub fn collapse(cx: &mut App) {
    if !island(cx).apply_collapse() {
        return;
    }
    sync_click_through(cx);
    sync_power_qos(cx);
    sync_media_ticker(cx);
    resize(cx);
}

/// Whether the right-click menu card is showing
pub fn actions_open(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.actions_open)
}

/// Right-click toggles the menu card: it opens expanded (and a live
/// activity in flight must not fold it away mid-read), folds back to the
/// values on a second right-click
pub fn toggle_actions(cx: &mut App) {
    let open = {
        let i = island(cx);
        i.actions_open = !i.actions_open;
        i.actions_open
    };
    sync_click_through(cx);
    sync_media_ticker(cx);
    if open {
        // The footer under the rows shows the processes' totals now
        crate::state::refresh_processes(cx);
        {
            let i = island(cx);
            i.peeking = false;
            i.peek_seq = i.peek_seq.wrapping_add(1);
        }
        if is_expanded(cx) {
            island(cx).expanded_at = Some(Instant::now());
            resize(cx);
        } else {
            expand(cx);
        }
    } else if is_expanded(cx) {
        resize(cx);
    } else {
        refresh(cx);
    }
}

/// Starts the window process next to this one (kikulink.exe): with no
/// argument it shows its main window, with `--diagnostics` that screen —
/// a second launch only forwards the ask to the running window and ends
fn open_ui(arg: Option<&str>) {
    let Ok(exe) = std::env::current_exe() else {
        tracing::warn!("[island] cannot find this executable to locate kikulink.exe");
        return;
    };
    let ui = exe.with_file_name("kikulink.exe");
    if !ui.is_file() {
        tracing::warn!("[island] {} is not next to this executable", ui.display());
        return;
    }
    let mut command = std::process::Command::new(&ui);
    if let Some(arg) = arg {
        command.arg(arg);
    }
    match command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => tracing::info!("[island] window process asked to show (pid {})", child.id()),
        Err(e) => tracing::warn!("[island] cannot start {}: {e}", ui.display()),
    }
}

/// One menu action, chosen in the card (view.rs) or by a tap on the pill:
/// the menu closes and the pill folds back (turning the island off goes
/// through the settings, so the window process stops this one itself)
pub fn run_action(id: &str, cx: &mut App) {
    {
        let i = island(cx);
        i.actions_open = false;
        i.peeking = false;
        i.peek_seq = i.peek_seq.wrapping_add(1);
    }
    match id {
        "diagnostics" => open_ui(Some("--diagnostics")),
        "settings" => open_ui(Some("--settings")),
        "codecs" => open_ui(Some("--codecs")),
        "devices" => open_ui(Some("--devices")),
        "processes" => open_ui(Some("--processes")),
        "flyout" => open_ui(Some("--flyout")),
        "disconnect" => crate::state::request_stream_stop(cx),
        "reconnect" => crate::state::request_stream_start(cx),
        "resync" => crate::state::request_resync(cx),
        "eq_next" => crate::state::cycle_eq_preset(cx),
        "noise_cycle" => crate::state::cycle_noise_control(cx),
        "low_latency" => crate::state::toggle_low_latency(cx),
        "volume_mixer" => crate::state::save_settings(|s| s.volume_mixer = !s.volume_mixer, cx),
        "peek_toggle" => crate::state::save_settings(|s| s.island_peek = !s.island_peek, cx),
        "click_through" => crate::state::save_settings(|s| s.island_click_through = !s.island_click_through, cx),
        "island_top" => crate::state::save_settings(
            |s| {
                s.island_x = None;
                s.island_y = None;
            },
            cx,
        ),
        "restart_island" => {
            // Ending this process is the restart: the supervisor sees the
            // exit and starts a fresh island (and counts the restart)
            cx.quit();
            return;
        }
        "output_next" => crate::state::cycle_fallback_output(cx),
        "mic_toggle" => {
            let muted = crate::state::snapshot(cx)
                .and_then(|s| {
                    let name = s.stream.profile.clone().or_else(|| s.active_profile.clone());
                    s.profiles.iter().find(|p| Some(&p.name) == name.as_ref()).map(|p| p.mic_muted)
                })
                .unwrap_or(false);
            crate::state::request_mic_muted(!muted, cx);
        }
        "off" => {
            crate::state::save_settings(|s| s.island_enabled = false, cx);
            refresh(cx);
            return;
        }
        _ => open_ui(None),
    }
    collapse(cx);
}

/// Pointer intent: wait a moment before expanding, give the pointer a moment
/// to come back before folding. The sequence number cancels the timer when a
/// newer event has already decided the question.
fn hover_changed(hovered: bool, cx: &mut App) {
    let seq = {
        let i = island(cx);
        i.hover_seq = i.hover_seq.wrapping_add(1);
        i.hovered = hovered;
        i.hover_seq
    };
    let delay = if hovered {
        HOVER_IN
    } else if island(cx).last_resize.is_some_and(|at| at.elapsed() < RESIZE_GRACE) {
        RESIZE_OUT
    } else {
        HOVER_OUT
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(delay).await;
        cx.update(|cx| {
            if cx.default_global::<Island>().hover_seq != seq {
                return;
            }
            if hovered {
                expand(cx);
            } else if !cx.default_global::<Island>().dragging {
                collapse(cx);
            }
        });
    })
    .detach();
}

/// One step of the morph spring: progress and velocity after `dt` seconds
/// chasing 1 from rest (semi-implicit Euler; frame deltas are what drive it,
/// so a slow frame just takes a bigger step instead of falling behind).
fn spring_step(progress: f32, velocity: f32, dt: f32, expanding: bool) -> (f32, f32) {
    let (stiffness, damping) =
        if expanding { (EXPAND_STIFFNESS, EXPAND_DAMPING) } else { (COLLAPSE_STIFFNESS, COLLAPSE_DAMPING) };
    let dt = dt.clamp(0.0001, 0.05);
    // Sub-stepped at 240 Hz: a long frame (a slow paint, a busy system)
    // takes several small steps instead of one coarse one, so the spring
    // feels the same at 30 fps as at 120 and never jumps or blows up
    let steps = (dt / (1.0 / 240.0)).ceil() as u32;
    let h = dt / steps as f32;
    let (mut progress, mut velocity) = (progress, velocity);
    for _ in 0..steps {
        velocity = (velocity + (stiffness * (1. - progress) - damping * velocity) * h).clamp(-50., 50.);
        progress += velocity * h;
    }
    (progress, velocity)
}

/// A resize in flight: from the size it started at to its target, on the
/// window's own frames (not a timer's), its middle on the anchor throughout.
#[derive(Clone, Copy)]
struct Morph {
    from: (f32, f32),
    target: (f32, f32),
    hwnd: isize,
    anchor: Option<(i32, i32)>,
    grows_up: bool,
    seq: u64,
    expanding: bool,
    progress: f32,
    velocity: f32,
    last: Instant,
}

/// One frame of the morph: steps the spring, resizes the window tightly to fit
/// around its anchor in one `SetWindowPos` (no white swapchain flash, no giant
/// transparent canvas), syncs GPUI's viewport, and repaints.
fn morph_step(mut morph: Morph, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let dt = now.duration_since(morph.last).as_secs_f32();
    morph.last = now;
    let (progress, velocity) = spring_step(morph.progress, morph.velocity, dt, morph.expanding);
    let settled = (progress - 1.).abs() < 0.002 && velocity.abs() < 0.03;
    morph.progress = if settled { 1. } else { progress };
    morph.velocity = velocity;
    let size_now = (
        morph.from.0 + (morph.target.0 - morph.from.0) * morph.progress,
        morph.from.1 + (morph.target.1 - morph.from.1) * morph.progress,
    );
    {
        let i = cx.default_global::<Island>();
        if i.resize_seq != morph.seq {
            return;
        }
        i.size = size_now;
        if settled {
            i.morphing = false;
        }
    }
    fit_around(morph.hwnd, morph.anchor, size_now, morph.grows_up, window.scale_factor());
    window.bounds_changed(cx);
    window.refresh();
    if settled {
        sync_power_qos(cx);
    } else {
        window.on_next_frame(move |window, cx| morph_step(morph, window, cx));
    }
}

/// Grows or folds the window on a spring around its anchor.
fn resize(cx: &mut App) {
    let target = size_now(cx);
    let (from, window, hwnd, anchor, grows_up, seq) = {
        let i = island(cx);
        i.resize_seq = i.resize_seq.wrapping_add(1);
        i.last_resize = Some(Instant::now());
        (i.size, i.window, i.hwnd, i.anchor, i.grows_up, i.resize_seq)
    };
    let Some(handle) = window else { return };
    if from == target {
        return;
    }
    if cx.reduce_motion() {
        resize_now(cx);
        return;
    }
    island(cx).morphing = true;
    sync_power_qos(cx);
    let morph = Morph {
        from,
        target,
        hwnd,
        anchor,
        grows_up,
        seq,
        expanding: target.0 * target.1 > from.0 * from.1,
        progress: 0.,
        velocity: 0.,
        last: Instant::now(),
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.update(|cx| {
            if handle
                .update(cx, |_, window, _| {
                    window.on_next_frame(move |window, cx| morph_step(morph, window, cx));
                })
                .is_err()
            {
                resize_now(cx);
            }
        });
    })
    .detach();
}

/// Immediately sets the window to its exact pill/card size around its anchor
/// and applies the rounded GDI region.
fn resize_now(cx: &mut App) {
    let (width, height) = size_now(cx);
    let (hwnd, anchor, grows_up) = {
        let i = island(cx);
        i.size = (width, height);
        i.morphing = false;
        i.resize_seq = i.resize_seq.wrapping_add(1);
        i.last_resize = Some(Instant::now());
        (i.hwnd, i.anchor, i.grows_up)
    };
    let Some(handle) = island(cx).window else { return };
    let _ = handle.update(cx, |_, window, cx| {
        fit_around(hwnd, anchor, (width, height), grows_up, window.scale_factor());
        window.bounds_changed(cx);
        window.refresh();
    });
    sync_power_qos(cx);
}

/// Whether a stream update is worth showing: the state changed, or a running
/// stream switched codec. Empty codecs are the handover between streams, and
/// the first snapshot after showing only primes the island.
fn seen_activity(previous: Option<StreamState>, previous_codec: &str, state: StreamState, codec: &str) -> bool {
    let Some(previous) = previous else { return false };
    previous != state || (state == StreamState::Streaming && !codec.is_empty() && codec != previous_codec)
}

/// Whether an earbuds ANC or Game Mode change while streaming is worth a brief
/// live-activity peek: only when a previously known value changes to another
/// known value (initial sync and disconnects never trigger an extra peek)
fn seen_buds_activity(
    prev_noise: Option<ipc::NoiseMode>,
    prev_ll: Option<bool>,
    noise: Option<ipc::NoiseMode>,
    ll: Option<bool>,
) -> bool {
    prev_noise.zip(noise).is_some_and(|(a, b)| a != b) || prev_ll.zip(ll).is_some_and(|(a, b)| a != b)
}

/// A live activity: opens the card for a moment when the stream connects,
/// disconnects or changes codec, then folds it again unless the pointer is on
/// it. The settings can turn it off; a flapping stream opens it at most once
/// every PEEK_COOLDOWN.
fn peek(cx: &mut App) {
    if native::quiet_hours_active() {
        return;
    }
    let seq = {
        let i = island(cx);
        if !i.peek_enabled
            || i.expanded
            || i.dragging
            || i.hidden_for_fullscreen
            || i.session_locked
            || i.power_suspended
            || i.last_peek.is_some_and(|at| at.elapsed() < PEEK_COOLDOWN)
        {
            return;
        }
        let now = Instant::now();
        i.last_peek = Some(now);
        i.expanded_at = Some(now);
        i.peeking = true;
        i.peek_seq = i.peek_seq.wrapping_add(1);
        i.expanded = true;
        i.peek_seq
    };
    sync_power_qos(cx);
    resize(cx);
    arm_peek_timers(seq, cx);
}

/// A peek's two timers: the fold at the end of its moment (unless the
/// pointer is on the card), and the short tick that moves its progress
/// bar. A newer peek (or a summon, or a hide) supersedes both by sequence
fn arm_peek_timers(seq: u64, cx: &mut App) {
    let peek_duration = Duration::from_millis(ISLAND_PEEK_TIME_MS);
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(peek_duration).await;
        cx.update(|cx| {
            let (hovered, dragging) = {
                let i = cx.default_global::<Island>();
                // A newer peek or a hide has taken over
                if i.peek_seq != seq {
                    return;
                }
                i.peeking = false;
                (i.hovered, i.dragging)
            };
            if !hovered && !dragging {
                collapse(cx);
            }
        });
    })
    .detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let showing = cx.update(|cx| {
                let i = cx.default_global::<Island>();
                i.peek_seq == seq && i.peeking
            });
            if !showing {
                break;
            }
            cx.update(refresh);
        }
    })
    .detach();
}

/// How much of a live activity's moment is left (1 at its start, 0 at its
/// fold), while one shows: the card's progress bar reads it
pub fn peek_remaining(cx: &App) -> Option<f32> {
    let i = cx.try_global::<Island>()?;
    if !i.peeking {
        return None;
    }
    let total = Duration::from_millis(ISLAND_PEEK_TIME_MS).as_secs_f32();
    let left = total - i.expanded_at?.elapsed().as_secs_f32();
    Some((left / total).clamp(0., 1.))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Summon {
    Fold,
    Open(u64),
    Nothing,
}

impl Island {
    fn click_through_active(&self) -> bool {
        self.click_through
            && !self.summoned_interactive
            && !self.actions_open
            && !(self.expanded && self.media_expanded)
    }

    fn apply_media_expanded(&mut self, open: bool, has_media: bool) {
        self.media_expanded = open && has_media;
        self.control_drag = None;
        self.scrub_preview_ms = None;
        self.volume_preview = None;
        self.peeking = false;
        self.peek_seq = self.peek_seq.wrapping_add(1);
        self.expanded_at = Some(Instant::now());
    }

    fn apply_collapse(&mut self) -> bool {
        if !self.expanded || self.dragging || self.peeking {
            return false;
        }
        self.expanded = false;
        self.expanded_at = None;
        self.actions_open = false;
        self.control_drag = None;
        self.scrub_preview_ms = None;
        self.volume_preview = None;
        self.app_volume_preview = None;
        self.summoned_interactive = false;
        true
    }

    fn should_auto_collapse(&self, after: Duration) -> bool {
        self.expanded
            && !self.dragging
            && self.control_drag.is_none()
            && self.expanded_at.is_some_and(|at| at.elapsed() >= after)
    }

    fn apply_summon(&mut self) -> Summon {
        if !self.enabled || self.hidden_for_fullscreen || self.session_locked || self.power_suspended || self.dragging {
            Summon::Nothing
        } else if self.peeking {
            self.peeking = false;
            self.summoned_interactive = false;
            self.peek_seq = self.peek_seq.wrapping_add(1);
            Summon::Fold
        } else if self.expanded {
            Summon::Nothing
        } else {
            let now = Instant::now();
            self.last_peek = Some(now);
            self.expanded_at = Some(now);
            self.peeking = true;
            self.expanded = true;
            self.summoned_interactive = true;
            self.peek_seq = self.peek_seq.wrapping_add(1);
            Summon::Open(self.peek_seq)
        }
    }
}

/// The summon hotkey pressed: open the card for its peek moment anywhere
/// (the cooldown does not apply — the user asked), or fold a peeking card
/// back on a second press
pub fn summon(cx: &mut App) {
    let action = island(cx).apply_summon();
    match action {
        Summon::Fold => {
            sync_click_through(cx);
            collapse(cx);
        }
        Summon::Open(seq) => {
            sync_click_through(cx);
            sync_power_qos(cx);
            resize(cx);
            arm_peek_timers(seq, cx);
        }
        Summon::Nothing => {}
    }
}

/// Flashes a compact volume percent indicator on the island for `VOLUME_FLASH_DURATION`.
pub fn note_volume_flash(percent: u8, cx: &mut App) {
    let seq = {
        let i = island(cx);
        i.volume_flash = Some(percent.min(100));
        i.volume_seq = i.volume_seq.wrapping_add(1);
        i.volume_seq
    };
    refresh(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(VOLUME_FLASH_DURATION).await;
        cx.update(|cx| {
            let i = cx.default_global::<Island>();
            if i.volume_seq == seq {
                i.volume_flash = None;
                refresh(cx);
            }
        });
    })
    .detach();
}

/// Called when active Windows SMTC media changes so folded/expanded pill adjusts
/// cleanly and live timeline/equalizer ticker starts or stops to match.
pub fn note_media_changed(cx: &mut App) {
    let has_media = crate::view::has_media_strip(cx);
    let playing = has_media && crate::state::media_now_playing(cx).is_some_and(|m| m.playing);
    let track = crate::state::media_now_playing(cx).map(|m| media_track_key(&m));
    {
        let i = island(cx);
        if i.expanded && track.is_some() && i.last_media_track != track {
            i.expanded_at = Some(Instant::now());
        }
        i.last_media_track = track;
        if !has_media {
            i.media_user_collapsed = false;
            i.control_drag = None;
            i.scrub_preview_ms = None;
            i.app_volume_preview = None;
        } else if playing
            && i.media_auto_expand
            && !i.media_user_collapsed
            && !i.media_expanded
            && !i.actions_open
            && !i.hidden_for_fullscreen
            && !i.dragging
            && i.enabled
        {
            i.expanded = true;
            i.apply_media_expanded(true, true);
        }
    }
    sync_click_through(cx);
    if island(cx).media_expanded && island(cx).app_mixer_mode {
        crate::state::refresh_mixer_apps(false, cx);
    }
    sync_power_qos(cx);
    sync_media_ticker(cx);
    if !island(cx).morphing && !island(cx).dragging {
        resize(cx);
    }
    refresh(cx);
}

fn wants_media_tick(cx: &App) -> bool {
    let i = cx.try_global::<Island>();
    i.is_some_and(|i| {
        i.enabled
            && i.shown
            && !i.hidden_for_fullscreen
            && !i.session_locked
            && !i.power_suspended
            && i.expanded
            && !i.actions_open
    }) && crate::view::has_media_strip(cx)
        && crate::state::media_now_playing(cx).is_some_and(|m| m.playing)
}

/// Drives timeline seconds & animated equalizer bars at 5 Hz strictly while
/// an expanded island shows actively playing media (zero background polling when idle/folded).
fn sync_media_ticker(cx: &mut App) {
    let want = wants_media_tick(cx);
    if !want {
        let i = island(cx);
        i.media_ticking = false;
        i.media_tick_seq = i.media_tick_seq.wrapping_add(1);
        return;
    }
    if island(cx).media_ticking {
        return;
    }
    let seq = {
        let i = island(cx);
        i.media_ticking = true;
        i.media_tick_seq = i.media_tick_seq.wrapping_add(1);
        i.media_tick_seq
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            let interval = cx
                .update(|cx| if cx.reduce_motion() { MEDIA_TICK_REDUCED_MOTION_INTERVAL } else { MEDIA_TICK_INTERVAL });
            cx.background_executor().timer(interval).await;
            let keep = cx.update(|cx| {
                let seq_ok = cx.default_global::<Island>().media_tick_seq == seq;
                if !seq_ok || !wants_media_tick(cx) {
                    cx.default_global::<Island>().media_ticking = false;
                    return false;
                }
                let i = cx.default_global::<Island>();
                i.media_anim_phase = i.media_anim_phase.wrapping_add(1);
                refresh(cx);
                true
            });
            if !keep {
                break;
            }
        }
    })
    .detach();
}

/// How far above the alert threshold the RSSI must recover before the
/// weak-signal peek can fire again (the core balloon's re-arm margin)
const SIGNAL_REARM_MARGIN: i32 = 5;

/// A link sample's RSSI (state.rs): at or below the alert threshold the
/// card opens for a moment (a weak signal is worth seeing at once), once
/// until the signal recovers past the margin — the core balloon's rule
pub fn note_signal_rssi(rssi: i32, cx: &mut App) {
    let threshold = crate::state::snapshot(cx).map(|s| s.settings.signal_alert_threshold).unwrap_or(0);
    let due = {
        let i = island(cx);
        i.seen_rssi = Some(rssi);
        if rssi >= threshold + SIGNAL_REARM_MARGIN {
            i.signal_warned = false;
            false
        } else if rssi <= threshold && !i.signal_warned {
            i.signal_warned = true;
            true
        } else {
            false
        }
    };
    if due {
        peek(cx);
    }
}

/// A battery sighting (state.rs): falling to the low percent opens the
/// card for a moment, where the battery chip shows it
pub fn note_battery(level: u8, low_percent: u8, critical_percent: u8, cx: &mut App) {
    let previous = island(cx).seen_battery.replace(level);
    let crossed = |threshold: u8| previous.is_some_and(|p| p > threshold && level <= threshold);
    if (low_percent > 0 && crossed(low_percent)) || (critical_percent > 0 && crossed(critical_percent)) {
        peek(cx);
    }
}

/// Reads the stream's state and codec once per core update and starts a live
/// activity when they changed. The snapshot is small enough to read here; the
/// island's page reads it anyway when it draws.
fn note_stream(cx: &mut App) {
    let (state, codec, noise, low_latency) = {
        let Some(snapshot) = crate::state::snapshot(cx) else { return };
        let buds = snapshot.stream.buds.as_ref();
        (
            snapshot.stream.state,
            snapshot.stream.info.as_ref().map(|i| i.codec.clone()).unwrap_or_default(),
            buds.and_then(|b| b.noise),
            buds.and_then(|b| b.low_latency),
        )
    };
    let (previous, previous_codec, prev_noise, prev_ll) = {
        let i = island(cx);
        (i.seen_state, i.seen_codec.clone(), i.seen_noise, i.seen_low_latency)
    };
    let activity = seen_activity(previous, &previous_codec, state, &codec)
        || (state == StreamState::Streaming && seen_buds_activity(prev_noise, prev_ll, noise, low_latency));
    {
        let i = island(cx);
        i.seen_state = Some(state);
        i.seen_codec = codec;
        if state == StreamState::Streaming {
            if noise.is_some() {
                i.seen_noise = noise;
            }
            if low_latency.is_some() {
                i.seen_low_latency = low_latency;
            }
        } else {
            i.seen_noise = None;
            i.seen_low_latency = None;
        }
    }
    if activity {
        peek(cx);
    } else if !island(cx).morphing && island(cx).expanded {
        resize(cx);
    }
}

/// The place the island was dragged to (physical pixels) is kept. The folded
/// pill's top-left is saved, even when the card is what was dragged: the pill
/// must come back where the card's middle was, not where its wide corner was.
pub fn remember_place(cx: &mut App) {
    let (hwnd, anchor) = {
        let Some(i) = cx.try_global::<Island>() else { return };
        (i.hwnd, i.anchor)
    };
    let (Some(anchor), Some(rect), Some(client)) = (anchor, native::outer_rect(hwnd), native::client_rect(hwnd)) else {
        return;
    };
    let scale = native::dpi(hwnd).map_or(1., |dpi| dpi as f32 / 96.);
    // The invisible frame Windows keeps around the page
    let frame_w = (rect.width() - client.width()).max(0);
    let (logical_w, _) = folded_size();
    let folded_w = (logical_w * scale).round() as i32 + frame_w;
    let (x, y) = (anchor.0 - folded_w / 2, anchor.1);
    // The screen it was dropped on becomes the chosen screen, so the
    // settings show where the island now lives (an anchor flush on a
    // screen's right/bottom edge is clamped inside it for the lookup)
    let device = native::work_area_at(anchor.0, anchor.1)
        .and_then(|a| {
            native::device_at_point(
                anchor.0.clamp(a.left, (a.right - 1).max(a.left)),
                anchor.1.clamp(a.top, (a.bottom - 1).max(a.top)),
            )
        })
        .or_else(|| native::device_at_point(anchor.0, anchor.1));
    crate::state::save_settings(
        move |s| {
            s.island_display = device;
            s.island_x = Some(x);
            s.island_y = Some(y);
        },
        cx,
    );
}

/// Lightweight background timer: handles auto-collapse, drop-dot expiry, and
/// fallback bitrate sampling. Foreground, display, DPI, lock, and suspend transitions
/// are driven immediately by Win32 hooks without timer polling.
fn start_sampling(cx: &mut App) {
    if island(cx).sampling {
        return;
    }
    let seq = {
        let i = island(cx);
        i.sampling = true;
        i.sample_seq = i.sample_seq.wrapping_add(1);
        i.sample_seq
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            let every = cx.update(|cx| {
                let i = island(cx);
                if i.expanded { SAMPLE_EXPANDED } else { SAMPLE_SLOW }
            });
            cx.background_executor().timer(every).await;
            let alive = cx.update(|cx| {
                if cx.default_global::<Island>().sample_seq != seq {
                    return false;
                }
                if !open(cx) || !cx.default_global::<Island>().enabled {
                    cx.default_global::<Island>().sampling = false;
                    return false;
                }
                upkeep(cx);
                sample(cx);
                true
            });
            if !alive {
                break;
            }
        }
    })
    .detach();
}

/// How fast the graph's scale lets go of a peak, per pushed sample (at
/// 4 a second a spike halves in about 6 s instead of vanishing next frame)
const PEAK_DECAY: f64 = 0.97;

/// The graph's next scale: the window's own peak, decaying slowly toward
/// it — the bars rescale gradually instead of jumping when one spike
/// enters or leaves the window
fn smoothed_peak(previous: f64, window_max: f64) -> f64 {
    (previous * PEAK_DECAY).max(window_max).max(1.)
}

/// The graph's current scale (see smoothed_peak)
pub fn peak_kbps(cx: &App) -> f64 {
    cx.try_global::<History>().map_or(1., |h| h.peak.max(1.))
}

/// One bit rate onto the graph's history
fn push_sample(cx: &mut App, bitrate: u32) {
    let h = cx.default_global::<History>();
    h.samples.push_back(bitrate);
    while h.samples.len() > GRAPH_SAMPLES {
        h.samples.pop_front();
    }
    let window_max = h.samples.iter().copied().max().unwrap_or(0) as f64;
    h.peak = smoothed_peak(h.peak, window_max);
    h.last_push = Some(Instant::now());
}

/// A live bitrate from a link sample (4 a second, as the diagnostics chart
/// draws): onto the graph at once, and the island alone repaints so the
/// number follows it
pub fn note_live_bitrate(bitrate: u32, cx: &mut App) {
    push_sample(cx, bitrate);
    // Expanded, the graph moves with every sample and always repaints;
    // folded, the pill's number only changes when the figure does (a
    // steady stream would otherwise repaint it 4 times a second)
    let changed = cx.default_global::<History>().last_value.replace(bitrate) != Some(bitrate);
    let recent = crate::state::drops_recent(cx);
    let shown = cx.default_global::<History>().last_drop_shown;
    if shown != recent {
        cx.default_global::<History>().last_drop_shown = recent;
    }
    if is_expanded(cx) || changed || shown != recent {
        refresh(cx);
    }
}

/// The timer's share: while link samples are arriving they already push
/// and repaint, so this only fills a gap (before the first sample, or a
/// core that sends none) from the snapshot's configured bitrate
fn sample(cx: &mut App) {
    // Hidden for a fullscreen/share app: the loop only has to notice the
    // way back (upkeep did), sampling samples nobody sees is wasted work
    if island(cx).hidden_for_fullscreen {
        return;
    }
    let live = cx.default_global::<History>().last_push.is_some_and(|at| at.elapsed() < Duration::from_secs(1));
    if !live {
        let bitrate = crate::state::live_bitrate_kbps(cx).unwrap_or_else(|| {
            crate::state::snapshot(cx).and_then(|s| s.stream.info.as_ref().map(|i| i.bitrate_kbps)).unwrap_or(0)
        });
        push_sample(cx, bitrate);
    }
    // The drop dot expiring repaints even a folded pill (no sample may
    // arrive to notice it, and the timer is what is awake anyway)
    let recent = crate::state::drops_recent(cx);
    if cx.default_global::<History>().last_drop_shown != recent {
        cx.default_global::<History>().last_drop_shown = recent;
        refresh(cx);
    }
    if is_expanded(cx) {
        refresh(cx);
    }
}

/// Whether the island steps aside for what is in front: a fullscreen app,
/// this app's own window, or a screen-share/meeting app (when capture exclusion
/// `WDA_EXCLUDEFROMCAPTURE` is off).
fn island_should_hide(
    fullscreen: bool,
    own_app: bool,
    share_app: bool,
    always_on_top: bool,
    capture_excluded: bool,
) -> bool {
    !always_on_top && (fullscreen || own_app || (share_app && !capture_excluded))
}

/// Folded and untouched this long, the island hands its idle pages back to
/// Windows (they fault back on the next paint). The pill is the one KikuLink
/// window that stays on screen all day, so its resident set is the one worth
/// shrinking; a hover, expansion, drag or peek re-arms the count.
const IDLE_TRIM_AFTER: Duration = Duration::from_secs(45);

fn sync_idle_trim(cx: &mut App) {
    let active = {
        let i = island(cx);
        !i.enabled || i.expanded || i.hovered || i.dragging || i.morphing || i.peeking || i.actions_open
    };
    let i = island(cx);
    if active {
        i.folded_since = None;
        i.trimmed = false;
        return;
    }
    let since = *i.folded_since.get_or_insert_with(Instant::now);
    if !i.trimmed && since.elapsed() >= IDLE_TRIM_AFTER {
        // One attempt per folded stretch, success or not: retrying every
        // upkeep tick on a machine where the trim is refused would only
        // spam the log (the UI's hidden trim does the same)
        island(cx).trimmed = true;
        match win_sys::process::trim_working_set() {
            Ok(()) => tracing::debug!("[island] idle trim: working set released"),
            Err(e) => tracing::debug!("[island] idle trim skipped: {e}"),
        }
    }
}

/// Evaluates topmost, fullscreen/session hiding, auto-collapse, and stalled morph recovery.
fn upkeep(cx: &mut App) {
    let (hwnd, fullscreen, session_blocked) = {
        let i = island(cx);
        if i.hwnd == 0 {
            return;
        }
        (i.hwnd, native::fullscreen_app_active(i.hwnd), i.session_locked || i.power_suspended)
    };
    sync_idle_trim(cx);
    sync_island_priority(cx);
    sync_power_qos(cx);
    let auto_collapse_duration = Duration::from_secs(ISLAND_AUTO_COLLAPSE_SECONDS);
    if island(cx).should_auto_collapse(auto_collapse_duration) {
        {
            let i = island(cx);
            i.peeking = false;
            i.peek_seq = i.peek_seq.wrapping_add(1);
        }
        collapse(cx);
    }
    let (own_app, share_app) = crate::state::foreground_flags();
    let hide = session_blocked
        || island_should_hide(fullscreen, own_app, share_app, island(cx).always_on_top, island(cx).exclude_capture);
    if hide && !island(cx).hidden_for_fullscreen {
        {
            let i = island(cx);
            i.hidden_for_fullscreen = true;
            i.hover_seq = i.hover_seq.wrapping_add(1);
            i.peek_seq = i.peek_seq.wrapping_add(1);
            i.expanded = false;
            i.expanded_at = None;
            i.hovered = false;
            i.peeking = false;
            i.summoned_interactive = false;
            i.actions_open = false;
            i.control_drag = None;
            i.scrub_preview_ms = None;
            i.volume_preview = None;
        }
        crate::state::set_link_subscribed(false, cx);
        resize_now(cx);
        native::hide(hwnd);
        island(cx).shown = false;
        sync_power_qos(cx);
        sync_media_ticker(cx);
        return;
    }
    let stalled = {
        let target = size_now(cx);
        let i = island(cx);
        i.morphing && i.last_resize.is_some_and(|at| at.elapsed() > Duration::from_secs(2)) && i.size != target
    };
    if stalled {
        tracing::debug!("[island] morph stalled; snapping to size");
        resize_now(cx);
    }
    if !hide && island(cx).hidden_for_fullscreen {
        {
            let i = island(cx);
            i.hidden_for_fullscreen = false;
            i.expanded = false;
            i.expanded_at = None;
        }
        resize_now(cx);
        native::set_exclude_from_capture(hwnd, island(cx).exclude_capture);
        sync_click_through(cx);
        native::show(hwnd);
        native::ensure_topmost(hwnd);
        island(cx).shown = true;
        crate::state::set_link_subscribed(true, cx);
        sync_power_qos(cx);
        sync_media_ticker(cx);
    }
    if !island(cx).hidden_for_fullscreen && island(cx).shown {
        native::ensure_topmost(hwnd);
        if !island(cx).morphing && !island(cx).dragging {
            native::hide_border(hwnd);
            let (width, height) = size_now(cx);
            let (anchor, grows_up) = {
                let i = island(cx);
                (i.anchor, i.grows_up)
            };
            let scale = native::dpi(hwnd).map_or(1., |d| d as f32 / 96.);
            fit_around(hwnd, anchor, (width, height), grows_up, scale);
        }
    }
}

/// A press and release within this many physical pixels of where the
/// island's anchor was at the press is a tap, not a drag (the native move
/// loop shifts the window by at most a pixel or two for a tap)
fn is_tap(from: (i32, i32), to: (i32, i32)) -> bool {
    (from.0 - to.0).abs().max((from.1 - to.1).abs()) <= 8
}

/// Where a dropped pill docks: the top-lefts (physical pixels) of the
/// folded pill flush at its screen's edge-centers and corners, margin in
fn snap_targets(area: native::Area, folded_w: i32, folded_h: i32, margin: i32) -> [(i32, i32); 8] {
    let center_x = (area.left + area.right - folded_w) / 2;
    let center_y = (area.top + area.bottom - folded_h) / 2;
    let right_x = area.right - folded_w - margin;
    let bottom_y = area.bottom - folded_h - margin;
    [
        (center_x, area.top + margin),
        (area.left + margin, area.top + margin),
        (right_x, area.top + margin),
        (area.left + margin, center_y),
        (right_x, center_y),
        (center_x, bottom_y),
        (area.left + margin, bottom_y),
        (right_x, bottom_y),
    ]
}

/// Nearest snap target `(target_index, anchor)` within `SNAP_DIST` for the folded pill.
fn nearest_snap_target(hwnd: isize, anchor: (i32, i32)) -> Option<(usize, (i32, i32))> {
    let (Some(rect), Some(client)) = (native::outer_rect(hwnd), native::client_rect(hwnd)) else { return None };
    let scale = native::dpi(hwnd).map_or(1., |dpi| dpi as f32 / 96.);
    let frame_w = (rect.width() - client.width()).max(0);
    let frame_h = (rect.height() - client.height()).max(0);
    let (logical_w, logical_h) = folded_size();
    let folded_w = (logical_w * scale).round() as i32 + frame_w;
    let folded_h = (logical_h * scale).round() as i32 + frame_h;
    let area = native::work_area_at(anchor.0, anchor.1).or_else(native::primary_work_area)?;
    let margin = (ISLAND_MARGIN * scale).round() as i32;
    let tl = (anchor.0 - folded_w / 2, anchor.1);
    let mut best: Option<(i32, usize, (i32, i32))> = None;
    for (idx, target) in snap_targets(area, folded_w, folded_h, margin).into_iter().enumerate() {
        let dist = (target.0 - tl.0).abs().max((target.1 - tl.1).abs());
        if dist <= SNAP_DIST && best.is_none_or(|(b, _, _)| dist < b) {
            best = Some((dist, idx, target));
        }
    }
    best.map(|(_, idx, (x, y))| (idx, (x + folded_w / 2, y)))
}

/// The anchor a dropped island docks at: let go within SNAP_DIST of a
/// snap target's top-left, the folded pill lands flush there; anywhere
/// else the anchor stands (a free place, saved as dragged)
fn snapped_anchor(hwnd: isize, anchor: (i32, i32)) -> (i32, i32) {
    nearest_snap_target(hwnd, anchor).map_or(anchor, |(_, a)| a)
}

/// What the island's window holds: its page, and the drag in progress
struct IslandRoot {
    saved_at: Instant,
    /// Where the island's anchor was when the current press began: a
    /// press that ends within a few pixels of it was a tap, not a drag
    down_anchor: Option<(i32, i32)>,
    /// When the current press began: a still press held past LONG_PRESS
    /// opens the menu instead of the window
    down_at: Option<Instant>,
    _bounds: Subscription,
}

impl IslandRoot {
    fn new(window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> IslandRoot {
        let bounds = cx.observe_window_bounds(window, |this, _, cx| {
            let (dragging, hwnd, grows_up) = {
                let i = island(cx);
                (i.dragging, i.hwnd, i.grows_up)
            };
            if dragging {
                let next_anchor = anchor_now(hwnd, grows_up);
                let next_snap = next_anchor.and_then(|a| nearest_snap_target(hwnd, a).map(|(idx, _)| idx));
                let snap_changed = {
                    let i = island(cx);
                    i.anchor = next_anchor;
                    let changed = i.snap_preview != next_snap;
                    i.snap_preview = next_snap;
                    changed
                };
                if snap_changed {
                    refresh(cx);
                }
                if this.saved_at.elapsed() >= DRAG_SAVE_EVERY {
                    this.saved_at = Instant::now();
                    remember_place(cx);
                }
            }
        });
        IslandRoot { saved_at: Instant::now(), down_anchor: None, down_at: None, _bounds: bounds }
    }

    fn finish_drag(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let (hwnd, grows_up) = {
            let i = island(cx);
            i.dragging = false;
            i.snap_preview = None;
            (i.hwnd, i.grows_up)
        };
        let now_anchor = anchor_now(hwnd, grows_up);
        island(cx).anchor = now_anchor;
        // Pull down (or pull up when bottom-docked) opens the card where it lands.
        let pulled_down = match (self.down_anchor, now_anchor) {
            (Some((fx, fy)), Some((tx, ty))) if !island(cx).expanded && (tx - fx).abs() <= 16 => {
                if grows_up {
                    fy - ty >= PULL_DOWN_MIN
                } else {
                    ty - fy >= PULL_DOWN_MIN
                }
            }
            _ => false,
        };
        let tapped = match (self.down_anchor, now_anchor) {
            (Some(from), Some(to)) => is_tap(from, to),
            _ => false,
        };
        let held = self.down_at.is_some_and(|at| at.elapsed() >= LONG_PRESS);
        self.down_anchor = None;
        self.down_at = None;
        if tapped && !island(cx).actions_open {
            if held {
                toggle_actions(cx);
            } else {
                run_action("main", cx);
            }
            return;
        }
        if pulled_down {
            if let Some(a) = now_anchor
                && let Some(area) = native::work_area_at(a.0, a.1).or_else(native::primary_work_area)
            {
                island(cx).grows_up = should_grow_up(a.1, area);
            }
            expand(cx);
            self.saved_at = Instant::now();
            remember_place(cx);
            return;
        }
        if let Some(anchor) = now_anchor {
            let snapped = snapped_anchor(hwnd, anchor);
            if snapped != anchor {
                island(cx).anchor = Some(snapped);
            }
            let effective_anchor = island(cx).anchor.unwrap_or(anchor);
            if let Some(area) =
                native::work_area_at(effective_anchor.0, effective_anchor.1).or_else(native::primary_work_area)
            {
                island(cx).grows_up = should_grow_up(effective_anchor.1, area);
            }
            resize_now(cx);
        }
        if island(cx).expanded {
            island(cx).expanded_at = Some(Instant::now());
        }
        self.saved_at = Instant::now();
        remember_place(cx);
    }
}

impl Render for IslandRoot {
    fn render(&mut self, window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        let (target_width, target_height) = size_now(cx);
        let (morphing, cur_size, grows_up, hc, snap_active, expanded_media) = {
            let i = island(cx);
            let s = if i.size.0 > 0. && i.size.1 > 0. { i.size } else { (target_width, target_height) };
            (
                i.morphing,
                s,
                i.grows_up,
                i.high_contrast,
                i.dragging && i.snap_preview.is_some(),
                i.expanded && i.media_expanded,
            )
        };
        let viewport = window.viewport_size();
        let (root_w, root_h) =
            if morphing { (viewport.width, viewport.height) } else { (px(target_width), px(target_height)) };
        let (draw_w, draw_h) = if morphing { cur_size } else { (target_width, target_height) };
        let radius = (draw_w.min(draw_h) / 2.).min(30.);
        let media_accent = media_accent_color(cx);
        let rim = if hc {
            0xFFFFFFCC
        } else if snap_active {
            (accent_color(cx) & 0xFFFFFF00) | 0xDD
        } else if expanded_media {
            (media_accent & 0xFFFFFF00) | 0x42
        } else {
            0xFFFFFF18
        };

        div()
            .id("island-root")
            .flex()
            .w(root_w)
            .h(root_h)
            .justify_center()
            .when(grows_up, |d| d.items_end())
            .when(!grows_up, |d| d.items_start())
            .rounded(px(radius))
            .border_1()
            .border_color(gpui_kit::rgba(rim))
            .bg(gpui_kit::rgba(0x000000FF))
            .text_color(gpui_kit::rgba(0xF4F7FCFF))
            .text_size(theme::FS_SMALL)
            .font_family(theme::FONT)
            .overflow_hidden()
            .on_hover(|hovered, _, cx| hover_changed(*hovered, cx))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(drag) = island(cx).control_drag {
                    let final_commit = event.pressed_button != Some(gpui_kit::MouseButton::Left);
                    update_control_drag(drag, event.position.x, final_commit, cx);
                    return;
                }
                if island(cx).dragging && event.pressed_button != Some(gpui_kit::MouseButton::Left) {
                    this.finish_drag(cx);
                }
                let i = island(cx);
                if i.expanded {
                    i.expanded_at = Some(Instant::now());
                }
            }))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if island(cx).actions_open {
                        return;
                    }
                    this.down_anchor = island(cx).anchor;
                    this.down_at = Some(Instant::now());
                    {
                        let i = island(cx);
                        i.dragging = true;
                        i.hover_seq = i.hover_seq.wrapping_add(1);
                    }
                    this.saved_at = Instant::now();
                    window.start_window_move();
                }),
            )
            .on_mouse_down(gpui_kit::MouseButton::Right, cx.listener(|_, _, _, cx| toggle_actions(cx)))
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if let Some(drag) = island(cx).control_drag {
                        update_control_drag(drag, event.position.x, true, cx);
                        return;
                    }
                    if island(cx).dragging {
                        this.finish_drag(cx);
                    }
                }),
            )
            .on_scroll(|event: &ScrollEvent, _, cx| {
                let dy = match event.delta {
                    ScrollDelta::Lines(p) => p.y,
                    ScrollDelta::Pixels(p) => f32::from(p.y) / 24.,
                };
                if dy.abs() < 0.01 {
                    return;
                }
                if event.source == ScrollSource::Touch {
                    let grows_up = island(cx).grows_up;
                    let should_open = if grows_up { dy > 0. } else { dy < 0. };
                    if should_open {
                        expand(cx);
                    } else {
                        let i = island(cx);
                        i.peeking = false;
                        collapse(cx);
                    }
                    return;
                }
                if island(cx).last_wheel_at.is_some_and(|at| at.elapsed() < WHEEL_STEP_INTERVAL) {
                    return;
                }
                island(cx).last_wheel_at = Some(Instant::now());
                let delta = if dy > 0. { 4 } else { -4 };
                crate::state::request_volume_step(delta, cx);
            })
            .child(
                div()
                    .flex_none()
                    .w(px((target_width - 2.).max(0.)))
                    .h(px((target_height - 2.).max(0.)))
                    .overflow_hidden()
                    .child(view::view(cx)),
            )
    }
}

#[cfg(feature = "island-shot")]
pub(crate) fn open_shot_window(width: f32, height: f32, cx: &mut App) -> Result<AnyWindowHandle, String> {
    let bounds = WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
        window.resize(size(px(width), px(height)));
        cx.new(|cx| IslandRoot::new(window, cx))
    })
    .map_err(|e| e.to_string())?;
    island(cx).window = Some(handle);
    Ok(handle)
}

/// What an island-shot scenario asks the island to show
#[cfg(feature = "island-shot")]
pub(crate) struct ShotConfig<'a> {
    pub expanded: bool,
    pub media_expanded: bool,
    pub media_layout: MediaLayout,
    pub app_mixer_mode: bool,
    pub hovered: bool,
    pub actions_open: bool,
    pub volume_flash: Option<u8>,
    pub samples: &'a [u32],
}

#[cfg(feature = "island-shot")]
pub(crate) fn configure_shot(config: ShotConfig<'_>, cx: &mut App) -> (f32, f32) {
    {
        let i = island(cx);
        i.enabled = true;
        i.expanded = config.expanded;
        i.media_expanded = config.media_expanded;
        i.media_layout = config.media_layout;
        i.app_mixer_mode = config.app_mixer_mode;
        i.media_anim_phase = 3;
        i.hovered = config.hovered;
        i.actions_open = config.actions_open;
        i.volume_flash = config.volume_flash;
        i.morphing = false;
        i.grows_up = false;
        i.peeking = false;
    }
    let target = size_now(cx);
    island(cx).size = target;
    {
        let h = cx.default_global::<History>();
        h.samples.clear();
        for &s in config.samples {
            h.samples.push_back(s);
        }
        h.peak = config.samples.iter().copied().max().unwrap_or(1) as f64;
        h.last_push = Some(Instant::now());
    }
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_graph_peak_decays_smoothly() {
        assert_eq!(smoothed_peak(0., 990.), 990.);
        // A spike leaving the window lets the scale down slowly, in steps
        let decayed = smoothed_peak(990., 328.);
        assert!((decayed - 990. * PEAK_DECAY).abs() < 1e-9, "decayed to {decayed}");
        assert!(decayed > 328., "one step must not fall all the way");
        // A quiet window still decays toward its own peak, never below 1
        assert_eq!(smoothed_peak(0., 0.), 1.);
        assert!((smoothed_peak(100., 50.) - 97.).abs() < 1e-9);
    }

    #[test]
    fn a_tap_is_a_press_that_did_not_move_the_island() {
        assert!(is_tap((100, 10), (100, 10)));
        assert!(is_tap((100, 10), (108, 18)));
        assert!(!is_tap((100, 10), (109, 10)));
        assert!(!is_tap((100, 10), (100, 30)));
    }

    #[test]
    fn the_anchor_sits_at_the_middle_of_the_top() {
        use native::Area;
        let area = Area { left: 0, top: 0, right: 1920, bottom: 1040 };
        // The anchor sits at the middle of the top edge, margin in
        assert_eq!(top_anchor(area, 10), (960, 10));
        // A window's anchor is the middle of its top side
        assert_eq!(anchor_at(400, 10, 232), (516, 10));
        // Centered at the top, a pill placed fresh
        assert_eq!(placed_xy(area, 232, 10), (844, 10));
        // The only sizes there are: the pill along the top, the card below it
        assert_eq!(folded_size(), (ISLAND_WIDTH, ISLAND_HEIGHT));
        assert_eq!(folded_size_for(true), (ISLAND_MEDIA_PILL_WIDTH, ISLAND_HEIGHT));
        assert_eq!(expanded_size(), (ISLAND_EXPANDED_WIDTH, ISLAND_EXPANDED_HEIGHT));
        assert_eq!((ISLAND_MEDIA_STAGE_WIDTH, ISLAND_MEDIA_STAGE_HEIGHT), (508., 238.));
        assert_eq!((ISLAND_MEDIA_SPLIT_WIDTH, ISLAND_MEDIA_SPLIT_HEIGHT), (592., 214.));
    }

    #[test]
    fn the_expanded_card_budgets_for_every_row_it_can_show() {
        // The worst stack the card layout (view.rs) can put together:
        // every row on — header (11.5 px text), hero (28 px), the graph
        // at its tallest bars (30 px) with the reserved stats line, the
        // footer, and the peek countdown bar — at the island text's
        // 1.4x line height, plus the card's padding and gaps. The card
        // must hold all of it with the graph left at least its bars'
        // height, or the footer (the battery chip) is pushed past the
        // bottom edge, around the rounded corner.
        let line = |size: f32| size * 1.4;
        let worst = 26.        // card vertical padding (13 + 13)
            + line(11.5)       // header
            + 7.               // gap: header -> body
            + line(28.)        // hero bitrate figure
            + 8.               // gap: hero -> graph
            + 30. + 2. + 13.   // graph bars + gap + reserved stats line
            + 7.               // gap: body -> footer
            + 16.              // footer
            + 7. + 3.; // gap + peek countdown bar
        assert!(worst <= ISLAND_EXPANDED_HEIGHT, "worst stack {worst} exceeds the card {ISLAND_EXPANDED_HEIGHT}");
        let with_buds = worst + 7. + 18.;
        let (_, buds_h) = expanded_size_for(true, false, false);
        assert!(with_buds <= buds_h, "worst stack with buds {with_buds} exceeds {buds_h}");
        // With the detail row too: two of its 9.5 px lines under the strip
        let with_details = with_buds + 7. + line(9.5) * 2.;
        let (_, details_h) = expanded_size_for(true, true, false);
        assert!(with_details <= details_h, "worst stack with details {with_details} exceeds {details_h}");
        // And the detail row on its own (no strip: only secondary fields)
        let (_, only_details_h) = expanded_size_for(false, true, false);
        assert!(
            worst + 7. + line(9.5) * 2. <= only_details_h,
            "worst stack with only details exceeds {only_details_h}"
        );
        // With Windows SMTC clickable Media Card too (all optional rows on together)
        let (_, all_h) = expanded_size_for(true, true, true);
        assert!(with_details + 7. + 52. <= all_h, "worst stack with media exceeds {all_h}");
    }

    #[test]
    fn buds_live_activity_peeks_only_on_changes_between_known_modes() {
        use ipc::NoiseMode;
        // First reading only primes; disconnect does not peek
        assert!(!seen_buds_activity(None, None, Some(NoiseMode::NoiseCancellation), Some(false)));
        assert!(!seen_buds_activity(Some(NoiseMode::NoiseCancellation), Some(false), None, None));
        // Same values: quiet
        assert!(!seen_buds_activity(
            Some(NoiseMode::NoiseCancellation),
            Some(false),
            Some(NoiseMode::NoiseCancellation),
            Some(false),
        ));
        // Mode switch or Game Mode toggle: peek
        assert!(seen_buds_activity(
            Some(NoiseMode::NoiseCancellation),
            Some(false),
            Some(NoiseMode::Transparency),
            Some(false),
        ));
        assert!(seen_buds_activity(Some(NoiseMode::Off), Some(false), Some(NoiseMode::Off), Some(true),));
    }

    #[test]
    fn snap_targets_are_the_edge_centers_and_corners() {
        use native::Area;
        let area = Area { left: 0, top: 0, right: 1920, bottom: 1040 };
        let targets = snap_targets(area, 232, 36, 10);
        // Top center first (the island's home), then corners and sides
        assert_eq!(targets[0], (844, 10));
        assert_eq!(targets[1], (10, 10));
        assert_eq!(targets[2], (1678, 10));
        assert_eq!(targets[3], (10, 502));
        assert_eq!(targets[4], (1678, 502));
        assert_eq!(targets[5], (844, 994));
        assert_eq!(targets[6], (10, 994));
        assert_eq!(targets[7], (1678, 994));
    }

    #[test]
    fn the_menu_card_grows_to_its_rows() {
        // Padding + header + gap, then each row and the gaps between
        // them, then the processes footer (its gap and text line)
        assert_eq!(menu_height(5), 26. + 20. + 7. + 5. * 32. + 4. * 4. + 20.);
        assert_eq!(menu_height(7), 26. + 20. + 7. + 7. * 32. + 6. * 4. + 20.);
        assert!(menu_height(7) > menu_height(5));
    }

    #[test]
    fn the_catalog_matches_the_settings_catalog() {
        // The island renders MENU_CATALOG, the core normalizes saved
        // menus against ISLAND_MENU_ACTIONS and the window's Settings
        // ticks ISLAND_MENU_BUTTONS: the three lists must stay the
        // same buttons, or a ticked button silently never appears
        assert_eq!(&MENU_CATALOG[..], &ipc::ISLAND_MENU_ACTIONS[..]);
    }

    #[test]
    fn the_menu_shows_the_chosen_buttons_that_fit_the_stream() {
        use StreamState::*;
        let chosen: Vec<String> = ["main", "mic_toggle", "reconnect", "resync", "off", "main", "nope"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        // Idle: no microphone toggle or resync (no stream), reconnect shows
        assert_eq!(visible_menu(&chosen, Idle, false), ["main", "reconnect", "off"]);
        // Streaming: the toggle and resync show, reconnect does not;
        // the duplicate and the unknown id never reach the menu
        assert_eq!(visible_menu(&chosen, Streaming, false), ["main", "mic_toggle", "resync", "off"]);
        assert_eq!(visible_menu(&chosen, Error, false), ["main", "reconnect", "off"]);
        // The island-maintenance buttons are developer mode's alone
        let maintenance: Vec<String> =
            ["peek_toggle", "island_top", "restart_island", "off"].into_iter().map(ToOwned::to_owned).collect();
        assert_eq!(visible_menu(&maintenance, Idle, false), ["off"]);
        assert_eq!(visible_menu(&maintenance, Idle, true), ["peek_toggle", "island_top", "restart_island", "off"]);
        // Diagnostics and Processes are available to all users even outside developer mode.
        let screens: Vec<String> =
            ["diagnostics", "processes", "main", "off"].into_iter().map(ToOwned::to_owned).collect();
        assert_eq!(visible_menu(&screens, Idle, false), ["diagnostics", "processes", "main", "off"]);
        assert_eq!(visible_menu(&screens, Idle, true), ["diagnostics", "processes", "main", "off"]);
        // At most ISLAND_MENU_MAX buttons show, in the chosen order,
        // whatever a hand-edited file holds
        let every: Vec<String> = MENU_CATALOG.iter().map(|s| s.to_string()).collect();
        let shown = visible_menu(&every, Idle, true);
        assert_eq!(shown.len(), ipc::ISLAND_MENU_MAX);
        assert_eq!(&shown[..], &MENU_CATALOG[..ipc::ISLAND_MENU_MAX]);
    }

    #[test]
    fn always_on_top_keeps_the_island_above_every_app() {
        // Stepping aside (default off): fullscreen or own app hides; share app hides only when capture-exclusion is off
        assert!(island_should_hide(true, false, false, false, true));
        assert!(island_should_hide(false, true, false, false, true));
        assert!(!island_should_hide(false, false, true, false, true));
        assert!(island_should_hide(false, false, true, false, false));
        assert!(!island_should_hide(false, false, false, false, false));
        // Staying on top: nothing hides it short of turning it off
        assert!(!island_should_hide(true, true, true, true, false));
    }

    #[test]
    fn bottom_anchored_cards_grow_upward_inside_work_area() {
        let area = native::Area { left: 0, top: 0, right: 1920, bottom: 1040 };
        assert!(!should_grow_up(10, area));
        assert!(should_grow_up(994, area));

        // Top anchor keeps top edge aligned
        let top_xy = fit_origin(area, (960, 10), (312, 220), false, 36);
        assert_eq!(top_xy, (804, 10));

        // Bottom anchor keeps card bottom flush with folded bottom edge (994 + 36 = 1030) and grows upward
        let up_xy = fit_origin(area, (960, 994), (312, 220), true, 36);
        assert_eq!(up_xy, (804, 810));
        assert_eq!(up_xy.1 + 220, 1030);
    }

    #[test]
    fn parses_hex_accent_color() {
        assert_eq!(parse_hex_rgba("#67e8f9"), Some(0x67E8F9FF));
        assert_eq!(parse_hex_rgba(" #0078D4 "), Some(0x0078D4FF));
        assert_eq!(parse_hex_rgba("#xyz"), None);
        assert_eq!(parse_hex_rgba("67e8f9"), None);
    }

    #[test]
    fn morph_springs_settle_on_target() {
        // The first frame moves gently - no jump on the first paint
        let (first, _) = spring_step(0., 0., 1. / 60., true);
        assert!(first > 0. && first < 0.08);
        for expanding in [true, false] {
            let (mut progress, mut velocity) = (0., 0.);
            let mut peak = 0f32;
            for _ in 0..240 {
                (progress, velocity) = spring_step(progress, velocity, 1. / 60., expanding);
                peak = peak.max(progress);
            }
            assert!((progress - 1.).abs() < 0.01, "expanding={expanding} settled at {progress}");
            assert!(peak < 1.02, "expanding={expanding} overshot to {peak}");
            // Folding never passes the pill it is heading for
            if !expanding {
                assert!(peak <= 1.001, "collapse overshot to {peak}");
            }
        }
    }

    #[test]
    fn a_live_activity_is_a_state_or_codec_change() {
        use StreamState::*;
        // The first snapshot after showing only primes the island
        assert!(!seen_activity(None, "", Streaming, "LDAC"));
        // Nothing moved
        assert!(!seen_activity(Some(Streaming), "LDAC", Streaming, "LDAC"));
        // A running stream switched codec
        assert!(seen_activity(Some(Streaming), "LDAC", Streaming, "SBC"));
        // Connected, lost, reconnecting
        assert!(seen_activity(Some(Connecting), "LDAC", Streaming, "LDAC"));
        assert!(seen_activity(Some(Streaming), "LDAC", Error, "LDAC"));
        assert!(seen_activity(Some(Streaming), "LDAC", Reconnecting, "LDAC"));
        // The codec is empty while the stream hands over: not a change
        assert!(!seen_activity(Some(Streaming), "LDAC", Streaming, ""));
    }

    #[test]
    fn summon_marks_island_both_expanded_and_peeking() {
        let mut i = Island { enabled: true, ..Default::default() };
        assert!(matches!(i.apply_summon(), Summon::Open(_)));
        assert!(i.expanded, "summon must expand the island");
        assert!(i.peeking, "summon must mark peeking for timed auto-fold");
        assert!(i.summoned_interactive, "summon must lift click-through temporarily");
        assert_eq!(i.apply_summon(), Summon::Fold);
        assert!(!i.peeking);
        assert!(!i.summoned_interactive);
    }

    #[test]
    fn track_keys_change_with_the_song_not_with_the_position() {
        use win_sys::media_session::MediaNowPlaying;
        let a = MediaNowPlaying {
            source_app: "chrome.exe".into(),
            title: "Song A".into(),
            artist: "Artist".into(),
            ..Default::default()
        };
        // Same track, later position / paused: the same key, so the
        // auto-collapse timer is not restarted by every timeline tick
        let later = MediaNowPlaying { position_ms: 42_000, playing: false, ..a.clone() };
        assert_eq!(media_track_key(&a), media_track_key(&later));
        let next = MediaNowPlaying { title: "Song B".into(), ..a.clone() };
        assert_ne!(media_track_key(&a), media_track_key(&next));
        let other_app = MediaNowPlaying { source_app: "Spotify.exe".into(), ..a };
        assert_ne!(media_track_key(&other_app), media_track_key(&later));
    }

    #[test]
    fn expanded_media_folds_to_pill_and_keeps_mode() {
        let mut i = Island {
            enabled: true,
            expanded: true,
            click_through: true,
            media_layout: MediaLayout::Stage,
            ..Default::default()
        };
        i.apply_media_expanded(true, true);
        assert!(i.media_expanded);
        assert!(!i.click_through_active(), "open media card stays interactive under click-through");

        // Moving pointer away or idle auto-collapse folds back to the top pill cleanly,
        // while remembering `media_expanded` and the chosen `Stage` / `Split` layout.
        assert!(i.should_auto_collapse(Duration::ZERO), "idle timer folds Stage/Split back to pill");
        assert!(i.apply_collapse(), "pointer leave folds Stage/Split back to pill");
        assert!(!i.expanded);
        assert!(i.media_expanded, "folding to pill remembers Stage/Split preference");
        assert_eq!(i.media_layout, MediaLayout::Stage);
        assert!(i.click_through_active(), "folded pill honors Ghost click-through");

        // Next hover opens straight back into Stage, or Split after switching mode and folding.
        i.expanded = true;
        assert!(i.expanded && i.media_expanded);
        i.media_layout = MediaLayout::Split;
        assert!(i.apply_collapse());
        assert_eq!(i.media_layout, MediaLayout::Split);
        assert!(i.media_expanded);

        // Explicit user Collapse/Back clears large media mode back to the compact card.
        i.expanded = true;
        i.apply_media_expanded(false, true);
        assert!(!i.media_expanded);
        assert!(i.expanded, "returning from media goes back to the compact card first");
        assert!(i.apply_collapse());
        assert!(!i.expanded);
    }
}
