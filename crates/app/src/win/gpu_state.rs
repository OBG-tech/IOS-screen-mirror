//! Probed GPUs, decode GPU selection and the negotiated display (§5.2.1, §5.3).

use super::util::SendCom;
use airplay::info::DisplayParams;
use ism_common::config::Config;
use ism_common::status::GpuList;
use win_media::gpu::{self, Adapter};
use win_media::select::{self, Candidate, Negotiated, Selection, Wanted};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTOPRIMARY};

pub struct GpuState {
    adapters: Vec<SendCom<Adapter>>,
    pub list: GpuList,
    pub selection: Selection,
    pub negotiated: Negotiated,
}

impl GpuState {
    /// Enumerate adapters (temporary devices are released right away).
    pub fn probe(cfg: &Config, window: Option<HWND>) -> GpuState {
        let adapters = gpu::enumerate().unwrap_or_else(|e| {
            tracing::error!(error = %e, "GPU enumeration failed");
            Vec::new()
        });
        let hevc_extension = gpu::hevc_extension_installed();
        for a in &adapters {
            tracing::info!(
                name = %a.info.name,
                h264 = a.info.h264,
                hevc = a.info.hevc,
                hevc_max = ?a.info.hevc_max,
                "adapter"
            );
        }
        let list = GpuList {
            gpus: adapters.iter().map(|a| a.info.clone()).collect(),
            hevc_extension,
            cpu_only: adapters.iter().all(|a| !a.info.h264),
        };
        let mut s = GpuState {
            adapters: adapters.into_iter().map(SendCom).collect(),
            list,
            selection: Selection::Cpu,
            negotiated: select::CPU_NEGOTIATED,
        };
        s.reselect(cfg, window);
        s
    }

    /// Re-run selection for (new) settings / window position.
    pub fn reselect(&mut self, cfg: &Config, window: Option<HWND>) {
        let mon: HMONITOR =
            unsafe { MonitorFromWindow(window.unwrap_or_default(), MONITOR_DEFAULTTOPRIMARY) };
        let cands: Vec<Candidate> = self
            .adapters
            .iter()
            .map(|a| Candidate {
                info: a.0.info.clone(),
                drives_window_monitor: a.0.monitors.contains(&mon),
            })
            .collect();
        let wanted = Wanted {
            quality: cfg.quality,
            fps: cfg.fps,
            codec: cfg.codec,
            hevc_extension: self.list.hevc_extension,
        };
        self.selection = select::select(&cands, &cfg.decode_gpu, &wanted);
        self.negotiated = match &self.selection {
            Selection::Hardware { index, .. } => {
                select::negotiate(&cands[*index].info, &wanted).unwrap_or(select::CPU_NEGOTIATED)
            }
            Selection::Cpu => select::CPU_NEGOTIATED,
        };
        tracing::info!(selection = ?self.selection, negotiated = ?self.negotiated, "decode GPU selection");
    }

    pub fn display(&self) -> DisplayParams {
        DisplayParams {
            width: self.negotiated.width,
            height: self.negotiated.height,
            max_fps: self.negotiated.fps,
        }
    }

    pub fn fallback(&self) -> bool {
        matches!(self.selection, Selection::Hardware { fallback: true, .. })
    }

    pub fn is_cpu(&self) -> bool {
        self.selection == Selection::Cpu
    }

    /// Create the session device: (decode device or None for CPU, render device).
    pub fn create_session_devices(
        &self,
    ) -> Option<(Option<SendCom<ID3D11Device>>, SendCom<ID3D11Device>)> {
        if let Selection::Hardware { index, .. } = self.selection {
            match gpu::create_device(Some(&self.adapters[index].0.adapter)) {
                Ok(d) => return Some((Some(SendCom(d.clone())), SendCom(d))),
                Err(e) => {
                    tracing::error!(error = %e, "cannot create device on selected GPU; using CPU decode")
                }
            }
        }
        // CPU decode: render on any hardware adapter, else WARP (§5.2.2).
        let hw = self
            .adapters
            .iter()
            .find_map(|a| gpu::create_device(Some(&a.0.adapter)).ok());
        let dev = hw.or_else(|| gpu::create_device(None).ok())?;
        Some((None, SendCom(dev)))
    }
}
