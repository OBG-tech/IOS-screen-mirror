//! Per-user data locations (§9).
//!
//! * `%APPDATA%\ios-screen-mirror\`      config.toml, trusted_devices.toml
//! * `%LOCALAPPDATA%\ios-screen-mirror\` identity.toml, logs\, crash\

use ism_common::APP_NAME;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Paths {
    pub roaming: PathBuf,
    pub local: PathBuf,
}

impl Paths {
    pub fn from_env() -> Paths {
        let base = |var: &str, fallback: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join(fallback))
        };
        Paths {
            roaming: base("APPDATA", "appdata").join(APP_NAME),
            local: base("LOCALAPPDATA", "localappdata").join(APP_NAME),
        }
    }

    pub fn config(&self) -> PathBuf {
        self.roaming.join("config.toml")
    }
    pub fn trusted(&self) -> PathBuf {
        self.roaming.join("trusted_devices.toml")
    }
    pub fn identity(&self) -> PathBuf {
        self.local.join("identity.toml")
    }
    pub fn logs(&self) -> PathBuf {
        self.local.join("logs")
    }
    pub fn crash(&self) -> PathBuf {
        self.local.join("crash")
    }
}
