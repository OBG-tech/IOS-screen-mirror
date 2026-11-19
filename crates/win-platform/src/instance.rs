//! Single instance per logon session via `Local\ios-screen-mirror` (§10).

use crate::util::wide;
use crate::Result;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

pub struct InstanceGuard(HANDLE);

unsafe impl Send for InstanceGuard {}

/// `Ok(Some(guard))` if we are the first instance, `Ok(None)` otherwise.
pub fn acquire(name: &str) -> Result<Option<InstanceGuard>> {
    let w = wide(&format!("Local\\{name}"));
    unsafe {
        let h = CreateMutexW(None, false, PCWSTR(w.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return Ok(None);
        }
        Ok(Some(InstanceGuard(h)))
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
