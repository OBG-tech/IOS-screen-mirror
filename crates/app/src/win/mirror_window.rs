//! Mirror window (§5.4): windowed by default, double-click / F11 toggles
//! borderless fullscreen, Esc leaves fullscreen, right-click menu, closing it
//! disconnects. Rendering happens on the render thread; this window only
//! forwards size / visibility changes.

use super::events::{EventSender, UiEvent};
use super::util::{
    fit_80, load_icon, monitor_rect, set_state, state, take_state, work_area, AppIcon, SendHwnd,
    Wide,
};
use super::video::RenderMsg;
use crossbeam_channel::Sender;
use i18n::{Key, Lang};
use std::sync::Once;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F11};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: windows::core::PCWSTR = w!("IosScreenMirror.Mirror");
const CMD_FULLSCREEN: u32 = 100;
const CMD_TOPMOST: u32 = 101;
const CMD_DISCONNECT: u32 = 102;

struct MirrorState {
    render: Sender<RenderMsg>,
    events: EventSender,
    lang: Lang,
    fullscreen: bool,
    topmost: bool,
    saved: WINDOWPLACEMENT,
    saved_style: isize,
    video: (u32, u32),
}

pub struct MirrorWindow {
    hwnd: HWND,
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            // Class icons live as long as the process; never destroyed.
            hIcon: load_icon(AppIcon::Product, false),
            hIconSm: load_icon(AppIcon::Product, true),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

impl MirrorWindow {
    pub fn create(
        title: &str,
        video: (u32, u32),
        render: Sender<RenderMsg>,
        events: EventSender,
        lang: Lang,
        topmost: bool,
        fullscreen: bool,
    ) -> Option<MirrorWindow> {
        register();
        let area = work_area(None);
        let (cw, ch) = fit_80(&area, video.0, video.1);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        let style = WS_OVERLAPPEDWINDOW;
        unsafe {
            let _ = AdjustWindowRectEx(&mut rc, style, false, WINDOW_EX_STYLE(0));
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let x = area.left + ((area.right - area.left) - w) / 2;
        let y = area.top + ((area.bottom - area.top) - h) / 2;
        let t = Wide::new(title);
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            CreateWindowExW(
                if topmost {
                    WS_EX_TOPMOST
                } else {
                    WINDOW_EX_STYLE(0)
                },
                CLASS,
                t.pcwstr(),
                style,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?
        };
        unsafe {
            set_state(
                hwnd,
                Box::new(MirrorState {
                    render: render.clone(),
                    events,
                    lang,
                    fullscreen: false,
                    topmost,
                    saved: WINDOWPLACEMENT {
                        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                        ..Default::default()
                    },
                    saved_style: 0,
                    video,
                }),
            );
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut client);
        }
        let _ = render.send(RenderMsg::Window {
            hwnd: SendHwnd::from(hwnd),
            width: client.right as u32,
            height: client.bottom as u32,
        });
        let win = MirrorWindow { hwnd };
        if fullscreen {
            win.toggle_fullscreen();
        }
        Some(win)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_title(&self, title: &str) {
        let t = Wide::new(title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, t.pcwstr());
        }
    }

    pub fn set_topmost(&self, on: bool) {
        unsafe {
            if let Some(st) = state::<MirrorState>(self.hwnd) {
                st.topmost = on;
            }
            let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let _ = SetWindowPos(
                self.hwnd,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn toggle_fullscreen(&self) {
        toggle_fullscreen(self.hwnd);
    }

    pub fn bring_to_front(&self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Video size changed (rotation, iPad split view): keep the window
    /// centre and adapt to the new aspect ratio (§5.4).
    pub fn set_video_size(&self, w: u32, h: u32) {
        unsafe {
            let Some(st) = state::<MirrorState>(self.hwnd) else {
                return;
            };
            if st.video == (w, h) {
                return;
            }
            st.video = (w, h);
            if st.fullscreen || IsZoomed(self.hwnd).as_bool() {
                return;
            }
            let mut wr = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut wr);
            let (cx, cy) = ((wr.left + wr.right) / 2, (wr.top + wr.bottom) / 2);
            let area = work_area(Some(self.hwnd));
            let (cw, ch) = fit_80(&area, w, h);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: cw,
                bottom: ch,
            };
            let _ = AdjustWindowRectEx(&mut rc, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));
            let (nw, nh) = (rc.right - rc.left, rc.bottom - rc.top);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                cx - nw / 2,
                cy - nh / 2,
                nw,
                nh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

impl Drop for MirrorWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn toggle_fullscreen(hwnd: HWND) {
    unsafe {
        let Some(st) = state::<MirrorState>(hwnd) else {
            return;
        };
        if !st.fullscreen {
            let _ = GetWindowPlacement(hwnd, &mut st.saved);
            st.saved_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let r = monitor_rect(hwnd);
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
            st.fullscreen = true;
        } else {
            SetWindowLongPtrW(hwnd, GWL_STYLE, st.saved_style);
            let _ = SetWindowPlacement(hwnd, &st.saved);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            st.fullscreen = false;
        }
        if st.topmost {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
}

fn context_menu(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let Some(st) = state::<MirrorState>(hwnd) else {
            return;
        };
        let Ok(menu) = CreatePopupMenu() else { return };
        let l = st.lang;
        let fs = Wide::new(l.tr(if st.fullscreen {
            Key::MenuExitFullscreen
        } else {
            Key::MenuFullscreen
        }));
        let top = Wide::new(l.tr(Key::TrayAlwaysOnTop));
        let disc = Wide::new(l.tr(Key::TrayDisconnect));
        let _ = AppendMenuW(menu, MF_STRING, CMD_FULLSCREEN as usize, fs.pcwstr());
        let _ = AppendMenuW(
            menu,
            MF_STRING | if st.topmost { MF_CHECKED } else { MF_UNCHECKED },
            CMD_TOPMOST as usize,
            top.pcwstr(),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CMD_DISCONNECT as usize, disc.pcwstr());
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        match cmd.0 as u32 {
            CMD_FULLSCREEN => toggle_fullscreen(hwnd),
            CMD_TOPMOST => {
                let on = !st.topmost;
                st.topmost = on;
                let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
                let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            }
            CMD_DISCONNECT => st.events.send(UiEvent::Disconnect),
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            if let Some(st) = state::<MirrorState>(hwnd) {
                let (w, h) = ((lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
                if wp.0 as u32 == SIZE_MINIMIZED {
                    let _ = st.render.try_send(RenderMsg::Visible(false));
                } else {
                    let _ = st.render.try_send(RenderMsg::Visible(true));
                    let _ = st.render.send(RenderMsg::Resize {
                        width: w,
                        height: h,
                    });
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            toggle_fullscreen(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            // F11 toggles; Esc only leaves fullscreen (§5.4).
            let leave_fullscreen =
                vk == VK_ESCAPE.0 && state::<MirrorState>(hwnd).is_some_and(|s| s.fullscreen);
            if vk == VK_F11.0 || leave_fullscreen {
                toggle_fullscreen(hwnd);
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            let (mut x, mut y) = (
                (lp.0 & 0xFFFF) as i16 as i32,
                ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
            );
            if x == -1 && y == -1 {
                let mut p = POINT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
                x = p.x;
                y = p.y;
            }
            context_menu(hwnd, x, y);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            LRESULT(0)
        }
        WM_CLOSE => {
            // Closing the window ends the session (§12 #3); the main thread
            // destroys the window when the session has ended.
            if let Some(st) = state::<MirrorState>(hwnd) {
                st.events.send(UiEvent::Disconnect);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            drop(take_state::<MirrorState>(hwnd));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
