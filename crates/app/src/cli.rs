//! Command line (§15.9 "main program maintenance parameters").

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Normal tray application. `show_settings` is false for `--tray`
    /// (Windows autostart), which starts silently in the tray (§8.2).
    Run {
        show_settings: bool,
    },
    /// `--settings`: settings window child process.
    Settings,
    /// `--firewall add [--public]` / `--firewall remove` (elevated).
    FirewallAdd {
        public: bool,
    },
    FirewallRemove,
    /// `--cleanup [--purge]` (portable "remove system changes").
    Cleanup {
        purge: bool,
    },
}

/// Start in the tray without opening the settings window (used by autostart).
pub const TRAY_FLAG: &str = "--tray";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError(pub String);

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Mode, CliError> {
    let args: Vec<String> = args.into_iter().collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    match args.first().map(String::as_str) {
        None => Ok(Mode::Run {
            show_settings: true,
        }),
        Some(TRAY_FLAG) => Ok(Mode::Run {
            show_settings: false,
        }),
        Some("--settings") => Ok(Mode::Settings),
        Some("--firewall") => match args.get(1).map(String::as_str) {
            Some("add") => Ok(Mode::FirewallAdd {
                public: has("--public"),
            }),
            Some("remove") => Ok(Mode::FirewallRemove),
            _ => Err(CliError(
                "usage: --firewall add [--public] | --firewall remove".into(),
            )),
        },
        Some("--cleanup") => Ok(Mode::Cleanup {
            purge: has("--purge"),
        }),
        Some(other) => Err(CliError(format!("unknown argument: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Mode, CliError> {
        parse(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn modes() {
        assert_eq!(
            p(&[]),
            Ok(Mode::Run {
                show_settings: true
            })
        );
        assert_eq!(
            p(&["--tray"]),
            Ok(Mode::Run {
                show_settings: false
            })
        );
        assert_eq!(p(&["--settings"]), Ok(Mode::Settings));
        assert_eq!(
            p(&["--firewall", "add"]),
            Ok(Mode::FirewallAdd { public: false })
        );
        assert_eq!(
            p(&["--firewall", "add", "--public"]),
            Ok(Mode::FirewallAdd { public: true })
        );
        assert_eq!(p(&["--firewall", "remove"]), Ok(Mode::FirewallRemove));
        assert_eq!(
            p(&["--cleanup", "--purge"]),
            Ok(Mode::Cleanup { purge: true })
        );
        assert!(p(&["--firewall"]).is_err());
        assert!(p(&["--bogus"]).is_err());
    }
}
