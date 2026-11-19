//! Windows OS integration used by the main process and the settings child.
//! Every module is Windows-only; on other platforms the crate is empty so the
//! workspace still builds.

#[cfg(windows)]
pub mod crash;
#[cfg(windows)]
pub mod dpapi;
#[cfg(windows)]
pub mod firewall;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
pub mod netlist;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod power;
#[cfg(windows)]
pub mod registry;
#[cfg(windows)]
pub mod shell;
#[cfg(windows)]
pub mod util;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[cfg(windows)]
    #[error("win32: {0}")]
    Win(#[from] windows_core::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, PlatformError>;
