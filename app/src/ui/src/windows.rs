//! The main window (960×640, 760×640 for the setup), and the rule that ends
//! the UI process: a closed window is gone but the process stays, so that
//! opening it again from the tray is instant, and the process exits after
//! no window was open for a few minutes (the core keeps streaming without
//! it). With "Minimize to System Tray" off, closing the main window exits
//! KikuLink, core included, as the tray's Exit does (v1).
//!
//! A Linux desktop may have a tray or not, and that can change while the
//! window is open: what counts is whether there is one when it closes.
//!
//! Without a tray that setting means nothing: closing the main window only
//! takes it away, and the core keeps streaming. On macOS the process then
//! stays in the Dock until the user quits it (app_menu.rs).
//!
//! GPUI fixes a window's minimum size when it makes the window, so the main
//! window gets the setup's (the smaller one), and on Windows win-sys raises
//! it to the normal minimum outside the setup.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::component::window_paddings;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Decorations, Global, Pixels, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, px, size,
};
use ipc::Method;

use crate::app::{self, Route};
use crate::shell::MainWindow;
use crate::system::{self, hwnd, to_front};
use crate::theme::{ActivePalette as _, GlassBackdrop};

/// Exit after no window has been open this long
const HIDDEN_EXIT_AFTER: Duration = Duration::from_secs(180);
/// Hidden this long, the resident UI process hands its idle pages back to
/// Windows (they fault back when a window opens again): with "stay in tray"
/// (idle-exit off) the process would otherwise hold its full set for days
const HIDDEN_TRIM_AFTER: Duration = Duration::from_secs(10);
/// The main window's size during the first-run setup (logical pixels)
pub const SETUP_WIDTH: f32 = 760.;
const SETUP_HEIGHT: f32 = 640.;
const MAIN_WIDTH: f32 = 960.;
const MAIN_HEIGHT: f32 = 640.;
/// The main window's minimum: Home keeps two columns of devices (issue #86)
const MAIN_MIN_WIDTH: f32 = 780.;
const MAIN_MIN_HEIGHT: f32 = 520.;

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

/// The main window's Win32 handle, for a system dialog to stand over (0
/// when it is not open)
#[cfg_attr(not(windows), allow(dead_code))]
pub fn main_hwnd(cx: &App) -> isize {
    cx.try_global::<Windows>().map_or(0, |w| if w.main.is_some() { w.main_hwnd } else { 0 })
}

/// `window` is the main window
pub fn is_main(window: &Window, cx: &App) -> bool {
    cx.try_global::<Windows>().and_then(|w| w.main) == Some(window.window_handle())
}

/// No window of ours shows: none is open, or every one is minimized or hidden
/// (the flyout is removed when it hides). A window that cannot be asked (it
/// is being updated right now) counts as shown.
pub fn none_shown(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        .all(|handle| handle.update(cx, |_, window, _| system::is_minimized(hwnd(window))).unwrap_or(false))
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
        // The name of the .desktop file, which has the window's icon
        app_id: cfg!(target_os = "linux").then(|| ui_host::single_instance::IDENTIFIER.to_owned()),
        ..Default::default()
    };
    let mut main_hwnd = 0;
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        main_hwnd = hwnd(window);
        configure_window(window, main_hwnd, cx);
        // The title bar and taskbar icons at their own sizes from the .ico
        // (issue #86: one image shrunk is a blue square at 100 % scaling)
        if !system::set_window_icons(main_hwnd) {
            tracing::warn!("[main] window icons not set");
        }
        set_min_size(main_hwnd, setup);
        // A window that is never shown gets its size only when told
        if crate::demo::hidden() {
            // Any size asked for, also one larger than the screen
            system::lift_max_size(main_hwnd);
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

/// Brings the main window to the front with the desktop's token for the click
/// that asked for it. On Wayland the window's own request (`activate_window`)
/// counts only after a click inside KikuLink.
pub fn activate_main(token: &str, cx: &mut App) {
    let Some(main) = windows(cx).main else { return };
    let _ = main.update(cx, |_, window, _| system::activate_with(window, token));
}

/// The main window's minimum: the setup's, or the normal one above it
fn set_min_size(hwnd: isize, setup: bool) {
    let raise = if setup { 0 } else { (MAIN_MIN_WIDTH - SETUP_WIDTH) as u16 };
    if !system::raise_min_width(hwnd, raise) {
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
    if !crate::host::offers(cx).tray {
        return;
    }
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

/// Closes the main window as its close button does
pub fn close_main(cx: &mut App) {
    let Some(main) = windows(cx).main else { return };
    let _ = main.update(cx, |_, window, cx| {
        main_closing(window, cx);
        window.remove_window();
    });
}

/// The desktop leaves the title bar and the frame to the window, as GNOME does
/// on Wayland. The frame is the toolkit's own.
pub fn draws_title_bar(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// The width inside the window's frame
pub fn inner_width(window: &Window) -> Pixels {
    let frame = window_paddings(window);
    window.viewport_size().width - frame.left - frame.right
}

/// Minimizes the main window
pub fn minimize_main(cx: &mut App) {
    let Some(main) = windows(cx).main else { return };
    let _ = main.update(cx, |_, window, _| window.minimize_window());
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

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use serde_json::Value;

    use super::*;
    use crate::offers::Offers;
    use crate::testing::{Answer, Harness, snapshot};

    /// Linux: closing the window with the core's tray icon there or not, and
    /// "Close to System Tray" on or off -> how often the core was asked to end,
    /// and told that the window went to the tray
    fn close(cx: &mut TestAppContext, tray: bool, to_tray: bool) -> (usize, usize) {
        let mut state = snapshot();
        state["tray"] = tray.into();
        state["settings"]["minimize_to_tray"] = to_tray.into();
        let mut h = Harness::start(cx, state);
        for method in ["app.quit", "app.hidden_to_tray"] {
            h.answer(method, Answer::Ok(Value::Null));
        }
        cx.update(|cx| {
            crate::host::set_offers(Offers { desktop_tray: true, ..Offers::PORTABLE }, cx);
            show_main(None, true, cx);
        });
        h.settle(cx);
        cx.update(close_main);
        h.settle(cx);
        assert!(cx.windows().is_empty());
        (h.calls("app.quit").len(), h.calls("app.hidden_to_tray").len())
    }

    #[gpui_kit::test]
    fn closing_the_window_depends_on_the_desktops_tray(cx: &mut TestAppContext) {
        assert_eq!(close(cx, true, true), (0, 1));
        assert_eq!(close(cx, true, false), (1, 0));
        // Without a tray the core is left alone, whatever the setting says
        assert_eq!(close(cx, false, true), (0, 0));
        assert_eq!(close(cx, false, false), (0, 0));
    }
}
