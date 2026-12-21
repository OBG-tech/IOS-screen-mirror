//! Notification-area icon, balloon notifications and the right-click menu
//! (§8.1, §8.3), using `Shell_NotifyIconW` directly.

use super::util::{copy_wide, load_icon, AppIcon, Wide, WM_APP_TRAY};
use i18n::{Key, Lang};
use ism_common::config::AudioOutput;
use ism_common::status::AudioDeviceInfo;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Idle,
    Mirroring,
    Warning,
    Error,
}

pub struct Tray {
    hwnd: HWND,
    added: bool,
    /// Tray-size icons in `TrayState` order, owned by us (see `Drop`).
    icons: [HICON; 4],
}

pub mod cmd {
    pub const DISCONNECT: u32 = 1;
    pub const TOPMOST: u32 = 2;
    pub const SETTINGS: u32 = 3;
    pub const AUTOSTART: u32 = 4;
    pub const EXIT: u32 = 5;
    pub const REFRESH_DISCOVERY: u32 = 6;
    pub const AUDIO_FOLLOW: u32 = 10;
    /// AUDIO_DEVICE_BASE + index into the device list.
    pub const AUDIO_DEVICE_BASE: u32 = 100;
}

/// What the menu shows.
pub struct MenuModel<'a> {
    pub lang: Lang,
    pub name: &'a str,
    /// `Some(("iPhone", "1080p60 H.264"))` while mirroring.
    pub session: Option<(&'a str, String)>,
    pub audio_target: &'a AudioOutput,
    pub audio_devices: &'a [AudioDeviceInfo],
    pub topmost: bool,
    pub autostart: bool,
    pub refreshing_discovery: bool,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Tray {
        Tray {
            hwnd,
            added: false,
            icons: [
                AppIcon::Idle,
                AppIcon::Product,
                AppIcon::Warning,
                AppIcon::Error,
            ]
            .map(|i| load_icon(i, true)),
        }
    }

    /// §8.1: idle grey, mirroring colour, warning yellow badge, error red badge.
    fn icon_for(&self, s: TrayState) -> HICON {
        self.icons[match s {
            TrayState::Idle => 0,
            TrayState::Mirroring => 1,
            TrayState::Warning => 2,
            TrayState::Error => 3,
        }]
    }

    fn base(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    /// Add (or re-add after Explorer restarts) the icon.
    pub fn show(&mut self, state: TrayState, tooltip: &str) {
        let mut d = self.base();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_APP_TRAY;
        d.hIcon = self.icon_for(state);
        copy_wide(&mut d.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            self.added = Shell_NotifyIconW(NIM_ADD, &d).as_bool();
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    pub fn update(&mut self, state: TrayState, tooltip: &str) {
        if !self.added {
            return self.show(state, tooltip);
        }
        let mut d = self.base();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.hIcon = self.icon_for(state);
        copy_wide(&mut d.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    /// Balloon / toast notification.
    pub fn notify(&self, title: &str, text: &str, warning: bool) {
        let mut d = self.base();
        d.uFlags = NIF_INFO;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        d.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn remove(&mut self) {
        let d = self.base();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
        }
        self.added = false;
    }

    /// Show the context menu at the cursor; returns the chosen command.
    pub fn menu(&self, m: &MenuModel<'_>) -> Option<u32> {
        let l = m.lang;
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let mut keep: Vec<Wide> = Vec::new();
            let add = |menu: HMENU,
                       flags: MENU_ITEM_FLAGS,
                       id: usize,
                       text: &str,
                       keep: &mut Vec<Wide>| {
                let w = Wide::new(text);
                let _ = AppendMenuW(menu, flags, id, w.pcwstr());
                keep.push(w);
            };
            add(
                menu,
                MF_STRING | MF_DISABLED,
                0,
                &format!("ios-screen-mirror  ·  {}", m.name),
                &mut keep,
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            if let Some((dev, fmt)) = &m.session {
                add(
                    menu,
                    MF_STRING | MF_DISABLED,
                    0,
                    &l.fmt(Key::TrayCurrent, &[dev, fmt]),
                    &mut keep,
                );
                add(
                    menu,
                    MF_STRING,
                    cmd::DISCONNECT as usize,
                    l.tr(Key::TrayDisconnect),
                    &mut keep,
                );
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let audio = CreatePopupMenu().ok()?;
            let follow = matches!(m.audio_target, AudioOutput::FollowSystem);
            add(
                audio,
                MF_STRING | if follow { MF_CHECKED } else { MF_UNCHECKED },
                cmd::AUDIO_FOLLOW as usize,
                l.tr(Key::TrayFollowSystem),
                &mut keep,
            );
            for (i, d) in m.audio_devices.iter().enumerate() {
                let checked = matches!(m.audio_target, AudioOutput::Device(id) if *id == d.id);
                add(
                    audio,
                    MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED },
                    (cmd::AUDIO_DEVICE_BASE + i as u32) as usize,
                    &d.name,
                    &mut keep,
                );
            }
            add(
                menu,
                MF_POPUP,
                audio.0 as usize,
                l.tr(Key::TrayAudioOutput),
                &mut keep,
            );
            add(
                menu,
                MF_STRING | if m.topmost { MF_CHECKED } else { MF_UNCHECKED },
                cmd::TOPMOST as usize,
                l.tr(Key::TrayAlwaysOnTop),
                &mut keep,
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            add(
                menu,
                if m.refreshing_discovery {
                    MF_STRING | MF_GRAYED
                } else {
                    MF_STRING
                },
                cmd::REFRESH_DISCOVERY as usize,
                l.tr(if m.refreshing_discovery {
                    Key::RefreshingDiscovery
                } else {
                    Key::RefreshDiscovery
                }),
                &mut keep,
            );
            add(
                menu,
                MF_STRING,
                cmd::SETTINGS as usize,
                l.tr(Key::TraySettings),
                &mut keep,
            );
            add(
                menu,
                MF_STRING
                    | if m.autostart {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                cmd::AUTOSTART as usize,
                l.tr(Key::TrayAutostart),
                &mut keep,
            );
            add(
                menu,
                MF_STRING,
                cmd::EXIT as usize,
                l.tr(Key::TrayExit),
                &mut keep,
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // Required so the menu closes when clicking elsewhere.
            let _ = SetForegroundWindow(self.hwnd);
            let r = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            (r.0 != 0).then_some(r.0 as u32)
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        for icon in self.icons {
            if !icon.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(icon);
                }
            }
        }
    }
}
