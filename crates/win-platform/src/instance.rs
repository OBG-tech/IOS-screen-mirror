//! Single instance per logon session via `Local\ios-screen-mirror` (§10).

use crate::util::wide;
use crate::Result;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

pub struct InstanceGuard(HANDLE);

/// Once the old window disappears, a quick relaunch may still need to wait for
/// the previous instance to release its pipe, settings process and DNS records.
pub fn acquire(name: &str, window_present: bool) -> Result<Option<InstanceGuard>> {
    let w = wide(&format!("Local\\{name}"));
    unsafe {
        let h = CreateMutexW(None, true, PCWSTR(w.as_ptr()))?;
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Ok(Some(InstanceGuard(h)));
        }
        if !window_present {
            match WaitForSingleObject(h, 5000) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Some(InstanceGuard(h))),
                WAIT_TIMEOUT => {}
                _ => {
                    let error = windows::core::Error::from_thread();
                    let _ = CloseHandle(h);
                    return Err(error.into());
                }
            }
        }
        let _ = CloseHandle(h);
        Ok(None)
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}
