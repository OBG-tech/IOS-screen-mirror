//! Platform-independent pieces shared by the main process and the settings
//! child process: configuration schema, persistence helpers, IPC protocol.

pub mod config;
pub mod ipc;
pub mod status;
pub mod store;

/// Product name; also used for folder names, pipe/mutex names and firewall group.
pub const APP_NAME: &str = "ios-screen-mirror";
/// AppUserModelID (§8.3).
pub const APP_USER_MODEL_ID: &str = "IosScreenMirror.App";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
