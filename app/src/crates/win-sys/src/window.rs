//! What a window of another toolkit needs from Windows itself: the title
//! bar's light or dark look, placing a window that has no frame (the tray
//! flyout) in physical pixels, and a minimum size that can change.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use std::time::Instant;

use tokio::sync::mpsc as async_mpsc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR,
    DWMWA_CAPTION_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRoundRectRgn, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow, SetWindowRgn,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{
    HCF_HIGHCONTRASTON, HIGHCONTRASTW, HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    DefSubclassProc, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_QUIET_TIME, QUNS_RUNNING_D3D_FULL_SCREEN,
    RemoveWindowSubclass, SHQueryUserNotificationState, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EnumWindows, GWL_EXSTYLE, GWL_STYLE,
    GetClassNameW, GetClientRect, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, IsWindowVisible, IsZoomed, MINMAXINFO, MSG, OBJID_WINDOW,
    PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SPI_GETANIMATION, SPI_GETHIGHCONTRAST, SPI_GETWHEELSCROLLLINES, SPI_GETWORKAREA, SW_HIDE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetWindowDisplayAffinity,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SwitchToThisWindow, SystemParametersInfoW, WDA_EXCLUDEFROMCAPTURE,
    WDA_NONE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_GETMINMAXINFO,
    WM_NCCALCSIZE, WM_NCDESTROY, WM_POWERBROADCAST, WM_QUIT, WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE, WS_BORDER,
    WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE,
    WS_EX_STATICEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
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
    let frame = (WS_THICKFRAME.0
        | WS_CAPTION.0
        | WS_BORDER.0
        | WS_DLGFRAME.0
        | WS_SYSMENU.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0) as isize;
    // The extended styles carry edges of their own (a raised or sunken
    // border, a dialog frame) plus WS_EX_APPWINDOW which would force a taskbar
    // button and isolate the window to one virtual desktop.
    let ex_frame =
        (WS_EX_WINDOWEDGE.0 | WS_EX_CLIENTEDGE.0 | WS_EX_DLGMODALFRAME.0 | WS_EX_STATICEDGE.0 | WS_EX_APPWINDOW.0)
            as isize;
    // A tool window stays out of Alt+Tab and the taskbar, as an overlay should
    let ex_add = WS_EX_TOOLWINDOW.0 as isize;
    // SAFETY: reads and writes the window's styles, then asks Windows to
    // recompute the frame from them; an invalid handle makes both fail
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        let next_style = style & !frame;
        let ex_style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let next_ex = (ex_style & !ex_frame) | ex_add;

        if next_style == style && next_ex == ex_style {
            return true;
        }
        if next_style != style {
            SetWindowLongPtrW(h, GWL_STYLE, next_style);
        }
        if next_ex != ex_style {
            SetWindowLongPtrW(h, GWL_EXSTYLE, next_ex);
        }
        SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED)
            .is_ok()
    }
}

/// The subclass [`install_borderless_client`] installs (one per window)
const BORDERLESS_SUBCLASS: usize = 0x4243_424c;

/// Makes the client area the whole window, whatever frame styles Windows or
/// the toolkit think the window has. Without it a window can keep a few
/// pixels of non-client frame on its right and bottom: the page is laid out
/// for the client area, and the missing strip shows as a square cut on one
/// side of an otherwise rounded shape. Call it on the thread that owns the
/// window. False when the window could not be subclassed.
pub fn install_borderless_client(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: borderless_proc stays valid for the program's lifetime and uses
    // no data; installing it again only replaces the entry
    let ok = unsafe { SetWindowSubclass(handle(hwnd), Some(borderless_proc), BORDERLESS_SUBCLASS, 0) }.as_bool();
    if ok {
        // Ask Windows to send WM_NCCALCSIZE again now that the subclass sees it
        // SAFETY: only asks Windows to recompute this window's frame from its
        // styles; an invalid handle makes the call fail
        let _ = unsafe {
            SetWindowPos(
                handle(hwnd),
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            )
        };
    }
    ok
}

/// Answers WM_NCCALCSIZE with "no non-client area at all", then gets out of
/// the way for every other message
unsafe extern "system" fn borderless_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        // wparam != 0: lparam is NCCALCSIZE_PARAMS; 0 means the client area is
        // the proposed window rectangle, unchanged
        WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
        WM_NCDESTROY => {
            // SAFETY: removes this subclass from the window being destroyed
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(borderless_proc), id) };
        }
        _ => {}
    }
    // SAFETY: passes the message on unchanged, as a subclass procedure must
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Lets DWM composite the window with per-pixel alpha, so what the page leaves
/// unpainted is the desktop instead of a frame colour. Call it after the frame
/// styles are gone. False for a handle that is no window.
pub fn enable_transparent_frame(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let _ = set_system_backdrop(hwnd, SystemBackdrop::None);
    // -1 on every side: extend the frame over the whole window
    let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
    // SAFETY: reads `margins` during the call; an invalid handle fails
    unsafe { DwmExtendFrameIntoClientArea(handle(hwnd), &margins).is_ok() }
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

/// Turns DWM's own corner rounding (and the shadow and outline that come with
/// it) off, so a transparent window keeps the shape its page draws itself
/// instead of a system-rounded rectangle on top of it. False before Windows 11
/// 22H2 or for a handle that is no window.
pub fn disable_round_corners(hwnd: isize) -> bool {
    let value = DWMWCP_DONOTROUND.0;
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

/// Excludes (or restores) this window from OS screen capture, OBS, Teams/Zoom
/// screen sharing, and screenshots using Windows' `WDA_EXCLUDEFROMCAPTURE`.
pub fn set_exclude_from_capture(hwnd: isize, exclude: bool) -> bool {
    if hwnd == 0 {
        return false;
    }
    let affinity = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: plain SetWindowDisplayAffinity call on `hwnd` with a valid WDA_* constant.
    unsafe { SetWindowDisplayAffinity(handle(hwnd), affinity) }.is_ok()
}

/// Toggles `WS_EX_TRANSPARENT` on `hwnd` so mouse events pass straight through
/// the overlay window to whatever sits underneath it.
pub fn set_click_through(hwnd: isize, on: bool) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = handle(hwnd);
    let flag = WS_EX_TRANSPARENT.0 as isize;
    // SAFETY: reads and updates extended window styles on `h`; SetWindowPos
    // flushes the style change cleanly without activating or moving the window.
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let next = if on { style | flag } else { style & !flag };
        if next != style {
            SetWindowLongPtrW(h, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                h,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        true
    }
}

/// Clips the window's clickable/visible region to a rounded rectangle at an
/// arbitrary rectangle `(left, top)..(right, bottom)` in client/window coordinates.
pub fn set_round_region_rect(hwnd: isize, left: i32, top: i32, right: i32, bottom: i32, radius: i32) -> bool {
    let width = right - left;
    let height = bottom - top;
    if hwnd == 0 || width <= 0 || height <= 0 {
        return false;
    }
    let diameter = (radius * 2).min(width).min(height).max(0);
    // SAFETY: the region is built from the given rect and handed to the window,
    // which owns it on success; on failure it is deleted here.
    unsafe {
        let rgn = CreateRoundRectRgn(left, top, right + 1, bottom + 1, diameter, diameter);
        if rgn.is_invalid() {
            return false;
        }
        if SetWindowRgn(handle(hwnd), Some(rgn), true) == 0 {
            let _ = DeleteObject(rgn.into());
            return false;
        }
        true
    }
}

/// Clips the window's visible shape to a rounded rectangle `width` × `height`
/// with `radius` corners (physical pixels), for when the swap chain cannot be
/// trusted to carry per-pixel alpha: the corners outside the shape are not
/// part of the window at all, so no frame colour can show there. The system
/// takes ownership of the region. False for a handle that is no window or an
/// empty size.
pub fn set_round_region(hwnd: isize, width: i32, height: i32, radius: i32) -> bool {
    set_round_region_rect(hwnd, 0, 0, width, height, radius)
}

/// Removes any window region, restoring the full rectangular shape; Windows'
/// own frame/corner attributes then decide which corners are rounded.
pub fn clear_round_region(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: a null region asks Windows to remove the region; an invalid
    // handle makes the call fail.
    unsafe { SetWindowRgn(handle(hwnd), None, true) != 0 }
}

/// The window's DPI (96 = 100 %); None for a handle that is no window
pub fn dpi(hwnd: isize) -> Option<u32> {
    // SAFETY: GetDpiForWindow takes any handle (0 for one that is not a window)
    match unsafe { GetDpiForWindow(handle(hwnd)) } {
        0 => None,
        d => Some(d),
    }
}

/// Whether the user allows animation effects (Settings > Accessibility >
/// Visual effects): a reduced-motion setup gets instant changes instead of
/// springs and fades. True when the setting cannot be read (animations
/// stay on, as elsewhere in the app)
pub fn animations_enabled() -> bool {
    let mut info = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: 1 };
    // SAFETY: ANIMATIONINFO tells SystemParametersInfoW its own size in
    // cbSize; the call fills iMinAnimate (animations allowed) during it.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            size_of::<ANIMATIONINFO>() as u32,
            Some((&mut info as *mut ANIMATIONINFO).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && info.iMinAnimate != 0
}

/// Whether Windows High Contrast mode is currently enabled.
pub fn high_contrast_enabled() -> bool {
    let mut hc = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: HIGHCONTRASTW has `cbSize` set to its struct size and outlives the call.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size_of::<HIGHCONTRASTW>() as u32,
            Some((&mut hc as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && (hc.dwFlags & HCF_HIGHCONTRASTON).0 != 0
}

/// Whether Windows reports Quiet Hours / Focus Assist / presentation / fullscreen
/// busy state via `SHQueryUserNotificationState`.
pub fn quiet_hours_active() -> bool {
    // SAFETY: plain Win32 Shell query with no pointers or state mutation.
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => {
            state == QUNS_BUSY
                || state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_PRESENTATION_MODE
                || state == QUNS_QUIET_TIME
        }
        Err(_) => false,
    }
}

/// Lines a wheel notch scrolls (Mouse settings), 3 if Windows does not say;
/// `u32::MAX` stands for "one screen at a time"
pub fn wheel_scroll_lines() -> u32 {
    let mut lines = 3u32;
    // SAFETY: SPI_GETWHEELSCROLLLINES fills in the u32 `lines`, which
    // outlives the call
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&mut lines as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() { lines } else { 3 }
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
        let got_bounds = DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            std::ptr::from_mut(&mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok();
        if !got_bounds && GetWindowRect(fg, &mut rect).is_err() {
            return false;
        }
        // When the taskbar is auto-hidden (`rcMonitor == rcWork`), a normal
        // maximized desktop app with a caption should not be treated as fullscreen.
        if info.rcMonitor == info.rcWork && IsZoomed(fg).as_bool() {
            let fg_style = GetWindowLongPtrW(fg, GWL_STYLE);
            if fg_style & (WS_CAPTION.0 as isize) != 0 {
                return false;
            }
        }
        let m = info.rcMonitor;
        rect.left <= m.left + 2 && rect.top <= m.top + 2 && rect.right >= m.right - 2 && rect.bottom >= m.bottom - 2
    }
}

/// Cached foreground executable name (`(hwnd, pid, exe)`): avoids re-opening the
/// foreground process on every poll or repeated WinEvent for the same window.
pub fn foreground_exe_cached() -> Option<String> {
    static CACHE: Mutex<Option<(isize, u32, Option<String>)>> = Mutex::new(None);
    // SAFETY: plain queries on the current foreground window handle.
    let (hwnd_raw, pid) = unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        (fg.0 as isize, pid)
    };
    {
        let guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((h, p, exe)) = guard.as_ref()
            && *h == hwnd_raw
            && *p == pid
        {
            return exe.clone();
        }
    }
    let exe = crate::process::image_path(pid).and_then(|p| p.rsplit('\\').next().map(|s| s.to_owned()));
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((hwnd_raw, pid, exe.clone()));
    exe
}

/// Native Windows desktop / power / display events pushed to overlays without polling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayEvent {
    ForegroundChanged,
    DisplayChanged,
    DpiChanged(u32),
    SettingChanged,
    SessionLocked(bool),
    PowerSuspended(bool),
    PowerStatusChanged,
}

/// Async stream of native Windows [`OverlayEvent`]s.
pub struct OverlayEventReceiver(async_mpsc::UnboundedReceiver<OverlayEvent>);

impl OverlayEventReceiver {
    pub async fn recv(&mut self) -> Option<OverlayEvent> {
        self.0.recv().await
    }
}

const OVERLAY_SUBCLASS: usize = 0x4B4C_4F56;

/// Installs a subclass on `hwnd` that forwards display, DPI, setting, session-lock,
/// and power broadcast messages asynchronously to the returned receiver.
pub fn install_overlay_subclass(hwnd: isize) -> Option<OverlayEventReceiver> {
    if hwnd == 0 {
        return None;
    }
    let (tx, rx) = async_mpsc::unbounded_channel();
    let ptr = Box::into_raw(Box::new(tx)) as usize;
    // SAFETY: `overlay_subclass_proc` lives for the program's lifetime and owns
    // the boxed sender via `dwRefData` until `WM_NCDESTROY` frees it.
    let ok = unsafe { SetWindowSubclass(handle(hwnd), Some(overlay_subclass_proc), OVERLAY_SUBCLASS, ptr) }.as_bool();
    if !ok {
        // SAFETY: subclass installation failed, so `ptr` is not referenced by Windows.
        drop(unsafe { Box::from_raw(ptr as *mut async_mpsc::UnboundedSender<OverlayEvent>) });
        return None;
    }
    // SAFETY: registers `hwnd` for session lock/unlock notifications; failure is benign.
    let _ = unsafe { WTSRegisterSessionNotification(handle(hwnd), NOTIFY_FOR_THIS_SESSION) };
    Some(OverlayEventReceiver(rx))
}

unsafe extern "system" fn overlay_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if data != 0 {
        // SAFETY: `data` points to the heap-allocated sender installed in `install_overlay_subclass`,
        // valid on this window thread until `WM_NCDESTROY` drops it below.
        let tx = unsafe { &*(data as *const async_mpsc::UnboundedSender<OverlayEvent>) };
        match msg {
            WM_DISPLAYCHANGE => {
                let _ = tx.send(OverlayEvent::DisplayChanged);
            }
            WM_DPICHANGED => {
                let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                let _ = tx.send(OverlayEvent::DpiChanged(dpi));
            }
            WM_SETTINGCHANGE => {
                let _ = tx.send(OverlayEvent::SettingChanged);
            }
            WM_WTSSESSION_CHANGE => {
                let code = wparam.0 as u32;
                if code == WTS_SESSION_LOCK {
                    let _ = tx.send(OverlayEvent::SessionLocked(true));
                } else if code == WTS_SESSION_UNLOCK {
                    let _ = tx.send(OverlayEvent::SessionLocked(false));
                }
            }
            WM_POWERBROADCAST => {
                let code = wparam.0 as u32;
                if code == PBT_APMSUSPEND {
                    let _ = tx.send(OverlayEvent::PowerSuspended(true));
                } else if code == PBT_APMRESUMEAUTOMATIC || code == PBT_APMRESUMESUSPEND {
                    let _ = tx.send(OverlayEvent::PowerSuspended(false));
                } else if code == PBT_APMPOWERSTATUSCHANGE {
                    let _ = tx.send(OverlayEvent::PowerStatusChanged);
                }
            }
            WM_NCDESTROY => {
                // SAFETY: unregisters session notices and this subclass, then frees the boxed sender once.
                unsafe {
                    let _ = WTSUnRegisterSessionNotification(hwnd);
                    let _ = RemoveWindowSubclass(hwnd, Some(overlay_subclass_proc), id);
                    drop(Box::from_raw(data as *mut async_mpsc::UnboundedSender<OverlayEvent>));
                }
            }
            _ => {}
        }
    }
    // SAFETY: forwards message to the previous window/subclass procedure.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

thread_local! {
    static WIN_EVENT_TX: RefCell<Option<async_mpsc::UnboundedSender<OverlayEvent>>> = const { RefCell::new(None) };
    static LAST_LOC_NOTIFY: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        // SAFETY: GetForegroundWindow takes no pointers.
        let is_fg_window = id_object == OBJID_WINDOW.0
            && id_child == CHILDID_SELF as i32
            && !hwnd.0.is_null()
            && hwnd == unsafe { GetForegroundWindow() };
        if !is_fg_window {
            return;
        }
        let throttled = LAST_LOC_NOTIFY.with(|slot| {
            let mut slot = slot.borrow_mut();
            let now = Instant::now();
            if slot.is_some_and(|at| now.duration_since(at).as_millis() < 120) {
                true
            } else {
                *slot = Some(now);
                false
            }
        });
        if throttled {
            return;
        }
    }
    WIN_EVENT_TX.with(|slot| {
        if let Some(tx) = slot.borrow().as_ref() {
            let _ = tx.send(OverlayEvent::ForegroundChanged);
        }
    });
}

/// Owns the Windows `SetWinEventHook` background thread; unhooks cleanly on drop.
pub struct WinEventMonitor {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl Drop for WinEventMonitor {
    fn drop(&mut self) {
        // SAFETY: `thread_id` created a message queue before returning from startup.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Starts an out-of-context Windows event hook watching foreground changes,
/// minimize transitions, and foreground window location changes.
pub fn watch_foreground_events() -> Option<(WinEventMonitor, OverlayEventReceiver)> {
    let (ready_tx, ready_rx) = std_mpsc::channel::<Option<u32>>();
    let (ev_tx, ev_rx) = async_mpsc::unbounded_channel();
    let join = std::thread::Builder::new()
        .name("island-win-events".into())
        .spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: PeekMessageW initializes this thread's message queue before
            // returning `GetCurrentThreadId()` so `Drop` can safely post `WM_QUIT`.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            }
            WIN_EVENT_TX.with(|slot| *slot.borrow_mut() = Some(ev_tx));
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            // SAFETY: `win_event_proc` is a static extern "system" function valid for
            // process lifetime; hooks are explicitly unhooked before thread exit.
            let h1 = unsafe {
                SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                )
            };
            // SAFETY: same as `h1`.
            let h2 = unsafe {
                SetWinEventHook(
                    EVENT_SYSTEM_MINIMIZESTART,
                    EVENT_SYSTEM_MINIMIZEEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                )
            };
            // SAFETY: same as `h1`.
            let h3 = unsafe {
                SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                )
            };
            if h1.is_invalid() && h2.is_invalid() && h3.is_invalid() {
                WIN_EVENT_TX.with(|slot| *slot.borrow_mut() = None);
                let _ = ready_tx.send(None);
                return;
            }
            // SAFETY: GetCurrentThreadId takes no pointers.
            let _ = ready_tx.send(Some(unsafe { GetCurrentThreadId() }));
            // SAFETY: standard GetMessageW loop until WM_QUIT on this hook thread.
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {}
            // SAFETY: unhooks all valid event hooks installed on this thread.
            unsafe {
                for h in [h1, h2, h3] {
                    if !h.is_invalid() {
                        let _ = UnhookWinEvent(h);
                    }
                }
            }
            WIN_EVENT_TX.with(|slot| *slot.borrow_mut() = None);
            LAST_LOC_NOTIFY.with(|slot| *slot.borrow_mut() = None);
        })
        .ok()?;
    match ready_rx.recv() {
        Ok(Some(thread_id)) => Some((WinEventMonitor { thread_id, join: Some(join) }, OverlayEventReceiver(ev_rx))),
        _ => {
            let _ = join.join();
            None
        }
    }
}

/// Whether the foreground window belongs to process `pid` (the window
/// process that owns an overlay): while the app's own window is in front,
/// the overlay would only cover its controls, so it steps aside until
/// the user switches to another app. False for pid 0 / no foreground window.
pub fn foreground_belongs_to(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: plain queries on the foreground window; a null handle (no
    // foreground window) makes the process-id call fail and leave 0.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut fg_pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        fg_pid == pid
    }
}

/// Shows the window without taking the focus (with `set_no_activate` on,
/// a click on it does not either)
pub fn show(hwnd: isize) {
    // SAFETY: only changes whether the window shows; an invalid handle fails
    let _ = unsafe { ShowWindow(handle(hwnd), SW_SHOWNOACTIVATE) };
}

/// Whether the window is currently visible on screen (not hidden with
/// [`hide`]; a minimized window still counts as visible, so check
/// [`is_minimized`] too when asking whether anything shows)
pub fn is_visible(hwnd: isize) -> bool {
    // SAFETY: a plain query; an invalid handle answers false
    unsafe { IsWindowVisible(handle(hwnd)).as_bool() }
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
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h {
            return true;
        }
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let target_thread = GetWindowThreadProcessId(h, None);
        let own = GetCurrentThreadId();
        let joined_fg = fg_thread != 0 && fg_thread != own && AttachThreadInput(own, fg_thread, true).as_bool();
        let joined_target = target_thread != 0
            && target_thread != own
            && target_thread != fg_thread
            && AttachThreadInput(own, target_thread, true).as_bool();
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if joined_target {
            let _ = AttachThreadInput(own, target_thread, false);
        }
        if joined_fg {
            let _ = AttachThreadInput(own, fg_thread, false);
        }
        if GetForegroundWindow() == h {
            return true;
        }
        // Fallback when the caller stays non-activating (e.g. KikuLink Island):
        // SwitchToThisWindow restores minimized windows and raises covered targets.
        SwitchToThisWindow(h, true);
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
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

fn exe_stem(value: &str) -> String {
    let mut s = value.trim();
    if let Some((pkg, _)) = s.split_once('!') {
        s = pkg.split('_').next().unwrap_or(pkg);
        if let Some((_, last)) = s.rsplit_once('.')
            && !last.is_empty()
        {
            s = last;
        }
    } else {
        let lower_raw = s.to_ascii_lowercase();
        if lower_raw.starts_with("chrome._") {
            return "chrome".to_owned();
        }
        if lower_raw.starts_with("msedge._") {
            return "msedge".to_owned();
        }
    }
    if let Some((_, tail)) = s.rsplit_once(['\\', '/']) {
        s = tail;
    }
    let lower = s.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

struct MediaWinCandidate<'a> {
    title: &'a str,
    exe: &'a str,
    is_topmost: bool,
    is_iconic: bool,
    size_px: (i32, i32),
}

struct MediaWinSearch {
    source_app: String,
    player_name: String,
    media_title: String,
    own_pid: u32,
    best: Option<(i32, isize)>,
}

fn score_media_window_candidate(cand: &MediaWinCandidate<'_>, search: &MediaWinSearch) -> i32 {
    let wt_lower = cand.title.to_lowercase();
    let we_stem = exe_stem(cand.exe);
    let src_stem = exe_stem(&search.source_app);
    let player_lower = search.player_name.trim().to_lowercase();
    let is_uwp_host = we_stem == "applicationframehost";

    let pip_phrase = wt_lower.contains("picture in picture")
        || wt_lower.contains("picture-in-picture")
        || wt_lower.contains("picture to picture")
        || wt_lower.contains("mini player")
        || wt_lower.contains("miniplayer")
        || cand.title.contains("ภาพซ้อนภาพ");

    let exe_match = (!is_uwp_host && !src_stem.is_empty() && !we_stem.is_empty() && we_stem == src_stem)
        || (!is_uwp_host
            && !player_lower.is_empty()
            && !we_stem.is_empty()
            && (player_lower.contains(&we_stem) || we_stem.contains(&player_lower)))
        || (is_uwp_host && !player_lower.is_empty() && wt_lower.contains(&player_lower));

    let clean_media = search.media_title.trim();
    let mut title_match = false;
    if clean_media.chars().count() >= 4 {
        let m_lower = clean_media.to_lowercase();
        let needle: String = m_lower.chars().take(18).collect();
        let short_needle: String = m_lower.chars().take(12).collect();
        if wt_lower.contains(&needle) || wt_lower.contains(&short_needle) || cand.title.contains(clean_media) {
            title_match = true;
        }
    }

    // Document PiP windows in Chrome/Edge carry the video title inside a compact topmost popup.
    let compact_topmost_pip = cand.is_topmost
        && !cand.is_iconic
        && (exe_match || title_match)
        && (160..=960).contains(&cand.size_px.0)
        && (100..=680).contains(&cand.size_px.1);
    let is_pip = pip_phrase || compact_topmost_pip;

    if !is_pip && !exe_match && !title_match {
        return 0;
    }

    let mut score = 0;
    if exe_match {
        score += 100;
    }
    if title_match {
        score += 140;
    }
    if !cand.is_iconic {
        score += 20;
    }
    if is_pip {
        score += if exe_match { 260 } else { 200 };
        if cand.is_topmost {
            score += 40;
        }
    }
    score
}

/// Restores and brings the playing media player or Picture-in-Picture window to front.
pub fn focus_media_window(source_app: &str, player_name: &str, title: &str) -> bool {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the stack-pinned `MediaWinSearch` inside `focus_media_window`.
        let search = unsafe { &mut *(lparam.0 as *mut MediaWinSearch) };
        // SAFETY: read-only window visibility, cloaked, bounds, and title queries on a valid `EnumWindows` handle.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let iconic = IsIconic(hwnd).as_bool();
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            );
            // Allow iconic UWP windows (cloaked + iconic) so minimized Store players still restore.
            if cloaked != 0 && !iconic {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == search.own_pid {
                return BOOL(1);
            }
            let mut r = RECT::default();
            let size_px =
                if GetWindowRect(hwnd, &mut r).is_ok() { (r.right - r.left, r.bottom - r.top) } else { (0, 0) };
            // Minimized windows report ~160x28 at (-32000,-32000), so never filter them out by height.
            if !iconic && (size_px.0 < 100 || size_px.1 < 80) {
                return BOOL(1);
            }
            let mut buf = [0u16; 256];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len <= 0 {
                return BOOL(1);
            }
            let win_title = String::from_utf16_lossy(&buf[..len as usize]);
            let win_exe = crate::process::image_path(pid).unwrap_or_default();
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as usize;
            let is_topmost = (ex & WS_EX_TOPMOST.0 as usize) != 0;
            let cand = MediaWinCandidate { title: &win_title, exe: &win_exe, is_topmost, is_iconic: iconic, size_px };
            let score = score_media_window_candidate(&cand, search);
            if score > 0 && search.best.is_none_or(|(b, _)| score > b) {
                search.best = Some((score, hwnd.0 as isize));
            }
        }
        BOOL(1)
    }

    let mut state = MediaWinSearch {
        source_app: source_app.to_owned(),
        player_name: player_name.to_owned(),
        media_title: title.to_owned(),
        own_pid: std::process::id(),
        best: None,
    };
    // SAFETY: `EnumWindows` runs synchronously with `state` alive on this stack frame.
    let _ = unsafe { EnumWindows(Some(enum_cb), LPARAM(&mut state as *mut MediaWinSearch as isize)) };
    match state.best {
        Some((_, hwnd)) => bring_to_front(hwnd),
        None => false,
    }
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
        assert!(!install_borderless_client(0));
        assert!(!enable_transparent_frame(0));
        assert!(!set_round_region(0, 10, 10, 5));
        assert!(!set_round_region(1, 0, 0, 0));
        assert!(!set_round_region_rect(0, 2, 2, 12, 12, 5));
        assert!(!set_round_region_rect(1, 10, 10, 10, 20, 5));
        assert!(!clear_round_region(0));
        assert!(!set_exclude_from_capture(0, true));
        assert!(!set_click_through(0, true));
        assert!(!disable_round_corners(0));
        assert!(!ensure_topmost(0));
        assert!(!is_visible(0));
        assert!(install_overlay_subclass(0).is_none());
        // At most one screen calls itself primary, whatever is attached
        assert!(displays().iter().filter(|d| d.primary).count() <= 1);
        // The answer depends on what is in front of this machine, so only
        // check that a missing window does not panic the queries.
        let _ = fullscreen_app_active(0);
        let _ = transparency_enabled();
        let _ = animations_enabled();
        let _ = high_contrast_enabled();
        let _ = quiet_hours_active();
        let _ = foreground_exe_cached();
        assert!(!foreground_belongs_to(0));
        let _ = foreground_belongs_to(std::process::id());
    }

    #[test]
    fn media_window_scoring_prefers_pip_and_title_matches() {
        let search = MediaWinSearch {
            source_app: "Chrome".into(),
            player_name: "Google Chrome".into(),
            media_title: "Lofi Beats".into(),
            own_pid: 0,
            best: None,
        };
        let pwa_search = MediaWinSearch {
            source_app: "Chrome._crx_agimnkijcaahngcdmfeangaknmldooml".into(),
            player_name: "Google Chrome".into(),
            media_title: "Lofi Beats".into(),
            own_pid: 0,
            best: None,
        };
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        let pip = score_media_window_candidate(
            &MediaWinCandidate {
                title: "Picture in picture",
                exe: chrome,
                is_topmost: true,
                is_iconic: false,
                size_px: (420, 240),
            },
            &search,
        );
        let doc_pip = score_media_window_candidate(
            &MediaWinCandidate {
                title: "Lofi Beats - YouTube",
                exe: chrome,
                is_topmost: true,
                is_iconic: false,
                size_px: (480, 270),
            },
            &pwa_search,
        );
        let tab = score_media_window_candidate(
            &MediaWinCandidate {
                title: "Lofi Beats - YouTube - Google Chrome",
                exe: chrome,
                is_topmost: false,
                is_iconic: false,
                size_px: (1440, 900),
            },
            &search,
        );
        let minimized_tab = score_media_window_candidate(
            &MediaWinCandidate {
                title: "Lofi Beats - YouTube - Google Chrome",
                exe: chrome,
                is_topmost: false,
                is_iconic: true,
                size_px: (160, 28),
            },
            &search,
        );
        let wrong_tab = score_media_window_candidate(
            &MediaWinCandidate {
                title: "Inbox - Google Chrome",
                exe: chrome,
                is_topmost: false,
                is_iconic: false,
                size_px: (1440, 900),
            },
            &search,
        );
        let unrelated = score_media_window_candidate(
            &MediaWinCandidate {
                title: "Inbox",
                exe: r"C:\Windows\notepad.exe",
                is_topmost: false,
                is_iconic: false,
                size_px: (800, 600),
            },
            &search,
        );
        assert!(pip > tab);
        assert!(doc_pip > tab);
        assert!(tab > minimized_tab);
        assert!(minimized_tab > wrong_tab);
        assert!(wrong_tab > 0);
        assert_eq!(unrelated, 0);
        assert_eq!(exe_stem("Chrome._crx_agimnkijcaahngcdmfeangaknmldooml"), "chrome");
    }
}
