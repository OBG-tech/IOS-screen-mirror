//! Win32 UI helpers shared by the windows of the main process.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{LoadIconMetric, LIM_LARGE, LIM_SMALL};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SetWindowLongPtrW, GWLP_USERDATA, HICON, IDI_APPLICATION, IDI_ERROR,
    IDI_WARNING, WM_APP,
};

pub const WM_APP_EVENT: u32 = WM_APP + 1;
pub const WM_APP_TRAY: u32 = WM_APP + 2;
pub const WM_APP_ACTIVATE: u32 = WM_APP + 3;

/// Icons embedded by `res/app.rc`; the value is the resource ID.
#[derive(Debug, Clone, Copy)]
pub enum AppIcon {
    /// `assets/icon.ico`: the colour product icon (exe, windows, mirroring).
    Product = 1,
    /// `assets/icon-error.ico`: product icon with a red exclamation badge.
    Error = 2,
    /// `assets/icon-idle.ico`: grey product icon.
    Idle = 3,
    /// `assets/icon-warning.ico`: product icon with a yellow exclamation badge.
    Warning = 4,
}

/// Load an embedded icon at the system small (tray, caption) or large
/// (Alt+Tab) size for the current DPI, falling back to the matching stock
/// icon when the resource is missing. Both paths go through
/// `LoadIconMetric`, which always returns a new, non-shared icon, so the
/// caller owns the result and must `DestroyIcon` it unless it lives for the
/// whole process. Returns a null handle if even the fallback fails.
pub fn load_icon(icon: AppIcon, small: bool) -> HICON {
    let lims = if small { LIM_SMALL } else { LIM_LARGE };
    let fallback = match icon {
        AppIcon::Product | AppIcon::Idle => IDI_APPLICATION,
        AppIcon::Warning => IDI_WARNING,
        AppIcon::Error => IDI_ERROR,
    };
    unsafe {
        let hinst = GetModuleHandleW(None).ok().map(Into::into);
        // MAKEINTRESOURCEW(id)
        let id = PCWSTR(icon as usize as *const u16);
        LoadIconMetric(hinst, id, lims)
            .or_else(|_| LoadIconMetric(None, fallback, lims))
            .unwrap_or_default()
    }
}

pub struct Wide(pub Vec<u16>);

impl Wide {
    pub fn new(s: &str) -> Self {
        Wide(s.encode_utf16().chain(std::iter::once(0)).collect())
    }
    pub fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
}

/// Copy `s` into a fixed UTF-16 buffer (truncating, NUL-terminated).
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (i, c) in s
        .encode_utf16()
        .take(dst.len().saturating_sub(1))
        .enumerate()
    {
        dst[i] = c;
        n = i + 1;
    }
    dst[n] = 0;
}

/// Store a boxed state pointer in GWLP_USERDATA.
pub unsafe fn set_state<T>(hwnd: HWND, state: Box<T>) {
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
}

pub unsafe fn state<'a, T>(hwnd: HWND) -> Option<&'a mut T> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut T;
    p.as_mut()
}

/// Take back ownership (call on WM_NCDESTROY).
pub unsafe fn take_state<T>(hwnd: HWND) -> Option<Box<T>> {
    let p = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut T;
    if p.is_null() {
        None
    } else {
        Some(Box::from_raw(p))
    }
}

/// Work area of the monitor containing `hwnd` (primary when `hwnd` is null).
pub fn work_area(hwnd: Option<HWND>) -> RECT {
    unsafe {
        let mon = match hwnd {
            Some(h) => MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromWindow(HWND::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcWork
    }
}

pub fn monitor_rect(hwnd: HWND) -> RECT {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcMonitor
    }
}

/// Largest `w`×`h` with the video aspect that fits in 80% of `area`.
pub fn fit_80(area: &RECT, vw: u32, vh: u32) -> (i32, i32) {
    let aw = ((area.right - area.left) as f64 * 0.8).max(160.0);
    let ah = ((area.bottom - area.top) as f64 * 0.8).max(120.0);
    let (vw, vh) = (vw.max(1) as f64, vh.max(1) as f64);
    let s = (aw / vw).min(ah / vh);
    ((vw * s) as i32, (vh * s) as i32)
}

/// Send-able HWND (raw value).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendHwnd(pub isize);

impl SendHwnd {
    pub fn from(h: HWND) -> Self {
        SendHwnd(h.0 as isize)
    }
    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

/// Wrapper to move COM pointers between threads where the API is
/// free-threaded (D3D11 device with multithread protection, DXGI adapter).
pub struct SendCom<T>(pub T);
unsafe impl<T> Send for SendCom<T> {}
unsafe impl<T> Sync for SendCom<T> {}
