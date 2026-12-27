//! The account's password, backup codes and PIN as they are stored.
//!
//! The password and each backup code are Argon2id in the PHC text Python's
//! `argon2-cffi` writes (`$argon2id$v=19$m=65536,t=3,p=4$…`); a check uses the
//! settings in the stored text, so a hash either side made verifies here. The
//! PIN is `"<salt hex>:<hash hex>"` with PBKDF2-HMAC-SHA256.

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error, PasswordHasher as _, PasswordVerifier as _};
use argon2::{Algorithm, Argon2, Params, Version};
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;

use super::AccountError;
use crate::vault::fernet::KDF_ROUNDS;

/// The fewest characters a password may have.
pub const SHORTEST_PASSWORD: usize = 8;

/// 64 MiB, three passes, four lanes, 32 bytes: `AuthService`'s hasher.
fn hasher() -> Argon2<'static> {
    let params = Params::new(65_536, 3, 4, Some(32)).expect("the settings are within Argon2's");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// A new hash of `secret` with a fresh 16-byte salt.
pub(super) fn hash(secret: &str) -> Result<String, AccountError> {
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(no_randomness)?;
    hasher()
        .hash_password_with_salt(secret.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| AccountError::Hash)
}

/// Whether `secret` made `stored`. A stored text that is not a hash is an
/// error, never a wrong password.
pub(super) fn matches(stored: &str, secret: &str) -> Result<bool, AccountError> {
    let parsed = PasswordHash::new(stored).map_err(|_| AccountError::Hash)?;
    match hasher().verify_password(secret.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(Error::PasswordInvalid) => Ok(false),
        Err(_) => Err(AccountError::Hash),
    }
}

/// Whether `pin` is six ASCII digits.
#[must_use]
pub fn is_pin(pin: &str) -> bool {
    pin.len() == 6 && pin.bytes().all(|byte| byte.is_ascii_digit())
}

/// A new stored PIN.
pub(super) fn hash_pin(pin: &str) -> Result<String, AccountError> {
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(no_randomness)?;
    Ok(format!("{}:{}", hex(&salt), hex(&pin_key(pin, &salt))))
}

/// Whether `pin` made the stored `text`.
pub(super) fn pin_matches(text: &str, pin: &str) -> Result<bool, AccountError> {
    let (salt, hash) = text.split_once(':').ok_or(AccountError::Hash)?;
    let (salt, hash) = (unhex(salt)?, unhex(hash)?);
    if hash.len() != 32 {
        return Err(AccountError::Hash);
    }
    Ok(same(&pin_key(pin, &salt), &hash))
}

fn pin_key(pin: &str, salt: &[u8]) -> [u8; 32] {
    let mut key = [0_u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(pin.as_bytes(), salt, KDF_ROUNDS, &mut key);
    key
}

/// Compares two secrets without the time taken telling where they differ:
/// both are signed with a key made for this call, and `hmac` compares tags in
/// constant time.
pub(super) fn same(left: &[u8], right: &[u8]) -> bool {
    let mut key = [0_u8; 32];
    if getrandom::fill(&mut key).is_err() {
        return false;
    }
    let tag = |data: &[u8]| {
        let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("HMAC takes any key length");
        mac.update(data);
        mac
    };
    tag(left)
        .verify_slice(&tag(right).finalize().into_bytes())
        .is_ok()
}

/// The operating system gave no random bytes.
pub(super) fn no_randomness(_: getrandom::Error) -> AccountError {
    AccountError::NoRandomness
}

pub(super) fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

fn unhex(text: &str) -> Result<Vec<u8>, AccountError> {
    data_encoding::HEXLOWER_PERMISSIVE
        .decode(text.as_bytes())
        .map_err(|_| AccountError::Hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_hash_has_pythons_settings_and_verifies() {
        let stored = hash("a password ₹").expect("hash");
        assert!(
            stored.starts_with("$argon2id$v=19$m=65536,t=3,p=4$"),
            "{stored}"
        );
        assert!(matches(&stored, "a password ₹").expect("verify"));
        assert!(!matches(&stored, "a password").expect("verify"));
        assert_ne!(stored, hash("a password ₹").expect("hash"), "a fresh salt");
    }

    #[test]
    fn text_that_is_no_hash_is_an_error() {
        for stored in ["", "plain", "$argon2id$v=19$m=1$x"] {
            assert!(matches(stored, "anything").is_err(), "{stored}");
        }
        for stored in ["", "aa", "zz:zz", "aa:bb"] {
            assert!(pin_matches(stored, "123456").is_err(), "{stored}");
        }
    }

    #[test]
    fn a_pin_is_six_ascii_digits() {
        assert!(is_pin("048213"));
        for wrong in ["", "12345", "1234567", "12345a", "１２３４５６", " 12345"] {
            assert!(!is_pin(wrong), "{wrong}");
        }
        let stored = hash_pin("048213").expect("hash");
        assert!(pin_matches(&stored, "048213").expect("verify"));
        assert!(!pin_matches(&stored, "048214").expect("verify"));
    }
}
