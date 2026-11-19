//! FairPlay handshake (`/fp-setup`) and `ekey` decryption via playfair (C, GPL-3.0, §11).

#[derive(Debug, thiserror::Error)]
pub enum FairPlayError {
    #[error("FairPlay support was not compiled in (third_party/playfair missing)")]
    Unavailable,
    #[error("unsupported FairPlay message")]
    Unsupported,
    #[error("FairPlay handshake not completed")]
    NotReady,
    #[error("bad FairPlay message length {0}")]
    BadLength(usize),
}

#[cfg(not(ism_no_fairplay))]
mod ffi {
    use std::os::raw::{c_int, c_uchar, c_void};

    #[repr(C)]
    pub struct fairplay_t {
        _private: [u8; 0],
    }

    extern "C" {
        pub fn fairplay_init(logger: *mut c_void) -> *mut fairplay_t;
        pub fn fairplay_setup(fp: *mut fairplay_t, req: *const c_uchar, res: *mut c_uchar)
            -> c_int;
        pub fn fairplay_handshake(
            fp: *mut fairplay_t,
            req: *const c_uchar,
            res: *mut c_uchar,
        ) -> c_int;
        pub fn fairplay_decrypt(
            fp: *mut fairplay_t,
            input: *const c_uchar,
            output: *mut c_uchar,
        ) -> c_int;
        pub fn fairplay_destroy(fp: *mut fairplay_t);
    }
}

pub const SETUP_REQ_LEN: usize = 16;
pub const SETUP_RES_LEN: usize = 142;
pub const HANDSHAKE_REQ_LEN: usize = 164;
pub const HANDSHAKE_RES_LEN: usize = 32;
pub const EKEY_LEN: usize = 72;

/// One FairPlay context per control connection.
pub struct FairPlay {
    #[cfg(not(ism_no_fairplay))]
    raw: *mut ffi::fairplay_t,
}

// The C context is plain heap data with no thread affinity.
unsafe impl Send for FairPlay {}

impl FairPlay {
    pub fn is_available() -> bool {
        cfg!(not(ism_no_fairplay))
    }

    #[cfg(not(ism_no_fairplay))]
    pub fn new() -> Result<Self, FairPlayError> {
        let raw = unsafe { ffi::fairplay_init(std::ptr::null_mut()) };
        if raw.is_null() {
            return Err(FairPlayError::Unavailable);
        }
        Ok(FairPlay { raw })
    }

    #[cfg(ism_no_fairplay)]
    pub fn new() -> Result<Self, FairPlayError> {
        Err(FairPlayError::Unavailable)
    }

    /// Dispatch an `/fp-setup` body (16 or 164 bytes) and return the reply.
    pub fn handle(&mut self, body: &[u8]) -> Result<Vec<u8>, FairPlayError> {
        match body.len() {
            SETUP_REQ_LEN => self.setup(body.try_into().unwrap()).map(|r| r.to_vec()),
            HANDSHAKE_REQ_LEN => self.handshake(body.try_into().unwrap()).map(|r| r.to_vec()),
            n => Err(FairPlayError::BadLength(n)),
        }
    }

    #[cfg(not(ism_no_fairplay))]
    pub fn setup(
        &mut self,
        req: &[u8; SETUP_REQ_LEN],
    ) -> Result<[u8; SETUP_RES_LEN], FairPlayError> {
        // fairplay_setup indexes its reply table with req[14]; guard it.
        if req[4] != 0x03 || req[14] > 3 {
            return Err(FairPlayError::Unsupported);
        }
        let mut res = [0u8; SETUP_RES_LEN];
        let rc = unsafe { ffi::fairplay_setup(self.raw, req.as_ptr(), res.as_mut_ptr()) };
        if rc != 0 {
            return Err(FairPlayError::Unsupported);
        }
        Ok(res)
    }

    #[cfg(not(ism_no_fairplay))]
    pub fn handshake(
        &mut self,
        req: &[u8; HANDSHAKE_REQ_LEN],
    ) -> Result<[u8; HANDSHAKE_RES_LEN], FairPlayError> {
        let mut res = [0u8; HANDSHAKE_RES_LEN];
        let rc = unsafe { ffi::fairplay_handshake(self.raw, req.as_ptr(), res.as_mut_ptr()) };
        if rc != 0 {
            return Err(FairPlayError::Unsupported);
        }
        Ok(res)
    }

    /// Decrypt the 72-byte `ekey` from SETUP into the 16-byte AES key `K_fp`.
    #[cfg(not(ism_no_fairplay))]
    pub fn decrypt_ekey(&mut self, ekey: &[u8]) -> Result<[u8; 16], FairPlayError> {
        if ekey.len() != EKEY_LEN {
            return Err(FairPlayError::BadLength(ekey.len()));
        }
        let mut out = [0u8; 16];
        let rc = unsafe { ffi::fairplay_decrypt(self.raw, ekey.as_ptr(), out.as_mut_ptr()) };
        if rc != 0 {
            return Err(FairPlayError::NotReady);
        }
        Ok(out)
    }

    #[cfg(ism_no_fairplay)]
    pub fn setup(
        &mut self,
        _req: &[u8; SETUP_REQ_LEN],
    ) -> Result<[u8; SETUP_RES_LEN], FairPlayError> {
        Err(FairPlayError::Unavailable)
    }

    #[cfg(ism_no_fairplay)]
    pub fn handshake(
        &mut self,
        _req: &[u8; HANDSHAKE_REQ_LEN],
    ) -> Result<[u8; HANDSHAKE_RES_LEN], FairPlayError> {
        Err(FairPlayError::Unavailable)
    }

    #[cfg(ism_no_fairplay)]
    pub fn decrypt_ekey(&mut self, _ekey: &[u8]) -> Result<[u8; 16], FairPlayError> {
        Err(FairPlayError::Unavailable)
    }
}

impl Drop for FairPlay {
    fn drop(&mut self) {
        #[cfg(not(ism_no_fairplay))]
        unsafe {
            ffi::fairplay_destroy(self.raw)
        }
    }
}

#[cfg(all(test, not(ism_no_fairplay)))]
mod tests {
    use super::*;

    #[test]
    fn setup_reply_shape() {
        let mut fp = FairPlay::new().unwrap();
        let mut req = [0u8; 16];
        req[4] = 0x03;
        req[14] = 1;
        let res = fp.setup(&req).unwrap();
        assert_eq!(res.len(), 142);
        // decrypt before handshake must fail
        assert!(fp.decrypt_ekey(&[0u8; 72]).is_err());
        let mut hs = [0u8; 164];
        hs[4] = 0x03;
        let r = fp.handshake(&hs).unwrap();
        assert_eq!(r.len(), 32);
    }
}
