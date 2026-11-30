//! Media Foundation H.264 / H.265 decoder (§5.2).
//!
//! Hardware mode: the MFT is bound to the shared D3D11 device through
//! `IMFDXGIDeviceManager`; output samples are NV12/P010 textures that never
//! leave video memory. CPU mode (§5.2.2): no device manager, NV12 in system
//! memory, uploaded by the renderer.
//!
//! The synchronous MFT model is used: input is pushed when a frame arrives and
//! all available output drained right away, so nothing waits or polls.

use crate::{MediaError, Result};
use ism_common::status::VideoCodec;
use std::mem::ManuallyDrop;
use std::sync::Once;
use windows::core::{Interface, GUID};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};

static MF_STARTUP: Once = Once::new();

fn ensure_mf() {
    MF_STARTUP.call_once(|| unsafe {
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
            tracing::error!(error = %e, "MFStartup failed");
        }
    });
}

/// A decoded picture.
pub enum DecodedFrame {
    /// Texture (often a texture array) + array slice, in video memory.
    /// `sample` keeps the decoder from reusing the slice until presented.
    Gpu {
        texture: ID3D11Texture2D,
        index: u32,
        /// Frame size in effect when this frame was output. A resolution
        /// change can flush old-size frames and switch the output type within
        /// one `decode` call, so the size must travel with the frame.
        width: u32,
        height: u32,
        sample: IMFSample,
    },
    /// NV12 in system memory (CPU decoding).
    Cpu {
        data: Vec<u8>,
        stride: u32,
        width: u32,
        height: u32,
    },
}

pub struct Decoder {
    mft: IMFTransform,
    codec: VideoCodec,
    hw: bool,
    _manager: Option<IMFDXGIDeviceManager>,
    provides_samples: bool,
    out_size: u32,
    width: u32,
    height: u32,
    /// Reused CPU-mode output sample.
    out_sample: Option<IMFSample>,
    /// Reused staging buffer for CPU-mode frames (no per-frame allocation).
    cpu_pool: Vec<Vec<u8>>,
}

// MFTs created in the MTA are free-threaded.
unsafe impl Send for Decoder {}

fn subtype(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::H265 => MFVideoFormat_HEVC,
    }
}

fn create_mft(codec: VideoCodec) -> Result<IMFTransform> {
    unsafe {
        if codec == VideoCodec::H264 {
            return Ok(CoCreateInstance(
                &CLSID_MSH264DecoderMFT,
                None,
                CLSCTX_INPROC_SERVER,
            )?);
        }
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype(codec),
        };
        let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            None,
            &mut acts,
            &mut count,
        )?;
        let mut result = Err(MediaError::Unsupported(
            "no HEVC decoder MFT (HEVC Video Extensions missing)",
        ));
        for i in 0..count as usize {
            let a = std::ptr::read(acts.add(i));
            if result.is_err() {
                if let Some(a) = a {
                    if let Ok(t) = a.ActivateObject::<IMFTransform>() {
                        result = Ok(t);
                    }
                }
            }
        }
        if !acts.is_null() {
            CoTaskMemFree(Some(acts as *const _));
        }
        result
    }
}

impl DecodedFrame {
    /// Size of this frame as reported by the decoder when it was output.
    pub fn size(&self) -> (u32, u32) {
        match self {
            DecodedFrame::Gpu { width, height, .. } | DecodedFrame::Cpu { width, height, .. } => {
                (*width, *height)
            }
        }
    }
}

impl Decoder {
    /// `device`: shared D3D11 device for hardware decoding, `None` for CPU.
    pub fn new(
        codec: VideoCodec,
        device: Option<&ID3D11Device>,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        ensure_mf();
        let mft = create_mft(codec)?;
        let mut manager = None;
        unsafe {
            if let Ok(attrs) = mft.GetAttributes() {
                let _ = attrs.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
                if device.is_some() {
                    let _ = attrs.SetUINT32(&MF_SA_D3D11_AWARE, 1);
                }
            }
            if let Some(dev) = device {
                let mut token = 0u32;
                let mut mgr = None;
                MFCreateDXGIDeviceManager(&mut token, &mut mgr)?;
                let mgr = mgr.ok_or(MediaError::Other("no DXGI device manager".into()))?;
                mgr.ResetDevice(dev, token)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;
                manager = Some(mgr);
            }
        }
        let mut d = Decoder {
            mft,
            codec,
            hw: device.is_some(),
            _manager: manager,
            provides_samples: false,
            out_size: 0,
            width,
            height,
            out_sample: None,
            cpu_pool: Vec::new(),
        };
        d.set_input_type(width, height)?;
        d.set_output_type()?;
        unsafe {
            d.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        Ok(d)
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub fn is_hardware(&self) -> bool {
        self.hw
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn set_input_type(&mut self, w: u32, h: u32) -> Result<()> {
        unsafe {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &subtype(self.codec))?;
            if w > 0 && h > 0 {
                t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
            }
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            self.mft.SetInputType(0, &t, 0)?;
        }
        Ok(())
    }

    /// Choose NV12 (or P010 for 10-bit HEVC) and refresh frame size / buffer info.
    fn set_output_type(&mut self) -> Result<()> {
        unsafe {
            let mut chosen = None;
            for i in 0.. {
                let t = match self.mft.GetOutputAvailableType(0, i) {
                    Ok(t) => t,
                    Err(_) => break,
                };
                let st = t.GetGUID(&MF_MT_SUBTYPE)?;
                if st == MFVideoFormat_NV12 || (st == MFVideoFormat_P010 && chosen.is_none()) {
                    let is_nv12 = st == MFVideoFormat_NV12;
                    chosen = Some(t);
                    if is_nv12 {
                        break;
                    }
                }
            }
            let t = chosen.ok_or(MediaError::Unsupported(
                "decoder offers no NV12/P010 output",
            ))?;
            self.mft.SetOutputType(0, &t, 0)?;
            if let Ok(fs) = t.GetUINT64(&MF_MT_FRAME_SIZE) {
                self.width = (fs >> 32) as u32;
                self.height = fs as u32;
            }
            let info = self.mft.GetOutputStreamInfo(0)?;
            self.provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
                != 0;
            self.out_size = info.cbSize;
            self.out_sample = None;
        }
        Ok(())
    }

    /// Discard queued data (after a codec change or before resync on IDR).
    pub fn flush(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }

    /// Feed one Annex-B access unit; `emit` is called for every decoded frame.
    pub fn decode(
        &mut self,
        annexb: &[u8],
        time_100ns: i64,
        emit: &mut dyn FnMut(DecodedFrame),
    ) -> Result<()> {
        let sample = unsafe {
            let buf = MFCreateMemoryBuffer(annexb.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(annexb.as_ptr(), ptr, annexb.len());
            buf.Unlock()?;
            buf.SetCurrentLength(annexb.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&buf)?;
            s.SetSampleTime(time_100ns)?;
            s
        };
        loop {
            match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(e) if e.code() == MF_E_NOTACCEPTING => self.drain(emit)?,
                Err(e) => return Err(e.into()),
            }
        }
        self.drain(emit)
    }

    fn drain(&mut self, emit: &mut dyn FnMut(DecodedFrame)) -> Result<()> {
        loop {
            let provided = if self.provides_samples {
                None
            } else {
                Some(self.cpu_output_sample()?)
            };
            let mut out = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(provided.clone()),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let r = unsafe { self.mft.ProcessOutput(0, &mut out, &mut status) };
            let sample = unsafe { ManuallyDrop::take(&mut out[0].pSample) };
            unsafe { drop(ManuallyDrop::take(&mut out[0].pEvents)) };
            match r {
                Ok(()) => {
                    if let Some(s) = sample {
                        self.emit_sample(&s, emit)?;
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.set_output_type()?;
                    tracing::info!(w = self.width, h = self.height, "decoder output changed");
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn cpu_output_sample(&mut self) -> Result<IMFSample> {
        if let Some(s) = &self.out_sample {
            return Ok(s.clone());
        }
        unsafe {
            let size = self.out_size.max(self.width * self.height * 3 / 2);
            let buf = MFCreateMemoryBuffer(size)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&buf)?;
            self.out_sample = Some(s.clone());
            Ok(s)
        }
    }

    fn emit_sample(&mut self, s: &IMFSample, emit: &mut dyn FnMut(DecodedFrame)) -> Result<()> {
        unsafe {
            let buf = s.GetBufferByIndex(0)?;
            if let Ok(dx) = buf.cast::<IMFDXGIBuffer>() {
                let mut tex: Option<ID3D11Texture2D> = None;
                dx.GetResource(&ID3D11Texture2D::IID, &mut tex as *mut _ as *mut *mut _)?;
                let index = dx.GetSubresourceIndex()?;
                if let Some(texture) = tex {
                    emit(DecodedFrame::Gpu {
                        texture,
                        index,
                        width: self.width,
                        height: self.height,
                        sample: s.clone(),
                    });
                }
                return Ok(());
            }
            // System memory NV12: prefer IMF2DBuffer for the real pitch.
            let (w, h) = (self.width, self.height);
            let mut data = self.cpu_pool.pop().unwrap_or_default();
            let stride;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                let mut p = std::ptr::null_mut();
                let mut pitch = 0i32;
                b2.Lock2D(&mut p, &mut pitch)?;
                stride = pitch.unsigned_abs();
                let len = stride as usize * h as usize * 3 / 2;
                data.resize(len, 0);
                std::ptr::copy_nonoverlapping(p, data.as_mut_ptr(), len);
                b2.Unlock2D()?;
            } else {
                let mut p = std::ptr::null_mut();
                let mut cur = 0u32;
                buf.Lock(&mut p, None, Some(&mut cur))?;
                stride = w;
                data.resize(cur as usize, 0);
                std::ptr::copy_nonoverlapping(p, data.as_mut_ptr(), cur as usize);
                buf.Unlock()?;
            }
            emit(DecodedFrame::Cpu {
                data,
                stride,
                width: w,
                height: h,
            });
        }
        Ok(())
    }

    /// Return a CPU frame buffer for reuse.
    pub fn recycle(&mut self, buf: Vec<u8>) {
        if self.cpu_pool.len() < 4 {
            self.cpu_pool.push(buf);
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}
