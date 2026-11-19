//! Maintenance command-line modes (§15.9, §15.10). These run in a separate
//! (usually elevated) process and report via the exit code:
//! 0 = success, 1 = failure, 2 = usage.

use crate::paths::Paths;
use ism_common::APP_NAME;
use win_platform::{firewall, registry, shell, util::current_exe};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

struct Com;
impl Com {
    fn init() -> Com {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        Com
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn log_guard() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    crate::logging::init(&Paths::from_env().logs(), "maintenance")
}

pub fn firewall_add(public: bool) -> i32 {
    let _g = log_guard();
    let _com = Com::init();
    match firewall::add(&current_exe(), public) {
        Ok(()) => {
            tracing::info!(public, "firewall rules added");
            0
        }
        Err(e) => {
            tracing::error!(error = %e, "firewall add failed");
            1
        }
    }
}

pub fn firewall_remove() -> i32 {
    let _g = log_guard();
    let _com = Com::init();
    match firewall::remove() {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!(error = %e, "firewall remove failed");
            1
        }
    }
}

/// Remove every system change of a portable copy: firewall rules
/// (elevated child), the autostart entry and, with `purge`, all user data.
pub fn cleanup(purge: bool) -> i32 {
    let mut ok = true;
    {
        let _g = log_guard();
        let _com = Com::init();
        let fw_present = firewall::status(&current_exe())
            .map(|s| s.ours)
            .unwrap_or(true);
        if fw_present {
            match shell::run_elevated_wait(&current_exe(), "--firewall remove") {
                Ok(0) => {}
                Ok(code) => {
                    tracing::error!(code, "elevated firewall removal failed");
                    ok = false;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "elevation declined");
                    ok = false;
                }
            }
        }
        if let Err(e) = registry::autostart_remove(APP_NAME) {
            tracing::error!(error = %e, "removing autostart failed");
            ok = false;
        }
    }
    if purge {
        // Logging is closed now so the log directory can go too.
        let p = Paths::from_env();
        for dir in [&p.roaming, &p.local] {
            if dir.exists() {
                if let Err(e) = std::fs::remove_dir_all(dir) {
                    eprintln!("cannot remove {}: {e}", dir.display());
                    ok = false;
                }
            }
        }
    }
    if ok {
        0
    } else {
        1
    }
}
