//! The KikuLink Island's window: a small, frameless overlay on the desktop
//! with what the stream does (the bit rate, a graph of it, the codec, the
//! battery). It starts as a slim pill at the top center of the primary
//! screen; the pointer over it expands it, as the iPhone's Dynamic Island
//! does, and taking the pointer away folds it up again. Dragging it moves
//! it anywhere on the desktop, and the place it was let go at is saved.
//! It never takes the focus, shows above other windows, folds itself away while
//! a fullscreen app is in front, and opens for a moment when the stream
//! connects, disconnects or changes codec (a live activity). Its face is
//! solid black with no border in either theme.
//!
//! The page in it: screens/island.rs.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Global, InteractiveElement as _, IntoElement,
    MouseMoveEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, size,
};
use ipc::{Settings, StreamState};
use win_sys::window as native;

use crate::screens;
use crate::theme;
use crate::windows::hwnd;

/// The folded pill
const ISLAND_WIDTH: f32 = 232.;
const ISLAND_HEIGHT: f32 = 36.;
/// The expanded card: the graph and every value
pub const ISLAND_EXPANDED_WIDTH: f32 = 312.;
pub const ISLAND_EXPANDED_HEIGHT: f32 = 156.;
/// How far from the top of the work area the pill starts (logical pixels)
const ISLAND_MARGIN: f32 = 10.;
/// The graph's bars: the bit rates kept, oldest first
pub const GRAPH_SAMPLES: usize = 18;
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
/// The graph's samples: often while it shows, less often while folded
const SAMPLE_EXPANDED: Duration = Duration::from_millis(700);
const SAMPLE_FOLDED: Duration = Duration::from_millis(1200);
/// A live activity keeps the card open this long (milliseconds); two of them
/// closer together than [`PEEK_COOLDOWN`] are one
const ISLAND_PEEK_TIME_MS: u64 = 2600;
/// A flapping stream must not open the island every time
const PEEK_COOLDOWN: Duration = Duration::from_secs(6);
/// The card folds itself after this long with the pointer idle on it (moving
/// the pointer over it restarts the count; dragging holds it open). The
/// pointer leaving folds it sooner, as before.
const ISLAND_AUTO_COLLAPSE_SECONDS: u64 = 4;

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
    /// The point the window morphs around (physical pixels): the horizontal
    /// center and the top edge, kept while the pill becomes the card and back
    anchor: Option<(i32, i32)>,
    dragging: bool,
    hovered: bool,
    /// A live activity is showing: the card stays open for its moment even if
    /// the pointer leaves, and a hover-out must not fold it early
    peeking: bool,
    /// Settings.island_peek
    peek_enabled: bool,
    /// The stream state and codec the island last saw, for live activities
    seen_state: Option<StreamState>,
    seen_codec: String,
    last_peek: Option<Instant>,
    /// A fullscreen app is in front: the window is hidden until it leaves
    hidden_for_fullscreen: bool,
    /// When the window last changed size, for the hover grace after a resize
    last_resize: Option<Instant>,
    /// The screen the island was last placed on (Settings.island_display as
    /// last applied); a change moves the window there
    display: Option<String>,
    /// When the card last opened or the pointer last moved on it, for the
    /// auto-collapse
    expanded_at: Option<Instant>,
}

/// The last bit rates the island's graph draws, oldest first
#[derive(Default)]
struct History {
    samples: VecDeque<u32>,
}

impl Global for History {}

/// The graph's samples, oldest first (at most [`GRAPH_SAMPLES`])
pub fn history(cx: &App) -> Vec<u32> {
    cx.try_global::<History>().map(|h| h.samples.iter().copied().collect()).unwrap_or_default()
}

pub fn is_expanded(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.expanded)
}

/// Whether `hwnd` is the island's own window. Its page draws a transparent
/// shape, so the theme must not give it an opaque canvas or a backdrop.
pub fn is_window(hwnd: isize, cx: &App) -> bool {
    hwnd != 0 && cx.try_global::<Island>().is_some_and(|i| i.hwnd == hwnd)
}

impl Global for Island {}

fn island(cx: &mut App) -> &mut Island {
    cx.default_global::<Island>()
}

/// The island's size now (logical pixels)
pub fn size_now(cx: &App) -> (f32, f32) {
    if cx.try_global::<Island>().is_some_and(|i| i.expanded) {
        (ISLAND_EXPANDED_WIDTH, ISLAND_EXPANDED_HEIGHT)
    } else {
        (ISLAND_WIDTH, ISLAND_HEIGHT)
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
    false
}

/// Redraws the island only: the other windows do not show its values, so a
/// stream update or a new sample must not repaint the whole application
fn refresh(cx: &mut App) {
    let Some(handle) = island(cx).window else { return };
    let _ = handle.update(cx, |_, window, _| window.refresh());
}

/// Settings.island_enabled: shows the island, or takes it away
pub fn sync(settings: &Settings, cx: &mut App) {
    let (existed, display_changed) = {
        let i = island(cx);
        i.peek_enabled = settings.island_peek;
        i.enabled = settings.island_enabled;
        let changed = i.display != settings.island_display;
        i.display = settings.island_display.clone();
        (i.window.is_some(), changed)
    };
    if !settings.island_enabled {
        hide(cx);
        return;
    }
    let existed = existed && open(cx);
    if !existed || !island(cx).shown {
        show(cx);
    }
    // A newly chosen screen moves the island there (a fresh window was
    // already placed there by `create`; a drag in progress wins)
    if display_changed && existed && !island(cx).dragging {
        move_to_display(settings, cx);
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
            i.seen_state = None;
            i.seen_codec.clear();
        }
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
        i.shown = false;
        i.seen_state = None;
        i.seen_codec.clear();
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
    let settings = crate::app::core(cx).read(cx).snap().map(|s| s.settings.clone());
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

/// The point the island stays centered on while it opens and folds: the
/// horizontal middle and top edge of the window (physical pixels)
fn anchor_now(hwnd: isize) -> Option<(i32, i32)> {
    native::outer_rect(hwnd).map(|r| (r.left + r.width() / 2, r.top))
}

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
        Some((center, top)) => {
            let area = native::work_area_at(center, top).or_else(native::primary_work_area);
            match area {
                Some(a) => (
                    (center - w / 2).clamp(a.left, (a.right - w).max(a.left)),
                    top.clamp(a.top, (a.bottom - h).max(a.top)),
                ),
                None => (center - w / 2, top),
            }
        }
        None => (rect.left, rect.top),
    };
    if rect.left != x || rect.top != y || rect.width() != w || rect.height() != h {
        native::set_bounds(hwnd, x, y, w, h);
    }
    // Last line of defence for the corners: even if the swap chain presents
    // an opaque buffer, the part of the window outside the pill's own curve
    // is not part of the window, so no frame colour can show there
    let radius = ((height / 2.).min(30.) * scale).round() as i32;
    if !native::set_round_region(hwnd, w, h, radius) {
        // Do not leave an old or partial hard region hiding transparent pixels;
        // let DWM apply its native rounded corners instead.
        let _ = native::clear_round_region(hwnd);
        let _ = native::round_corners(hwnd);
    }
}

/// Places the freshly opened window where it was last dragged when that
/// place is on the chosen screen, else at the top center of the chosen
/// screen (the primary when none is chosen), and returns the point it morphs
/// around: its middle and top edge (physical pixels). The invisible frame
/// GPUI's pop-up keeps around its page is counted, so the pill itself is what
/// is centered.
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
        None => ((area.left + area.right - w) / 2, area.top + margin),
    };
    native::set_bounds(hwnd, x, y, w, h);
    Some((x + w / 2, y))
}

/// Moves the island to the top center of the screen the settings now choose
/// (the primary when none is chosen), keeping its current size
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
    island(cx).anchor = Some((area.left + area.width() / 2, area.top + margin));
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
    }
    resize(cx);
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
    let velocity = velocity + (stiffness * (1. - progress) - damping * velocity) * dt;
    (progress + velocity * dt, velocity)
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
    window.resize(size(px(width), px(height)));
    // One SetWindowPos for size and place: the window keeps its middle on
    // the anchor on every frame instead of drifting while it grows
    fit_around(morph.hwnd, morph.anchor, (width, height), window.scale_factor());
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
            let _ = handle.update(cx, |_, window, _| {
                window.on_next_frame(move |window, cx| morph_step(morph, window, cx));
            });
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
    let _ = handle.update(cx, |_, window, _| {
        window.resize(size(px(width), px(height)));
        // Same update, before the paint: size and place move together in one
        // SetWindowPos, so the window never drifts from its anchor
        fit_around(hwnd, anchor, (width, height), window.scale_factor());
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
    cx.spawn(async move |cx: &mut AsyncApp| {
        let peek_duration = Duration::from_millis(ISLAND_PEEK_TIME_MS);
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
}

/// Reads the stream's state and codec once per core update and starts a live
/// activity when they changed. The snapshot is small enough to read here; the
/// island's page reads it anyway when it draws.
fn note_stream(cx: &mut App) {
    let (state, codec) = {
        let core = crate::app::core(cx);
        let core = core.read(cx);
        let Some(snapshot) = core.snap() else { return };
        (snapshot.stream.state, snapshot.stream.info.as_ref().map(|i| i.codec.clone()).unwrap_or_default())
    };
    let (previous, previous_codec) = {
        let i = island(cx);
        (i.seen_state, i.seen_codec.clone())
    };
    let activity = seen_activity(previous, &previous_codec, state, &codec);
    {
        let i = island(cx);
        i.seen_state = Some(state);
        i.seen_codec = codec;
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
    let frame = (rect.width() - client.width()).max(0);
    let folded = (ISLAND_WIDTH * scale).round() as i32 + frame;
    let (x, y) = (anchor.0 - folded / 2, anchor.1);
    // The screen it was dropped on becomes the chosen screen, so the
    // settings show where the island now lives
    let device = native::device_at_point(anchor.0, anchor.1);
    crate::app::save_settings(
        move |s| {
            s.island_display = device;
            s.island_x = Some(x);
            s.island_y = Some(y);
        },
        cx,
    );
}

/// Wakes while the island is on screen: samples the bit rate for the graph,
/// keeps the window on top, and steps aside for a fullscreen app. The interval
/// is short only while the graph is visible; while folded, the pill's text
/// comes from the core's own updates.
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
            let every = cx.update(|cx| if is_expanded(cx) { SAMPLE_EXPANDED } else { SAMPLE_FOLDED });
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

/// One bit rate for the graph, then a repaint of the island alone when the
/// graph is what changed
fn sample(cx: &mut App) {
    let bitrate =
        crate::app::core(cx).read(cx).snap().and_then(|s| s.stream.info.as_ref().map(|i| i.bitrate_kbps)).unwrap_or(0);
    {
        let h = cx.default_global::<History>();
        h.samples.push_back(bitrate);
        while h.samples.len() > GRAPH_SAMPLES {
            h.samples.pop_front();
        }
    }
    if is_expanded(cx) {
        refresh(cx);
    }
}

/// Re-asserts the topmost bit Windows drops now and then, hides the island
/// while a fullscreen app is in front of its screen (a game, a video, a
/// presentation), as an overlay should get out of the way, and folds the card
/// back by itself once the pointer has rested on it a while.
fn upkeep(cx: &mut App) {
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
    // Do not auto-collapse while the island window is active (e.g. a dialog is open).
    if island(cx).expanded
        && !island(cx).dragging
        && island(cx).expanded_at.is_some_and(|at| at.elapsed() >= auto_collapse_duration)
        && island(cx).window.is_some()    {        {            let i = island(cx);            i.peeking = false;            i.peek_seq = i.peek_seq.wrapping_add(1);        }        collapse(cx);
    }
    if fullscreen && !island(cx).hidden_for_fullscreen {
        {
            let i = island(cx);
            i.hidden_for_fullscreen = true;
            i.hover_seq = i.hover_seq.wrapping_add(1);
            i.peek_seq = i.peek_seq.wrapping_add(1);
            i.expanded = false;
            i.expanded_at = None;
            i.hovered = false;
            i.peeking = false;
        }
        // Fold before hiding, so it comes back as a pill
        resize_now(cx);
        native::hide(hwnd);
        island(cx).shown = false;
        return;
    }
    if !fullscreen && island(cx).hidden_for_fullscreen {
        island(cx).hidden_for_fullscreen = false;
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

/// What the island's window holds: its page, and the drag in progress
struct IslandRoot {
    saved_at: Instant,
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
        IslandRoot { saved_at: Instant::now(), _bounds: bounds }
    }

    fn finish_drag(&mut self, cx: &mut gpui_kit::Context<Self>) {
        island(cx).dragging = false;
        let hwnd = island(cx).hwnd;
        island(cx).anchor = anchor_now(hwnd);
        if island(cx).expanded {
            island(cx).expanded_at = Some(Instant::now());
        }
        self.saved_at = Instant::now();
        remember_place(cx);
    }
}

impl Render for IslandRoot {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        let (target_width, target_height) = size_now(cx);
        let (_, window_height) = window_size(cx);
        let radius = (window_height / 2.).min(30.);

        div()
            .id("island-root")
            .flex()
            .justify_center()
            // The card grows downward from the top edge (the anchor), so its
            // header is never cut off by the still-short window
            .items_start()
            .size_full()
            .rounded(px(radius))
            // The face fills the whole window, whatever size the morph is at:
            // a smaller inner box would show a grey frame around it while
            // folding, and an overshooting spring would expose one while
            // opening
            .bg(gpui_kit::rgba(0x000000FF))
            .text_color(gpui_kit::rgba(0xF4F7FCFF))
            .text_size(theme::FS_SMALL)
            .font_family(theme::FONT)
            .overflow_hidden()
            .on_hover(|hovered, _, cx| hover_changed(*hovered, cx))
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
                    {
                        let i = island(cx);
                        i.dragging = true;
                        i.hover_seq = i.hover_seq.wrapping_add(1);
                    }
                    this.saved_at = Instant::now();
                    window.start_window_move();
                }),
            )
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if island(cx).dragging {
                        this.finish_drag(cx);
                    }
                }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(target_width))
                    .h(px(target_height))
                    .overflow_hidden()
                    .child(screens::island::view(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::testing::{Harness, snapshot};

    fn page_opens(cx: &mut TestAppContext, expanded: bool) {
        let mut h = Harness::start(cx, snapshot());
        if expanded {
            cx.update(|cx| cx.default_global::<Island>().expanded = true);
        }
        let (width, height) =
            if expanded { (ISLAND_EXPANDED_WIDTH, ISLAND_EXPANDED_HEIGHT) } else { (ISLAND_WIDTH, ISLAND_HEIGHT) };
        let (w, _) = h.open_sized(cx, (width, height), |window, cx| cx.new(|cx| IslandRoot::new(window, cx)));
        h.settle(cx);
        h.on(cx, w, |_, _| ());
    }

    #[gpui_kit::test]
    fn the_island_draws_folded_and_expanded(cx: &mut TestAppContext) {
        page_opens(cx, false);
        page_opens(cx, true);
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
}
