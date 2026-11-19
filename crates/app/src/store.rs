//! Configuration and trusted-device persistence owned by the main process
//! (§9: only the main process writes; settings go through IPC).

use crate::paths::Paths;
use airplay::pairing::pin::PairedDevice;
use ism_common::config::{
    Config, TrustedDevice, TrustedDevices, CONFIG_SCHEMA_VERSION, TRUSTED_SCHEMA_VERSION,
};
use ism_common::store::{load_versioned, save_atomic};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Store {
    paths: Paths,
    pub config: Config,
    pub trusted: TrustedDevices,
    /// A file came from a newer version: never overwrite it this run (§9).
    pub config_readonly: bool,
    pub trusted_readonly: bool,
}

fn load<T: serde::de::DeserializeOwned + Default>(p: &std::path::Path, ver: u32) -> (T, bool) {
    match load_versioned::<T>(p, ver) {
        Ok(l) => {
            let ro = l.is_from_newer();
            (l.into_inner(), ro)
        }
        Err(e) => {
            tracing::error!(path = %p.display(), error = %e, "failed to load; using defaults");
            (T::default(), false)
        }
    }
}

impl Store {
    pub fn load(paths: Paths) -> Store {
        let (mut config, config_readonly): (Config, bool) =
            load(&paths.config(), CONFIG_SCHEMA_VERSION);
        config.sanitize();
        config.schema_version = CONFIG_SCHEMA_VERSION;
        let (mut trusted, trusted_readonly): (TrustedDevices, bool) =
            load(&paths.trusted(), TRUSTED_SCHEMA_VERSION);
        trusted.schema_version = TRUSTED_SCHEMA_VERSION;
        let s = Store {
            paths,
            config,
            trusted,
            config_readonly,
            trusted_readonly,
        };
        // Persist first-run defaults / rewrite migrated files at the current
        // schema version (the old file was already backed up).
        if !s.config_readonly {
            let _ = save_atomic(&s.paths.config(), &s.config);
        }
        s
    }

    pub fn is_from_newer(&self) -> bool {
        self.config_readonly || self.trusted_readonly
    }

    /// Validate and persist a new config; returns what was stored.
    pub fn set_config(&mut self, mut c: Config) -> Config {
        c.schema_version = CONFIG_SCHEMA_VERSION;
        c.sanitize();
        self.config = c;
        if !self.config_readonly {
            if let Err(e) = save_atomic(&self.paths.config(), &self.config) {
                tracing::error!(error = %e, "saving config failed");
            }
        }
        self.config.clone()
    }

    fn save_trusted(&self) {
        if !self.trusted_readonly {
            if let Err(e) = save_atomic(&self.paths.trusted(), &self.trusted) {
                tracing::error!(error = %e, "saving trusted devices failed");
            }
        }
    }

    pub fn is_trusted_key(&self, pk: &[u8; 32]) -> bool {
        let h = hex::encode(pk);
        self.trusted
            .devices
            .iter()
            .any(|d| d.public_key.eq_ignore_ascii_case(&h))
    }

    pub fn add_trusted(&mut self, dev: &PairedDevice, name: &str) {
        self.trusted.upsert(TrustedDevice {
            pairing_id: dev.pairing_id.clone(),
            name: name.to_owned(),
            public_key: hex::encode(dev.public_key),
            paired_at: rfc3339_now(),
        });
        self.save_trusted();
    }

    pub fn remove_trusted(&mut self, pairing_id: &str) {
        if self.trusted.remove(pairing_id) {
            self.save_trusted();
        }
    }
}

/// Minimal UTC RFC 3339 formatter (no chrono dependency).
pub fn rfc3339_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_roundtrip() {
        let d = std::env::temp_dir().join(format!("ism-store-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let paths = Paths {
            roaming: d.join("r"),
            local: d.join("l"),
        };
        let mut s = Store::load(paths.clone());
        assert!(paths.config().exists());
        s.add_trusted(
            &PairedDevice {
                pairing_id: "p1".into(),
                public_key: [3; 32],
            },
            "iPhone",
        );
        assert!(s.is_trusted_key(&[3; 32]));
        let s2 = Store::load(paths);
        assert!(s2.is_trusted_key(&[3; 32]));
        assert_eq!(s2.trusted.devices[0].name, "iPhone");
    }

    #[test]
    fn date_format() {
        let s = rfc3339_now();
        assert_eq!(s.len(), 20);
        assert!(s.starts_with("20"));
    }
}
