//! Versioned TOML persistence with atomic replace and migration backups (§9).

use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("parse: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("serialize: {0}")]
    Ser(#[from] toml::ser::Error),
}

/// Result of loading a versioned file.
#[derive(Debug)]
pub enum Loaded<T> {
    /// File missing: defaults returned; caller may write them.
    Missing(T),
    /// Loaded at current schema version (possibly after migration/backup).
    Current(T),
    /// File is from a newer program version: defaults returned and the file
    /// must NOT be overwritten during this run.
    FromNewer(T),
}

impl<T> Loaded<T> {
    pub fn into_inner(self) -> T {
        match self {
            Loaded::Missing(t) | Loaded::Current(t) | Loaded::FromNewer(t) => t,
        }
    }
    pub fn is_from_newer(&self) -> bool {
        matches!(self, Loaded::FromNewer(_))
    }
}

/// Load a TOML file carrying a top-level `schema_version`.
///
/// * newer version → defaults, `FromNewer`
/// * older version → backup to `<file>.v<old>.bak`, then parse with serde
///   defaults filling new fields (all v0.0.1 migrations are additive).
pub fn load_versioned<T>(path: &Path, current: u32) -> Result<Loaded<T>, StoreError>
where
    T: DeserializeOwned + Default,
{
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Loaded::Missing(T::default()))
        }
        Err(e) => return Err(e.into()),
    };
    let raw: toml::Value = toml::from_str(&text)?;
    let ver = raw
        .get("schema_version")
        .and_then(|v| v.as_integer())
        .unwrap_or(0) as u32;
    if ver > current {
        tracing::warn!(path = %path.display(), ver, current, "file is from a newer version; using defaults");
        return Ok(Loaded::FromNewer(T::default()));
    }
    if ver < current {
        let bak = backup_path(path, ver);
        fs::copy(path, &bak)?;
        tracing::info!(from = ver, to = current, backup = %bak.display(), "migrating file");
    }
    let value: T = toml::from_str(&text)?;
    Ok(Loaded::Current(value))
}

fn backup_path(path: &Path, ver: u32) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".v{ver}.bak"));
    path.with_file_name(name)
}

/// Serialize and atomically replace `path` (write temp file, flush, rename).
pub fn save_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let text = toml::to_string_pretty(value)?;
    write_atomic(path, text.as_bytes())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    // std::fs::rename uses MoveFileExW(MOVEFILE_REPLACE_EXISTING) on Windows.
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, CONFIG_SCHEMA_VERSION};

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ism-store-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn roundtrip_and_newer() {
        let d = tmpdir("rt");
        let p = d.join("config.toml");
        assert!(matches!(
            load_versioned::<Config>(&p, CONFIG_SCHEMA_VERSION).unwrap(),
            Loaded::Missing(_)
        ));
        let c = Config {
            device_name: "PC".into(),
            ..Config::default()
        };
        save_atomic(&p, &c).unwrap();
        let l = load_versioned::<Config>(&p, CONFIG_SCHEMA_VERSION).unwrap();
        assert_eq!(l.into_inner().device_name, "PC");

        fs::write(&p, "schema_version = 99\ndevice_name = \"x\"\n").unwrap();
        let l = load_versioned::<Config>(&p, CONFIG_SCHEMA_VERSION).unwrap();
        assert!(l.is_from_newer());
        assert_eq!(l.into_inner().device_name, "");
    }

    #[test]
    fn older_is_backed_up() {
        let d = tmpdir("old");
        let p = d.join("config.toml");
        fs::write(&p, "schema_version = 0\nfps = 30\n").unwrap();
        let l = load_versioned::<Config>(&p, CONFIG_SCHEMA_VERSION).unwrap();
        assert_eq!(l.into_inner().fps, 30);
        assert!(d.join("config.toml.v0.bak").exists());
    }
}
