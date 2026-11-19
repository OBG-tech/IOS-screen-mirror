//! Cross-thread events delivered to the main (UI) thread.

use super::util::{SendHwnd, WM_APP_EVENT};
use super::video::RenderMsg;
use airplay::EndReason;
use crossbeam_channel::{Receiver, Sender};
use ism_common::ipc::{Request, Response};
use ism_common::status::VideoCodec;
use win_media::audio_out::AudioStatus;
use win_media::dnssd::RegisterResult;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub enum UiEvent {
    ShowPin {
        pin: Option<String>,
        peer: String,
    },
    Confirm {
        peer: String,
        reply: Sender<bool>,
    },
    Paired {
        name: String,
    },
    SessionStarted {
        id: u64,
        peer: String,
        render: Sender<RenderMsg>,
        cpu: bool,
    },
    SessionEnded {
        id: u64,
        reason: EndReason,
    },
    VideoFormat {
        id: u64,
        width: u32,
        height: u32,
        codec: VideoCodec,
    },
    DeviceLost {
        id: u64,
    },
    Disconnect,
    AudioStatus(AudioStatus),
    Mdns(RegisterResult),
    NetworkChanged,
    FirewallChanged,
    Ipc {
        req: Request,
        reply: Sender<Response>,
    },
    Shutdown,
}

#[derive(Clone)]
pub struct EventSender {
    tx: Sender<UiEvent>,
    hwnd: SendHwnd,
}

impl EventSender {
    pub fn new(tx: Sender<UiEvent>, hwnd: SendHwnd) -> Self {
        EventSender { tx, hwnd }
    }

    pub fn send(&self, e: UiEvent) {
        if self.tx.send(e).is_ok() {
            self.wake();
        }
    }

    pub fn wake(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd.hwnd()), WM_APP_EVENT, WPARAM(0), LPARAM(0));
        }
    }
}

pub type EventReceiver = Receiver<UiEvent>;
