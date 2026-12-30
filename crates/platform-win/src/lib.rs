//! Windows 11 OS integration layer (`windows-rs`).
//!
//! Handles DWM materials (Mica Alt, Acrylic), Snap Layouts, `PerMonitorV2` DPI,
//! Dark/Light theme detection, and anti-panic FFI guards.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_TABBEDWINDOW, DWMWA_CLOAK,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetClientRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
    HTLEFT, HTMAXBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS,
    SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME, WM_NCHITTEST,
};
use windows_core::BOOL;
use windows_core::w;

/// Guards Win32 window procedures and COM callbacks against panics crossing FFI boundaries.
pub fn catch_ffi_panic<T, F>(default: T, f: F) -> T
where
    F: FnOnce() -> T,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            tracing::error!("panic intercepted at Win32/COM FFI boundary");
            default
        }
    }
}

/// Requests `PerMonitorV2` DPI awareness programmatically before creating any window.
pub fn init_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Returns `true` when Windows 11 app theme is set to Dark mode.
pub fn is_system_dark_mode() -> bool {
    let mut value: u32 = 1;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast::<c_void>()),
            Some(&mut size),
        )
    };
    if status.is_ok() { value == 0 } else { true }
}

/// Returns available virtual commit space (`ullAvailPageFile`) in MiB.
pub fn available_commit_mb() -> Option<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullAvailPageFile / (1024 * 1024))
}

/// Applies `DWMWA_USE_IMMERSIVE_DARK_MODE` to the top-level window frame.
pub fn apply_dark_mode(hwnd: HWND, dark: bool) {
    let flag = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&flag as *const BOOL).cast::<c_void>(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

/// Applies Windows 11 Mica Alt (`DWMSBT_TABBEDWINDOW`) backdrop material.
pub fn apply_mica_alt(hwnd: HWND) {
    let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TABBEDWINDOW;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast::<c_void>(),
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        );
    }
}

/// Extends the DWM frame 1 px into the client area so frameless custom titlebars
/// keep native shadows/borders without painting a white outer strip.
pub fn extend_frame_for_custom_titlebar(hwnd: HWND) {
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: 1,
        cyBottomHeight: 0,
    };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

/// Applies native Windows 11 rounded window corners (`DWMWCP_ROUND`).
pub fn apply_rounded_corners(hwnd: HWND) {
    let preference: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&preference as *const DWM_WINDOW_CORNER_PREFERENCE).cast::<c_void>(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

/// Cloaks or uncloaks the window via DWM to avoid white flashes on cold start.
pub fn set_window_cloaked(hwnd: HWND, cloaked: bool) {
    let flag = BOOL::from(cloaked);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            (&flag as *const BOOL).cast::<c_void>(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

/// Scales a DIP value to physical pixels using the window's current DPI.
pub fn scale_dip(dip: i32, dpi: u32) -> i32 {
    ((dip as f32) * (dpi as f32 / 96.0)).round() as i32
}

/// Handles `WM_NCCALCSIZE` for a frameless custom titlebar while preserving
/// DWM rounded corners, invisible resize borders, and maximized auto-hide taskbar clearance.
///
/// # Safety
/// Must be called from the owning window's `WndProc` with valid `WM_NCCALCSIZE` arguments.
pub unsafe fn handle_nccalcsize(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if wparam.0 == 0 {
        return None;
    }
    let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
    let border_x = unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) } + pad;
    let border_y = unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) } + pad;

    let rect = &mut params.rgrc[0];
    rect.left += border_x;
    rect.right -= border_x;
    rect.bottom -= border_y;

    if unsafe { IsZoomed(hwnd) }.as_bool() {
        rect.top += border_y;
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        if (unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) } as u32 & ABS_AUTOHIDE) != 0 {
            rect.bottom -= 2;
        }
    }
    Some(LRESULT(0))
}

/// Handles `WM_NCHITTEST` for custom titlebar dragging, resize borders, and
/// native Windows 11 Snap Layouts (`HTMAXBUTTON`).
///
/// # Safety
/// Must be called from the owning window's `WndProc` with valid `WM_NCHITTEST` arguments.
pub unsafe fn handle_nchittest(
    hwnd: HWND,
    wparam: WPARAM,
    lparam: LPARAM,
    max_btn: RECT,
    caption_h: i32,
    is_interactive_x: impl Fn(i32) -> bool,
) -> LRESULT {
    let default_ht = unsafe { DefWindowProcW(hwnd, WM_NCHITTEST, wparam, lparam) };
    if default_ht != LRESULT(HTCLIENT as isize) {
        return default_ht;
    }

    let mut pt = POINT {
        x: (lparam.0 & 0xFFFF) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    };
    let _ = unsafe { ScreenToClient(hwnd, &mut pt) };

    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };

    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
    let border_x = unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) } + pad;
    let border_y = unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) } + pad;

    if !unsafe { IsZoomed(hwnd) }.as_bool() {
        let on_top = pt.y < border_y;
        let on_bottom = pt.y >= client.bottom - border_y;
        let on_left = pt.x < border_x;
        let on_right = pt.x >= client.right - border_x;

        if on_top && on_left {
            return LRESULT(HTTOPLEFT as isize);
        }
        if on_top && on_right {
            return LRESULT(HTTOPRIGHT as isize);
        }
        if on_bottom && on_left {
            return LRESULT(HTBOTTOMLEFT as isize);
        }
        if on_bottom && on_right {
            return LRESULT(HTBOTTOMRIGHT as isize);
        }
        if on_top {
            return LRESULT(HTTOP as isize);
        }
        if on_bottom {
            return LRESULT(HTBOTTOM as isize);
        }
        if on_left {
            return LRESULT(HTLEFT as isize);
        }
        if on_right {
            return LRESULT(HTRIGHT as isize);
        }
    }

    if pt.x >= max_btn.left && pt.x < max_btn.right && pt.y >= max_btn.top && pt.y < max_btn.bottom
    {
        return LRESULT(HTMAXBUTTON as isize);
    }
    if pt.y < caption_h {
        if is_interactive_x(pt.x) {
            return LRESULT(HTCLIENT as isize);
        }
        return LRESULT(HTCAPTION as isize);
    }
    LRESULT(HTCLIENT as isize)
}
