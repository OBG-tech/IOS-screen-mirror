//! Named-pipe transport for IPC (§8.5): per-user name, explicit DACL that only
//! allows the current user's SID, and `PIPE_REJECT_REMOTE_CLIENTS`.

use crate::util::{from_wide, wide};
use crate::{PlatformError, Result};
use std::fs::File;
use std::os::windows::io::FromRawHandle;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// String SID of the current user, e.g. `S-1-5-21-…`.
pub fn current_user_sid() -> Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let r = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut _),
            len,
            &mut len,
        );
        let _ = CloseHandle(token);
        r?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s)?;
        let out = s.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        Ok(out)
    }
}

/// Owns a security descriptor allowing only `sid` (generic all).
struct OwnerOnlySd(PSECURITY_DESCRIPTOR);

impl OwnerOnlySd {
    fn new(sid: &str) -> Result<Self> {
        // D:P → protected DACL; one ACE: allow GENERIC_ALL to the user.
        let sddl = wide(&format!("D:P(A;;GA;;;{sid})"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )?;
        }
        Ok(OwnerOnlySd(sd))
    }
}

impl Drop for OwnerOnlySd {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0 .0)));
        }
    }
}

/// Server side: creates one pipe instance per accepted client.
pub struct PipeServer {
    name: Vec<u16>,
    sd: OwnerOnlySd,
    first: bool,
}

unsafe impl Send for PipeServer {}

impl PipeServer {
    pub fn new(name: &str, user_sid: &str) -> Result<Self> {
        Ok(PipeServer {
            name: wide(name),
            sd: OwnerOnlySd::new(user_sid)?,
            first: true,
        })
    }

    /// Block until a client connects; returns the connected stream.
    pub fn accept(&mut self) -> Result<File> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.0 .0,
            bInheritHandle: false.into(),
        };
        let mut open = PIPE_ACCESS_DUPLEX;
        if self.first {
            // Fails if another process already owns this pipe name (squatting).
            open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let h = unsafe {
            CreateNamedPipeW(
                PCWSTR(self.name.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(open.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                Some(&sa),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_invalid() {
            return Err(PlatformError::Win(windows::core::Error::from_thread()));
        }
        self.first = false;
        match unsafe { ConnectNamedPipe(h, None) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
            Err(e) => {
                unsafe {
                    let _ = CloseHandle(h);
                }
                return Err(e.into());
            }
        }
        Ok(unsafe { File::from_raw_handle(h.0 as _) })
    }

    pub fn name(&self) -> String {
        from_wide(&self.name)
    }
}

/// Client side: open an existing pipe.
pub fn connect(name: &str) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
}
