//! What a window of another toolkit needs from Windows itself: the title
//! bar's light or dark look, placing a window that has no frame (the tray
//! flyout) in physical pixels, and a minimum size that can change.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR,
    DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRoundRectRgn, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow, SetWindowRgn,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    DefSubclassProc, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, RemoveWindowSubclass,
    SHQueryUserNotificationState, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, MINMAXINFO, SPI_GETWORKAREA, SW_HIDE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, WM_GETMINMAXINFO, WM_NCDESTROY, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, w};

/// A rectangle on the desktop (physical pixels, for a DPI-aware process)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

impl From<RECT> for Area {
    fn from(r: RECT) -> Area {
        Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

fn handle(hwnd: isize) -> HWND {
    HWND(hwnd as *mut _)
}

/// Draws the window's title bar dark or light, whatever Windows' own app
/// theme is. False when Windows refused (before Windows 10 20H1).
pub fn set_dark_title_bar(hwnd: isize, dark: bool) -> bool {
    let value: i32 = dark.into();
    // SAFETY: the attribute takes a BOOL (4 bytes), read from `value` during
    // the call; a handle that is no window makes the call fail
    let result = unsafe {
        DwmSetWindowAttribute(
            handle(hwnd),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    result.is_ok()
}

/// Colours the window's title bar (red, green, blue), so that it is one
/// surface with the window below it, as Windows 11's own apps are. False on
/// Windows 10, which keeps its own title bar colour.
pub fn set_caption_color(hwnd: isize, (r, g, b): (u8, u8, u8)) -> bool {
    // A COLORREF: 0x00BBGGRR
    let value: u32 = u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
    // SAFETY: the attribute takes a COLORREF (4 bytes), read from `value`
    // during the call; a handle that is no window makes the call fail
    let result = unsafe {
        DwmSetWindowAttribute(handle(hwnd), DWMWA_CAPTION_COLOR, (&value as *const u32).cast(), size_of::<u32>() as u32)
    };
    result.is_ok()
}

/// Restores Windows' default caption colour so a DWM backdrop (Mica or
/// Acrylic) shows through the title bar as well.
pub fn reset_caption_color(hwnd: isize) -> bool {
    let value: u32 = DWMWA_COLOR_DEFAULT;
    // SAFETY: same as `set_caption_color`; DWMWA_COLOR_DEFAULT resets the
    // title bar to Windows' backdrop.
    let result = unsafe {
        DwmSetWindowAttribute(handle(hwnd), DWMWA_CAPTION_COLOR, (&value as *const u32).cast(), size_of::<u32>() as u32)
    };
    result.is_ok()
}

/// System-rendered backdrop material on Windows 11 (22H2+, build 22621).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemBackdrop {
    None,
    Mica,
    Acrylic,
}

/// Applies `DWMWA_SYSTEMBACKDROP_TYPE` on Windows 11 (22H2+); returns false on
/// older Windows versions where DWM rejects the attribute.
pub fn set_system_backdrop(hwnd: isize, backdrop: SystemBackdrop) -> bool {
    let kind: DWM_SYSTEMBACKDROP_TYPE = match backdrop {
        SystemBackdrop::None => DWMSBT_NONE,
        SystemBackdrop::Mica => DWMSBT_MAINWINDOW,
        SystemBackdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
    };
    let value: i32 = kind.0;
    // SAFETY: the attribute takes a DWM_SYSTEMBACKDROP_TYPE (i32, 4 bytes) read
    // during the call; an unsupported OS or invalid handle simply fails.
    let result = unsafe {
        DwmSetWindowAttribute(
            handle(hwnd),
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    result.is_ok()
}

/// Whether Windows' "Transparency effects" setting is enabled for the user
/// (defaults to true when absent so a clean profile still uses glass).
pub fn transparency_enabled() -> bool {
    let mut value: u32 = 1;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: reads one DWORD into `value` of size 4 bytes from HKCU.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_err() || value != 0
}

/// Hides the border DWM draws around the window's frame. A frameless overlay
/// window still has an invisible frame (the resize borders GPUI keeps around
/// its page), and on Windows 11 DWM outlines that whole rectangle - visible
/// as a square line floating around a rounded card. `DWMWA_COLOR_NONE` turns
/// the line off. False before Windows 11 22H2 or for a handle that is no
/// window.
pub fn hide_border(hwnd: isize) -> bool {
    // SAFETY: the attribute takes a COLORREF (4 bytes), read from `value`
    // during the call; an invalid handle makes the call fail
    let result = unsafe {
        DwmSetWindowAttribute(
            handle(hwnd),
            DWMWA_BORDER_COLOR,
            (&DWMWA_COLOR_NONE as *const u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    result.is_ok()
}

/// Takes the resize frame off a window that must look like a floating shape.
/// The toolkit keeps a thick frame on its windows (the invisible borders a
/// user grabs to resize it) even when they cannot be resized. On Windows 11
/// that frame is not transparent: DWM paints it in the frame colour, a band
/// along the left, right and bottom edges, which shows as a gray edge around
/// the page. Without the frame the client area covers the whole window, so
/// the page reaches the window's edges. False for a handle that is no window.
pub fn remove_frame(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = handle(hwnd);
    let frame = (WS_THICKFRAME.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0) as isize;
    // SAFETY: reads and writes the window's style, then asks Windows to
    // recompute the frame from it; an invalid handle makes both fail
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        let next = style & !frame;
        if next == style {
            return true;
        }
        SetWindowLongPtrW(h, GWL_STYLE, next);
        SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED)
            .is_ok()
    }
}

/// Clips the window's visible shape to its client area with rounded corners
/// (`radius` in logical pixels). The window rectangle itself stays square
/// (the toolkit sizes it that way), so without this the square corners of
/// the invisible frame stick out past a rounded card drawn inside it -
/// visible as little square brackets at the four corners. With the region
/// set, those corners are not part of the window at all. The system takes
/// ownership of the region. False for a handle that is no window.
pub fn clip_rounded_client(hwnd: isize, radius: f32) -> bool {
    let (Some(outer), Some(client)) = (outer_rect(hwnd), client_rect(hwnd)) else {
        return false;
    };
    let scale = dpi(hwnd).map_or(1., |d| d as f32 / 96.);
    let r = (radius * scale).round().max(0.) as i32;
    let (left, top) = (client.left - outer.left, client.top - outer.top);
    let (right, bottom) = (left + client.width(), top + client.height());
    // SAFETY: the region is built from the window's own rectangles and
    // handed to the window, which owns it from here on
    let region = unsafe { CreateRoundRectRgn(left, top, right + 1, bottom + 1, 2 * r, 2 * r) };
    if region.0.is_null() {
        return false;
    }
    // SAFETY: with the region installed the window redraws (`true`)
    unsafe { SetWindowRgn(handle(hwnd), Some(region), true) != 0 }
}

/// Rounds the corners of a window without a frame, as Windows 11 rounds
/// its own flyouts. False on Windows 10, which has square ones.
pub fn round_corners(hwnd: isize) -> bool {
    let value = DWMWCP_ROUND.0;
    // SAFETY: the attribute takes a DWM_WINDOW_CORNER_PREFERENCE (4 bytes),
    // read from `value` during the call; an invalid handle fails
    let result = unsafe {
        DwmSetWindowAttribute(
            handle(hwnd),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    result.is_ok()
}

/// The window's DPI (96 = 100 %); None for a handle that is no window
pub fn dpi(hwnd: isize) -> Option<u32> {
    // SAFETY: GetDpiForWindow takes any handle (0 for one that is not a window)
    match unsafe { GetDpiForWindow(handle(hwnd)) } {
        0 => None,
        d => Some(d),
    }
}

/// The primary screen without the taskbar
pub fn primary_work_area() -> Option<Area> {
    let mut r = RECT::default();
    // SAFETY: SPI_GETWORKAREA fills in the RECT `r`, which outlives the call
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut r as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    Some(r.into())
}

/// The work area of the screen the point is on (the nearest one otherwise)
pub fn work_area_at(x: i32, y: i32) -> Option<Area> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: MonitorFromPoint takes any point; GetMonitorInfoW fills in
    // `info`, whose size is set
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
    }
    Some(info.rcWork.into())
}

/// One screen of the desktop: its device name (the stable handle settings
/// keep, e.g. `\\.\DISPLAY2`), whether it is the primary screen, and its
/// bounds and work area in physical pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    pub device: String,
    pub primary: bool,
    pub bounds: Area,
    pub work_area: Area,
}

/// Every screen currently attached, primary first then left-to-right,
/// top-to-bottom. Empty when enumeration fails (no display).
pub fn displays() -> Vec<DisplayInfo> {
    /// Collects each monitor `EnumDisplayMonitors` visits into the
    /// `Vec<HMONITOR>` the caller passes as the callback data
    unsafe extern "system" fn collect(monitor: HMONITOR, _dc: HDC, _rect: *mut RECT, data: LPARAM) -> BOOL {
        if data.0 != 0 {
            // SAFETY: the caller owns the Vec for the whole enumeration and
            // passes its address as the callback data
            unsafe { (&mut *(data.0 as *mut Vec<HMONITOR>)).push(monitor) };
        }
        BOOL(1)
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: `collect` only writes through the Vec pointer handed to it
    let found = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&mut monitors as *mut Vec<HMONITOR>).cast::<()>() as isize),
        )
    };
    if !found.as_bool() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(monitors.len());
    for monitor in monitors {
        let mut info = MONITORINFOEXW { monitorInfo: MONITORINFO::default(), szDevice: [0; 32] };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` outlives the call and is sized for MONITORINFOEXW,
        // so Windows also fills in the device name after the MONITORINFO part
        let ok = unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() };
        if !ok {
            continue;
        }
        let end = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
        out.push(DisplayInfo {
            device: String::from_utf16_lossy(&info.szDevice[..end]),
            // MONITORINFOF_PRIMARY
            primary: info.monitorInfo.dwFlags & 1 != 0,
            bounds: info.monitorInfo.rcMonitor.into(),
            work_area: info.monitorInfo.rcWork.into(),
        });
    }
    out.sort_by(|a, b| {
        b.primary.cmp(&a.primary).then(a.bounds.left.cmp(&b.bounds.left)).then(a.bounds.top.cmp(&b.bounds.top))
    });
    out
}

/// The device name of the screen the point is on (its bounds, not its work
/// area: a point over the taskbar still belongs to that screen)
pub fn device_at_point(x: i32, y: i32) -> Option<String> {
    displays()
        .into_iter()
        .find(|d| x >= d.bounds.left && x < d.bounds.right && y >= d.bounds.top && y < d.bounds.bottom)
        .map(|d| d.device)
}

/// The work area of the screen with this device name
pub fn work_area_for_device(device: &str) -> Option<Area> {
    displays().into_iter().find(|d| d.device == device).map(|d| d.work_area)
}

/// Where the window is, frame included
pub fn outer_rect(hwnd: isize) -> Option<Area> {
    let mut r = RECT::default();
    // SAFETY: a RECT to fill in; an invalid handle fails
    unsafe { GetWindowRect(handle(hwnd), &mut r).ok()? };
    Some(r.into())
}

/// The window's page (its client area), in screen coordinates
pub fn client_rect(hwnd: isize) -> Option<Area> {
    let mut r = RECT::default();
    // SAFETY: RECTs and POINTs to fill in; an invalid handle fails
    unsafe {
        GetClientRect(handle(hwnd), &mut r).ok()?;
        let mut origin = POINT::default();
        if !ClientToScreen(handle(hwnd), &mut origin).as_bool() {
            return None;
        }
        Some(Area { left: origin.x, top: origin.y, right: origin.x + r.right, bottom: origin.y + r.bottom })
    }
}

/// Moves and sizes the window without activating it or changing its place
/// among the other windows
pub fn set_bounds(hwnd: isize, x: i32, y: i32, width: i32, height: i32) -> bool {
    // SAFETY: an invalid handle fails
    unsafe { SetWindowPos(handle(hwnd), None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE).is_ok() }
}

/// Moves the window without resizing it or changing its place among the other
/// windows (a resize that is still in flight keeps its size)
pub fn move_to(hwnd: isize, x: i32, y: i32) -> bool {
    // SAFETY: an invalid handle fails
    unsafe { SetWindowPos(handle(hwnd), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE).is_ok() }
}

/// Keeps the window in front of every non-topmost window. GPUI gives a pop-up
/// the topmost bit when it makes it, but Windows can drop it later (right after
/// boot, or when another topmost window takes the band), leaving the island
/// under the next app that gets the focus. Only moves the window when the bit
/// has gone missing, so calling it on a timer is cheap.
pub fn ensure_topmost(hwnd: isize) -> bool {
    let h = handle(hwnd);
    // SAFETY: reads the window's extended style and moves it in the z-order;
    // an invalid handle makes both calls fail
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        if style & (WS_EX_TOPMOST.0 as isize) != 0 {
            return true;
        }
        SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER)
            .is_ok()
    }
}

/// Whether a fullscreen app (a game, a video, a browser in F11, a presentation)
/// is in front on the window's screen.
///
/// Two signals, as a dynamic island needs: Windows' own busy / D3D fullscreen /
/// presentation state, and the foreground window's rect matching its monitor
/// exactly. A maximized window overhangs the screen by its resize borders or
/// stops at the taskbar, so it never matches; a browser in fullscreen keeps its
/// maximized style, which is why `IsZoomed` cannot be used instead.
pub fn fullscreen_app_active(hwnd: isize) -> bool {
    let island = handle(hwnd);
    // SAFETY: plain queries on the foreground window; invalid handles answer
    // false (no foreground window, or a monitor query that finds nothing)
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg.0 == island.0 {
            return false;
        }
        // The desktop and the taskbar span the whole screen too.
        let mut class = [0u16; 64];
        let len = GetClassNameW(fg, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        let fg_monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let island_monitor = MonitorFromWindow(island, MONITOR_DEFAULTTONEAREST);
        if fg_monitor != island_monitor {
            return false;
        }
        if let Ok(state) = SHQueryUserNotificationState()
            && (state == QUNS_BUSY || state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE)
        {
            return true;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(fg_monitor, &mut info).as_bool() {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(fg, &mut rect).is_err() {
            return false;
        }
        let m = info.rcMonitor;
        rect.left == m.left && rect.top == m.top && rect.right == m.right && rect.bottom == m.bottom
    }
}

/// Shows the window without taking the focus (with `set_no_activate` on,
/// a click on it does not either)
pub fn show(hwnd: isize) {
    // SAFETY: only changes whether the window shows; an invalid handle fails
    let _ = unsafe { ShowWindow(handle(hwnd), SW_SHOW) };
}

/// Shows the window and brings it to the front, taking the focus
pub fn show_active(hwnd: isize) {
    // SAFETY: only changes whether the window shows and which one is in
    // front; an invalid handle fails
    unsafe {
        let _ = ShowWindow(handle(hwnd), SW_SHOW);
        let _ = SetForegroundWindow(handle(hwnd));
    }
}

/// Restores the window and brings it to the front while another process
/// holds the foreground -> false when Windows still refused it
///
/// Issue #671: the flyout beside Quick Settings never takes the focus, so
/// after a click there Quick Settings keep the foreground, and Windows turns
/// a plain SetForegroundWindow into a flashing taskbar button. Joining the
/// foreground window's input queue for the call lets it through.
pub fn bring_to_front(hwnd: isize) -> bool {
    let h = handle(hwnd);
    // SAFETY: changes which window shows in front; an invalid handle fails.
    // The input queues are joined only for the calls in between and detached
    // again before returning.
    unsafe {
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h {
            return true;
        }
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let own = GetCurrentThreadId();
        let joined = fg_thread != 0 && fg_thread != own && AttachThreadInput(own, fg_thread, true).as_bool();
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if joined {
            let _ = AttachThreadInput(own, fg_thread, false);
        }
        GetForegroundWindow() == h
    }
}

/// Takes the window off the screen; it stays alive
pub fn hide(hwnd: isize) {
    // SAFETY: only changes whether the window shows; an invalid handle fails
    let _ = unsafe { ShowWindow(handle(hwnd), SW_HIDE) };
}

/// Whether clicks on the window activate it (WS_EX_NOACTIVATE off) or leave
/// the foreground where it is
pub fn set_no_activate(hwnd: isize, on: bool) {
    // SAFETY: reads and writes the window's extended style; an invalid
    // handle makes both calls fail (0 read, nothing written)
    unsafe {
        let style = GetWindowLongPtrW(handle(hwnd), GWL_EXSTYLE);
        let flag = WS_EX_NOACTIVATE.0 as isize;
        let next = if on { style | flag } else { style & !flag };
        if next != style {
            SetWindowLongPtrW(handle(hwnd), GWL_EXSTYLE, next);
        }
    }
}

/// Whether the window is minimized
pub fn is_minimized(hwnd: isize) -> bool {
    // SAFETY: a plain query; an invalid handle answers false
    unsafe { IsIconic(handle(hwnd)).as_bool() }
}

/// The subclass that [`raise_min_size`] installs (one per window)
const MIN_SIZE_SUBCLASS: usize = 0x4243_4d53;

/// Raises the window's minimum size by `width` × `height` logical pixels
/// over the one its toolkit fixed when it made the window (GPUI cannot
/// change it later); 0 × 0 takes the raise away. Call it on the thread that
/// owns the window. False when the window could not be subclassed.
pub fn raise_min_size(hwnd: isize, width: u16, height: u16) -> bool {
    let data = (usize::from(width) << 16) | usize::from(height);
    if data == 0 {
        // SAFETY: removes our own subclass; a window without it (or an
        // invalid handle) only makes the call fail
        let _ = unsafe { RemoveWindowSubclass(handle(hwnd), Some(min_size_proc), MIN_SIZE_SUBCLASS) };
        return true;
    }
    // SAFETY: min_size_proc stays valid for the program's lifetime and takes
    // its data by value; installing it again only replaces the data
    unsafe { SetWindowSubclass(handle(hwnd), Some(min_size_proc), MIN_SIZE_SUBCLASS, data) }.as_bool()
}

const MAX_SIZE_SUBCLASS: usize = 0x4243_4d58;

/// Lets the window be larger than the screen. Windows limits a window to
/// the desktop's size otherwise; a window that is drawn without being shown
/// (the UI's pictures for development) may need more. Call it on the thread
/// that owns the window. False when the window could not be subclassed.
pub fn lift_max_size(hwnd: isize) -> bool {
    // SAFETY: max_size_proc stays valid for the program's lifetime and uses
    // no data
    unsafe { SetWindowSubclass(handle(hwnd), Some(max_size_proc), MAX_SIZE_SUBCLASS, 0) }.as_bool()
}

/// Lets the window answer WM_GETMINMAXINFO first, then lifts the maximum
unsafe extern "system" fn max_size_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: passes the message on unchanged, as a subclass procedure must
    let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    match msg {
        WM_GETMINMAXINFO if lparam.0 != 0 => {
            // SAFETY: WM_GETMINMAXINFO's lparam points to the MINMAXINFO the
            // system reads back after this call
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            // The largest size a window's messages can carry
            info.ptMaxTrackSize.x = i32::from(i16::MAX);
            info.ptMaxTrackSize.y = i32::from(i16::MAX);
        }
        WM_NCDESTROY => {
            // SAFETY: removes this subclass from the window being destroyed
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(max_size_proc), id) };
        }
        _ => {}
    }
    result
}

/// Lets the window answer WM_GETMINMAXINFO first, then adds the raise
unsafe extern "system" fn min_size_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: passes the message on unchanged, as a subclass procedure must
    let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    match msg {
        WM_GETMINMAXINFO if lparam.0 != 0 => {
            // SAFETY: a plain query on the window the message is for
            let dpi = match unsafe { GetDpiForWindow(hwnd) } {
                0 => 96,
                d => d as i32,
            };
            let scale = |v: usize| ((v & 0xFFFF) as i32 * dpi + 48) / 96;
            // SAFETY: WM_GETMINMAXINFO's lparam points to the MINMAXINFO the
            // system reads back after this call
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize.x += scale(data >> 16);
            info.ptMinTrackSize.y += scale(data);
        }
        WM_NCDESTROY => {
            // SAFETY: removes this subclass from the window being destroyed
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(min_size_proc), id) };
        }
        _ => {}
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwm_helpers_reject_null_hwnd_cleanly() {
        assert!(!set_system_backdrop(0, SystemBackdrop::None));
        assert!(!set_system_backdrop(0, SystemBackdrop::Mica));
        assert!(!set_system_backdrop(0, SystemBackdrop::Acrylic));
        assert!(!reset_caption_color(0));
        assert!(!hide_border(0));
        assert!(!remove_frame(0));
        assert!(!clip_rounded_client(0, 8.));
        assert!(!ensure_topmost(0));
        // At most one screen calls itself primary, whatever is attached
        assert!(displays().iter().filter(|d| d.primary).count() <= 1);
        // The answer depends on what is in front of this machine, so only
        // check that a missing window does not panic the queries.
        let _ = fullscreen_app_active(0);
        let _ = transparency_enabled();
    }
}
