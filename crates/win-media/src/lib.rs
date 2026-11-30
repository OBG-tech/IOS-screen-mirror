//! Windows media layer (design §3.2).
//!
//! * [`pcm`] and [`select`] are platform independent (unit-tested anywhere).
//! * Everything else wraps Win32 / D3D11 / Media Foundation / WASAPI and only
//!   exists on Windows.

pub mod pcm;
pub mod select;

#[cfg(windows)]
pub mod audio_devices;
#[cfg(windows)]
pub mod audio_out;
#[cfg(windows)]
pub mod decoder;
#[cfg(windows)]
pub mod dnssd;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod renderer;
#[cfg(windows)]
mod util;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[cfg(windows)]
    #[error("win32: {0}")]
    Win(#[from] windows_core::Error),
    #[error("GPU device lost")]
    DeviceLost,
    #[error("{0}")]
    Other(String),
    #[error("not supported: {0}")]
    Unsupported(&'static str),
}

impl MediaError {
    /// True when the D3D device was removed or reset; every other error is
    /// recoverable by dropping the current frame.
    pub fn is_device_lost(&self) -> bool {
        match self {
            MediaError::DeviceLost => true,
            #[cfg(windows)]
            MediaError::Win(e) => {
                use windows::Win32::Graphics::Dxgi::{
                    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                };
                let c = e.code();
                c == DXGI_ERROR_DEVICE_REMOVED
                    || c == DXGI_ERROR_DEVICE_RESET
                    || c == DXGI_ERROR_DEVICE_HUNG
            }
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, MediaError>;
