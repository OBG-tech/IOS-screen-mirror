//! Registry: autostart (HKCU Run, §8.2) and install detection (HKLM, §15.10).

use crate::util::{from_wide, wide};
use crate::{PlatformError, Result};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::*;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_KEY: &str = r"Software\ios-screen-mirror";

fn check(e: WIN32_ERROR) -> Result<()> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(PlatformError::Win(windows::core::Error::from_hresult(
            e.to_hresult(),
        )))
    }
}

fn get_string(
    root: HKEY,
    key: &str,
    value: &str,
    flags: REG_ROUTINE_FLAGS,
) -> Result<Option<String>> {
    let k = wide(key);
    let v = wide(value);
    let mut len = 0u32;
    unsafe {
        let e = RegGetValueW(
            root,
            PCWSTR(k.as_ptr()),
            PCWSTR(v.as_ptr()),
            flags | RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut len),
        );
        if e == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(e)?;
        let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
        let mut len2 = (buf.len() * 2) as u32;
        check(RegGetValueW(
            root,
            PCWSTR(k.as_ptr()),
            PCWSTR(v.as_ptr()),
            flags | RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len2),
        ))?;
        Ok(Some(from_wide(&buf)))
    }
}

/// Current Run value for `name`, if any.
pub fn autostart_get(name: &str) -> Result<Option<String>> {
    get_string(HKEY_CURRENT_USER, RUN_KEY, name, REG_ROUTINE_FLAGS(0))
}

/// Write `"<exe>" <args>` as the Run value (just `"<exe>"` when `args` is empty).
pub fn autostart_set(name: &str, exe: &str, args: &str) -> Result<()> {
    let k = wide(RUN_KEY);
    let n = wide(name);
    let cmd = if args.is_empty() {
        format!("\"{exe}\"")
    } else {
        format!("\"{exe}\" {args}")
    };
    let data = wide(&cmd);
    unsafe {
        check(RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(n.as_ptr()),
            REG_SZ.0,
            Some(data.as_ptr() as *const _),
            (data.len() * 2) as u32,
        ))
    }
}

pub fn autostart_remove(name: &str) -> Result<()> {
    let k = wide(RUN_KEY);
    let n = wide(name);
    unsafe {
        let e = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()));
        if e == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        check(e)
    }
}

/// `HKLM\Software\ios-screen-mirror\InstallDir` (64-bit view).
pub fn install_dir() -> Option<String> {
    get_string(
        HKEY_LOCAL_MACHINE,
        APP_KEY,
        "InstallDir",
        RRF_SUBKEY_WOW6464KEY,
    )
    .ok()
    .flatten()
}
