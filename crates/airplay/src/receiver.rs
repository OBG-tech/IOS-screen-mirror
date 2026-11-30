//! Platform-independent AirPlay mirroring receiver: control connections,
//! session admission (§4.6), stream threads (§3.1).
//!
//! The embedding application supplies a [`ReceiverDelegate`] for UI decisions
//! (PIN display, switch confirmation, trust store) and media sinks for decoded
//! output. Every thread here blocks on I/O; nothing polls.

use crate::audio_stream::{self, ControlPacket, JitterBuffer, Pop};
use crate::crypto::{mix_session_key, AudioCipher, VideoCipher};
use crate::fairplay::FairPlay;
use crate::info::{build_info, DisplayParams, InfoParams};
use crate::mirror_stream::{self, CodecParams, PacketKind, PacketReader};
use crate::net::{self, BindScope};
use crate::pairing::pin::{generate_pin, PairedDevice, PinLimiter, PinPairing};
use crate::pairing::{legacy_pair_setup, PairVerify, PairingError};
use crate::rtsp::{self, ParseError, Request, Response};
use crate::timing::{self, ClockSync};
use crate::DeviceIdentity;
use parking_lot::{Mutex, RwLock};
use plist::{Dictionary, Value};
use std::io::{self, BufReader, Read};
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{debug, info, warn};

/// No traffic for this long ends the session (§10).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(10);

pub const DEFAULT_CONTROL_PORT: u16 = 7000;
pub const DEFAULT_EVENT_PORT: u16 = 7001;
pub const DEFAULT_TIMING_PORT: u16 = 7002;
pub const DEFAULT_AUDIO_DATA_PORT: u16 = 7003;
pub const DEFAULT_AUDIO_CONTROL_PORT: u16 = 7004;
pub const DEFAULT_VIDEO_PORT: u16 = 7100;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ReceiverConfig {
    pub identity: DeviceIdentity,
    /// Name shown in /info (the advertised mDNS name).
    pub name: String,
    pub scope: BindScope,
    pub display: DisplayParams,
    pub hevc: bool,
    pub pin_required: bool,
    /// Audio jitter-buffer target (§7: 40 ms low latency, ~100 ms sync-first).
    pub audio_jitter_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub addr: IpAddr,
    /// Long-term Ed25519 key from pair-setup / pair-verify.
    pub public_key: Option<[u8; 32]>,
    /// `deviceID` from SETUP.
    pub device_id: Option<String>,
    pub name: String,
    pub model: String,
}

impl PeerInfo {
    fn same_device(&self, other: &PeerInfo) -> bool {
        if let (Some(a), Some(b)) = (&self.public_key, &other.public_key) {
            return a == b;
        }
        match (&self.device_id, &other.device_id) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectRequest {
    pub peer: PeerInfo,
    pub current: PeerInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Replace the current session.
    Accept,
    /// Reply busy; the iOS device reports it cannot connect.
    Busy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Teardown,
    Timeout,
    Replaced,
    /// Local request (window closed, tray "disconnect", shutdown).
    Local,
    NetworkError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoCodecConfig {
    pub params: CodecParams,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    /// Compression type from SETUP (`ct`; 8 = AAC-ELD).
    pub compression: u32,
    pub samples_per_frame: u32,
    pub sample_rate: u32,
}

/// Receives decrypted video in decode order (called on the video-rx thread).
pub trait VideoSink: Send {
    fn configure(&mut self, cfg: &VideoCodecConfig);
    /// `annexb`: one access unit with start codes. `local_ntp`: presentation
    /// time mapped to the local clock when clock sync is established.
    fn frame(&mut self, annexb: &[u8], local_ntp: Option<u64>, keyframe: bool);
}

/// Receives ordered, decrypted AAC frames (called on the audio-rx thread).
pub trait AudioSink: Send {
    fn format(&mut self, fmt: AudioFormat);
    fn frame(&mut self, aac: &[u8], rtp_timestamp: u32);
    /// A frame was lost; play silence for its duration.
    fn lost(&mut self, rtp_timestamp: u32);
    /// RTP timestamp `rtp` plays at local NTP time `local_ntp`.
    fn sync(&mut self, rtp: u32, local_ntp: u64);
}

pub struct MediaSinks {
    pub video: Box<dyn VideoSink>,
    pub audio: Box<dyn AudioSink>,
}

#[derive(Debug, Clone)]
pub struct SessionStart {
    pub id: u64,
    pub peer: PeerInfo,
}

/// Application callbacks. Called from receiver threads; must be thread-safe.
pub trait ReceiverDelegate: Send + Sync + 'static {
    fn is_trusted(&self, public_key: &[u8; 32]) -> bool;
    /// Show (`Some`) or hide (`None`) the PIN window.
    fn show_pin(&self, pin: Option<&str>, peer: &str);
    fn paired(&self, device: PairedDevice, peer_name: &str);
    /// Another device asks while a session is active. May block up to ~15 s.
    fn admit(&self, req: &ConnectRequest) -> Admission;
    fn session_started(&self, info: &SessionStart) -> MediaSinks;
    fn session_ended(&self, id: u64, reason: EndReason);
    /// iOS volume, -144 (mute) .. 0 dB. The slider itself spans -30..0 dB;
    /// -30 is the bottom of the slider and must be treated as silence.
    fn volume(&self, db: f32);
}

/// Handle to the running receiver.
pub struct Receiver {
    shared: Arc<Shared>,
    listener_thread: Option<JoinHandle<()>>,
    control_port: u16,
}

impl Receiver {
    /// Bind the control port (7000, or the next free one) and start listening.
    pub fn start(cfg: ReceiverConfig, delegate: Arc<dyn ReceiverDelegate>) -> io::Result<Receiver> {
        let (listener, port) =
            net::bind_with_fallback(DEFAULT_CONTROL_PORT, &[], |p| net::bind_tcp(cfg.scope, p))?;
        info!(port, "control port listening");
        let shared = Arc::new(Shared {
            cfg: RwLock::new(cfg),
            delegate,
            current: Mutex::new(None),
            limiter: Mutex::new(PinLimiter::default()),
            pending_pin: Mutex::new(None),
            next_id: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
            ports: Mutex::new(Ports {
                control: port,
                ..Default::default()
            }),
        });
        let s2 = shared.clone();
        let t = thread::Builder::new()
            .name("rtsp-listener".into())
            .spawn(move || listen_loop(listener, s2))?;
        Ok(Receiver {
            shared,
            listener_thread: Some(t),
            control_port: port,
        })
    }

    pub fn control_port(&self) -> u16 {
        self.control_port
    }

    /// Ports in use (stream ports are filled in once a session set them up).
    pub fn ports(&self) -> Ports {
        *self.shared.ports.lock()
    }

    /// Apply new settings; affects the next connection / session.
    pub fn update_config(&self, f: impl FnOnce(&mut ReceiverConfig)) {
        f(&mut self.shared.cfg.write());
    }

    /// End the current session, if any.
    pub fn disconnect(&self) {
        let cur = self.shared.current.lock().take();
        if let Some(cur) = cur {
            cur.ctl.stop(EndReason::Local, &*self.shared.delegate);
        }
    }

    pub fn has_session(&self) -> bool {
        self.shared.current.lock().is_some()
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if self.shared.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        self.disconnect();
        wake_listener(self.shared.cfg.read().scope, self.control_port);
        if let Some(t) = self.listener_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ports {
    pub control: u16,
    pub event: u16,
    pub timing: u16,
    pub video: u16,
    pub audio_data: u16,
    pub audio_control: u16,
}

// ---------------------------------------------------------------------------
// Shared state and session control
// ---------------------------------------------------------------------------

struct Shared {
    cfg: RwLock<ReceiverConfig>,
    delegate: Arc<dyn ReceiverDelegate>,
    current: Mutex<Option<Active>>,
    limiter: Mutex<PinLimiter>,
    /// PIN pairing in progress. Lives here, not on the connection: iOS
    /// closes the connection right after `/pair-pin-start` and sends
    /// `/pair-setup` on a new one once the user has typed the PIN.
    pending_pin: Mutex<Option<PinPairing>>,
    next_id: AtomicU64,
    stopping: AtomicBool,
    ports: Mutex<Ports>,
}

struct Active {
    id: u64,
    peer: PeerInfo,
    ctl: Arc<SessionCtl>,
}

/// Stops every thread of one session by closing / poking its sockets.
struct SessionCtl {
    id: u64,
    stopped: AtomicBool,
    ended_reported: AtomicBool,
    streams: Mutex<Vec<TcpStream>>,
    /// Local listeners to connect to (wakes `accept`).
    tcp_wake: Mutex<Vec<SocketAddr>>,
    /// Local UDP sockets to send a datagram to (wakes `recv_from`).
    udp_wake: Mutex<Vec<SocketAddr>>,
}

impl SessionCtl {
    fn new(id: u64) -> Arc<Self> {
        Arc::new(SessionCtl {
            id,
            stopped: AtomicBool::new(false),
            ended_reported: AtomicBool::new(false),
            streams: Mutex::new(Vec::new()),
            tcp_wake: Mutex::new(Vec::new()),
            udp_wake: Mutex::new(Vec::new()),
        })
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn register_stream(&self, s: &TcpStream) {
        if let Ok(c) = s.try_clone() {
            self.streams.lock().push(c);
        }
        if self.is_stopped() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn stop(&self, reason: EndReason, delegate: &dyn ReceiverDelegate) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        debug!(id = self.id, ?reason, "stopping session");
        for s in self.streams.lock().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
        for a in self.tcp_wake.lock().drain(..) {
            let _ = TcpStream::connect_timeout(&a, Duration::from_millis(200));
        }
        if let Ok(u) = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)))
        {
            for a in self.udp_wake.lock().drain(..) {
                let _ = u.send_to(&[0], a);
            }
        }
        if !self.ended_reported.swap(true, Ordering::AcqRel) {
            delegate.session_ended(self.id, reason);
        }
    }
}

fn loopback_for(scope: BindScope, port: u16) -> SocketAddr {
    match scope {
        BindScope::DualStackAny => SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
        BindScope::Addr(ip) => SocketAddr::new(ip, port),
    }
}

fn wake_listener(scope: BindScope, port: u16) {
    let _ = TcpStream::connect_timeout(&loopback_for(scope, port), Duration::from_millis(200));
}

fn end_if_current(shared: &Shared, id: u64, reason: EndReason) {
    let mut cur = shared.current.lock();
    if cur.as_ref().map(|a| a.id) == Some(id) {
        let a = cur.take().unwrap();
        drop(cur);
        a.ctl.stop(reason, &*shared.delegate);
    }
}

fn listen_loop(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let (stream, addr) = match listener.accept() {
            Ok(x) => x,
            Err(e) => {
                warn!(error = %e, "accept failed");
                if shared.stopping.load(Ordering::SeqCst) {
                    return;
                }
                continue;
            }
        };
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        let s2 = shared.clone();
        let peer = net::canonical_ip(addr.ip());
        let r = thread::Builder::new()
            .name("session-ctrl".into())
            .spawn(move || {
                let mut conn = Connection::new(s2, stream, peer);
                conn.run();
            });
        if let Err(e) = r {
            warn!(error = %e, "failed to spawn connection thread");
        }
    }
}

// ---------------------------------------------------------------------------
// Control connection
// ---------------------------------------------------------------------------

struct Connection {
    shared: Arc<Shared>,
    stream: TcpStream,
    peer_ip: IpAddr,
    peer_name: String,
    pv: PairVerify,
    fp: Option<FairPlay>,
    client_pk: Option<[u8; 32]>,
    session: Option<SessionState>,
}

struct SessionState {
    id: u64,
    ctl: Arc<SessionCtl>,
    key: [u8; 16],
    eiv: [u8; 16],
    clock: Arc<Mutex<ClockSync>>,
    video_sink: Option<Box<dyn VideoSink>>,
    audio_sink: Option<Box<dyn AudioSink>>,
    audio: Option<AudioStream>,
    ports: Ports,
}

impl SessionState {
    fn stop_audio(&mut self) {
        if let Some(stream) = self.audio.take() {
            if let Some(sink) = stream.stop() {
                self.audio_sink = Some(sink);
            }
        }
    }
}

impl Drop for SessionState {
    fn drop(&mut self) {
        self.stop_audio();
    }
}

enum Reply {
    Resp(Response),
    Close(Response),
}

impl Connection {
    fn new(shared: Arc<Shared>, stream: TcpStream, peer_ip: IpAddr) -> Self {
        Connection {
            shared,
            stream,
            peer_ip,
            peer_name: peer_ip.to_string(),
            pv: PairVerify::default(),
            fp: None,
            client_pk: None,
            session: None,
        }
    }

    fn run(&mut self) {
        info!(peer = %self.peer_ip, "control connection");
        let _ = self.stream.set_nodelay(true);
        let _ = self.stream.set_read_timeout(Some(IDLE_TIMEOUT));
        let reader_stream = match self.stream.try_clone() {
            Ok(s) => s,
            Err(_) => return,
        };
        let mut reader = BufReader::with_capacity(16 * 1024, reader_stream);
        let mut end_reason = EndReason::NetworkError;
        loop {
            let req = match rtsp::read_request(&mut reader) {
                Ok(r) => r,
                Err(ParseError::Closed) => {
                    end_reason = EndReason::Teardown;
                    break;
                }
                Err(ParseError::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    end_reason = EndReason::Timeout;
                    break;
                }
                Err(e) => {
                    debug!(error = %e, "control read failed");
                    break;
                }
            };
            debug!(method = %req.method, uri = %req.uri, len = req.body.len(), "request");
            let (resp, close) = match self.dispatch(&req) {
                Reply::Resp(r) => (r, false),
                Reply::Close(r) => (r, true),
            };
            if resp.write_to(&mut self.stream, &req).is_err() || close {
                end_reason = EndReason::Teardown;
                break;
            }
        }
        // A pending PIN stays up after this connection closes; it ends on
        // success, lockout or the 60 s timeout (§4.5).
        if let Some(s) = self.session.take() {
            end_if_current(&self.shared, s.id, end_reason);
            // Not current any more (replaced): make sure its threads stop.
            s.ctl.stop(end_reason, &*self.shared.delegate);
        }
        let _ = self.stream.shutdown(Shutdown::Both);
        info!(peer = %self.peer_ip, "control connection closed");
    }

    fn dispatch(&mut self, req: &Request) -> Reply {
        if let Some(n) = req.header("X-Apple-Client-Name") {
            self.peer_name = n.to_owned();
        }
        let r = match (req.method.as_str(), req.path()) {
            ("GET", "/info") => self.handle_info(),
            ("POST", "/pair-pin-start") => self.handle_pin_start(),
            // iOS sends the PIN (SRP) exchange to `/pair-setup-pin`; the
            // 32-byte transient pair-setup goes to `/pair-setup`.
            ("POST", "/pair-setup") | ("POST", "/pair-setup-pin") => self.handle_pair_setup(req),
            ("POST", "/pair-verify") => self.handle_pair_verify(req),
            ("POST", "/fp-setup") => self.handle_fp_setup(req),
            ("OPTIONS", _) => Response::ok().header(
                "Public",
                "SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER, ANNOUNCE",
            ),
            ("SETUP", _) => return self.handle_setup(req),
            ("RECORD", _) => Response::ok()
                .header("Audio-Latency", "11025")
                .header("Audio-Jack-Status", "connected; type=analog"),
            ("GET_PARAMETER", _) => self.handle_get_parameter(req),
            ("SET_PARAMETER", _) => self.handle_set_parameter(req),
            ("POST", "/feedback") | ("FLUSH", _) | ("POST", "/audioMode") => Response::ok(),
            ("TEARDOWN", _) => return self.handle_teardown(req),
            _ => {
                debug!(method = %req.method, uri = %req.uri, "unhandled request");
                Response::new(404)
            }
        };
        Reply::Resp(r)
    }

    fn handle_info(&self) -> Response {
        let cfg = self.shared.cfg.read();
        let body = build_info(&InfoParams {
            identity: &cfg.identity,
            name: &cfg.name,
            display: cfg.display,
            hevc: cfg.hevc,
            pin_required: cfg.pin_required,
        });
        Response::ok().body("application/x-apple-binary-plist", body)
    }

    fn limiter_key(&self) -> String {
        match &self.client_pk {
            Some(k) => hex::encode(k),
            None => self.peer_ip.to_string(),
        }
    }

    fn handle_pin_start(&mut self) -> Response {
        if self.shared.limiter.lock().is_locked(&self.limiter_key()) {
            return Response::new(403);
        }
        let mut pending = self.shared.pending_pin.lock();
        // Keep a still-valid PIN so it doesn't change while the user types.
        let reused = pending.as_ref().is_some_and(|p| !p.expired());
        if !reused {
            *pending = Some(PinPairing::new(generate_pin()));
        }
        let pin = pending
            .as_ref()
            .map(|p| p.pin().to_owned())
            .unwrap_or_default();
        drop(pending);
        info!(peer = %self.peer_ip, reused, "PIN pairing started");
        self.shared.delegate.show_pin(Some(&pin), &self.peer_name);
        Response::ok()
    }

    fn needs_pin(&self, pk: &[u8; 32]) -> bool {
        self.shared.cfg.read().pin_required && !self.shared.delegate.is_trusted(pk)
    }

    fn handle_pair_setup(&mut self, req: &Request) -> Response {
        let identity = self.shared.cfg.read().identity.clone();
        if req.body.len() == 32 {
            return match legacy_pair_setup(&identity, &req.body) {
                Ok((client, reply)) => {
                    self.client_pk = Some(client);
                    if self.needs_pin(&client) {
                        info!(peer = %self.peer_ip, "untrusted device, PIN required");
                        return Response::new(470);
                    }
                    Response::ok().body("application/octet-stream", reply)
                }
                Err(_) => Response::new(400),
            };
        }
        let key = self.limiter_key();
        let mut pending = self.shared.pending_pin.lock();
        let Some(pin) = pending.as_mut().filter(|p| !p.expired()) else {
            *pending = None;
            debug!(peer = %self.peer_ip, "pair-setup without a pending PIN");
            return Response::new(470);
        };
        match pin.handle(&identity, &req.body) {
            Ok((body, done)) => {
                if let Some(dev) = done {
                    *pending = None;
                    drop(pending);
                    info!(peer = %self.peer_ip, "PIN pairing succeeded");
                    self.shared.limiter.lock().record_success(&key);
                    self.shared.delegate.show_pin(None, &self.peer_name);
                    self.client_pk = Some(dev.public_key);
                    self.shared.delegate.paired(dev, &self.peer_name);
                }
                Response::ok().body("application/x-apple-binary-plist", body)
            }
            Err(PairingError::WrongPin) => {
                warn!(peer = %self.peer_ip, "wrong PIN");
                let mut l = self.shared.limiter.lock();
                l.record_failure(&key);
                if l.is_locked(&key) {
                    drop(l);
                    *pending = None;
                    drop(pending);
                    self.shared.delegate.show_pin(None, &self.peer_name);
                }
                Response::new(470)
            }
            Err(e) => {
                debug!(error = %e, "pin pairing failed");
                Response::new(400)
            }
        }
    }

    fn handle_pair_verify(&mut self, req: &Request) -> Response {
        let identity = self.shared.cfg.read().identity.clone();
        match self.pv.handle(&identity, &req.body) {
            Ok(body) => {
                if let Some(pk) = self.pv.client_public_key() {
                    if self.needs_pin(&pk) {
                        return Response::new(470);
                    }
                    self.client_pk = Some(pk);
                }
                Response::ok().body("application/octet-stream", body)
            }
            Err(e) => {
                warn!(error = %e, peer = %self.peer_ip, "pair-verify failed");
                Response::new(470)
            }
        }
    }

    fn handle_fp_setup(&mut self, req: &Request) -> Response {
        if self.fp.is_none() {
            match FairPlay::new() {
                Ok(fp) => self.fp = Some(fp),
                Err(e) => {
                    warn!(error = %e, "FairPlay unavailable");
                    return Response::new(500);
                }
            }
        }
        match self.fp.as_mut().unwrap().handle(&req.body) {
            Ok(body) => Response::ok().body("application/octet-stream", body),
            Err(e) => {
                warn!(error = %e, "fp-setup failed");
                Response::new(400)
            }
        }
    }

    fn handle_get_parameter(&self, req: &Request) -> Response {
        let text = String::from_utf8_lossy(&req.body);
        if text.contains("volume") {
            return Response::ok().body("text/parameters", b"volume: 0.000000\r\n".to_vec());
        }
        Response::ok()
    }

    fn handle_set_parameter(&self, req: &Request) -> Response {
        if req
            .header("Content-Type")
            .is_some_and(|c| c.starts_with("text/parameters"))
        {
            let text = String::from_utf8_lossy(&req.body);
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("volume:") {
                    if let Ok(db) = v.trim().parse::<f32>() {
                        self.shared.delegate.volume(db.clamp(-144.0, 0.0));
                    }
                }
            }
        }
        Response::ok()
    }

    fn handle_teardown(&mut self, req: &Request) -> Reply {
        // Audio-only teardown (streams=[{type:96}]) keeps the session.
        if let Some(d) = parse_plist(&req.body) {
            if let Some(streams) = d.get("streams").and_then(|v| v.as_array()) {
                let only_audio = !streams.is_empty()
                    && streams.iter().all(|s| {
                        s.as_dictionary()
                            .and_then(|d| d.get("type"))
                            .and_then(|t| t.as_unsigned_integer())
                            == Some(96)
                    });
                if only_audio {
                    if let Some(sess) = self.session.as_mut() {
                        sess.stop_audio();
                    }
                    return Reply::Resp(Response::ok());
                }
            }
        }
        if let Some(s) = self.session.take() {
            end_if_current(&self.shared, s.id, EndReason::Teardown);
            s.ctl.stop(EndReason::Teardown, &*self.shared.delegate);
        }
        Reply::Close(Response::ok().header("Connection", "close"))
    }

    // ---- SETUP ----

    fn handle_setup(&mut self, req: &Request) -> Reply {
        let Some(d) = parse_plist(&req.body) else {
            return Reply::Resp(Response::new(400));
        };
        if d.get("ekey").is_some() {
            return self.setup_session(&d);
        }
        if let Some(streams) = d.get("streams").and_then(|v| v.as_array()) {
            return Reply::Resp(self.setup_streams(streams));
        }
        Reply::Resp(Response::new(400))
    }

    fn setup_session(&mut self, d: &Dictionary) -> Reply {
        let ekey = d
            .get("ekey")
            .and_then(|v| v.as_data())
            .unwrap_or_default()
            .to_vec();
        let eiv = d.get("eiv").and_then(|v| v.as_data()).unwrap_or_default();
        let (Ok(eiv), Some(fp)) = (<[u8; 16]>::try_from(eiv), self.fp.as_mut()) else {
            return Reply::Resp(Response::new(400));
        };
        let k_fp = match fp.decrypt_ekey(&ekey) {
            Ok(k) => k,
            Err(e) => {
                warn!(error = %e, "ekey decrypt failed");
                return Reply::Resp(Response::new(400));
            }
        };
        let key = match self.pv.ecdh_secret() {
            Some(ecdh) => mix_session_key(&k_fp, &ecdh),
            None => k_fp,
        };
        let peer = PeerInfo {
            addr: self.peer_ip,
            public_key: self.client_pk,
            device_id: d
                .get("deviceID")
                .and_then(|v| v.as_string())
                .map(str::to_owned),
            name: d
                .get("name")
                .and_then(|v| v.as_string())
                .unwrap_or(&self.peer_name)
                .to_owned(),
            model: d
                .get("model")
                .and_then(|v| v.as_string())
                .unwrap_or_default()
                .to_owned(),
        };
        self.peer_name = peer.name.clone();
        let remote_timing_port = d
            .get("timingPort")
            .and_then(|v| v.as_unsigned_integer())
            .unwrap_or(0) as u16;

        // §4.6 admission.
        let current = self
            .shared
            .current
            .lock()
            .as_ref()
            .map(|a| (a.id, a.peer.clone()));
        if let Some((cur_id, cur_peer)) = current {
            let same = cur_peer.same_device(&peer);
            if !same {
                let decision = self.shared.delegate.admit(&ConnectRequest {
                    peer: peer.clone(),
                    current: cur_peer,
                });
                if decision == Admission::Busy {
                    info!(peer = %peer.name, "busy; rejecting");
                    return Reply::Close(Response::new(453));
                }
            }
            info!(old = cur_id, same, "replacing current session");
            end_if_current(&self.shared, cur_id, EndReason::Replaced);
        }

        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let ctl = SessionCtl::new(id);
        let scope = self.shared.cfg.read().scope;
        let clock = Arc::new(Mutex::new(ClockSync::default()));

        let mut ports = Ports {
            control: self.shared.ports.lock().control,
            ..Default::default()
        };
        let taken = [ports.control];
        // Event port: accept and drain (purpose is verification item §16 #5).
        let (event_listener, event_port) = match net::bind_with_fallback(
            DEFAULT_EVENT_PORT,
            &taken,
            |p| net::bind_tcp(scope, p),
        ) {
            Ok(x) => x,
            Err(_) => return Reply::Resp(Response::new(500)),
        };
        ports.event = event_port;
        let (timing_sock, timing_port) =
            match net::bind_with_fallback(DEFAULT_TIMING_PORT, &[ports.control, event_port], |p| {
                net::bind_udp(scope, p)
            }) {
                Ok(x) => x,
                Err(_) => return Reply::Resp(Response::new(500)),
            };
        ports.timing = timing_port;
        ctl.tcp_wake.lock().push(loopback_for(scope, event_port));
        ctl.udp_wake.lock().push(loopback_for(scope, timing_port));

        spawn_event_thread(event_listener, ctl.clone());
        spawn_timing_thread(
            timing_sock,
            SocketAddr::new(self.peer_ip, remote_timing_port),
            clock.clone(),
            ctl.clone(),
        );

        let start = SessionStart {
            id,
            peer: peer.clone(),
        };
        *self.shared.current.lock() = Some(Active {
            id,
            peer,
            ctl: ctl.clone(),
        });
        let sinks = self.shared.delegate.session_started(&start);
        info!(id, name = %start.peer.name, "session started");

        self.session = Some(SessionState {
            id,
            ctl,
            key,
            eiv,
            clock,
            video_sink: Some(sinks.video),
            audio_sink: Some(sinks.audio),
            audio: None,
            ports,
        });
        self.publish_ports();

        let mut r = Dictionary::new();
        r.insert(
            "eventPort".into(),
            Value::Integer((event_port as u64).into()),
        );
        r.insert(
            "timingPort".into(),
            Value::Integer((timing_port as u64).into()),
        );
        Reply::Resp(Response::ok().body("application/x-apple-binary-plist", plist_bytes(r)))
    }

    fn publish_ports(&self) {
        if let Some(s) = &self.session {
            *self.shared.ports.lock() = s.ports;
        }
    }

    fn setup_streams(&mut self, streams: &[Value]) -> Response {
        let scope = self.shared.cfg.read().scope;
        let jitter_ms = self.shared.cfg.read().audio_jitter_ms;
        let peer_ip = self.peer_ip;
        let shared = self.shared.clone();
        let Some(sess) = self.session.as_mut() else {
            return Response::new(455);
        };
        let mut out = Vec::new();
        for s in streams {
            let Some(d) = s.as_dictionary() else { continue };
            let ty = d
                .get("type")
                .and_then(|v| v.as_unsigned_integer())
                .unwrap_or(0);
            let mut taken = vec![sess.ports.control, sess.ports.event, sess.ports.timing];
            match ty {
                110 => {
                    let conn_id = d.get("streamConnectionID").map(plist_u64).unwrap_or(0);
                    let Ok((listener, port)) =
                        net::bind_with_fallback(DEFAULT_VIDEO_PORT, &taken, |p| {
                            net::bind_tcp(scope, p)
                        })
                    else {
                        return Response::new(500);
                    };
                    sess.ports.video = port;
                    sess.ctl.tcp_wake.lock().push(loopback_for(scope, port));
                    if let Some(sink) = sess.video_sink.take() {
                        spawn_video_thread(
                            listener,
                            VideoCipher::new(&sess.key, conn_id),
                            sink,
                            sess.clock.clone(),
                            sess.ctl.clone(),
                            shared.clone(),
                        );
                    }
                    let mut r = Dictionary::new();
                    r.insert("type".into(), Value::Integer(110u64.into()));
                    r.insert("dataPort".into(), Value::Integer((port as u64).into()));
                    out.push(Value::Dictionary(r));
                }
                96 => {
                    sess.stop_audio();
                    let remote_control = d
                        .get("controlPort")
                        .and_then(|v| v.as_unsigned_integer())
                        .unwrap_or(0) as u16;
                    let fmt = AudioFormat {
                        compression: d
                            .get("ct")
                            .and_then(|v| v.as_unsigned_integer())
                            .unwrap_or(8) as u32,
                        samples_per_frame: d
                            .get("spf")
                            .and_then(|v| v.as_unsigned_integer())
                            .unwrap_or(480) as u32,
                        sample_rate: audio_stream::SAMPLE_RATE,
                    };
                    let Ok((data, data_port)) =
                        net::bind_with_fallback(DEFAULT_AUDIO_DATA_PORT, &taken, |p| {
                            net::bind_udp(scope, p)
                        })
                    else {
                        return Response::new(500);
                    };
                    taken.push(data_port);
                    let Ok((control, control_port)) =
                        net::bind_with_fallback(DEFAULT_AUDIO_CONTROL_PORT, &taken, |p| {
                            net::bind_udp(scope, p)
                        })
                    else {
                        return Response::new(500);
                    };
                    sess.ports.audio_data = data_port;
                    sess.ports.audio_control = control_port;
                    sess.ctl
                        .udp_wake
                        .lock()
                        .push(loopback_for(scope, data_port));
                    sess.ctl
                        .udp_wake
                        .lock()
                        .push(loopback_for(scope, control_port));
                    let Some(mut sink) = sess.audio_sink.take() else {
                        return Response::new(500);
                    };
                    sink.format(fmt);
                    sess.audio = Some(spawn_audio_threads(
                        data,
                        control,
                        loopback_for(scope, data_port),
                        loopback_for(scope, control_port),
                        SocketAddr::new(peer_ip, remote_control),
                        AudioCipher::new(sess.key, sess.eiv),
                        sink,
                        jitter_ms,
                        sess.clock.clone(),
                        sess.ctl.clone(),
                    ));
                    let mut r = Dictionary::new();
                    r.insert("type".into(), Value::Integer(96u64.into()));
                    r.insert("dataPort".into(), Value::Integer((data_port as u64).into()));
                    r.insert(
                        "controlPort".into(),
                        Value::Integer((control_port as u64).into()),
                    );
                    out.push(Value::Dictionary(r));
                }
                other => debug!(other, "ignoring unknown stream type"),
            }
        }
        self.publish_ports();
        let mut r = Dictionary::new();
        r.insert("streams".into(), Value::Array(out));
        Response::ok().body("application/x-apple-binary-plist", plist_bytes(r))
    }
}

fn plist_u64(v: &Value) -> u64 {
    match v {
        Value::Integer(i) => i
            .as_unsigned()
            .or_else(|| i.as_signed().map(|s| s as u64))
            .unwrap_or(0),
        _ => 0,
    }
}

fn parse_plist(b: &[u8]) -> Option<Dictionary> {
    if b.is_empty() {
        return None;
    }
    Value::from_reader(std::io::Cursor::new(b))
        .ok()?
        .into_dictionary()
}

fn plist_bytes(d: Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    Value::Dictionary(d)
        .to_writer_binary(&mut out)
        .expect("vec write");
    out
}

// ---------------------------------------------------------------------------
// Stream threads
// ---------------------------------------------------------------------------

fn spawn_event_thread(listener: TcpListener, ctl: Arc<SessionCtl>) {
    let _ = thread::Builder::new().name("event".into()).spawn(move || {
        while let Ok((mut s, _)) = listener.accept() {
            if ctl.is_stopped() {
                return;
            }
            ctl.register_stream(&s);
            let mut buf = [0u8; 1024];
            while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
        }
    });
}

fn spawn_timing_thread(
    sock: UdpSocket,
    remote: SocketAddr,
    clock: Arc<Mutex<ClockSync>>,
    ctl: Arc<SessionCtl>,
) {
    let _ = thread::Builder::new().name("timing".into()).spawn(move || {
        if remote.port() == 0 {
            return;
        }
        // The receive timeout doubles as the 3 s request interval.
        let _ = sock.set_read_timeout(Some(timing::INTERVAL));
        let mut buf = [0u8; 128];
        while !ctl.is_stopped() {
            let req = timing::build_request(timing::ntp_now());
            if let Err(e) = sock.send_to(&req, remote) {
                debug!(error = %e, "timing send failed");
            }
            match sock.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if net::canonical_ip(from.ip()) != net::canonical_ip(remote.ip()) {
                        continue;
                    }
                    if let Some(r) = timing::parse_reply(&buf[..n]) {
                        clock.lock().on_reply(&r, timing::ntp_now());
                    }
                }
                Err(_) => continue,
            }
        }
    });
}

fn spawn_video_thread(
    listener: TcpListener,
    mut cipher: VideoCipher,
    mut sink: Box<dyn VideoSink>,
    clock: Arc<Mutex<ClockSync>>,
    ctl: Arc<SessionCtl>,
    shared: Arc<Shared>,
) {
    let _ = thread::Builder::new()
        .name("video-rx".into())
        .spawn(move || {
            let stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(_) => return,
            };
            drop(listener);
            if ctl.is_stopped() {
                return;
            }
            ctl.register_stream(&stream);
            let _ = stream.set_read_timeout(Some(IDLE_TIMEOUT));
            let mut reader = PacketReader::new(BufReader::with_capacity(256 * 1024, stream));
            let mut hevc = false;
            let reason = loop {
                let (h, payload) = match reader.next_packet() {
                    Ok(x) => x,
                    Err(e) => {
                        break if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) {
                            EndReason::Timeout
                        } else {
                            EndReason::NetworkError
                        };
                    }
                };
                match h.kind {
                    PacketKind::Heartbeat | PacketKind::Other(_) => {}
                    PacketKind::CodecConfig => match mirror_stream::parse_codec_payload(payload) {
                        Some(params) => {
                            hevc = params.is_hevc();
                            let cfg = VideoCodecConfig {
                                params,
                                width: h.width as u32,
                                height: h.height as u32,
                            };
                            info!(w = cfg.width, h = cfg.height, hevc, "codec config");
                            sink.configure(&cfg);
                        }
                        None => warn!(len = payload.len(), "unparsable codec packet"),
                    },
                    PacketKind::Video => {
                        cipher.decrypt(payload);
                        if !mirror_stream::avcc_to_annexb_in_place(payload) {
                            debug!("malformed NAL framing; dropping frame");
                            continue;
                        }
                        let key = if hevc {
                            mirror_stream::hevc_has_irap(payload)
                        } else {
                            mirror_stream::h264_has_idr(payload)
                        };
                        let local = clock.lock().to_local(h.ntp_timestamp);
                        sink.frame(payload, local, key);
                    }
                }
            };
            if !ctl.is_stopped() {
                info!(?reason, "video stream ended");
                end_if_current(&shared, ctl.id, reason);
                ctl.stop(reason, &*shared.delegate);
            }
        });
}

struct AudioStream {
    stopped: Arc<AtomicBool>,
    wake: [SocketAddr; 2],
    control_thread: Option<JoinHandle<()>>,
    data_thread: Option<JoinHandle<Box<dyn AudioSink>>>,
}

impl AudioStream {
    fn stop(mut self) -> Option<Box<dyn AudioSink>> {
        self.stopped.store(true, Ordering::Release);
        for a in self.wake {
            let bind = if a.is_ipv4() {
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
            } else {
                SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
            };
            if let Ok(u) = UdpSocket::bind(bind) {
                let _ = u.send_to(&[0], a);
            }
        }
        if let Some(t) = self.control_thread.take() {
            let _ = t.join();
        }
        self.data_thread.take()?.join().ok()
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_audio_threads(
    data: UdpSocket,
    control: UdpSocket,
    data_local: SocketAddr,
    control_local: SocketAddr,
    remote_control: SocketAddr,
    cipher: AudioCipher,
    mut sink: Box<dyn AudioSink>,
    jitter_ms: u32,
    clock: Arc<Mutex<ClockSync>>,
    ctl: Arc<SessionCtl>,
) -> AudioStream {
    let stopped = Arc::new(AtomicBool::new(false));
    // Control port forwarder: resend replies and sync packets are forwarded
    // to the data socket so one thread owns the jitter buffer.
    let ctl2 = ctl.clone();
    let stopped2 = stopped.clone();
    let fwd = control.try_clone();
    let control_thread = thread::Builder::new()
        .name("audio-ctrl".into())
        .spawn(move || {
            let Ok(sock) = fwd else { return };
            let mut buf = [0u8; 2048];
            while let Ok((n, _)) = sock.recv_from(&mut buf) {
                if ctl2.is_stopped() || stopped2.load(Ordering::Acquire) {
                    return;
                }
                if n >= 4 {
                    let _ = sock.send_to(&buf[..n], data_local);
                }
            }
        })
        .ok();

    let stopped3 = stopped.clone();
    let data_thread = thread::Builder::new()
        .name("audio-rx".into())
        .spawn(move || {
            let mut jb = JitterBuffer::new(jitter_ms);
            let mut buf = [0u8; 2048];
            let mut missing = Vec::with_capacity(8);
            let mut resend_seq: u16 = 0;
            while let Ok((n, _from)) = data.recv_from(&mut buf) {
                if ctl.is_stopped() || stopped3.load(Ordering::Acquire) {
                    break;
                }
                let pkt = &mut buf[..n];
                if n < 4 {
                    continue;
                }
                let rtp: &mut [u8] = match pkt[1] & 0x7F {
                    0x54 | 0x56 => match audio_stream::parse_control(pkt) {
                        Some(ControlPacket::Sync { rtp_now, ntp, .. }) => {
                            if let Some(local) = clock.lock().to_local(ntp) {
                                sink.sync(rtp_now, local);
                            }
                            continue;
                        }
                        Some(ControlPacket::Resend(_)) => &mut pkt[4..],
                        _ => continue,
                    },
                    _ => pkt,
                };
                let Some((h, _)) = audio_stream::parse_rtp(rtp) else {
                    continue;
                };
                let payload = &mut rtp[audio_stream::RTP_HEADER_LEN..];
                if payload.is_empty() {
                    continue;
                }
                cipher.decrypt(payload);
                jb.insert(h.seq, h.timestamp, payload);

                jb.missing_ranges(&mut missing);
                if remote_control.port() != 0 {
                    for &(first, count) in &missing {
                        resend_seq = resend_seq.wrapping_add(1);
                        let _ = control.send_to(
                            &audio_stream::resend_request(resend_seq, first, count),
                            remote_control,
                        );
                    }
                }
                while let Some(p) = jb.pop() {
                    match p {
                        Pop::Frame {
                            timestamp, payload, ..
                        } => sink.frame(payload, timestamp),
                        Pop::Lost { timestamp, .. } => sink.lost(timestamp),
                    }
                }
            }
            sink
        })
        .ok();
    AudioStream {
        stopped,
        wake: [data_local, control_local],
        control_thread,
        data_thread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct NullDelegate;
    impl ReceiverDelegate for NullDelegate {
        fn is_trusted(&self, _: &[u8; 32]) -> bool {
            true
        }
        fn show_pin(&self, _: Option<&str>, _: &str) {}
        fn paired(&self, _: PairedDevice, _: &str) {}
        fn admit(&self, _: &ConnectRequest) -> Admission {
            Admission::Busy
        }
        fn session_started(&self, _: &SessionStart) -> MediaSinks {
            unreachable!()
        }
        fn session_ended(&self, _: u64, _: EndReason) {}
        fn volume(&self, _: f32) {}
    }

    #[test]
    fn info_over_tcp() {
        let cfg = ReceiverConfig {
            identity: DeviceIdentity::generate(),
            name: "Test".into(),
            scope: BindScope::DualStackAny,
            display: DisplayParams {
                width: 1920,
                height: 1080,
                max_fps: 60,
            },
            hevc: false,
            pin_required: false,
            audio_jitter_ms: 40,
        };
        let rx = Receiver::start(cfg, Arc::new(NullDelegate)).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", rx.control_port())).unwrap();
        s.write_all(b"GET /info RTSP/1.0\r\nCSeq: 3\r\n\r\n")
            .unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        std::io::BufRead::read_line(&mut r, &mut line).unwrap();
        assert_eq!(line, "RTSP/1.0 200 OK\r\n");
        drop(s);
        rx.stop();
    }

    #[test]
    fn same_device_rules() {
        let base = PeerInfo {
            addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            public_key: Some([1; 32]),
            device_id: None,
            name: "a".into(),
            model: String::new(),
        };
        let mut other = base.clone();
        assert!(base.same_device(&other));
        other.public_key = Some([2; 32]);
        assert!(!base.same_device(&other));
        other.public_key = None;
        assert!(!base.same_device(&other));
    }

    struct TestAudio(std::sync::mpsc::Sender<(Vec<u8>, u32)>);

    impl AudioSink for TestAudio {
        fn format(&mut self, _: AudioFormat) {}
        fn frame(&mut self, aac: &[u8], rtp_timestamp: u32) {
            let _ = self.0.send((aac.to_vec(), rtp_timestamp));
        }
        fn lost(&mut self, _: u32) {}
        fn sync(&mut self, _: u32, _: u64) {}
    }

    fn start_test_audio(
        sink: Box<dyn AudioSink>,
        ctl: Arc<SessionCtl>,
    ) -> (AudioStream, SocketAddr) {
        let data = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let control = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let data_local = data.local_addr().unwrap();
        let control_local = control.local_addr().unwrap();
        let stream = spawn_audio_threads(
            data,
            control,
            data_local,
            control_local,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            AudioCipher::new([0; 16], [0; 16]),
            sink,
            40,
            Arc::new(Mutex::new(ClockSync::default())),
            ctl,
        );
        (stream, data_local)
    }

    fn send_audio(addr: SocketAddr, seq: u16, timestamp: u32, payload: &[u8]) {
        let mut packet = vec![0x80, 0x60];
        packet.extend_from_slice(&seq.to_be_bytes());
        packet.extend_from_slice(&timestamp.to_be_bytes());
        packet.extend_from_slice(&1u32.to_be_bytes());
        packet.extend_from_slice(payload);
        UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .send_to(&packet, addr)
            .unwrap();
    }

    #[test]
    fn audio_stream_restarts_with_same_sink() {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctl = SessionCtl::new(1);
        let (stream, addr) = start_test_audio(Box::new(TestAudio(tx.clone())), ctl.clone());
        send_audio(addr, 10, 100, b"before");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (b"before".to_vec(), 100)
        );

        let sink = stream.stop().expect("audio sink must survive teardown");
        let (stream, addr) = start_test_audio(sink, ctl);
        send_audio(addr, 900, 98_765, b"after");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (b"after".to_vec(), 98_765)
        );
        assert!(stream.stop().is_some());
    }
}
