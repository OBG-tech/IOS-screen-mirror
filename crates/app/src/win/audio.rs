//! Audio pipeline (§6): audio-rx (airplay) → `audio-decode` thread (fdk-aac,
//! AAC-ELD → f32) → lock-free PCM ring → `audio-render` (WASAPI).

use super::events::{EventSender, UiEvent};
use aac_eld::{AacEldDecoder, AIRPLAY_ELD_ASC, CHANNELS, FRAME_SAMPLES};
use airplay::{AudioFormat, AudioSink};
use crossbeam_channel::{bounded, Receiver, Sender};
use ism_common::config::{AudioOutput, LatencyMode};
use win_media::audio_out::{self, AudioOutputHandle};
use win_media::pcm::{self, PcmProducer};

// The frame is kept inline on purpose: boxing it (clippy's suggestion) would
// cost one heap allocation per audio frame (Agents.md §3.1 rule 5).
#[allow(clippy::large_enum_variant)]
enum Msg {
    Frame { data: [u8; 1024], len: usize },
    Lost,
}

pub struct AudioPipeline {
    tx: Sender<Msg>,
}

/// Jitter-buffer target and PCM ring target for a latency mode (§7).
pub fn latency_targets(mode: LatencyMode) -> (u32, u32) {
    match mode {
        LatencyMode::Low => (40, 20),
        LatencyMode::SyncFirst => (60, 40),
    }
}

impl AudioPipeline {
    pub fn start(
        target: AudioOutput,
        latency: LatencyMode,
        events: EventSender,
    ) -> std::io::Result<(AudioPipeline, Option<AudioOutputHandle>)> {
        let (_, ring_ms) = latency_targets(latency);
        // 1 s of stereo audio is far more than any target latency.
        let (producer, consumer) = pcm::ring(pcm::SAMPLE_RATE as usize * pcm::CHANNELS);
        let ev = events.clone();
        let out = match audio_out::spawn(
            consumer,
            target,
            ring_ms,
            Box::new(move |s| ev.send(UiEvent::AudioStatus(s))),
        ) {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::error!(error = %e, "audio output unavailable");
                None
            }
        };
        let (tx, rx) = bounded::<Msg>(128);
        std::thread::Builder::new()
            .name("audio-decode".into())
            .spawn(move || decode_loop(rx, producer))?;
        Ok((AudioPipeline { tx }, out))
    }
}

impl AudioSink for AudioPipeline {
    fn format(&mut self, fmt: AudioFormat) {
        if fmt.compression != 8 {
            tracing::warn!(
                ct = fmt.compression,
                "unexpected audio compression type (expected AAC-ELD = 8)"
            );
        }
    }

    fn frame(&mut self, aac: &[u8], _rtp_timestamp: u32) {
        if aac.len() > 1024 {
            return;
        }
        let mut data = [0u8; 1024];
        data[..aac.len()].copy_from_slice(aac);
        // Never block the network thread; drop if the decoder fell behind.
        let _ = self.tx.try_send(Msg::Frame {
            data,
            len: aac.len(),
        });
    }

    fn lost(&mut self, _rtp_timestamp: u32) {
        let _ = self.tx.try_send(Msg::Lost);
    }

    fn sync(&mut self, _rtp: u32, _local_ntp: u64) {}
}

fn decode_loop(rx: Receiver<Msg>, mut out: PcmProducer) {
    let mut dec = match AacEldDecoder::new(&AIRPLAY_ELD_ASC) {
        Ok(d) => d,
        Err(e) => {
            tracing::error!(error = %e, "AAC-ELD decoder unavailable; audio disabled");
            for _ in rx {}
            return;
        }
    };
    let mut pcm_i16 = [0i16; FRAME_SAMPLES * CHANNELS * 2];
    let mut pcm_f32 = [0f32; FRAME_SAMPLES * CHANNELS * 2];
    for msg in rx {
        let n = match msg {
            Msg::Frame { data, len } => dec.decode(&data[..len], &mut pcm_i16),
            // Silence via decoder concealment (no clicks, §6.1).
            Msg::Lost => dec.conceal(&mut pcm_i16),
        };
        let n = match n {
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(error = %e, "AAC decode error");
                let n = FRAME_SAMPLES * CHANNELS;
                pcm_i16[..n].fill(0);
                n
            }
        };
        for (o, s) in pcm_f32[..n].iter_mut().zip(&pcm_i16[..n]) {
            *o = *s as f32 / 32768.0;
        }
        out.push(&pcm_f32[..n]);
    }
}
