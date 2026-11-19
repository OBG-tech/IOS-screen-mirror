//! Session key derivation and stream ciphers (§4.4).
//!
//! Derivation follows UxPlay; verification item §16 #3.

use aes::cipher::{Array, BlockModeDecrypt, KeyIvInit, StreamCipher};
use sha2::{Digest, Sha512};

pub type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

fn sha512_16(parts: &[&[u8]]) -> [u8; 16] {
    let mut h = Sha512::new();
    for p in parts {
        h.update(p);
    }
    let d = h.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&d[..16]);
    out
}

/// `K = SHA-512(K_fp ‖ ecdh_secret)[0..16]`.
pub fn mix_session_key(k_fp: &[u8; 16], ecdh_secret: &[u8; 32]) -> [u8; 16] {
    sha512_16(&[k_fp, ecdh_secret])
}

/// Mirror video key/iv for a given `streamConnectionID` (decimal, unsigned).
pub fn video_key_iv(session_key: &[u8; 16], stream_connection_id: u64) -> ([u8; 16], [u8; 16]) {
    let id = stream_connection_id.to_string();
    let key = sha512_16(&[format!("AirPlayStreamKey{id}").as_bytes(), session_key]);
    let iv = sha512_16(&[format!("AirPlayStreamIV{id}").as_bytes(), session_key]);
    (key, iv)
}

/// Continuous AES-128-CTR over the whole mirror stream (all payloads).
pub struct VideoCipher {
    ctr: Aes128Ctr,
}

impl VideoCipher {
    pub fn new(session_key: &[u8; 16], stream_connection_id: u64) -> Self {
        let (key, iv) = video_key_iv(session_key, stream_connection_id);
        VideoCipher {
            ctr: Aes128Ctr::new(&key.into(), &iv.into()),
        }
    }

    /// Decrypt in place; keystream position carries over between calls.
    #[inline]
    pub fn decrypt(&mut self, buf: &mut [u8]) {
        self.ctr.apply_keystream(buf);
    }
}

/// Audio payload decryption: AES-128-CBC with a fresh IV per packet; only the
/// whole 16-byte blocks are encrypted, the tail is plaintext.
#[derive(Clone)]
pub struct AudioCipher {
    key: [u8; 16],
    iv: [u8; 16],
}

impl AudioCipher {
    pub fn new(key: [u8; 16], iv: [u8; 16]) -> Self {
        AudioCipher { key, iv }
    }

    pub fn decrypt(&self, buf: &mut [u8]) {
        let n = buf.len() & !15;
        if n == 0 {
            return;
        }
        let mut dec = Aes128CbcDec::new(&self.key.into(), &self.iv.into());
        let (blocks, _) = buf[..n].as_chunks_mut::<16>();
        dec.decrypt_blocks(Array::cast_slice_from_core_mut(blocks));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockModeEncrypt;

    #[test]
    fn ctr_is_continuous() {
        let key = [7u8; 16];
        let mut a = VideoCipher::new(&key, 1234);
        let mut b = VideoCipher::new(&key, 1234);
        let mut whole = [0u8; 100];
        a.decrypt(&mut whole);
        let mut parts = [0u8; 100];
        b.decrypt(&mut parts[..33]);
        b.decrypt(&mut parts[33..]);
        assert_eq!(whole, parts);
    }

    #[test]
    fn cbc_tail_is_plain() {
        let key = [1u8; 16];
        let iv = [2u8; 16];
        let plain: Vec<u8> = (0..37u8).collect();
        let mut enc = plain.clone();
        let mut e = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &iv.into());
        let (blocks, _) = enc[..32].as_chunks_mut::<16>();
        e.encrypt_blocks(Array::cast_slice_from_core_mut(blocks));
        AudioCipher::new(key, iv).decrypt(&mut enc);
        assert_eq!(enc, plain);
    }

    /// Outputs recorded with aes 0.8 / ctr 0.9 / cbc 0.1 / sha2 0.10, so a
    /// RustCrypto upgrade cannot silently change the session crypto (§4.4).
    #[test]
    fn known_answers() {
        let sk = mix_session_key(&[0x11; 16], &[0x22; 32]);
        assert_eq!(hex::encode(sk), "2740c49c5e84d613ca07a08e81c3fe81");
        let (k, iv) = video_key_iv(&sk, 0xDEAD_BEEF_1234);
        assert_eq!(hex::encode(k), "64f9a5ad8fe75466b386309ab80e04ea");
        assert_eq!(hex::encode(iv), "ef4c6b015d46494988cdd348defaf188");
        let mut v: Vec<u8> = (0..64u8).collect();
        VideoCipher::new(&sk, 0xDEAD_BEEF_1234).decrypt(&mut v);
        assert_eq!(
            hex::encode(v),
            "94b087ca2f9b9d2a5be6d009042738c2e0493512ff935693b57268e7d667596f\
             0db81e4d31a7dd667624bcb9dac1ef41a328d4b5a636b60c345190caa13e076a"
        );
        let mut a: Vec<u8> = (0..37u8).collect();
        AudioCipher::new([0x33; 16], [0x44; 16]).decrypt(&mut a);
        assert_eq!(
            hex::encode(a),
            "535e9484ed829657a7d3be860751bbfe285fa0d2cdc9f7267729ee0d669d71672021222324"
        );
    }

    #[test]
    fn video_ids_differ() {
        let k = [0u8; 16];
        assert_ne!(video_key_iv(&k, 1).0, video_key_iv(&k, 2).0);
        // u64 ids above i64::MAX are formatted unsigned
        let (a, _) = video_key_iv(&k, u64::MAX);
        assert_ne!(a, [0u8; 16]);
    }
}
