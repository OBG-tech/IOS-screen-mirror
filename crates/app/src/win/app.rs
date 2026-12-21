//! Main-process orchestration (§3, §8, §10): owns the hidden message window,
//! the tray, the receiver, mDNS, the IPC server and the current session's
//! mirror window. Everything here runs on the main (STA) thread; other
//! threads talk to it through [`UiEvent`]s.

use super::dialogs;
use super::events::{EventReceiver, EventSender, UiEvent};
use super::gpu_state::GpuState;
use super::ipc_server::IpcServer;
use super::mdns::{Mdns, MdnsOutcome, MdnsParams};
use super::mirror_window::MirrorWindow;
use super::session::{Delegate, Shared};
use super::tray::{cmd, MenuModel, Tray, TrayState};
use super::util::{SendHwnd, WM_APP_ACTIVATE, WM_APP_EVENT, WM_APP_TRAY};
use super::video::RenderMsg;
use crate::identity_store::{self, Dpapi};
use crate::paths::Paths;
use crate::store::Store;
use airplay::net::BindScope;
use airplay::{DeviceIdentity, EndReason, Receiver, ReceiverConfig};
use crossbeam_channel::{unbounded, Sender};
use i18n::{Key, Lang};
use ism_common::config::{AudioOutput, Config, LatencyMode, NetInterface};
use ism_common::ipc::{ErrorCode, Request, Response};
use ism_common::status::{
    self, AudioDeviceInfo, InstallKind, NetworkCategory, Ports, Problem, SessionInfo, Severity,
    Status, VideoCodec,
};
use ism_common::{APP_NAME, APP_USER_MODEL_ID, VERSION};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use win_media::audio_out::AudioStatus;
use win_platform::firewall::FirewallWatcher;
use win_platform::netlist::{self, Category, NetworkWatcher};
use win_platform::{crash, firewall, instance, power, registry, shell, util::current_exe};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{NIN_BALLOONUSERCLICK, NIN_SELECT};

/// `NIN_KEYSELECT` (NIN_SELECT | NINF_KEY) is not exported by the windows crate.
const NIN_KEYSELECT: u32 = NIN_SELECT | 0x1;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAIN_CLASS: windows::core::PCWSTR = w!("IosScreenMirror.Main");
const INSTANCE_NAME: &str = "ios-screen-mirror";

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// The current mirroring session as seen by the UI.
struct ActiveSession {
    id: u64,
    peer: String,
    cpu: bool,
    render: Sender<RenderMsg>,
    window: Option<MirrorWindow>,
    /// (width, height, codec) once the first decoded frame arrived.
    format: Option<(u32, u32, VideoCodec)>,
}

struct App {
    hwnd: HWND,
    events: EventSender,
    rx: EventReceiver,
    paths: Paths,
    shared: Arc<Shared>,
    store: Arc<Mutex<Store>>,
    identity: DeviceIdentity,
    receiver: Option<Receiver>,
    mdns: Option<Mdns>,
    ipc: Option<IpcServer>,
    _net_watch: Option<NetworkWatcher>,
    _fw_watch: Option<FirewallWatcher>,
    tray: Tray,
    os_locale: String,
    lang: Lang,
    install_kind: InstallKind,
    firewall_ok: bool,
    firewall_notified: bool,
    network: NetworkCategory,
    audio_fallback: bool,
    session: Option<ActiveSession>,
    pin_window: Option<HWND>,
    settings: Option<Child>,
    audio_devices: Vec<AudioDeviceInfo>,
    last_status: Option<Status>,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn run(show_settings: bool) -> i32 {
    let paths = Paths::from_env();
    let _log = crate::logging::init(&paths.logs(), "main");
    crash::install(paths.crash());
    tracing::info!(version = VERSION, "starting");

    let old_window = unsafe { FindWindowW(MAIN_CLASS, None).is_ok() };
    let _instance = match instance::acquire(INSTANCE_NAME, old_window) {
        Ok(Some(g)) => g,
        Ok(None) => {
            // Second launch: ask the running instance to open its settings.
            unsafe {
                if let Ok(h) = FindWindowW(MAIN_CLASS, None) {
                    let _ = PostMessageW(Some(h), WM_APP_ACTIVATE, WPARAM(0), LPARAM(0));
                }
            }
            tracing::info!("already running; activated the existing instance");
            return 0;
        }
        Err(e) => {
            tracing::error!(error = %e, "single-instance mutex failed; continuing");
            return 1;
        }
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    shell::set_app_user_model_id(APP_USER_MODEL_ID);

    let code = match App::create(paths) {
        Some(()) => {
            // A normal launch shows the settings window; autostart (`--tray`)
            // stays silent in the tray (§8.2).
            if show_settings {
                with_app(|a| a.open_settings());
            }
            message_loop()
        }
        None => 1,
    };
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().take() {
            app.shutdown();
        }
    });
    unsafe { CoUninitialize() };
    tracing::info!("exited");
    code
}

fn message_loop() -> i32 {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    msg.wParam.0 as i32
}

/// Run `f` on the app, then drain pending events. If the app is already
/// borrowed (re-entrant message pumping inside a menu or dialog), the work is
/// skipped; pending events are drained when the outer call finishes.
fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        let Ok(mut guard) = a.try_borrow_mut() else {
            return;
        };
        if let Some(app) = guard.as_mut() {
            f(app);
            app.drain();
        }
    });
}

fn create_main_window() -> Option<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_wndproc),
            hInstance: hinst.into(),
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
        // A hidden top-level window (not message-only) so it receives the
        // TaskbarCreated broadcast after Explorer restarts.
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            MAIN_CLASS,
            w!("ios-screen-mirror"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok()
    }
}

unsafe extern "system" fn main_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_EVENT => {
            with_app(|_| {});
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let event = (lp.0 & 0xFFFF) as u32;
            match event {
                WM_CONTEXTMENU | WM_RBUTTONUP => with_app(|a| a.tray_menu()),
                x if x == NIN_SELECT || x == NIN_KEYSELECT || x == WM_LBUTTONDBLCLK => {
                    with_app(|a| a.primary_click())
                }
                x if x == NIN_BALLOONUSERCLICK => with_app(|a| a.balloon_click()),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_ACTIVATE => {
            with_app(|a| a.open_settings());
            LRESULT(0)
        }
        WM_ENDSESSION | WM_CLOSE => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            with_app(|a| {
                a.last_status = None;
                a.tray = Tray::new(a.hwnd);
                a.refresh();
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

fn network_of(c: Category) -> NetworkCategory {
    match c {
        Category::Public => NetworkCategory::Public,
        Category::Private => NetworkCategory::Private,
        Category::Domain => NetworkCategory::Domain,
        Category::Unknown => NetworkCategory::Unknown,
    }
}

fn install_kind() -> InstallKind {
    let exe = current_exe().to_lowercase();
    match registry::install_dir() {
        Some(dir)
            if !dir.is_empty() && exe.starts_with(&dir.trim_end_matches('\\').to_lowercase()) =>
        {
            InstallKind::Installed
        }
        _ => InstallKind::Portable,
    }
}

fn jitter_ms(l: LatencyMode) -> u32 {
    super::audio::latency_targets(l).0
}

fn effective_name(cfg: &Config) -> String {
    if cfg.device_name.trim().is_empty() {
        shell::computer_name()
    } else {
        cfg.device_name.trim().to_owned()
    }
}

fn current_network(cfg: &Config) -> NetworkCategory {
    netlist::current_category(if_index(cfg))
        .map(network_of)
        .unwrap_or(NetworkCategory::Unknown)
}

fn if_index(cfg: &Config) -> u32 {
    match cfg.interface {
        NetInterface::Auto => 0,
        NetInterface::Index(i) => i,
    }
}

impl App {
    fn create(paths: Paths) -> Option<()> {
        let os_locale = shell::ui_locale();
        let store = Store::load(paths.clone());
        let config = store.config.clone();
        let lang = config.language.resolve(&os_locale);
        let store = Arc::new(Mutex::new(store));

        let identity = match identity_store::load_or_create(&paths.identity(), &Dpapi) {
            Ok(id) => id,
            Err(e) => {
                tracing::error!(error = %e, "cannot load or create identity");
                return None;
            }
        };

        let hwnd = create_main_window()?;
        let (tx, rx) = unbounded();
        let events = EventSender::new(tx, SendHwnd::from(hwnd));

        let gpus = GpuState::probe(&config, None);
        let display = gpus.display();
        let hevc = gpus.negotiated.hevc;
        let shared = Shared::new(events.clone(), store.clone(), config.clone(), gpus);

        let name = effective_name(&config);
        let receiver = match Receiver::start(
            ReceiverConfig {
                identity: identity.clone(),
                name: name.clone(),
                scope: BindScope::DualStackAny,
                display,
                hevc,
                pin_required: config.require_pin,
                audio_jitter_ms: jitter_ms(config.latency),
            },
            Arc::new(Delegate(shared.clone())),
        ) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::error!(error = %e, "receiver could not bind its ports");
                None
            }
        };

        let mdns = receiver.as_ref().and_then(|r| {
            Mdns::new(
                MdnsParams {
                    identity: identity.clone(),
                    base_name: name.clone(),
                    port: r.control_port(),
                    pin_required: config.require_pin,
                    if_index: if_index(&config),
                },
                events.clone(),
            )
            .map_err(|e| tracing::error!(error = %e, "mDNS worker failed to start"))
            .ok()
        });

        let ipc = match win_platform::pipe::current_user_sid()
            .and_then(|sid| IpcServer::start(&sid, events.clone()))
        {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::error!(error = %e, "IPC server failed");
                None
            }
        };

        let ev = events.clone();
        let net_watch = NetworkWatcher::new(move || ev.send(UiEvent::NetworkChanged))
            .map_err(|e| tracing::warn!(error = %e, "network watcher unavailable"))
            .ok();
        let ev = events.clone();
        let fw_watch = FirewallWatcher::new(move || ev.send(UiEvent::FirewallChanged))
            .map_err(|e| tracing::warn!(error = %e, "firewall watcher unavailable"))
            .ok();
        let network = current_network(&config);

        let mut app = App {
            hwnd,
            events,
            rx,
            paths,
            shared,
            store,
            identity,
            receiver,
            mdns,
            ipc,
            _net_watch: net_watch,
            _fw_watch: fw_watch,
            tray: Tray::new(hwnd),
            os_locale,
            lang,
            install_kind: install_kind(),
            firewall_ok: true,
            firewall_notified: false,
            network,
            audio_fallback: false,
            session: None,
            pin_window: None,
            settings: None,
            audio_devices: Vec::new(),
            last_status: None,
        };
        app.sync_autostart(config.autostart);
        app.check_firewall();
        app.refresh();
        APP.with(|a| *a.borrow_mut() = Some(app));
        Some(())
    }

    fn config(&self) -> Config {
        self.shared.config.read().clone()
    }

    fn shutdown(mut self) {
        tracing::info!("shutting down");
        if let Some(ipc) = self.ipc.take() {
            ipc.stop();
        }
        // Closing both settings connections makes the child exit. Wait only for
        // the exact child we spawned, without using a global name-based kill.
        if let Some(child) = self.settings.take() {
            if let Err(e) = shell::finish_child(child, Duration::from_secs(3)) {
                tracing::warn!(error = %e, "settings child cleanup failed");
            }
        }
        if let Some(m) = self.mdns.take() {
            m.stop();
        }
        if let Some(r) = self.receiver.take() {
            r.stop();
        }
        if let Some(s) = self.session.take() {
            let _ = s.render.try_send(RenderMsg::Stop);
        }
        if let Some(h) = self.pin_window.take() {
            dialogs::close(h);
        }
        power::keep_awake(false);
        self.tray.remove();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    // ---- events -----------------------------------------------------------

    fn drain(&mut self) {
        let mut any = false;
        while let Ok(e) = self.rx.try_recv() {
            any = true;
            self.handle(e);
        }
        if any {
            self.refresh();
        }
    }

    fn handle(&mut self, e: UiEvent) {
        match e {
            UiEvent::ShowPin { pin, peer } => {
                if let Some(h) = self.pin_window.take() {
                    dialogs::close(h);
                }
                if let Some(pin) = pin {
                    self.pin_window = Some(dialogs::show_pin(self.lang, &pin, &peer));
                    self.notify(&self.lang.fmt(Key::NotifyPinRequest, &[&peer]), false);
                }
            }
            UiEvent::Confirm { peer, reply } => {
                dialogs::show_confirm(self.lang, &peer, reply);
            }
            UiEvent::Paired { name } => {
                tracing::info!(%name, "paired");
                if let Some(h) = self.pin_window.take() {
                    dialogs::close(h);
                }
            }
            UiEvent::SessionStarted {
                id,
                peer,
                render,
                cpu,
            } => self.session_started(id, peer, render, cpu),
            UiEvent::SessionEnded { id, reason } => self.session_ended(id, reason),
            UiEvent::VideoFormat {
                id,
                width,
                height,
                codec,
            } => {
                let lang = self.lang;
                if let Some(s) = self.session.as_mut().filter(|s| s.id == id) {
                    s.format = Some((width, height, codec));
                    if let Some(w) = &s.window {
                        w.set_video_size(width, height);
                        w.set_title(&window_title(lang, s));
                    }
                }
            }
            UiEvent::DeviceLost { id } => {
                if self.session.as_ref().map(|s| s.id) == Some(id) {
                    tracing::error!("GPU device lost; ending the session");
                    self.notify(self.lang.tr(Key::NotifySessionLost), true);
                    self.disconnect();
                }
            }
            UiEvent::Disconnect => self.disconnect(),
            UiEvent::AudioStatus(s) => {
                self.audio_fallback = match s {
                    AudioStatus::Playing { fallback, .. } => fallback,
                    AudioStatus::NoDevice => false,
                };
            }
            UiEvent::Mdns(r) => {
                let Some(m) = self.mdns.as_mut() else { return };
                let was_refreshing = m.refreshing();
                match m.on_result(r) {
                    MdnsOutcome::Renamed(n) => {
                        if let Some(rcv) = &self.receiver {
                            rcv.update_config(|c| c.name = n.clone());
                        }
                        self.notify(&self.lang.fmt(Key::NotifyNameConflict, &[&n]), true);
                    }
                    MdnsOutcome::Registered if was_refreshing => {
                        let name = m.advertised_name().to_owned();
                        self.notify(&self.lang.fmt(Key::DiscoveryRefreshed, &[&name]), false);
                    }
                    MdnsOutcome::Failed => self.notify(self.lang.tr(Key::ErrMdns), true),
                    _ => {}
                }
            }
            UiEvent::NetworkChanged => {
                self.network = current_network(&self.config());
                tracing::info!(network = ?self.network, "network changed");
                // The active firewall profile follows the network category.
                self.check_firewall();
                // Addresses may have changed: re-announce.
                self.readvertise();
            }
            UiEvent::FirewallChanged => self.check_firewall(),
            UiEvent::Ipc { req, reply } => self.ipc(req, reply),
            UiEvent::Shutdown => unsafe { PostQuitMessage(0) },
        }
    }

    fn session_started(&mut self, id: u64, peer: String, render: Sender<RenderMsg>, cpu: bool) {
        let cfg = self.config();
        // A previous window (replaced session) goes away first.
        self.session = None;
        let d = self.shared.gpus.read().display();
        let mut s = ActiveSession {
            id,
            peer: peer.clone(),
            cpu,
            render: render.clone(),
            window: None,
            format: None,
        };
        s.window = MirrorWindow::create(
            &window_title(self.lang, &s),
            (d.width, d.height),
            render,
            self.events.clone(),
            self.lang,
            cfg.always_on_top,
            cfg.auto_fullscreen,
        );
        if s.window.is_none() {
            tracing::error!("cannot create the mirror window");
        }
        self.session = Some(s);
        power::keep_awake(true);
        self.notify(&self.lang.fmt(Key::NotifyConnected, &[&peer]), false);
    }

    fn session_ended(&mut self, id: u64, reason: EndReason) {
        if self.session.as_ref().map(|s| s.id) != Some(id) {
            return;
        }
        let s = self.session.take().unwrap();
        tracing::info!(id, ?reason, "session ended");
        drop(s.window);
        power::keep_awake(false);
        if reason != EndReason::Replaced {
            self.notify(&self.lang.fmt(Key::NotifyDisconnected, &[&s.peer]), false);
        }
    }

    fn disconnect(&mut self) {
        match &self.receiver {
            Some(r) if r.has_session() => r.disconnect(),
            _ => {
                // No receiver-side session (already gone): just close the UI.
                if let Some(s) = self.session.take() {
                    let _ = s.render.try_send(RenderMsg::Stop);
                    power::keep_awake(false);
                }
            }
        }
    }

    // ---- tray -------------------------------------------------------------

    fn notify(&self, text: &str, warning: bool) {
        self.tray.notify(self.lang.tr(Key::AppName), text, warning);
    }

    fn tray_menu(&mut self) {
        self.audio_devices = win_media::audio_devices::list().unwrap_or_default();
        let cfg = self.config();
        let name = self.advertised_name();
        let session = self.session.as_ref().map(|s| {
            let fmt = match s.format {
                Some((w, h, c)) => format!("{w}×{h} {}", c.label()),
                None => String::new(),
            };
            (s.peer.as_str(), fmt)
        });
        let model = MenuModel {
            lang: self.lang,
            name: &name,
            session,
            audio_target: &cfg.audio_output,
            audio_devices: &self.audio_devices,
            topmost: cfg.always_on_top,
            autostart: cfg.autostart,
            refreshing_discovery: self.mdns.as_ref().is_some_and(Mdns::refreshing),
        };
        let Some(c) = self.tray.menu(&model) else {
            return;
        };
        let mut new = cfg.clone();
        match c {
            cmd::DISCONNECT => self.disconnect(),
            cmd::TOPMOST => new.always_on_top = !cfg.always_on_top,
            cmd::SETTINGS => self.open_settings(),
            cmd::AUTOSTART => new.autostart = !cfg.autostart,
            cmd::REFRESH_DISCOVERY => self.refresh_discovery(),
            cmd::EXIT => unsafe { PostQuitMessage(0) },
            cmd::AUDIO_FOLLOW => new.audio_output = AudioOutput::FollowSystem,
            c if c >= cmd::AUDIO_DEVICE_BASE => {
                if let Some(d) = self
                    .audio_devices
                    .get((c - cmd::AUDIO_DEVICE_BASE) as usize)
                {
                    new.audio_output = AudioOutput::Device(d.id.clone());
                }
            }
            _ => {}
        }
        if new != cfg {
            self.apply_config(new);
        }
    }

    fn primary_click(&mut self) {
        match self.session.as_ref().and_then(|s| s.window.as_ref()) {
            Some(w) => w.bring_to_front(),
            None => self.open_settings(),
        }
    }

    fn balloon_click(&mut self) {
        if !self.firewall_ok {
            self.fix_firewall(None);
        }
    }

    fn open_settings(&mut self) {
        if let Some(c) = self.settings.as_mut() {
            if matches!(c.try_wait(), Ok(None)) {
                return; // already open
            }
        }
        match Command::new(current_exe()).arg("--settings").spawn() {
            Ok(c) => self.settings = Some(c),
            Err(e) => tracing::error!(error = %e, "cannot start the settings window"),
        }
    }

    // ---- status -----------------------------------------------------------

    fn advertised_name(&self) -> String {
        match &self.mdns {
            Some(m) => m.advertised_name().to_owned(),
            None => effective_name(&self.config()),
        }
    }

    fn problems(&self) -> Vec<Problem> {
        let cfg = self.config();
        let gpus = self.shared.gpus.read();
        let mut p = Vec::new();
        if self.network == NetworkCategory::Public && !cfg.allow_public_network {
            p.push(Problem::PublicNetwork);
        }
        if gpus.is_cpu() {
            p.push(Problem::CpuDecode);
        }
        if gpus.fallback() {
            p.push(Problem::GpuFallback);
        }
        if self.audio_fallback {
            p.push(Problem::AudioFallback);
        }
        if self.store.lock().is_from_newer() {
            p.push(Problem::NewerConfig);
        }
        if self.receiver.is_none() {
            p.push(Problem::NoPorts);
        } else if self.mdns.as_ref().is_none_or(|m| m.failed()) {
            p.push(Problem::MdnsFailed);
        }
        if !self.firewall_ok {
            p.push(Problem::FirewallMissing);
        }
        p
    }

    fn status(&self) -> Status {
        let ports = self
            .receiver
            .as_ref()
            .map(|r| {
                let p = r.ports();
                Ports {
                    control: p.control,
                    video: p.video,
                    event: p.event,
                    timing: p.timing,
                    audio_data: p.audio_data,
                    audio_control: p.audio_control,
                }
            })
            .unwrap_or_default();
        let fps = self.shared.gpus.read().negotiated.fps;
        Status {
            version: VERSION.into(),
            install_kind: self.install_kind,
            advertised_name: self.advertised_name(),
            refreshing_discovery: self.mdns.as_ref().is_some_and(Mdns::refreshing),
            ports,
            firewall_ok: self.firewall_ok,
            network: self.network,
            session: self.session.as_ref().map(|s| {
                let (width, height, codec) = s.format.unwrap_or((0, 0, VideoCodec::H264));
                SessionInfo {
                    device_name: s.peer.clone(),
                    width,
                    height,
                    fps,
                    codec,
                    cpu_decode: s.cpu,
                }
            }),
            problems: self.problems(),
            log_dir: self.paths.logs().display().to_string(),
        }
    }

    /// Update the tray and push `status_changed` when anything changed.
    fn refresh(&mut self) {
        let st = self.status();
        if self.last_status.as_ref() == Some(&st) {
            return;
        }
        let l = self.lang;
        let mut tip = format!("{} · {}\n", l.tr(Key::AppName), st.advertised_name);
        tip.push_str(&match &st.session {
            Some(s) => l.fmt(Key::StatusMirroring, &[&s.device_name]),
            None => l.tr(Key::StatusIdle).to_owned(),
        });
        let worst = status::worst(&st.problems);
        if let Some(p) = worst {
            tip.push('\n');
            tip.push_str(l.tr(p.text_key()));
        }
        let state = match (worst.map(|p| p.severity()), st.session.is_some()) {
            (Some(Severity::Error), _) => TrayState::Error,
            (Some(Severity::Warning), false) => TrayState::Warning,
            (_, true) => TrayState::Mirroring,
            (None, false) => TrayState::Idle,
        };
        self.tray.update(state, &tip);
        if let Some(ipc) = &self.ipc {
            ipc.push_status(&st);
        }
        self.last_status = Some(st);
    }

    // ---- system integration -----------------------------------------------

    fn sync_autostart(&self, on: bool) {
        let r = if on {
            // Also repairs a stale path after the portable folder moved, and
            // adds `--tray` to values written by older versions.
            registry::autostart_set(APP_NAME, &current_exe(), crate::cli::TRAY_FLAG)
        } else {
            registry::autostart_remove(APP_NAME)
        };
        if let Err(e) = r {
            tracing::error!(error = %e, "updating autostart failed");
        }
    }

    fn check_firewall(&mut self) {
        let allow_public = self.config().allow_public_network;
        self.firewall_ok = match firewall::status(&current_exe()) {
            // On a Public network the Public profile is what matters; when
            // the user has not opted in, the PublicNetwork problem covers it.
            Ok(s) if self.network == NetworkCategory::Public => !allow_public || s.public,
            Ok(s) => s.present,
            Err(e) => {
                tracing::warn!(error = %e, "cannot query firewall rules");
                true // don't nag when the status is unknown
            }
        };
        if !self.firewall_ok && !self.firewall_notified {
            self.firewall_notified = true;
            let text = format!(
                "{}\n{}",
                self.lang.tr(Key::ErrFirewall),
                self.lang.tr(Key::NotifyFixFirewall)
            );
            self.notify(&text, true);
        }
    }

    /// Run `--firewall add` elevated on a worker thread.
    fn fix_firewall(&self, reply: Option<Sender<Response>>) {
        let public = self.config().allow_public_network;
        let ev = self.events.clone();
        std::thread::spawn(move || {
            let args = if public {
                "--firewall add --public"
            } else {
                "--firewall add"
            };
            let r = shell::run_elevated_wait(&current_exe(), args);
            let resp = match r {
                Ok(0) => Response::Ok,
                Ok(code) => Response::Error {
                    code: ErrorCode::Failed,
                    message: format!("exit code {code}"),
                },
                Err(e) => Response::Error {
                    code: ErrorCode::Failed,
                    message: e.to_string(),
                },
            };
            if let Some(tx) = reply {
                let _ = tx.send(resp);
            }
            ev.send(UiEvent::FirewallChanged);
        });
    }

    fn allow_public(&mut self, allow: bool, reply: Option<Sender<Response>>) {
        let mut c = self.config();
        if c.allow_public_network != allow {
            c.allow_public_network = allow;
            self.apply_config(c);
        }
        if allow {
            // Extend the firewall rules to the Public profile.
            self.fix_firewall(reply);
        } else if let Some(tx) = reply {
            let _ = tx.send(Response::Ok);
        }
    }

    fn refresh_discovery(&mut self) {
        if let Some(m) = self.mdns.as_mut() {
            m.refresh();
        } else {
            tracing::error!("cannot refresh discovery: receiver or mDNS is unavailable");
            self.notify(self.lang.tr(Key::ErrMdns), true);
        }
    }

    fn readvertise(&mut self) {
        let cfg = self.config();
        let (Some(m), Some(r)) = (self.mdns.as_mut(), self.receiver.as_ref()) else {
            return;
        };
        m.update(MdnsParams {
            identity: self.identity.clone(),
            base_name: effective_name(&cfg),
            port: r.control_port(),
            pin_required: cfg.require_pin,
            if_index: if_index(&cfg),
        });
        let advertised = m.advertised_name().to_owned();
        r.update_config(|c| c.name = advertised);
    }

    /// Persist and apply a new configuration (§8.4: changes apply immediately).
    fn apply_config(&mut self, new: Config) -> Config {
        let old = self.config();
        let new = self.store.lock().set_config(new);
        *self.shared.config.write() = new.clone();

        if old.language != new.language {
            self.lang = new.language.resolve(&self.os_locale);
            self.last_status = None;
        }
        if old.autostart != new.autostart {
            self.sync_autostart(new.autostart);
        }
        let video_changed = old.quality != new.quality
            || old.fps != new.fps
            || old.codec != new.codec
            || old.decode_gpu != new.decode_gpu;
        if video_changed {
            let hwnd = self
                .session
                .as_ref()
                .and_then(|s| s.window.as_ref())
                .map(|w| w.hwnd());
            let mut g = self.shared.gpus.write();
            g.reselect(&new, hwnd);
            let (display, hevc) = (g.display(), g.negotiated.hevc);
            drop(g);
            // Takes effect on the next connection (§5.3).
            if let Some(r) = &self.receiver {
                r.update_config(|c| {
                    c.display = display;
                    c.hevc = hevc;
                });
            }
        }
        if old.latency != new.latency {
            if let Some(r) = &self.receiver {
                r.update_config(|c| c.audio_jitter_ms = jitter_ms(new.latency));
            }
        }
        if old.require_pin != new.require_pin {
            if let Some(r) = &self.receiver {
                r.update_config(|c| c.pin_required = new.require_pin);
            }
        }
        if old.interface != new.interface || old.allow_public_network != new.allow_public_network {
            self.network = current_network(&new);
            self.check_firewall();
        }
        if old.device_name != new.device_name
            || old.require_pin != new.require_pin
            || old.interface != new.interface
        {
            self.readvertise();
        }
        if old.audio_output != new.audio_output || old.latency != new.latency {
            if let Some(m) = self.shared.media.lock().as_ref() {
                if let Some(a) = &m.audio {
                    a.set_target(new.audio_output.clone());
                    a.set_target_latency(super::audio::latency_targets(new.latency).1);
                }
            }
        }
        if old.always_on_top != new.always_on_top {
            if let Some(w) = self.session.as_ref().and_then(|s| s.window.as_ref()) {
                w.set_topmost(new.always_on_top);
            }
        }
        new
    }

    // ---- IPC --------------------------------------------------------------

    fn ipc(&mut self, req: Request, reply: Sender<Response>) {
        let resp = match req {
            Request::Hello { .. } | Request::Subscribe => Response::Error {
                code: ErrorCode::InvalidRequest,
                message: "unexpected".into(),
            },
            Request::GetConfig => Response::Config {
                config: self.config(),
            },
            Request::SetConfig { config } => {
                if let Err(e) = validate(&config) {
                    Response::Error {
                        code: ErrorCode::InvalidConfig,
                        message: e,
                    }
                } else {
                    Response::Config {
                        config: self.apply_config(config),
                    }
                }
            }
            Request::ListAudioDevices => match win_media::audio_devices::list() {
                Ok(devices) => Response::AudioDevices { devices },
                Err(e) => Response::Error {
                    code: ErrorCode::Failed,
                    message: e.to_string(),
                },
            },
            Request::ListGpus => Response::Gpus {
                list: self.shared.gpus.read().list.clone(),
            },
            Request::GetStatus => Response::Status {
                status: self.status(),
            },
            Request::RefreshDiscovery => {
                self.refresh_discovery();
                Response::Ok
            }
            Request::TrustedDevices => Response::TrustedDevices {
                devices: self.store.lock().trusted.devices.clone(),
            },
            Request::RemoveTrustedDevice { pairing_id } => {
                self.store.lock().remove_trusted(&pairing_id);
                Response::Ok
            }
            Request::FixFirewall => return self.fix_firewall(Some(reply)),
            Request::AllowPublicNetwork { allow } => return self.allow_public(allow, Some(reply)),
            Request::Cleanup { purge } => return self.cleanup(purge, reply),
            Request::Shutdown => {
                // The main thread replies before tearing down the server.
                let events = self.events.clone();
                std::thread::spawn(move || events.send(UiEvent::Shutdown));
                Response::Ok
            }
        };
        let _ = reply.send(resp);
    }

    /// Portable "remove system changes" (§15.10): run `--cleanup` in a child
    /// (which elevates for the firewall part), then reflect the result.
    fn cleanup(&mut self, purge: bool, reply: Sender<Response>) {
        let mut c = self.config();
        if c.autostart {
            c.autostart = false;
            self.apply_config(c);
        }
        let ev = self.events.clone();
        std::thread::spawn(move || {
            let mut cmd = Command::new(current_exe());
            cmd.arg("--cleanup");
            if purge {
                cmd.arg("--purge");
            }
            let resp = match cmd.status() {
                Ok(s) if s.success() => Response::Ok,
                Ok(s) => Response::Error {
                    code: ErrorCode::Failed,
                    message: format!("cleanup exited with {s}"),
                },
                Err(e) => Response::Error {
                    code: ErrorCode::Failed,
                    message: e.to_string(),
                },
            };
            let ok = resp == Response::Ok;
            let _ = reply.send(resp);
            ev.send(UiEvent::FirewallChanged);
            if ok && purge {
                // Nothing of ours is left on disk; quit so we don't recreate it.
                ev.send(UiEvent::Shutdown);
            }
        });
    }
}

fn validate(c: &Config) -> Result<(), String> {
    if !c.device_name.trim().is_empty() {
        ism_common::config::validate_device_name(&c.device_name).map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

fn window_title(lang: Lang, s: &ActiveSession) -> String {
    let fmt = match s.format {
        Some((w, h, c)) => format!("{w}×{h} {}", c.label()),
        None => String::new(),
    };
    let mut t = lang.fmt(Key::WindowTitle, &[lang.tr(Key::AppName), &s.peer, &fmt]);
    if s.cpu {
        t.push_str(" · ");
        t.push_str(lang.tr(Key::WindowCpuDecode));
    }
    t
}
