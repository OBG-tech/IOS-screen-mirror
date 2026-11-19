//! Adapter enumeration and per-adapter decode capability probing (§5.2.1).

use crate::util::from_wide;
use crate::Result;
use ism_common::config::GpuId;
use ism_common::status::GpuInfo;
use windows::core::{Interface, GUID};
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_P010};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Media::MediaFoundation::{
    MFMediaType_Video, MFTEnumEx, MFVideoFormat_HEVC, MFT_CATEGORY_VIDEO_DECODER,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
    MFT_REGISTER_TYPE_INFO,
};
use windows::Win32::System::Com::CoTaskMemFree;

/// A hardware adapter with probed capabilities.
#[derive(Clone)]
pub struct Adapter {
    pub info: GpuInfo,
    pub luid: LUID,
    pub adapter: IDXGIAdapter1,
    pub monitors: Vec<HMONITOR>,
}

const MS_BASIC_RENDER: (u32, u32) = (0x1414, 0x8c);

/// Enumerate hardware adapters (software adapters excluded) and probe them.
pub fn enumerate() -> Result<Vec<Adapter>> {
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1()? };
    let mut out = Vec::new();
    for i in 0.. {
        let adapter: IDXGIAdapter1 =
            match unsafe { factory.EnumAdapterByGpuPreference(i, DXGI_GPU_PREFERENCE_UNSPECIFIED) }
            {
                Ok(a) => a,
                Err(_) => break,
            };
        let desc = unsafe { adapter.GetDesc1()? };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (desc.VendorId, desc.DeviceId) == MS_BASIC_RENDER
        {
            continue;
        }
        let mut monitors = Vec::new();
        for j in 0.. {
            match unsafe { adapter.EnumOutputs(j) } {
                Ok(o) => {
                    if let Ok(d) = unsafe { o.GetDesc() } {
                        monitors.push(d.Monitor);
                    }
                }
                Err(_) => break,
            }
        }
        let caps = probe(&adapter).unwrap_or_default();
        out.push(Adapter {
            info: GpuInfo {
                id: GpuId {
                    vendor_id: desc.VendorId,
                    device_id: desc.DeviceId,
                    sub_sys_id: desc.SubSysId,
                },
                name: from_wide(&desc.Description),
                h264: caps.h264.is_some(),
                h264_max: caps.h264.unwrap_or((0, 0)),
                hevc: caps.hevc.is_some(),
                hevc_max: caps.hevc.unwrap_or((0, 0)),
                hevc_main10: caps.hevc_main10,
            },
            luid: desc.AdapterLuid,
            adapter,
            monitors,
        });
    }
    Ok(out)
}

#[derive(Default)]
struct Caps {
    h264: Option<(u32, u32)>,
    hevc: Option<(u32, u32)>,
    hevc_main10: bool,
}

fn probe(adapter: &IDXGIAdapter1) -> Result<Caps> {
    let dev = create_device(Some(adapter))?;
    let vd: ID3D11VideoDevice = dev.cast()?;
    let mut caps = Caps::default();
    caps.h264 = max_size(&vd, &D3D11_DECODER_PROFILE_H264_VLD_NOFGT, DXGI_FORMAT_NV12);
    caps.hevc = max_size(&vd, &D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, DXGI_FORMAT_NV12);
    caps.hevc_main10 = max_size(
        &vd,
        &D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10,
        DXGI_FORMAT_P010,
    )
    .is_some();
    Ok(caps)
    // `dev` dropped here: the temporary device is released immediately.
}

/// Largest standard size the decoder profile accepts, if supported at all.
fn max_size(vd: &ID3D11VideoDevice, profile: &GUID, fmt: DXGI_FORMAT) -> Option<(u32, u32)> {
    let supported = unsafe { vd.CheckVideoDecoderFormat(profile, fmt) }
        .map(|b| b.as_bool())
        .unwrap_or(false);
    if !supported {
        return None;
    }
    for (w, h) in [
        (4096u32, 2304u32),
        (3840, 2160),
        (2560, 1440),
        (1920, 1088),
        (1920, 1080),
        (1280, 720),
    ] {
        let desc = D3D11_VIDEO_DECODER_DESC {
            Guid: *profile,
            SampleWidth: w,
            SampleHeight: h,
            OutputFormat: fmt,
        };
        if let Ok(n) = unsafe { vd.GetVideoDecoderConfigCount(&desc) } {
            if n > 0 {
                return Some((w, h.min(if h == 1088 { 1080 } else { h })));
            }
        }
    }
    None
}

const LEVELS: [D3D_FEATURE_LEVEL; 3] = [
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_0,
];

/// Create a D3D11 device on `adapter` (or WARP when `None`) with video
/// support and multithread protection (shared by decoder and renderer, §5.2).
pub fn create_device(adapter: Option<&IDXGIAdapter1>) -> Result<ID3D11Device> {
    let mut dev = None;
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    unsafe {
        match adapter {
            Some(a) => D3D11CreateDevice(
                a,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                flags,
                Some(&LEVELS),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            )?,
            None => D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&LEVELS),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            )?,
        }
    }
    let dev =
        dev.ok_or_else(|| crate::MediaError::Other("D3D11CreateDevice returned no device".into()))?;
    if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }
    Ok(dev)
}

/// True when the system HEVC decoder MFT ("HEVC Video Extensions") exists.
pub fn hevc_extension_installed() -> bool {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_HEVC,
    };
    let mut acts = std::ptr::null_mut();
    let mut count = 0u32;
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            flags,
            Some(&input),
            None,
            &mut acts,
            &mut count,
        )
    }
    .is_ok();
    if !acts.is_null() {
        unsafe {
            for i in 0..count as usize {
                drop(std::ptr::read(acts.add(i)));
            }
            CoTaskMemFree(Some(acts as *const _));
        }
    }
    ok && count > 0
}
