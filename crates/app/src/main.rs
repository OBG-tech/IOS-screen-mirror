//! ios-screen-mirror: AirPlay screen-mirroring receiver for Windows.
//!
//! One executable, several modes (§15.9): the tray application, the settings
//! child (`--settings`) and elevated maintenance commands.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod cli;
mod identity_store;
mod logging;
mod paths;
mod store;

#[cfg(windows)]
mod win;

use cli::Mode;

fn main() {
    let mode = match cli::parse(std::env::args().skip(1)) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    std::process::exit(run(mode));
}

#[cfg(windows)]
fn run(mode: Mode) -> i32 {
    win::run(mode)
}

#[cfg(not(windows))]
fn run(mode: Mode) -> i32 {
    let _ = (mode, paths::Paths::from_env);
    eprintln!("ios-screen-mirror only runs on Windows 10 1809+ / Windows 11.");
    1
}
