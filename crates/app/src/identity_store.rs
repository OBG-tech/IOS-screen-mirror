//! Persistent receiver identity in `%LOCALAPPDATA%` (§9). The Ed25519 secret
//! is DPAPI-protected on Windows. A [`SecretCodec`] abstracts that so the
//! logic is testable elsewhere.

use airplay::DeviceIdentity;
use ism_common::config::IdentityFile;
use ism_common::store;
use std::path::Path;

pub trait SecretCodec {
    fn protect(&self, data: &[u8]) -> anyhow::Result<Vec<u8>>;
    fn unprotect(&self, data: &[u8]) -> anyhow::Result<Vec<u8>>;
}

#[cfg(windows)]
pub struct Dpapi;

#[cfg(windows)]
impl SecretCodec for Dpapi {
    fn protect(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        Ok(win_platform::dpapi::protect(data)?)
    }
    fn unprotect(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        Ok(win_platform::dpapi::unprotect(data)?)
    }
}

/// Load the identity, creating and saving a new one on first run. A corrupt
/// or undecryptable file is kept as `.bad` and replaced (iOS will then see a
/// new device and must pair again).
pub fn load_or_create(path: &Path, codec: &dyn SecretCodec) -> anyhow::Result<DeviceIdentity> {
    if let Ok(text) = std::fs::read_to_string(path) {
        match parse(&text, codec) {
            Ok(id) => return Ok(id),
            Err(e) => {
                tracing::error!(error = %e, "identity.toml unreadable; generating a new identity");
                let _ = std::fs::rename(path, path.with_extension("toml.bad"));
            }
        }
    }
    let id = DeviceIdentity::generate();
    let file = IdentityFile {
        device_id: id.device_id_string(),
        pi: id.pi.clone(),
        ed25519_secret_protected: hex::encode(codec.protect(&id.secret_bytes())?),
    };
    store::save_atomic(path, &file)?;
    tracing::info!(device_id = %file.device_id, "created new identity");
    Ok(id)
}

fn parse(text: &str, codec: &dyn SecretCodec) -> anyhow::Result<DeviceIdentity> {
    let f: IdentityFile = toml::from_str(text)?;
    let secret = codec.unprotect(&hex::decode(&f.ed25519_secret_protected)?)?;
    let secret: [u8; 32] = secret
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad secret length"))?;
    DeviceIdentity::from_parts(&f.device_id, &f.pi, secret)
        .ok_or_else(|| anyhow::anyhow!("bad device id"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Xor;
    impl SecretCodec for Xor {
        fn protect(&self, d: &[u8]) -> anyhow::Result<Vec<u8>> {
            Ok(d.iter().map(|b| b ^ 0x5A).collect())
        }
        fn unprotect(&self, d: &[u8]) -> anyhow::Result<Vec<u8>> {
            self.protect(d)
        }
    }

    #[test]
    fn stable_across_loads() {
        let dir = std::env::temp_dir().join(format!("ism-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("identity.toml");
        let a = load_or_create(&p, &Xor).unwrap();
        let b = load_or_create(&p, &Xor).unwrap();
        assert_eq!(a.public_key(), b.public_key());
        assert_eq!(a.device_id, b.device_id);
        std::fs::write(&p, "garbage").unwrap();
        let c = load_or_create(&p, &Xor).unwrap();
        assert_ne!(c.public_key(), a.public_key());
    }
}
