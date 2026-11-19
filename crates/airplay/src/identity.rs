//! Receiver identity: pseudo MAC (`deviceid`), `pi` UUID and the long-term
//! Ed25519 key advertised as `pk`. Must stay stable across runs (§4.1).

use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use rand::RngCore;

#[derive(Clone)]
pub struct DeviceIdentity {
    /// 6 bytes, formatted `AA:BB:CC:DD:EE:FF`.
    pub device_id: [u8; 6],
    pub pi: String,
    pub signing_key: SigningKey,
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("device_id", &self.device_id_string())
            .field("pi", &self.pi)
            .field("pk", &self.public_key_hex())
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    /// Generate a fresh identity (first launch).
    pub fn generate() -> Self {
        let mut mac = [0u8; 6];
        OsRng.fill_bytes(&mut mac);
        // Locally administered, unicast.
        mac[0] = (mac[0] | 0x02) & 0xFE;
        let mut u = [0u8; 16];
        OsRng.fill_bytes(&mut u);
        u[6] = (u[6] & 0x0F) | 0x40;
        u[8] = (u[8] & 0x3F) | 0x80;
        let pi = format!(
            "{}-{}-{}-{}-{}",
            hex::encode(&u[0..4]),
            hex::encode(&u[4..6]),
            hex::encode(&u[6..8]),
            hex::encode(&u[8..10]),
            hex::encode(&u[10..16])
        );
        DeviceIdentity {
            device_id: mac,
            pi,
            signing_key: SigningKey::generate(&mut OsRng),
        }
    }

    pub fn from_parts(device_id: &str, pi: &str, secret: [u8; 32]) -> Option<Self> {
        Some(DeviceIdentity {
            device_id: parse_mac(device_id)?,
            pi: pi.to_owned(),
            signing_key: SigningKey::from_bytes(&secret),
        })
    }

    pub fn device_id_string(&self) -> String {
        self.device_id
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }

    /// `deviceid` without colons, used in the `_raop._tcp` instance name.
    pub fn device_id_compact(&self) -> String {
        hex::encode_upper(self.device_id)
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn public_key_hex(&self) -> String {
        hex::encode(self.public_key())
    }

    pub fn secret_bytes(&self) -> [u8; 32] {
        self.signing_key.to_bytes()
    }
}

pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    let mut out = [0u8; 6];
    for (o, p) in out.iter_mut().zip(parts) {
        *o = u8::from_str_radix(p, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let id = DeviceIdentity::generate();
        let s = id.device_id_string();
        let back = DeviceIdentity::from_parts(&s, &id.pi, id.secret_bytes()).unwrap();
        assert_eq!(back.public_key(), id.public_key());
        assert_eq!(back.device_id, id.device_id);
        assert_eq!(id.pi.len(), 36);
    }
}
