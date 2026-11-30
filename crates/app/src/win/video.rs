//! Video pipeline (§5): video-rx (airplay) → `video-decode` thread (Media
//! Foundation) → `render` thread (D3D11 video processor + Present).
//!
//! Frames are passed in pooled buffers; decoded GPU frames stay in video
//! memory. The render thread only wakes for new frames or window events.

use super::events::{EventSender, UiEvent};
use super::util::{SendCom, SendHwnd};
use airplay::{VideoCodecConfig, VideoSink};
use crossbeam_channel::{bounded, Receiver, Sender};
use ism_common::config::LatencyMode;
use ism_common::status::VideoCodec;
use std::time::Duration;
use win_media::decoder::{DecodedFrame, Decoder};
use win_media::renderer::Renderer;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

/// Messages to the render thread.
pub enum RenderMsg {
    /// Mirror window created: start rendering into it.
    Window {
        hwnd: SendHwnd,
        width: u32,
        height: u32,
    },
    Frame {
        frame: SendCom<DecodedFrame>,
        width: u32,
        height: u32,
        local_ntp: Option<u64>,
    },
    Resize {
        width: u32,
        height: u32,
    },
    Visible(bool),
    Stop,
}

enum DecodeMsg {
    Configure(VideoCodecConfig),
    Frame {
        data: Vec<u8>,
        local_ntp: Option<u64>,
        key: bool,
    },
}

/// `VideoSink` handed to the airplay receiver.
pub struct VideoPipeline {
    tx: Sender<DecodeMsg>,
    pool: Receiver<Vec<u8>>,
}

pub struct VideoParams {
    pub session_id: u64,
    /// Shared decode/render device; `None` → CPU decoding (+ WARP renderer).
    pub device: Option<SendCom<ID3D11Device>>,
    pub render_device: SendCom<ID3D11Device>,
    pub latency: LatencyMode,
    pub events: EventSender,
}

impl VideoPipeline {
    /// Spawn decode + render threads. Returns the sink and the render sender
    /// (given to the mirror window).
    pub fn start(p: VideoParams) -> std::io::Result<(VideoPipeline, Sender<RenderMsg>)> {
        let (dec_tx, dec_rx) = bounded::<DecodeMsg>(16);
        let (pool_tx, pool_rx) = bounded::<Vec<u8>>(16);
        let (ren_tx, ren_rx) = bounded::<RenderMsg>(4);

        let events = p.events.clone();
        let id = p.session_id;
        let ren_tx2 = ren_tx.clone();
        let device = p.device;
        std::thread::Builder::new()
            .name("video-decode".into())
            .spawn(move || {
                let _com = ComMta::new();
                decode_loop(dec_rx, pool_tx, ren_tx2, device, events, id);
            })?;

        let events = p.events.clone();
        let latency = p.latency;
        let render_device = p.render_device;
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                let _com = ComMta::new();
                render_loop(ren_rx, render_device, latency, events, id);
            })?;

        Ok((
            VideoPipeline {
                tx: dec_tx,
                pool: pool_rx,
            },
            ren_tx,
        ))
    }
}

impl VideoSink for VideoPipeline {
    fn configure(&mut self, cfg: &VideoCodecConfig) {
        let _ = self.tx.send(DecodeMsg::Configure(cfg.clone()));
    }

    fn frame(&mut self, annexb: &[u8], local_ntp: Option<u64>, keyframe: bool) {
        let mut data = self.pool.try_recv().unwrap_or_default();
        data.clear();
        data.extend_from_slice(annexb);
        // Blocking send: back-pressure onto TCP rather than dropping
        // reference frames.
        let _ = self.tx.send(DecodeMsg::Frame {
            data,
            local_ntp,
            key: keyframe,
        });
    }
}

struct ComMta;
impl ComMta {
    fn new() -> Self {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }
        ComMta
    }
}
impl Drop for ComMta {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
}

fn now_ntp() -> u64 {
    airplay::timing::ntp_now()
}

fn decode_loop(
    rx: Receiver<DecodeMsg>,
    pool: Sender<Vec<u8>>,
    render: Sender<RenderMsg>,
    device: Option<SendCom<ID3D11Device>>,
    events: EventSender,
    id: u64,
) {
    let mut decoder: Option<Decoder> = None;
    let mut cfg: Option<VideoCodecConfig> = None;
    let mut params_annexb = Vec::new();
    let mut need_key = true;
    let mut scratch = Vec::with_capacity(512 * 1024);
    let mut failures = 0u32;
    let mut last_size = (0u32, 0u32);
    let base = now_ntp();

    for msg in rx {
        match msg {
            DecodeMsg::Configure(c) => {
                let codec = if c.params.is_hevc() {
                    VideoCodec::H265
                } else {
                    VideoCodec::H264
                };
                let recreate = decoder.as_ref().is_none_or(|d| d.codec() != codec);
                params_annexb = c.params.to_annexb();
                if recreate {
                    decoder =
                        match Decoder::new(codec, device.as_ref().map(|d| &d.0), c.width, c.height)
                        {
                            Ok(d) => Some(d),
                            Err(e) => {
                                tracing::error!(error = %e, ?codec, "cannot create decoder");
                                None
                            }
                        };
                }
                need_key = true;
                cfg = Some(c);
            }
            DecodeMsg::Frame {
                data,
                local_ntp,
                key,
            } => {
                let Some(dec) = decoder.as_mut() else {
                    let _ = pool.try_send(data);
                    continue;
                };
                if need_key && !key {
                    let _ = pool.try_send(data);
                    continue;
                }
                let input: &[u8] = if key {
                    // Parameter sets in-band before every IDR (decoder may
                    // have been reset, resolution may have changed).
                    scratch.clear();
                    scratch.extend_from_slice(&params_annexb);
                    scratch.extend_from_slice(&data);
                    &scratch
                } else {
                    &data
                };
                let t = local_ntp.unwrap_or(0).saturating_sub(base);
                let t100 = ((t as u128 * 10_000_000) >> 32) as i64;
                let mut out = Vec::new();
                let r = dec.decode(input, t100, &mut |f| out.push(f));
                let _ = pool.try_send(data);
                match r {
                    Ok(()) => {
                        failures = 0;
                        need_key = false;
                        let codec = dec.codec();
                        for f in out {
                            // Per-frame size: on a resolution change the
                            // decoder may flush old-size frames in the same
                            // call that switches to the new size.
                            let size = f.size();
                            if size != last_size && size.0 > 0 {
                                last_size = size;
                                events.send(UiEvent::VideoFormat {
                                    id,
                                    width: size.0,
                                    height: size.1,
                                    codec,
                                });
                            }
                            let msg = RenderMsg::Frame {
                                frame: SendCom(f),
                                width: size.0,
                                height: size.1,
                                local_ntp,
                            };
                            if render.send(msg).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        failures += 1;
                        tracing::warn!(error = %e, failures, "decode error; waiting for next IDR");
                        dec.flush();
                        need_key = true;
                        if failures >= 3 {
                            // Rebuild the decoder (§10).
                            if let Some(c) = &cfg {
                                let codec = dec.codec();
                                decoder = Decoder::new(
                                    codec,
                                    device.as_ref().map(|d| &d.0),
                                    c.width,
                                    c.height,
                                )
                                .ok();
                            }
                            failures = 0;
                        }
                    }
                }
            }
        }
    }
    let _ = render.send(RenderMsg::Stop);
}

fn render_loop(
    rx: Receiver<RenderMsg>,
    device: SendCom<ID3D11Device>,
    latency: LatencyMode,
    events: EventSender,
    id: u64,
) {
    let mut st = RenderState {
        renderer: None,
        failures: 0,
        visible: true,
        device,
        events,
        id,
    };
    // Audio target latency used to align video in sync-first mode (§7).
    let av_offset_ms: u64 = match latency {
        LatencyMode::Low => 0,
        LatencyMode::SyncFirst => 100,
    };
    while let Ok(msg) = rx.recv() {
        let RenderMsg::Frame {
            frame,
            width,
            height,
            local_ntp,
        } = msg
        else {
            if !st.handle(msg) {
                return;
            }
            continue;
        };
        let mut cur = (frame, width, height, local_ntp);
        // More than 2 frames queued → skip to the newest (§7).
        if rx.len() > 2 {
            while let Ok(m) = rx.try_recv() {
                match m {
                    RenderMsg::Frame {
                        frame,
                        width,
                        height,
                        local_ntp,
                    } => cur = (frame, width, height, local_ntp),
                    other => {
                        if !st.handle(other) {
                            return;
                        }
                    }
                }
            }
        }
        if !st.visible || st.renderer.is_none() {
            continue;
        }
        if av_offset_ms > 0 {
            if let Some(t) = cur.3 {
                let target = t.wrapping_add((av_offset_ms << 32) / 1000);
                let now = now_ntp();
                if target > now {
                    let wait_ns =
                        airplay::timing::ntp_delta_nanos((target - now) as i64).min(100_000_000);
                    std::thread::sleep(Duration::from_nanos(wait_ns as u64));
                }
            }
        }
        let r = st.renderer.as_mut().unwrap();
        match r.present(&cur.0 .0, cur.1, cur.2) {
            Ok(()) => st.failures = 0,
            Err(e) if e.is_device_lost() => {
                tracing::error!(error = %e, "present failed: device lost");
                st.events.send(UiEvent::DeviceLost { id: st.id });
                st.renderer = None;
            }
            Err(e) => {
                // A single bad frame (e.g. around a resolution change) must
                // not end the session; drop it and keep going (§10).
                st.failures += 1;
                tracing::warn!(error = %e, failures = st.failures, "present failed; frame dropped");
                if st.failures >= MAX_PRESENT_FAILURES {
                    tracing::error!("too many consecutive present failures; ending the session");
                    st.events.send(UiEvent::DeviceLost { id: st.id });
                    st.renderer = None;
                }
            }
        }
    }
}

/// Consecutive non-device-lost present failures (~0.5 s at 60 fps) before
/// the session is ended.
const MAX_PRESENT_FAILURES: u32 = 30;

struct RenderState {
    renderer: Option<Renderer>,
    failures: u32,
    visible: bool,
    device: SendCom<ID3D11Device>,
    events: EventSender,
    id: u64,
}

impl RenderState {
    /// Handle a non-frame message; returns false on Stop.
    fn handle(&mut self, msg: RenderMsg) -> bool {
        match msg {
            RenderMsg::Stop => return false,
            RenderMsg::Window {
                hwnd,
                width,
                height,
            } => match Renderer::new(&self.device.0, hwnd.hwnd(), width, height) {
                Ok(r) => {
                    self.renderer = Some(r);
                    self.failures = 0;
                }
                Err(e) => {
                    tracing::error!(error = %e, "renderer init failed");
                    self.events.send(UiEvent::DeviceLost { id: self.id });
                }
            },
            RenderMsg::Resize { width, height } => {
                if let Some(r) = self.renderer.as_mut() {
                    if let Err(e) = r.resize(width, height) {
                        tracing::warn!(error = %e, "resize failed");
                    }
                }
            }
            RenderMsg::Visible(v) => {
                self.visible = v;
                if let Some(r) = self.renderer.as_mut() {
                    r.set_occluded(!v);
                }
            }
            RenderMsg::Frame { .. } => {}
        }
        true
    }
}
