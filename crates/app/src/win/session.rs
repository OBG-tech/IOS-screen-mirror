//! `ReceiverDelegate` implementation: trust store, PIN / switch dialogs and
//! per-session media pipelines (§4.5, §4.6).

use super::audio::AudioPipeline;
use super::events::{EventSender, UiEvent};
use super::gpu_state::GpuState;
use super::video::{RenderMsg, VideoParams, VideoPipeline};
use crate::store::Store;
use airplay::pairing::pin::PairedDevice;
use airplay::{
    Admission, AudioSink, ConnectRequest, EndReason, MediaSinks, ReceiverDelegate, VideoSink,
};
use crossbeam_channel::{bounded, Sender};
use ism_common::config::Config;
use parking_lot::{Mutex, RwLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use win_media::audio_out::AudioOutputHandle;

/// Wait slightly longer than the dialog's own 15 s timeout.
const CONFIRM_WAIT: Duration = Duration::from_secs(16);

pub struct SessionMedia {
    pub id: u64,
    pub audio: Option<AudioOutputHandle>,
    pub render: Sender<RenderMsg>,
}

/// State shared between the UI thread and receiver threads.
pub struct Shared {
    pub events: EventSender,
    pub store: Arc<Mutex<Store>>,
    pub config: RwLock<Config>,
    pub gpus: RwLock<GpuState>,
    pub media: Mutex<Option<SessionMedia>>,
    /// Last iOS volume (dB) of the current connection. iOS may send it before
    /// the audio pipeline exists, so it is replayed when the pipeline starts.
    volume_db: Mutex<Option<f32>>,
    confirm_open: AtomicBool,
}

impl Shared {
    pub fn new(
        events: EventSender,
        store: Arc<Mutex<Store>>,
        config: Config,
        gpus: GpuState,
    ) -> Arc<Shared> {
        Arc::new(Shared {
            events,
            store,
            config: RwLock::new(config),
            gpus: RwLock::new(gpus),
            media: Mutex::new(None),
            volume_db: Mutex::new(None),
            confirm_open: AtomicBool::new(false),
        })
    }
}

pub struct Delegate(pub Arc<Shared>);

/// Sinks used when the pipeline could not be built: accept and drop data so
/// the protocol keeps running.
struct NullVideo;
impl VideoSink for NullVideo {
    fn configure(&mut self, _: &airplay::VideoCodecConfig) {}
    fn frame(&mut self, _: &[u8], _: Option<u64>, _: bool) {}
}
struct NullAudio;
impl AudioSink for NullAudio {
    fn format(&mut self, _: airplay::AudioFormat) {}
    fn frame(&mut self, _: &[u8], _: u32) {}
    fn lost(&mut self, _: u32) {}
    fn sync(&mut self, _: u32, _: u64) {}
}

impl ReceiverDelegate for Delegate {
    fn is_trusted(&self, public_key: &[u8; 32]) -> bool {
        self.0.store.lock().is_trusted_key(public_key)
    }

    fn show_pin(&self, pin: Option<&str>, peer: &str) {
        self.0.events.send(UiEvent::ShowPin {
            pin: pin.map(str::to_owned),
            peer: peer.to_owned(),
        });
    }

    fn paired(&self, device: PairedDevice, peer_name: &str) {
        tracing::info!(peer = peer_name, "device paired");
        self.0.store.lock().add_trusted(&device, peer_name);
        self.0.events.send(UiEvent::Paired {
            name: peer_name.to_owned(),
        });
    }

    fn admit(&self, req: &ConnectRequest) -> Admission {
        // Only one confirmation at a time; others get "busy" (§4.6).
        if self.0.confirm_open.swap(true, Ordering::AcqRel) {
            return Admission::Busy;
        }
        let (tx, rx) = bounded(1);
        self.0.events.send(UiEvent::Confirm {
            peer: req.peer.name.clone(),
            reply: tx,
        });
        let accepted = rx.recv_timeout(CONFIRM_WAIT).unwrap_or(false);
        self.0.confirm_open.store(false, Ordering::Release);
        if accepted {
            Admission::Accept
        } else {
            Admission::Busy
        }
    }

    fn session_started(&self, info: &airplay::receiver::SessionStart) -> MediaSinks {
        let cfg = self.0.config.read().clone();
        let devices = self.0.gpus.read().create_session_devices();
        let Some((decode_dev, render_dev)) = devices else {
            tracing::error!("no D3D11 device available; session will not display");
            return MediaSinks {
                video: Box::new(NullVideo),
                audio: Box::new(NullAudio),
            };
        };
        let cpu = decode_dev.is_none();
        let (video, render): (Box<dyn VideoSink>, Option<Sender<RenderMsg>>) =
            match VideoPipeline::start(VideoParams {
                session_id: info.id,
                device: decode_dev,
                render_device: render_dev,
                latency: cfg.latency,
                events: self.0.events.clone(),
            }) {
                Ok((v, r)) => (Box::new(v), Some(r)),
                Err(e) => {
                    tracing::error!(error = %e, "video pipeline failed");
                    (Box::new(NullVideo), None)
                }
            };
        let (audio, audio_out): (Box<dyn AudioSink>, _) = match AudioPipeline::start(
            cfg.audio_output.clone(),
            cfg.latency,
            self.0.events.clone(),
        ) {
            Ok((a, h)) => (Box::new(a), h),
            Err(e) => {
                tracing::error!(error = %e, "audio pipeline failed");
                (Box::new(NullAudio), None)
            }
        };
        if let (Some(a), Some(db)) = (&audio_out, *self.0.volume_db.lock()) {
            a.set_volume_db(db);
        }
        if let Some(render) = render {
            *self.0.media.lock() = Some(SessionMedia {
                id: info.id,
                audio: audio_out,
                render: render.clone(),
            });
            self.0.events.send(UiEvent::SessionStarted {
                id: info.id,
                peer: info.peer.name.clone(),
                render,
                cpu,
            });
        }
        MediaSinks { video, audio }
    }

    fn session_ended(&self, id: u64, reason: EndReason) {
        let media = {
            let mut m = self.0.media.lock();
            if m.as_ref().map(|s| s.id) == Some(id) {
                m.take()
            } else {
                None
            }
        };
        if let Some(m) = media {
            let _ = m.render.try_send(RenderMsg::Stop);
            drop(m.audio); // joins the audio-render thread
            *self.0.volume_db.lock() = None;
        }
        self.0.events.send(UiEvent::SessionEnded { id, reason });
    }

    fn volume(&self, db: f32) {
        *self.0.volume_db.lock() = Some(db);
        if let Some(m) = self.0.media.lock().as_ref() {
            if let Some(a) = &m.audio {
                a.set_volume_db(db);
            }
        }
    }
}
