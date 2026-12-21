//! Shell helpers: open URLs/folders, run elevated (UAC), locale, computer name,
//! AppUserModelID.

use crate::util::{from_wide, wide};
use crate::{PlatformError, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, ComputerNamePhysicalNetBIOS, GetComputerNameExW,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{
    SetCurrentProcessExplicitAppUserModelID, ShellExecuteExW, ShellExecuteW, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

/// Wait for the exact child we spawned, never a process looked up by name or PID.
pub fn finish_child(mut child: std::process::Child, grace: std::time::Duration) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};

    let handle = HANDLE(child.as_raw_handle());
    let ms = grace.as_millis().min(u128::from(INFINITE - 1)) as u32;
    match unsafe { WaitForSingleObject(handle, ms) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => {
            tracing::warn!(pid = child.id(), "child did not exit in time; terminating");
            child.kill()?;
        }
        _ => return Err(windows::core::Error::from_thread().into()),
    }
    child.wait()?;
    Ok(())
}

/// Open a URL (e.g. `ms-settings:network`) or a folder.
pub fn open(target: &str) {
    let t = wide(target);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(t.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Run `exe args` elevated (UAC prompt) and wait. Returns the exit code, or an
/// error if the user declined.
pub fn run_elevated_wait(exe: &str, args: &str) -> Result<u32> {
    let file = wide(exe);
    let params = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info)?;
        if info.hProcess.is_invalid() {
            return Err(PlatformError::Other("no process handle".into()));
        }
        let r = WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        if r == WAIT_OBJECT_0 {
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
        }
        let _ = CloseHandle(info.hProcess);
        Ok(code)
    }
}

/// OS UI language as a BCP-47 tag (e.g. `zh-CN`).
pub fn ui_locale() -> String {
    unsafe {
        let lang = GetUserDefaultUILanguage() as u32;
        let mut buf = [0u16; 85];
        let n = LCIDToLocaleName(lang, Some(&mut buf), 0);
        if n > 0 {
            from_wide(&buf)
        } else {
            "en-US".into()
        }
    }
}

fn computer_name_kind(
    kind: windows::Win32::System::SystemInformation::COMPUTER_NAME_FORMAT,
) -> Option<String> {
    unsafe {
        let mut len = 0u32;
        let _ = GetComputerNameExW(kind, None, &mut len);
        let mut buf = vec![0u16; len as usize + 1];
        GetComputerNameExW(kind, Some(windows::core::PWSTR(buf.as_mut_ptr())), &mut len).ok()?;
        Some(from_wide(&buf))
    }
}

/// Friendly computer name (NetBIOS), used as the default device name.
pub fn computer_name() -> String {
    computer_name_kind(ComputerNamePhysicalNetBIOS).unwrap_or_else(|| "Windows PC".into())
}

/// DNS host label for mDNS (`<host>.local`).
pub fn dns_host_name() -> String {
    computer_name_kind(ComputerNamePhysicalDnsHostname).unwrap_or_else(|| "windows-pc".into())
}

pub fn set_app_user_model_id(id: &str) {
    let w = wide(id);
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(PCWSTR(w.as_ptr()));
    }
}
