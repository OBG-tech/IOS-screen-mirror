//! Windows implementation of the main process.

mod app;
mod audio;
mod dialogs;
mod events;
mod gpu_state;
mod ipc_server;
mod maintenance;
mod mdns;
mod mirror_window;
mod session;
mod tray;
mod util;
mod video;

use crate::cli::Mode;

pub fn run(mode: Mode) -> i32 {
    match mode {
        Mode::Run { show_settings } => app::run(show_settings),
        Mode::Settings => {
            let paths = crate::paths::Paths::from_env();
            let _guard = crate::logging::init(&paths.logs(), "settings");
            settings_ui::run(win_platform::shell::ui_locale())
        }
        Mode::FirewallAdd { public } => maintenance::firewall_add(public),
        Mode::FirewallRemove => maintenance::firewall_remove(),
        Mode::Cleanup { purge } => maintenance::cleanup(purge),
    }
}
