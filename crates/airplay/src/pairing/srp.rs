//! SRP-6a server (RFC 5054 2048-bit group, SHA-1) with Apple's interleaved
//! 40-byte session key `K = H(S ‖ 0x00000000) ‖ H(S ‖ 0x00000001)`.
//!
//! Implemented locally (instead of the `srp` crate) because the session-key
//! variant must be adjustable during verification item §16 #4.

use num_bigint::BigUint;
use rand::rngs::OsRng;
use rand::RngCore;
use sha1::{Digest, Sha1};

const N_HEX: &str = "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050A37329CBB4\
A099ED8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50E8083969EDB767B0CF60\
95179A163AB3661A05FBD5FAAAE82918A9962F0B93B855F97993EC975EEAA80D740ADBF4FF\
747359D041D5C33EA71D281E446B14773BCA97B43A23FB801676BD207A436C6481F1D2B907\
8717461A5B9D32E688F87748544523B524B0D57D5EA77A2775D2ECFA032CFBDBF52FB37861\
60279004E57AE6AF874E7303CE53299CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DB\
FBB694B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F9E4AFF73";

pub const KEY_LEN: usize = 256;

fn n() -> BigUint {
    BigUint::parse_bytes(N_HEX.as_bytes(), 16).expect("valid group prime")
}

fn pad(x: &BigUint) -> Vec<u8> {
    let b = x.to_bytes_be();
    let mut out = vec![0u8; KEY_LEN.saturating_sub(b.len())];
    out.extend_from_slice(&b);
    out
}

fn h(parts: &[&[u8]]) -> [u8; 20] {
    let mut d = Sha1::new();
    for p in parts {
        d.update(p);
    }
    d.finalize().into()
}

pub struct SrpServer {
    username: Vec<u8>,
    salt: [u8; 16],
    v: BigUint,
    b: BigUint,
    big_b: BigUint,
}

pub struct SrpSession {
    pub key: [u8; 40],
    pub server_proof: [u8; 20],
}

impl SrpServer {
    pub fn new(username: &[u8], password: &[u8]) -> Self {
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let mut b = [0u8; 32];
        OsRng.fill_bytes(&mut b);
        Self::with_values(username, password, salt, &b)
    }

    fn with_values(username: &[u8], password: &[u8], salt: [u8; 16], b: &[u8]) -> Self {
        let n = n();
        let g = BigUint::from(2u32);
        let inner = h(&[username, b":", password]);
        let x = BigUint::from_bytes_be(&h(&[&salt, &inner]));
        let v = g.modpow(&x, &n);
        let k = BigUint::from_bytes_be(&h(&[&pad(&n), &pad(&g)]));
        let b = BigUint::from_bytes_be(b);
        let big_b = (&k * &v + g.modpow(&b, &n)) % &n;
        SrpServer {
            username: username.to_vec(),
            salt,
            v,
            b,
            big_b,
        }
    }

    pub fn salt(&self) -> &[u8; 16] {
        &self.salt
    }

    pub fn public_key(&self) -> Vec<u8> {
        pad(&self.big_b)
    }

    /// Verify client `A` and proof `M1`; on success return K and `M2`.
    ///
    /// iOS sends `M1` in a 64-byte field (SHA-512 sized); only the first 20
    /// bytes are the SHA-1 proof. UxPlay compares the same prefix (§16 #4).
    pub fn verify(&self, a_bytes: &[u8], m1: &[u8]) -> Option<SrpSession> {
        let m1 = m1.get(..20)?;
        let n = n();
        let g = BigUint::from(2u32);
        let a = BigUint::from_bytes_be(a_bytes);
        if (&a % &n) == BigUint::from(0u32) {
            return None;
        }
        let u = BigUint::from_bytes_be(&h(&[&pad(&a), &pad(&self.big_b)]));
        let s = (&a * self.v.modpow(&u, &n)).modpow(&self.b, &n);
        let s_bytes = s.to_bytes_be();
        let mut key = [0u8; 40];
        key[..20].copy_from_slice(&h(&[&s_bytes, &[0, 0, 0, 0]]));
        key[20..].copy_from_slice(&h(&[&s_bytes, &[0, 0, 0, 1]]));

        let hn = h(&[&n.to_bytes_be()]);
        let hg = h(&[&g.to_bytes_be()]);
        let mut hxor = [0u8; 20];
        for i in 0..20 {
            hxor[i] = hn[i] ^ hg[i];
        }
        let hi = h(&[&self.username]);
        let expected = h(&[
            &hxor,
            &hi,
            &self.salt,
            &a.to_bytes_be(),
            &self.big_b.to_bytes_be(),
            &key,
        ]);
        if expected.as_slice() != m1 {
            return None;
        }
        let server_proof = h(&[&a.to_bytes_be(), m1, &key]);
        Some(SrpSession { key, server_proof })
    }
}

#[cfg(test)]
pub(crate) mod client {
    //! Test-only SRP client used to exercise the server.
    use super::*;

    pub fn respond(
        username: &[u8],
        password: &[u8],
        salt: &[u8],
        big_b: &[u8],
    ) -> (Vec<u8>, [u8; 20], [u8; 40]) {
        let n = n();
        let g = BigUint::from(2u32);
        let mut a = [0u8; 32];
        OsRng.fill_bytes(&mut a);
        let a = BigUint::from_bytes_be(&a);
        let big_a = g.modpow(&a, &n);
        let big_b = BigUint::from_bytes_be(big_b);
        let k = BigUint::from_bytes_be(&h(&[&pad(&n), &pad(&g)]));
        let u = BigUint::from_bytes_be(&h(&[&pad(&big_a), &pad(&big_b)]));
        let inner = h(&[username, b":", password]);
        let x = BigUint::from_bytes_be(&h(&[salt, &inner]));
        let kgx = (&k * g.modpow(&x, &n)) % &n;
        let base = (&big_b + &n - kgx) % &n;
        let s = base.modpow(&(&a + &u * &x), &n);
        let sb = s.to_bytes_be();
        let mut key = [0u8; 40];
        key[..20].copy_from_slice(&h(&[&sb, &[0, 0, 0, 0]]));
        key[20..].copy_from_slice(&h(&[&sb, &[0, 0, 0, 1]]));
        let hn = h(&[&n.to_bytes_be()]);
        let hg = h(&[&g.to_bytes_be()]);
        let mut hxor = [0u8; 20];
        for i in 0..20 {
            hxor[i] = hn[i] ^ hg[i];
        }
        let m1 = h(&[
            &hxor,
            &h(&[username]),
            salt,
            &big_a.to_bytes_be(),
            &big_b.to_bytes_be(),
            &key,
        ]);
        (big_a.to_bytes_be(), m1, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srp_handshake() {
        let srv = SrpServer::new(b"user", b"1234");
        let (a, m1, key) = client::respond(b"user", b"1234", srv.salt(), &srv.public_key());
        let sess = srv.verify(&a, &m1).expect("proof accepted");
        assert_eq!(sess.key, key);
        let (a, m1, _) = client::respond(b"user", b"9999", srv.salt(), &srv.public_key());
        assert!(srv.verify(&a, &m1).is_none());
    }

    #[test]
    fn srp_accepts_padded_proof() {
        let srv = SrpServer::new(b"user", b"1234");
        let (a, m1, key) = client::respond(b"user", b"1234", srv.salt(), &srv.public_key());
        let mut padded = [0u8; 64];
        padded[..20].copy_from_slice(&m1);
        let sess = srv.verify(&a, &padded).expect("64-byte proof accepted");
        assert_eq!(sess.key, key);
        assert_eq!(sess.server_proof, srv.verify(&a, &m1).unwrap().server_proof);
        assert!(srv.verify(&a, &m1[..19]).is_none());
    }
}
