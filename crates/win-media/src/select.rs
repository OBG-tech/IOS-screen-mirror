//! Decode GPU selection rules (§5.2.1) and negotiated quality (§5.3).
//! Pure logic over probed capabilities, so it is unit-testable anywhere.

use ism_common::config::{CodecPref, DecodeGpu, QualityCap};
use ism_common::status::{GpuInfo, VideoCodec};

/// One probed adapter plus whether it drives the mirror window's monitor.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub info: GpuInfo,
    pub drives_window_monitor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Hardware decode on `candidates[index]`. `fallback`: the user's chosen
    /// GPU was not found and automatic selection was used instead.
    Hardware { index: usize, fallback: bool },
    /// No adapter can decode H.264: CPU decoding, limited to 1080p30 (§5.2.2).
    Cpu,
}

/// What the session will negotiate with iOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Negotiated {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hevc: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Wanted {
    pub quality: QualityCap,
    pub fps: u32,
    pub codec: CodecPref,
    /// HEVC decoder MFT installed (HEVC Video Extensions).
    pub hevc_extension: bool,
}

fn fits(max: (u32, u32), want: (u32, u32)) -> bool {
    max.0 >= want.0 && max.1 >= want.1
}

/// Best quality an adapter supports under the user's caps.
pub fn negotiate(gpu: &GpuInfo, w: &Wanted) -> Option<Negotiated> {
    if !gpu.h264 {
        return None;
    }
    let cap = w.quality.max_size();
    let hevc_ok = w.codec == CodecPref::Auto && w.hevc_extension && gpu.hevc;
    let fps = if w.fps == 30 { 30 } else { 60 };
    if hevc_ok {
        // H.265 allows 1440p / 4K.
        let target = cap.unwrap_or((3840, 2160));
        let size = [(3840, 2160), (2560, 1440), (1920, 1080)]
            .into_iter()
            .find(|s| fits(target, *s) && fits(gpu.hevc_max, *s));
        if let Some((width, height)) = size {
            return Some(Negotiated {
                width,
                height,
                fps,
                hevc: true,
            });
        }
    }
    // H.264 baseline: max 1080p.
    let target = cap.unwrap_or((1920, 1080));
    let (width, height) = if fits(target, (1920, 1080)) && fits(gpu.h264_max, (1920, 1080)) {
        (1920, 1080)
    } else {
        (1280, 720)
    };
    Some(Negotiated {
        width,
        height,
        fps,
        hevc: false,
    })
}

/// CPU fallback quality (§5.2.2).
pub const CPU_NEGOTIATED: Negotiated = Negotiated {
    width: 1920,
    height: 1080,
    fps: 30,
    hevc: false,
};

/// Score used to rank adapters when none drives the window's monitor.
fn strength(n: &Negotiated) -> u64 {
    (n.width as u64 * n.height as u64) * n.fps as u64 + if n.hevc { 1 } else { 0 }
}

pub fn select(cands: &[Candidate], pref: &DecodeGpu, wanted: &Wanted) -> Selection {
    if cands.iter().all(|c| !c.info.h264) {
        return Selection::Cpu;
    }
    let mut fallback = false;
    if let DecodeGpu::Specific(id) = pref {
        if let Some(i) = cands.iter().position(|c| c.info.id == *id && c.info.h264) {
            return Selection::Hardware {
                index: i,
                fallback: false,
            };
        }
        fallback = true;
    }
    // Auto: the best quality reachable by any adapter is the bar; among
    // adapters reaching it, prefer the one driving the window's monitor.
    let neg: Vec<Option<Negotiated>> = cands.iter().map(|c| negotiate(&c.info, wanted)).collect();
    let best = neg.iter().flatten().map(strength).max().unwrap_or(0);
    let meets = |i: usize| neg[i].map_or(false, |n| strength(&n) == best);
    let idx = (0..cands.len())
        .find(|&i| meets(i) && cands[i].drives_window_monitor)
        .or_else(|| (0..cands.len()).find(|&i| meets(i)))
        .unwrap_or(0);
    Selection::Hardware {
        index: idx,
        fallback,
    }
}

pub fn codec_of(n: &Negotiated) -> VideoCodec {
    if n.hevc {
        VideoCodec::H265
    } else {
        VideoCodec::H264
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ism_common::config::GpuId;

    fn gpu(dev: u32, hevc: bool) -> GpuInfo {
        GpuInfo {
            id: GpuId {
                vendor_id: 1,
                device_id: dev,
                sub_sys_id: 0,
            },
            name: format!("gpu{dev}"),
            h264: true,
            h264_max: (4096, 2304),
            hevc,
            hevc_max: if hevc { (8192, 4320) } else { (0, 0) },
            hevc_main10: hevc,
        }
    }

    fn wanted() -> Wanted {
        Wanted {
            quality: QualityCap::Auto,
            fps: 60,
            codec: CodecPref::Auto,
            hevc_extension: true,
        }
    }

    #[test]
    fn auto_prefers_window_gpu_when_equal() {
        let c = vec![
            Candidate {
                info: gpu(1, true),
                drives_window_monitor: false,
            },
            Candidate {
                info: gpu(2, true),
                drives_window_monitor: true,
            },
        ];
        assert_eq!(
            select(&c, &DecodeGpu::Auto, &wanted()),
            Selection::Hardware {
                index: 1,
                fallback: false
            }
        );
    }

    #[test]
    fn auto_prefers_capability_over_monitor() {
        let c = vec![
            Candidate {
                info: gpu(1, true),
                drives_window_monitor: false,
            },
            Candidate {
                info: gpu(2, false),
                drives_window_monitor: true,
            },
        ];
        assert_eq!(
            select(&c, &DecodeGpu::Auto, &wanted()),
            Selection::Hardware {
                index: 0,
                fallback: false
            }
        );
        // With an H.264-only cap both qualify → window GPU wins.
        let w = Wanted {
            codec: CodecPref::H264Only,
            ..wanted()
        };
        assert_eq!(
            select(&c, &DecodeGpu::Auto, &w),
            Selection::Hardware {
                index: 1,
                fallback: false
            }
        );
    }

    #[test]
    fn specific_missing_falls_back() {
        let c = vec![Candidate {
            info: gpu(1, false),
            drives_window_monitor: true,
        }];
        let pref = DecodeGpu::Specific(GpuId {
            vendor_id: 9,
            device_id: 9,
            sub_sys_id: 9,
        });
        assert_eq!(
            select(&c, &pref, &wanted()),
            Selection::Hardware {
                index: 0,
                fallback: true
            }
        );
    }

    #[test]
    fn cpu_when_no_h264() {
        let mut g = gpu(1, false);
        g.h264 = false;
        assert_eq!(
            select(
                &[Candidate {
                    info: g,
                    drives_window_monitor: true
                }],
                &DecodeGpu::Auto,
                &wanted()
            ),
            Selection::Cpu
        );
        assert_eq!(select(&[], &DecodeGpu::Auto, &wanted()), Selection::Cpu);
    }

    #[test]
    fn negotiation_caps() {
        let n = negotiate(&gpu(1, true), &wanted()).unwrap();
        assert_eq!((n.width, n.height, n.hevc), (3840, 2160, true));
        let n = negotiate(
            &gpu(1, true),
            &Wanted {
                quality: QualityCap::P1440,
                ..wanted()
            },
        )
        .unwrap();
        assert_eq!((n.width, n.height), (2560, 1440));
        let n = negotiate(
            &gpu(1, true),
            &Wanted {
                hevc_extension: false,
                ..wanted()
            },
        )
        .unwrap();
        assert_eq!((n.width, n.height, n.hevc), (1920, 1080, false));
    }
}
