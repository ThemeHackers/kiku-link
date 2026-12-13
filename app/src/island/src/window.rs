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

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Global, InteractiveElement as _, IntoElement,
    MouseMoveEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, size,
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
const ISLAND_HEIGHT: f32 = 36.;
/// The expanded card: the graph and every value. Budgeted generously —
/// the footer line (the battery chip), the peek countdown bar and the
/// text lines (1.4x in view::text, GPUI's 1.618 default before that)
/// all stack on top of the hero and the graph, and at 156 the stack
/// overran the card: the footer's battery figure spilled past the
/// bottom edge, around the rounded corner, visibly outside the island
/// (the worst stack — every row on, peek bar showing — is ~181 px;
/// see the budget test).
pub const ISLAND_EXPANDED_WIDTH: f32 = 312.;
pub const ISLAND_EXPANDED_HEIGHT: f32 = 188.;
/// Extra height added to the expanded card when the compact earbuds strip
/// (L/R/C battery, ANC, Game Mode) is visible: 18 px row + 7 px gap
pub const ISLAND_BUDS_EXTRA_HEIGHT: f32 = 25.;
/// Extra height when the earbuds' detail row under the strip is visible
/// (LDAC, wear, sleep, multipoint, EQ, firmware, source, raw ANC wrapping
/// over the card's width): the 7 px gap plus two 9.5 px lines at the
/// island's 1.4x line height, rounded up — a longer line wraps further
/// and the graph (flexible) gives the rest back
pub const ISLAND_DETAILS_EXTRA_HEIGHT: f32 = 40.;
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
const SAMPLE_FOLDED: Duration = Duration::from_millis(1200);
/// Folded on battery power, and while hidden for a fullscreen/share app:
/// the loop only has to notice the way back, so it ticks half as often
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
/// the pointer over it restarts the count; dragging holds it open). The
/// pointer leaving folds it sooner, as before.
const ISLAND_AUTO_COLLAPSE_SECONDS: u64 = 4;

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
    /// The size the window has while its resize animates (logical pixels)
    size: (f32, f32),
    /// Whether the window is on the desktop (it stays alive while hidden, so
    /// switching the island off and on never makes a second window)
    shown: bool,
    /// Settings.island_enabled: the island is wanted, even while a fullscreen
    /// app has it hidden for the moment
    enabled: bool,
    /// The point the window morphs around (physical pixels): the middle of
    /// its top edge, kept while the pill becomes the card and back
    anchor: Option<(i32, i32)>,
    dragging: bool,
    hovered: bool,
    /// A live activity is showing: the card stays open for its moment even if
    /// the pointer leaves, and a hover-out must not fold it early
    peeking: bool,
    /// The right-click menu card is showing (instead of the values)
    actions_open: bool,
    /// Settings.island_peek
    peek_enabled: bool,
    /// Settings.island_always_on_top: stay above every app (see
    /// island_should_hide) instead of stepping aside for them
    always_on_top: bool,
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

/// Whether the pointer is on the island (the card's hover-only lines)
pub fn hovered(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.hovered)
}

/// The folded pill's size (logical pixels)
fn folded_size() -> (f32, f32) {
    (ISLAND_WIDTH, ISLAND_HEIGHT)
}

/// The expanded card's base size (logical pixels)
#[cfg(test)]
fn expanded_size() -> (f32, f32) {
    expanded_size_for(false, false)
}

fn expanded_size_for(has_buds: bool, has_details: bool) -> (f32, f32) {
    let mut extra = 0.;
    if has_buds {
        extra += ISLAND_BUDS_EXTRA_HEIGHT;
    }
    if has_details {
        extra += ISLAND_DETAILS_EXTRA_HEIGHT;
    }
    (ISLAND_EXPANDED_WIDTH, ISLAND_EXPANDED_HEIGHT + extra)
}

impl Global for Island {}

fn island(cx: &mut App) -> &mut Island {
    cx.default_global::<Island>()
}

/// The menu card's height for `rows` action rows (logical pixels): the
/// card padding, the header, and each row with its gap (the row's own
/// padding and text line — budgeted generously, because a fallback
/// font's taller line (Thai, say) otherwise pushes the last row against
/// the card's bottom edge) — a menu longer than the values card grows to fit
fn menu_height(rows: usize) -> f32 {
    26. + 20. + 7. + rows as f32 * 32. + rows.saturating_sub(1) as f32 * 4.
}

/// Every button the action menu can hold (Settings.island_menu picks
/// which of them, in which order — this catalog is all of them)
pub const MENU_CATALOG: [&str; 20] = [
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
/// even when a saved menu list still contains them. Settings already
/// owns peek and position for everyone else, and restarting the
/// island is a diagnostic act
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
        "peek_toggle" | "island_top" | "restart_island" | "diagnostics" | "processes" => developer,
        _ => true,
    }
}

/// The chosen menu buttons that show now, in the chosen order (unknown
/// or duplicate ids in a hand-edited settings file are dropped)
fn visible_menu(ids: &[String], state: StreamState, developer: bool) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for id in ids {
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

/// The island's size now (logical pixels)
pub fn size_now(cx: &App) -> (f32, f32) {
    if is_expanded(cx) {
        if actions_open(cx) {
            (ISLAND_EXPANDED_WIDTH, menu_height(menu_row_count(cx)))
        } else {
            expanded_size_for(crate::view::has_buds_strip(cx), crate::view::has_buds_details(cx))
        }
    } else {
        folded_size()
    }
}

/// The size the window has right now while it morphs (logical pixels)
pub fn window_size(cx: &App) -> (f32, f32) {
    cx.try_global::<Island>()
        .map_or((ISLAND_WIDTH, ISLAND_HEIGHT), |i| if i.size.0 > 0. { i.size } else { (ISLAND_WIDTH, ISLAND_HEIGHT) })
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
static SUMMON_TX: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);
static SUMMON_RX: Mutex<Option<std::sync::mpsc::Receiver<()>>> = Mutex::new(None);
static SUMMON_LOOP: std::sync::Once = std::sync::Once::new();

/// Follows Settings.island_hotkey: registers the summon combination (on
/// its own thread, which only signals a channel) and, once, starts the
/// short poll that turns a press into [`summon`]
fn register_summon_hotkey(settings: &Settings, cx: &mut App) {
    // A disabled island has no summon key (and no window for it to open)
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
    // Dropping the handle unregisters the old combination
    *static_lock(&SUMMON_HOTKEY) = None;
    if spec.is_empty() {
        return;
    }
    let tx = {
        let mut slot = static_lock(&SUMMON_TX);
        if slot.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            *static_lock(&SUMMON_RX) = Some(rx);
            *slot = Some(tx);
        }
        slot.clone().expect("just set")
    };
    match win_sys::hotkey::Hotkey::register(&spec, move || {
        let _ = tx.send(());
    }) {
        Ok(hotkey) => {
            *static_lock(&SUMMON_HOTKEY) = Some(hotkey);
            tracing::info!("[island] summon hotkey {spec} registered");
        }
        Err(e) => tracing::warn!("[island] summon hotkey {spec} not registered: {e}"),
    }
    SUMMON_LOOP.call_once(|| {
        cx.spawn(async move |cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let pressed = {
                    let slot = static_lock(&SUMMON_RX);
                    slot.as_ref().is_some_and(|rx| {
                        let mut any = false;
                        while rx.try_recv().is_ok() {
                            any = true;
                        }
                        any
                    })
                };
                if pressed {
                    cx.update(summon);
                }
            }
        })
        .detach();
    });
}

/// Redraws the island only: the other windows do not show its values, so a
/// stream update or a new sample must not repaint the whole application
fn refresh(cx: &mut App) {
    let Some(handle) = island(cx).window else { return };
    let _ = handle.update(cx, |_, window, _| window.refresh());
}

/// Settings.island_enabled: shows the island, or takes it away
pub fn sync(settings: &Settings, cx: &mut App) {
    // Windows' animation-effects setting, followed live: reduced motion
    // gets instant resizes (resize) and static fades (GPUI's own)
    let reduce = !native::animations_enabled();
    if cx.reduce_motion() != reduce {
        cx.set_reduce_motion(reduce);
    }
    register_summon_hotkey(settings, cx);
    let (existed, display_changed, place_cleared) = {
        let i = island(cx);
        i.peek_enabled = settings.island_peek;
        i.always_on_top = settings.island_always_on_top;
        i.enabled = settings.island_enabled;
        let changed = i.display != settings.island_display;
        i.display = settings.island_display.clone();
        let place = match (settings.island_x, settings.island_y) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        };
        let cleared = i.place.is_some() && place.is_none();
        i.place = place;
        (i.window.is_some(), changed, cleared)
    };
    if !settings.island_enabled {
        hide(cx);
        return;
    }
    let existed = existed && open(cx);
    if !existed || !island(cx).shown {
        show(cx);
    }
    // A newly chosen screen moves the island there, and clearing the saved
    // place (Settings' reset) puts it back at the top center (a fresh
    // window was already placed there by `create`; a drag wins)
    if (display_changed || place_cleared) && existed && !island(cx).dragging {
        move_to_display(settings, cx);
    }
    // The expanded card's height follows both the action menu's row count
    // and whether the compact earbuds strip and detail row are shown
    // (resize is a no-op when the size already matches)
    if island(cx).expanded && !island(cx).morphing {
        resize(cx);
    }
    // Opacity, the values and the stream's state may have changed
    refresh(cx);
    // The core notifies on every stream update: a state or codec change is
    // what the island shows for a moment by itself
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
    if island(cx).hidden_for_fullscreen {
        // A fullscreen app is in front: the sampling loop brings it back when
        // that ends, even if the island was switched off and on meanwhile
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
            i.actions_open = false;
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
        native::show(hwnd);
        native::ensure_topmost(hwnd);
        tracing::info!("[island] shown");
    }
    start_sampling(cx);
}

/// Takes the island off the screen; its window stays alive for the next time
pub fn hide(cx: &mut App) {
    let _ = open(cx);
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
        i.actions_open = false;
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
}

fn create(cx: &mut App) -> bool {
    let settings = crate::state::snapshot(cx).map(|s| s.settings);
    let (width, height) = size_now(cx);
    let saved = settings.as_ref().and_then(|s| Some((s.island_x?, s.island_y?)));
    let display = settings.as_ref().and_then(|s| s.island_display.clone());
    let bounds = WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_resizable: false,
        is_minimizable: false,
        // The page paints the pill's rounded face; anything outside it must
        // show the desktop, not a window colour (an opaque canvas is the
        // grey border around the island's corners)
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let mut native_handle = 0;
    let mut scale = 1.;
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        native_handle = hwnd(window);
        // The one scale the page is laid out with; the native sizes below use
        // the same number, so a window is never a few pixels off its page
        scale = window.scale_factor();
        native::remove_frame(native_handle);
        // No non-client frame at all: the page is the whole window
        native::install_borderless_client(native_handle);
        // The page draws the pill's rounded face itself; DWM's own 8 px
        // rounding would leave its square-ish outline and shadow around it
        native::disable_round_corners(native_handle);
        native::hide_border(native_handle);
        // Composite the page over the desktop with its own alpha, so the
        // corners outside the face are the desktop, not a frame colour
        native::enable_transparent_frame(native_handle);
        native::set_no_activate(native_handle, true);
        window.resize(size(px(width), px(height)));
        cx.new(|cx| IslandRoot::new(window, cx))
    });
    match opened {
        Ok((handle, _)) => {
            {
                let i = island(cx);
                i.window = Some(handle);
                i.hwnd = native_handle;
                i.size = (width, height);
                i.shown = false;
                i.anchor = place_new(native_handle, saved, display, (width, height), scale);
                // No margin around the page: the pill's rounded face is the
                // whole window, and it keeps the page's smooth edge
                fit_around(native_handle, i.anchor, (width, height), scale);
            }
            refresh(cx);
            true
        }
        Err(e) => {
            // A half-made window must not stay on the desktop
            if native_handle != 0 {
                native::hide(native_handle);
            }
            tracing::error!("[island] cannot open the window: {e}");
            false
        }
    }
}

/// The point the island stays anchored on while it opens and folds: the
/// middle of its top edge (physical pixels)
fn anchor_now(hwnd: isize) -> Option<(i32, i32)> {
    native::outer_rect(hwnd).map(|r| anchor_at(r.left, r.top, r.width()))
}

/// The last round region applied (hwnd, w, h, radius), so fit_around does
/// not remake the same GDI region on every upkeep tick; forgotten with
/// the window in open() (a new window may reuse the same handle value)
static REGION: Mutex<Option<(isize, i32, i32, i32)>> = Mutex::new(None);

/// Sizes the window to its page and puts it around the anchor in a single
/// `SetWindowPos`. The toolkit keeps the old frame's margin around a page it
/// sizes, and the window paints that margin in its own colour - a grey band
/// around the island; setting the outer size directly leaves no margin. One
/// call for both keeps the window from drifting off its anchor between a
/// resize and a separate move.
fn fit_around(hwnd: isize, anchor: Option<(i32, i32)>, (width, height): (f32, f32), scale: f32) {
    let Some(rect) = native::outer_rect(hwnd) else { return };
    let w = (width * scale).round() as i32;
    let h = (height * scale).round() as i32;
    let (x, y) = match anchor {
        Some((ax, ay)) => {
            // The window hangs downward from its top anchor
            let (x, y) = (ax - w / 2, ay);
            match native::work_area_at(ax, ay).or_else(native::primary_work_area) {
                Some(a) => (x.clamp(a.left, (a.right - w).max(a.left)), y.clamp(a.top, (a.bottom - h).max(a.top))),
                None => (x, y),
            }
        }
        None => (rect.left, rect.top),
    };
    if rect.left != x || rect.top != y || rect.width() != w || rect.height() != h {
        native::set_bounds(hwnd, x, y, w, h);
    }
    // Last line of defence for the corners: even if the swap chain presents
    // an opaque buffer, the part of the window outside the pill's own curve
    // is not part of the window, so no frame colour can show there. The
    // region is only (re)made when the shape actually changes: upkeep
    // calls this on a timer, and a fresh GDI region every tick is churn
    // that can flicker the corners for nothing.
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
        // Do not leave an old or partial hard region hiding transparent pixels;
        // let DWM apply its native rounded corners instead.
        let _ = native::clear_round_region(hwnd);
        let _ = native::round_corners(hwnd);
    }
}

/// Places the freshly opened window where it was last dragged when that
/// place is on the chosen screen, else centered at the top of the chosen
/// screen (the primary when none is chosen), and returns the point it
/// morphs around: the middle of its top edge (physical pixels). The
/// invisible frame GPUI's pop-up keeps around its page is counted, so the
/// pill itself is what is placed.
fn place_new(
    hwnd: isize,
    saved: Option<(i32, i32)>,
    display: Option<String>,
    (width, height): (f32, f32),
    scale: f32,
) -> Option<(i32, i32)> {
    let outer = native::outer_rect(hwnd)?;
    let client = native::client_rect(hwnd)?;
    let frame_w = (outer.width() - client.width()).max(0);
    let frame_h = (outer.height() - client.height()).max(0);
    let w = (width * scale).round() as i32 + frame_w;
    let h = (height * scale).round() as i32 + frame_h;
    let margin = (ISLAND_MARGIN * scale).round() as i32;
    let preferred = display.as_deref().and_then(native::work_area_for_device);
    let area = match preferred {
        Some(area) => area,
        None => {
            saved.and_then(|(x, y)| native::work_area_at(x + w / 2, y + h / 2)).or_else(native::primary_work_area)?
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
    Some(anchor_at(x, y, w))
}

/// Moves the island to the top center of the screen the settings now
/// choose (the primary when none is chosen), keeping its current size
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
    island(cx).anchor = Some(top_anchor(area, margin));
    resize_now(cx);
}

/// The pointer rested on the pill: it expands
pub fn expand(cx: &mut App) {
    {
        let i = island(cx);
        if i.expanded || i.dragging || i.hidden_for_fullscreen {
            return;
        }
        i.expanded = true;
        i.expanded_at = Some(Instant::now());
    }
    resize(cx);
}

/// The pointer left: the pill folds up, keeping its top edge
pub fn collapse(cx: &mut App) {
    {
        let i = island(cx);
        if !i.expanded || i.dragging || i.peeking {
            return;
        }
        i.expanded = false;
        i.expanded_at = None;
        i.actions_open = false;
    }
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
    if open {
        {
            let i = island(cx);
            i.peeking = false;
            i.peek_seq = i.peek_seq.wrapping_add(1);
        }
        if is_expanded(cx) {
            island(cx).expanded_at = Some(Instant::now());
            // The menu card is taller than the values card: morph to it
            resize(cx);
        } else {
            expand(cx);
        }
    } else if is_expanded(cx) {
        // Back to the values card's height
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
    seq: u64,
    expanding: bool,
    progress: f32,
    velocity: f32,
    last: Instant,
}

/// One frame of the morph: steps the spring, resizes the window to fit, and
/// re-puts its middle on the anchor before the frame paints - size, place and
/// pixels move together, which is what makes the growth feel continuous.
fn morph_step(mut morph: Morph, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let dt = now.duration_since(morph.last).as_secs_f32();
    morph.last = now;
    let (progress, velocity) = spring_step(morph.progress, morph.velocity, dt, morph.expanding);
    // Settled: close enough to the target and barely moving - snap the rest
    let settled = (progress - 1.).abs() < 0.002 && velocity.abs() < 0.03;
    morph.progress = if settled { 1. } else { progress };
    morph.velocity = velocity;
    {
        let i = cx.default_global::<Island>();
        // A newer expand or collapse has taken over
        if i.resize_seq != morph.seq {
            return;
        }
        i.size = (
            morph.from.0 + (morph.target.0 - morph.from.0) * morph.progress,
            morph.from.1 + (morph.target.1 - morph.from.1) * morph.progress,
        );
        if settled {
            i.morphing = false;
        }
    }
    let (width, height) = cx.try_global::<Island>().map_or(morph.from, |i| i.size);
    // No window.resize here: it makes GPUI resize the swapchain at once,
    // and a resized swapchain presents one cleared (white) frame before
    // the next draw — the white flash seen while expanding. fit_around's
    // native SetWindowPos sizes the window, bounds_changed below syncs
    // GPUI's viewport to it, and the draw itself resizes the surface to
    // the viewport before presenting, so no cleared frame ever shows.
    // One SetWindowPos for size and place: the window keeps its middle on
    // the anchor on every frame instead of drifting while it grows
    fit_around(morph.hwnd, morph.anchor, (width, height), window.scale_factor());
    // The root sizes to the viewport while morphing: sync it to the size
    // just set (inside this update, no re-entrancy) so the reveal stays
    // centered this very frame instead of a frame behind
    window.bounds_changed(cx);
    window.refresh();
    if !settled {
        window.on_next_frame(move |window, cx| morph_step(morph, window, cx));
    }
}

/// Grows or folds the window on a spring, its middle staying on the same
/// point and its top edge put, as the Dynamic Island does. The page switches
/// to the other layout at once; the growing or shrinking window reveals it.
/// The first frame is scheduled from a task so it still runs when a resize is
/// asked for from inside the island's own update (a peek on mouse-up).
fn resize(cx: &mut App) {
    let target = size_now(cx);
    let (from, window, hwnd, anchor, seq) = {
        let i = island(cx);
        i.resize_seq = i.resize_seq.wrapping_add(1);
        i.last_resize = Some(Instant::now());
        (i.size, i.window, i.hwnd, i.anchor, i.resize_seq)
    };
    let Some(handle) = window else { return };
    if from == target {
        return;
    }
    // Reduced motion (Windows' animation effects off, followed in sync):
    // the size changes at once instead of springing
    if cx.reduce_motion() {
        resize_now(cx);
        return;
    }
    // A morph owns the window's size and place until it settles (or a newer
    // resize, a hide or an instant resize takes over)
    island(cx).morphing = true;
    let morph = Morph {
        from,
        target,
        hwnd,
        anchor,
        seq,
        expanding: target.1 > from.1,
        progress: 0.,
        velocity: 0.,
        last: Instant::now(),
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.update(|cx| {
            // A failed scheduling must not strand the morph mid-flight
            // (its size would sit between pill and card indefinitely)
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

/// Puts the window at its folded size without animating (as a fullscreen app
/// arriving hides it, and it should come back as a pill, not a card)
fn resize_now(cx: &mut App) {
    let (width, height) = size_now(cx);
    let (hwnd, anchor) = {
        let i = island(cx);
        i.size = (width, height);
        // This jumps straight to the target: a morph still in flight is over
        i.morphing = false;
        i.resize_seq = i.resize_seq.wrapping_add(1);
        i.last_resize = Some(Instant::now());
        (i.hwnd, i.anchor)
    };
    let Some(handle) = island(cx).window else { return };
    let _ = handle.update(cx, |_, window, cx| {
        // No window.resize (see morph_step): fit_around's native
        // SetWindowPos sizes the window in the same update, before the
        // paint, so size and place move together and no cleared frame shows
        fit_around(hwnd, anchor, (width, height), window.scale_factor());
        // Sync GPUI's viewport to the native size just set: the platform
        // resize this provokes arrives while this update holds the app,
        // so GPUI defers it a frame (its retry); syncing here, inside the
        // update, makes the very next paint already use the true size
        window.bounds_changed(cx);
        tracing::debug!(
            "[island] logical=({width}x{height}) vp={:?} scale={} outer={:?} client={:?}",
            window.viewport_size(),
            window.scale_factor(),
            native::outer_rect(hwnd),
            native::client_rect(hwnd),
        );
        window.refresh();
    });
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
    let seq = {
        let i = island(cx);
        if !i.peek_enabled
            || i.expanded
            || i.dragging
            || i.hidden_for_fullscreen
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

/// The summon hotkey pressed: open the card for its peek moment anywhere
/// (the cooldown does not apply — the user asked), or fold a peeking card
/// back on a second press
pub fn summon(cx: &mut App) {
    enum Summon {
        Fold,
        Open(u64),
        Nothing,
    }
    let action = {
        let i = island(cx);
        if !i.enabled || i.hidden_for_fullscreen || i.dragging {
            Summon::Nothing
        } else if i.peeking {
            i.peeking = false;
            i.peek_seq = i.peek_seq.wrapping_add(1);
            Summon::Fold
        } else if i.expanded {
            Summon::Nothing
        } else {
            let now = Instant::now();
            i.last_peek = Some(now);
            i.expanded_at = Some(now);
            i.peeking = true;
            i.expanded = true;
            i.peek_seq = i.peek_seq.wrapping_add(1);
            Summon::Open(i.peek_seq)
        }
    };
    match action {
        Summon::Fold => collapse(cx),
        Summon::Open(seq) => {
            resize(cx);
            arm_peek_timers(seq, cx);
        }
        Summon::Nothing => {}
    }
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
pub fn note_battery(level: u8, low_percent: u8, cx: &mut App) {
    let previous = island(cx).seen_battery.replace(level);
    if low_percent > 0 && previous.is_some_and(|p| p > low_percent && level <= low_percent) {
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

/// Wakes while the island is on screen: keeps the window on top, steps
/// aside for a fullscreen app, and fills any gap in the live bitrate
/// samples. The interval is short only while the card shows; the bitrate
/// itself arrives with the link samples (state::note_link).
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
            // Slower while hidden and on battery power: the live bitrate
            // still arrives with the link samples (state::note_link); this
            // loop only tends the window, and a dormant pill need not
            // wake the process twice as often for it
            let every = cx.update(|cx| {
                let i = island(cx);
                if i.expanded {
                    SAMPLE_EXPANDED
                } else if i.hidden_for_fullscreen || win_sys::process::on_battery_power() {
                    SAMPLE_SLOW
                } else {
                    SAMPLE_FOLDED
                }
            });
            cx.background_executor().timer(every).await;
            let alive = cx.update(|cx| {
                // The island was hidden and shown again: a newer loop runs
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
/// this app's own window, or a screen-share/meeting app — unless it is
/// set to stay above every app (Settings.island_always_on_top), in which
/// case only turning the island off in Settings hides it
fn island_should_hide(fullscreen: bool, own_app: bool, share_app: bool, always_on_top: bool) -> bool {
    !always_on_top && (fullscreen || own_app || share_app)
}

/// Re-asserts the topmost bit Windows drops now and then, hides the island
/// while a fullscreen app is in front of its screen (a game, a video, a
/// presentation) or while the app's own window is in front (covering its
/// controls is never right), as an overlay should get out of the way, and
/// folds the card back by itself once the pointer has rested on it a while.
fn upkeep(cx: &mut App) {
    // Windows' animation-effects setting can change while the island
    // runs; follow it here too (sync only runs on snapshot changes)
    let reduce = !native::animations_enabled();
    if cx.reduce_motion() != reduce {
        cx.set_reduce_motion(reduce);
    }
    let (hwnd, fullscreen) = {
        let i = island(cx);
        if i.hwnd == 0 {
            return;
        }
        (i.hwnd, native::fullscreen_app_active(i.hwnd))
    };
    // Auto-collapse: the card has been open with the pointer idle on it for
    // `ISLAND_AUTO_COLLAPSE_SECONDS` (a live activity's hold ends first, then this).
    // Dragging holds it open; moving the pointer over it restarts the count.
    let auto_collapse_duration = Duration::from_secs(ISLAND_AUTO_COLLAPSE_SECONDS);
    if island(cx).expanded
        && !island(cx).dragging
        && island(cx).expanded_at.is_some_and(|at| at.elapsed() >= auto_collapse_duration)
    {
        {
            let i = island(cx);
            i.peeking = false;
            i.peek_seq = i.peek_seq.wrapping_add(1);
        }
        collapse(cx);
    }
    // Hidden for the apps it steps aside for — a fullscreen game or video,
    // the app's own window (a pill over a maximized settings window would
    // cover its controls), a screen-share/meeting app (a pill on top is in
    // the way of every participant) — unless Settings.island_always_on_top
    // keeps it above every app instead (the upkeep's topmost re-assert
    // below then holds it there over borderless fullscreen games too;
    // a truly exclusive fullscreen owns the display, nothing overlays it)
    let hide = island_should_hide(
        fullscreen,
        crate::state::foreground_is_app(),
        crate::state::foreground_is_share_app(),
        island(cx).always_on_top,
    );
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
            i.actions_open = false;
        }
        // Fold before hiding, so it comes back as a pill
        resize_now(cx);
        native::hide(hwnd);
        island(cx).shown = false;
        return;
    }
    // A morph left mid-flight by a hidden period (no frames arrive while
    // the window is hidden, so its next-frame steps stall) snaps to its
    // target instead of sitting clipped between pill and card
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
        island(cx).hidden_for_fullscreen = false;
        resize_now(cx);
        native::show(hwnd);
        native::ensure_topmost(hwnd);
        island(cx).shown = true;
    }
    if !island(cx).hidden_for_fullscreen {
        native::ensure_topmost(hwnd);
        // Re-assert the borderless shape, but never while a morph or a drag
        // is moving the window: this timer would yank it to its target size
        // mid-animation and off its anchor
        if !island(cx).morphing && !island(cx).dragging {
            native::hide_border(hwnd);
            let (width, height) = size_now(cx);
            let anchor = island(cx).anchor;
            // No window to borrow here: the window's DPI is the scale GPUI
            // itself tracks from WM_DPICHANGED
            let scale = native::dpi(hwnd).map_or(1., |d| d as f32 / 96.);
            fit_around(hwnd, anchor, (width, height), scale);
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

/// The anchor a dropped island docks at: let go within SNAP_DIST of a
/// snap target's top-left, the folded pill lands flush there; anywhere
/// else the anchor stands (a free place, saved as dragged)
fn snapped_anchor(hwnd: isize, anchor: (i32, i32)) -> (i32, i32) {
    let (Some(rect), Some(client)) = (native::outer_rect(hwnd), native::client_rect(hwnd)) else { return anchor };
    let scale = native::dpi(hwnd).map_or(1., |dpi| dpi as f32 / 96.);
    let frame_w = (rect.width() - client.width()).max(0);
    let frame_h = (rect.height() - client.height()).max(0);
    let (logical_w, logical_h) = folded_size();
    let folded_w = (logical_w * scale).round() as i32 + frame_w;
    let folded_h = (logical_h * scale).round() as i32 + frame_h;
    let Some(area) = native::work_area_at(anchor.0, anchor.1).or_else(native::primary_work_area) else { return anchor };
    let margin = (ISLAND_MARGIN * scale).round() as i32;
    let tl = (anchor.0 - folded_w / 2, anchor.1);
    let mut best: Option<(i32, (i32, i32))> = None;
    for target in snap_targets(area, folded_w, folded_h, margin) {
        let dist = (target.0 - tl.0).abs().max((target.1 - tl.1).abs());
        if dist <= SNAP_DIST && best.is_none_or(|(b, _)| dist < b) {
            best = Some((dist, target));
        }
    }
    match best {
        Some((_, (x, y))) => (x + folded_w / 2, y),
        None => anchor,
    }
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
            if island(cx).dragging {
                // The pointer moves the window: its new middle is where the
                // pill folds back to, and where the next opening grows from
                let hwnd = island(cx).hwnd;
                island(cx).anchor = anchor_now(hwnd);
                if this.saved_at.elapsed() >= DRAG_SAVE_EVERY {
                    this.saved_at = Instant::now();
                    remember_place(cx);
                }
            }
        });
        IslandRoot { saved_at: Instant::now(), down_anchor: None, down_at: None, _bounds: bounds }
    }

    fn finish_drag(&mut self, cx: &mut gpui_kit::Context<Self>) {
        island(cx).dragging = false;
        let hwnd = island(cx).hwnd;
        let now_anchor = anchor_now(hwnd);
        island(cx).anchor = now_anchor;
        // Straight down from the folded pill and let go: open the card
        // where it lands (the place is kept, as a drag's would be)
        let pulled_down = match (self.down_anchor, now_anchor) {
            (Some((fx, fy)), Some((tx, ty))) => {
                !island(cx).expanded && ty - fy >= PULL_DOWN_MIN && (tx - fx).abs() <= 16
            }
            _ => false,
        };
        // A tap (pressed and let go without the island moving) opens the
        // window instead of dragging: no place moved, nothing to save. A
        // still press held past LONG_PRESS opens the menu instead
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
            expand(cx);
            self.saved_at = Instant::now();
            remember_place(cx);
            return;
        }
        // Let go near an edge or corner: dock flush there (the anchor
        // moves, the window is put back around it at once, and the saved
        // place below is the docked one)
        if let Some(anchor) = now_anchor {
            let snapped = snapped_anchor(hwnd, anchor);
            if snapped != anchor {
                island(cx).anchor = Some(snapped);
                resize_now(cx);
            }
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
        // The content box is always the target size, never the viewport:
        // GPUI's viewport lags the native resize (it is learned from the
        // platform resize, deferred while an update is in flight — at
        // startup it sits at the creation size, frame included, for a
        // moment), and a layout sized by it jumps sideways when it
        // catches up. The root only sizes to the viewport while morphing,
        // where the growing window reveals the centered target box;
        // settled, root and content are the target box at the origin,
        // which is exactly the window then, whatever the viewport says.
        let morphing = island(cx).morphing;
        let viewport = window.viewport_size();
        let (root_w, root_h) =
            if morphing { (viewport.width, viewport.height) } else { (px(target_width), px(target_height)) };
        let (content_w, content_h) = (px(target_width), px(target_height));
        let (window_width, window_height) = window_size(cx);
        let radius = (window_width.min(window_height) / 2.).min(30.);

        let root = div()
            .id("island-root")
            .flex()
            .w(root_w)
            .h(root_h)
            .rounded(px(radius))
            // The rim: a hairline of white just inside the rounded edge
            // (the reference island's ring), so the black face reads
            // crisply against any wallpaper instead of dissolving into it
            .border_1()
            .border_color(gpui_kit::rgba(0xFFFFFF16))
            // The face fills the whole window, whatever size the morph is at:
            // a smaller inner box would show a grey frame around it while
            // folding, and an overshooting spring would expose one while
            // opening
            .bg(gpui_kit::rgba(0x000000FF))
            .text_color(gpui_kit::rgba(0xF4F7FCFF))
            .text_size(theme::FS_SMALL)
            .font_family(theme::FONT)
            .overflow_hidden();
        // The card grows downward from its top edge (the anchor), so the
        // header is never cut off by the still-short window
        let root = root.justify_center().items_start();
        root.on_hover(|hovered, _, cx| hover_changed(*hovered, cx))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                // The system's move loop can swallow the button-up, leaving
                // `dragging` stuck (and blocking expand/collapse/upkeep); the
                // first move without the left button ends the drag instead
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
                    // With the menu card showing, its rows take the clicks
                    // and the island itself does not drag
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
                cx.listener(|this, _, _, cx| {
                    if island(cx).dragging {
                        this.finish_drag(cx);
                    }
                }),
            )
            .child(div().flex_none().w(content_w).h(content_h).overflow_hidden().child(view::view(cx)))
    }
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
        assert_eq!(expanded_size(), (ISLAND_EXPANDED_WIDTH, ISLAND_EXPANDED_HEIGHT));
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
        let (_, buds_h) = expanded_size_for(true, false);
        assert!(with_buds <= buds_h, "worst stack with buds {with_buds} exceeds {buds_h}");
        // With the detail row too: two of its 9.5 px lines under the strip
        let with_details = with_buds + 7. + line(9.5) * 2.;
        let (_, details_h) = expanded_size_for(true, true);
        assert!(with_details <= details_h, "worst stack with details {with_details} exceeds {details_h}");
        // And the detail row on its own (no strip: only secondary fields)
        let (_, only_details_h) = expanded_size_for(false, true);
        assert!(
            worst + 7. + line(9.5) * 2. <= only_details_h,
            "worst stack with only details exceeds {only_details_h}"
        );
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
        // Padding + header + gap, then each row and the gaps between them
        assert_eq!(menu_height(5), 26. + 20. + 7. + 5. * 32. + 4. * 4.);
        assert_eq!(menu_height(7), 26. + 20. + 7. + 7. * 32. + 6. * 4.);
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
        // As are the buttons opening the developer-mode screens, even
        // when a saved menu list still contains them
        let screens: Vec<String> =
            ["diagnostics", "processes", "main", "off"].into_iter().map(ToOwned::to_owned).collect();
        assert_eq!(visible_menu(&screens, Idle, false), ["main", "off"]);
        assert_eq!(visible_menu(&screens, Idle, true), ["diagnostics", "processes", "main", "off"]);
    }

    #[test]
    fn always_on_top_keeps_the_island_above_every_app() {
        // Stepping aside (default off): any of the three hides it
        assert!(island_should_hide(true, false, false, false));
        assert!(island_should_hide(false, true, false, false));
        assert!(island_should_hide(false, false, true, false));
        assert!(!island_should_hide(false, false, false, false));
        // Staying on top: nothing hides it short of turning it off
        assert!(!island_should_hide(true, true, true, true));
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
        let app = gpui_kit::TestAppContext::single();
        app.update(|cx| {
            let i = super::island(cx);
            i.enabled = true;
            i.expanded = false;
            i.peeking = false;
            super::summon(cx);
            let after = super::island(cx);
            assert!(after.expanded, "summon must expand the island");
            assert!(after.peeking, "summon must mark peeking for timed auto-fold");
        });
    }
}
