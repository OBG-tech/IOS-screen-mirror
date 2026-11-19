//! WASAPI shared-mode, event-driven output with hot switching (§6.2, §6.3).
//!
//! One `audio-render` thread owns the IAudioClient. It waits on two events:
//! the WASAPI buffer event and a command event. Device changes, target
//! changes and volume arrive as commands; the PCM ring is read on each
//! buffer event. The system audio engine converts our fixed 44.1 kHz stereo
//! f32 to the device mix format (`AUTOCONVERTPCM`).

use crate::audio_devices::{self, DeviceEvent, DeviceWatcher};
use crate::pcm::{db_to_gain, DriftCompensator, GainRamp, PcmConsumer, CHANNELS, SAMPLE_RATE};
use crate::util::ComGuard;
use crate::Result;
use crossbeam_channel::{unbounded, Receiver, Sender};
use ism_common::config::AudioOutput;
use std::thread::JoinHandle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{
    SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, SetEvent,
    WaitForMultipleObjects, INFINITE,
};

/// What the render thread reports to the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioStatus {
    /// Playing on this endpoint. `fallback`: the chosen device is missing and
    /// the system default is used temporarily.
    Playing { device_id: String, fallback: bool },
    /// No output device available; audio is discarded (§6.3).
    NoDevice,
}

enum Cmd {
    SetTarget(AudioOutput),
    Volume(f32),
    TargetLatency(u32),
    Device(DeviceEvent),
    Shutdown,
}

/// Handle to the render thread.
pub struct AudioOutputHandle {
    tx: Sender<Cmd>,
    wake: SendHandle,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy)]
struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}

impl AudioOutputHandle {
    pub fn set_target(&self, t: AudioOutput) {
        self.send(Cmd::SetTarget(t));
    }

    pub fn set_volume_db(&self, db: f32) {
        self.send(Cmd::Volume(db));
    }

    /// Ring target level in ms (jitter + render budget, §7).
    pub fn set_target_latency(&self, ms: u32) {
        self.send(Cmd::TargetLatency(ms));
    }

    fn send(&self, c: Cmd) {
        if self.tx.send(c).is_ok() {
            unsafe {
                let _ = SetEvent(self.wake.0);
            }
        }
    }
}

impl Drop for AudioOutputHandle {
    fn drop(&mut self) {
        self.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = CloseHandle(self.wake.0);
        }
    }
}

/// Start the render thread.
pub fn spawn(
    ring: PcmConsumer,
    target: AudioOutput,
    target_latency_ms: u32,
    on_status: Box<dyn Fn(AudioStatus) + Send>,
) -> Result<AudioOutputHandle> {
    let wake = unsafe { CreateEventW(None, false, false, PCWSTR::null())? };
    let wake = SendHandle(wake);
    let (tx, rx) = unbounded();
    let dev_tx = tx.clone();
    let thread = std::thread::Builder::new()
        .name("audio-render".into())
        .spawn(move || {
            let w = wake;
            let _com = ComGuard::mta();
            let mut r = Render::new(ring, target, target_latency_ms, on_status, w.0);
            r.run(rx, dev_tx);
        })
        .map_err(|e| crate::MediaError::Other(e.to_string()))?;
    Ok(AudioOutputHandle {
        tx,
        wake,
        thread: Some(thread),
    })
}

struct Client {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    buffer_frames: u32,
}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

struct Render {
    ring: PcmConsumer,
    target: AudioOutput,
    on_status: Box<dyn Fn(AudioStatus) + Send>,
    wake: HANDLE,
    client: Option<Client>,
    gain: GainRamp,
    drift: DriftCompensator,
    target_ms: u32,
    scratch_src: Vec<f32>,
    scratch_dst: Vec<f32>,
    last_status: Option<AudioStatus>,
}

/// WASAPI buffer request (≈20 ms, §7 low-latency mode).
const BUFFER_100NS: i64 = 200_000;

fn wave_format() -> WAVEFORMATEXTENSIBLE {
    let block = (CHANNELS * 4) as u16;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * block as u32,
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

const _: () = assert!(WAVE_FORMAT_IEEE_FLOAT == 3);

impl Render {
    fn new(
        ring: PcmConsumer,
        target: AudioOutput,
        target_ms: u32,
        on_status: Box<dyn Fn(AudioStatus) + Send>,
        wake: HANDLE,
    ) -> Self {
        Render {
            ring,
            target,
            on_status,
            wake,
            client: None,
            gain: GainRamp::default(),
            drift: DriftCompensator::new(target_ms),
            target_ms,
            scratch_src: Vec::with_capacity(8192),
            scratch_dst: Vec::with_capacity(8192),
            last_status: None,
        }
    }

    fn report(&mut self, s: AudioStatus) {
        if self.last_status.as_ref() != Some(&s) {
            (self.on_status)(s.clone());
            self.last_status = Some(s);
        }
    }

    fn run(&mut self, rx: Receiver<Cmd>, dev_tx: Sender<Cmd>) {
        let mut task = 0u32;
        let mmcss =
            unsafe { AvSetMmThreadCharacteristicsW(windows::core::w!("Audio"), &mut task) }.ok();

        // Device notifications are forwarded as commands (callback thread
        // never blocks, §6.3).
        let (ev_tx, ev_rx) = unbounded::<DeviceEvent>();
        let _watcher = DeviceWatcher::new(ev_tx).ok();
        let wake = SendHandle(self.wake);
        let _fwd = std::thread::Builder::new()
            .name("device-watch".into())
            .spawn(move || {
                let w = wake;
                for e in ev_rx {
                    if dev_tx.send(Cmd::Device(e)).is_err() {
                        break;
                    }
                    unsafe {
                        let _ = SetEvent(w.0);
                    }
                }
            });

        self.reopen();
        loop {
            let handles: Vec<HANDLE> = match &self.client {
                Some(c) => vec![self.wake, c.event],
                None => vec![self.wake],
            };
            let r = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if r == WAIT_OBJECT_0 {
                let mut reopen = false;
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        Cmd::Shutdown => {
                            self.client = None;
                            if let Some(h) = mmcss {
                                unsafe {
                                    let _ = AvRevertMmThreadCharacteristics(h);
                                }
                            }
                            return;
                        }
                        Cmd::Volume(db) => self.gain.set_target(db_to_gain(db)),
                        Cmd::TargetLatency(ms) => {
                            self.target_ms = ms;
                            self.drift.set_target_ms(ms);
                        }
                        Cmd::SetTarget(t) => {
                            if t != self.target {
                                self.target = t;
                                reopen = true;
                            }
                        }
                        Cmd::Device(e) => reopen |= self.affects_current(&e),
                    }
                }
                if reopen {
                    self.reopen();
                }
            } else if self.client.is_some() {
                if let Err(e) = self.fill() {
                    tracing::warn!(error = %e, "audio render error; reopening device");
                    self.reopen();
                }
            }
        }
    }

    fn affects_current(&self, e: &DeviceEvent) -> bool {
        match (e, &self.target, &self.last_status) {
            (DeviceEvent::DefaultChanged, AudioOutput::FollowSystem, _) => true,
            // A fallback (or no device) state retries on any change.
            (_, _, Some(AudioStatus::Playing { fallback: true, .. }))
            | (_, _, Some(AudioStatus::NoDevice)) => true,
            (DeviceEvent::DefaultChanged, _, _) => false,
            (
                DeviceEvent::Removed(id) | DeviceEvent::StateChanged(id),
                _,
                Some(AudioStatus::Playing { device_id, .. }),
            ) => id == device_id || matches!(&self.target, AudioOutput::Device(t) if t == id),
            (DeviceEvent::Added(id) | DeviceEvent::StateChanged(id), AudioOutput::Device(t), _) => {
                id == t
            }
            _ => false,
        }
    }

    /// (Re)open the endpoint: stop old client, init new one, trim backlog.
    fn reopen(&mut self) {
        self.client = None;
        let Ok(en) = audio_devices::enumerator() else {
            self.report(AudioStatus::NoDevice);
            return;
        };
        let (dev, fallback) = match &self.target {
            AudioOutput::FollowSystem => (audio_devices::default_device(&en), false),
            AudioOutput::Device(id) => match audio_devices::device_by_id(&en, id) {
                Some(d) => (Some(d), false),
                None => (audio_devices::default_device(&en), true),
            },
        };
        let Some(dev) = dev else {
            self.report(AudioStatus::NoDevice);
            return;
        };
        let id = audio_devices::device_id(&dev).unwrap_or_default();
        match open_client(&dev) {
            Ok(c) => {
                self.client = Some(c);
                // Drop backlog beyond target so latency does not grow (§6.3).
                let keep = (SAMPLE_RATE as usize * self.target_ms as usize / 1000) * CHANNELS;
                self.ring.trim_to(keep);
                tracing::info!(device = %id, fallback, "audio output opened");
                self.report(AudioStatus::Playing {
                    device_id: id,
                    fallback,
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "failed to open audio device");
                self.report(AudioStatus::NoDevice);
            }
        }
    }

    fn fill(&mut self) -> Result<()> {
        let c = self.client.as_ref().unwrap();
        unsafe {
            let padding = c.client.GetCurrentPadding()?;
            let frames = c.buffer_frames.saturating_sub(padding) as usize;
            if frames == 0 {
                return Ok(());
            }
            let level = self.ring.len() / CHANNELS;
            self.drift.observe(level, frames);
            let src_frames = self.drift.source_frames_for(frames);
            self.scratch_src.resize(src_frames * CHANNELS, 0.0);
            let got = self.ring.pop(&mut self.scratch_src) / CHANNELS;
            self.scratch_src.truncate(got * CHANNELS);
            self.scratch_dst.resize(frames * CHANNELS, 0.0);
            if got == 0 {
                self.scratch_dst.fill(0.0);
            } else if got < src_frames {
                // Underrun: play what we have, pad with silence.
                let n = got * CHANNELS;
                self.scratch_dst[..n.min(frames * CHANNELS)]
                    .copy_from_slice(&self.scratch_src[..n.min(frames * CHANNELS)]);
                self.scratch_dst[n.min(frames * CHANNELS)..].fill(0.0);
            } else {
                self.drift.process(&self.scratch_src, &mut self.scratch_dst);
            }
            self.gain.apply(&mut self.scratch_dst);

            let ptr = c.render.GetBuffer(frames as u32)? as *mut f32;
            std::ptr::copy_nonoverlapping(self.scratch_dst.as_ptr(), ptr, frames * CHANNELS);
            c.render.ReleaseBuffer(frames as u32, 0)?;
        }
        Ok(())
    }
}

fn open_client(dev: &IMMDevice) -> Result<Client> {
    unsafe {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = wave_format();
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_100NS,
            0,
            &fmt.Format as *const WAVEFORMATEX,
            None,
        )?;
        let event = CreateEventW(None, false, false, PCWSTR::null())?;
        client.SetEventHandle(event)?;
        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;
        Ok(Client {
            client,
            render,
            event,
            buffer_frames,
        })
    }
}
