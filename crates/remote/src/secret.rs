//! Random values, hashes and constant-time comparison.
//!
//! A device credential and a pairing code are never stored: only their
//! SHA-256 is. Both are long random values from the operating system, so a
//! plain SHA-256 is enough (there is no low-entropy password to stretch),
//! and every comparison of a hash runs in constant time.

use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

/// `n` random bytes from the operating system.
///
/// # Errors
///
/// When the operating system gives no randomness.
pub fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(bytes)
}

/// Lower-case hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The SHA-256 of `text`, as lower-case hex.
#[must_use]
pub fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// Whether two texts are equal, in time that depends only on their lengths.
#[must_use]
pub fn same(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_compares() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
    }

    #[test]
    fn random_values_differ() {
        let one = random_bytes::<32>().expect("random");
        let two = random_bytes::<32>().expect("random");
        assert_ne!(one, two);
        assert_eq!(hex(&one).len(), 64);
    }
}
