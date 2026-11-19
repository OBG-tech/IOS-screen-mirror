//! PIN pairing (`/pair-pin-start` + plist `/pair-setup`, §4.5).
//!
//! Message flow (UxPlay; SRP parameters are verification item §16 #4):
//! 1. `{method: "pin", user: <id>}` → `{pk: B, salt}`
//! 2. `{pk: A, proof: M1}`          → `{proof: M2}`
//! 3. `{epk, authTag}`              → `{epk, authTag}` (AES-GCM, exchanging
//!    long-term Ed25519 public keys)

use super::srp::SrpServer;
use super::PairingError;
use crate::DeviceIdentity;
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{AesGcm, Nonce, Tag};
use plist::{Dictionary, Value};
use rand::Rng;
use sha2::{Digest, Sha512};
use std::time::{Duration, Instant};

type Aes128Gcm16 = AesGcm<aes::Aes128, U16>;

pub const PIN_TIMEOUT: Duration = Duration::from_secs(60);

/// Random 4-digit PIN.
pub fn generate_pin() -> String {
    format!("{:04}", rand::thread_rng().gen_range(0..10_000))
}

/// Result of a successful PIN pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub pairing_id: String,
    pub public_key: [u8; 32],
}

enum Stage {
    Idle,
    SentChallenge { srv: SrpServer, user: String },
    Proven { key: [u8; 40], user: String },
}

pub struct PinPairing {
    pin: String,
    created: Instant,
    stage: Stage,
}

fn plist_bytes(d: Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    Value::Dictionary(d)
        .to_writer_binary(&mut out)
        .expect("vec write");
    out
}

fn get_data<'a>(d: &'a Dictionary, k: &str) -> Option<&'a [u8]> {
    d.get(k).and_then(|v| v.as_data())
}

fn aes_params(key: &[u8; 40]) -> ([u8; 16], [u8; 16]) {
    let d = |salt: &str| {
        let mut h = Sha512::new();
        h.update(salt.as_bytes());
        h.update(key);
        let r = h.finalize();
        let mut o = [0u8; 16];
        o.copy_from_slice(&r[..16]);
        o
    };
    (d("Pair-Setup-AES-Key"), d("Pair-Setup-AES-IV"))
}

impl PinPairing {
    pub fn new(pin: String) -> Self {
        PinPairing {
            pin,
            created: Instant::now(),
            stage: Stage::Idle,
        }
    }

    pub fn pin(&self) -> &str {
        &self.pin
    }

    pub fn expired(&self) -> bool {
        self.created.elapsed() > PIN_TIMEOUT
    }

    /// Process one plist `/pair-setup` body. Returns the reply body and, after
    /// the final step, the paired device.
    pub fn handle(
        &mut self,
        identity: &DeviceIdentity,
        body: &[u8],
    ) -> Result<(Vec<u8>, Option<PairedDevice>), PairingError> {
        if self.expired() {
            return Err(PairingError::OutOfOrder);
        }
        let v =
            Value::from_reader(std::io::Cursor::new(body)).map_err(|_| PairingError::Malformed)?;
        let d = v.as_dictionary().ok_or(PairingError::Malformed)?;

        if let Some(method) = d.get("method").and_then(|v| v.as_string()) {
            if method != "pin" {
                return Err(PairingError::Malformed);
            }
            let user = d
                .get("user")
                .and_then(|v| v.as_string())
                .ok_or(PairingError::Malformed)?
                .to_owned();
            let srv = SrpServer::new(user.as_bytes(), self.pin.as_bytes());
            let mut r = Dictionary::new();
            r.insert("pk".into(), Value::Data(srv.public_key()));
            r.insert("salt".into(), Value::Data(srv.salt().to_vec()));
            self.stage = Stage::SentChallenge { srv, user };
            return Ok((plist_bytes(r), None));
        }

        if let (Some(a), Some(m1)) = (get_data(d, "pk"), get_data(d, "proof")) {
            let Stage::SentChallenge { srv, user } =
                std::mem::replace(&mut self.stage, Stage::Idle)
            else {
                return Err(PairingError::OutOfOrder);
            };
            let sess = srv.verify(a, m1).ok_or(PairingError::WrongPin)?;
            let mut r = Dictionary::new();
            r.insert("proof".into(), Value::Data(sess.server_proof.to_vec()));
            self.stage = Stage::Proven {
                key: sess.key,
                user,
            };
            return Ok((plist_bytes(r), None));
        }

        if let (Some(epk), Some(tag)) = (get_data(d, "epk"), get_data(d, "authTag")) {
            let Stage::Proven { key, user } = std::mem::replace(&mut self.stage, Stage::Idle)
            else {
                return Err(PairingError::OutOfOrder);
            };
            if epk.len() != 32 || tag.len() != 16 {
                return Err(PairingError::Malformed);
            }
            let (aes_key, mut iv) = aes_params(&key);
            let gcm = Aes128Gcm16::new(&aes_key.into());
            iv[15] = iv[15].wrapping_add(1);
            let mut client_pk = [0u8; 32];
            client_pk.copy_from_slice(epk);
            gcm.decrypt_in_place_detached(
                Nonce::<U16>::from_slice(&iv),
                b"",
                &mut client_pk,
                Tag::from_slice(tag),
            )
            .map_err(|_| PairingError::BadSignature)?;

            iv[15] = iv[15].wrapping_add(1);
            let mut our_pk = identity.public_key();
            let our_tag = gcm
                .encrypt_in_place_detached(Nonce::<U16>::from_slice(&iv), b"", &mut our_pk)
                .map_err(|_| PairingError::Malformed)?;
            let mut r = Dictionary::new();
            r.insert("epk".into(), Value::Data(our_pk.to_vec()));
            r.insert("authTag".into(), Value::Data(our_tag.to_vec()));
            return Ok((
                plist_bytes(r),
                Some(PairedDevice {
                    pairing_id: user,
                    public_key: client_pk,
                }),
            ));
        }

        Err(PairingError::Malformed)
    }
}

/// Rate limiting: 3 wrong PINs → reject that device for 60 s (§4.5).
#[derive(Default)]
pub struct PinLimiter {
    entries: Vec<(String, u32, Option<Instant>)>,
}

pub const MAX_FAILURES: u32 = 3;
pub const LOCKOUT: Duration = Duration::from_secs(60);

impl PinLimiter {
    pub fn is_locked(&mut self, key: &str) -> bool {
        self.entries
            .retain(|(_, _, until)| until.map_or(true, |t| t > Instant::now()));
        self.entries
            .iter()
            .any(|(k, _, until)| k == key && until.is_some())
    }

    pub fn record_failure(&mut self, key: &str) {
        match self.entries.iter_mut().find(|(k, _, _)| k == key) {
            Some(e) => {
                e.1 += 1;
                if e.1 >= MAX_FAILURES {
                    e.2 = Some(Instant::now() + LOCKOUT);
                }
            }
            None => self.entries.push((key.to_owned(), 1, None)),
        }
    }

    pub fn record_success(&mut self, key: &str) {
        self.entries.retain(|(k, _, _)| k != key);
    }
}

#[cfg(test)]
mod tests {
    use super::super::srp::client;
    use super::*;

    fn dict(pairs: Vec<(&str, Value)>) -> Vec<u8> {
        let mut d = Dictionary::new();
        for (k, v) in pairs {
            d.insert(k.into(), v);
        }
        plist_bytes(d)
    }

    fn parse(b: &[u8]) -> Dictionary {
        Value::from_reader(std::io::Cursor::new(b))
            .unwrap()
            .into_dictionary()
            .unwrap()
    }

    #[test]
    fn full_pin_flow() {
        let server = DeviceIdentity::generate();
        let mut p = PinPairing::new("4321".into());
        let (r1, _) = p
            .handle(
                &server,
                &dict(vec![
                    ("method", Value::String("pin".into())),
                    ("user", Value::String("dev-1".into())),
                ]),
            )
            .unwrap();
        let r1 = parse(&r1);
        let (a, m1, key) = client::respond(
            b"dev-1",
            b"4321",
            get_data(&r1, "salt").unwrap(),
            get_data(&r1, "pk").unwrap(),
        );
        let (r2, _) = p
            .handle(
                &server,
                &dict(vec![
                    ("pk", Value::Data(a)),
                    ("proof", Value::Data(m1.to_vec())),
                ]),
            )
            .unwrap();
        assert!(get_data(&parse(&r2), "proof").is_some());

        let (aes_key, mut iv) = aes_params(&key);
        let gcm = Aes128Gcm16::new(&aes_key.into());
        iv[15] += 1;
        let mut client_pk = [9u8; 32];
        let tag = gcm
            .encrypt_in_place_detached(Nonce::<U16>::from_slice(&iv), b"", &mut client_pk)
            .unwrap();
        let (_, paired) = p
            .handle(
                &server,
                &dict(vec![
                    ("epk", Value::Data(client_pk.to_vec())),
                    ("authTag", Value::Data(tag.to_vec())),
                ]),
            )
            .unwrap();
        assert_eq!(
            paired.unwrap(),
            PairedDevice {
                pairing_id: "dev-1".into(),
                public_key: [9u8; 32]
            }
        );
    }

    #[test]
    fn wrong_pin_rejected() {
        let server = DeviceIdentity::generate();
        let mut p = PinPairing::new("1111".into());
        let (r1, _) = p
            .handle(
                &server,
                &dict(vec![
                    ("method", Value::String("pin".into())),
                    ("user", Value::String("u".into())),
                ]),
            )
            .unwrap();
        let r1 = parse(&r1);
        let (a, m1, _) = client::respond(
            b"u",
            b"2222",
            get_data(&r1, "salt").unwrap(),
            get_data(&r1, "pk").unwrap(),
        );
        assert_eq!(
            p.handle(
                &server,
                &dict(vec![
                    ("pk", Value::Data(a)),
                    ("proof", Value::Data(m1.to_vec()))
                ])
            )
            .unwrap_err(),
            PairingError::WrongPin
        );
    }

    #[test]
    fn limiter() {
        let mut l = PinLimiter::default();
        for _ in 0..2 {
            l.record_failure("a");
        }
        assert!(!l.is_locked("a"));
        l.record_failure("a");
        assert!(l.is_locked("a"));
        assert!(!l.is_locked("b"));
        assert_eq!(generate_pin().len(), 4);
    }
}
