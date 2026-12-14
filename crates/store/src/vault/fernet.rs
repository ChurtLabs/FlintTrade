//! Fernet tokens and the vault's per-row keys, as Python's `cryptography`
//! makes them.
//!
//! A row's key is PBKDF2-HMAC-SHA256 of the master password and the row's
//! 16-byte salt, 390,000 rounds, 32 bytes. Python base64-encodes it to build a
//! `Fernet`, which decodes it straight back, so the raw bytes are the key: the
//! first 16 sign with HMAC-SHA256 and the last 16 encrypt with AES-128-CBC.
//! A token is URL-safe base64 of `0x80`, an 8-byte big-endian time, a 16-byte
//! IV, the PKCS#7-padded ciphertext and the 32-byte HMAC of all before it.

use aes::Aes128;
use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// PBKDF2 rounds for every vault key.
pub(crate) const KDF_ROUNDS: u32 = 390_000;
/// Bytes of salt beside every encrypted row.
pub(crate) const SALT_BYTES: usize = 16;

const VERSION: u8 = 0x80;
const HEADER: usize = 1 + 8 + 16;
const TAG: usize = 32;

/// A token that is not one this key made, or that was altered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InvalidToken;

/// One row's Fernet key.
pub(crate) struct Key {
    bytes: [u8; 32],
}

impl Key {
    /// Derive the key for a row from the master password and its salt.
    pub(crate) fn derive(password: &[u8], salt: &[u8]) -> Key {
        let mut bytes = [0_u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, KDF_ROUNDS, &mut bytes);
        Key { bytes }
    }

    fn signing(&self) -> &[u8] {
        &self.bytes[..16]
    }

    fn encryption(&self) -> &[u8] {
        &self.bytes[16..]
    }

    fn mac(&self, data: &[u8]) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.signing())
            .expect("HMAC takes any key length");
        mac.update(data);
        mac
    }

    /// Encrypt with a time and IV of the caller's choosing.
    pub(crate) fn encrypt_with(&self, plaintext: &[u8], seconds: u64, iv: [u8; 16]) -> Vec<u8> {
        let ciphertext = cbc::Encryptor::<Aes128>::new_from_slices(self.encryption(), &iv)
            .expect("16-byte key and IV")
            .encrypt_padded_vec::<Pkcs7>(plaintext);
        let mut token = Vec::with_capacity(HEADER + ciphertext.len() + TAG);
        token.push(VERSION);
        token.extend_from_slice(&seconds.to_be_bytes());
        token.extend_from_slice(&iv);
        token.extend_from_slice(&ciphertext);
        let tag = self.mac(&token).finalize().into_bytes();
        token.extend_from_slice(&tag);
        URL_SAFE.encode(token).into_bytes()
    }

    /// Decrypt a token. Like Python's `Fernet.decrypt` with no TTL, the time
    /// in the token is not checked.
    pub(crate) fn decrypt(&self, token: &[u8]) -> Result<Vec<u8>, InvalidToken> {
        let data = URL_SAFE.decode(token).map_err(|_| InvalidToken)?;
        if data.len() < HEADER + TAG || data[0] != VERSION {
            return Err(InvalidToken);
        }
        let (signed, tag) = data.split_at(data.len() - TAG);
        self.mac(signed)
            .verify_slice(tag)
            .map_err(|_| InvalidToken)?;
        let ciphertext = &signed[HEADER..];
        if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
            return Err(InvalidToken);
        }
        cbc::Decryptor::<Aes128>::new_from_slices(self.encryption(), &signed[9..HEADER])
            .map_err(|_| InvalidToken)?
            .decrypt_padded_vec::<Pkcs7>(ciphertext)
            .map_err(|_| InvalidToken)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // Best effort: the key does not outlive the operation that needed it.
        self.bytes = [0; 32];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Fernet specification's own test vector (github.com/fernet/spec).
    const SPEC_KEY: &str = "cw_0x689RpI-jtRR7oE8h_eQsKImvJapLeSbXpwF4e4=";
    const SPEC_TOKEN: &str = "gAAAAAAdwJ6wAAECAwQFBgcICQoLDA0ODy021cpGVWKZ_eEwCGM4BLLF_5CV9dOPmrhuVUPgJobwOz7JcbmrR64jVmpU4IwqDA==";

    fn spec_key() -> Key {
        let raw = URL_SAFE.decode(SPEC_KEY).expect("key");
        let mut bytes = [0_u8; 32];
        bytes.copy_from_slice(&raw);
        Key { bytes }
    }

    #[test]
    fn the_specification_vector_matches_both_ways() {
        let key = spec_key();
        let iv: [u8; 16] = core::array::from_fn(|index| u8::try_from(index).expect("small"));
        assert_eq!(
            key.encrypt_with(b"hello", 499_162_800, iv),
            SPEC_TOKEN.as_bytes()
        );
        assert_eq!(
            key.decrypt(SPEC_TOKEN.as_bytes()).expect("decrypts"),
            b"hello"
        );
    }

    #[test]
    fn altered_or_foreign_tokens_are_refused() {
        let key = spec_key();
        let mut token = SPEC_TOKEN.as_bytes().to_vec();
        token[40] = if token[40] == b'A' { b'B' } else { b'A' };
        assert_eq!(key.decrypt(&token), Err(InvalidToken));
        let other = Key { bytes: [7; 32] };
        assert_eq!(other.decrypt(SPEC_TOKEN.as_bytes()), Err(InvalidToken));
        assert_eq!(key.decrypt(b"not base64!"), Err(InvalidToken));
    }
}
