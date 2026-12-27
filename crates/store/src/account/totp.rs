//! The authenticator: RFC 6238 codes and the secret they come from.
//!
//! Six digits, thirty seconds, HMAC-SHA1: what every authenticator app reads
//! from a QR code with no other settings. A code counts in its own step and
//! in the one before and after, as `pyotp`'s `valid_window=1`. The secret is
//! stored as a Fernet token under a key made from the account's password.

use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha1::Sha1;

use super::AccountError;
use super::password::{no_randomness, same};
use crate::vault::fernet::{Key, SALT_BYTES};

/// Seconds one code lasts.
const STEP_SECONDS: u64 = 30;

/// A new secret: 20 random bytes as 32 base32 characters.
pub(super) fn new_secret() -> Result<String, AccountError> {
    let mut bytes = [0_u8; 20];
    getrandom::fill(&mut bytes).map_err(no_randomness)?;
    Ok(BASE32_NOPAD.encode(&bytes))
}

/// The code for `key` in `step`.
fn code_at(key: &[u8], step: u64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(&step.to_be_bytes());
    let tag = mac.finalize().into_bytes();
    let at = usize::from(tag[19] & 0x0f);
    let number = u32::from_be_bytes([tag[at] & 0x7f, tag[at + 1], tag[at + 2], tag[at + 3]]);
    format!("{:06}", number % 1_000_000)
}

/// Whether `code` is right for `secret` at `now` (Unix seconds).
pub(super) fn verify(secret: &str, code: &str, now: f64) -> bool {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(key) = BASE32_NOPAD.decode(secret.trim_end_matches('=').as_bytes()) else {
        return false;
    };
    if !now.is_finite() || now < 0.0 {
        return false;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be a finite time after the epoch"
    )]
    let step = now as u64 / STEP_SECONDS;
    (step.saturating_sub(1)..=step + 1).fold(false, |found, step| {
        found | same(code_at(&key, step).as_bytes(), code.as_bytes())
    })
}

/// The address a QR code holds, as `pyotp` writes it.
pub(super) fn provisioning_uri(secret: &str, email: &str) -> String {
    format!(
        "otpauth://totp/FlintTrade:{}?secret={secret}&issuer=FlintTrade",
        quote(email)
    )
}

/// Python's `urllib.parse.quote`: everything but letters, digits and
/// `_.-~/` is escaped.
fn quote(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"_.-~/".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// `secret` encrypted under `password`: the token and its new salt.
pub(super) fn wrap(
    secret: &str,
    password: &str,
    now: f64,
) -> Result<(Vec<u8>, [u8; SALT_BYTES]), AccountError> {
    let mut salt = [0_u8; SALT_BYTES];
    let mut iv = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(no_randomness)?;
    getrandom::fill(&mut iv).map_err(no_randomness)?;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a time in whole seconds; a cast from a float saturates"
    )]
    let seconds = now as u64;
    let token =
        Key::derive(password.as_bytes(), &salt).encrypt_with(secret.as_bytes(), seconds, iv);
    Ok((token, salt))
}

/// The secret in `token`, or `None` when `password` does not open it.
pub(super) fn unwrap(token: &[u8], salt: &[u8], password: &str) -> Option<String> {
    let plain = Key::derive(password.as_bytes(), salt).decrypt(token).ok()?;
    String::from_utf8(plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238's SHA-1 test secret, `12345678901234567890`.
    const RFC: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn the_rfc_vectors_match() {
        for (now, code) in [
            (59.0, "287082"),
            (1_111_111_109.0, "081804"),
            (1_111_111_111.0, "050471"),
            (1_234_567_890.0, "005924"),
            (2_000_000_000.0, "279037"),
        ] {
            assert!(verify(RFC, code, now), "{now}");
        }
    }

    #[test]
    fn a_code_counts_one_step_either_side_and_no_further() {
        let code = "081804"; // the step from 1111111080
        assert!(verify(RFC, code, 1_111_111_050.0));
        assert!(verify(RFC, code, 1_111_111_139.0));
        assert!(!verify(RFC, code, 1_111_111_049.0));
        assert!(!verify(RFC, code, 1_111_111_140.0));
        assert!(!verify(RFC, "81804", 1_111_111_109.0));
        assert!(!verify(RFC, "０８１８０４", 1_111_111_109.0));
        assert!(!verify("not base32!", code, 1_111_111_109.0));
    }

    #[test]
    fn a_secret_is_32_characters_and_opens_only_with_its_password() {
        let secret = new_secret().expect("secret");
        assert_eq!(secret.len(), 32);
        // Any two different texts will do for the passwords.
        let (right, wrong) = (new_secret().expect("text"), new_secret().expect("text"));
        let (token, salt) = wrap(&secret, &right, 1_700_000_000.0).expect("wrap");
        assert_eq!(unwrap(&token, &salt, &right), Some(secret));
        assert_eq!(unwrap(&token, &salt, &wrong), None);
    }

    #[test]
    fn the_address_is_the_one_pyotp_writes() {
        assert_eq!(
            provisioning_uri("ABC234", "a+b@example.invalid"),
            "otpauth://totp/FlintTrade:a%2Bb%40example.invalid?secret=ABC234&issuer=FlintTrade"
        );
    }
}
