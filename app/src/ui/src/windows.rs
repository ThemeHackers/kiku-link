//! The main window (960×640, 760×640 for the setup), and the rule that ends
//! the UI process: a closed window is gone but the process stays, so that
//! opening it again from the tray is instant, and the process exits after
//! no window was open for a few minutes (the core keeps streaming without
//! it). With "Minimize to System Tray" off, closing the main window exits
//! KikuLink, core included, as the tray's Exit does (v1).
//!
//! GPUI fixes a window's minimum size when it makes the window, so the main
//! window gets the setup's (the smaller one) and win-sys raises it to the
//! normal minimum outside the setup.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Global, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, px, size,
};
use ipc::Method;
use raw_window_handle::RawWindowHandle;

use crate::app::{self, Route};
use crate::shell::MainWindow;
use crate::theme::{ActivePalette as _, GlassBackdrop};

/// Exit after no window has been open this long
const HIDDEN_EXIT_AFTER: Duration = Duration::from_secs(180);
/// Hidden this long, the resident UI process hands its idle pages back to
/// Windows (they fault back when a window opens again): with "stay in tray"
/// (idle-exit off) the process would otherwise hold its full set for days
const HIDDEN_TRIM_AFTER: Duration = Duration::from_secs(10);
/// The main window's size during the first-run setup (logical pixels)
const SETUP_WIDTH: f32 = 760.;
const SETUP_HEIGHT: f32 = 640.;
const MAIN_WIDTH: f32 = 960.;
const MAIN_HEIGHT: f32 = 640.;
/// The main window's minimum: Home keeps two columns of devices (issue #86)
const MAIN_MIN_WIDTH: f32 = 780.;
const MAIN_MIN_HEIGHT: f32 = 520.;

/// The icon resource build.rs embeds app.ico as
const ICON_RESOURCE: u16 = 101;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppliedBackdrop {
    Opaque,
    Win11Mica,
    Win11Acrylic,
    LegacyBlurred,
}

#[derive(Default)]
struct Windows {
    main: Option<AnyWindowHandle>,
    main_hwnd: isize,
    /// Where the main window was when it closed: it opens there again
    main_bounds: Option<WindowBounds>,
    /// The main window's bounds while the setup has it
    before_setup: Option<WindowBounds>,
    /// Last applied DWM/GPUI backdrop per HWND to avoid redundant transitions
    backdrops: HashMap<isize, AppliedBackdrop>,
}

impl Global for Windows {}

fn windows(cx: &mut App) -> &mut Windows {
    cx.default_global::<Windows>()
}

/// Mica needs Windows 11 (build 22000). On Windows 10 a transparent window
/// would show the desktop through it, so there the windows stay opaque.
pub fn mica_supported() -> bool {
    windows_version::OsVersion::current().build >= 22000
}

/// Whether Windows supports the requested Liquid Glass backdrop right now.
pub fn glass_backdrop_available(_backdrop: GlassBackdrop) -> bool {
    windows_version::OsVersion::current().build >= 17763 && win_sys::window::transparency_enabled()
}

fn target_backdrop(cx: &App) -> AppliedBackdrop {
    let p = cx.palette();
    if !p.glass || !glass_backdrop_available(p.backdrop) {
        return AppliedBackdrop::Opaque;
    }
    if windows_version::OsVersion::current().build >= 22621 {
        match p.backdrop {
            GlassBackdrop::Mica => AppliedBackdrop::Win11Mica,
            GlassBackdrop::Acrylic => AppliedBackdrop::Win11Acrylic,
        }
    } else {
        AppliedBackdrop::LegacyBlurred
    }
}

/// Initial GPUI `WindowBackgroundAppearance` matching the active theme.
pub fn initial_background(cx: &App) -> WindowBackgroundAppearance {
    match target_backdrop(cx) {
        AppliedBackdrop::Opaque => WindowBackgroundAppearance::Opaque,
        AppliedBackdrop::Win11Mica | AppliedBackdrop::Win11Acrylic => WindowBackgroundAppearance::MicaBackdrop,
        AppliedBackdrop::LegacyBlurred => WindowBackgroundAppearance::Blurred,
    }
}

/// A window's Win32 handle (0 when it has none)
pub fn hwnd(window: &Window) -> isize {
    match raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Runs a Win32 call that moves, resizes, shows or activates one of our
/// windows right after the current update. Windows delivers that window's own
/// messages (resize, move, activation, a frame) inside such a call, and GPUI
/// drops them while the app is being updated: the window then kept a stale
/// size or missed a frame. Calls queued this way run in the order queued.
pub fn after_update(cx: &App, call: impl FnOnce() + 'static) {
    cx.spawn(async move |_: &mut AsyncApp| call()).detach();
}

/// The main window's Win32 handle, for a system dialog to stand over (0
/// when it is not open)
pub fn main_hwnd(cx: &App) -> isize {
    cx.try_global::<Windows>().map_or(0, |w| if w.main.is_some() { w.main_hwnd } else { 0 })
}

/// No window of ours shows: none is open, or every one is minimized or hidden
/// (the flyout is removed when it hides). A window that cannot be asked (it
/// is being updated right now) counts as shown.
pub fn none_shown(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        .all(|handle| handle.update(cx, |_, window, _| win_sys::window::is_minimized(hwnd(window))).unwrap_or(false))
}

/// Applies dark/light title bar, caption blending, and DWM backdrop to one window.
pub fn configure_window(window: &Window, hwnd: isize, cx: &mut App) {
    if hwnd == 0 {
        return;
    }
    let p = *cx.palette();
    win_sys::window::set_dark_title_bar(hwnd, p.dark);

    let want = target_backdrop(cx);
    let prev = windows(cx).backdrops.insert(hwnd, want);
    if prev != Some(want) {
        match want {
            AppliedBackdrop::Opaque => {
                let _ = win_sys::window::set_system_backdrop(hwnd, win_sys::window::SystemBackdrop::None);
                window.set_background_appearance(WindowBackgroundAppearance::Opaque);
            }
            AppliedBackdrop::Win11Mica => {
                if prev == Some(AppliedBackdrop::LegacyBlurred) {
                    window.set_background_appearance(WindowBackgroundAppearance::Opaque);
                }
                window.set_background_appearance(WindowBackgroundAppearance::MicaBackdrop);
                let _ = win_sys::window::set_system_backdrop(hwnd, win_sys::window::SystemBackdrop::Mica);
            }
            AppliedBackdrop::Win11Acrylic => {
                if prev == Some(AppliedBackdrop::LegacyBlurred) {
                    window.set_background_appearance(WindowBackgroundAppearance::Opaque);
                }
                window.set_background_appearance(WindowBackgroundAppearance::MicaBackdrop);
                let _ = win_sys::window::set_system_backdrop(hwnd, win_sys::window::SystemBackdrop::Acrylic);
            }
            AppliedBackdrop::LegacyBlurred => {
                let _ = win_sys::window::set_system_backdrop(hwnd, win_sys::window::SystemBackdrop::None);
                window.set_background_appearance(WindowBackgroundAppearance::Blurred);
            }
        }
    }

    if matches!(want, AppliedBackdrop::Win11Mica | AppliedBackdrop::Win11Acrylic) {
        let _ = win_sys::window::reset_caption_color(hwnd);
    } else {
        // Classic / fallback: title bar matches the window's opaque canvas
        let bg: gpui_kit::Rgba = p.bg.into();
        let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        win_sys::window::set_caption_color(hwnd, (channel(bg.r), channel(bg.g), channel(bg.b)));
    }
}

pub fn apply_theme(cx: &mut App) {
    let handles = cx.windows();
    let mut alive = Vec::with_capacity(handles.len());
    for handle in handles {
        let _ = handle.update(cx, |_, window, cx| {
            let h = hwnd(window);
            if h != 0 {
                alive.push(h);
                configure_window(window, h, cx);
            }
        });
    }
    windows(cx).backdrops.retain(|h, _| alive.contains(h));
}

/// Shows the main window; `route` opens that screen
pub fn show_main(route: Option<Route>, focus: bool, cx: &mut App) {
    if let Some(route) = route {
        app::navigate(route, cx);
    }
    crate::flyout_window::hide(cx);
    if let Some(main) = windows(cx).main {
        if main.update(cx, |_, _, _| ()).is_ok() {
            // Queued before GPUI's own activation, which runs later too
            if focus {
                to_front(windows(cx).main_hwnd, cx);
            }
            let _ = main.update(cx, |_, window, _| window.activate_window());
            return;
        }
        windows(cx).main = None;
    }
    let setup = app::state(cx).read(cx).setup_active;
    let (width, height) =
        crate::demo::size().unwrap_or(if setup { (SETUP_WIDTH, SETUP_HEIGHT) } else { (MAIN_WIDTH, MAIN_HEIGHT) });
    let bounds = windows(cx)
        .main_bounds
        .filter(|_| !setup)
        .map(at_least_main_min)
        .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, size(px(width), px(height)), cx)));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitlebarOptions { title: Some("KikuLink".into()), ..Default::default() }),
        window_min_size: Some(size(px(SETUP_WIDTH), px(MAIN_MIN_HEIGHT))),
        window_background: initial_background(cx),
        focus,
        show: !crate::demo::hidden(),
        ..Default::default()
    };
    let mut main_hwnd = 0;
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        main_hwnd = hwnd(window);
        configure_window(window, main_hwnd, cx);
        // The title bar and taskbar icons at their own sizes from the .ico
        // (issue #86: one image shrunk is a blue square at 100 % scaling)
        if !win_sys::app_icon::set_window_icons(main_hwnd, ICON_RESOURCE) {
            tracing::warn!("[main] window icons not set");
        }
        set_min_size(main_hwnd, setup);
        // A window that is never shown gets its size only when told
        if crate::demo::hidden() {
            // Any size asked for, also one larger than the screen
            win_sys::window::lift_max_size(main_hwnd);
            window.resize(size(px(width), px(height)));
        }
        window.on_window_should_close(cx, |window, cx| {
            main_closing(window, cx);
            true
        });
        cx.new(|cx| MainWindow::new(window, cx))
    });
    match opened {
        Ok((handle, _)) => {
            windows(cx).main = Some(handle);
            windows(cx).main_hwnd = main_hwnd;
            tracing::info!("[main] shown");
            if focus {
                to_front(main_hwnd, cx);
            }
        }
        Err(e) => tracing::error!("[main] cannot open the window: {e}"),
    }
}

/// Brings the main window to the front right after this update, while the
/// click that asked for it still counts: GPUI's own activation runs later,
/// and Windows can refuse it then (issue #671, the flyout beside Quick
/// Settings). Queue this before `activate_window` so that it runs first.
fn to_front(hwnd: isize, cx: &App) {
    if hwnd == 0 {
        return;
    }
    after_update(cx, move || {
        if !win_sys::window::bring_to_front(hwnd) {
            tracing::warn!("[main] Windows kept another window in front");
        }
    });
}

/// The main window's minimum: the setup's, or the normal one above it
fn set_min_size(hwnd: isize, setup: bool) {
    let raise = if setup { 0 } else { (MAIN_MIN_WIDTH - SETUP_WIDTH) as u16 };
    if !win_sys::window::raise_min_size(hwnd, raise, 0) {
        tracing::warn!("[main] minimum size not set");
    }
}

/// Bounds kept from the setup are widened to the normal minimum
fn at_least_main_min(bounds: WindowBounds) -> WindowBounds {
    match bounds {
        WindowBounds::Windowed(b) if b.size.width < px(MAIN_MIN_WIDTH) => WindowBounds::Windowed(Bounds {
            origin: b.origin,
            size: size(px(MAIN_MIN_WIDTH), b.size.height.max(px(MAIN_MIN_HEIGHT))),
        }),
        other => other,
    }
}

/// The first-run setup has a window size of its own; leaving it restores
/// the one before
pub fn setup_window(active: bool, window: &mut Window, cx: &mut App) {
    let before = windows(cx).before_setup;
    if active {
        if before.is_some() {
            return;
        }
        windows(cx).before_setup = Some(window.window_bounds());
        set_min_size(hwnd(window), true);
        window.resize(size(px(SETUP_WIDTH), px(SETUP_HEIGHT)));
    } else if let Some(before) = before {
        windows(cx).before_setup = None;
        set_min_size(hwnd(window), false);
        window.resize(at_least_main_min(before).get_bounds().size);
    }
}

/// The main window closes. With "Minimize to System Tray" the core shows
/// its one-time "still running in the tray" balloon; without it the core is
/// asked to exit, and its Bye ends this process.
fn main_closing(window: &mut Window, cx: &mut App) {
    let w = windows(cx);
    w.main = None;
    w.main_bounds = Some(w.before_setup.take().unwrap_or_else(|| window.window_bounds()));
    tracing::info!("[main] closed");
    // Not connected: the setting is not known, the window is only gone
    // (and the process ends when idle)
    let Some(to_tray) = app::core(cx).read(cx).snap().map(|s| s.settings.minimize_to_tray) else { return };
    if to_tray {
        app::request::<serde_json::Value>(Method::AppHiddenToTray, cx).detach();
        return;
    }
    let quit = app::request::<serde_json::Value>(Method::AppQuit, cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        // A core that runs as a service stays: app.close ends the user's
        // session of the app instead (UI and tray)
        if let Err(e) = quit.await
            && e.code == ipc::access::NOT_IN_SERVICE
        {
            cx.update(|cx| app::request::<serde_json::Value>(Method::AppClose, cx).detach());
        }
    })
    .detach();
}

/// Hides the main window to the tray ("Minimize to System Tray" on
/// minimizing) and lets the core show its one-time balloon
pub fn hide_to_tray(window: &mut Window, cx: &mut App) {
    let w = windows(cx);
    w.main = None;
    w.main_bounds = Some(w.before_setup.take().unwrap_or_else(|| window.window_bounds()));
    window.remove_window();
    app::request::<serde_json::Value>(Method::AppHiddenToTray, cx).detach();
}

/// Ends the process once no window has been open for HIDDEN_EXIT_AFTER;
/// while it stays resident hidden (idle-exit off, or before the timeout),
/// it trims its working set once it has been hidden a little while
pub fn start_idle_exit(cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut hidden_since: Option<Instant> = None;
        let mut trimmed = false;
        loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let (busy, timeout, (ui_priority, background_eco_qos, battery_eco_mode, hidden)) = cx.update(|cx| {
                let hidden = none_shown(cx);
                // A downloaded update waits in this process for the stream to end
                let busy = !hidden || crate::host::backend(cx).is_some_and(|h| h.update_busy());
                let settings = app::try_core(cx).and_then(|c| {
                    c.read(cx).snap().map(|s| {
                        (
                            s.settings.ui_idle_exit_minutes,
                            s.settings.ui_priority,
                            s.settings.background_eco_qos,
                            s.settings.battery_eco_mode,
                        )
                    })
                });
                let on_battery = win_sys::process::on_battery_power();
                let timeout = settings.map_or(Some(HIDDEN_EXIT_AFTER), |(mins, _, _, bat_eco)| {
                    if mins == 0 {
                        None
                    } else {
                        let effective_mins = if bat_eco && on_battery { mins.min(1) } else { mins };
                        Some(Duration::from_secs(u64::from(effective_mins) * 60))
                    }
                });
                let (ui_priority, background_eco_qos, battery_eco_mode) =
                    settings.map_or((ipc::ProcessPriority::Normal, true, false), |(_, p, bg, bat)| (p, bg, bat));
                (busy, timeout, (ui_priority, background_eco_qos, battery_eco_mode, hidden))
            });
            app::sync_ui_priority(ui_priority, battery_eco_mode);
            app::sync_hidden_qos(background_eco_qos, battery_eco_mode, hidden);
            if busy {
                hidden_since = None;
                trimmed = false;
                continue;
            }
            let since = *hidden_since.get_or_insert_with(Instant::now);
            if !trimmed && since.elapsed() >= HIDDEN_TRIM_AFTER {
                match win_sys::process::trim_working_set() {
                    Ok(()) => tracing::debug!("[ui] hidden: working set released"),
                    Err(e) => tracing::debug!("[ui] hidden trim skipped: {e}"),
                }
                // One attempt per hidden stretch, success or not: retrying
                // every 5 s would only churn pages Windows just took back
                trimmed = true;
            }
            let Some(timeout) = timeout else { continue };
            if since.elapsed() >= timeout {
                tracing::info!("no window for a while; exiting");
                cx.update(|cx| cx.quit());
                return;
            }
        }
    })
    .detach();
}
