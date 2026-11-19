//! Command line (§15.9 "main program maintenance parameters").

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Normal tray application.
    Run,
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
        None => Ok(Mode::Run),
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
        assert_eq!(p(&[]), Ok(Mode::Run));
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
