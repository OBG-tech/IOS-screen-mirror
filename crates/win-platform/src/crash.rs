//! Native crash minidumps (§9 `crash/`, keep the 3 most recent).

use crate::util::wide;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
};
use windows::Win32::System::Diagnostics::Debug::{
    MiniDumpNormal, MiniDumpWriteDump, SetUnhandledExceptionFilter, EXCEPTION_POINTERS,
    MINIDUMP_EXCEPTION_INFORMATION,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
};

static DIR: OnceLock<PathBuf> = OnceLock::new();
const KEEP: usize = 3;

pub fn install(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    if DIR.set(dir).is_ok() {
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }
}

fn prune(dir: &PathBuf) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dumps: Vec<_> = rd
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("dmp"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    dumps.sort();
    while dumps.len() >= KEEP {
        let (_, p) = dumps.remove(0);
        let _ = std::fs::remove_file(p);
    }
}

unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
    let Some(dir) = DIR.get() else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    prune(dir);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = wide(&dir.join(format!("crash-{stamp}.dmp")).display().to_string());
    if let Ok(h) = CreateFileW(
        PCWSTR(path.as_ptr()),
        GENERIC_WRITE.0,
        FILE_SHARE_NONE,
        None,
        CREATE_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        None,
    ) {
        let exc = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: GetCurrentThreadId(),
            ExceptionPointers: info as *mut _,
            ClientPointers: false.into(),
        };
        let _ = MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            h,
            MiniDumpNormal,
            Some(&exc),
            None,
            None,
        );
        let _ = CloseHandle(h);
    }
    EXCEPTION_CONTINUE_SEARCH
}
