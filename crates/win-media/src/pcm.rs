//! PCM plumbing between the AAC decoder and the WASAPI render thread (§6, §7):
//! a lock-free SPSC ring, volume smoothing and clock-drift compensation.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub const CHANNELS: usize = 2;
pub const SAMPLE_RATE: u32 = 44_100;

struct Inner {
    buf: Box<[UnsafeCell<f32>]>,
    /// Total samples written / read (monotonic, wrap via mask).
    head: AtomicUsize,
    tail: AtomicUsize,
    mask: usize,
}

// SAFETY: producer only writes slots in [tail+len .. tail+cap), consumer only
// reads [tail .. head); the atomics publish ownership hand-over.
unsafe impl Sync for Inner {}
unsafe impl Send for Inner {}

/// Create a ring holding at least `min_samples` interleaved f32 samples.
pub fn ring(min_samples: usize) -> (PcmProducer, PcmConsumer) {
    let cap = min_samples.next_power_of_two().max(1024);
    let buf = (0..cap)
        .map(|_| UnsafeCell::new(0.0))
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let inner = Arc::new(Inner {
        buf,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
        mask: cap - 1,
    });
    (
        PcmProducer {
            inner: inner.clone(),
        },
        PcmConsumer { inner },
    )
}

pub struct PcmProducer {
    inner: Arc<Inner>,
}

pub struct PcmConsumer {
    inner: Arc<Inner>,
}

impl PcmProducer {
    /// Push as many samples as fit; returns how many were written.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let i = &*self.inner;
        let head = i.head.load(Ordering::Relaxed);
        let tail = i.tail.load(Ordering::Acquire);
        let free = i.buf.len() - head.wrapping_sub(tail);
        let n = samples.len().min(free);
        for (k, s) in samples[..n].iter().enumerate() {
            unsafe { *i.buf[(head + k) & i.mask].get() = *s };
        }
        i.head.store(head.wrapping_add(n), Ordering::Release);
        n
    }

    pub fn len(&self) -> usize {
        let i = &*self.inner;
        i.head
            .load(Ordering::Acquire)
            .wrapping_sub(i.tail.load(Ordering::Acquire))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl PcmConsumer {
    pub fn len(&self) -> usize {
        let i = &*self.inner;
        i.head
            .load(Ordering::Acquire)
            .wrapping_sub(i.tail.load(Ordering::Relaxed))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Pop up to `out.len()` samples; returns the count read.
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let i = &*self.inner;
        let tail = i.tail.load(Ordering::Relaxed);
        let head = i.head.load(Ordering::Acquire);
        let n = out.len().min(head.wrapping_sub(tail));
        for (k, o) in out[..n].iter_mut().enumerate() {
            *o = unsafe { *i.buf[(tail + k) & i.mask].get() };
        }
        i.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    /// Drop samples so that at most `keep` remain (after a device switch the
    /// backlog beyond the target latency is discarded, §6.3).
    pub fn trim_to(&mut self, keep: usize) {
        let keep = keep - keep % CHANNELS;
        let len = self.len();
        if len > keep {
            let drop = (len - keep) - (len - keep) % CHANNELS;
            let i = &*self.inner;
            let tail = i.tail.load(Ordering::Relaxed);
            i.tail.store(tail.wrapping_add(drop), Ordering::Release);
        }
    }
}

/// Lowest audible AirPlay volume. iOS reports its slider as -30..0 dB in
/// steps of 30/16 dB and -144 for mute; at the bottom of the slider it may
/// send -30 instead of -144, so anything at or below -30 dB is silence.
pub const AIRPLAY_MIN_DB: f32 = -30.0;

/// Convert AirPlay volume in dB (-144 = mute, -30..0 = slider) to linear gain.
pub fn db_to_gain(db: f32) -> f32 {
    if db.is_nan() || db <= AIRPLAY_MIN_DB {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// Linear gain ramp over ~20 ms to avoid zipper noise (§6.1).
#[derive(Debug, Clone)]
pub struct GainRamp {
    current: f32,
    target: f32,
    step: f32,
}

impl Default for GainRamp {
    fn default() -> Self {
        GainRamp {
            current: 1.0,
            target: 1.0,
            step: 0.0,
        }
    }
}

impl GainRamp {
    pub fn set_target(&mut self, gain: f32) {
        self.target = gain;
        let frames = (SAMPLE_RATE as f32 * 0.020).max(1.0);
        self.step = (self.target - self.current) / frames;
    }

    /// Apply to interleaved stereo samples.
    pub fn apply(&mut self, buf: &mut [f32]) {
        if self.step == 0.0 && self.current == 1.0 {
            return;
        }
        for frame in buf.as_chunks_mut::<CHANNELS>().0 {
            if self.step != 0.0 {
                self.current += self.step;
                if (self.step > 0.0 && self.current >= self.target)
                    || (self.step < 0.0 && self.current <= self.target)
                {
                    self.current = self.target;
                    self.step = 0.0;
                }
            }
            for s in frame {
                *s *= self.current;
            }
        }
    }
}

/// Fill-level based drift compensation (§7): every `window` of rendered audio
/// the average ring level is compared with the target; if it deviates by more
/// than 5 ms one frame is dropped or inserted per 480-frame block.
#[derive(Debug, Clone)]
pub struct DriftCompensator {
    target_frames: usize,
    tolerance_frames: usize,
    window_frames: usize,
    acc_level: u64,
    acc_n: u64,
    acc_frames: usize,
    /// -1 = drop a frame per block, +1 = insert, 0 = none.
    pub direction: i32,
    block_pos: usize,
}

pub const DRIFT_BLOCK: usize = 480;

impl DriftCompensator {
    pub fn new(target_ms: u32) -> Self {
        let f = |ms: u32| (SAMPLE_RATE as usize * ms as usize) / 1000;
        DriftCompensator {
            target_frames: f(target_ms),
            tolerance_frames: f(5),
            window_frames: f(500),
            acc_level: 0,
            acc_n: 0,
            acc_frames: 0,
            direction: 0,
            block_pos: 0,
        }
    }

    pub fn set_target_ms(&mut self, ms: u32) {
        *self = DriftCompensator::new(ms);
    }

    /// Record the ring level (in frames) observed before rendering `frames`.
    pub fn observe(&mut self, level_frames: usize, frames: usize) {
        self.acc_level += level_frames as u64;
        self.acc_n += 1;
        self.acc_frames += frames;
        if self.acc_frames >= self.window_frames {
            let avg = (self.acc_level / self.acc_n.max(1)) as i64;
            let diff = avg - self.target_frames as i64;
            self.direction = if diff > self.tolerance_frames as i64 {
                -1
            } else if diff < -(self.tolerance_frames as i64) {
                1
            } else if diff.abs() < (self.tolerance_frames / 4) as i64 {
                0
            } else {
                self.direction
            };
            self.acc_level = 0;
            self.acc_n = 0;
            self.acc_frames = 0;
        }
    }

    /// How many source frames to read to produce `out_frames` output frames.
    pub fn source_frames_for(&self, out_frames: usize) -> usize {
        let blocks = (self.block_pos + out_frames) / DRIFT_BLOCK;
        (out_frames as i64 - self.direction as i64 * blocks as i64).max(0) as usize
    }

    /// Stretch/shrink `src` (interleaved stereo) into `dst` by at most one
    /// frame per block, using linear interpolation at the splice point.
    pub fn process(&mut self, src: &[f32], dst: &mut [f32]) {
        let out_frames = dst.len() / CHANNELS;
        let src_frames = src.len() / CHANNELS;
        if self.direction == 0 || src_frames == out_frames || src_frames == 0 {
            let n = dst.len().min(src.len());
            dst[..n].copy_from_slice(&src[..n]);
            dst[n..].fill(0.0);
            self.block_pos = (self.block_pos + out_frames) % DRIFT_BLOCK;
            return;
        }
        let ratio = (src_frames - 1) as f32 / (out_frames.max(2) - 1) as f32;
        for f in 0..out_frames {
            let pos = f as f32 * ratio;
            let i = pos as usize;
            let frac = pos - i as f32;
            let j = (i + 1).min(src_frames - 1);
            for c in 0..CHANNELS {
                let a = src[i * CHANNELS + c];
                let b = src[j * CHANNELS + c];
                dst[f * CHANNELS + c] = a + (b - a) * frac;
            }
        }
        self.block_pos = (self.block_pos + out_frames) % DRIFT_BLOCK;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_roundtrip_and_trim() {
        let (mut p, mut c) = ring(8);
        assert_eq!(p.push(&[1.0; 2000]), 1024);
        assert_eq!(c.len(), 1024);
        c.trim_to(10);
        assert_eq!(c.len(), 10);
        let mut out = [0.0; 16];
        assert_eq!(c.pop(&mut out), 10);
        assert!(c.is_empty());
        assert_eq!(p.push(&[2.0; 4]), 4);
        assert_eq!(c.pop(&mut out), 4);
        assert_eq!(out[0], 2.0);
    }

    #[test]
    fn gain_ramp_reaches_target() {
        let mut g = GainRamp::default();
        g.set_target(0.0);
        let mut buf = vec![1.0f32; 2 * 2000];
        g.apply(&mut buf);
        assert_eq!(*buf.last().unwrap(), 0.0);
        assert!(buf[0] > 0.9);
        assert!((db_to_gain(-6.0) - 0.501).abs() < 0.01);
        assert_eq!(db_to_gain(-144.0), 0.0);
        // Bottom of the iOS slider is silence, the first step above it is not.
        assert_eq!(db_to_gain(-30.0), 0.0);
        assert!(db_to_gain(-28.125) > 0.0);
        assert_eq!(db_to_gain(f32::NAN), 0.0);
    }

    #[test]
    fn drift_direction() {
        let mut d = DriftCompensator::new(40);
        for _ in 0..100 {
            d.observe(44_100 * 60 / 1000, 480); // 60 ms buffered, target 40
        }
        assert_eq!(d.direction, -1);
        assert_eq!(d.source_frames_for(480), 481);
        let src = vec![0.5f32; 481 * 2];
        let mut dst = vec![0.0f32; 480 * 2];
        d.process(&src, &mut dst);
        assert!(dst.iter().all(|s| (*s - 0.5).abs() < 1e-6));
    }
}
