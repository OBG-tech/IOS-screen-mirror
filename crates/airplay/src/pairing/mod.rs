//! Pairing: legacy `pair-setup` (Ed25519 key exchange), `pair-verify`
//! (X25519 ECDH + Ed25519 signatures) and PIN pairing via SRP-6a (§4.3, §4.5).

pub mod pin;
mod srp;

use crate::crypto::Aes128Ctr;
use aes::cipher::{KeyIvInit, StreamCipher};
use ed25519_dalek::{Signature, Signer, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use sha2::{Digest, Sha512};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};

use crate::DeviceIdentity;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PairingError {
    #[error("malformed pairing message")]
    Malformed,
    #[error("pairing step out of order")]
    OutOfOrder,
    #[error("signature verification failed")]
    BadSignature,
    #[error("wrong PIN")]
    WrongPin,
}

/// Legacy `/pair-setup` with a 32-byte body: the client's long-term Ed25519
/// public key. Reply with ours.
pub fn legacy_pair_setup(
    identity: &DeviceIdentity,
    body: &[u8],
) -> Result<([u8; 32], Vec<u8>), PairingError> {
    let client: [u8; 32] = body.try_into().map_err(|_| PairingError::Malformed)?;
    Ok((client, identity.public_key().to_vec()))
}

fn derive16(salt: &str, secret: &[u8]) -> [u8; 16] {
    let mut h = Sha512::new();
    h.update(salt.as_bytes());
    h.update(secret);
    let d = h.finalize();
    let mut o = [0u8; 16];
    o.copy_from_slice(&d[..16]);
    o
}

/// `/pair-verify` state for one control connection.
pub struct PairVerify {
    ecdh_secret: Option<[u8; 32]>,
    ours: [u8; 32],
    theirs: [u8; 32],
    their_ed: Option<VerifyingKey>,
    verified: bool,
}

impl Default for PairVerify {
    fn default() -> Self {
        PairVerify {
            ecdh_secret: None,
            ours: [0; 32],
            theirs: [0; 32],
            their_ed: None,
            verified: false,
        }
    }
}

impl PairVerify {
    /// Handle a `/pair-verify` body; returns the reply body.
    ///
    /// * step 1: `01 00 00 00 ‖ client_x25519(32) ‖ client_ed25519(32)` →
    ///   `server_x25519(32) ‖ AES-CTR(sign(server_x ‖ client_x))(64)`
    /// * step 2: `00 00 00 00 ‖ AES-CTR(sign(client_x ‖ server_x))(64)` → empty
    pub fn handle(
        &mut self,
        identity: &DeviceIdentity,
        body: &[u8],
    ) -> Result<Vec<u8>, PairingError> {
        if body.len() < 4 {
            return Err(PairingError::Malformed);
        }
        if body[0] == 1 {
            if body.len() != 4 + 32 + 32 {
                return Err(PairingError::Malformed);
            }
            let theirs: [u8; 32] = body[4..36].try_into().unwrap();
            let their_ed = VerifyingKey::from_bytes(body[36..68].try_into().unwrap())
                .map_err(|_| PairingError::Malformed)?;
            let secret = StaticSecret::random_from_rng(OsRng);
            let ours = XPublic::from(&secret).to_bytes();
            let shared = secret.diffie_hellman(&XPublic::from(theirs)).to_bytes();

            let mut msg = [0u8; 64];
            msg[..32].copy_from_slice(&ours);
            msg[32..].copy_from_slice(&theirs);
            let mut sig = identity.signing_key.sign(&msg).to_bytes();
            self.cipher(&shared).apply_keystream(&mut sig);

            self.ecdh_secret = Some(shared);
            self.ours = ours;
            self.theirs = theirs;
            self.their_ed = Some(their_ed);
            self.verified = false;

            let mut out = Vec::with_capacity(96);
            out.extend_from_slice(&ours);
            out.extend_from_slice(&sig);
            Ok(out)
        } else {
            let (Some(shared), Some(their_ed)) = (self.ecdh_secret, self.their_ed) else {
                return Err(PairingError::OutOfOrder);
            };
            if body.len() != 4 + 64 {
                return Err(PairingError::Malformed);
            }
            let mut c = self.cipher(&shared);
            // Skip the keystream consumed by our own signature in step 1.
            let mut skip = [0u8; 64];
            c.apply_keystream(&mut skip);
            let mut sig = [0u8; 64];
            sig.copy_from_slice(&body[4..68]);
            c.apply_keystream(&mut sig);
            let mut msg = [0u8; 64];
            msg[..32].copy_from_slice(&self.theirs);
            msg[32..].copy_from_slice(&self.ours);
            their_ed
                .verify(&msg, &Signature::from_bytes(&sig))
                .map_err(|_| PairingError::BadSignature)?;
            self.verified = true;
            Ok(Vec::new())
        }
    }

    fn cipher(&self, shared: &[u8; 32]) -> Aes128Ctr {
        let key = derive16("Pair-Verify-AES-Key", shared);
        let iv = derive16("Pair-Verify-AES-IV", shared);
        Aes128Ctr::new(&key.into(), &iv.into())
    }

    pub fn is_verified(&self) -> bool {
        self.verified
    }

    /// ECDH shared secret (mixed into the session key, §4.4).
    pub fn ecdh_secret(&self) -> Option<[u8; 32]> {
        if self.verified {
            self.ecdh_secret
        } else {
            None
        }
    }

    /// Client long-term public key presented in step 1.
    pub fn client_public_key(&self) -> Option<[u8; 32]> {
        self.their_ed.map(|k| k.to_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    /// Simulate the iOS side of pair-verify.
    #[test]
    fn pair_verify_roundtrip() {
        let server = DeviceIdentity::generate();
        let client_ed = SigningKey::generate(&mut OsRng);
        let client_x = StaticSecret::random_from_rng(OsRng);
        let client_xpub = XPublic::from(&client_x).to_bytes();

        let mut pv = PairVerify::default();
        let mut m1 = vec![1, 0, 0, 0];
        m1.extend_from_slice(&client_xpub);
        m1.extend_from_slice(&client_ed.verifying_key().to_bytes());
        let r1 = pv.handle(&server, &m1).unwrap();
        assert_eq!(r1.len(), 96);

        // client: derive shared, decrypt + verify server signature
        let server_x: [u8; 32] = r1[..32].try_into().unwrap();
        let shared = client_x.diffie_hellman(&XPublic::from(server_x)).to_bytes();
        let key = derive16("Pair-Verify-AES-Key", &shared);
        let iv = derive16("Pair-Verify-AES-IV", &shared);
        let mut c = Aes128Ctr::new(&key.into(), &iv.into());
        let mut sig = [0u8; 64];
        sig.copy_from_slice(&r1[32..]);
        c.apply_keystream(&mut sig);
        let mut msg = [0u8; 64];
        msg[..32].copy_from_slice(&server_x);
        msg[32..].copy_from_slice(&client_xpub);
        server
            .signing_key
            .verifying_key()
            .verify(&msg, &Signature::from_bytes(&sig))
            .unwrap();

        // client signature, encrypted with the continued keystream
        let mut msg2 = [0u8; 64];
        msg2[..32].copy_from_slice(&client_xpub);
        msg2[32..].copy_from_slice(&server_x);
        let mut csig = client_ed.sign(&msg2).to_bytes();
        c.apply_keystream(&mut csig);
        let mut m2 = vec![0, 0, 0, 0];
        m2.extend_from_slice(&csig);
        pv.handle(&server, &m2).unwrap();
        assert!(pv.is_verified());
        assert_eq!(pv.ecdh_secret(), Some(shared));

        // tampered signature fails
        let mut pv2 = PairVerify::default();
        pv2.handle(&server, &m1).unwrap();
        m2[10] ^= 1;
        assert_eq!(pv2.handle(&server, &m2), Err(PairingError::BadSignature));
    }
}
