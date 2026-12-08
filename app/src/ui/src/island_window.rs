//! The KikuLink Island's window: a small, frameless overlay on the desktop
//! with what the stream does (the bit rate, a graph of it, the codec, the
//! battery). It starts as a slim pill at the top center of the primary
//! screen; the pointer over it expands it, as the iPhone's Dynamic Island
//! does, and taking the pointer away folds it up again. Dragging it moves
//! it anywhere on the desktop, and the place it was let go at is saved.
//! It never takes the focus, shows above other windows, and its glass
//! follows Settings > Opacity.
//!
//! The page in it: screens/island.rs.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, size,
};
use ipc::Settings;
use win_sys::window as native;

use crate::screens;
use crate::theme::{self, ActivePalette as _};
use crate::windows::hwnd;

/// The folded pill
const ISLAND_WIDTH: f32 = 232.;
const ISLAND_HEIGHT: f32 = 34.;
/// The expanded card: the graph and every value
pub const ISLAND_EXPANDED_WIDTH: f32 = 300.;
pub const ISLAND_EXPANDED_HEIGHT: f32 = 132.;
/// How far from the top of the work area the pill starts (logical pixels)
const ISLAND_MARGIN: f32 = 10.;
/// How often a drag in progress saves its place (it saves once more when let go)
const DRAG_SAVE_EVERY: Duration = Duration::from_millis(400);

#[derive(Default)]
struct Island {
    window: Option<AnyWindowHandle>,
    hwnd: isize,
    expanded: bool,
    sampling: bool,
}

/// The last bit rates the island's graph draws, oldest first
#[derive(Default)]
struct History {
    samples: VecDeque<u32>,
}

impl Global for History {}

/// The graph's samples, oldest first (at most 18)
pub fn history(cx: &App) -> Vec<u32> {
    cx.try_global::<History>().map(|h| h.samples.iter().copied().collect()).unwrap_or_default()
}

pub fn is_expanded(cx: &App) -> bool {
    cx.try_global::<Island>().is_some_and(|i| i.expanded)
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

/// Whether the island is on screen
pub fn open(cx: &mut App) -> bool {
    let Some(window) = island(cx).window else { return false };
    if window.update(cx, |_, _, _| ()).is_ok() {
        return true;
    }
    island(cx).window = None;
    island(cx).hwnd = 0;
    false
}

/// Settings.island_enabled: shows the island, or takes it away
pub fn sync(settings: &Settings, cx: &mut App) {
    if !settings.island_enabled {
        hide(cx);
    } else if !open(cx) {
        show(cx);
    } else {
        // Opacity and the values may have changed
        cx.refresh_windows();
    }
}

/// Makes and shows the island (where the settings put it)
pub fn show(cx: &mut App) {
    if !open(cx) && !create(cx) {
        return;
    }
    let hwnd = island(cx).hwnd;
    if hwnd != 0 {
        native::show(hwnd);
    }
    start_sampling(cx);
    tracing::info!("[island] shown");
}

/// Takes the island off the screen and removes its window
pub fn hide(cx: &mut App) {
    if !open(cx) {
        return;
    }
    island(cx).sampling = false;
    let hwnd = std::mem::take(&mut island(cx).hwnd);
    let Some(window) = island(cx).window.take() else { return };
    if hwnd != 0 {
        native::hide(hwnd);
    }
    // Not from inside the window's own update: the window goes after it
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    });
}

fn create(cx: &mut App) -> bool {
    let settings = crate::app::core(cx).read(cx).snap().map(|s| s.settings.clone());
    let (width, height) = size_now(cx);
    let saved = settings.as_ref().and_then(|s| Some((s.island_x?, s.island_y?)));
    let bounds = WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_resizable: false,
        is_minimizable: false,
        // The page draws the glass itself, with the opacity setting
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let mut native_handle = 0;
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        native_handle = hwnd(window);
        native::round_corners(native_handle);
        // A click on it leaves the focus where it is
        native::set_no_activate(native_handle, true);
        place_initial(native_handle, saved, (width, height));
        cx.new(|cx| IslandRoot::new(window, cx))
    });
    match opened {
        Ok((handle, _)) => {
            let i = island(cx);
            i.window = Some(handle);
            i.hwnd = native_handle;
            true
        }
        Err(e) => {
            tracing::error!("[island] cannot open the window: {e}");
            false
        }
    }
}

/// Where the island was last seen, kept inside a screen's work area, or
/// the top center of the primary screen (physical pixels)
fn place_initial(hwnd: isize, saved: Option<(i32, i32)>, (width, height): (f32, f32)) {
    let scale = native::dpi(hwnd).map_or(1., |dpi| dpi as f32 / 96.);
    let w = (width * scale).round() as i32;
    let h = (height * scale).round() as i32;
    let Some((x, y)) = saved else {
        center_top(hwnd, (width, height));
        return;
    };
    let area = native::work_area_at(x + w / 2, y + h / 2).or_else(native::primary_work_area);
    let (x, y) = match area {
        Some(a) => (x.clamp(a.left, (a.right - w).max(a.left)), y.clamp(a.top, (a.bottom - h).max(a.top))),
        None => (x, y),
    };
    native::set_bounds(hwnd, x, y, w, h);
}

/// The top center of the primary screen's work area (physical pixels)
fn center_top(hwnd: isize, (width, height): (f32, f32)) -> Option<(i32, i32)> {
    let area = native::primary_work_area()?;
    let scale = native::dpi(hwnd).map_or(1., |dpi| dpi as f32 / 96.);
    let w = (width * scale).round() as i32;
    let h = (height * scale).round() as i32;
    let margin = (ISLAND_MARGIN * scale).round() as i32;
    let (x, y) = ((area.left + area.right - w) / 2, area.top + margin);
    native::set_bounds(hwnd, x, y, w, h);
    Some((x, y))
}

/// The pointer came over the pill: it expands
pub fn expand(cx: &mut App) {
    if island(cx).expanded {
        return;
    }
    island(cx).expanded = true;
    resize(cx);
}

/// The pointer left: the pill folds up, keeping its top edge
pub fn collapse(cx: &mut App) {
    if !island(cx).expanded {
        return;
    }
    island(cx).expanded = false;
    resize(cx);
}

/// The island's window takes the size it has now, its top-left staying put
fn resize(cx: &mut App) {
    let Some(handle) = island(cx).window else { return };
    let (width, height) = size_now(cx);
    let _ = handle.update(cx, |_, window, _| window.resize(size(px(width), px(height))));
}

/// The place the island was dragged to (physical pixels) is kept
pub fn remember_place(cx: &mut App) {
    let Some((x, y)) = placed_now(cx) else { return };
    crate::app::save_settings(
        move |s| {
            s.island_x = Some(x);
            s.island_y = Some(y);
        },
        cx,
    );
}

/// Samples the bit rate for the graph while the island is on screen
fn start_sampling(cx: &mut App) {
    if island(cx).sampling {
        return;
    }
    island(cx).sampling = true;
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let alive = cx.update(|cx| {
                if !open(cx) {
                    cx.default_global::<Island>().sampling = false;
                    return false;
                }
                let bitrate = crate::app::core(cx)
                    .read(cx)
                    .snap()
                    .and_then(|s| s.stream.info.as_ref().map(|i| i.bitrate_kbps))
                    .unwrap_or(0);
                let h = cx.default_global::<History>();
                h.samples.push_back(bitrate);
                while h.samples.len() > 18 {
                    h.samples.pop_front();
                }
                cx.refresh_windows();
                true
            });
            if !alive {
                break;
            }
        }
    })
    .detach();
}

fn placed_now(cx: &mut App) -> Option<(i32, i32)> {
    if !open(cx) {
        return None;
    }
    let hwnd = island(cx).hwnd;
    native::outer_rect(hwnd).map(|a| (a.left, a.top))
}

/// What the island's window holds: its page, and the drag in progress
struct IslandRoot {
    dragging: bool,
    saved_at: Instant,
    _bounds: Subscription,
}

impl IslandRoot {
    fn new(window: &mut Window, cx: &mut gpui_kit::Context<Self>) -> IslandRoot {
        let bounds = cx.observe_window_bounds(window, |this, _, cx| {
            if this.dragging && this.saved_at.elapsed() >= DRAG_SAVE_EVERY {
                this.saved_at = Instant::now();
                remember_place(cx);
            }
        });
        IslandRoot { dragging: false, saved_at: Instant::now(), _bounds: bounds }
    }
}

impl Render for IslandRoot {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let expanded = cx.try_global::<Island>().is_some_and(|i| i.expanded);
        let opacity = crate::app::core(cx).read(cx).snap().map_or(1.0, |s| f32::from(s.settings.glass_opacity) / 100.);
        div()
            .id("island-root")
            .size_full()
            .rounded(px(if expanded { 20. } else { 17. }))
            .border_1()
            .border_color(p.border.opacity(0.6))
            .bg(p.bg.opacity(opacity))
            .text_color(p.text)
            .text_size(theme::FS_SMALL)
            .font_family(theme::FONT)
            .overflow_hidden()
            .on_hover(|hovered, _, cx| {
                if *hovered {
                    expand(cx);
                } else {
                    collapse(cx);
                }
            })
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    this.dragging = true;
                    this.saved_at = Instant::now();
                    window.start_window_move();
                }),
            )
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dragging = false;
                    remember_place(cx);
                }),
            )
            .child(screens::island::view(cx))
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
}
