//! Randomness for identities, key pairs, SRP secrets and salts.
//!
//! Everything reads the operating system's CSPRNG directly. Keys for the
//! dalek crates are built from raw bytes (`SigningKey::from_bytes`,
//! `StaticSecret::from`) so this crate does not have to match the
//! `rand_core` version that dalek was built against.

use rand::rand_core::UnwrapErr;
use rand::rngs::SysRng;
use rand::Rng;

/// Fill `buf` from the OS CSPRNG. Panics only if the OS cannot provide
/// randomness at all, which `rand::rngs::OsRng` also did.
pub(crate) fn fill(buf: &mut [u8]) {
    UnwrapErr(SysRng).fill_bytes(buf);
}

/// `N` bytes from the OS CSPRNG.
pub(crate) fn bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    fill(&mut b);
    b
}
