//! Safe wrapper around the fdk-aac decoder for AirPlay mirror audio
//! (AAC-ELD, 44.1 kHz, stereo, 480 samples/frame, §6.1).

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AacError {
    #[error("fdk-aac was not compiled in (third_party/fdk-aac missing)")]
    Unavailable,
    #[error("failed to open decoder")]
    Open,
    #[error("invalid AudioSpecificConfig (code {0:#x})")]
    Config(i32),
    #[error("decode error (code {0:#x})")]
    Decode(i32),
}

/// AudioSpecificConfig used by AirPlay mirroring (verification item §16 #9).
pub const AIRPLAY_ELD_ASC: [u8; 4] = [0xF8, 0xE8, 0x50, 0x00];
pub const CHANNELS: usize = 2;
pub const FRAME_SAMPLES: usize = 480;

#[cfg(not(ism_no_fdk))]
mod ffi {
    use std::os::raw::{c_int, c_uchar, c_uint, c_void};

    pub type Handle = *mut c_void;
    pub const TT_MP4_RAW: c_int = 0;
    pub const AAC_DEC_OK: c_int = 0;
    pub const AAC_DEC_NOT_ENOUGH_BITS: c_int = 0x1002;
    /// Conceal (synthesize) a lost frame.
    pub const AACDEC_CONCEAL: c_uint = 1;

    extern "C" {
        pub fn aacDecoder_Open(transport: c_int, layers: c_uint) -> Handle;
        pub fn aacDecoder_ConfigRaw(
            h: Handle,
            conf: *mut *mut c_uchar,
            length: *const c_uint,
        ) -> c_int;
        pub fn aacDecoder_Fill(
            h: Handle,
            buf: *mut *mut c_uchar,
            size: *const c_uint,
            valid: *mut c_uint,
        ) -> c_int;
        pub fn aacDecoder_DecodeFrame(
            h: Handle,
            pcm: *mut i16,
            size: c_int,
            flags: c_uint,
        ) -> c_int;
        pub fn aacDecoder_Close(h: Handle);
    }
}

/// One decoder instance; not shared between threads.
pub struct AacEldDecoder {
    #[cfg(not(ism_no_fdk))]
    h: ffi::Handle,
}

unsafe impl Send for AacEldDecoder {}

impl AacEldDecoder {
    pub fn is_available() -> bool {
        cfg!(not(ism_no_fdk))
    }

    #[cfg(ism_no_fdk)]
    pub fn new(_asc: &[u8]) -> Result<Self, AacError> {
        Err(AacError::Unavailable)
    }

    #[cfg(ism_no_fdk)]
    pub fn decode(&mut self, _frame: &[u8], _out: &mut [i16]) -> Result<usize, AacError> {
        Err(AacError::Unavailable)
    }

    #[cfg(ism_no_fdk)]
    pub fn conceal(&mut self, _out: &mut [i16]) -> Result<usize, AacError> {
        Err(AacError::Unavailable)
    }

    #[cfg(not(ism_no_fdk))]
    pub fn new(asc: &[u8]) -> Result<Self, AacError> {
        unsafe {
            let h = ffi::aacDecoder_Open(ffi::TT_MP4_RAW, 1);
            if h.is_null() {
                return Err(AacError::Open);
            }
            let me = AacEldDecoder { h };
            let mut conf = asc.to_vec();
            let mut p = conf.as_mut_ptr();
            let len = conf.len() as u32;
            let rc = ffi::aacDecoder_ConfigRaw(h, &mut p, &len);
            if rc != ffi::AAC_DEC_OK {
                return Err(AacError::Config(rc));
            }
            Ok(me)
        }
    }

    /// Decode one raw AAC-ELD access unit into interleaved i16 PCM.
    /// Returns the number of samples written (frames × channels).
    #[cfg(not(ism_no_fdk))]
    pub fn decode(&mut self, frame: &[u8], out: &mut [i16]) -> Result<usize, AacError> {
        unsafe {
            let mut p = frame.as_ptr() as *mut u8;
            let size = frame.len() as u32;
            let mut valid = size;
            let rc = ffi::aacDecoder_Fill(self.h, &mut p, &size, &mut valid);
            if rc != ffi::AAC_DEC_OK {
                return Err(AacError::Decode(rc));
            }
            self.decode_inner(out, 0)
        }
    }

    /// Produce one concealment frame for a lost packet.
    #[cfg(not(ism_no_fdk))]
    pub fn conceal(&mut self, out: &mut [i16]) -> Result<usize, AacError> {
        unsafe { self.decode_inner(out, ffi::AACDEC_CONCEAL) }
    }

    #[cfg(not(ism_no_fdk))]
    unsafe fn decode_inner(&mut self, out: &mut [i16], flags: u32) -> Result<usize, AacError> {
        let rc = ffi::aacDecoder_DecodeFrame(self.h, out.as_mut_ptr(), out.len() as i32, flags);
        match rc {
            ffi::AAC_DEC_OK => Ok((FRAME_SAMPLES * CHANNELS).min(out.len())),
            ffi::AAC_DEC_NOT_ENOUGH_BITS => Ok(0),
            e => Err(AacError::Decode(e)),
        }
    }
}

impl Drop for AacEldDecoder {
    fn drop(&mut self) {
        #[cfg(not(ism_no_fdk))]
        unsafe {
            ffi::aacDecoder_Close(self.h)
        }
    }
}

#[cfg(all(test, not(ism_no_fdk)))]
mod tests {
    use super::*;

    #[test]
    fn opens_with_airplay_config() {
        let mut d = AacEldDecoder::new(&AIRPLAY_ELD_ASC).expect("ELD config accepted");
        let mut pcm = [0i16; FRAME_SAMPLES * CHANNELS * 2];
        // Concealment before any data must not crash.
        let _ = d.conceal(&mut pcm);
        // Garbage input yields an error or no output, never UB.
        let _ = d.decode(&[0u8; 8], &mut pcm);
    }
}
