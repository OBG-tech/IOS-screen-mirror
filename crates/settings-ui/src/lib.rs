//! Settings window (§8.2). Runs in a child process; every read and write goes
//! through the main process over IPC (§8.5), which validates and persists.

mod client;

use client::{Client, ConnectError, Event};
use crossbeam_channel::{unbounded, Receiver};
use eframe::egui;
use i18n::{Key, Lang, LangPref};
use ism_common::config::TrustedDevice;
use ism_common::config::{
    validate_device_name, AudioOutput, CodecPref, Config, DecodeGpu, LatencyMode, QualityCap,
};
use ism_common::ipc::{Request, Response};
use ism_common::status::{AudioDeviceInfo, GpuList, InstallKind, NetworkCategory, Status};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// How long the window gets to close by itself after the main process is
/// gone before the process exits anyway (a minimised window may not repaint).
const ORPHAN_EXIT_GRACE: Duration = Duration::from_secs(2);

/// The 256 px frame of `assets/icon.ico`, the same blue product icon as the
/// exe, tray and mirror window. eframe scales it down to the system sizes.
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon-256.png");

/// Entry point for `--settings`. Returns the process exit code.
///
/// The window is a front end of the tray process (§8.2): it only opens when
/// the main process answers on the IPC pipe, and it closes as soon as that
/// pipe breaks (the main process exited or crashed).
pub fn run(os_locale: String) -> i32 {
    let (tx, rx) = unbounded();
    // The egui context only exists once the window is created; pushes that
    // arrive earlier are queued in `rx` and drained on the first frame.
    let ctx_slot: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let wake: Arc<dyn Fn() + Send + Sync> = {
        let slot = ctx_slot.clone();
        Arc::new(move || {
            if let Some(ctx) = slot.get() {
                ctx.request_repaint();
            }
        })
    };
    let on_lost: Box<dyn FnOnce() + Send> = {
        let slot = ctx_slot.clone();
        Box::new(move || {
            tracing::info!("main process is gone; closing the settings window");
            if let Some(ctx) = slot.get() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
            std::thread::sleep(ORPHAN_EXIT_GRACE);
            std::process::exit(0);
        })
    };
    let conn = match Client::connect(tx, wake, on_lost) {
        Ok(c) => Conn::Ok(c),
        Err(ConnectError::VersionMismatch) => Conn::Failed(Key::SetReopen),
        Err(ConnectError::Io(e)) => {
            // No main process to talk to: never show an orphaned window.
            tracing::warn!(error = %e, "cannot connect to main process; not opening settings");
            return 1;
        }
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([600.0, 520.0])
        .with_min_inner_size([480.0, 400.0]);
    // Product icon for the caption and taskbar (§8.1); without it eframe
    // shows its own egui logo. A decode failure keeps that default.
    match eframe::icon_data::from_png_bytes(APP_ICON_PNG) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => tracing::warn!(error = %e, "cannot decode the window icon"),
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let r = eframe::run_native(
        "ios-screen-mirror",
        options,
        Box::new(move |cc| {
            let _ = ctx_slot.set(cc.egui_ctx.clone());
            Ok(Box::new(SettingsApp::new(cc, os_locale, conn, rx)))
        }),
    );
    match r {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!(error = %e, "settings window failed");
            1
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Security,
    Video,
    Audio,
    Window,
    About,
}

enum Conn {
    Ok(Arc<Client>),
    Failed(Key),
}

struct SettingsApp {
    os_locale: String,
    conn: Conn,
    events: Receiver<Event>,
    tab: Tab,
    config: Config,
    saved: Config,
    name_input: String,
    name_error: bool,
    status: Option<Status>,
    gpus: Option<GpuList>,
    audio: Vec<AudioDeviceInfo>,
    trusted: Vec<TrustedDevice>,
    confirm_public: bool,
    error: Option<String>,
}

fn load_cjk_font(ctx: &egui::Context) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let candidates = [
        format!(r"{windir}\Fonts\msyh.ttc"),
        format!(r"{windir}\Fonts\simsun.ttc"),
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cjk".into(), Arc::new(egui::FontData::from_owned(bytes)));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push("cjk".into());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
}

impl SettingsApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        os_locale: String,
        conn: Conn,
        rx: Receiver<Event>,
    ) -> Self {
        load_cjk_font(&cc.egui_ctx);
        let mut app = SettingsApp {
            os_locale,
            conn,
            events: rx,
            tab: Tab::General,
            config: Config::default(),
            saved: Config::default(),
            name_input: String::new(),
            name_error: false,
            status: None,
            gpus: None,
            audio: Vec::new(),
            trusted: Vec::new(),
            confirm_public: false,
            error: None,
        };
        app.refresh();
        app
    }

    fn lang(&self) -> Lang {
        self.config.language.resolve(&self.os_locale)
    }

    fn call(&mut self, req: Request) -> Option<Response> {
        let Conn::Ok(c) = &self.conn else { return None };
        match c.call(req) {
            Ok(Response::Error { message, .. }) => {
                self.error = Some(message);
                None
            }
            Ok(r) => Some(r),
            Err(_) => {
                self.conn = Conn::Failed(Key::SetDisconnected);
                None
            }
        }
    }

    fn refresh(&mut self) {
        if let Some(Response::Config { config }) = self.call(Request::GetConfig) {
            self.name_input = config.device_name.clone();
            self.saved = config.clone();
            self.config = config;
        }
        if let Some(Response::Status { status }) = self.call(Request::GetStatus) {
            self.status = Some(status);
        }
        if let Some(Response::Gpus { list }) = self.call(Request::ListGpus) {
            self.gpus = Some(list);
        }
        if let Some(Response::AudioDevices { devices }) = self.call(Request::ListAudioDevices) {
            self.audio = devices;
        }
        if let Some(Response::TrustedDevices { devices }) = self.call(Request::TrustedDevices) {
            self.trusted = devices;
        }
    }

    /// Settings apply immediately (no Save button): push on every change.
    fn push_config(&mut self) {
        if self.config == self.saved {
            return;
        }
        let cfg = self.config.clone();
        if let Some(Response::Config { config }) = self.call(Request::SetConfig { config: cfg }) {
            self.saved = config.clone();
            self.config = config;
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Status(s) => self.status = Some(s),
                Event::Disconnected => {
                    // The main process is gone: the window follows it (§8.2).
                    self.conn = Conn::Failed(Key::SetDisconnected);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn ui_general(&mut self, ui: &mut egui::Ui, l: Lang) {
        egui::Grid::new("general")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                ui.label(l.tr(Key::SetDeviceName));
                ui.vertical(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.name_input).char_limit(63));
                    // Enforce the 63-byte UTF-8 limit (§4.1).
                    while self.name_input.len() > 63 {
                        self.name_input.pop();
                    }
                    if r.lost_focus() {
                        if self.name_input.trim().is_empty() {
                            self.config.device_name.clear();
                            self.name_error = false;
                        } else {
                            match validate_device_name(&self.name_input) {
                                Ok(n) => {
                                    self.config.device_name = n;
                                    self.name_error = false;
                                }
                                Err(_) => self.name_error = true,
                            }
                        }
                    }
                    if self.name_error {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            l.tr(Key::SetDeviceNameInvalid),
                        );
                    }
                });
                ui.end_row();

                ui.label(l.tr(Key::SetLanguage));
                egui::ComboBox::from_id_salt("lang")
                    .selected_text(match self.config.language {
                        LangPref::System => l.tr(Key::SetLangSystem),
                        LangPref::ZhCn => "简体中文",
                        LangPref::EnUs => "English",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.config.language,
                            LangPref::System,
                            l.tr(Key::SetLangSystem),
                        );
                        ui.selectable_value(&mut self.config.language, LangPref::ZhCn, "简体中文");
                        ui.selectable_value(&mut self.config.language, LangPref::EnUs, "English");
                    });
                ui.end_row();

                ui.label(l.tr(Key::SetAutostart));
                ui.checkbox(&mut self.config.autostart, "");
                ui.end_row();
            });
        ui.separator();
        let pending = self.status.as_ref().is_some_and(|s| s.refreshing_discovery);
        let label = if pending {
            Key::RefreshingDiscovery
        } else {
            Key::RefreshDiscovery
        };
        if ui
            .add_enabled(!pending, egui::Button::new(l.tr(label)))
            .clicked()
        {
            self.error = None;
            self.call(Request::RefreshDiscovery);
        }
    }

    fn ui_security(&mut self, ui: &mut egui::Ui, l: Lang) {
        ui.checkbox(&mut self.config.require_pin, l.tr(Key::SetRequirePin));
        let mut allow = self.config.allow_public_network;
        if ui.checkbox(&mut allow, l.tr(Key::SetAllowPublic)).changed() {
            if allow {
                self.confirm_public = true;
            } else if self
                .call(Request::AllowPublicNetwork { allow: false })
                .is_some()
            {
                self.refresh();
            }
        }
        ui.separator();
        ui.heading(l.tr(Key::SetTrusted));
        if self.trusted.is_empty() {
            ui.label(l.tr(Key::SetNoTrusted));
        }
        let mut remove = None;
        for d in &self.trusted {
            ui.horizontal(|ui| {
                ui.label(format!("{}  ·  {}", d.name, d.paired_at));
                if ui.button(l.tr(Key::SetRemove)).clicked() {
                    remove = Some(d.pairing_id.clone());
                }
            });
        }
        if let Some(id) = remove {
            if let Some(Response::TrustedDevices { devices }) =
                self.call(Request::RemoveTrustedDevice { pairing_id: id })
            {
                self.trusted = devices;
            }
        }
    }

    fn ui_video(&mut self, ui: &mut egui::Ui, l: Lang) {
        let gpus = self.gpus.clone().unwrap_or(GpuList {
            gpus: vec![],
            hevc_extension: false,
            cpu_only: true,
        });
        let hevc_possible =
            !gpus.cpu_only && gpus.hevc_extension && gpus.gpus.iter().any(|g| g.hevc);
        egui::Grid::new("video")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                ui.label(l.tr(Key::SetQuality));
                egui::ComboBox::from_id_salt("quality")
                    .selected_text(quality_label(self.config.quality, l))
                    .show_ui(ui, |ui| {
                        for q in [
                            QualityCap::Auto,
                            QualityCap::P1080,
                            QualityCap::P1440,
                            QualityCap::P2160,
                        ] {
                            let enabled =
                                hevc_possible || matches!(q, QualityCap::Auto | QualityCap::P1080);
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.selectable_value(
                                    &mut self.config.quality,
                                    q,
                                    quality_label(q, l),
                                );
                            });
                        }
                    });
                ui.end_row();

                ui.label(l.tr(Key::SetFps));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.config.fps, 60, "60");
                    ui.radio_value(&mut self.config.fps, 30, "30");
                });
                ui.end_row();

                ui.label(l.tr(Key::SetCodec));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.config.codec, CodecPref::Auto, l.tr(Key::SetAuto));
                    ui.radio_value(
                        &mut self.config.codec,
                        CodecPref::H264Only,
                        l.tr(Key::SetCodecH264Only),
                    );
                });
                ui.end_row();

                ui.label(l.tr(Key::SetDecodeGpu));
                let current = match &self.config.decode_gpu {
                    DecodeGpu::Auto => l.tr(Key::SetAuto).to_owned(),
                    DecodeGpu::Specific(id) => gpus
                        .gpus
                        .iter()
                        .find(|g| g.id == *id)
                        .map(|g| g.name.clone())
                        .unwrap_or_else(|| format!("{:04X}:{:04X}", id.vendor_id, id.device_id)),
                };
                ui.add_enabled_ui(!gpus.cpu_only, |ui| {
                    egui::ComboBox::from_id_salt("gpu")
                        .selected_text(if gpus.cpu_only {
                            l.tr(Key::SetCpuDecode).to_owned()
                        } else {
                            current
                        })
                        .width(320.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.config.decode_gpu,
                                DecodeGpu::Auto,
                                l.tr(Key::SetAuto),
                            );
                            for g in &gpus.gpus {
                                let caps = format!(
                                    "{} — H.264 {} / H.265 {}{}",
                                    g.name,
                                    if g.h264 { "✓" } else { "✗" },
                                    if g.hevc { "✓" } else { "✗" },
                                    if g.hevc && g.hevc_max.0 >= 3840 {
                                        " 4K"
                                    } else {
                                        ""
                                    }
                                );
                                ui.selectable_value(
                                    &mut self.config.decode_gpu,
                                    DecodeGpu::Specific(g.id),
                                    caps,
                                );
                            }
                        });
                });
                ui.end_row();
            });
        ui.label(
            egui::RichText::new(l.tr(Key::SetDecodeGpuNote))
                .small()
                .weak(),
        );
        ui.separator();
        ui.label(l.tr(Key::SetHwCaps));
        for g in &gpus.gpus {
            ui.label(format!(
                "• {}: H.264 {}x{}, H.265 {}",
                g.name,
                g.h264_max.0,
                g.h264_max.1,
                if g.hevc {
                    format!("{}x{}", g.hevc_max.0, g.hevc_max.1)
                } else {
                    "—".into()
                }
            ));
        }
        if !gpus.hevc_extension {
            ui.label("• HEVC Video Extensions: ✗");
        }
    }

    fn ui_audio(&mut self, ui: &mut egui::Ui, l: Lang) {
        egui::Grid::new("audio")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                ui.label(l.tr(Key::SetAudioDevice));
                let current = match &self.config.audio_output {
                    AudioOutput::FollowSystem => l.tr(Key::TrayFollowSystem).to_owned(),
                    AudioOutput::Device(id) => self
                        .audio
                        .iter()
                        .find(|d| &d.id == id)
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| id.clone()),
                };
                egui::ComboBox::from_id_salt("audio")
                    .selected_text(current)
                    .width(320.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.config.audio_output,
                            AudioOutput::FollowSystem,
                            l.tr(Key::TrayFollowSystem),
                        );
                        for d in &self.audio {
                            ui.selectable_value(
                                &mut self.config.audio_output,
                                AudioOutput::Device(d.id.clone()),
                                &d.name,
                            );
                        }
                    });
                ui.end_row();

                ui.label(l.tr(Key::SetLatency));
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.config.latency,
                        LatencyMode::Low,
                        l.tr(Key::SetLatencyLow),
                    );
                    ui.radio_value(
                        &mut self.config.latency,
                        LatencyMode::SyncFirst,
                        l.tr(Key::SetLatencySync),
                    );
                });
                ui.end_row();
            });
    }

    fn ui_window(&mut self, ui: &mut egui::Ui, l: Lang) {
        ui.checkbox(
            &mut self.config.auto_fullscreen,
            l.tr(Key::SetAutoFullscreen),
        );
        ui.checkbox(&mut self.config.always_on_top, l.tr(Key::SetOnTop));
    }

    fn ui_about(&mut self, ui: &mut egui::Ui, l: Lang) {
        let Some(st) = self.status.clone() else {
            return;
        };
        egui::Grid::new("about")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label(l.tr(Key::SetVersion));
                ui.label(&st.version);
                ui.end_row();
                ui.label(l.tr(Key::SetInstallKind));
                ui.label(l.tr(match st.install_kind {
                    InstallKind::Installed => Key::SetInstalled,
                    InstallKind::Portable => Key::SetPortable,
                }));
                ui.end_row();
                ui.label(l.tr(Key::SetPorts));
                let p = st.ports;
                ui.label(format!(
                    "TCP {} / {} / {}, UDP {} / {} / {}",
                    p.control, p.video, p.event, p.timing, p.audio_data, p.audio_control
                ));
                ui.end_row();
                ui.label(l.tr(Key::SetFirewall));
                ui.horizontal(|ui| {
                    ui.label(l.tr(if st.firewall_ok {
                        Key::SetFirewallOk
                    } else {
                        Key::SetFirewallMissing
                    }));
                    if !st.firewall_ok && ui.button(l.tr(Key::SetFix)).clicked() {
                        self.call(Request::FixFirewall);
                    }
                });
                ui.end_row();
            });
        if ui.button(l.tr(Key::SetOpenLogs)).clicked() {
            open_path(&st.log_dir);
        }
        if st.install_kind == InstallKind::Portable {
            ui.separator();
            if ui.button(l.tr(Key::SetCleanup)).clicked() {
                self.call(Request::Cleanup { purge: false });
            }
        }
    }
}

fn open_path(p: &str) {
    #[cfg(windows)]
    win_platform::shell::open(p);
    #[cfg(not(windows))]
    let _ = p;
}

fn quality_label(q: QualityCap, l: Lang) -> &'static str {
    match q {
        QualityCap::Auto => l.tr(Key::SetAuto),
        QualityCap::P1080 => "1080p",
        QualityCap::P1440 => "1440p",
        QualityCap::P2160 => "4K",
    }
}

impl eframe::App for SettingsApp {
    // `logic` also runs while the window is minimised or hidden (eframe 0.37),
    // so the window still closes when the main process goes away (§8.2).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let l = self.lang();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
            l.tr(Key::SettingsTitle).into(),
        ));

        if let Conn::Failed(key) = &self.conn {
            let key = *key;
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.heading(l.tr(key)));
            });
            return;
        }

        // Public network banner (§4.2).
        let public = self
            .status
            .as_ref()
            .is_some_and(|s| s.network == NetworkCategory::Public)
            && !self.config.allow_public_network;
        if public {
            egui::Panel::top("banner").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(ui.visuals().warn_fg_color, l.tr(Key::SetPublicBanner));
                    if ui.button(l.tr(Key::SetOpenNetwork)).clicked() {
                        open_path("ms-settings:network");
                    }
                    if ui.button(l.tr(Key::SetUsePublicAnyway)).clicked() {
                        self.confirm_public = true;
                    }
                });
            });
        }

        egui::Panel::left("tabs")
            .resizable(false)
            .exact_size(120.0)
            .show(ui, |ui| {
                for (t, k) in [
                    (Tab::General, Key::TabGeneral),
                    (Tab::Security, Key::TabSecurity),
                    (Tab::Video, Key::TabVideo),
                    (Tab::Audio, Key::TabAudio),
                    (Tab::Window, Key::TabWindow),
                    (Tab::About, Key::TabAbout),
                ] {
                    ui.selectable_value(&mut self.tab, t, l.tr(k));
                }
            });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::General => self.ui_general(ui, l),
                Tab::Security => self.ui_security(ui, l),
                Tab::Video => self.ui_video(ui, l),
                Tab::Audio => self.ui_audio(ui, l),
                Tab::Window => self.ui_window(ui, l),
                Tab::About => self.ui_about(ui, l),
            });
            if let Some(e) = &self.error {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        });

        if self.confirm_public {
            egui::Window::new(l.tr(Key::SetAllowPublic))
                .collapsible(false)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.label(l.tr(Key::SetPublicConfirm));
                    ui.horizontal(|ui| {
                        if ui.button(l.tr(Key::Yes)).clicked() {
                            self.confirm_public = false;
                            if self
                                .call(Request::AllowPublicNetwork { allow: true })
                                .is_some()
                            {
                                self.refresh();
                            }
                        }
                        if ui.button(l.tr(Key::No)).clicked() {
                            self.confirm_public = false;
                        }
                    });
                });
        }

        self.push_config();
    }
}
