//! Small topmost windows: the PIN display (§4.5) and the "switch?" confirmation
//! (§4.6, default focus on Reject, 15 s timeout = reject).

use super::util::{set_state, state, take_state, work_area, Wide};
use crossbeam_channel::Sender;
use i18n::{Key, Lang};
use std::sync::Once;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: windows::core::PCWSTR = w!("IosScreenMirror.Dialog");
const ID_ACCEPT: usize = 1;
const ID_REJECT: usize = 2;
const TIMER_ID: usize = 1;
const PIN_TIMEOUT_MS: u32 = 60_000;
const CONFIRM_TIMEOUT_MS: u32 = 15_000;

enum Kind {
    Pin {
        title: String,
        pin: String,
    },
    Confirm {
        text: String,
        reply: Option<Sender<bool>>,
    },
}

struct DialogState {
    kind: Kind,
    font_big: HFONT,
    font: HFONT,
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

fn make_font(height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (FF_DONTCARE.0 | DEFAULT_PITCH.0) as u32,
            w!("Segoe UI"),
        )
    }
}

fn create(title: &str, kind: Kind, w: i32, h: i32) -> HWND {
    register();
    let area = work_area(None);
    let x = area.left + ((area.right - area.left) - w) / 2;
    let y = area.top + ((area.bottom - area.top) - h) / 2;
    let title = Wide::new(title);
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_DLGMODALFRAME,
            CLASS,
            title.pcwstr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        if hwnd.is_invalid() {
            return hwnd;
        }
        let is_confirm = matches!(kind, Kind::Confirm { .. });
        set_state(
            hwnd,
            Box::new(DialogState {
                kind,
                font_big: make_font(-56, 700),
                font: make_font(-18, 400),
            }),
        );
        let timeout = if is_confirm {
            CONFIRM_TIMEOUT_MS
        } else {
            PIN_TIMEOUT_MS
        };
        SetTimer(Some(hwnd), TIMER_ID, timeout, None);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        hwnd
    }
}

pub fn show_pin(lang: Lang, pin: &str, peer: &str) -> HWND {
    create(
        lang.tr(Key::PinTitle),
        Kind::Pin {
            title: lang.fmt(Key::PinBody, &[peer]),
            pin: pin.to_owned(),
        },
        420,
        240,
    )
}

pub fn show_confirm(lang: Lang, peer: &str, reply: Sender<bool>) -> HWND {
    let hwnd = create(
        lang.tr(Key::SwitchTitle),
        Kind::Confirm {
            text: lang.fmt(Key::SwitchPrompt, &[peer]),
            reply: Some(reply),
        },
        440,
        200,
    );
    if hwnd.is_invalid() {
        return hwnd;
    }
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let st = state::<DialogState>(hwnd).unwrap();
        let make_button = |label: &str, id: usize, x: i32, default: bool| {
            let l = Wide::new(label);
            let style = WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WINDOW_STYLE(if default {
                    BS_DEFPUSHBUTTON as u32
                } else {
                    BS_PUSHBUTTON as u32
                });
            let b = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                l.pcwstr(),
                style,
                x,
                110,
                120,
                34,
                Some(hwnd),
                Some(HMENU(id as *mut _)),
                Some(hinst.into()),
                None,
            )
            .unwrap_or_default();
            SendMessageW(
                b,
                WM_SETFONT,
                Some(WPARAM(st.font.0 as usize)),
                Some(LPARAM(1)),
            );
            b
        };
        let _accept = make_button(lang.tr(Key::SwitchAccept), ID_ACCEPT, 70, false);
        let reject = make_button(lang.tr(Key::SwitchReject), ID_REJECT, 240, true);
        // Default focus on "Reject" (§4.6).
        let _ = SetFocus(Some(reject));
    }
    hwnd
}

pub fn close(hwnd: HWND) {
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn answer(hwnd: HWND, accepted: bool) {
    unsafe {
        if let Some(st) = state::<DialogState>(hwnd) {
            if let Kind::Confirm { reply, .. } = &mut st.kind {
                if let Some(r) = reply.take() {
                    let _ = r.send(accepted);
                }
            }
        }
        let _ = DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Some(st) = state::<DialogState>(hwnd) {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x0020_2020));
                match &st.kind {
                    Kind::Pin { title, pin } => {
                        let old = SelectObject(hdc, st.font.into());
                        let mut top = RECT {
                            top: 24,
                            bottom: 70,
                            ..rc
                        };
                        let mut t: Vec<u16> = title.encode_utf16().collect();
                        DrawTextW(
                            hdc,
                            &mut t,
                            &mut top,
                            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                        );
                        SelectObject(hdc, st.font_big.into());
                        let mut mid = RECT {
                            top: 70,
                            bottom: rc.bottom - 20,
                            ..rc
                        };
                        let spaced: String = pin.chars().flat_map(|c| [c, ' ']).collect();
                        let mut p: Vec<u16> = spaced.trim_end().encode_utf16().collect();
                        DrawTextW(
                            hdc,
                            &mut p,
                            &mut mid,
                            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                        );
                        SelectObject(hdc, old);
                    }
                    Kind::Confirm { text, .. } => {
                        let old = SelectObject(hdc, st.font.into());
                        let mut r = RECT {
                            left: 24,
                            top: 24,
                            right: rc.right - 24,
                            bottom: 100,
                        };
                        let mut t: Vec<u16> = text.encode_utf16().collect();
                        DrawTextW(hdc, &mut t, &mut r, DT_CENTER | DT_WORDBREAK);
                        SelectObject(hdc, old);
                    }
                }
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                ID_ACCEPT => answer(hwnd, true),
                ID_REJECT => answer(hwnd, false),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            // Timeout: PIN window closes, confirmation counts as "reject".
            answer(hwnd, false);
            LRESULT(0)
        }
        WM_CLOSE => {
            answer(hwnd, false);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_ID);
            if let Some(mut st) = take_state::<DialogState>(hwnd) {
                if let Kind::Confirm { reply, .. } = &mut st.kind {
                    if let Some(r) = reply.take() {
                        let _ = r.send(false);
                    }
                }
                let _ = DeleteObject(st.font.into());
                let _ = DeleteObject(st.font_big.into());
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
