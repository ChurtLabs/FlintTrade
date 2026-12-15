//! The stored PIN and the check against it, exactly as
//! `flinttrade_core.auth_service` makes and checks it.
//!
//! Python keeps the PIN as `"<salt hex>:<hash hex>"`, where the hash is
//! PBKDF2-HMAC-SHA256 of the PIN's UTF-8 bytes with a 16-byte random salt and
//! 390,000 iterations, 32 bytes long (`hashlib.pbkdf2_hmac`'s default). It
//! compares with `hmac.compare_digest`. The desk only checks a PIN against
//! that value; it never makes one.

use sha2::Sha256;
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

/// PBKDF2 iterations, `_KDF_ITERATIONS` and `_hash_pin` in Python.
pub const ITERATIONS: u32 = 390_000;

/// The PIN's length: `_PIN_RE = ^[0-9]{6}$`.
pub const PIN_LENGTH: usize = 6;

/// The hash's length in bytes: SHA-256's digest size, Python's default.
const HASH_LENGTH: usize = 32;

/// Whether `pin` is exactly six ASCII digits, as `_is_six_digit_pin`.
///
/// ASCII only: Python's pattern is `[0-9]`, so full-width or other Unicode
/// digits are refused.
#[must_use]
pub fn is_six_digit_pin(pin: &[u8]) -> bool {
    pin.len() == PIN_LENGTH && pin.iter().all(u8::is_ascii_digit)
}

/// A `pin_hash` value from the `account` row, split into its salt and hash.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredPin {
    salt: Vec<u8>,
    hash: Vec<u8>,
}

// The salt and hash never reach a log.
impl std::fmt::Debug for StoredPin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredPin").finish_non_exhaustive()
    }
}

impl StoredPin {
    /// Reads `"<salt hex>:<hash hex>"` as `_hash_pin` writes it. `None` for
    /// anything else: not exactly two parts, an odd number of digits, a
    /// character that is not a hex digit (spaces included) or an empty hash.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        let mut parts = stored.split(':');
        let (Some(salt), Some(hash), None) = (parts.next(), parts.next(), parts.next()) else {
            return None;
        };
        let salt = from_hex(salt)?;
        let hash = from_hex(hash)?;
        if hash.is_empty() {
            return None;
        }
        Some(Self { salt, hash })
    }

    /// Whether `pin` matches, compared in constant time. A stored hash that
    /// is not 32 bytes long never matches, as with `hmac.compare_digest`.
    #[must_use]
    pub fn matches(&self, pin: &[u8]) -> bool {
        let mut actual = Zeroizing::new([0_u8; HASH_LENGTH]);
        pbkdf2::pbkdf2_hmac::<Sha256>(pin, &self.salt, ITERATIONS, actual.as_mut_slice());
        // `ct_eq` on slices of different lengths is false without comparing.
        bool::from(actual.as_slice().ct_eq(&self.hash))
    }
}

/// Hex digits to bytes, either case, as `bytes.fromhex` for the values Python
/// writes (`bytes.hex()` is lower case and has no spaces).
fn from_hex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&[high, low]| Some((nibble(high)? << 4) | nibble(low)?))
        .collect()
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Made with Python's hashlib, exactly as `_hash_pin` composes it but with
    /// a fixed salt:
    ///
    /// ```text
    /// python3 -c "import hashlib; s=bytes.fromhex('00112233445566778899aabbccddeeff'); \
    ///   print(s.hex()+':'+hashlib.pbkdf2_hmac('sha256', b'246810', s, 390_000).hex())"
    /// ```
    pub(crate) const PIN_246810: &str = "00112233445566778899aabbccddeeff:\
        acaaad650ab2b1e6d6b94492b8fd480565d240834276f7653e8c3d8eac14d65f";

    /// The same for the PIN `000000` and the salt `a1b2c3d4e5f60718293a4b5c6d7e8f90`.
    const PIN_000000: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90:\
        09254725598cc47381827fc92b5567cd1885baf5b46bd2cadb46621593af82f6";

    #[test]
    fn python_vectors_match() {
        let stored = StoredPin::parse(PIN_246810).expect("parses");
        assert!(stored.matches(b"246810"));
        assert!(!stored.matches(b"246811"));
        assert!(!stored.matches(b"000000"));
        let zeros = StoredPin::parse(PIN_000000).expect("parses");
        assert!(zeros.matches(b"000000"));
        assert!(!zeros.matches(b"246810"));
    }

    #[test]
    fn upper_case_hex_reads_the_same() {
        let upper = StoredPin::parse(&PIN_246810.to_uppercase()).expect("parses");
        assert_eq!(upper, StoredPin::parse(PIN_246810).expect("parses"));
    }

    #[test]
    fn malformed_values_are_refused() {
        for bad in [
            "",
            ":",
            "0011",
            "0011:",
            "0011:22:33",
            "001:22",
            "0011:2g",
            "0011 :22",
            "00 11:22",
        ] {
            assert!(StoredPin::parse(bad).is_none(), "{bad:?}");
        }
        // An empty salt is a value Python could read; it parses, and the
        // hash of the right length decides.
        assert!(StoredPin::parse(":00").is_some());
    }

    #[test]
    fn a_hash_of_the_wrong_length_never_matches() {
        let (salt, hash) = PIN_246810.split_once(':').expect("colon");
        let short = format!("{salt}:{}", &hash[..62]);
        assert!(!StoredPin::parse(&short).expect("parses").matches(b"246810"));
        let long = format!("{salt}:{hash}00");
        assert!(!StoredPin::parse(&long).expect("parses").matches(b"246810"));
    }

    #[test]
    fn the_six_digit_rule() {
        assert!(is_six_digit_pin(b"000000"));
        assert!(is_six_digit_pin(b"246810"));
        for bad in [
            &b""[..],
            b"12345",
            b"1234567",
            b"12345a",
            b" 12345",
            b"12345\n",
            "１２３４５６".as_bytes(),
            "12345٦".as_bytes(),
        ] {
            assert!(!is_six_digit_pin(bad), "{bad:?}");
        }
    }

    #[test]
    fn debug_shows_nothing_of_the_hash() {
        let stored = StoredPin::parse(PIN_246810).expect("parses");
        let shown = format!("{stored:?}");
        assert!(!shown.contains("0011"));
        assert!(!shown.contains("acaa"));
    }
}
