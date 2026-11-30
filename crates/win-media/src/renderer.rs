//! D3D11 video processor + flip-model swap chain (§5.4).
//!
//! Scaling and YUV→RGB run on `ID3D11VideoProcessor` (fixed-function on many
//! GPUs). Presents only when a new frame arrives or the window is resized;
//! skips work while occluded.

use crate::decoder::DecodedFrame;
use crate::{MediaError, Result};
use std::mem::ManuallyDrop;
use windows::core::{Interface, BOOL};
use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObjectEx;

const SWAP_FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

pub struct Renderer {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    swap: IDXGISwapChain1,
    waitable: HANDLE,
    out_w: u32,
    out_h: u32,
    proc_in: (u32, u32),
    enumr: Option<ID3D11VideoProcessorEnumerator>,
    vp: Option<ID3D11VideoProcessor>,
    output_view: Option<ID3D11VideoProcessorOutputView>,
    /// Last frame's input, kept for redraw on resize.
    last: Option<(ID3D11Texture2D, u32, u32, u32)>,
    /// Dynamic NV12 texture for CPU-decoded frames.
    upload: Option<(ID3D11Texture2D, u32, u32)>,
    occluded: bool,
}

unsafe impl Send for Renderer {}

impl Renderer {
    pub fn new(device: &ID3D11Device, hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        unsafe {
            let ctx = device.GetImmediateContext()?;
            let vdev: ID3D11VideoDevice = device.cast()?;
            let vctx: ID3D11VideoContext = ctx.cast()?;
            let dxgi_dev: IDXGIDevice = device.cast()?;
            let factory: IDXGIFactory2 = dxgi_dev.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: BOOL(0),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: SWAP_FLAGS.0 as u32,
            };
            let swap = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let sc2: IDXGISwapChain2 = swap.cast()?;
            sc2.SetMaximumFrameLatency(1)?;
            let waitable = sc2.GetFrameLatencyWaitableObject();
            Ok(Renderer {
                device: device.clone(),
                ctx,
                vdev,
                vctx,
                swap,
                waitable,
                out_w: width.max(1),
                out_h: height.max(1),
                proc_in: (0, 0),
                enumr: None,
                vp: None,
                output_view: None,
                last: None,
                upload: None,
                occluded: false,
            })
        }
    }

    /// Window client area changed: resize buffers and redraw the last frame.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == (self.out_w, self.out_h) {
            return Ok(());
        }
        self.output_view = None;
        unsafe {
            self.ctx.ClearState();
            self.swap
                .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, SWAP_FLAGS)?;
        }
        self.out_w = w;
        self.out_h = h;
        // Output size changed → recreate the processor for the new output.
        self.proc_in = (0, 0);
        if let Some((tex, idx, fw, fh)) = self.last.clone() {
            self.draw(&tex, idx, fw, fh)?;
        }
        Ok(())
    }

    pub fn set_occluded(&mut self, occluded: bool) {
        self.occluded = occluded;
    }

    /// Present a decoded frame of size `w`×`h`.
    pub fn present(&mut self, frame: &DecodedFrame, w: u32, h: u32) -> Result<()> {
        match frame {
            DecodedFrame::Gpu {
                texture,
                index,
                width,
                height,
                ..
            } => {
                // Trust the size stamped on the frame, falling back to the
                // caller's, and never exceed the texture: a source rect larger
                // than the surface makes VideoProcessorBlt fail with E_INVALIDARG.
                let (fw, fh) = if *width > 0 && *height > 0 {
                    (*width, *height)
                } else {
                    (w, h)
                };
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { texture.GetDesc(&mut desc) };
                let (fw, fh) = (fw.min(desc.Width), fh.min(desc.Height));
                self.last = Some((texture.clone(), *index, fw, fh));
                self.draw(texture, *index, fw, fh)
            }
            DecodedFrame::Cpu {
                data,
                stride,
                width,
                height,
            } => {
                let tex = self.upload_nv12(data, *stride, *width, *height)?;
                self.last = Some((tex.clone(), 0, *width, *height));
                self.draw(&tex, 0, *width, *height)
            }
        }
    }

    fn upload_nv12(&mut self, data: &[u8], stride: u32, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        let w2 = w & !1;
        let h2 = h & !1;
        if self.upload.as_ref().map(|u| (u.1, u.2)) != Some((w2, h2)) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w2,
                Height: h2,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
            };
            let mut t = None;
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut t))? };
            self.upload = Some((
                t.ok_or(MediaError::Other("CreateTexture2D".into()))?,
                w2,
                h2,
            ));
        }
        let tex = self.upload.as_ref().unwrap().0.clone();
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx
                .Map(&tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            let dst = m.pData as *mut u8;
            let pitch = m.RowPitch as usize;
            let s = stride as usize;
            let rows_y = h2 as usize;
            for r in 0..rows_y {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr().add(r * s),
                    dst.add(r * pitch),
                    w2 as usize,
                );
            }
            // UV plane follows Y plane in both layouts (source height = h).
            let src_uv = s * h as usize;
            let dst_uv = pitch * rows_y;
            for r in 0..rows_y / 2 {
                let so = src_uv + r * s;
                if so + w2 as usize > data.len() {
                    break;
                }
                std::ptr::copy_nonoverlapping(
                    data.as_ptr().add(so),
                    dst.add(dst_uv + r * pitch),
                    w2 as usize,
                );
            }
            self.ctx.Unmap(&tex, 0);
        }
        Ok(tex)
    }

    fn ensure_processor(&mut self, w: u32, h: u32) -> Result<()> {
        if self.vp.is_some() && self.proc_in == (w, h) {
            return Ok(());
        }
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            InputWidth: w,
            InputHeight: h,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            OutputWidth: self.out_w,
            OutputHeight: self.out_h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        unsafe {
            let e = self.vdev.CreateVideoProcessorEnumerator(&desc)?;
            let vp = self.vdev.CreateVideoProcessor(&e, 0)?;
            // Colour: BT.709 limited range in → full range RGB out (§5.4).
            if let Ok(vc1) = self.vctx.cast::<ID3D11VideoContext1>() {
                vc1.VideoProcessorSetStreamColorSpace1(
                    &vp,
                    0,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                );
                vc1.VideoProcessorSetOutputColorSpace1(
                    &vp,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
            }
            // Disable auto-processing (noise reduction, edge enhancement, …).
            self.vctx
                .VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            self.vctx.VideoProcessorSetStreamFrameFormat(
                &vp,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            let black = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 {
                    RGBA: D3D11_VIDEO_COLOR_RGBA {
                        R: 0.0,
                        G: 0.0,
                        B: 0.0,
                        A: 1.0,
                    },
                },
            };
            self.vctx
                .VideoProcessorSetOutputBackgroundColor(&vp, false, &black);
            self.enumr = Some(e);
            self.vp = Some(vp);
        }
        self.proc_in = (w, h);
        self.output_view = None;
        Ok(())
    }

    fn output_view(&mut self) -> Result<ID3D11VideoProcessorOutputView> {
        if let Some(v) = &self.output_view {
            return Ok(v.clone());
        }
        unsafe {
            let bb: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut v = None;
            self.vdev.CreateVideoProcessorOutputView(
                &bb,
                self.enumr.as_ref().unwrap(),
                &desc,
                Some(&mut v),
            )?;
            let v = v.ok_or(MediaError::Other("CreateVideoProcessorOutputView".into()))?;
            // Flip-discard: the back buffer index rotates, but buffer 0 is
            // always the current back buffer for GetBuffer(0) in D3D11.
            Ok(v)
        }
    }

    fn draw(&mut self, tex: &ID3D11Texture2D, index: u32, w: u32, h: u32) -> Result<()> {
        if self.occluded {
            // Probe whether we became visible again without rendering.
            let hr = unsafe { self.swap.Present(0, DXGI_PRESENT_TEST) };
            if hr == DXGI_STATUS_OCCLUDED {
                return Ok(());
            }
            self.occluded = false;
        }
        self.ensure_processor(w, h)?;
        unsafe {
            WaitForSingleObjectEx(self.waitable, 100, true);
        }
        let out_view = self.output_view()?;
        let vp = self.vp.clone().unwrap();
        let enumr = self.enumr.clone().unwrap();
        unsafe {
            let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: index,
                    },
                },
            };
            let mut in_view = None;
            self.vdev
                .CreateVideoProcessorInputView(tex, &enumr, &in_desc, Some(&mut in_view))?;

            let src = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            let dst = letterbox(w, h, self.out_w, self.out_h);
            let full = RECT {
                left: 0,
                top: 0,
                right: self.out_w as i32,
                bottom: self.out_h as i32,
            };
            self.vctx
                .VideoProcessorSetStreamSourceRect(&vp, 0, true, Some(&src));
            self.vctx
                .VideoProcessorSetStreamDestRect(&vp, 0, true, Some(&dst));
            self.vctx
                .VideoProcessorSetOutputTargetRect(&vp, true, Some(&full));

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: ManuallyDrop::new(in_view),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let mut streams = [stream];
            let r = self.vctx.VideoProcessorBlt(&vp, &out_view, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            ManuallyDrop::drop(&mut streams[0].pInputSurfaceRight);
            r?;

            let hr = self.swap.Present(1, DXGI_PRESENT(0));
            if hr == DXGI_STATUS_OCCLUDED {
                self.occluded = true;
            } else if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
                return Err(MediaError::DeviceLost);
            } else {
                hr.ok()?;
            }
        }
        Ok(())
    }
}

/// Destination rectangle preserving aspect ratio, centred with black bars.
pub fn letterbox(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> RECT {
    let (sw, sh, dw, dh) = (
        src_w.max(1) as u64,
        src_h.max(1) as u64,
        dst_w as u64,
        dst_h as u64,
    );
    let (w, h) = if sw * dh > sh * dw {
        (dw, sh * dw / sw)
    } else {
        (sw * dh / sh, dh)
    };
    let x = (dw - w) / 2;
    let y = (dh - h) / 2;
    RECT {
        left: x as i32,
        top: y as i32,
        right: (x + w) as i32,
        bottom: (y + h) as i32,
    }
}
